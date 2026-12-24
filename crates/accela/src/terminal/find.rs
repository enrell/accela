//! Search in the scrollback: the bar, its keys and the matches.

use super::TerminalView;
use crate::{app, ui};
use accela_vt::search::{self, Match};
use gpui::{Context, Keystroke, MouseButton, div, prelude::*, px};

#[derive(Default)]
pub(super) struct Search {
    pub query: String,
    pub matches: Vec<Match>,
    pub active: Option<usize>,
    /// New output arrived; matches must be recomputed before the next paint.
    pub stale: bool,
}

impl TerminalView {
    pub(super) fn open_search(&mut self, cx: &mut Context<Self>) {
        if self.search.is_none() {
            // Start from the selection, like most editors.
            let query = self.selection_text().filter(|t| !t.contains('\n')).unwrap_or_default();
            self.search = Some(Search { query, ..Default::default() });
            self.update_search(true);
        }
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search = None;
        self.term.scroll_to_bottom();
        cx.notify();
    }

    pub(super) fn search_type(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.search {
            s.query.push_str(text);
            self.update_search(true);
            cx.notify();
        }
    }

    /// Keys while the search bar is open. Everything but terminal shortcuts is eaten.
    pub(super) fn search_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &ks.modifiers;
        let Some(s) = &mut self.search else { return false };
        match ks.key.as_str() {
            "escape" => self.close_search(cx),
            "enter" | "kp_enter" => self.step_search(!m.shift),
            "up" => self.step_search(true),
            "down" => self.step_search(false),
            "f" if m.control && m.shift => self.step_search(true),
            "g" if m.control => self.step_search(m.shift),
            "backspace" => {
                if m.control || m.alt {
                    let trimmed = s.query.trim_end();
                    let cut = trimmed.rfind(' ').map_or(0, |i| i + 1);
                    s.query.truncate(cut);
                } else {
                    s.query.pop();
                }
                self.update_search(true);
            }
            "u" if m.control && !m.shift => {
                s.query.clear();
                self.update_search(true);
            }
            "v" if m.control => {
                if let Some(text) = app::read_clipboard(cx) {
                    s.query.extend(text.chars().filter(|c| !c.is_control()));
                    self.update_search(true);
                }
            }
            _ if (m.control && !m.alt) || (m.alt && !m.control) || m.platform => return false,
            _ => match ks.key_char.as_deref() {
                Some(t) if !t.chars().any(char::is_control) => {
                    s.query.push_str(t);
                    self.update_search(true);
                }
                // Let IME / compose deliver text through the input handler.
                _ => return false,
            },
        }
        cx.notify();
        true
    }

    /// Recompute matches. With `jump`, select the match nearest to the bottom of the
    /// view (searching backwards, like `less`) and scroll to it.
    pub(super) fn update_search(&mut self, jump: bool) {
        let Some(s) = &mut self.search else { return };
        let prev = s.active.and_then(|i| s.matches.get(i)).map(|m| m.start);
        s.matches = search::find_all(&self.term, &s.query);
        s.stale = false;
        if jump {
            let bottom = self.term.visible_line_id(self.term.rows() - 1);
            s.active = search::nearest_above(&s.matches, bottom);
        } else {
            // New output: keep the same match selected if it still exists.
            s.active = prev.and_then(|p| s.matches.iter().position(|m| m.start == p));
        }
        if jump && let Some(m) = s.active.map(|i| s.matches[i]) {
            self.term.scroll_to_line(m.start.line);
        }
    }

    fn step_search(&mut self, older: bool) {
        let Some(s) = &mut self.search else { return };
        s.active = search::step(s.matches.len(), s.active, older);
        if let Some(m) = s.active.map(|i| s.matches[i]) {
            self.term.scroll_to_line(m.start.line);
        }
    }

    pub(super) fn render_search_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let s = self.search.as_ref()?;
        let status = match (s.active, s.matches.len()) {
            (_, 0) if s.query.is_empty() => String::new(),
            (_, 0) => "no matches".to_string(),
            (Some(i), n) if n >= search::MAX_MATCHES => format!("{}/{}+", i + 1, n),
            (Some(i), n) => format!("{}/{}", i + 1, n),
            (None, n) => format!("{n}"),
        };
        let skin = app::skin(cx);
        let none = s.matches.is_empty() && !s.query.is_empty();
        let step = |id: &'static str, icon: &'static str, older: bool| {
            ui::icon_button(id, icon, &skin).size(px(22.0)).on_click(cx.listener(move |this, _, _, cx| {
                this.step_search(older);
                cx.notify();
            }))
        };
        Some(
            div()
                .absolute()
                .top(px(8.0))
                .right(px(14.0))
                .h(px(34.0))
                .pl(px(10.0))
                .pr(px(5.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .rounded(px(9.0))
                .bg(skin.raised)
                .border_1()
                .border_color(if none { skin.error } else { skin.border_strong })
                .shadow(skin.shadow())
                .font_family(self.config.ui_font.clone())
                .text_size(px(self.config.ui_font_size))
                .text_color(skin.text)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(ui::icon("search", 13.0, skin.muted))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .min_w(px(150.0))
                        .max_w(px(320.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(s.query.clone())
                        .child(div().flex_none().w(px(1.5)).h(px(16.0)).bg(skin.accent))
                        .when(s.query.is_empty(), |d| {
                            d.child(div().pl(px(4.0)).text_color(skin.faint).child("Find in the scrollback"))
                        }),
                )
                .child(div().text_color(skin.muted).child(status))
                .child(step("older", "chevron-up", true))
                .child(step("newer", "chevron-down", false))
                .child(
                    ui::icon_button("close-search", "x", &skin)
                        .size(px(22.0))
                        .on_click(cx.listener(|this, _, _, cx| this.close_search(cx))),
                ),
        )
    }
}
