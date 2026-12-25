//! The command palette: a search field over a list. The same component picks commands,
//! tabs, folders, themes and shells.

use crate::app;
use crate::bindings::Chord;
use crate::fuzzy;
use crate::tabs::TabId;
use crate::text_field::{Changed, TextField};
use crate::themes::NamedTheme;
use crate::ui;
use accela_sys::profiles::Profile;
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle, KeyDownEvent, MouseButton,
    ScrollStrategy, SharedString, StyledText, Subscription, UniformListScrollHandle, Window, div, prelude::*, px, rgb,
    uniform_list,
};

const ROW: f32 = 36.0;
const ROWS: usize = 10;

/// What an entry does when picked.
#[derive(Clone)]
pub enum Choice {
    Action(crate::bindings::Action),
    Tab(TabId),
    Folder(String),
    Theme(&'static NamedTheme),
    Shell(Profile),
}

#[derive(Clone)]
pub struct Item {
    pub icon: &'static str,
    pub title: SharedString,
    pub detail: SharedString,
    pub chord: Option<Chord>,
    pub choice: Choice,
    /// Extra words that find this entry.
    pub keywords: &'static str,
}

impl Item {
    pub fn new(icon: &'static str, title: impl Into<SharedString>, choice: Choice) -> Self {
        Self { icon, title: title.into(), detail: "".into(), chord: None, choice, keywords: "" }
    }

    pub fn detail(mut self, d: impl Into<SharedString>) -> Self {
        self.detail = d.into();
        self
    }
}

pub enum PaletteEvent {
    /// The highlighted entry changed (themes are previewed live).
    Highlighted(Choice),
    Picked(Choice),
    Dismissed,
}

pub struct Palette {
    field: Entity<TextField>,
    items: Vec<Item>,
    /// Indices into `items` with the matched positions of the title, best first.
    shown: Vec<(usize, Vec<usize>)>,
    selected: usize,
    scroll: UniformListScrollHandle,
    _changed: Subscription,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

/// Rank `items` for `query`. Without a query everything is shown in the order given.
fn rank(items: &[Item], query: &str) -> Vec<(usize, Vec<usize>)> {
    if query.trim().is_empty() {
        return (0..items.len()).map(|i| (i, Vec::new())).collect();
    }
    let mut scored: Vec<(i32, usize, Vec<usize>)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            if let Some(m) = fuzzy::find(query, &item.title) {
                return Some((m.score + 6, i, m.positions));
            }
            // Fall back to everything else known about the entry.
            let all = format!("{} {} {}", item.title, item.detail, item.keywords);
            fuzzy::find(query, &all).map(|m| (m.score, i, Vec::new()))
        })
        .collect();
    scored.sort_by_key(|(s, i, _)| (std::cmp::Reverse(*s), *i));
    scored.into_iter().map(|(_, i, p)| (i, p)).collect()
}

impl Palette {
    pub fn new(
        items: Vec<Item>,
        placeholder: &'static str,
        selected: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextField::new("", placeholder, cx));
        field.focus_handle(cx).focus(window);
        let changed = cx.subscribe(&field, |this, field, _: &Changed, cx| {
            let query = field.read(cx).text().to_string();
            this.shown = rank(&this.items, &query);
            this.select(0, cx);
        });
        let shown = rank(&items, "");
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_item(selected, ScrollStrategy::Center);
        Self { field, items, shown, selected, scroll, _changed: changed }
    }

    fn choice(&self, i: usize) -> Option<Choice> {
        self.shown.get(i).map(|(i, _)| self.items[*i].choice.clone())
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        self.selected = i.min(self.shown.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Top);
        if let Some(c) = self.choice(self.selected) {
            cx.emit(PaletteEvent::Highlighted(c));
        }
        cx.notify();
    }

    fn pick(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(c) = self.choice(i) {
            cx.emit(PaletteEvent::Picked(c));
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let n = self.shown.len().max(1);
        let ctrl = ks.modifiers.control;
        match ks.key.as_str() {
            "escape" => cx.emit(PaletteEvent::Dismissed),
            "enter" | "kp_enter" => self.pick(self.selected, cx),
            "down" => self.select((self.selected + 1) % n, cx),
            "up" => self.select((self.selected + n - 1) % n, cx),
            "n" | "j" if ctrl => self.select((self.selected + 1) % n, cx),
            "p" | "k" if ctrl => self.select((self.selected + n - 1) % n, cx),
            "tab" => self.select((self.selected + if ks.modifiers.shift { n - 1 } else { 1 }) % n, cx),
            "pagedown" => self.select((self.selected + ROWS).min(n - 1), cx),
            "pageup" => self.select(self.selected.saturating_sub(ROWS), cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_row(&self, row: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let skin = app::skin(cx);
        let (i, positions) = &self.shown[row];
        let item = &self.items[*i];
        let selected = row == self.selected;
        let bold =
            HighlightStyle { color: Some(skin.accent), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
        let ranges = positions.iter().map(|&p| {
            let len = item.title[p..].chars().next().map_or(1, char::len_utf8);
            (p..p + len, bold)
        });
        let title = StyledText::new(item.title.clone()).with_highlights(ranges);
        let swatch = match &item.choice {
            Choice::Theme(t) => Some(swatch(t)),
            _ => None,
        };
        div()
            .id(("entry", row))
            .h(px(ROW))
            .px(px(6.0))
            .child(
                div()
                    .size_full()
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .rounded(px(7.0))
                    .when(selected, |d| d.bg(skin.selected))
                    .child(ui::icon(item.icon, 15.0, if selected { skin.accent } else { skin.muted }))
                    .child(div().flex_none().max_w(px(380.0)).truncate().child(title))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(skin.faint)
                            .text_size(px(12.0))
                            .child(item.detail.clone()),
                    )
                    .children(swatch)
                    .children(item.chord.as_ref().map(|c| ui::keys(c, &skin))),
            )
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.selected != row {
                    this.selected = row;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.pick(row, cx);
                }),
            )
    }
}

/// A miniature of a theme: background, text and a few colors.
fn swatch(t: &NamedTheme) -> gpui::Div {
    let dot = |c: u32| div().size(px(8.0)).rounded_full().bg(rgb(c));
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .px(px(7.0))
        .h(px(20.0))
        .rounded(px(5.0))
        .bg(rgb(t.background))
        .border_1()
        .border_color(gpui::Hsla { a: 0.15, ..rgb(t.foreground).into() })
        .child(dot(t.foreground))
        .children([1, 3, 2, 6, 4, 5].map(|i| dot(t.ansi[i])))
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = app::skin(cx);
        let n = self.shown.len();
        let rows = uniform_list(
            "entries",
            n,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|i| this.render_row(i, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .h(px(ROW * n.min(ROWS) as f32));
        ui::sheet(&skin, px(600.0))
            .key_context("Palette")
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismissed)))
            .child(
                div()
                    .h(px(48.0))
                    .flex_none()
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .border_b_1()
                    .border_color(skin.border)
                    .child(ui::icon("search", 16.0, skin.muted))
                    .child(div().flex_1().text_size(px(15.0)).child(self.field.clone())),
            )
            .child(div().py(px(6.0)).min_h_0().overflow_hidden().map(|d| {
                match n {
                    0 => d.child(
                        div()
                            .h(px(ROW * 2.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(skin.muted)
                            .child("Nothing found"),
                    ),
                    _ => d.child(rows),
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::Action;

    fn titles(items: &[Item], q: &str) -> Vec<String> {
        rank(items, q).into_iter().map(|(i, _)| items[i].title.to_string()).collect()
    }

    #[test]
    fn entries_are_found_by_title_first_then_by_anything() {
        let mut items = vec![
            Item::new("x", "Close tab", Choice::Action(Action::CloseTab)).detail("theme park"),
            Item::new("x", "Change theme…", Choice::Action(Action::Themes)),
            Item::new("x", "Settings", Choice::Action(Action::Settings)),
        ];
        items[2].keywords = "preferences options";
        assert_eq!(titles(&items, " ").len(), 3, "no query: everything, in order");
        assert_eq!(titles(&items, "theme"), ["Change theme…", "Close tab"]);
        assert_eq!(titles(&items, "pref"), ["Settings"]);
        assert!(titles(&items, "zzz").is_empty());
    }
}
