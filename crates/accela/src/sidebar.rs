//! The sidebar: tabs and groups, top to bottom. Three widths: full, icons only, hidden.

use crate::app;
use crate::bindings::Action;
use crate::chrome::TITLE_BAR;
use crate::config::{Side, SidebarMode};
use crate::menu::Menu;
use crate::skin::Skin;
use crate::tabs::{Group, GroupId, Place, Tab, TabId};
use crate::terminal::Status;
use crate::ui;
use crate::workspace::{Badge, RAIL_SNAP, RAIL_WIDTH, RenameTarget, Workspace};
use accela_vt::ProgressState;
use gpui::{
    AnyElement, ClickEvent, Context, CursorStyle, Div, EntityId, FontWeight, Hsla, MouseButton, MouseDownEvent,
    MouseMoveEvent, SharedString, Stateful, Window, div, prelude::*, px, relative,
};

/// A tab being dragged.
#[derive(Clone)]
pub struct DraggedTab {
    pub id: TabId,
    index: usize,
    title: SharedString,
    icon: &'static str,
}

/// A group header being dragged.
#[derive(Clone)]
struct DraggedGroup {
    id: GroupId,
    name: SharedString,
}

/// What follows the pointer while dragging.
struct Ghost {
    icon: &'static str,
    text: SharedString,
    at: gpui::Point<gpui::Pixels>,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = app::skin(cx);
        let config = app::config(cx);
        div().pl(self.at.x + px(8.0)).pt(self.at.y - px(12.0)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(6.0))
                .max_w(px(220.0))
                .rounded(px(8.0))
                .bg(skin.raised)
                .border_1()
                .border_color(skin.accent)
                .shadow(skin.shadow())
                .font_family(config.ui_font.clone())
                .text_size(px(config.ui_font_size))
                .text_color(skin.text)
                .child(ui::icon(self.icon, 14.0, skin.accent))
                .child(div().truncate().child(self.text.clone())),
        )
    }
}

impl Workspace {
    // ---- the edge ----

    pub(crate) fn on_edge_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sidebar.drag {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            return self.end_edge_drag(cx);
        }
        let inset = window.client_inset().unwrap_or_default();
        let x = match app::state(cx).config.sidebar_side {
            Side::Left => ev.position.x - inset,
            Side::Right => window.viewport_size().width - inset - ev.position.x,
        };
        let x = f32::from(x);
        self.sidebar.mode = if x < RAIL_SNAP { SidebarMode::Rail } else { SidebarMode::Expanded };
        if x >= RAIL_SNAP {
            self.sidebar.width = x.clamp(160.0, 480.0).round();
        }
        cx.notify();
    }

    pub(crate) fn end_edge_drag(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.sidebar.drag) {
            let (mode, width) = (self.sidebar.mode, self.sidebar.width);
            self.remember("sidebar_width", width.to_string(), cx);
            self.remember("sidebar", mode.name().to_string(), cx);
            cx.notify();
        }
    }

    // ---- drawing ----

    pub(crate) fn render_sidebar(&self, skin: &Skin, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let width = self.sidebar_width();
        if width < 1.0 {
            return div().into_any_element();
        }
        // By mode, not by width: a name can be typed while the sidebar is still opening.
        let rail = self.sidebar.mode == SidebarMode::Rail;
        let left = app::state(cx).config.sidebar_side == Side::Left;
        // The content keeps its final width and is uncovered by the slide.
        let inner = if rail { RAIL_WIDTH } else { self.sidebar.width };
        let edge = div()
            .id("sidebar-edge")
            .group("edge")
            .absolute()
            .top_0()
            .h_full()
            .w(px(8.0))
            .map(|d| if left { d.right(px(-4.0)) } else { d.left(px(-4.0)) })
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .h_full()
                    .w(px(2.0))
                    .when(self.sidebar.drag, |d| d.bg(skin.accent))
                    .group_hover("edge", |s| s.bg(Hsla { a: 0.6, ..skin.accent })),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count == 2 {
                        this.choose_sidebar(SidebarMode::Rail, cx);
                    } else {
                        this.sidebar.drag = true;
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let (rows, active) = self.render_list(rail, skin, window, cx);
        // Bring the active tab into view when it changes, and only then: scrolling is free.
        let now = self.tabs.active_id().zip(active);
        if let Some((_, row)) = now
            && self.sidebar.revealed.replace(now) != now
        {
            self.sidebar.scroll.scroll_to_item(row);
        }
        let list = div()
            .id("tabs")
            .flex_shrink()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.sidebar.scroll)
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(8.0))
            .children(rows);
        let drop_bg = Hsla { a: 0.12, ..skin.accent };
        // Under the list, so that it is in sight however many tabs there are.
        let below = div()
            .flex_1()
            .flex()
            .flex_col()
            .min_h(px(58.0))
            .px(px(8.0))
            .pb(px(4.0))
            .child(self.render_new_tab(rail, skin, cx))
            // The empty space below: double click for a new tab, drop to leave a group.
            .child(
                div()
                    .id("rest")
                    .flex_1()
                    .min_h(px(20.0))
                    .rounded(px(8.0))
                    .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(drop_bg))
                    .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                        if ev.click_count() == 2 {
                            this.run(Action::NewTab, window, cx);
                        }
                    }))
                    .on_drop(cx.listener(|this, t: &DraggedTab, _, cx| this.move_tab(t.id, Place::EndOf(None), cx)))
                    .on_drop(cx.listener(|this, g: &DraggedGroup, _, cx| {
                        this.tabs.move_group(g.id, None);
                        cx.notify();
                    })),
            );
        div()
            .relative()
            .flex_none()
            .h_full()
            .w(px(width))
            .child(
                div().size_full().overflow_hidden().child(
                    div()
                        .h_full()
                        .w(px(inner))
                        .flex()
                        .flex_col()
                        .child(self.render_header(rail, skin, cx))
                        .child(list)
                        .child(below)
                        .child(self.render_footer(rail, skin, cx)),
                ),
            )
            .child(edge)
            .into_any_element()
    }

    fn render_header(&self, rail: bool, skin: &Skin, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let still = |b: Stateful<Div>| b.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let toggle =
            still(ui::icon_button("toggle-sidebar", if rail { "panel-left" } else { "panel-left-close" }, skin))
                .tooltip(ui::tip(if rail { "Expand" } else { "Collapse to icons" }, Some(Action::ToggleSidebar)))
                .on_click(cx.listener(|this, _, window, cx| this.run(Action::ToggleSidebar, window, cx)));
        let bar = div().id("sidebar-header").flex_none().h(px(TITLE_BAR)).flex().items_center();
        let bar = self.drag_area(bar, cx);
        if rail {
            return bar.justify_center().child(toggle);
        }
        let find = still(ui::icon_button("find-tab", "search", skin))
            // Not over the palette it just opened.
            .when(self.overlay.is_none(), |b| b.tooltip(ui::tip("Search tabs and folders", Some(Action::SwitchTab))))
            .on_click(cx.listener(|this, _, window, cx| this.run(Action::SwitchTab, window, cx)));
        bar.pl(px(16.0))
            .pr(px(8.0))
            .gap(px(2.0))
            .child(ui::icon("logo", 16.0, skin.accent))
            .child(div().flex_1().pl(px(7.0)).font_weight(FontWeight::SEMIBOLD).child("accela"))
            .child(find)
            .child(toggle)
    }

    fn render_footer(&self, rail: bool, skin: &Skin, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tool = |id: &'static str, icon: &'static str, tip: &'static str, action: Action| {
            ui::icon_button(id, icon, skin)
                .tooltip(ui::tip(tip, Some(action)))
                .on_click(cx.listener(move |this, _, window, cx| this.run(action, window, cx)))
        };
        div()
            .flex_none()
            .flex()
            .when(rail, |d| d.flex_col().items_center().py(px(8.0)))
            .when(!rail, |d| d.px(px(10.0)).py(px(8.0)))
            .gap(px(2.0))
            .child(tool("settings", "settings", "Settings", Action::Settings))
            .child(tool("themes", "palette", "Change theme", Action::Themes))
            .child(tool("shortcuts", "keyboard", "Keyboard shortcuts", Action::Shortcuts))
    }

    fn render_new_tab(&self, rail: bool, skin: &Skin, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hover = skin.hover;
        let new = div()
            .id("new-tab")
            .flex()
            .flex_1()
            .items_center()
            .h(px(32.0))
            .rounded(px(8.0))
            .gap(px(10.0))
            .text_color(skin.muted)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(ui::icon("plus", 15.0, skin.muted))
            .on_click(cx.listener(|this, _, window, cx| this.run(Action::NewTab, window, cx)))
            // Right click picks the shell, the same as the arrow.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.menu = Some(Menu::shells(ev.position, window, cx));
                    cx.notify();
                }),
            );
        if rail {
            let new = new.justify_center().tooltip(ui::tip("New tab", Some(Action::NewTab)));
            return div().flex().flex_none().pt(px(2.0)).child(new);
        }
        div().flex().flex_none().items_center().gap(px(2.0)).pt(px(2.0)).child(new.px(px(10.0)).child("New tab")).child(
            ui::icon_button("choose-shell", "chevron-down", skin)
                .tooltip(ui::tip("Choose the shell", Some(Action::NewTabFrom)))
                .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                    this.menu = Some(Menu::shells(ev.position(), window, cx));
                    cx.notify();
                })),
        )
    }

    /// The rows, and which of them is the active tab's.
    fn render_list(
        &self,
        rail: bool,
        skin: &Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Option<usize>) {
        let tabs = self.tabs.list();
        let active = self.tabs.active_id();
        // While Alt is held, show which number jumps to each tab.
        let m = window.modifiers();
        let numbers = m.alt && !m.control && !m.shift && !m.platform && window.is_window_active();
        let mut row = None;
        let mut out = Vec::with_capacity(tabs.len() + self.tabs.groups().len());
        let mut group: Option<GroupId> = None;
        for (i, tab) in tabs.iter().enumerate() {
            if tab.group != group {
                group = tab.group;
                if let Some(g) = group.and_then(|g| self.tabs.group(g)) {
                    let count = tabs.iter().filter(|t| t.group == Some(g.id)).count();
                    out.push(self.render_group(g, count, rail, skin, cx));
                }
            }
            // A collapsed group still shows the tab you're in.
            let folded = group.and_then(|g| self.tabs.group(g)).is_some_and(|g| g.collapsed);
            if folded && active != Some(tab.id) {
                continue;
            }
            let number = match i {
                _ if !numbers => None,
                _ if i + 1 == tabs.len() && i >= 8 => Some(9),
                0..=7 => Some(i + 1),
                _ => None,
            };
            if active == Some(tab.id) {
                row = Some(out.len());
            }
            out.push(self.render_tab(i, tab, active == Some(tab.id), number, rail, skin, window, cx));
        }
        (out, row)
    }

    fn render_group(&self, g: &Group, count: usize, rail: bool, skin: &Skin, cx: &mut Context<Self>) -> AnyElement {
        let id = g.id;
        let scheme = app::state(cx).scheme.clone();
        let color = g.color.and_then(|c| skin.label(&scheme, c)).unwrap_or(skin.muted);
        let toggle = cx.listener(move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(g) = this.tabs.group_mut(id) {
                g.collapsed = !g.collapsed;
            }
            app::save_session_soon(cx);
            cx.notify();
        });
        let menu =
            cx.listener(move |this: &mut Self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                this.menu = Some(Menu::group(this, id, ev.position, window, cx));
                cx.notify();
            });
        let accent = skin.accent;
        let base = div()
            .id(("group", id))
            .group("group-header")
            .flex()
            .flex_none()
            .items_center()
            .rounded(px(7.0))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Right, menu)
            .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(Hsla { a: 0.18, ..accent }))
            .drag_over::<DraggedGroup>(move |s, _, _, _| s.border_t_2().border_color(accent))
            .on_drop(cx.listener(move |this, t: &DraggedTab, _, cx| this.move_tab(t.id, Place::EndOf(Some(id)), cx)))
            .on_drop(cx.listener(move |this, dragged: &DraggedGroup, _, cx| {
                this.tabs.move_group(dragged.id, Some(id));
                app::save_session_soon(cx);
                cx.notify();
            }));
        if rail {
            return base
                .h(px(18.0))
                .mt(px(6.0))
                .justify_center()
                .tooltip(ui::tip(g.name.clone(), None))
                .child(div().h(px(3.0)).w(px(20.0)).rounded_full().bg(color))
                .on_click(toggle)
                .into_any_element();
        }
        let renaming = self.rename.as_ref().filter(|r| r.target == RenameTarget::Group(id));
        let name: AnyElement = match renaming {
            Some(r) => r.field.clone().into_any_element(),
            None => div().truncate().child(g.name.clone()).into_any_element(),
        };
        let dragged = DraggedGroup { id, name: g.name.clone().into() };
        base.when(renaming.is_none(), |d| d.tooltip(ui::tip(g.name.clone(), None)))
            .h(px(26.0))
            .mt(px(10.0))
            .px(px(8.0))
            .gap(px(6.0))
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .child(ui::icon(if g.collapsed { "chevron-right" } else { "chevron-down" }, 12.0, color))
            .child(div().flex_1().min_w_0().child(name))
            .when(g.collapsed, |d| d.child(div().text_color(skin.faint).child(count.to_string())))
            .child(
                div()
                    .id("add")
                    .invisible()
                    .group_hover("group-header", |s| s.visible())
                    .child(ui::icon("plus", 13.0, skin.muted))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_in_group(id, window, cx);
                    })),
            )
            .on_click(toggle)
            .on_drag(dragged, |d, at, _, cx| cx.new(|_| Ghost { icon: "folder", text: d.name.clone(), at }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tab(
        &self,
        index: usize,
        tab: &Tab<EntityId>,
        active: bool,
        number: Option<usize>,
        rail: bool,
        skin: &Skin,
        _: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = tab.id;
        let config = app::config(cx);
        let scheme = app::state(cx).scheme.clone();
        let info = self.info(tab.focused, cx).cloned().unwrap_or_default();
        let title = self.tab_title(id, cx);
        let label = tab.color.and_then(|c| skin.label(&scheme, c));
        let tint = label.unwrap_or(if active { skin.accent } else { skin.muted });
        let running = self.tab_status(id, cx) == Status::Running;
        let panes = tab.root.leaves().len();
        let badge = self.badges.get(&id).copied();
        let (hover, accent) = (skin.hover, skin.accent);

        // What to say about the tab at a glance, most important first.
        let status: Option<AnyElement> = match (badge, running) {
            (Some(Badge::Bell), _) => Some(ui::icon("bell", 13.0, skin.warn).into_any_element()),
            (Some(Badge::Done { ok: true }), _) => Some(ui::icon("check", 13.0, skin.ok).into_any_element()),
            (Some(Badge::Done { ok: false }), _) => Some(ui::icon("x", 13.0, skin.error).into_any_element()),
            (None, true) => Some(div().size(px(6.0)).rounded_full().bg(skin.accent).into_any_element()),
            (None, false) => None,
        };
        let progress = info.progress.map(|p| {
            let (color, share) = match p.state {
                ProgressState::Error => (skin.error, p.percent),
                ProgressState::Warning => (skin.warn, p.percent),
                ProgressState::Indeterminate => (Hsla { a: 0.45, ..skin.accent }, 100),
                ProgressState::Normal => (skin.accent, p.percent),
            };
            div()
                .absolute()
                .bottom_0()
                .left(px(8.0))
                .right(px(8.0))
                .h(px(2.0))
                .rounded_full()
                .bg(skin.selected)
                .child(div().h_full().rounded_full().w(relative(share as f32 / 100.0)).bg(color))
        });

        let dragged = DraggedTab { id, index, title: title.clone(), icon: info.icon };
        let base = div()
            .id(("tab", id))
            .group("tab")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .rounded(px(8.0))
            .cursor_pointer()
            .when(active, |d| d.bg(skin.selected))
            .when(!active, |d| d.hover(move |s| s.bg(hover)))
            .when_some(label.filter(|_| !rail), |d, c| {
                d.child(div().absolute().left_0().top(px(9.0)).bottom(px(9.0)).w(px(3.0)).rounded_full().bg(c))
            })
            .debug_selector(move || format!("tab-{index}"))
            // On release, not on press: dragging a tab onto a pane needs that pane to stay.
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                if this.rename.as_ref().is_some_and(|r| r.target == RenameTarget::Tab(id)) {
                    return;
                }
                if ev.click_count() == 2 {
                    this.start_rename(RenameTarget::Tab(id), window, cx);
                } else {
                    this.activate(id, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| this.ask_close_tab(id, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.menu = Some(Menu::tab(this, id, ev.position, window, cx));
                    cx.notify();
                }),
            )
            .on_drag(dragged, |d, at, _, cx| cx.new(|_| Ghost { icon: d.icon, text: d.title.clone(), at }))
            // A line on the side where the tab would land.
            .drag_over::<DraggedTab>(move |s, d, _, _| match d.index.cmp(&index) {
                std::cmp::Ordering::Less => s.border_b_2().border_color(accent),
                std::cmp::Ordering::Greater => s.border_t_2().border_color(accent),
                std::cmp::Ordering::Equal => s,
            })
            .on_drop(cx.listener(move |this, d: &DraggedTab, _, cx| {
                let place = if d.index < index { Place::After(id) } else { Place::Before(id) };
                this.move_tab(d.id, place, cx);
            }));

        if rail {
            let tip = match info.subtitle(&title) {
                s if s.is_empty() => title.clone(),
                s => format!("{title}  ·  {s}").into(),
            };
            // Idle shells all have the same icon: two letters of the title tell them apart.
            let letters = (!running && info.host.is_none()).then(|| initials(&title)).flatten();
            return base
                .h(px(38.0))
                .justify_center()
                .tooltip(ui::tip(tip, None))
                .child(match letters {
                    Some(l) => div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tint)
                        .child(l)
                        .into_any_element(),
                    None => ui::icon(info.icon, 17.0, tint).into_any_element(),
                })
                .children(status.map(|s| div().absolute().top(px(5.0)).right(px(5.0)).child(s)))
                .children(number.map(|n| number_badge(n, skin).absolute().bottom(px(3.0)).right(px(3.0))))
                .children(progress)
                .into_any_element();
        }

        let renaming = self.rename.as_ref().filter(|r| r.target == RenameTarget::Tab(id));
        let editing = renaming.is_some();
        let subtitle = info.subtitle(&title);
        // Names are cut to fit: the whole of them on hover.
        let mut full = title.to_string();
        for line in [info.path(), info.branch.clone().unwrap_or_default()] {
            if !line.is_empty() && line != full {
                full = format!("{full}\n{line}");
            }
        }
        let name: AnyElement = match renaming {
            Some(r) => div()
                .px(px(4.0))
                .rounded(px(5.0))
                .bg(skin.panel)
                .border_1()
                .border_color(skin.accent)
                .debug_selector(|| "rename-field".into())
                .child(r.field.clone())
                .into_any_element(),
            None => div().truncate().child(title).into_any_element(),
        };
        let details = config.sidebar_details && (!subtitle.is_empty() || info.branch.is_some());
        let close = div()
            .id("close")
            .invisible()
            .group_hover("tab", |s| s.visible())
            .size(px(18.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .hover(move |s| s.bg(hover))
            .child(ui::icon("x", 13.0, skin.muted))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| this.ask_close_tab(id, window, cx)));
        base.when(!editing, |d| d.tooltip(ui::tip(full, None)))
            .px(px(10.0))
            .py(px(if details { 7.0 } else { 8.0 }))
            .gap(px(10.0))
            .child(ui::icon(info.icon, 16.0, tint))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                            .when(!active, |d| d.text_color(skin.muted))
                            // The field has no width of its own: it takes the row.
                            .child(div().min_w_0().flex_shrink().when(editing, |d| d.flex_1()).child(name))
                            .when(panes > 1 && !editing, |d| d.child(pane_count(panes, skin))),
                    )
                    .when(details, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(11.5))
                                .text_color(skin.faint)
                                .when(!subtitle.is_empty(), |d| {
                                    d.child(div().flex_none().max_w(relative(0.6)).truncate().child(subtitle))
                                })
                                .children(info.branch.clone().map(|b| {
                                    div()
                                        .flex()
                                        .flex_1()
                                        .min_w(px(28.0))
                                        .items_center()
                                        .gap(px(3.0))
                                        .child(ui::icon("git-branch", 10.0, skin.faint))
                                        .child(div().truncate().child(b))
                                })),
                        )
                    }),
            )
            // Status and close button share a slot: hovering swaps them.
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match number {
                        Some(n) => number_badge(n, skin).into_any_element(),
                        None => div().group_hover("tab", |s| s.invisible()).children(status).into_any_element(),
                    })
                    .child(div().absolute().inset_0().child(close)),
            )
            .children(progress)
            .into_any_element()
    }
}

/// The first two letters or digits of a title; `~` for home.
fn initials(title: &str) -> Option<String> {
    if title.starts_with('~') {
        return Some("~".into());
    }
    let two: String = title.chars().filter(|c| c.is_alphanumeric()).take(2).collect();
    (!two.is_empty()).then_some(two)
}

fn number_badge(n: usize, skin: &Skin) -> Div {
    div()
        .size(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .bg(skin.accent)
        .text_color(skin.on_accent)
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(n.to_string())
}

fn pane_count(n: usize, skin: &Skin) -> Div {
    div()
        .flex_none()
        .px(px(5.0))
        .rounded(px(4.0))
        .bg(skin.hover)
        .text_size(px(10.5))
        .text_color(skin.faint)
        .child(n.to_string())
}
