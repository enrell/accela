//! A window: tabs in a sidebar, each holding a tree of split terminal panes, plus
//! whatever floats above them (palette, settings, menus, dialogs).
//!
//! This file has the state and the commands. Drawing lives in [`crate::chrome`] (window
//! frame, title bar, panes) and [`crate::sidebar`].

use crate::app;
use crate::bindings::{ACTIONS, Action, Level};
use crate::config::{Config, Decorations, LaunchMode, SidebarMode, ThemeSpec};
use crate::menu::Menu;
use crate::palette::{Choice, Item, Palette, PaletteEvent};
use crate::panes::{Axis, Dir, Node};
use crate::session::{GroupState, Layout, PaneState, TabState, WindowState};
use crate::settings::{Page, SettingsEvent, SettingsView};
use crate::tabs::{Group, GroupId, Place, Tab, TabId, Tabs};
use crate::terminal::{self, PaneInfo, Status, TerminalEvent, TerminalView};
use crate::text_field::TextField;
use crate::themes;
use crate::{Launch, ui};
use accela_sys::profiles::Profile;
use gpui::{
    App, Bounds, Context, Entity, EntityId, FocusHandle, Focusable, KeyDownEvent, Pixels, ScrollHandle, SharedString,
    Subscription, Window, WindowBounds, prelude::*,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RESIZE_STEP: f32 = 0.05;
const TOAST_TIME: Duration = Duration::from_millis(3500);
const SLIDE_TIME: Duration = Duration::from_millis(170);
/// Closed tabs that can be reopened.
const MAX_CLOSED: usize = 20;
/// Below this width a dragged sidebar snaps to icons only.
pub const RAIL_SNAP: f32 = 130.0;
pub const RAIL_WIDTH: f32 = 56.0;

pub type Handler = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

struct Pane {
    view: Entity<TerminalView>,
    _events: Subscription,
}

/// What happened in a tab nobody was looking at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    Bell,
    Done { ok: bool },
}

pub enum Overlay {
    Palette { view: Entity<Palette>, _events: Subscription },
    Settings { view: Entity<SettingsView>, _events: Subscription },
    Dialog(Dialog),
}

pub struct Dialog {
    pub icon: &'static str,
    pub title: SharedString,
    pub text: SharedString,
    /// Shown in a monospace box (the text being pasted, the programs still running).
    pub detail: Option<SharedString>,
    pub confirm: SharedString,
    pub on_confirm: Option<Handler>,
    pub focus: FocusHandle,
}

#[derive(Clone, Copy, PartialEq)]
pub enum RenameTarget {
    Tab(TabId),
    Group(GroupId),
}

pub struct Rename {
    pub target: RenameTarget,
    pub field: Entity<TextField>,
    _blur: Subscription,
}

pub struct Toast {
    id: u64,
    pub icon: &'static str,
    pub text: SharedString,
}

/// The sidebar as this window shows it.
pub struct Sidebar {
    pub mode: SidebarMode,
    pub width: f32,
    /// Being resized by its edge.
    pub drag: bool,
    /// Width it is sliding from, and since when.
    slide: Option<(f32, Instant)>,
    pub(crate) scroll: ScrollHandle,
    /// The active tab and its row when it was last scrolled into view.
    pub(crate) revealed: Cell<Option<(TabId, usize)>>,
}

impl Sidebar {
    fn target(&self) -> f32 {
        match self.mode {
            SidebarMode::Expanded => self.width,
            SidebarMode::Rail => RAIL_WIDTH,
            SidebarMode::Hidden => 0.0,
        }
    }
}

pub struct Workspace {
    pub(crate) tabs: Tabs<EntityId>,
    panes: HashMap<EntityId, Pane>,
    pub(crate) badges: HashMap<TabId, Badge>,
    closed: Vec<TabState>,
    pub(crate) sidebar: Sidebar,
    pub(crate) overlay: Option<Overlay>,
    pub(crate) menu: Option<Menu>,
    pub(crate) rename: Option<Rename>,
    pub(crate) toasts: Vec<Toast>,
    next_toast: u64,
    window_title: String,
    /// Area holding the panes (measured during prepaint), for divider dragging.
    pub(crate) body_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Path of the split whose divider is being dragged.
    pub(crate) divider_drag: Option<Vec<bool>>,
    /// Where a tab dragged over the panes would land.
    pub(crate) drop_hint: Option<(EntityId, Dir)>,
    /// The title bar was pressed: moving the pointer now moves the window.
    pub(crate) title_pressed: bool,
    /// Asked for when the window was opened; changing it takes a new window.
    pub(crate) decorations: Decorations,
    /// The config last applied, and the mistakes last shown.
    seen: Arc<Config>,
    warned: Vec<String>,
    /// Opened to run one command: not part of the session.
    transient: bool,
    closing: bool,
    /// Closed by the user but kept running, see `keep_running`.
    hidden: bool,
    _subscriptions: Vec<Subscription>,
}

/// Which tabs a new window starts with.
pub enum Start {
    Fresh(Launch),
    Restore(WindowState),
}

impl Workspace {
    pub fn new(start: Start, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = app::config(cx);
        let subscriptions = vec![
            cx.observe_global_in::<app::AppState>(window, Self::on_app_state),
            cx.observe_window_appearance(window, |_, window, cx| crate::follow_appearance(window, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active()
                    && let Some(id) = this.tabs.active_id()
                {
                    this.badges.remove(&id);
                }
                cx.notify();
            }),
            cx.observe_window_bounds(window, |_, _, cx| app::save_session_soon(cx)),
        ];
        let mut ws = Self {
            tabs: Tabs::default(),
            panes: HashMap::new(),
            badges: HashMap::new(),
            closed: Vec::new(),
            sidebar: Sidebar {
                mode: config.sidebar,
                width: config.sidebar_width,
                drag: false,
                slide: None,
                scroll: ScrollHandle::new(),
                revealed: Cell::default(),
            },
            overlay: None,
            menu: None,
            rename: None,
            toasts: Vec::new(),
            next_toast: 0,
            window_title: String::new(),
            body_bounds: Rc::default(),
            divider_drag: None,
            drop_hint: None,
            title_pressed: false,
            decorations: config.decorations,
            seen: config.clone(),
            warned: Vec::new(),
            transient: matches!(&start, Start::Fresh(l) if l.command.is_some()),
            closing: false,
            hidden: false,
            _subscriptions: subscriptions,
        };
        match start {
            Start::Fresh(launch) => {
                ws.open_tab(launch, None, window, cx);
            }
            Start::Restore(state) => ws.restore(state, window, cx),
        }
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |ws, cx| ws.confirm_window_close(window, cx)).unwrap_or(true)
        });
        ws.show_warnings(cx);
        if ws.tabs.is_empty() {
            // Not even one shell: there's nothing to show.
            ws.close_window(window, cx);
        }
        ws
    }

    fn on_app_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = app::config(cx);
        // Only what changed in the file: a sidebar opened to type a name must stay open when
        // the theme follows the system.
        let old = std::mem::replace(&mut self.seen, config.clone());
        if !self.sidebar.drag && (old.sidebar != config.sidebar || old.sidebar_width != config.sidebar_width) {
            self.set_sidebar(config.sidebar, cx);
            self.sidebar.width = config.sidebar_width;
        }
        if old.opacity != config.opacity || old.blur != config.blur {
            window.set_background_appearance(crate::background(&config, self.decorations));
        }
        self.show_warnings(cx);
        cx.notify();
    }

    /// Tell the user about mistakes in the config file, in the window and not only on a
    /// stderr nobody reads.
    fn show_warnings(&mut self, cx: &mut Context<Self>) {
        let warnings = app::state(cx).warnings.clone();
        if warnings == self.warned {
            return;
        }
        self.warned = warnings.clone();
        for w in warnings.iter().take(3) {
            self.toast("circle-alert", format!("Config {w}"), cx);
        }
    }

    // ---- panes ----

    /// Start a terminal. When the system has nothing left to start it with (a runaway build in
    /// another tab, say), what's open must survive: say so and carry on.
    fn spawn(&mut self, launch: Launch, window: &mut Window, cx: &mut Context<Self>) -> Option<EntityId> {
        let started = match terminal::start(launch, cx) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("accela: cannot start a shell: {e}");
                self.toast("circle-alert", format!("Cannot start a shell: {e}"), cx);
                return None;
            }
        };
        let view = cx.new(|cx| TerminalView::new(started, window, cx));
        let events = cx.subscribe_in(&view, window, Self::on_terminal_event);
        let id = view.entity_id();
        self.panes.insert(id, Pane { view, _events: events });
        Some(id)
    }

    pub fn view(&self, pane: EntityId) -> Option<&Entity<TerminalView>> {
        self.panes.get(&pane).map(|p| &p.view)
    }

    pub fn info<'a>(&self, pane: EntityId, cx: &'a App) -> Option<&'a PaneInfo> {
        Some(self.view(pane)?.read(cx).info())
    }

    fn on_terminal_event(
        &mut self,
        view: &Entity<TerminalView>,
        ev: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = view.entity_id();
        let Some(tab) = self.tabs.with_pane(pane).map(|t| t.id) else { return };
        let watching = self.tabs.active_id() == Some(tab) && window.is_window_active();
        match ev {
            TerminalEvent::Exited => self.close_pane(pane, window, cx),
            TerminalEvent::Info => {
                app::save_session_soon(cx);
                cx.notify();
            }
            TerminalEvent::Bell | TerminalEvent::AgentDone => {
                if !watching {
                    let badge =
                        if matches!(ev, TerminalEvent::AgentDone) { Badge::Done { ok: true } } else { Badge::Bell };
                    self.badges.insert(tab, badge);
                    cx.notify();
                }
            }
            TerminalEvent::CommandDone { command, exit, elapsed_ms } => {
                if !watching {
                    self.badges.insert(tab, Badge::Done { ok: exit.unwrap_or(0) == 0 });
                }
                let after = app::config(cx).notify_after as u64 * 1000;
                // A desktop notification only when the badge can't be seen.
                if after > 0 && *elapsed_ms >= after && !window.is_window_active() {
                    let what = match exit {
                        Some(0) | None => "finished".to_string(),
                        Some(code) => format!("failed with code {code}"),
                    };
                    let body = format!("{what} after {}", ui::duration(*elapsed_ms));
                    accela_sys::notify::notify(command, &body);
                }
                cx.notify();
            }
            TerminalEvent::Input(input) => {
                let Some(tab) = self.tabs.get(tab).filter(|t| t.broadcast) else { return };
                for id in tab.root.leaves().into_iter().filter(|id| *id != pane) {
                    if let Some(v) = self.view(id) {
                        v.clone().update(cx, |v, cx| v.apply_input(input, cx));
                    }
                }
            }
            TerminalEvent::ConfirmPaste(text) => self.confirm_paste(view.clone(), text.clone(), window, cx),
            TerminalEvent::Menu { position, link } => {
                self.menu = Some(Menu::terminal(self, view, *position, link.clone(), window, cx));
                cx.notify();
            }
            TerminalEvent::Toast(icon, text) => self.toast(icon, text.clone(), cx),
        }
    }

    fn focus_handle_of(&self, id: EntityId, cx: &App) -> Option<FocusHandle> {
        self.view(id).map(|v| v.read(cx).focus_handle(cx))
    }

    /// The focused pane of the active tab.
    pub fn current(&self, window: &Window, cx: &App) -> Option<EntityId> {
        let tab = self.tabs.active()?;
        let leaves = tab.root.leaves();
        let focused = |id: &EntityId| self.focus_handle_of(*id, cx).is_some_and(|f| f.is_focused(window));
        leaves
            .iter()
            .copied()
            .find(focused)
            .or(Some(tab.focused).filter(|f| leaves.contains(f)))
            .or(leaves.first().copied())
    }

    pub fn focus_pane(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.with_pane_mut(id) {
            tab.focused = id;
        }
        if let Some(f) = self.focus_handle_of(id, cx) {
            f.focus(window);
        }
        cx.notify();
    }

    /// Give the keyboard back to the terminal (an overlay closed).
    pub fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.active().map(|t| t.focused) {
            self.focus_pane(id, window, cx);
        }
    }

    /// Start a new pane where the current one is: same directory, same shell.
    fn launch_here(&self, window: &Window, cx: &App) -> Launch {
        match self.current(window, cx).and_then(|id| self.view(id)) {
            Some(v) => v.read(cx).launch_again(),
            None => Launch::default(),
        }
    }

    /// A new tab in a group, where its tabs are: in the active one's directory if that is one
    /// of them, else the last one's.
    pub fn open_in_group(&mut self, group: GroupId, window: &mut Window, cx: &mut Context<Self>) {
        let ours = |t: &&Tab<EntityId>| t.group == Some(group);
        let tab = self.tabs.active().filter(ours).or_else(|| self.tabs.list().iter().rfind(ours));
        let launch = match tab.and_then(|t| self.view(t.focused)) {
            Some(v) => v.read(cx).launch_again(),
            None => Launch::default(),
        };
        self.open_tab(launch, Some(Some(group)), window, cx);
    }

    pub fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.current(window, cx) else { return };
        let launch = self.launch_here(window, cx);
        let Some(id) = self.spawn(launch, window, cx) else { return };
        if let Some(tab) = self.tabs.active_mut() {
            tab.root.split(target, id, axis);
            tab.zoomed = false;
        }
        self.sync_broadcast(cx);
        self.focus_pane(id, window, cx);
        app::save_session_soon(cx);
    }

    /// Remove a pane (its terminal and process are dropped). Closes the tab when it was
    /// the last pane, and the window when it was the last tab.
    pub fn close_pane(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.with_pane(id) else { return };
        let (tab_id, was_focused) = (tab.id, tab.focused == id);
        if tab.root.leaves().len() == 1 {
            return self.close_tab(tab_id, window, cx);
        }
        let near = [Dir::Left, Dir::Up, Dir::Right, Dir::Down].into_iter().find_map(|d| tab.root.neighbor(id, d));
        self.panes.remove(&id);
        let Some(tab) = self.tabs.get_mut(tab_id) else { return };
        let root = std::mem::replace(&mut tab.root, Node::Leaf(id));
        if let Some(rest) = root.remove(id) {
            let next = near.or_else(|| rest.leaves().first().copied()).expect("non-empty tree");
            tab.root = rest;
            tab.zoomed = false;
            if was_focused {
                tab.focused = next;
            }
        }
        // Don't pull the keyboard out of an open palette or settings.
        if self.tabs.active_id() == Some(tab_id) && self.overlay.is_none() {
            self.focus_active(window, cx);
        }
        self.sync_broadcast(cx);
        app::save_session_soon(cx);
        cx.notify();
    }

    // ---- tabs ----

    pub fn open_tab(
        &mut self,
        launch: Launch,
        group: Option<Option<GroupId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = self.spawn(launch, window, cx) {
            let id = self.tabs.insert(Node::Leaf(pane), pane, group);
            self.activate(id, window, cx);
        }
    }

    pub fn activate(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.activate(id) {
            self.badges.remove(&id);
            self.focus_active(window, cx);
            app::save_session_soon(cx);
        }
    }

    pub fn close_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.tab_state(id, cx);
        let Some(tab) = self.tabs.remove(id) else { return };
        self.closed.extend(state);
        if self.closed.len() > MAX_CLOSED {
            self.closed.remove(0);
        }
        for pane in tab.root.leaves() {
            self.panes.remove(&pane);
        }
        self.badges.remove(&id);
        if self.tabs.is_empty() {
            if !self.transient {
                app::forget_session_tabs(cx);
            }
            self.close_window(window, cx);
            return;
        }
        if self.overlay.is_none() {
            self.focus_active(window, cx);
        }
        app::save_session_soon(cx);
        cx.notify();
    }

    fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closing = true;
        window.remove_window();
        cx.notify();
    }

    fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.closed.pop() {
            Some(state) => {
                if let Some(id) = self.restore_tab(state, None, window, cx) {
                    self.activate(id, window, cx);
                }
            }
            None => self.toast("history", "No closed tabs to reopen", cx),
        }
    }

    /// Move pane or tab `source` next to `target`, turning two tabs into a split.
    pub fn merge_tab(
        &mut self,
        source: TabId,
        target: EntityId,
        side: Dir,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.with_pane(target).is_none_or(|t| t.id == source) {
            return;
        }
        let Some(tab) = self.tabs.remove(source) else { return };
        self.badges.remove(&source);
        let focused = tab.focused;
        if let Some(into) = self.tabs.with_pane_mut(target) {
            into.root.graft(target, tab.root, side);
            into.zoomed = false;
            let id = into.id;
            self.tabs.activate(id);
        }
        self.sync_broadcast(cx);
        self.focus_pane(focused, window, cx);
        app::save_session_soon(cx);
    }

    fn pane_to_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.current(window, cx) else { return };
        let Some(tab) = self.tabs.active_mut().filter(|t| t.root.leaves().len() > 1) else { return };
        let root = std::mem::replace(&mut tab.root, Node::Leaf(pane));
        let Some(rest) = root.remove(pane) else { return };
        tab.focused = rest.leaves()[0];
        tab.root = rest;
        tab.zoomed = false;
        let id = self.tabs.insert(Node::Leaf(pane), pane, None);
        self.sync_broadcast(cx);
        self.activate(id, window, cx);
    }

    fn sync_broadcast(&self, cx: &mut Context<Self>) {
        for tab in self.tabs.list() {
            for v in tab.root.leaves().iter().filter_map(|id| self.view(*id)) {
                v.clone().update(cx, |v, _| v.set_broadcast(tab.broadcast));
            }
        }
    }

    pub fn move_tab(&mut self, id: TabId, place: Place, cx: &mut Context<Self>) {
        self.tabs.place(id, place);
        app::save_session_soon(cx);
        cx.notify();
    }

    pub fn group_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        // Name it after the project the tab is in; it can be edited right away.
        let name = self.tabs.get(id).and_then(|t| self.info(t.focused, cx)).map(|i| i.place()).unwrap_or_default();
        let name = if name.is_empty() { "Group".to_string() } else { name };
        if let Some(group) = self.tabs.new_group(id, &name) {
            self.set_sidebar(SidebarMode::Expanded, cx);
            self.start_rename(RenameTarget::Group(group), window, cx);
        }
        app::save_session_soon(cx);
    }

    pub fn start_rename(&mut self, target: RenameTarget, window: &mut Window, cx: &mut Context<Self>) {
        let text = match target {
            RenameTarget::Tab(id) => self.tab_title(id, cx).to_string(),
            RenameTarget::Group(id) => self.tabs.group(id).map(|g| g.name.clone()).unwrap_or_default(),
        };
        self.menu = None;
        self.set_sidebar(SidebarMode::Expanded, cx);
        let field = cx.new(|cx| TextField::new(&text, "Name", cx));
        let focus = field.focus_handle(cx);
        focus.focus(window);
        // Clicking elsewhere keeps what was typed, like a file manager.
        let blur = cx.on_blur(&focus, window, |this, window, cx| this.finish_rename(true, window, cx));
        self.rename = Some(Rename { target, field, _blur: blur });
        cx.notify();
    }

    pub fn finish_rename(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.rename.take() else { return };
        if keep {
            let text = r.field.read(cx).text().trim().to_string();
            match r.target {
                RenameTarget::Tab(id) => {
                    let automatic = self.auto_title(id, cx);
                    if let Some(t) = self.tabs.get_mut(id) {
                        // Clearing the name (or leaving it as it was) keeps the title automatic.
                        t.name = Some(text).filter(|t| !t.is_empty() && *t != automatic);
                    }
                }
                RenameTarget::Group(id) if !text.is_empty() => {
                    if let Some(g) = self.tabs.group_mut(id) {
                        g.name = text;
                    }
                }
                RenameTarget::Group(_) => {}
            }
        }
        if r.field.focus_handle(cx).is_focused(window) {
            self.focus_active(window, cx);
        }
        app::save_session_soon(cx);
        cx.notify();
    }

    fn auto_title(&self, id: TabId, cx: &App) -> String {
        self.tabs.get(id).and_then(|t| self.info(t.focused, cx)).map(|i| i.title.clone()).unwrap_or_default()
    }

    pub fn tab_title(&self, id: TabId, cx: &App) -> SharedString {
        let name = self.tabs.get(id).and_then(|t| t.name.clone());
        let title = name.unwrap_or_else(|| self.auto_title(id, cx));
        if title.is_empty() { "accela".into() } else { title.into() }
    }

    // ---- sidebar ----

    pub fn set_sidebar(&mut self, mode: SidebarMode, cx: &mut Context<Self>) {
        if self.sidebar.mode != mode {
            self.sidebar.slide = Some((self.sidebar_width(), Instant::now()));
            self.sidebar.mode = mode;
            cx.notify();
        }
    }

    /// Change the mode for good: the next window opens like this too.
    pub fn choose_sidebar(&mut self, mode: SidebarMode, cx: &mut Context<Self>) {
        self.set_sidebar(mode, cx);
        self.remember("sidebar", mode.name().to_string(), cx);
    }

    /// Store a choice made with the mouse in the config, if it can be written.
    pub fn remember(&mut self, key: &'static str, value: String, cx: &mut Context<Self>) {
        cx.defer(move |cx| {
            if app::state(cx).persist
                && let Err(e) = app::set_setting(cx, key, &value)
            {
                eprintln!("accela: {e}");
            }
        });
    }

    /// Current width, which is moving during the slide animation.
    pub fn sidebar_width(&self) -> f32 {
        let to = self.sidebar.target();
        match self.sidebar.slide {
            Some((from, since)) => {
                let t = (since.elapsed().as_secs_f32() / SLIDE_TIME.as_secs_f32()).min(1.0);
                // Ease out: quick at first, settling gently.
                let t = 1.0 - (1.0 - t).powi(3);
                from + (to - from) * t
            }
            None => to,
        }
    }

    /// Advance the slide; true while it's still moving. Terminals keep their size until it
    /// ends, so programs get one resize instead of ten.
    pub fn sliding(&mut self, window: &mut Window) -> bool {
        let moving = self.sidebar.slide.is_some_and(|(_, since)| since.elapsed() < SLIDE_TIME);
        if moving {
            window.request_animation_frame();
        } else {
            self.sidebar.slide = None;
        }
        moving
    }

    // ---- overlays ----

    pub fn toast(&mut self, icon: &'static str, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.toasts.retain(|t| t.text != text);
        self.next_toast += 1;
        let id = self.next_toast;
        self.toasts.push(Toast { id, icon, text });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_TIME).await;
            let _ = this.update(cx, |ws, cx| {
                ws.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if self.overlay.take().is_some() {
            app::preview_theme(cx, None);
        }
        self.focus_active(window, cx);
    }

    fn open_palette(
        &mut self,
        items: Vec<Item>,
        placeholder: &'static str,
        selected: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let palette = cx.new(|cx| Palette::new(items, placeholder, selected, window, cx));
        let events = cx.subscribe_in(&palette, window, |this, _, ev: &PaletteEvent, window, cx| match ev {
            PaletteEvent::Highlighted(Choice::Theme(t)) => app::preview_theme(cx, Some(t)),
            PaletteEvent::Highlighted(_) => {}
            PaletteEvent::Dismissed => this.close_overlay(window, cx),
            PaletteEvent::Picked(choice) => this.pick(choice.clone(), window, cx),
        });
        self.overlay = Some(Overlay::Palette { view: palette, _events: events });
        cx.notify();
    }

    fn pick(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(window, cx);
        match choice {
            Choice::Action(a) => self.run(a, window, cx),
            Choice::Tab(id) => self.activate(id, window, cx),
            Choice::Folder(dir) => {
                self.open_tab(Launch { cwd: Some(dir), ..Default::default() }, None, window, cx);
            }
            Choice::Shell(p) => self.open_shell(p, window, cx),
            Choice::Theme(t) => {
                let mut spec = app::config(cx).theme;
                // With one theme per appearance, replace the one in use.
                if spec.follows_system() && spec.dark.dark == t.dark {
                    spec.dark = t;
                } else if spec.follows_system() {
                    spec.light = t;
                } else {
                    spec = ThemeSpec::single(t);
                }
                let mut config = (*app::config(cx)).clone();
                config.theme = spec;
                let value = crate::config::setting("theme").map(|s| s.get(&config)).unwrap_or_default();
                if let Err(e) = app::set_setting(cx, "theme", &value) {
                    // It still applies to this session.
                    app::set_config(cx, config, vec![]);
                    self.toast("circle-alert", e, cx);
                }
            }
        }
    }

    pub fn open_shell(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.launch_here(window, cx).cwd;
        self.open_tab(Launch { profile: Some(profile), cwd, command: None }, None, window, cx);
    }

    fn command_items(&self, cx: &App) -> Vec<Item> {
        let bindings = &app::config(cx).bindings;
        let hidden = |a: Action| a.tab_index().is_some() || matches!(a, Action::Palette | Action::CopyOrInterrupt);
        ACTIONS
            .iter()
            .filter(|i| !hidden(i.action))
            .map(|i| Item {
                chord: bindings.chord(i.action).cloned(),
                keywords: match i.action {
                    Action::Settings => "preferences options configuration",
                    Action::SplitRight => "vertical side by side pane",
                    Action::SplitDown => "horizontal stacked pane",
                    Action::Themes => "colors dark light appearance",
                    Action::Search => "find grep",
                    Action::ZoomPane => "zoom fullscreen pane",
                    Action::Hints => "links urls paths hashes",
                    _ => "",
                },
                ..Item::new(i.icon, i.title, Choice::Action(i.action))
            })
            .collect()
    }

    fn tab_items(&self, cx: &App) -> Vec<Item> {
        let mut items: Vec<Item> = self
            .tabs
            .list()
            .iter()
            .map(|t| {
                let info = self.info(t.focused, cx).cloned().unwrap_or_default();
                {
                    let title = self.tab_title(t.id, cx);
                    let detail = info.subtitle(&title);
                    Item::new(info.icon, title, Choice::Tab(t.id)).detail(detail)
                }
            })
            .collect();
        let open: Vec<String> = self.panes.values().filter_map(|p| p.view.read(cx).info().cwd.clone()).collect();
        items.extend(app::recent(cx).iter().filter(|r| !open.contains(&r.path)).map(|r| {
            let title = accela_sys::paths::display_path(&r.path);
            Item::new("folder", title, Choice::Folder(r.path.clone())).detail("open in a new tab")
        }));
        items
    }

    fn shell_items(&self, cx: &App) -> Vec<Item> {
        let shells = app::state(cx).all_profiles().into_iter();
        shells.map(|p| Item::new(shell_icon(&p), p.name.clone(), Choice::Shell(p.clone())).detail(p.program)).collect()
    }

    fn open_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = app::state(cx).scheme.id;
        let items = themes::THEMES
            .iter()
            .map(|t| {
                Item::new(if t.dark { "moon" } else { "sun" }, t.name, Choice::Theme(t)).detail(if t.dark {
                    "dark"
                } else {
                    "light"
                })
            })
            .collect();
        let selected = themes::THEMES.iter().position(|t| t.id == current).unwrap_or(0);
        self.open_palette(items, "Choose a theme", selected, window, cx);
    }

    pub fn open_settings(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let view = cx.new(|cx| SettingsView::new(page, window, cx));
        let events = cx.subscribe_in(&view, window, |this, _, ev: &SettingsEvent, window, cx| match ev {
            SettingsEvent::Close => this.close_overlay(window, cx),
            SettingsEvent::OpenThemes => {
                this.overlay = None;
                this.open_themes(window, cx);
            }
            SettingsEvent::EditConfig => {
                this.close_overlay(window, cx);
                this.edit_config(window, cx);
            }
            SettingsEvent::Error(e) => this.toast("circle-alert", e.clone(), cx),
        });
        self.overlay = Some(Overlay::Settings { view, _events: events });
        cx.notify();
    }

    fn edit_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = crate::config::config_path() else {
            return self.toast("circle-alert", "No config directory: is HOME set?", cx);
        };
        if !path.exists()
            && let Err(e) = accela_sys::paths::write_atomic(&path, crate::config::template().as_bytes())
        {
            return self.toast("circle-alert", format!("{}: {e}", path.display()), cx);
        }
        // The editor the shell would use, in a tab of its own; else whatever opens files.
        let editor = ["VISUAL", "EDITOR"].iter().find_map(|v| std::env::var(v).ok()).filter(|_| cfg!(unix));
        if editor.is_none() && crate::open_in_editor(&path) {
            let shown = accela_sys::paths::display_path(&path.to_string_lossy());
            return self.toast("file-text", format!("Opening {shown}"), cx);
        }
        let mut command = app::split_command(editor.as_deref().unwrap_or("vi"));
        command.push(path.to_string_lossy().into_owned());
        self.open_tab(Launch { command: Some(command), ..Default::default() }, None, window, cx);
    }

    pub fn dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        dialog.focus.focus(window);
        self.overlay = Some(Overlay::Dialog(dialog));
        cx.notify();
    }

    pub fn answer_dialog(&mut self, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Overlay::Dialog(mut d)) = self.overlay.take() else { return };
        self.focus_active(window, cx);
        if yes && let Some(f) = d.on_confirm.take() {
            f(self, window, cx);
        }
        cx.notify();
    }

    fn confirm_paste(&mut self, view: Entity<TerminalView>, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let full = ui::visible(&text);
        let full = full.trim_end();
        let lines = full.lines().count();
        let mut shown: String = full.chars().take(600).collect();
        if shown.len() < full.len() {
            shown.push('…');
        }
        let dialog = Dialog {
            icon: "clipboard",
            title: if lines > 1 { format!("Paste {lines} lines?") } else { "Paste a line break?".into() }.into(),
            text: "The program here runs each line as soon as it arrives.".into(),
            detail: Some(shown.into()),
            confirm: "Paste".into(),
            on_confirm: Some(Box::new(move |_, _, cx| view.update(cx, |v, cx| v.paste_text(&text, cx)))),
            focus: cx.focus_handle(),
        };
        self.dialog(dialog, window, cx);
    }

    /// Run `then` right away, or after asking when programs in `panes` would be killed.
    fn guard_close(
        &mut self,
        panes: Vec<EntityId>,
        what: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: Handler,
    ) {
        let running: Vec<String> = if app::config(cx).confirm_close {
            panes.iter().filter_map(|id| self.view(*id)).flat_map(|v| v.read(cx).running_programs()).collect()
        } else {
            Vec::new()
        };
        if running.is_empty() {
            return then(self, window, cx);
        }
        let text = match running.len() {
            1 => "A program is still running and will be stopped.".to_string(),
            n => format!("{n} programs are still running and will be stopped."),
        };
        let dialog = Dialog {
            icon: "circle-alert",
            title: format!("Close this {what}?").into(),
            text: text.into(),
            detail: Some(
                running.iter().take(8).map(|p| ui::visible(p).replace('\n', " ")).collect::<Vec<_>>().join("\n").into(),
            ),
            confirm: "Close".into(),
            on_confirm: Some(then),
            focus: cx.focus_handle(),
        };
        // The request may come from the taskbar while the window is minimized: a question
        // nobody sees would look like a window that refuses to close.
        window.activate_window();
        cx.activate(true);
        self.dialog(dialog, window, cx);
    }

    pub fn ask_close_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(id) else { return };
        let then: Handler = Box::new(move |this, window, cx| this.close_tab(id, window, cx));
        self.guard_close(tab.root.leaves(), "tab", window, cx, then);
    }

    pub fn ask_close_tabs(&mut self, ids: Vec<TabId>, window: &mut Window, cx: &mut Context<Self>) {
        let panes = ids.iter().filter_map(|id| self.tabs.get(*id)).flat_map(|t| t.root.leaves()).collect();
        let then: Handler = Box::new(move |this, window, cx| {
            for id in ids {
                this.close_tab(id, window, cx);
            }
        });
        self.guard_close(panes, "group of tabs", window, cx, then);
    }

    pub fn ask_close_pane(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let then: Handler = Box::new(move |this, window, cx| this.close_pane(id, window, cx));
        self.guard_close(vec![id], "pane", window, cx, then);
    }

    /// Whether closing should only put the window away. Only the accela that answers later
    /// launches can be brought back.
    fn stays_running(&self, cx: &App) -> bool {
        let state = app::state(cx);
        state.config.keep_running && state.config.launch != LaunchMode::Process && state.persist && !self.transient
    }

    fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hidden = true;
        app::save_session_soon(cx);
        set_visible(window, false);
    }

    /// Bring back a window that was closed. False if it wasn't.
    pub fn show(&mut self, window: &mut Window) -> bool {
        let was = std::mem::take(&mut self.hidden);
        if was {
            set_visible(window, true);
            window.activate_window();
        }
        was
    }

    pub(crate) fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Quit, have the downloaded version installed and open it. Without one, look for it.
    pub(crate) fn restart_to_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::updater::ready_version(cx).is_none() {
            return crate::updater::check(true, cx);
        }
        if crate::updater::blocked() {
            return self.toast("info", "Close the other accela windows' processes first, then update", cx);
        }
        let panes = self.panes.keys().copied().collect();
        let then: Handler = Box::new(|_, _, cx| {
            cx.defer(|cx| {
                crate::updater::relaunch_after_quit(cx);
                cx.quit();
            })
        });
        self.guard_close(panes, "window", window, cx, then);
    }

    /// End accela and everything running in it.
    pub(crate) fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes = self.panes.keys().copied().collect();
        let then: Handler = Box::new(|_, _, cx| cx.defer(|cx| cx.quit()));
        self.guard_close(panes, "window", window, cx, then);
    }

    /// The window manager asked to close the window. Returns whether it may.
    fn confirm_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.closing {
            return true;
        }
        if self.stays_running(cx) {
            self.hide(window, cx);
            return false;
        }
        let panes = self.panes.keys().copied().collect();
        let then: Handler = Box::new(|this, window, cx| {
            // What this window has now is what should come back.
            app::save_session_now_with(this.snapshot(window, cx), cx);
            this.close_window(window, cx);
        });
        self.guard_close(panes, "window", window, cx, then);
        false
    }

    /// The close button.
    pub(crate) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_window_close(window, cx) {
            window.remove_window();
        }
    }

    // ---- commands ----

    pub fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if action.info().level == Level::Terminal {
            if let Some(v) = self.current(window, cx).and_then(|id| self.view(id)).cloned() {
                v.update(cx, |v, cx| v.run_action(action, window, cx));
            }
            return;
        }
        let current = self.current(window, cx);
        let active = self.tabs.active_id();
        match action {
            Action::NewTab => {
                let cwd = self.launch_here(window, cx).cwd;
                self.open_tab(Launch { cwd, ..Default::default() }, None, window, cx);
            }
            Action::NewTabFrom => {
                let items = self.shell_items(cx);
                self.open_palette(items, "Open a tab with…", 0, window, cx);
            }
            Action::NewWindow => {
                let cwd = self.launch_here(window, cx).cwd;
                let start = Start::Fresh(Launch { cwd, ..Default::default() });
                cx.defer(move |cx| {
                    crate::open_window(start, cx);
                });
            }
            Action::ReopenTab => self.reopen_tab(window, cx),
            Action::CloseTab => {
                if let Some(id) = active {
                    self.ask_close_tab(id, window, cx);
                }
            }
            Action::ClosePane => {
                if let Some(id) = current {
                    self.ask_close_pane(id, window, cx);
                }
            }
            Action::RenameTab => {
                if let Some(id) = active {
                    self.start_rename(RenameTarget::Tab(id), window, cx);
                }
            }
            Action::NewGroup => {
                if let Some(id) = active {
                    self.group_tab(id, window, cx);
                }
            }
            Action::NextTab | Action::PrevTab => {
                if let Some(id) = self.tabs.step(if action == Action::NextTab { 1 } else { -1 }) {
                    self.activate(id, window, cx);
                }
            }
            Action::LastTab => {
                if let Some(id) = self.tabs.previous() {
                    self.activate(id, window, cx);
                }
            }
            Action::MoveTabUp | Action::MoveTabDown => {
                if let Some(id) = active {
                    self.tabs.nudge(id, action == Action::MoveTabDown);
                    app::save_session_soon(cx);
                    cx.notify();
                }
            }
            Action::SplitRight => self.split(Axis::Row, window, cx),
            Action::SplitDown => self.split(Axis::Column, window, cx),
            Action::FocusLeft => self.focus_toward(Dir::Left, window, cx),
            Action::FocusDown => self.focus_toward(Dir::Down, window, cx),
            Action::FocusUp => self.focus_toward(Dir::Up, window, cx),
            Action::FocusRight => self.focus_toward(Dir::Right, window, cx),
            Action::ResizeLeft => self.resize(Axis::Row, -RESIZE_STEP, window, cx),
            Action::ResizeRight => self.resize(Axis::Row, RESIZE_STEP, window, cx),
            Action::ResizeUp => self.resize(Axis::Column, -RESIZE_STEP, window, cx),
            Action::ResizeDown => self.resize(Axis::Column, RESIZE_STEP, window, cx),
            Action::EqualizePanes => {
                if let Some(t) = self.tabs.active_mut() {
                    t.root.equalize();
                    app::save_session_soon(cx);
                    cx.notify();
                }
            }
            Action::ZoomPane => {
                if let Some(t) = self.tabs.active_mut() {
                    t.zoomed = !t.zoomed && t.root.leaves().len() > 1;
                    cx.notify();
                }
            }
            Action::PaneToTab => self.pane_to_tab(window, cx),
            Action::Broadcast => {
                let Some(t) = self.tabs.active_mut() else { return };
                if t.root.leaves().len() < 2 {
                    return self.toast("broadcast", "Split the tab first: there is only one pane", cx);
                }
                t.broadcast = !t.broadcast;
                let text = if t.broadcast { "Typing in every pane of this tab" } else { "Typing in one pane again" };
                self.sync_broadcast(cx);
                self.toast("broadcast", text, cx);
            }
            Action::Palette => {
                let items = self.command_items(cx);
                self.open_palette(items, "Type a command", 0, window, cx);
            }
            Action::SwitchTab => {
                let items = self.tab_items(cx);
                self.open_palette(items, "Go to a tab or folder", 0, window, cx);
            }
            Action::Themes => self.open_themes(window, cx),
            Action::Settings => self.open_settings(Page::default(), window, cx),
            Action::Shortcuts => self.open_settings(Page::Shortcuts, window, cx),
            Action::EditConfig => self.edit_config(window, cx),
            Action::ToggleSidebar => {
                let next =
                    if self.sidebar.mode == SidebarMode::Expanded { SidebarMode::Rail } else { SidebarMode::Expanded };
                self.choose_sidebar(next, cx);
            }
            Action::HideSidebar => {
                let next =
                    if self.sidebar.mode == SidebarMode::Hidden { SidebarMode::Expanded } else { SidebarMode::Hidden };
                self.choose_sidebar(next, cx);
            }
            Action::Fullscreen => window.toggle_fullscreen(),
            Action::Quit => self.quit(window, cx),
            Action::CheckUpdates => crate::updater::check(true, cx),
            Action::RestartToUpdate => self.restart_to_update(window, cx),
            _ => {
                let list = self.tabs.list();
                if let Some(id) = action.tab_index().and_then(|i| list.get(i.min(list.len() - 1))).map(|t| t.id) {
                    self.activate(id, window, cx);
                }
            }
        }
    }

    fn focus_toward(&mut self, dir: Dir, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.current(window, cx).and_then(|id| self.tabs.active()?.root.neighbor(id, dir));
        if let Some(next) = next {
            if let Some(t) = self.tabs.active_mut() {
                t.zoomed = false;
            }
            self.focus_pane(next, window, cx);
        }
    }

    fn resize(&mut self, axis: Axis, delta: f32, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current(window, cx);
        if let (Some(id), Some(tab)) = (current, self.tabs.active_mut())
            && tab.root.resize(id, axis, delta)
        {
            app::save_session_soon(cx);
            cx.notify();
        }
    }

    pub(crate) fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        if std::env::var_os("ACCELA_DEBUG_KEYS").is_some() {
            eprintln!("accela: key {:?} char {:?} mods {:?}", ks.key, ks.key_char, ks.modifiers);
        }
        if self.rename.is_some() {
            match ks.key.as_str() {
                "enter" | "kp_enter" => self.finish_rename(true, window, cx),
                "escape" => self.finish_rename(false, window, cx),
                _ => return,
            }
            return cx.stop_propagation();
        }
        if self.menu.is_some() && self.menu_key(ks, window, cx) {
            return cx.stop_propagation();
        }
        let Some(action) = app::state(cx).config.bindings.get(ks.key.as_str(), &ks.modifiers) else { return };
        if let Some(Overlay::Settings { view, .. }) = &self.overlay
            && view.read(cx).is_recording()
        {
            return;
        }
        if self.overlay.is_some() {
            // The overlay has the keyboard, but pressing its own shortcut again closes it.
            if matches!(action, Action::Palette | Action::Settings | Action::SwitchTab | Action::Themes) {
                let was_palette = matches!(self.overlay, Some(Overlay::Palette { .. }));
                self.close_overlay(window, cx);
                if action == Action::Settings && was_palette {
                    self.run(action, window, cx);
                }
                cx.stop_propagation();
            }
            return;
        }
        // Copy the active terminal's selection even when a sidebar control has keyboard focus.
        if action.info().level == Level::Window || action == Action::Copy && self.menu.is_none() {
            self.run(action, window, cx);
            cx.stop_propagation();
        }
    }

    /// Keep the window's title and the remembered focus in step with what's focused.
    pub(crate) fn track_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.current(window, cx) else { return };
        if let Some(tab) = self.tabs.active_mut() {
            tab.focused = id;
        }
        let title = self.tabs.active_id().map(|t| self.tab_title(t, cx).to_string()).unwrap_or_default();
        if title != self.window_title {
            window.set_window_title(&title);
            self.window_title = title;
        }
    }

    // ---- session ----

    fn tab_state(&self, id: TabId, cx: &App) -> Option<TabState> {
        let tab = self.tabs.get(id)?;
        let panes = tab.root.map(&mut |id| match self.view(id) {
            Some(v) => v.read(cx).state(),
            None => PaneState::default(),
        });
        Some(TabState {
            name: tab.name.clone(),
            color: tab.color,
            group: tab.group.and_then(|g| self.tabs.groups().iter().position(|x| x.id == g)),
            focused: tab.root.leaves().iter().position(|p| *p == tab.focused).unwrap_or(0),
            layout: Layout::from_node(&panes),
        })
    }

    /// What to restore next time; `None` for windows that aren't part of the session.
    /// A window that ran one command: it isn't kept, and shells don't belong in it.
    pub fn is_transient(&self) -> bool {
        self.transient
    }

    pub fn snapshot(&self, window: &Window, cx: &App) -> Option<WindowState> {
        self.snapshot_with(Some(window.window_bounds()), cx)
    }

    pub(crate) fn snapshot_with(&self, bounds: Option<WindowBounds>, cx: &App) -> Option<WindowState> {
        if self.transient || self.tabs.is_empty() {
            return None;
        }
        let tabs = self.tabs.list();
        Some(WindowState {
            bounds: bounds.map(|b| {
                let b = b.get_bounds();
                [b.origin.x.into(), b.origin.y.into(), b.size.width.into(), b.size.height.into()]
            }),
            maximized: matches!(bounds, Some(WindowBounds::Maximized(_))),
            active: self.tabs.active_id().and_then(|id| self.tabs.index(id)).unwrap_or(0),
            groups: self
                .tabs
                .groups()
                .iter()
                .map(|g| GroupState { name: g.name.clone(), color: g.color, collapsed: g.collapsed })
                .collect(),
            tabs: tabs.iter().filter_map(|t| self.tab_state(t.id, cx)).collect(),
        })
    }

    fn restore(&mut self, state: WindowState, window: &mut Window, cx: &mut Context<Self>) {
        let groups = state.groups.into_iter();
        let groups = self.tabs.restore_groups(
            groups.map(|g| Group { id: 0, name: g.name, color: g.color, collapsed: g.collapsed }).collect(),
        );
        let ids: Vec<TabId> = state
            .tabs
            .into_iter()
            .filter_map(|t| {
                let group = t.group.and_then(|g| groups.get(g).copied());
                self.restore_tab(t, Some(group), window, cx)
            })
            .collect();
        self.tabs.prune_all();
        match ids.get(state.active).or(ids.first()) {
            Some(id) => self.activate(*id, window, cx),
            None => {
                self.open_tab(Launch::default(), None, window, cx);
            }
        }
    }

    fn restore_tab(
        &mut self,
        t: TabState,
        group: Option<Option<GroupId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<TabId> {
        let layout = t.layout.into_node();
        let root = self.spawn_layout(&layout, window, cx)?;
        let leaves = root.leaves();
        let id = self.tabs.insert(root, leaves[t.focused.min(leaves.len() - 1)], group);
        if let Some(tab) = self.tabs.get_mut(id) {
            tab.name = t.name.filter(|n| !n.is_empty());
            tab.color = t.color;
        }
        Some(id)
    }

    fn spawn_layout(
        &mut self,
        n: &Node<PaneState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Node<EntityId>> {
        match n {
            Node::Leaf(p) => {
                let profile = p.profile.as_deref().and_then(|id| app::state(cx).profile(id));
                let id = self.spawn(Launch { profile, cwd: p.cwd.clone(), command: None }, window, cx)?;
                if let (Some(command), Some(view)) = (&p.resume, self.view(id)) {
                    view.clone().update(cx, |v, _| v.resume_with(command));
                }
                Some(Node::Leaf(id))
            }
            Node::Split { axis, ratio, a, b } => {
                match (self.spawn_layout(a, window, cx), self.spawn_layout(b, window, cx)) {
                    (Some(a), Some(b)) => {
                        Some(Node::Split { axis: *axis, ratio: *ratio, a: Box::new(a), b: Box::new(b) })
                    }
                    (a, b) => a.or(b),
                }
            }
        }
    }

    /// Something for another launch of accela to open here.
    pub fn open_launch(&mut self, launch: Launch, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(window, cx);
        self.open_tab(launch, Some(None), window, cx);
        window.activate_window();
    }

    /// Whether any pane of the tab is running a command.
    pub fn tab_status(&self, id: TabId, cx: &App) -> Status {
        let Some(tab) = self.tabs.get(id) else { return Status::Idle };
        let statuses = tab.root.leaves().into_iter().filter_map(|p| self.info(p, cx)).map(|i| i.status);
        statuses.max_by_key(|s| matches!(s, Status::Running)).unwrap_or(Status::Idle)
    }
}

/// Hide or show the whole window. Elsewhere than Windows gpui can't hide one, so it is
/// minimized, and activating it brings it back.
fn set_visible(window: &mut Window, visible: bool) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(h) = handle.as_raw()
        {
            accela_sys::window::set_visible(h.hwnd.get(), visible);
        }
    }
    #[cfg(not(windows))]
    if !visible {
        window.minimize_window();
    }
}

pub fn shell_icon(p: &Profile) -> &'static str {
    use accela_sys::profiles::ShellKind::*;
    match p.kind {
        Fish => "fish",
        PowerShell => "powershell",
        Bash => "bash",
        Nushell => "nushell",
        Wsl => "linux",
        Zsh | Cmd | Other => "terminal",
    }
}
