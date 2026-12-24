//! A one-line text field: selection, word movement, clipboard, IME and mouse.
//! Keys the field doesn't use (Enter, Escape, arrows up and down…) bubble to its owner.

use crate::app;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, InspectorElementId, KeyDownEvent,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, PaintQuad, Pixels, Point, ShapedLine, SharedString, Style,
    TextRun, UTF16Selection, UnderlineStyle, Window, div, fill, point, prelude::*, px, relative, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// The text was edited (not just the cursor moved).
pub struct Changed;

/// Text plus selection, without any GUI: every editing rule is tested here.
#[derive(Clone, Debug, Default, PartialEq)]
struct Line {
    text: String,
    /// Where the selection was started; equal to `head` when nothing is selected.
    anchor: usize,
    head: usize,
}

impl Line {
    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn set(&mut self, text: &str) {
        self.text = text.to_string();
        (self.anchor, self.head) = (0, self.text.len());
    }

    fn move_to(&mut self, i: usize, extend: bool) {
        self.head = i;
        if !extend {
            self.anchor = i;
        }
    }

    /// Replace `range` with `new`, leaving the cursor after it. Line breaks become spaces.
    fn replace(&mut self, range: Range<usize>, new: &str) {
        let clean: String =
            new.trim_end_matches(['\r', '\n']).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        self.text.replace_range(range.clone(), &clean);
        self.move_to(range.start + clean.len(), false);
    }

    fn left(&self) -> usize {
        self.text[..self.head].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
    }

    fn right(&self) -> usize {
        self.text[self.head..].graphemes(true).next().map_or(self.text.len(), |g| self.head + g.len())
    }

    fn word_left(&self) -> usize {
        let starts = self.text[..self.head].split_word_bound_indices();
        starts.filter(|(_, w)| !w.trim().is_empty()).map(|(i, _)| i).next_back().unwrap_or(0)
    }

    fn word_right(&self) -> usize {
        let mut words = self.text[self.head..].split_word_bound_indices().skip_while(|(_, w)| w.trim().is_empty());
        words.next().map_or(self.text.len(), |(i, w)| self.head + i + w.len())
    }

    /// Delete the selection, or up to `to` when nothing is selected.
    fn delete(&mut self, to: usize) {
        let sel = self.selection();
        let range = if sel.is_empty() { to.min(self.head)..to.max(self.head) } else { sel };
        self.replace(range, "");
    }

    fn word_at(&self, i: usize) -> Range<usize> {
        self.text
            .split_word_bound_indices()
            .map(|(s, w)| s..s + w.len())
            .find(|r| r.contains(&i))
            .unwrap_or(self.text.len()..self.text.len())
    }

    fn utf16(&self, byte: usize) -> usize {
        self.text[..byte].encode_utf16().count()
    }

    fn byte(&self, utf16: usize) -> usize {
        let mut n = 0;
        for (i, c) in self.text.char_indices() {
            if n >= utf16 {
                return i;
            }
            n += c.len_utf16();
        }
        self.text.len()
    }
}

pub struct TextField {
    line: Line,
    placeholder: SharedString,
    focus: FocusHandle,
    /// Text being composed by an input method.
    marked: Option<Range<usize>>,
    selecting: bool,
    layout: Option<(ShapedLine, Bounds<Pixels>, Pixels)>,
}

impl EventEmitter<Changed> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    pub fn new(text: &str, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let mut line = Line::default();
        line.set(text);
        Self {
            line,
            placeholder: placeholder.into(),
            focus: cx.focus_handle(),
            marked: None,
            selecting: false,
            layout: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.line.text
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(Changed);
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let l = &mut self.line;
        // Word-wise with either modifier: people come from different systems.
        let word = m.control || m.alt;
        let mut edited = false;
        match ks.key.as_str() {
            "left" if l.anchor != l.head && !m.shift && !word => l.move_to(l.selection().start, false),
            "right" if l.anchor != l.head && !m.shift && !word => l.move_to(l.selection().end, false),
            "left" => l.move_to(if word { l.word_left() } else { l.left() }, m.shift),
            "right" => l.move_to(if word { l.word_right() } else { l.right() }, m.shift),
            "home" => l.move_to(0, m.shift),
            "end" => l.move_to(l.text.len(), m.shift),
            "backspace" => {
                l.delete(if word { l.word_left() } else { l.left() });
                edited = true;
            }
            "delete" => {
                l.delete(if word { l.word_right() } else { l.right() });
                edited = true;
            }
            "a" if m.control => (l.anchor, l.head) = (0, l.text.len()),
            "u" if m.control && !m.shift => {
                l.replace(0..l.head, "");
                edited = true;
            }
            "c" | "x" if m.control => {
                let sel = l.selection();
                if !sel.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(l.text[sel.clone()].to_string()));
                    if ks.key == "x" {
                        l.replace(sel, "");
                        edited = true;
                    }
                }
            }
            "v" if m.control => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    l.replace(l.selection(), &text);
                    edited = true;
                }
            }
            // Text arrives through the input handler, so IME and dead keys work.
            _ => return,
        }
        cx.stop_propagation();
        if edited { self.changed(cx) } else { cx.notify() }
    }

    fn index_at(&self, pos: Point<Pixels>) -> usize {
        let Some((line, bounds, scroll)) = &self.layout else { return 0 };
        if self.line.text.is_empty() { 0 } else { line.closest_index_for_x(pos.x - bounds.left() + *scroll) }
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        let i = self.index_at(ev.position);
        match ev.click_count {
            1 => {
                self.selecting = true;
                self.line.move_to(i, ev.modifiers.shift);
            }
            2 => {
                let w = self.line.word_at(i);
                (self.line.anchor, self.line.head) = (w.start, w.end);
            }
            _ => (self.line.anchor, self.line.head) = (0, self.line.text.len()),
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && ev.pressed_button == Some(MouseButton::Left) {
            self.line.move_to(self.index_at(ev.position), true);
            cx.notify();
        }
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.line.byte(range.start)..self.line.byte(range.end);
        actual.replace(self.line.utf16(r.start)..self.line.utf16(r.end));
        Some(self.line.text[r].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let s = self.line.selection();
        Some(UTF16Selection {
            range: self.line.utf16(s.start)..self.line.utf16(s.end),
            reversed: self.line.head < self.line.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.line.utf16(r.start)..self.line.utf16(r.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|r| self.line.byte(r.start)..self.line.byte(r.end));
        let range = range.or(self.marked.take()).unwrap_or_else(|| self.line.selection());
        self.line.replace(range, text);
        self.changed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|r| self.line.byte(r.start)..self.line.byte(r.end));
        let range = range.or(self.marked.take()).unwrap_or_else(|| self.line.selection());
        let start = range.start;
        self.line.replace(range, text);
        self.marked = (self.line.head > start).then_some(start..self.line.head);
        self.changed(cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, _, scroll) = self.layout.as_ref()?;
        let x = |i| bounds.left() + line.x_for_index(self.line.byte(i)) - *scroll;
        Some(Bounds::from_corners(point(x(range.start), bounds.top()), point(x(range.end), bounds.bottom())))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.line.utf16(self.index_at(p)))
    }
}

impl Render for TextField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("text-field")
            .key_context("TextField")
            .track_focus(&self.focus)
            .w_full()
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .child(LineElement(cx.entity()))
    }
}

struct LineElement(Entity<TextField>);

struct LinePaint {
    line: ShapedLine,
    scroll: Pixels,
    cursor: PaintQuad,
    selection: Option<PaintQuad>,
}

impl IntoElement for LineElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for LineElement {
    type RequestLayoutState = ();
    type PrepaintState = LinePaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> LinePaint {
        let skin = app::skin(cx);
        let field = self.0.read(cx);
        let l = &field.line;
        let style = window.text_style();
        let (text, color): (SharedString, _) = if l.text.is_empty() {
            (field.placeholder.clone(), skin.faint)
        } else {
            (l.text.clone().into(), style.color)
        };
        let run = |len, underline| TextRun {
            len,
            font: style.font(),
            color,
            background_color: None,
            underline,
            strikethrough: None,
        };
        let runs: Vec<TextRun> = match &field.marked {
            Some(m) => {
                let line = UnderlineStyle { color: Some(color), thickness: px(1.0), wavy: false };
                vec![run(m.start, None), run(m.len(), Some(line)), run(text.len() - m.end, None)]
            }
            None => vec![run(text.len(), None)],
        };
        let runs: Vec<TextRun> = runs.into_iter().filter(|r| r.len > 0).collect();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(text, font_size, &runs, None);

        // Keep the cursor in view when the text is longer than the field.
        let head = if l.text.is_empty() { px(0.0) } else { line.x_for_index(l.head) };
        let room = bounds.size.width - px(2.0);
        let mut scroll = field.layout.as_ref().map_or(px(0.0), |(_, _, s)| *s);
        scroll = scroll.min(head).max(head - room).min((line.width - room).max(px(0.0))).max(px(0.0));

        let x = |v: Pixels| bounds.left() + v - scroll;
        let sel = l.selection();
        let selection = (!sel.is_empty()).then(|| {
            let (a, b) = (x(line.x_for_index(sel.start)), x(line.x_for_index(sel.end)));
            fill(
                Bounds::from_corners(point(a, bounds.top()), point(b, bounds.bottom())),
                gpui::Hsla { a: 0.3, ..skin.accent },
            )
        });
        let h = (font_size * 1.25).min(bounds.size.height);
        let top = bounds.top() + (bounds.size.height - h) / 2.0;
        let cursor = fill(Bounds::new(point(x(head), top), size(px(1.5), h)), skin.accent);
        LinePaint { line, scroll, cursor, selection }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        data: &mut LinePaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.0.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            if let Some(s) = data.selection.take() {
                window.paint_quad(s);
            }
            let origin = point(bounds.left() - data.scroll, bounds.top());
            // Not `window.line_height()`: GPUI loses the text style when it paints overlays.
            let _ = data.line.paint(origin, bounds.size.height, window, cx);
            if focus.is_focused(window) {
                window.paint_quad(data.cursor.clone());
            }
        });
        let layout = (data.line.clone(), bounds, data.scroll);
        self.0.update(cx, |f, _| f.layout = Some(layout));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` is the cursor, `[` the other end of the selection.
    fn line(s: &str) -> Line {
        let head = s.replace('[', "").find('|').unwrap();
        let anchor = s.replace('|', "").find('[').unwrap_or(head);
        Line { text: s.replace(['|', '['], ""), anchor, head }
    }

    fn show(l: &Line) -> String {
        let mut s = l.text.clone();
        s.insert(l.head, '|');
        if l.anchor != l.head {
            s.insert(if l.anchor > l.head { l.anchor + 1 } else { l.anchor }, '[');
        }
        s
    }

    #[test]
    fn movement_is_by_grapheme_and_word() {
        let l = line("e\u{301}🇧🇷| foo-bar  baz");
        assert_eq!(l.left(), "e\u{301}".len());
        assert_eq!(line("a👩‍👩‍👧|").left(), 1);
        assert_eq!(line("|👩‍👩‍👧b").right(), "👩‍👩‍👧".len());
        assert_eq!(line("one two  |").word_left(), 4);
        assert_eq!(line("|  one two").word_right(), 5);
        assert_eq!(line("|").word_right(), 0);
        assert_eq!(line("|").left(), 0);
        assert_eq!(line("x|").right(), 1);
    }

    #[test]
    fn editing() {
        let mut l = line("hello [big| world");
        l.replace(l.selection(), "small\nand\ttidy\n");
        assert_eq!(show(&l), "hello small and tidy| world");
        let mut l = line("one two|");
        l.delete(l.word_left());
        assert_eq!(show(&l), "one |");
        let mut l = line("a|b[c");
        l.delete(l.left());
        assert_eq!(show(&l), "a|c", "deleting removes the selection first");
        l.set("new");
        assert_eq!(show(&l), "[new|", "set text is selected, ready to be replaced");
    }

    #[test]
    fn word_under_the_mouse() {
        let l = line("git commit|");
        assert_eq!(l.word_at(5), 4..10);
        assert_eq!(l.word_at(3), 3..4);
        assert_eq!(l.word_at(99), 10..10);
    }

    #[test]
    fn utf16_offsets() {
        let l = line("a😀ç|");
        assert_eq!(l.utf16(l.text.len()), 4);
        assert_eq!(l.byte(3), 5);
        assert_eq!(l.byte(4), 7);
        assert_eq!(l.byte(99), 7);
    }
}
