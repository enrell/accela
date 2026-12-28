//! Painting: everything is computed in prepaint, once the pane's size is known, and drawn
//! in as few calls as possible.

use super::keyboard::thin;
use super::mouse::scrollbar_room;
use super::{Metrics, TerminalView, blocks};
use crate::app;
use crate::boxdraw::Shape;
use crate::config::BUILTIN_SYMBOLS as SYMBOLS;
use crate::frame::{self, CursorKind, Frame, FrameOptions};
use crate::skin::{Skin, color};
use accela_vt::Underline;
use accela_vt::graphics::{Crop, Placeholders, Placement};
use gpui::{
    App, Bounds, ContentMask, Context, CursorStyle, ElementInputHandler, ExternalPaths, Font, FontStyle, FontWeight,
    Hsla, MouseButton, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, SharedString, StrikethroughStyle, TextRun,
    UnderlineStyle, Window, canvas, div, fill, point, prelude::*, px, size,
};
use std::sync::Arc;

/// An image, or part of one, somewhere on the grid. Pixels are relative to its corner.
struct Picture {
    texture: Arc<gpui::RenderImage>,
    z: i32,
    /// What can be seen.
    visible: Bounds<Pixels>,
    /// Where the whole image would be.
    whole: Bounds<Pixels>,
}

impl Picture {
    fn placed(row: i64, p: &Placement, texture: Arc<gpui::RenderImage>, image: (u32, u32), cell: (f32, f32)) -> Self {
        let (width, height) = p.size(cell);
        let x = cell.0 * p.col as f32 + p.offset.0 as f32;
        let y = cell.1 * row as f32 + p.offset.1 as f32;
        let Crop { x: left, y: top, width: cw, height: ch } = p.crop;
        let (sx, sy) = (width / cw as f32, height / ch as f32);
        Self {
            texture,
            z: p.z,
            visible: rect(x, y, width, height),
            whole: rect(x - left as f32 * sx, y - top as f32 * sy, image.0 as f32 * sx, image.1 as f32 * sy),
        }
    }

    /// The image fits in the cells its placeholders number, centered and not distorted.
    fn placeholders(p: &Placeholders, texture: Arc<gpui::RenderImage>, image: (u32, u32), cell: (f32, f32)) -> Self {
        let (x, y) = (cell.0 * p.col as f32, cell.1 * p.row as f32);
        let (box_w, box_h) = (cell.0 * p.image.cols as f32, cell.1 * p.image.rows as f32);
        let scale = (box_w / image.0 as f32).min(box_h / image.1 as f32);
        let (width, height) = (image.0 as f32 * scale, image.1 as f32 * scale);
        let left = x - cell.0 * p.image_col as f32 + (box_w - width) / 2.0;
        let top = y - cell.1 * p.image_row as f32 + (box_h - height) / 2.0;
        Self {
            texture,
            z: p.image.z,
            visible: rect(x, y, cell.0 * p.width as f32, cell.1),
            whole: rect(left, top, width, height),
        }
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

/// Images below this go under the background of the cells too (kitty semantics).
const UNDER_BACKGROUNDS: i32 = i32::MIN / 2;

/// Everything paint needs, computed in prepaint.
struct PaintData {
    frame: Frame,
    images: Vec<Picture>,
    metrics: Metrics,
    marked: Option<String>,
    scrollbar: Option<(Bounds<Pixels>, Hsla)>,
    marks: Vec<blocks::Mark>,
    sticky: Option<(blocks::Sticky, Bounds<Pixels>)>,
    /// (row, col, label, how much of it was typed)
    hints: Vec<(usize, usize, String, usize)>,
    padding: f32,
    skin: Skin,
    captured: bool,
}

fn text_run(len: usize, st: &frame::Style, base: &Font) -> TextRun {
    let mut f = base.clone();
    if st.bold {
        f.weight = FontWeight::BOLD;
    }
    if st.italic {
        f.style = FontStyle::Italic;
    }
    let fg = color(st.fg);
    TextRun {
        len,
        font: f,
        color: fg,
        background_color: None,
        underline: (st.underline != Underline::None).then(|| UnderlineStyle {
            thickness: px(if st.underline == Underline::Double { 2.0 } else { 1.0 }),
            color: Some(color(st.underline_color)),
            wavy: st.underline == Underline::Curly,
        }),
        strikethrough: st.strike.then(|| StrikethroughStyle { thickness: px(1.0), color: Some(fg) }),
    }
}

/// Paint a character made of geometry in its cell.
fn paint_shapes(c: char, fg: Hsla, cell: Bounds<Pixels>, window: &mut Window) {
    let (cw, ch) = (f32::from(cell.size.width), f32::from(cell.size.height));
    let at = |x: f32, y: f32| point(cell.left() + px(x), cell.top() + px(y));
    let circle = |x: f32, y: f32, r: f32| Bounds::new(at(x - r, y - r), size(px(r * 2.0), px(r * 2.0)));
    let clipped = |quad: gpui::PaintQuad, window: &mut Window| {
        window.with_content_mask(Some(ContentMask { bounds: cell }), |window| window.paint_quad(quad));
    };
    for shape in crate::boxdraw::shapes(c, cw, ch) {
        match shape {
            Shape::Rect(b) => {
                let bounds = Bounds::new(at(b.x, b.y), size(px(b.w), px(b.h)));
                window.paint_quad(fill(bounds, Hsla { a: fg.a * b.alpha, ..fg }));
            }
            Shape::Disc { x, y, r } => clipped(fill(circle(x, y, r), fg).corner_radii(px(r)), window),
            Shape::Ring { x, y, r, t } => {
                let ring = gpui::outline(circle(x, y, r), fg, gpui::BorderStyle::Solid);
                clipped(ring.corner_radii(px(r)).border_widths(px(t)), window);
            }
            Shape::Corner { right, down, t } => {
                // One corner of a rounded box that reaches past the cell on the other sides.
                let half = (t / 2.0).floor();
                let (x, y) = ((cw / 2.0).floor() - half, (ch / 2.0).floor() - half);
                let origin = at(if right { x } else { x + t - cw * 3.0 }, if down { y } else { y + t - ch * 3.0 });
                let b = Bounds::new(origin, size(px(cw * 3.0), px(ch * 3.0)));
                let arc = gpui::outline(b, fg, gpui::BorderStyle::Solid);
                clipped(arc.corner_radii(px((cw * 0.55).min(ch * 0.55))).border_widths(px(t)), window);
            }
            Shape::Polygon(points) => {
                let mut path = PathBuilder::fill();
                path.add_polygon(&points.iter().map(|(x, y)| at(*x, *y)).collect::<Vec<_>>(), true);
                if let Ok(p) = path.build() {
                    window.paint_path(p, fg);
                }
            }
            Shape::Line { points, t } => {
                let mut path = PathBuilder::stroke(px(t));
                path.add_polygon(&points.iter().map(|(x, y)| at(*x, *y)).collect::<Vec<_>>(), false);
                if let Ok(p) = path.build() {
                    window.with_content_mask(Some(ContentMask { bounds: cell }), |window| window.paint_path(p, fg));
                }
            }
        }
    }
}

fn plain_run(len: usize, font: &Font, color: Hsla) -> TextRun {
    TextRun { len, font: font.clone(), color, background_color: None, underline: None, strikethrough: None }
}

impl TerminalView {
    /// Prepaint: size the grid to the pane and build everything paint needs.
    fn prepare(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) -> PaintData {
        let skin = app::skin(cx);
        let m = self.fit(bounds, window);
        if self.search.as_ref().is_some_and(|s| s.stale) {
            self.update_search(false);
        }
        let focused = self.focus.is_focused(window) && window.is_window_active();
        let (matches, active_match) = match &self.search {
            Some(s) => (&s.matches[..], s.active),
            None => (&[][..], None),
        };
        let opts = FrameOptions {
            focused,
            cursor_on: self.cursor_on || !focused,
            selection: self.selection.and_then(|s| s.range(&self.term)),
            hover_link: self.mouse.link,
            bold_is_bright: self.config.bold_is_bright,
            matches,
            active_match,
        };
        let frame = frame::build(&self.term, &opts);

        let placements = self.term.visible_placements();
        let placeholders = self.term.visible_placeholders();
        let mut images = Vec::with_capacity(placements.len() + placeholders.len());
        let mut dropped = Vec::new();
        let cell = (f32::from(m.cell_w), f32::from(m.cell_h));
        let mut texture = |id: u32| {
            let img = self.term.image(id)?;
            Some((self.images.get(img, &mut dropped)?, (img.width, img.height)))
        };
        for (row, p) in &placements {
            if let Some((tex, size)) = texture(p.image_id) {
                images.push(Picture::placed(*row, p, tex, size, cell));
            }
        }
        for p in &placeholders {
            if let Some((tex, size)) = texture(p.image.image_id) {
                images.push(Picture::placeholders(p, tex, size, cell));
            }
        }
        images.sort_by_key(|p| p.z);
        let term = &self.term;
        dropped.extend(self.images.retain(|id| term.image(id).is_some()));
        for tex in dropped {
            _ = window.drop_image(tex);
        }

        // Overlay scrollbar: faint while idle, solid while scrolled back or in use.
        let in_use = self.mouse.scrollbar_hover || self.mouse.scrollbar_drag.is_some();
        let scrollbar = self.thumb().map(|(top, height)| {
            let track_h = f32::from(bounds.size.height);
            let h = (height * track_h).max(24.0).min(track_h);
            let y = (top * track_h).min(track_h - h);
            let w = if in_use { 6.0 } else { 3.0 };
            let x = f32::from(bounds.right()) + (self.config.padding - w - 3.0).max(-w);
            let a = if self.term.display_offset() > 0 || in_use { 0.45 } else { 0.14 };
            (Bounds::new(point(px(x), bounds.top() + px(y)), size(px(w), px(h))), Hsla { a, ..skin.text })
        });

        let first = self.term.visible_line_id(0);
        let hints = self.hints.as_ref().map_or_else(Vec::new, |h| {
            let shown = h.list.iter().filter(|(l, _)| l.starts_with(&h.typed));
            let at = |line: u64| line.checked_sub(first).map(|r| r as usize).filter(|r| *r < self.term.rows());
            shown
                .filter_map(|(l, hint)| {
                    Some((at(hint.range.start.line)?, hint.range.start.col, l.clone(), h.typed.len()))
                })
                .collect()
        });
        PaintData {
            frame,
            images,
            metrics: m,
            marked: self.marked_text.clone(),
            scrollbar,
            marks: self.visible_marks(&skin),
            sticky: self.sticky(&skin).map(|s| (s, self.sticky_bounds(m))),
            hints,
            padding: self.config.padding,
            skin,
            captured: self.mouse.captured(),
        }
    }

    fn paint_frame(data: &PaintData, bounds: Bounds<Pixels>, base: &Font, window: &mut Window, cx: &mut App) {
        let PaintData { frame, images, metrics: m, .. } = data;
        let origin = bounds.origin;
        let (cw, ch) = (m.cell_w, m.cell_h);
        let font_size = px(m.font_size);
        let at = |row: usize, col: usize| point(origin.x + cw * col as f32, origin.y + ch * row as f32);
        let paint_images = |from: i32, to: i32, window: &mut Window| {
            for p in images.iter().filter(|p| (from..=to).contains(&p.z)) {
                let seen = Bounds::new(origin + p.visible.origin, p.visible.size).intersect(&bounds);
                window.with_content_mask(Some(ContentMask { bounds: seen }), |window| {
                    let whole = Bounds::new(origin + p.whole.origin, p.whole.size);
                    let _ = window.paint_image(whole, gpui::Corners::default(), p.texture.clone(), 0, false);
                });
            }
        };
        paint_images(i32::MIN, UNDER_BACKGROUNDS - 1, window);
        for (r, row) in frame.rows.iter().enumerate() {
            for bg in &row.backgrounds {
                window.paint_quad(fill(Bounds::new(at(r, bg.col), size(cw * bg.width as f32, ch)), color(bg.color)));
            }
        }
        // z < 0 sits under the text, the rest above it.
        paint_images(UNDER_BACKGROUNDS, -1, window);
        for (r, row) in frame.rows.iter().enumerate() {
            for seg in &row.segments {
                let runs: Vec<TextRun> = seg.runs.iter().map(|(len, st)| text_run(*len, st, base)).collect();
                let line = window.text_system().shape_line(seg.text.clone().into(), font_size, &runs, Some(cw));
                let _ = line.paint(at(r, seg.col), ch, window, cx);
            }
            for &(col, c, fg) in &row.glyphs {
                paint_shapes(c, color(fg), Bounds::new(at(r, col), size(cw, ch)), window);
            }
            for s in &row.symbols {
                // The font's icons are one em wide, more than a cell: full size when there's
                // room, else as big as the cell allows.
                let icon = if s.roomy { font_size } else { font_size.min(cw * 1.05) };
                let font = gpui::font(SYMBOLS);
                let text = SharedString::from(s.c.to_string());
                let run = plain_run(text.len(), &font, color(s.color));
                let line = window.text_system().shape_line(text, icon, &[run], None);
                let _ = line.paint(at(r, s.col), ch, window, cx);
            }
            for o in &row.overlines {
                window.paint_quad(fill(Bounds::new(at(r, o.col), size(cw * o.width as f32, px(1.0))), color(o.color)));
            }
        }
        paint_images(0, i32::MAX, window);
        Self::paint_cursor(data, bounds, base, window, cx);
        Self::paint_marks(data, bounds, base, window, cx);
        Self::paint_hints(data, bounds, base, window, cx);
        if let Some((b, color)) = &data.scrollbar {
            window.paint_quad(fill(*b, *color).corner_radii(px(3.0)));
        }
    }

    fn paint_cursor(data: &PaintData, bounds: Bounds<Pixels>, base: &Font, window: &mut Window, cx: &mut App) {
        let Some(c) = data.frame.cursor else { return };
        let (cw, ch) = (data.metrics.cell_w, data.metrics.cell_h);
        let o = point(bounds.left() + cw * c.col as f32, bounds.top() + ch * c.row as f32);
        let w = cw * c.width as f32;
        let fg = color(c.color);
        match c.kind {
            CursorKind::Block => {}
            CursorKind::Bar => window.paint_quad(fill(Bounds::new(o, size(thin(), ch)), fg)),
            CursorKind::Underline => {
                window.paint_quad(fill(Bounds::new(point(o.x, o.y + ch - thin()), size(w, thin())), fg))
            }
            CursorKind::Hollow => {
                window.paint_quad(gpui::outline(Bounds::new(o, size(w, ch)), fg, gpui::BorderStyle::Solid))
            }
        }
        if let Some(text) = data.marked.as_deref().filter(|t| !t.is_empty()) {
            // IME preedit: drawn over the cursor, underlined.
            let mut run = plain_run(text.len(), base, fg);
            run.underline = Some(UnderlineStyle { thickness: px(1.0), color: Some(fg), wavy: false });
            let font_size = px(data.metrics.font_size);
            let line = window.text_system().shape_line(text.to_string().into(), font_size, &[run], None);
            window.paint_quad(fill(Bounds::new(o, size(line.width.max(cw), ch)), color(data.frame.background)));
            let _ = line.paint(o, ch, window, cx);
        }
    }

    /// Prompt marks in the margin, notes on the right, and the pinned command.
    fn paint_marks(data: &PaintData, bounds: Bounds<Pixels>, base: &Font, window: &mut Window, cx: &mut App) {
        let (ch, skin) = (data.metrics.cell_h, &data.skin);
        let small = px(data.metrics.font_size * 0.86);
        let note = |text: &SharedString, color: Hsla, y: Pixels, window: &mut Window, cx: &mut App| {
            let line =
                window.text_system().shape_line(text.clone(), small, &[plain_run(text.len(), base, color)], None);
            let x = bounds.right() - line.width - (scrollbar_room() - px(data.padding)).max(px(4.0));
            let _ = line.paint(point(x, y), ch, window, cx);
        };
        for mark in &data.marks {
            let y = bounds.top() + ch * mark.row as f32;
            if data.padding >= 6.0 {
                let h = ch * 0.62;
                let bar =
                    Bounds::new(point(bounds.left() - px(data.padding * 0.62), y + (ch - h) / 2.0), size(px(3.0), h));
                window.paint_quad(fill(bar, mark.color).corner_radii(px(1.5)));
            }
            if let Some((text, color)) = &mark.note {
                note(text, *color, y, window, cx);
            }
        }
        if let Some((s, b)) = &data.sticky {
            // Text is drawn in layers of its own: open a new one so the bar covers it.
            window.paint_layer(*b, |window| {
                window.paint_quad(fill(*b, skin.raised));
                let line = Bounds::new(point(b.left(), b.bottom() - px(1.0)), size(b.size.width, px(1.0)));
                window.paint_quad(fill(line, skin.border_strong));
                let y = b.top() + (b.size.height - ch) / 2.0;
                let h = ch * 0.62;
                let bar =
                    Bounds::new(point(bounds.left() - px(data.padding * 0.62), y + (ch - h) / 2.0), size(px(3.0), h));
                window.paint_quad(fill(bar, s.color).corner_radii(px(1.5)));
                let font_size = px(data.metrics.font_size);
                let run = plain_run(s.command.len(), base, skin.text);
                let line = window.text_system().shape_line(s.command.clone(), font_size, &[run], None);
                let room = Bounds::new(b.origin, size(b.size.width - px(140.0), b.size.height));
                window.with_content_mask(Some(ContentMask { bounds: room }), |window| {
                    let _ = line.paint(point(bounds.left(), y), ch, window, cx);
                });
                if let Some((text, color)) = &s.note {
                    note(text, *color, y, window, cx);
                }
            });
        }
    }

    fn paint_hints(data: &PaintData, bounds: Bounds<Pixels>, base: &Font, window: &mut Window, cx: &mut App) {
        if data.hints.is_empty() {
            return;
        }
        let (cw, ch, skin) = (data.metrics.cell_w, data.metrics.cell_h, &data.skin);
        window.paint_layer(bounds, |window| {
            // Dim everything so the labels stand out.
            window.paint_quad(fill(bounds, Hsla { a: 0.45, ..color(data.frame.background) }));
            for (row, col, label, typed) in &data.hints {
                let o = point(bounds.left() + cw * *col as f32, bounds.top() + ch * *row as f32);
                let w = cw * label.len() as f32 + px(6.0);
                let tag = Bounds::new(point(o.x - px(3.0), o.y), size(w, ch));
                window.paint_quad(fill(tag, skin.accent).corner_radii(px(4.0)));
                let mut font = base.clone();
                font.weight = FontWeight::BOLD;
                let faded = Hsla { a: 0.45, ..skin.on_accent };
                let runs: Vec<TextRun> = [(*typed, faded), (label.len() - typed, skin.on_accent)]
                    .into_iter()
                    .filter(|(n, _)| *n > 0)
                    .map(|(n, c)| plain_run(n, &font, c))
                    .collect();
                let font_size = px(data.metrics.font_size);
                let line = window.text_system().shape_line(label.clone().into(), font_size, &runs, Some(cw));
                let _ = line.paint(o, ch, window, cx);
            }
        });
    }

    pub(super) fn render_terminal(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bg = color(if self.term.modes().reverse_video { self.term.foreground() } else { self.term.background() });
        let base = self.font.clone();
        let entity = cx.entity();
        let focus = self.focus.clone();
        let hand = self.mouse.url.is_some() || self.mouse.scrollbar_hover || self.mouse.scrollbar_drag.is_some();

        div()
            .id("terminal")
            .relative()
            .track_focus(&self.focus)
            .key_context("Terminal")
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_any_mouse_down(cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_drop(cx.listener(|this, files: &ExternalPaths, window, cx| {
                this.focus.focus(window);
                this.drop_files(files.paths(), cx);
            }))
            .cursor(if hand { CursorStyle::PointingHand } else { CursorStyle::IBeam })
            .size_full()
            .overflow_hidden()
            .rounded(px(self.config.pane_radius))
            .bg(Hsla { a: self.config.opacity, ..bg })
            .p(px(self.config.padding))
            .child({
                let (prepaint, paint) = (entity.clone(), entity);
                canvas(
                    move |bounds, window, cx| {
                        // `prepare` needs the skin, which lives in the app: read it first.
                        prepaint.update(cx, |view, cx| view.prepare(bounds, window, cx))
                    },
                    move |bounds, data, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, paint.clone()), cx);
                        Self::paint_frame(&data, bounds, &base, window, cx);
                        if data.captured {
                            capture_mouse(&paint, bounds, window);
                        }
                    },
                )
                .size_full()
            })
            .children(self.render_search_bar(cx))
            .children(self.render_link(cx))
    }

    /// Where the link under the pointer really goes: its text can say anything.
    fn render_link(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let url = self.mouse.url.clone()?;
        let skin = app::skin(cx);
        let bar = div().absolute().left(px(8.0)).bottom(px(8.0)).max_w(gpui::relative(0.8)).truncate();
        let bar =
            bar.px(px(9.0)).py(px(4.0)).rounded(px(7.0)).bg(skin.raised).border_1().border_color(skin.border_strong);
        let font = self.config.ui_font.clone();
        Some(bar.font_family(font).text_size(px(12.0)).text_color(skin.muted).shadow(skin.shadow()).child(url))
    }
}

/// While selecting or dragging the scrollbar, follow the pointer outside the pane too.
fn capture_mouse(view: &gpui::Entity<TerminalView>, bounds: Bounds<Pixels>, window: &mut Window) {
    let moved = view.clone();
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
        if phase.bubble() && !bounds.contains(&ev.position) {
            moved.update(cx, |v, cx| v.on_mouse_move(ev, window, cx));
        }
    });
    let released = view.clone();
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
        if phase.bubble() && !bounds.contains(&ev.position) {
            released.update(cx, |v, cx| v.on_mouse_up(ev, window, cx));
        }
    });
}
