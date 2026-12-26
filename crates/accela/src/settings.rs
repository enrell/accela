//! The settings screen: every entry of [`crate::config::SETTINGS`] with a control that
//! fits it, plus the keyboard shortcuts. Changes are written to the config file at once,
//! so the file and the screen are always the same thing.

use crate::app;
use crate::bindings::{ACTIONS, Action, Chord};
use crate::config::{self, Kind, SETTINGS, Section, Setting};
use crate::skin::Skin;
use crate::text_field::{Changed, TextField};
use crate::themes;
use crate::ui;
use crate::workspace::shell_icon;
use gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton,
    ScrollHandle, SharedString, Stateful, Subscription, Window, deferred, div, prelude::*, px,
};
use std::collections::HashMap;

pub enum SettingsEvent {
    Close,
    OpenThemes,
    EditConfig,
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Section(Section),
    Shortcuts,
    About,
}

impl Default for Page {
    fn default() -> Self {
        Page::Section(Section::Appearance)
    }
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Section(s) => s.title(),
            Page::Shortcuts => "Shortcuts",
            Page::About => "About",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::Section(Section::Appearance) => "palette",
            Page::Section(Section::Text) => "type",
            Page::Section(Section::Sidebar) => "panel-left",
            Page::Section(Section::Terminal) => "terminal",
            Page::Section(Section::Behavior) => "sliders",
            Page::Shortcuts => "keyboard",
            Page::About => "info",
        }
    }
}

pub struct SettingsView {
    page: Page,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// Text fields, created when their page is first shown.
    fields: HashMap<&'static str, (Entity<TextField>, Subscription, Subscription)>,
    /// The setting whose list of choices is open.
    open: Option<&'static str>,
    /// The action waiting for its new shortcut.
    recording: Option<Action>,
    /// Typing a shell command instead of picking one.
    custom_shell: bool,
    filter: Entity<TextField>,
    fonts: Vec<String>,
    _filter_changed: Subscription,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    #[cfg(test)]
    pub fn drop_down(&mut self, s: &Setting, cx: &mut Context<Self>) {
        self.page = Page::Section(s.section);
        self.open = Some(s.key);
        cx.notify();
    }

    /// Waiting for the keys of a new shortcut.
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn new(page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let filter = cx.new(|cx| TextField::new("", "Filter shortcuts", cx));
        let filter_changed = cx.subscribe(&filter, |_, _, _: &Changed, cx| cx.notify());
        let mut fonts = cx.text_system().all_font_names();
        fonts.retain(|f| !f.starts_with('.') && !f.is_empty());
        fonts.sort_unstable_by_key(|f| f.to_lowercase());
        fonts.dedup();
        Self {
            page,
            focus,
            scroll: ScrollHandle::new(),
            fields: HashMap::new(),
            open: None,
            recording: None,
            custom_shell: false,
            filter,
            fonts,
            _filter_changed: filter_changed,
        }
    }

    fn save(&mut self, key: &'static str, value: String, cx: &mut Context<Self>) {
        // Deferred: applying the config notifies every view, this one included.
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            if let Err(e) = app::set_setting(cx, key, &value) {
                let _ = this.update(cx, |_, cx| cx.emit(SettingsEvent::Error(e)));
            }
        });
    }

    fn save_binding(&mut self, chord: String, action: &'static str, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            if let Err(e) = app::edit_config(cx, |t| config::edit_binding(t, &chord, action)) {
                let _ = this.update(cx, |_, cx| cx.emit(SettingsEvent::Error(e)));
            }
        });
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        if let Some(action) = self.recording {
            cx.stop_propagation();
            if matches!(ks.key.as_str(), "shift" | "control" | "alt" | "super" | "platform" | "") {
                return;
            }
            let chord = Chord::from_keystroke(&ks.key, &ks.modifiers);
            if ks.key != "escape" || ks.modifiers.modified() {
                if !chord.is_bindable() {
                    cx.emit(SettingsEvent::Error("Use at least Ctrl, Alt or a function key".into()));
                    return;
                }
                if let Some(old) = app::state(cx).config.bindings.action(&chord).filter(|a| *a != action) {
                    cx.emit(SettingsEvent::Error(format!("That was the shortcut for “{}”", old.info().title)));
                }
                self.save_binding(chord.to_string(), action.info().name, cx);
            }
            self.recording = None;
            return cx.notify();
        }
        match ks.key.as_str() {
            "escape" if self.open.take().is_some() => cx.notify(),
            "escape" => cx.emit(SettingsEvent::Close),
            _ => return,
        }
        cx.stop_propagation();
    }

    // ---- controls ----

    fn toggle(&self, s: &'static Setting, value: &str, skin: &Skin, cx: &mut Context<Self>) -> AnyElement {
        let on = value == "true";
        div()
            .id(s.key)
            .flex_none()
            .w(px(36.0))
            .h(px(20.0))
            .p(px(2.0))
            .flex()
            .when(on, |d| d.justify_end())
            .rounded_full()
            .bg(if on { skin.accent } else { skin.border_strong })
            .cursor_pointer()
            .child(div().size(px(16.0)).rounded_full().bg(if on { skin.on_accent } else { skin.text }))
            .on_click(cx.listener(move |this, _, _, cx| this.save(s.key, (!on).to_string(), cx)))
            .into_any_element()
    }

    fn stepper(
        &self,
        s: &'static Setting,
        value: &str,
        (min, max, step): (f32, f32, f32),
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now: f32 = value.parse().unwrap_or(min);
        let hover = skin.hover;
        let arrow = |id: &'static str, icon: &'static str, delta: f32| {
            let next = step_value(now, delta, min, max, step);
            div()
                .id(id)
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(ui::icon(icon, 12.0, if next == now { skin.faint } else { skin.text }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if next != now {
                        this.save(s.key, format_number(next), cx);
                    }
                }))
        };
        boxed(skin)
            .id(s.key)
            .p(px(1.0))
            .child(arrow("less", "chevron-left", -step))
            .child(div().min_w(px(52.0)).text_center().child(format_number(now)))
            .child(arrow("more", "chevron-right", step))
            .into_any_element()
    }

    fn select(
        &self,
        s: &'static Setting,
        value: &str,
        names: Vec<SharedString>,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (hover, open) = (skin.hover, self.open == Some(s.key));
        let list = open.then(|| {
            let rows = names.into_iter().enumerate().map(|(i, name)| {
                let picked = name.as_ref() == value;
                let choice = name.to_string();
                div()
                    .id(i)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(div().flex_1().truncate().child(name))
                    .when(picked, |d| d.child(ui::icon("check", 13.0, skin.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open = None;
                        this.save(s.key, choice.clone(), cx);
                        cx.notify();
                    }))
            });
            deferred(
                div()
                    .id("choices")
                    .absolute()
                    .top(px(32.0))
                    .right_0()
                    .min_w_full()
                    .w(px(230.0))
                    .max_h(px(260.0))
                    .overflow_y_scroll()
                    .p(px(4.0))
                    .rounded(px(9.0))
                    .bg(skin.raised)
                    .border_1()
                    .border_color(skin.border_strong)
                    .shadow(skin.shadow())
                    .occlude()
                    .children(rows)
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.open = None;
                        cx.notify();
                    })),
            )
            .with_priority(4)
        });
        div()
            .relative()
            .flex_none()
            .child(
                boxed(skin)
                    .id(s.key)
                    .px(px(10.0))
                    .gap(px(8.0))
                    .max_w(px(230.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(div().truncate().child(value.to_string()))
                    .child(ui::icon("chevron-down", 12.0, skin.muted))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open = if this.open == Some(s.key) { None } else { Some(s.key) };
                        cx.notify();
                    })),
            )
            .children(list)
            .into_any_element()
    }

    /// The shells of this machine, each with its icon, or a command typed by hand.
    fn shell_list(
        &mut self,
        s: &'static Setting,
        value: &str,
        skin: &Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = app::state(cx);
        let mut choices: Vec<(&'static str, SharedString, Option<String>)> =
            vec![("zap", "Automatic".into(), Some(String::new()))];
        for p in state.all_profiles() {
            let line = app::join_command(&p.program, &p.args);
            choices.push((shell_icon(&p), p.name.into(), Some(line)));
        }
        let words = app::split_command(value);
        let current = match words.split_first() {
            None => Some(("zap", SharedString::from("Automatic"))),
            Some((program, args)) => state.profile_running(program, args).map(|p| (shell_icon(&p), p.name.into())),
        };
        let custom = self.custom_shell || current.is_none();
        let current = current.filter(|_| !custom).unwrap_or(("pencil", "Custom command".into()));
        choices.push(("pencil", "Custom command…".into(), None));

        let (hover, open) = (skin.hover, self.open == Some(s.key));
        let list = open.then(|| {
            let rows = choices.into_iter().enumerate().map(|(i, (icon, name, line))| {
                let picked = name == current.1;
                div()
                    .id(i)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(ui::icon(icon, 14.0, skin.muted))
                    .child(div().flex_1().truncate().child(name))
                    .when(picked, |d| d.child(ui::icon("check", 13.0, skin.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open = None;
                        this.custom_shell = line.is_none();
                        if let Some(line) = &line {
                            this.fields.remove(s.key);
                            this.save(s.key, line.clone(), cx);
                        }
                        cx.notify();
                    }))
            });
            deferred(
                div()
                    .id("choices")
                    .absolute()
                    .top(px(32.0))
                    .right_0()
                    .w(px(300.0))
                    .max_h(px(300.0))
                    .overflow_y_scroll()
                    .p(px(4.0))
                    .rounded(px(9.0))
                    .bg(skin.raised)
                    .border_1()
                    .border_color(skin.border_strong)
                    .shadow(skin.shadow())
                    .occlude()
                    .children(rows)
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.open = None;
                        cx.notify();
                    })),
            )
            .with_priority(4)
        });
        let button = div()
            .relative()
            .flex_none()
            .child(
                boxed(skin)
                    .id(s.key)
                    .w(px(230.0))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(ui::icon(current.0, 14.0, skin.muted))
                    .child(div().flex_1().truncate().child(current.1.clone()))
                    .child(ui::icon("chevron-down", 12.0, skin.muted))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open = if this.open == Some(s.key) { None } else { Some(s.key) };
                        cx.notify();
                    })),
            )
            .children(list);
        let field = custom.then(|| self.text(s, value, window, cx));
        div().flex().flex_col().flex_none().items_end().gap(px(6.0)).child(button).children(field).into_any_element()
    }

    /// A text field that saves when it's left or Enter is pressed.
    fn text(&mut self, s: &'static Setting, value: &str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if !self.fields.contains_key(s.key) {
            let hint = if s.kind == Kind::Color { "#rrggbb" } else { "default" };
            let field = cx.new(|cx| TextField::new(value, hint, cx));
            let focus = field.focus_handle(cx);
            let blur = cx.on_blur(&focus, window, move |this, _, cx| this.commit(s, cx));
            let changed = cx.subscribe(&field, |_, _, _: &Changed, cx| cx.notify());
            self.fields.insert(s.key, (field, blur, changed));
        }
        let skin = app::skin(cx);
        let field = self.fields[s.key].0.clone();
        let swatch = accela_vt::color::parse_spec(field.read(cx).text().as_bytes()).filter(|_| s.kind == Kind::Color);
        boxed(&skin)
            .px(px(10.0))
            .gap(px(8.0))
            .w(px(if s.kind == Kind::Color { 130.0 } else { 230.0 }))
            .children(swatch.map(|c| div().flex_none().size(px(12.0)).rounded(px(3.0)).bg(crate::skin::color(c))))
            .child(field)
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "enter" {
                    this.commit(s, cx);
                }
            }))
    }

    fn commit(&mut self, s: &'static Setting, cx: &mut Context<Self>) {
        let Some((field, ..)) = self.fields.get(s.key) else { return };
        let text = field.read(cx).text().trim().to_string();
        let mut c = (*app::config(cx)).clone();
        if text == s.get(&c) {
            return;
        }
        match s.set(&mut c, &text) {
            Some(()) => self.save(s.key, text, cx),
            None => cx.emit(SettingsEvent::Error(format!("{}: “{text}” isn't valid", s.title))),
        }
    }

    // ---- pages ----

    fn render_setting(&mut self, s: &'static Setting, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let skin = app::skin(cx);
        let config = app::config(cx);
        let value = s.get(&config);
        let changed = value != s.get(&config::Config::default());
        let control = match s.kind {
            Kind::Bool => self.toggle(s, &value, &skin, cx),
            Kind::Number { min, max, step } => self.stepper(s, &value, (min, max, step), &skin, cx),
            Kind::Choice(names) => {
                let names = names.iter().map(|n| SharedString::new_static(n)).collect();
                self.select(s, &value, names, &skin, cx)
            }
            Kind::Font => {
                let names = self.fonts.iter().map(|f| f.clone().into()).collect();
                self.select(s, &value, names, &skin, cx)
            }
            Kind::Theme => {
                let name = |id: &str| themes::find(id).map_or("", |t| t.name);
                let spec = &config.theme;
                let label = if spec.follows_system() {
                    format!("{} / {}", name(spec.light.id), name(spec.dark.id))
                } else {
                    spec.dark.name.to_string()
                };
                ui::button("choose-theme", label, false, &skin)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::OpenThemes)))
                    .into_any_element()
            }
            Kind::Color => self.text(s, &value, window, cx).into_any_element(),
            Kind::Shell => self.shell_list(s, &value, &skin, window, cx),
        };
        row(&skin)
            .group("setting")
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().flex().items_center().gap(px(6.0)).child(s.title).when(changed, |d| {
                        d.child(
                            div()
                                .id(("reset", s.key.as_ptr() as usize))
                                .cursor_pointer()
                                .invisible()
                                .group_hover("setting", |s| s.visible())
                                .tooltip(ui::tip("Back to the default", None))
                                .child(ui::icon("refresh", 12.0, skin.muted))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.fields.remove(s.key);
                                    let this = cx.weak_entity();
                                    cx.defer(move |cx| {
                                        if let Err(e) = app::edit_config(cx, |t| config::edit(t, s.key, None)) {
                                            let _ = this.update(cx, |_, cx| cx.emit(SettingsEvent::Error(e)));
                                        }
                                    });
                                })),
                        )
                    }))
                    .child(div().text_size(px(12.0)).text_color(skin.faint).child(s.help)),
            )
            .child(control)
            .into_any_element()
    }

    fn render_shortcut(&self, action: Action, skin: &Skin, cx: &mut Context<Self>) -> AnyElement {
        let info = action.info();
        let recording = self.recording == Some(action);
        let hover = skin.hover;
        let config = app::config(cx);
        let chords = config.bindings.chords(action).into_iter().map(|chord| {
            let text = chord.to_string();
            div()
                .id(SharedString::from(text.clone()))
                .group("chord")
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(ui::keys(chord, skin))
                .child(
                    div()
                        .id("remove")
                        .cursor_pointer()
                        .invisible()
                        .group_hover("chord", |s| s.visible())
                        .tooltip(ui::tip("Remove this shortcut", None))
                        .child(ui::icon("x", 11.0, skin.muted))
                        .on_click(cx.listener(move |this, _, _, cx| this.save_binding(text.clone(), "none", cx))),
                )
        });
        row(skin)
            .child(ui::icon(info.icon, 14.0, skin.muted))
            .child(div().flex_1().min_w_0().truncate().child(info.title))
            .child(div().flex().items_center().gap(px(8.0)).children(chords))
            .child(
                div()
                    .id(info.name)
                    .px(px(8.0))
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .map(|d| match recording {
                        true => d.bg(skin.accent).text_color(skin.on_accent).child("Press the keys…"),
                        false => d
                            .text_color(skin.muted)
                            .hover(move |s| s.bg(hover))
                            .child(ui::icon("plus", 13.0, skin.muted)),
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.recording = if this.recording == Some(action) { None } else { Some(action) };
                        this.focus.focus(window);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_about(&self, skin: &Skin, cx: &mut Context<Self>) -> AnyElement {
        let line = |k: &'static str, v: String| {
            div()
                .flex()
                .gap(px(12.0))
                .child(div().w(px(110.0)).text_color(skin.faint).child(k))
                .child(div().flex_1().child(v))
        };
        let path = |p: Option<std::path::PathBuf>| {
            p.map(|p| accela_sys::paths::display_path(&p.to_string_lossy())).unwrap_or_else(|| "—".into())
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div().flex().items_center().gap(px(12.0)).child(ui::icon("logo", 34.0, skin.accent)).child(
                    div()
                        .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child("accela"))
                        .child(div().text_color(skin.muted).child(format!("Version {}", env!("CARGO_PKG_VERSION")))),
                ),
            )
            .child(line("Config", path(config::config_path())))
            .child(line("Session", path(accela_sys::paths::state_dir())))
            .child(line("Windowing", cx.compositor_name().to_string()))
            .child(line("Fonts", "JetBrains Mono, Inter (SIL Open Font License), Symbols Nerd Font".into()))
            .child(line("Icons", "Lucide (ISC)".into()))
            .child(
                div().flex().pt(px(6.0)).child(
                    ui::button("website", "Website", false, skin)
                        .on_click(|_, _, cx| cx.open_url("https://github.com/enrell/accela")),
                ),
            )
            .into_any_element()
    }

    fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let skin = app::skin(cx);
        match self.page {
            Page::Section(section) => {
                let settings: Vec<&'static Setting> = SETTINGS.iter().filter(|s| s.section == section).collect();
                settings.into_iter().map(|s| self.render_setting(s, window, cx)).collect()
            }
            Page::Shortcuts => {
                let query = self.filter.read(cx).text().to_lowercase();
                let words: Vec<&str> = query.split_whitespace().collect();
                let field =
                    boxed(&skin).px(px(10.0)).gap(px(8.0)).mb(px(8.0)).child(ui::icon("search", 13.0, skin.muted));
                let mut out = vec![field.child(self.filter.clone()).into_any_element()];
                let config = app::config(cx);
                let found = ACTIONS.iter().filter(|i| {
                    let keys: String = config
                        .bindings
                        .chords(i.action)
                        .iter()
                        .map(|c| format!("{c} {} ", c.caps().join(" ")))
                        .collect();
                    let text = format!("{} {} {keys}", i.title, i.name).to_lowercase();
                    words.iter().all(|w| text.contains(w))
                });
                out.extend(found.map(|i| self.render_shortcut(i.action, &skin, cx)));
                out
            }
            Page::About => vec![self.render_about(&skin, cx)],
        }
    }
}

fn row(skin: &Skin) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.0))
        .min_h(px(44.0))
        .py(px(7.0))
        .border_b_1()
        .border_color(skin.border)
}

fn boxed(skin: &Skin) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(30.0))
        .rounded(px(7.0))
        .bg(skin.hover)
        .border_1()
        .border_color(skin.border)
}

/// Next value in the direction of `delta`, on the grid the step defines.
fn step_value(now: f32, delta: f32, min: f32, max: f32, step: f32) -> f32 {
    let snapped = ((now + delta) / step).round() * step;
    ((snapped.clamp(min, max) * 1000.0).round()) / 1000.0
}

fn format_number(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = app::skin(cx);
        let pages = Section::ALL.map(Page::Section).into_iter().chain([Page::Shortcuts, Page::About]);
        let (hover, current) = (skin.hover, self.page);
        let nav = pages.map(|p| {
            let active = p == current;
            div()
                .id(p.title())
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .cursor_pointer()
                .map(
                    |d| if active { d.bg(skin.selected) } else { d.text_color(skin.muted).hover(move |s| s.bg(hover)) },
                )
                .child(ui::icon(p.icon(), 15.0, if active { skin.accent } else { skin.muted }))
                .child(p.title())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.page = p;
                    this.open = None;
                    this.recording = None;
                    this.scroll = ScrollHandle::new();
                    this.focus.focus(window);
                    cx.notify();
                }))
        });
        let nav = div()
            .flex_none()
            .w(px(176.0))
            .h_full()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .bg(skin.hover)
            .border_r_1()
            .border_color(skin.border)
            .children(nav)
            .child(div().flex_1())
            .child(
                div()
                    .id("edit-config")
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .text_color(skin.muted)
                    .hover(move |s| s.bg(hover))
                    .child(ui::icon("file-text", 15.0, skin.muted))
                    .child("Edit the file")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::EditConfig))),
            );
        let content = self.render_page(window, cx);
        let page: Stateful<Div> = div()
            .id("page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(24.0))
            .pb(px(20.0))
            .flex()
            .flex_col()
            .children(content);
        ui::sheet(&skin, px(780.0))
            .h(px(560.0))
            .max_h_full()
            .max_w_full()
            .track_focus(&self.focus)
            .key_context("Settings")
            .on_key_down(cx.listener(Self::on_key))
            .flex_row()
            .child(nav)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .h(px(56.0))
                            .pl(px(24.0))
                            .pr(px(14.0))
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.page.title()),
                            )
                            .child(
                                ui::icon_button("close-settings", "x", &skin)
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close))),
                            ),
                    )
                    .child(page),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepping_stays_on_the_grid_and_in_range() {
        assert_eq!(step_value(1.3, 0.05, 0.8, 3.0, 0.05), 1.35);
        assert_eq!(step_value(1.33, 0.05, 0.8, 3.0, 0.05), 1.4);
        assert_eq!(step_value(0.0, -1.0, 0.0, 32.0, 1.0), 0.0);
        assert_eq!(step_value(999_500.0, 1000.0, 0.0, 1_000_000.0, 1000.0), 1_000_000.0);
        let mut v = 0.2;
        for _ in 0..16 {
            v = step_value(v, 0.05, 0.2, 1.0, 0.05);
        }
        assert_eq!(v, 1.0, "no drift");
    }

    #[test]
    fn numbers_are_written_the_way_people_do() {
        assert_eq!(format_number(14.0), "14");
        assert_eq!(format_number(1.3), "1.3");
        assert_eq!(format_number(0.05), "0.05");
        assert_eq!(format_number(0.0), "0");
        for s in SETTINGS {
            if let Kind::Number { min, max, step } = s.kind {
                let mut c = config::Config::default();
                let next = step_value(s.get(&c).parse().unwrap(), step, min, max, step);
                assert!(s.set(&mut c, &format_number(next)).is_some(), "{}: {next}", s.key);
            }
        }
    }
}
