//! Small pieces every part of the interface shares.

use crate::app;
use crate::bindings::{Action, Chord};
use crate::skin::Skin;
use gpui::{
    AnyView, App, Div, ElementId, FontWeight, Hsla, IntoElement, Pixels, SharedString, Stateful, Svg, Window, div,
    prelude::*, px, svg,
};

pub fn icon(name: impl Into<SharedString>, size: f32, color: Hsla) -> Svg {
    svg().path(name).flex_none().size(px(size)).text_color(color)
}

/// The program's own icon.
pub fn logo(size: f32) -> gpui::Img {
    let source = move |window: &mut Window, _: &mut App| Some(Ok(crate::assets::logo(size * window.scale_factor())));
    gpui::img(source).flex_none().size(px(size))
}

/// A square button with just an icon.
pub fn icon_button(id: impl Into<ElementId>, name: &'static str, skin: &Skin) -> Stateful<Div> {
    let (hover, selected) = (skin.hover, skin.selected);
    div()
        .id(id)
        .flex_none()
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(selected))
        .child(icon(name, 16.0, skin.muted))
}

/// A push button. `primary` is the one Enter presses.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool, skin: &Skin) -> Stateful<Div> {
    let (bg, fg) = if primary { (skin.accent, skin.on_accent) } else { (skin.selected, skin.text) };
    div()
        .id(id)
        .px(px(14.0))
        .h(px(30.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .bg(bg)
        .text_color(fg)
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.opacity(0.88))
        .active(|s| s.opacity(0.75))
        .child(label.into())
}

/// Key caps for a shortcut: `Ctrl` `Shift` `T`.
pub fn keys(chord: &Chord, skin: &Skin) -> Div {
    let cap = |text: String| {
        div()
            .px(px(5.0))
            .min_w(px(18.0))
            .h(px(18.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .bg(skin.hover)
            .border_1()
            .border_color(skin.border)
            .text_size(px(10.5))
            .text_color(skin.muted)
            .child(text)
    };
    div().flex().flex_none().gap(px(3.0)).children(chord.caps().into_iter().map(cap))
}

/// Key caps for whatever `action` is bound to, if anything.
pub fn keys_for(action: Action, skin: &Skin, cx: &App) -> Option<Div> {
    app::state(cx).config.bindings.chord(action).map(|c| keys(c, skin))
}

/// `text` as it will act, for a question about it: every way of ending a line is a line, what
/// a paste drops is dropped, and characters that hide or reorder others are spelled out.
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push('\n');
            }
            '\n' => out.push('\n'),
            '\t' => out.push(' '),
            c if c.is_control() => {}
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' => {
                out.push_str(&format!("<U+{:04X}>", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Tooltip with an optional shortcut: `.tooltip(ui::tip("New tab", Some(Action::NewTab)))`.
pub fn tip(text: impl Into<SharedString>, action: Option<Action>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip { text: text.clone(), action }).into()
}

struct Tip {
    text: SharedString,
    action: Option<Action>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let skin = app::skin(cx);
        let config = app::config(cx);
        // GPUI puts the tooltip at the pointer: leave room so it isn't covered.
        div().pl(px(8.0)).pt(px(10.0)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(9.0))
                .py(px(5.0))
                .max_w(px(420.0))
                .rounded(px(7.0))
                .bg(skin.raised)
                .border_1()
                .border_color(skin.border_strong)
                .shadow(skin.shadow())
                .font_family(config.ui_font.clone())
                .text_size(px(12.0))
                .text_color(skin.text)
                .child(self.text.clone())
                .children(self.action.and_then(|a| keys_for(a, &skin, cx))),
        )
    }
}

/// The frame shared by the palette, the settings and dialogs.
pub fn sheet(skin: &Skin, width: Pixels) -> Div {
    div()
        .w(width)
        .flex()
        .flex_col()
        .rounded(px(12.0))
        .bg(skin.raised)
        .border_1()
        .border_color(skin.border_strong)
        .shadow(skin.shadow())
        .overflow_hidden()
        .occlude()
}

/// `1.4s`, `2m 05s`, `1h 03m`: how long a command took.
pub fn duration(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0 => format!("{ms}ms"),
        1..=9 => format!("{}.{}s", s, ms % 1000 / 100),
        10..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn durations_are_short() {
        let d = super::duration;
        assert_eq!(d(12), "12ms");
        assert_eq!(d(1_449), "1.4s");
        assert_eq!(d(42_900), "42s");
        assert_eq!(d(125_000), "2m 05s");
        assert_eq!(d(3_780_000), "1h 03m");
    }
}
