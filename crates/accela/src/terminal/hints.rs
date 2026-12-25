//! Keyboard hints: every link, path, hash and address on screen gets a letter; typing it
//! opens or copies that text without touching the mouse.

use super::{
    TerminalEvent, TerminalView,
    mouse::{open_link, safe_url},
};
use crate::app;
use accela_vt::hints::{self, Hint, HintKind};
use gpui::{Context, Keystroke};

/// Home row first: the most likely targets get the easiest keys.
const LETTERS: &[u8] = b"asdfghjklqwertyuiopzxcvbnm";

pub(super) struct Hints {
    /// Label and target, in screen order.
    pub list: Vec<(String, Hint)>,
    pub typed: String,
}

/// `n` distinct labels, none a prefix of another, as short as possible.
fn labels(n: usize) -> Vec<String> {
    let k = LETTERS.len();
    let letter = |i: usize| LETTERS[i] as char;
    if n <= k {
        return (0..n).map(|i| letter(i).to_string()).collect();
    }
    // Use as few letters as needed as the first of two.
    let double = (n - k).div_ceil(k - 1).min(k);
    let mut v: Vec<String> = (0..k - double).map(|i| letter(i).to_string()).collect();
    for first in (k - double)..k {
        v.extend((0..k).map(|second| format!("{}{}", letter(first), letter(second))));
    }
    v.truncate(n);
    v
}

impl TerminalView {
    pub(super) fn open_hints(&mut self, cx: &mut Context<Self>) {
        let mut found = hints::find(&self.term);
        if found.is_empty() {
            return cx.emit(TerminalEvent::Toast("zap", "No links, paths or hashes on screen".into()));
        }
        // The newest output is at the bottom: that's where the short labels go.
        found.reverse();
        found.truncate(LETTERS.len() * LETTERS.len());
        let list = labels(found.len()).into_iter().zip(found).collect();
        self.hints = Some(Hints { list, typed: String::new() });
        cx.notify();
    }

    /// Keys while hints are shown: letters narrow down, Shift puts the text on the command
    /// line instead, anything else leaves.
    pub(super) fn hint_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(h) = &mut self.hints else { return false };
        let m = &ks.modifiers;
        let mut chars = ks.key.chars();
        let letter = match (chars.next(), chars.next()) {
            (Some(c), None) if !m.control && !m.alt && !m.platform => Some(c.to_ascii_lowercase()),
            _ => None,
        };
        match (ks.key.as_str(), letter) {
            ("shift" | "control" | "alt" | "super", _) => return true,
            ("backspace", _) => {
                h.typed.pop();
            }
            (_, Some(c)) if h.list.iter().any(|(l, _)| l.starts_with(&format!("{}{c}", h.typed))) => {
                h.typed.push(c);
                let Some((_, hint)) = h.list.iter().find(|(l, _)| *l == h.typed) else {
                    cx.notify();
                    return true;
                };
                let hint = hint.clone();
                self.hints = None;
                self.use_hint(hint, m.shift, cx);
            }
            _ => self.hints = None,
        }
        cx.notify();
        true
    }

    fn use_hint(&mut self, hint: Hint, insert: bool, cx: &mut Context<Self>) {
        if insert {
            return self.paste_text(&hint.text, cx);
        }
        // Always the real target: a link's text on screen can say anything.
        let target = hint.target().to_string();
        let short: String = target.chars().take(80).collect();
        if hint.kind == HintKind::Url && safe_url(&target) {
            cx.emit(TerminalEvent::Toast("external-link", format!("Opening {short}").into()));
            return open_link(&target, cx);
        }
        app::write_clipboard(cx, target);
        cx.emit(TerminalEvent::Toast("copy", format!("Copied {short}").into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn labels_are_unambiguous() {
        for n in [0, 1, 5, 26, 27, 60, 300, 676] {
            let l = labels(n);
            assert_eq!(l.len(), n);
            assert_eq!(l.iter().collect::<HashSet<_>>().len(), n);
            for a in &l {
                assert!(!l.iter().any(|b| a != b && b.starts_with(a.as_str())), "{a} is a prefix (n={n})");
            }
        }
        assert_eq!(labels(3), ["a", "s", "d"]);
        assert_eq!(labels(27).iter().filter(|l| l.len() == 1).count(), 25, "only one letter is given up");
    }
}
