//! Drawing the window: frame, title bar, panes and whatever floats above them.

use crate::app;
use crate::bindings::Action;
use crate::config::{Decorations as DecorationsMode, Side, SidebarMode};
use crate::panes::{Axis, Dir, Node, Rect};
use crate::sidebar::DraggedTab;
use crate::skin::Skin;
use crate::ui;
use crate::workspace::{Dialog, Overlay, Workspace};
use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Decorations, Div, DragMoveEvent, ElementId, EntityId, FontWeight,
    HitboxBehavior, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ResizeEdge, Size,
    Stateful, Window, WindowControlArea, canvas, deferred, div, prelude::*, px,
};

pub const TITLE_BAR: f32 = 42.0;
/// Room around the window for its shadow and resize handles when we draw the frame.
const SHADOW: f32 = 12.0;
const ROUNDING: f32 = 12.0;

/// Whether accela draws the window buttons, on this system and right now.
fn owns_buttons(mode: DecorationsMode, window: &Window) -> bool {
    if mode == DecorationsMode::System {
        return false;
    }
    cfg!(windows) || matches!(window.window_decorations(), Decorations::Client { .. })
}

fn resize_edge(pos: Point<Pixels>, size: Size<Pixels>) -> Option<ResizeEdge> {
    // The grab area reaches a little into the window: a 1px target is no target.
    let (m, corner) = (px(SHADOW + 2.0), px(SHADOW + 14.0));
    let (left, right) = (pos.x < m, pos.x > size.width - m);
    let (top, bottom) = (pos.y < m, pos.y > size.height - m);
    if !(left || right || top || bottom) {
        return None;
    }
    let (near_l, near_r) = (pos.x < corner, pos.x > size.width - corner);
    let (near_t, near_b) = (pos.y < corner, pos.y > size.height - corner);
    Some(match (near_t, near_b, near_l, near_r) {
        (true, _, true, _) => ResizeEdge::TopLeft,
        (true, _, _, true) => ResizeEdge::TopRight,
        (_, true, true, _) => ResizeEdge::BottomLeft,
        (_, true, _, true) => ResizeEdge::BottomRight,
        _ if top => ResizeEdge::Top,
        _ if bottom => ResizeEdge::Bottom,
        _ if left => ResizeEdge::Left,
        _ => ResizeEdge::Right,
    })
}

fn edge_cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// The window's outline: rounded corners, shadow and resize handles where the window
/// manager leaves them to us, nothing where it doesn't.
fn frame(content: Div, skin: &Skin, window: &mut Window) -> AnyElement {
    let Decorations::Client { tiling } = window.window_decorations() else {
        window.set_client_inset(px(0.0));
        return content.size_full().into_any_element();
    };
    window.set_client_inset(px(SHADOW));
    let (t, b, l, r) = (!tiling.top, !tiling.bottom, !tiling.left, !tiling.right);
    let round = |d: Div| {
        d.when(t && l, |d| d.rounded_tl(px(ROUNDING)))
            .when(t && r, |d| d.rounded_tr(px(ROUNDING)))
            .when(b && l, |d| d.rounded_bl(px(ROUNDING)))
            .when(b && r, |d| d.rounded_br(px(ROUNDING)))
    };
    let handles = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        |bounds, hitbox, window, _| {
            if let Some(edge) = resize_edge(window.mouse_position(), bounds.size) {
                window.set_cursor_style(edge_cursor(edge), &hitbox);
            }
        },
    );
    div()
        .id("frame")
        .size_full()
        .when(t, |d| d.pt(px(SHADOW)))
        .when(b, |d| d.pb(px(SHADOW)))
        .when(l, |d| d.pl(px(SHADOW)))
        .when(r, |d| d.pr(px(SHADOW)))
        // The cursor shape depends on where the pointer is over the edges.
        .on_mouse_move(|ev, window, _| {
            if resize_edge(ev.position, window.viewport_size()).is_some() {
                window.refresh();
            }
        })
        .on_mouse_down(MouseButton::Left, |ev, window, cx| {
            if let Some(edge) = resize_edge(ev.position, window.viewport_size()) {
                window.start_window_resize(edge);
                cx.stop_propagation();
            }
        })
        .child(
            round(content)
                .size_full()
                .border_1()
                .border_color(skin.border_strong)
                .when(!tiling.is_tiled(), |d| d.shadow(skin.window_shadow())),
        )
        .child(handles.absolute().inset_0())
        .into_any_element()
}

/// The direction from the middle of `b` that `p` leans to: which half a drop lands on.
fn side_of(p: Point<Pixels>, b: Bounds<Pixels>) -> Dir {
    let x = f32::from(p.x - b.origin.x) / f32::from(b.size.width).max(1.0) - 0.5;
    let y = f32::from(p.y - b.origin.y) / f32::from(b.size.height).max(1.0) - 0.5;
    match (x.abs() >= y.abs(), x < 0.0, y < 0.0) {
        (true, true, _) => Dir::Left,
        (true, false, _) => Dir::Right,
        (false, _, true) => Dir::Up,
        (false, _, false) => Dir::Down,
    }
}

impl Workspace {
    /// Make an area move the window, like a title bar does.
    pub(crate) fn drag_area(&self, area: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        if cfg!(windows) {
            // Windows does it all: moving, double click, snapping, the system menu.
            return area.window_control_area(WindowControlArea::Drag);
        }
        area.on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, ev: &MouseDownEvent, window, _| {
                if ev.click_count == 2 {
                    window.zoom_window();
                } else {
                    this.title_pressed = true;
                }
            }),
        )
        .on_mouse_down(MouseButton::Right, |ev, window, _| window.show_window_menu(ev.position))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.title_pressed = false))
        .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, _| {
            // Only when the pointer moves: a plain click must not start a drag.
            if std::mem::take(&mut this.title_pressed) && ev.pressed_button == Some(MouseButton::Left) {
                window.start_window_move();
            }
        }))
    }

    fn window_buttons(&self, skin: &Skin, window: &Window) -> Div {
        let controls = window.window_controls();
        let maximized = window.is_maximized();
        type Press = fn(&mut Window);
        let all: [(&'static str, &'static str, WindowControlArea, bool, Press); 3] = [
            ("minimize", "window-minimize", WindowControlArea::Min, controls.minimize, |w| w.minimize_window()),
            (
                "maximize",
                if maximized { "window-restore" } else { "window-maximize" },
                WindowControlArea::Max,
                controls.maximize,
                |w| w.zoom_window(),
            ),
            ("close", "window-close", WindowControlArea::Close, true, |w| w.remove_window()),
        ];
        let red: Hsla = gpui::rgb(0xe5484d).into();
        let (hover, text) = (skin.selected, skin.text);
        let buttons = all.into_iter().filter(|(_, _, _, on, _)| *on).map(move |(id, icon, area, _, press)| {
            let close = area == WindowControlArea::Close;
            let button = div()
                .id(id)
                .group(id)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(area)
                .hover(move |s| s.bg(if close { red } else { hover }))
                .child(ui::icon(icon, 24.0, text).when(close, |i| i.group_hover(id, |s| s.text_color(gpui::white()))));
            if cfg!(windows) {
                // Full height and flush with the corner, as everywhere else on Windows.
                button.w(px(46.0)).h_full()
            } else {
                button
                    .size(px(28.0))
                    .rounded_full()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        if close {
                            window.dispatch_action(Box::new(crate::CloseWindow), cx);
                        } else {
                            press(window);
                        }
                    })
            }
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .h_full()
            .when(!cfg!(windows), |d| d.gap(px(4.0)).pr(px(8.0)))
            .children(buttons)
    }

    fn render_title_bar(&self, skin: &Skin, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hidden = self.sidebar.mode == SidebarMode::Hidden;
        let tab = self.tabs.active();
        let info = tab.and_then(|t| self.info(t.focused, cx)).cloned().unwrap_or_default();
        let press =
            |action: Action| cx.listener(move |this, _: &gpui::ClickEvent, window, cx| this.run(action, window, cx));
        // Don't let a click on a button start moving the window.
        let still = |b: Stateful<Div>| b.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let tool = |id: &'static str, icon: &'static str, tip: &'static str, action: Action| {
            still(ui::icon_button(id, icon, skin)).tooltip(ui::tip(tip, Some(action))).on_click(press(action))
        };
        let place = div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(8.0))
            .children(info.host.clone().map(|h| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.0))
                    .text_color(skin.warn)
                    .child(ui::icon("server", 13.0, skin.warn))
                    .child(h)
            }))
            .child(div().truncate().text_color(skin.muted).child(info.path()))
            .children(info.branch.clone().map(|b| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.0))
                    .max_w(px(220.0))
                    .text_color(skin.faint)
                    .child(ui::icon("git-branch", 12.0, skin.faint))
                    .child(div().min_w_0().truncate().child(b))
            }));
        let zoomed = tab.is_some_and(|t| t.zoomed);
        // With the sidebar hidden, this is the only thing that says which tab this is.
        let which = tab.filter(|_| hidden).map(|t| {
            let position = self.tabs.index(t.id).map_or(0, |i| i + 1);
            let count = self.tabs.list().len();
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .pr(px(10.0))
                .child(
                    div().max_w(px(240.0)).truncate().font_weight(FontWeight::MEDIUM).child(self.tab_title(t.id, cx)),
                )
                .when(count > 1, |d| {
                    d.child(
                        still(div().id("tab-count"))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .bg(skin.hover)
                            .text_size(px(11.0))
                            .text_color(skin.muted)
                            .cursor_pointer()
                            .child(format!("{position}/{count}"))
                            .on_click(press(Action::SwitchTab)),
                    )
                })
        });
        let free = self.overlay.is_none();
        let news = !self.badges.is_empty();
        let bar = div()
            .id("title-bar")
            .flex_none()
            .h(px(TITLE_BAR))
            .w_full()
            .flex()
            .items_center()
            .pl(px(14.0))
            .gap(px(2.0))
            .when(hidden, |d| {
                d.pl(px(8.0))
                    .child(
                        div()
                            .relative()
                            .child(tool("show-sidebar", "panel-left", "Show the sidebar", Action::HideSidebar))
                            // Something happened in a tab that can't be seen.
                            .when(news, |d| {
                                let dot = div().absolute().top(px(3.0)).right(px(3.0)).size(px(6.0));
                                d.child(dot.rounded_full().bg(skin.accent))
                            }),
                    )
                    .child(div().w(px(8.0)))
            })
            .children(which)
            .child(div().flex_1().min_w_0().h_full().flex().items_center().child(place))
            .when(free, |d| {
                d.when(zoomed, |d| d.child(tool("unzoom", "minimize-pane", "Show every pane", Action::ZoomPane)))
                    .child(tool("split-right", "split-right", "Split right", Action::SplitRight))
                    .child(tool("split-down", "split-down", "Split down", Action::SplitDown))
                    .child(tool("palette", "command", "Command palette", Action::Palette))
            })
            .child(div().w(px(6.0)));
        let bar = self.drag_area(bar, cx);
        if owns_buttons(self.decorations, window) { bar.child(self.window_buttons(skin, window)) } else { bar }
    }

    fn on_divider_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = &self.divider_drag else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.divider_drag = None;
            return;
        }
        let b = self.body_bounds.get();
        let area = Rect { x: b.origin.x.into(), y: b.origin.y.into(), w: b.size.width.into(), h: b.size.height.into() };
        let pos = (f32::from(ev.position.x), f32::from(ev.position.y));
        if let Some(tab) = self.tabs.active_mut()
            && tab.root.drag_divider(path, area, pos)
        {
            cx.notify();
        }
    }

    fn render_pane(&self, id: EntityId, alone: bool, skin: &Skin, window: &Window, cx: &mut Context<Self>) -> Div {
        let config = app::config(cx);
        let Some(view) = self.view(id) else { return div() };
        let active = self.current(window, cx) == Some(id);
        let radius = px(config.pane_radius);
        let border = match (alone, active) {
            (false, true) => Hsla { a: 0.65, ..skin.accent },
            _ => skin.border,
        };
        let broadcast = self.tabs.active().is_some_and(|t| t.broadcast);
        let hint = self.drop_hint.filter(|(pane, _)| *pane == id).map(|(_, side)| {
            let half = div()
                .absolute()
                .rounded(radius)
                .bg(Hsla { a: 0.22, ..skin.accent })
                .border_2()
                .border_color(skin.accent);
            match side {
                Dir::Left => half.top_0().left_0().w_1_2().h_full(),
                Dir::Right => half.top_0().right_0().w_1_2().h_full(),
                Dir::Up => half.top_0().left_0().w_full().h_1_2(),
                Dir::Down => half.bottom_0().left_0().w_full().h_1_2(),
            }
        });
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded(radius)
            .when(config.pane_gap > 0.0 || !alone, |d| d.border_1().border_color(border))
            .child(view.clone())
            .when(!alone && !active && config.dim_inactive > 0.0, |d| {
                d.child(div().absolute().inset_0().rounded(radius).bg(Hsla { a: config.dim_inactive, ..skin.chrome }))
            })
            .when(broadcast, |d| {
                d.child(div().absolute().top(px(8.0)).right(px(12.0)).child(ui::icon("broadcast", 14.0, skin.warn)))
            })
            .children(hint)
            .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DraggedTab>, _, cx| {
                let inside = ev.bounds.contains(&ev.event.position);
                let own = this.tabs.with_pane(id).is_some_and(|t| t.id == ev.drag(cx).id);
                let hint = (inside && !own).then(|| (id, side_of(ev.event.position, ev.bounds)));
                if hint != this.drop_hint && (inside || this.drop_hint.is_some_and(|(p, _)| p == id)) {
                    this.drop_hint = hint;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(move |this, tab: &DraggedTab, window, cx| {
                if let Some((pane, side)) = this.drop_hint.take() {
                    this.merge_tab(tab.id, pane, side, window, cx);
                }
            }))
    }

    fn render_node(
        &self,
        node: &Node<EntityId>,
        path: &mut Vec<bool>,
        skin: &Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (axis, ratio, a, b) = match node {
            Node::Leaf(id) => return self.render_pane(*id, path.is_empty(), skin, window, cx),
            Node::Split { axis, ratio, a, b } => (*axis, *ratio, a, b),
        };
        let mut side = |node: &Node<EntityId>, second: bool, cx: &mut Context<Self>| {
            path.push(second);
            let child = self.render_node(node, path, skin, window, cx);
            path.pop();
            // Shares of what's left after the divider, whatever its width.
            let mut d = div().flex_basis(px(0.0)).min_w_0().min_h_0().child(child);
            d.style().flex_grow = Some(if second { 1.0 - ratio } else { ratio });
            if axis == Axis::Row { d.h_full() } else { d.w_full() }
        };
        let (first, second) = (side(a, false, cx), side(b, true, cx));
        let gap = app::state(cx).config.pane_gap;
        let my_path = path.clone();
        let dragging = self.divider_drag.as_ref() == Some(&my_path);
        let grip = div()
            .id(ElementId::Name(format!("divider-{my_path:?}").into()))
            .group("divider")
            .relative()
            .flex_none()
            .child({
                // Easy to grab even when the gap is thin.
                let area = div().absolute().flex().items_center().justify_center();
                let line = div()
                    .rounded_full()
                    .group_hover("divider", |s| s.bg(skin.accent))
                    .when(dragging, |d| d.bg(skin.accent));
                if axis == Axis::Row {
                    area.top_0().h_full().left(px(-3.0)).right(px(-3.0)).child(line.w(px(2.0)).h(px(48.0)))
                } else {
                    area.left_0().w_full().top(px(-3.0)).bottom(px(-3.0)).child(line.h(px(2.0)).w(px(48.0)))
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count == 2 {
                        if let Some(t) = this.tabs.active_mut() {
                            t.root.equalize();
                        }
                    } else {
                        this.divider_drag = Some(my_path.clone());
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let gap = px(gap.max(1.0));
        let d = div().size_full().flex();
        match axis {
            Axis::Row => {
                d.flex_row().child(first).child(grip.w(gap).h_full().cursor(CursorStyle::ResizeLeftRight)).child(second)
            }
            Axis::Column => {
                d.flex_col().child(first).child(grip.h(gap).w_full().cursor(CursorStyle::ResizeUpDown)).child(second)
            }
        }
    }

    fn render_dialog(&self, d: &Dialog, skin: &Skin, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mono = app::state(cx).config.font_family.clone();
        ui::sheet(skin, px(440.0))
            .track_focus(&d.focus)
            .key_context("Dialog")
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "enter" | "kp_enter" | "y" => this.answer_dialog(true, window, cx),
                    "escape" | "n" => this.answer_dialog(false, window, cx),
                    _ => {}
                }
                cx.stop_propagation();
            }))
            .p(px(20.0))
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(ui::icon(d.icon, 18.0, skin.warn))
                    .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(d.title.clone())),
            )
            .child(div().text_color(skin.muted).child(d.text.clone()))
            .children(d.detail.clone().map(|text| {
                div()
                    .id("detail")
                    .max_h(px(180.0))
                    .overflow_y_scroll()
                    .p(px(10.0))
                    .rounded(px(7.0))
                    .bg(skin.panel)
                    .border_1()
                    .border_color(skin.border)
                    .font_family(mono)
                    .text_size(px(12.0))
                    .child(text)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .pt(px(4.0))
                    .child(
                        ui::button("cancel", "Cancel", false, skin)
                            .on_click(cx.listener(|this, _, window, cx| this.answer_dialog(false, window, cx))),
                    )
                    .child(
                        ui::button("confirm", d.confirm.clone(), true, skin)
                            .on_click(cx.listener(|this, _, window, cx| this.answer_dialog(true, window, cx))),
                    ),
            )
    }

    fn render_overlay(&self, skin: &Skin, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let overlay = self.overlay.as_ref()?;
        // The palette hangs from the top; the rest sits in the middle over a dimmed window.
        let (top, scrim, body) = match overlay {
            Overlay::Palette { view, .. } => (true, false, view.clone().into_any_element()),
            Overlay::Settings { view, .. } => (false, true, view.clone().into_any_element()),
            Overlay::Dialog(d) => (false, true, self.render_dialog(d, skin, cx).into_any_element()),
        };
        let shade = gpui::hsla(0.0, 0.0, 0.0, if skin.dark { 0.45 } else { 0.25 });
        // Not `deferred`: it's drawn after the rest anyway, and what's inside (dropdowns)
        // needs to defer itself. The title bar is only dimmed, so that the window can still
        // be moved, minimized and closed while a sheet is open.
        let sheet = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .top(px(if scrim { TITLE_BAR } else { 0.0 }))
            .flex()
            .flex_col()
            .items_center()
            .p(px(24.0))
            .when(top, |d| d.pt(px(TITLE_BAR + 24.0)))
            .when(!top, |d| d.justify_center())
            .when(scrim, |d| d.bg(shade).occlude())
            .child(body);
        let dimmed_title = scrim.then(|| div().absolute().top_0().left_0().right_0().h(px(TITLE_BAR)).bg(shade));
        Some(div().absolute().inset_0().children(dimmed_title).child(sheet))
    }

    fn render_toasts(&self, skin: &Skin) -> impl IntoElement + use<> {
        let toasts = self.toasts.iter().map(|t| {
            div()
                .flex()
                .items_center()
                .gap(px(9.0))
                .max_w(px(460.0))
                .px(px(13.0))
                .py(px(9.0))
                .rounded(px(9.0))
                .bg(skin.raised)
                .border_1()
                .border_color(skin.border_strong)
                .shadow(skin.shadow())
                .child(ui::icon(t.icon, 15.0, if t.icon == "circle-alert" { skin.warn } else { skin.accent }))
                .child(div().min_w_0().child(t.text.clone()))
        });
        deferred(
            div()
                .absolute()
                .bottom(px(20.0))
                .right(px(20.0))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(8.0))
                .children(toasts),
        )
        .with_priority(3)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let config = app::config(cx);
        let skin = app::skin(cx);
        self.track_focus(window, cx);
        let sliding = self.sliding(window);
        if self.drop_hint.is_some() && !cx.has_active_drag() {
            self.drop_hint = None;
        }

        let body = match self.tabs.active() {
            Some(t) if t.zoomed => self.render_pane(t.focused, true, &skin, window, cx),
            Some(t) => self.render_node(&t.root, &mut Vec::new(), &skin, window, cx),
            None => div(),
        };
        if let Some(t) = self.tabs.active() {
            for v in t.root.leaves().into_iter().filter_map(|id| self.view(id)) {
                v.read(cx).hold_size(sliding);
            }
        }
        let bounds_cell = self.body_bounds.clone();
        let gap = px(config.pane_gap);
        let left = config.sidebar_side == Side::Left;
        let sidebar_shown = self.sidebar.mode != SidebarMode::Hidden;
        let content =
            div().flex_1().min_w_0().h_full().flex().flex_col().child(self.render_title_bar(&skin, window, cx)).child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .pb(gap)
                    // The sidebar already leaves room on its side.
                    .when(!(sidebar_shown && left), |d| d.pl(gap))
                    .when(!(sidebar_shown && !left), |d| d.pr(gap))
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .child(
                                gpui::canvas(move |b, _, _| bounds_cell.set(b), |_, _, _, _| {}).absolute().inset_0(),
                            )
                            .child(body),
                    ),
            );
        let sidebar = self.render_sidebar(&skin, window, cx);
        let row = div().size_full().flex().flex_row();
        let row = if left { row.child(sidebar).child(content) } else { row.child(content).child(sidebar) };
        let chrome = Hsla { a: config.opacity, ..skin.chrome };

        let main = div()
            .relative()
            .bg(chrome)
            .overflow_hidden()
            .font_family(config.ui_font.clone())
            .text_size(px(config.ui_font_size))
            .line_height(gpui::relative(1.35))
            .text_color(skin.text)
            .cursor(CursorStyle::Arrow)
            .child(row)
            .children(self.render_menu(&skin, cx))
            .children(self.render_overlay(&skin, cx))
            .child(self.render_toasts(&skin));
        div()
            .size_full()
            .capture_key_down(cx.listener(Self::on_key))
            // The sidebar shows tab numbers while Alt is held.
            .on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify()))
            .on_action(cx.listener(|this, _: &crate::CloseWindow, window, cx| this.request_close(window, cx)))
            .on_mouse_move(cx.listener(|this, ev, window, cx| {
                this.on_divider_move(ev, window, cx);
                this.on_edge_move(ev, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.divider_drag.take().is_some() {
                        app::save_session_soon(cx);
                    }
                    this.end_edge_drag(cx);
                    this.title_pressed = false;
                }),
            )
            .child(frame(main, &skin, window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn edges_and_corners() {
        let s = size(px(800.0), px(600.0));
        let at = |x: f32, y: f32| resize_edge(point(px(x), px(y)), s);
        assert_eq!(at(400.0, 300.0), None);
        assert_eq!(at(400.0, 3.0), Some(ResizeEdge::Top));
        assert_eq!(at(2.0, 300.0), Some(ResizeEdge::Left));
        assert_eq!(at(798.0, 300.0), Some(ResizeEdge::Right));
        assert_eq!(at(400.0, 599.0), Some(ResizeEdge::Bottom));
        assert_eq!(at(20.0, 5.0), Some(ResizeEdge::TopLeft), "corners are generous");
        assert_eq!(at(790.0, 580.0), Some(ResizeEdge::BottomRight));
        assert_eq!(at(20.0, 20.0), None, "but don't steal clicks from the content");
    }

    #[test]
    fn dropping_picks_the_nearest_side() {
        let b = Bounds::new(point(px(100.0), px(100.0)), size(px(400.0), px(200.0)));
        let at = |x: f32, y: f32| side_of(point(px(x), px(y)), b);
        assert_eq!(at(110.0, 200.0), Dir::Left);
        assert_eq!(at(490.0, 190.0), Dir::Right);
        assert_eq!(at(300.0, 110.0), Dir::Up);
        assert_eq!(at(310.0, 295.0), Dir::Down);
    }
}
