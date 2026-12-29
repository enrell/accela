//! Keys, pasted text and input methods → bytes for the program.

use super::{TerminalEvent, TerminalView};
use crate::bindings::Action;
use crate::{app, keymap};
use accela_sys::profiles::ShellKind;
use accela_vt::input::{InputModes, Key, KeyAction, KeyEvent, Mods, encode_key, encode_paste, encode_text};
use gpui::{
    Bounds, Context, EntityInputHandler, KeyDownEvent, KeyUpEvent, Modifiers, Pixels, Point, UTF16Selection, Window,
    point, px, size,
};
use std::ops::Range;
use std::path::Path;

/// Something the user entered, before encoding: each terminal encodes it for the modes
/// its own program asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Key { key: Key, mods: Mods, text: Option<String>, action: KeyAction },
    Text(String),
    Paste(String),
}

/// Quote a path dropped on the terminal for the shell that's running.
pub(super) fn quote_path(path: &Path, shell: ShellKind) -> String {
    let p = path.to_string_lossy();
    match shell {
        // PowerShell takes much for syntax, and typographic quotes for quotes.
        ShellKind::PowerShell | ShellKind::Nushell
            if p.chars().all(|c| c.is_alphanumeric() || "\\/:._-".contains(c)) =>
        {
            p.into_owned()
        }
        ShellKind::PowerShell => {
            let mut quoted = String::from("'");
            for c in p.chars() {
                if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
                    quoted.push(c);
                }
                quoted.push(c);
            }
            quoted + "'"
        }
        // Nushell has no escapes within single quotes.
        ShellKind::Nushell if p.contains('\'') => format!("\"{}\"", p.replace('\\', r"\\").replace('"', "\\\"")),
        ShellKind::Nushell => format!("'{p}'"),
        ShellKind::Cmd if p.contains([' ', '&', '(', ')', '^', ';', ',']) => format!("\"{p}\""),
        ShellKind::Cmd => p.into_owned(),
        _ => {
            // Windows path dropped on a WSL or Git Bash shell.
            let unix = match (shell, p.as_bytes()) {
                (ShellKind::Wsl, [d, b':', b'\\' | b'/', ..]) => {
                    format!("/mnt/{}{}", d.to_ascii_lowercase() as char, p[2..].replace('\\', "/"))
                }
                (_, [_, b':', b'\\', ..]) => p.replace('\\', "/"),
                _ => p.into_owned(),
            };
            let safe = |c: char| c.is_alphanumeric() || "/._-+@%:,=~".contains(c);
            if unix.chars().all(safe) { unix } else { format!("'{}'", unix.replace('\'', r"'\''")) }
        }
    }
}

/// Alt+V, pressed and let go.
fn alt_v(modes: &InputModes) -> Vec<u8> {
    let mods = Mods { alt: true, ..Mods::NONE };
    let key = |action| encode_key(&KeyEvent { key: Key::Char('v'), mods, text: None, action }, modes);
    let release = modes.wants_release().then(|| key(KeyAction::Release)).flatten();
    [key(KeyAction::Press), release].into_iter().flatten().flatten().collect()
}

impl TerminalView {
    pub(super) fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        if self.failed {
            if matches!(ks.key.as_str(), "enter" | "kp_enter" | "escape") {
                cx.emit(TerminalEvent::Exited);
            }
            return cx.stop_propagation();
        }
        let used = (self.hints.is_some() && self.hint_key(ks, cx))
            || (self.search.is_some() && self.search_key(ks, cx))
            || self.shortcut(ks.key.as_str(), &ks.modifiers, window, cx);
        if used {
            return cx.stop_propagation();
        }
        if self.search.is_some() {
            // The search bar has the keyboard: nothing falls through to the program. Text goes
            // on to the input method, which types it into the query.
            if ks.key_char.is_none() || ks.modifiers.control != ks.modifiers.alt {
                cx.stop_propagation();
            }
            return;
        }
        let Some(key) = keymap::key(ks) else { return };
        let action = if ev.is_held { KeyAction::Repeat } else { KeyAction::Press };
        let input = Input::Key { key, mods: keymap::mods(ks), text: ks.key_char.clone(), action };
        if self.enter(input, cx) {
            cx.stop_propagation();
        }
    }

    pub(super) fn on_key_up(&mut self, ev: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !InputModes::from_term(&self.term).wants_release() || self.failed || self.search.is_some() {
            return;
        }
        let ks = &ev.keystroke;
        let Some(key) = keymap::key(ks) else { return };
        let text = ks.key_char.clone();
        self.enter(Input::Key { key, mods: keymap::mods(ks), text, action: KeyAction::Release }, cx);
    }

    /// Send input here and, when broadcasting, to the other panes. Returns whether it
    /// produced anything.
    fn enter(&mut self, input: Input, cx: &mut Context<Self>) -> bool {
        let sent = self.apply_input(&input, cx);
        if sent && self.broadcast {
            cx.emit(TerminalEvent::Input(input));
        }
        sent
    }

    pub fn apply_input(&mut self, input: &Input, cx: &mut Context<Self>) -> bool {
        let modes = InputModes::from_term(&self.term);
        let bytes = match input {
            Input::Key { key, mods, text, action } => {
                encode_key(&KeyEvent { key: *key, mods: *mods, text: text.as_deref(), action: *action }, &modes)
            }
            Input::Text(t) => Some(encode_text(t, &modes)),
            Input::Paste(t) if t.is_empty() && self.takes_pictures_with_alt_v() => Some(alt_v(&modes)),
            Input::Paste(t) => Some(encode_paste(t, self.term.modes().bracketed_paste)),
        };
        let Some(bytes) = bytes.filter(|b| !b.is_empty()) else { return false };
        self.write(bytes);
        if matches!(input, Input::Key { key: Key::Enter, action: KeyAction::Press, .. }) {
            // For shells that can't say when a command starts (cmd.exe).
            self.term.set_now_ms(self.now_ms());
            self.term.notify_enter();
            self.handle_events(cx);
        }
        if !matches!(input, Input::Key { action: KeyAction::Release, .. }) {
            self.after_input(cx);
        }
        true
    }

    fn after_input(&mut self, cx: &mut Context<Self>) {
        if self.term.display_offset() != 0 {
            self.term.scroll_to_bottom();
        }
        self.schedule_probe(cx);
        self.restart_blink(cx);
        cx.notify();
    }

    // ---- shortcuts ----

    fn shortcut(&mut self, key: &str, m: &Modifiers, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.config.bindings.get(key, m).is_some_and(|a| self.run_action(a, window, cx))
    }

    /// Run a terminal-level action. Returns false if the key should go to the program.
    pub fn run_action(&mut self, action: Action, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let page = self.term.rows().saturating_sub(1).max(1) as isize;
        match action {
            Action::Copy => self.copy(cx),
            Action::CopyOrInterrupt if !self.has_selection() => return false,
            Action::CopyOrInterrupt => {
                self.copy(cx);
                self.selection = None;
                cx.notify();
            }
            Action::Paste => self.paste_clipboard(cx),
            Action::PastePrimary => self.paste(app::read_primary(cx), cx),
            Action::SelectAll => self.select_all(cx),
            Action::CopyOutput => self.copy_last_output(cx),
            Action::Search => self.open_search(cx),
            Action::Hints => self.open_hints(cx),
            Action::Clear => self.clear(cx),
            Action::ZoomIn => self.zoom(1.0, cx),
            Action::ZoomOut => self.zoom(-1.0, cx),
            Action::ZoomReset => self.zoom(0.0, cx),
            Action::ScrollPageUp => self.scroll_lines(page, cx),
            Action::ScrollPageDown => self.scroll_lines(-page, cx),
            Action::ScrollTop => self.scroll_lines(isize::MAX / 2, cx),
            Action::ScrollBottom => self.scroll_lines(isize::MIN / 2, cx),
            Action::PrevPrompt | Action::NextPrompt => {
                self.term.scroll_to_prompt(action == Action::PrevPrompt);
                cx.notify();
            }
            // Window-level actions are handled by the workspace before we see the key.
            _ => return false,
        }
        true
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.selection = None;
        if !cfg!(windows) {
            self.term.clear_screen_and_history(true);
        } else {
            // The Windows console keeps its own copy of the screen: have the shell clear it,
            // or the two disagree about where the cursor is.
            self.term.clear_history();
            if self.shell == ShellKind::Cmd && self.term.at_prompt() {
                self.apply_input(&Input::Text("cls".into()), cx);
                let enter = Input::Key { key: Key::Enter, mods: Mods::NONE, text: None, action: KeyAction::Press };
                self.apply_input(&enter, cx);
            } else if !self.term.modes().alt_screen {
                let mods = Mods { ctrl: true, ..Mods::NONE };
                let ctrl_l = Input::Key { key: Key::Char('l'), mods, text: None, action: KeyAction::Press };
                self.apply_input(&ctrl_l, cx);
            }
        }
        cx.notify();
    }

    fn zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.font_size = if delta == 0.0 { self.config.font_size } else { (self.font_size + delta).clamp(6.0, 72.0) };
        cx.notify();
    }

    fn scroll_lines(&mut self, lines: isize, cx: &mut Context<Self>) {
        if !self.term.modes().alt_screen {
            self.term.scroll_display(lines);
            cx.notify();
        }
    }

    // ---- clipboard ----

    pub fn has_selection(&self) -> bool {
        self.selection_text().is_some()
    }

    pub(super) fn selection_text(&self) -> Option<String> {
        let text = self.selection?.range(&self.term)?.text(&self.term);
        (!text.is_empty()).then_some(text)
    }

    pub(super) fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selection_text() {
            app::write_clipboard(cx, text);
        }
    }

    pub(super) fn paste(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        let Some(text) = text.filter(|t| !t.is_empty()) else {
            // An image, most likely. Programs that accept one (opencode) take an empty paste as
            // the cue to look at the clipboard themselves; to the others it is nothing. Claude
            // Code has a key for it on Windows, see `apply_input`.
            if self.term.modes().bracketed_paste {
                self.paste_text("", cx);
            }
            return;
        };
        // A program that knows about pastes keeps the lines together; any other runs them
        // one by one as they arrive.
        let runs = text.contains(['\n', '\r']) && !self.term.modes().bracketed_paste;
        if runs && self.config.confirm_paste && !self.term.modes().alt_screen {
            cx.emit(TerminalEvent::ConfirmPaste(text));
        } else {
            self.paste_text(&text, cx);
        }
    }

    /// Claude Code on Windows does nothing with an empty paste: it looks at the clipboard when
    /// told to with Alt+V. Installed with npm, it goes by the name of its package.
    fn takes_pictures_with_alt_v(&self) -> bool {
        let is_claude = |name: &str| ["claude", "claude-code"].iter().any(|c| name.eq_ignore_ascii_case(c));
        cfg!(windows) && self.process.as_ref().is_some_and(|p| is_claude(&p.name))
    }

    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.enter(Input::Paste(text.to_string()), cx);
    }

    pub(super) fn drop_files(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        if self.send_image_files(paths, cx) {
            return;
        }
        let quoted: Vec<String> = paths.iter().map(|p| quote_path(p, self.shell)).collect();
        self.paste(Some(quoted.join(" ") + " "), cx);
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_text.as_ref().map(|t| 0..t.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_text = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        // Committed IME / compose text. Strip controls: it's text, never commands.
        self.marked_text = None;
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if self.failed || clean.is_empty() {
            return cx.notify();
        }
        if self.search.is_some() {
            return self.search_type(&clean, cx);
        }
        self.enter(Input::Text(clean), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let m = self.metrics?;
        let (row, col) = self.term.cursor();
        let o = self.grid_bounds.origin;
        Some(Bounds::new(point(o.x + m.cell_w * col as f32, o.y + m.cell_h * row as f32), size(m.cell_w, m.cell_h)))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

/// Keep the caret rectangle type in one place for the painter.
pub(super) fn thin() -> Pixels {
    px(2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_paths_are_quoted_for_the_shell() {
        use ShellKind::*;
        let q = |p: &str, s| quote_path(Path::new(p), s);
        assert_eq!(q("/tmp/plain-file_1.txt", Bash), "/tmp/plain-file_1.txt");
        assert_eq!(q("/tmp/it's here", Zsh), r"'/tmp/it'\''s here'");
        assert_eq!(q("/tmp/$(rm -rf ~)", Fish), "'/tmp/$(rm -rf ~)'");
        assert_eq!(q(r"C:\Users\Jo\a b.txt", PowerShell), r"'C:\Users\Jo\a b.txt'");
        assert_eq!(q(r"C:\it's $x", PowerShell), r"'C:\it''s $x'");
        assert_eq!(q(r"C:\Program Files\x", Cmd), "\"C:\\Program Files\\x\"");
        assert_eq!(q(r"C:\Users\Jo\a.txt", Cmd), r"C:\Users\Jo\a.txt");
        assert_eq!(q(r"C:\Users\Jo\a b.txt", Wsl), "'/mnt/c/Users/Jo/a b.txt'");
        assert_eq!(q(r"D:\x\y", Bash), "D:/x/y");
    }
}
