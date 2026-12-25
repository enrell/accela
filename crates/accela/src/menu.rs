//! Context menus: for the terminal, a tab, a group and the new-tab button.

use crate::app;
use crate::bindings::Action;
use crate::panes::{Axis, Dir};
use crate::skin::{LABELS, Skin};
use crate::tabs::{GroupId, Place, TabId};
use crate::terminal::TerminalView;
use crate::ui;
use crate::workspace::{RenameTarget, Workspace, shell_icon};
use gpui::{
    App, Context, Corner, Entity, FocusHandle, Keystroke, MouseButton, Pixels, Point, SharedString, Window, anchored,
    deferred, div, prelude::*, px,
};
use std::rc::Rc;

type Run = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

enum Entry {
    Item {
        icon: &'static str,
        label: SharedString,
        action: Option<Action>,
        danger: bool,
        run: Run,
    },
    /// A row of label colors for a tab or group.
    Colors(RenameTarget),
    Separator,
}

pub struct Menu {
    position: Point<Pixels>,
    entries: Vec<Entry>,
    selected: Option<usize>,
    focus: FocusHandle,
}

impl Menu {
    fn new(position: Point<Pixels>, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        Self { position, entries: Vec::new(), selected: None, focus }
    }

    fn item(
        mut self,
        icon: &'static str,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        self.entries.push(Entry::Item { icon, label: label.into(), action: None, danger: false, run: Rc::new(run) });
        self
    }

    /// An entry that runs `action`, with its shortcut on the right.
    fn action(mut self, label: &'static str, action: Action) -> Self {
        self.entries.push(Entry::Item {
            icon: action.info().icon,
            label: label.into(),
            action: Some(action),
            danger: false,
            run: Rc::new(move |ws, window, cx| ws.run(action, window, cx)),
        });
        self
    }

    fn danger(mut self) -> Self {
        if let Some(Entry::Item { danger, .. }) = self.entries.last_mut() {
            *danger = true;
        }
        self
    }

    fn separator(mut self) -> Self {
        if !matches!(self.entries.last(), None | Some(Entry::Separator)) {
            self.entries.push(Entry::Separator);
        }
        self
    }

    fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }

    pub fn terminal(
        ws: &Workspace,
        view: &Entity<TerminalView>,
        position: Point<Pixels>,
        link: Option<String>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let v = view.read(cx);
        let (selected, block) = (v.has_selection(), v.command_at(position));
        let split = ws.tabs.active().is_some_and(|t| t.root.leaves().len() > 1);
        let mut menu = Self::new(position, window, cx);
        if let Some(url) = link {
            let copy = url.clone();
            menu = menu
                // With the target in sight: the text of a link can say anything.
                .item(
                    "external-link",
                    format!("Open {}", accela_sys::paths::shorten_path(&url, 40)),
                    move |_, _, cx| crate::terminal::open_link(&url, cx),
                )
                .item("link", "Copy link", move |_, _, cx| app::write_clipboard(cx, copy.clone()))
                .separator();
        }
        menu = menu.when(selected, |m| m.action("Copy", Action::Copy)).action("Paste", Action::Paste).separator();
        if let Some(b) = block {
            let (command, rerun, view, pane) = (b.command.clone(), b.command.clone(), view.clone(), view.clone());
            menu = menu
                .when(b.has_output, |m| {
                    m.item("copy", "Copy output", move |_, _, cx| view.update(cx, |v, cx| v.copy_output(b.id, cx)))
                })
                .when(!command.is_empty(), |m| {
                    m.item("terminal", "Copy command", move |_, _, cx| app::write_clipboard(cx, command.clone())).item(
                        "corner-down-left",
                        "Type it again",
                        move |_, _, cx| pane.update(cx, |v, cx| v.type_again(&rerun, cx)),
                    )
                })
                .separator();
        }
        menu.action("Find…", Action::Search)
            .action("Pick something on screen…", Action::Hints)
            .action("Clear", Action::Clear)
            .separator()
            .action("Split right", Action::SplitRight)
            .action("Split down", Action::SplitDown)
            .when(split, |m| m.action("Maximize pane", Action::ZoomPane).action("Move to a new tab", Action::PaneToTab))
            .separator()
            .action(if split { "Close pane" } else { "Close tab" }, Action::ClosePane)
            .danger()
    }

    pub fn tab(
        ws: &Workspace,
        id: TabId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let mut menu = Self::new(position, window, cx)
            .item("pencil", "Rename…", move |ws, window, cx| ws.start_rename(RenameTarget::Tab(id), window, cx))
            .item("folder", "New group with this tab…", move |ws, window, cx| ws.group_tab(id, window, cx));
        let own = ws.tabs.get(id).and_then(|t| t.group);
        for g in ws.tabs.groups().iter().filter(|g| Some(g.id) != own) {
            let group = g.id;
            menu = menu.item("folder-open", format!("Move to {}", g.name), move |ws, _, cx| {
                ws.move_tab(id, Place::EndOf(Some(group)), cx);
            });
        }
        if own.is_some() {
            menu =
                menu.item("folder", "Take out of the group", move |ws, _, cx| ws.move_tab(id, Place::EndOf(None), cx));
        }
        menu.entries.push(Entry::Colors(RenameTarget::Tab(id)));
        let others: Vec<TabId> = ws.tabs.list().iter().map(|t| t.id).filter(|t| *t != id).collect();
        let active = ws.tabs.active_id().filter(|a| *a != id).and_then(|a| ws.tabs.get(a)).map(|t| t.focused);
        menu = menu.separator();
        if let Some(pane) = active {
            menu = menu.item("split-right", "Show next to the current tab", move |ws, window, cx| {
                ws.merge_tab(id, pane, Dir::Right, window, cx);
            });
        } else {
            menu = menu.item("split-right", "Split right", |ws, window, cx| ws.split(Axis::Row, window, cx)).item(
                "split-down",
                "Split down",
                |ws, window, cx| ws.split(Axis::Column, window, cx),
            );
        }
        menu = menu.separator().when(!others.is_empty(), |m| {
            m.item("x", "Close the others", move |ws, window, cx| ws.ask_close_tabs(others.clone(), window, cx))
        });
        menu.item("x", "Close", move |ws, window, cx| ws.ask_close_tab(id, window, cx)).danger()
    }

    pub fn group(
        ws: &Workspace,
        id: GroupId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let tabs: Vec<TabId> = ws.tabs.list().iter().filter(|t| t.group == Some(id)).map(|t| t.id).collect();
        let mut menu = Self::new(position, window, cx)
            .item("plus", "New tab in this group", move |ws, window, cx| ws.open_in_group(id, window, cx))
            .item("pencil", "Rename…", move |ws, window, cx| ws.start_rename(RenameTarget::Group(id), window, cx));
        menu.entries.push(Entry::Colors(RenameTarget::Group(id)));
        menu.separator()
            .item("folder-open", "Ungroup", move |ws, _, cx| {
                ws.tabs.ungroup(id);
                app::save_session_soon(cx);
                cx.notify();
            })
            .item("x", "Close every tab", move |ws, window, cx| ws.ask_close_tabs(tabs.clone(), window, cx))
            .danger()
    }

    pub fn shells(position: Point<Pixels>, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let profiles = app::state(cx).all_profiles();
        profiles.into_iter().fold(Self::new(position, window, cx), |m, p| {
            m.item(shell_icon(&p), p.name.clone(), move |ws, window, cx| ws.open_shell(p.clone(), window, cx))
        })
    }
}

impl Workspace {
    fn run_menu(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else { return };
        self.focus_active(window, cx);
        if let Some(Entry::Item { run, .. }) = menu.entries.get(i) {
            run(self, window, cx);
        }
        cx.notify();
    }

    /// Keys while a menu is open. Returns whether the key was used; any other closes it.
    pub(crate) fn menu_key(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &mut self.menu else { return false };
        let items: Vec<usize> =
            menu.entries.iter().enumerate().filter(|(_, e)| matches!(e, Entry::Item { .. })).map(|(i, _)| i).collect();
        let at = menu.selected.and_then(|s| items.iter().position(|i| *i == s));
        let n = items.len();
        match ks.key.as_str() {
            "down" if n > 0 => menu.selected = Some(items[at.map_or(0, |a| (a + 1) % n)]),
            "up" if n > 0 => menu.selected = Some(items[at.map_or(n - 1, |a| (a + n - 1) % n)]),
            "enter" | "kp_enter" | "space" => {
                if let Some(i) = menu.selected {
                    self.run_menu(i, window, cx);
                }
            }
            "escape" => {
                self.menu = None;
                self.focus_active(window, cx);
            }
            // Bare modifiers arrive as keys on some systems.
            "shift" | "control" | "alt" | "super" => {}
            _ => {
                self.menu = None;
                self.focus_active(window, cx);
                return false;
            }
        }
        cx.notify();
        true
    }

    fn set_color(&mut self, target: RenameTarget, color: Option<u8>, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            RenameTarget::Tab(id) => {
                if let Some(t) = self.tabs.get_mut(id) {
                    t.color = color;
                }
            }
            RenameTarget::Group(id) => {
                if let Some(g) = self.tabs.group_mut(id) {
                    g.color = color;
                }
            }
        }
        self.menu = None;
        self.focus_active(window, cx);
        app::save_session_soon(cx);
    }

    fn render_colors(&self, target: RenameTarget, skin: &Skin, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let scheme = app::state(cx).scheme.clone();
        let current = match target {
            RenameTarget::Tab(id) => self.tabs.get(id).and_then(|t| t.color),
            RenameTarget::Group(id) => self.tabs.group(id).and_then(|g| g.color),
        };
        let choices = std::iter::once(None).chain((0..LABELS as u8).map(Some)).map(|c| {
            let dot = div().size(px(14.0)).rounded_full();
            let dot = match c.and_then(|c| skin.label(&scheme, c)) {
                Some(color) => dot.bg(color),
                None => dot.border_1().border_color(skin.muted),
            };
            div()
                .id(("color", c.map_or(0, |c| c as usize + 1)))
                .size(px(22.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(if c == current { skin.text } else { gpui::transparent_black() })
                .cursor_pointer()
                .child(dot)
                .on_click(cx.listener(move |this, _, window, cx| this.set_color(target, c, window, cx)))
        });
        div().flex().gap(px(4.0)).px(px(8.0)).py(px(5.0)).children(choices)
    }

    pub(crate) fn render_menu(&self, skin: &Skin, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.as_ref()?;
        let rows = menu.entries.iter().enumerate().map(|(i, e)| match e {
            Entry::Separator => div().h(px(1.0)).mx(px(8.0)).my(px(5.0)).bg(skin.border).into_any_element(),
            Entry::Colors(t) => self.render_colors(*t, skin, cx).into_any_element(),
            Entry::Item { icon, label, action, danger, .. } => {
                let color = if *danger { skin.error } else { skin.text };
                div()
                    .id(("item", i))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(29.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .when(menu.selected == Some(i), |d| d.bg(skin.selected))
                    .text_color(color)
                    .child(ui::icon(*icon, 14.0, if *danger { skin.error } else { skin.muted }))
                    .child(div().flex_1().truncate().child(label.clone()))
                    .children(action.and_then(|a| keys(a, skin, cx)))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if let Some(m) = &mut this.menu
                            && m.selected != Some(i)
                        {
                            m.selected = Some(i);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.run_menu(i, window, cx)))
                    .into_any_element()
            }
        });
        let body = div()
            .track_focus(&menu.focus)
            .min_w(px(210.0))
            .max_w(px(360.0))
            .p(px(5.0))
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .bg(skin.raised)
            .border_1()
            .border_color(skin.border_strong)
            .shadow(skin.shadow())
            .occlude()
            .children(rows)
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.menu = None;
                this.focus_active(window, cx);
            }))
            // A right click inside does nothing rather than opening another menu below.
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        let margin = px(8.0) + if cfg!(windows) { px(0.0) } else { px(12.0) };
        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .anchor(Corner::TopLeft)
                    .snap_to_window_with_margin(margin)
                    .child(body),
            )
            .with_priority(2),
        )
    }
}

fn keys(action: Action, skin: &Skin, cx: &App) -> Option<gpui::Div> {
    ui::keys_for(action, skin, cx).map(|k| k.pl(px(16.0)))
}
