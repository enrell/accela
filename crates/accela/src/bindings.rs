//! Keyboard shortcuts: every action accela has, its defaults, and the
//! `bind = <keys> <action>` config syntax. The command palette and the settings screen
//! are built from the same table.

use std::collections::HashMap;

/// Where an action runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Handled by the window before any terminal sees the key.
    Window,
    /// Handled by the focused terminal.
    Terminal,
}

pub struct ActionInfo {
    pub action: Action,
    /// Name in the config file.
    pub name: &'static str,
    /// Name in the command palette.
    pub title: &'static str,
    pub icon: &'static str,
    pub level: Level,
    /// Default shortcuts on every platform, separated by spaces.
    keys: &'static str,
    /// Extra defaults on Windows, where people expect them.
    windows_keys: &'static str,
}

macro_rules! actions {
    ($($level:ident { $($variant:ident $name:literal $title:literal $icon:literal $keys:literal $($win:literal)? ;)+ })+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Action { $($($variant,)+)+ }

        pub static ACTIONS: &[ActionInfo] = &[$($(ActionInfo {
            action: Action::$variant,
            name: $name,
            title: $title,
            icon: $icon,
            level: Level::$level,
            keys: $keys,
            windows_keys: concat!($($win)?),
        },)+)+];
    };
}

actions! {
    Window {
        NewTab "new_tab" "New tab" "plus" "ctrl+shift+t";
        NewTabFrom "new_tab_with" "New tab with another shell…" "layers" "ctrl+shift+alt+t";
        NewWindow "new_window" "New window" "external-link" "ctrl+shift+n";
        ReopenTab "reopen_tab" "Reopen closed tab" "history" "ctrl+shift+z";
        CloseTab "close_tab" "Close tab" "x" "ctrl+shift+q";
        ClosePane "close_pane" "Close pane" "x" "ctrl+shift+w";
        RenameTab "rename_tab" "Rename tab" "pencil" "ctrl+shift+r";
        NewGroup "new_group" "Put tab in a new group" "folder" "ctrl+shift+g";
        NextTab "next_tab" "Next tab" "chevron-down" "ctrl+tab ctrl+shift+pagedown";
        PrevTab "prev_tab" "Previous tab" "chevron-up" "ctrl+shift+tab ctrl+shift+pageup";
        LastTab "last_tab" "Switch to the last used tab" "history" "ctrl+shift+backspace";
        MoveTabUp "move_tab_up" "Move tab up" "arrow-up" "ctrl+shift+alt+pageup";
        MoveTabDown "move_tab_down" "Move tab down" "arrow-down" "ctrl+shift+alt+pagedown";
        Tab1 "go_to_tab_1" "Go to tab 1" "terminal" "alt+1";
        Tab2 "go_to_tab_2" "Go to tab 2" "terminal" "alt+2";
        Tab3 "go_to_tab_3" "Go to tab 3" "terminal" "alt+3";
        Tab4 "go_to_tab_4" "Go to tab 4" "terminal" "alt+4";
        Tab5 "go_to_tab_5" "Go to tab 5" "terminal" "alt+5";
        Tab6 "go_to_tab_6" "Go to tab 6" "terminal" "alt+6";
        Tab7 "go_to_tab_7" "Go to tab 7" "terminal" "alt+7";
        Tab8 "go_to_tab_8" "Go to tab 8" "terminal" "alt+8";
        TabLast "go_to_tab_last" "Go to the bottom tab" "terminal" "alt+9";
        SplitRight "split_right" "Split right" "split-right" "ctrl+shift+d";
        SplitDown "split_down" "Split down" "split-down" "ctrl+shift+e";
        FocusLeft "focus_left" "Focus pane on the left" "chevron-left" "ctrl+shift+h";
        FocusDown "focus_down" "Focus pane below" "chevron-down" "ctrl+shift+j";
        FocusUp "focus_up" "Focus pane above" "chevron-up" "ctrl+shift+k";
        FocusRight "focus_right" "Focus pane on the right" "chevron-right" "ctrl+shift+l";
        ResizeLeft "resize_left" "Move divider left" "chevron-left" "ctrl+shift+alt+h";
        ResizeDown "resize_down" "Move divider down" "chevron-down" "ctrl+shift+alt+j";
        ResizeUp "resize_up" "Move divider up" "chevron-up" "ctrl+shift+alt+k";
        ResizeRight "resize_right" "Move divider right" "chevron-right" "ctrl+shift+alt+l";
        EqualizePanes "equalize_panes" "Make panes the same size" "columns" "ctrl+shift+alt+e";
        ZoomPane "zoom_pane" "Maximize or restore pane" "maximize" "ctrl+shift+enter";
        PaneToTab "pane_to_tab" "Move pane to a new tab" "external-link" "ctrl+shift+m";
        Broadcast "broadcast_input" "Type in every pane of the tab" "broadcast" "ctrl+shift+i";
        Palette "command_palette" "Command palette" "command" "ctrl+shift+p";
        SwitchTab "switch_tab" "Search tabs and folders…" "search" "ctrl+shift+a";
        Themes "themes" "Change theme…" "palette" "ctrl+shift+alt+p";
        Settings "settings" "Settings" "settings" "ctrl+,";
        Shortcuts "shortcuts" "Keyboard shortcuts" "keyboard" "ctrl+shift+/ ctrl+shift+?";
        EditConfig "edit_config" "Open the config file" "file-text" "ctrl+shift+,  ctrl+shift+<";
        ToggleSidebar "toggle_sidebar" "Collapse or expand the sidebar" "panel-left" "ctrl+shift+b";
        HideSidebar "hide_sidebar" "Hide or show the sidebar" "panel-left-close" "ctrl+shift+alt+b";
        Fullscreen "fullscreen" "Full screen" "maximize" "f11";
        CheckUpdates "check_updates" "Check for updates" "refresh" "";
        RestartToUpdate "restart_to_update" "Restart to update" "arrow-down" "";
        Quit "quit" "Quit accela and stop its programs" "x" "";
    }
    Terminal {
        Copy "copy" "Copy" "copy" "ctrl+shift+c" "ctrl+insert";
        CopyOrInterrupt "copy_or_interrupt" "Copy, or Ctrl+C when nothing is selected" "copy" "" "ctrl+c";
        Paste "paste" "Paste" "clipboard" "ctrl+shift+v" "ctrl+v";
        PastePrimary "paste_primary" "Paste the selection" "clipboard" "shift+insert";
        SelectAll "select_all" "Select everything" "square" "ctrl+shift+alt+a";
        CopyOutput "copy_output" "Copy the last command's output" "copy" "ctrl+shift+y";
        Search "search" "Find in the scrollback" "search" "ctrl+shift+f";
        Hints "hints" "Open or copy something on screen…" "zap" "ctrl+shift+o";
        Clear "clear" "Clear the screen and history" "trash" "ctrl+shift+delete";
        ZoomIn "zoom_in" "Bigger text" "plus" "ctrl+= ctrl++ ctrl+shift+= ctrl+shift++";
        ZoomOut "zoom_out" "Smaller text" "type" "ctrl+-";
        ZoomReset "zoom_reset" "Reset the text size" "type" "ctrl+0";
        ScrollPageUp "scroll_page_up" "Scroll up a page" "arrow-up" "shift+pageup";
        ScrollPageDown "scroll_page_down" "Scroll down a page" "arrow-down" "shift+pagedown";
        ScrollTop "scroll_top" "Scroll to the top" "arrow-up" "shift+home";
        ScrollBottom "scroll_bottom" "Scroll to the bottom" "arrow-down" "shift+end";
        PrevPrompt "prev_prompt" "Previous command" "chevron-up" "ctrl+shift+up";
        NextPrompt "next_prompt" "Next command" "chevron-down" "ctrl+shift+down";
    }
}

/// Older names that keep working in config files.
const ALIASES: &[(&str, Action)] = &[("move_tab_left", Action::MoveTabUp), ("move_tab_right", Action::MoveTabDown)];

impl Action {
    pub fn info(self) -> &'static ActionInfo {
        // The table is generated in the order of the enum.
        &ACTIONS[self as usize]
    }

    pub fn from_name(s: &str) -> Option<Action> {
        let alias = || ALIASES.iter().find(|(n, _)| *n == s).map(|(_, a)| *a);
        ACTIONS.iter().find(|i| i.name == s).map(|i| i.action).or_else(alias)
    }

    /// The tab an action jumps to (`usize::MAX` is the last one).
    pub fn tab_index(self) -> Option<usize> {
        let (first, i) = (Action::Tab1 as usize, self as usize);
        match self {
            Action::TabLast => Some(usize::MAX),
            _ => (first..Action::TabLast as usize).contains(&i).then(|| i - first),
        }
    }
}

/// A key chord, normalized: lowercase key name as GPUI reports it, plus modifiers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub key: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_: bool,
}

impl Chord {
    /// Parse `ctrl+shift+t`, `alt+enter`, `ctrl+plus`, `shift+insert`...
    pub fn parse(s: &str) -> Result<Chord, String> {
        let mut c = Chord { key: String::new(), ctrl: false, shift: false, alt: false, super_: false };
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        // "ctrl++" means the plus key.
        let (mods, key) = match parts.as_slice() {
            [rest @ .., "", ""] => (rest, "+"),
            [rest @ .., key] => (rest, *key),
            [] => return Err("empty shortcut".into()),
        };
        for m in mods {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => c.ctrl = true,
                "shift" => c.shift = true,
                "alt" | "meta" | "opt" => c.alt = true,
                "super" | "cmd" | "win" | "logo" => c.super_ = true,
                other => return Err(format!("unknown modifier `{other}`")),
            }
        }
        let key = key.to_ascii_lowercase();
        c.key = match key.as_str() {
            "" => return Err("missing key".into()),
            "plus" => "+".into(),
            "minus" => "-".into(),
            "equal" | "equals" => "=".into(),
            "return" => "enter".into(),
            "esc" => "escape".into(),
            "pgup" | "page_up" => "pageup".into(),
            "pgdn" | "page_down" => "pagedown".into(),
            "comma" => ",".into(),
            "period" => ".".into(),
            k if k.chars().count() == 1 || is_named_key(k) => k.to_string(),
            k => return Err(format!("unknown key `{k}`")),
        };
        Ok(c)
    }

    pub fn from_keystroke(key: &str, m: &gpui::Modifiers) -> Chord {
        Chord { key: key.to_string(), ctrl: m.control, shift: m.shift, alt: m.alt, super_: m.platform }
    }

    /// Whether this can be a shortcut without taking ordinary typing away.
    pub fn is_bindable(&self) -> bool {
        let function = self.key.len() > 1 && self.key.starts_with('f');
        is_named_key(&self.key) && (function || self.ctrl || self.alt || self.super_ || self.shift)
            || self.key.chars().count() == 1 && (self.ctrl || self.alt || self.super_)
    }

    /// The parts to show as key caps: `["Ctrl", "Shift", "T"]`.
    pub fn caps(&self) -> Vec<String> {
        let mut v = Vec::new();
        let logo = if cfg!(windows) { "Win" } else { "Super" };
        for (on, name) in [(self.ctrl, "Ctrl"), (self.super_, logo), (self.alt, "Alt"), (self.shift, "Shift")] {
            if on {
                v.push(name.to_string());
            }
        }
        v.push(match self.key.as_str() {
            "pageup" => "PgUp".into(),
            "pagedown" => "PgDn".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            "enter" => "Enter".into(),
            "backspace" => "Backspace".into(),
            "delete" => "Del".into(),
            "insert" => "Ins".into(),
            "escape" => "Esc".into(),
            k => {
                let mut c = k.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
            }
        });
        v
    }
}

/// The config syntax, parsed back by [`Chord::parse`].
impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (on, name) in [(self.ctrl, "ctrl+"), (self.shift, "shift+"), (self.alt, "alt+"), (self.super_, "super+")] {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}

fn is_named_key(k: &str) -> bool {
    matches!(
        k,
        "enter"
            | "tab"
            | "space"
            | "backspace"
            | "escape"
            | "delete"
            | "insert"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "up"
            | "down"
            | "left"
            | "right"
    ) || (k.len() >= 2 && k.starts_with('f') && k[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)))
}

/// The key that makes `symbol` with Shift, on a US keyboard.
fn unshifted(symbol: &str) -> Option<&'static str> {
    const SHIFTED: &str = "~_+{}|:\"<>?";
    const BASE: [&str; 11] = ["`", "-", "=", "[", "]", "\\", ";", "'", ",", ".", "/"];
    let mut chars = symbol.chars();
    let (c, None) = (chars.next()?, chars.next()) else { return None };
    SHIFTED.find(c).map(|i| BASE[i])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bindings {
    map: HashMap<Chord, Action>,
}

impl Default for Bindings {
    fn default() -> Self {
        Self::defaults(cfg!(windows))
    }
}

impl Bindings {
    fn defaults(windows: bool) -> Self {
        let mut map = HashMap::new();
        for i in ACTIONS {
            let extra = if windows { i.windows_keys } else { "" };
            for k in i.keys.split_whitespace().chain(extra.split_whitespace()) {
                map.insert(Chord::parse(k).expect("valid default"), i.action);
            }
        }
        Bindings { map }
    }

    pub fn get(&self, key: &str, m: &gpui::Modifiers) -> Option<Action> {
        let chord = Chord::from_keystroke(key, m);
        if let Some(action) = self.map.get(&chord) {
            return Some(*action);
        }
        // Some systems report the symbol that Shift makes (`?`), and no Shift.
        let base = unshifted(key).filter(|_| !chord.shift && (chord.ctrl || chord.alt))?;
        self.map.get(&Chord { key: base.into(), shift: true, ..chord }).copied()
    }

    pub fn action(&self, chord: &Chord) -> Option<Action> {
        self.map.get(chord).copied()
    }

    /// Apply one `bind` value: `<chord> <action>` or `<chord> none` (the key then goes
    /// to the program), or `clear` to drop every default.
    pub fn apply(&mut self, value: &str) -> Result<(), String> {
        let value = value.trim();
        if value == "clear" {
            self.map.clear();
            return Ok(());
        }
        let (chord, action) = value.split_once(char::is_whitespace).ok_or("expected `<keys> <action>`")?;
        let chord = Chord::parse(chord)?;
        match action.trim() {
            "none" | "unbind" => {
                self.map.remove(&chord);
            }
            name => {
                let a = Action::from_name(name).ok_or_else(|| format!("unknown action `{name}`"))?;
                self.map.insert(chord, a);
            }
        }
        Ok(())
    }

    /// Whether two chords written differently are the same (`Shift+Ctrl+X`, `ctrl+shift+x`).
    pub fn same_chord(a: &str, b: &str) -> bool {
        matches!((Chord::parse(a), Chord::parse(b)), (Ok(a), Ok(b)) if a == b)
    }

    /// Chords bound to `action`, the most convenient to show first.
    pub fn chords(&self, action: Action) -> Vec<&Chord> {
        let mut v: Vec<&Chord> = self.map.iter().filter(|(_, a)| **a == action).map(|(c, _)| c).collect();
        let info = action.info();
        let rank = |c: &Chord| {
            let mut defaults = info.keys.split_whitespace().chain(info.windows_keys.split_whitespace());
            // A chord the user chose says more than a default.
            defaults.position(|k| Chord::parse(k).is_ok_and(|d| d == *c)).map_or(0, |i| i + 1)
        };
        v.sort_by_key(|c| (rank(c), c.to_string()));
        v
    }

    pub fn chord(&self, action: Action) -> Option<&Chord> {
        self.chords(action).first().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(ctrl: bool, shift: bool, alt: bool) -> gpui::Modifiers {
        gpui::Modifiers { control: ctrl, shift, alt, ..Default::default() }
    }

    #[test]
    fn symbols_made_with_shift_find_their_shortcut() {
        let mut b = Bindings::defaults(false);
        b.apply("ctrl+shift+; hints").unwrap();
        let ctrl = mods(true, false, false);
        assert_eq!(b.get(":", &ctrl), Some(Action::Hints));
        assert_eq!(b.get("?", &ctrl), Some(Action::Shortcuts));
        assert_eq!(b.get("<", &ctrl), Some(Action::EditConfig));
        assert_eq!(b.get(":", &mods(false, false, false)), None, "typing is typing");
    }

    #[test]
    fn chord_parsing() {
        let c = Chord::parse("Ctrl+Shift+T").unwrap();
        assert!(c.ctrl && c.shift && !c.alt && c.key == "t");
        assert_eq!(Chord::parse("ctrl++").unwrap().key, "+");
        assert_eq!(Chord::parse("ctrl+plus").unwrap().key, "+");
        assert_eq!(Chord::parse("alt+Return").unwrap().key, "enter");
        assert_eq!(Chord::parse("super+f12").unwrap().key, "f12");
        assert!(Chord::parse("hyper+t").is_err());
        assert!(Chord::parse("ctrl+wat").is_err());
        assert!(Chord::parse("ctrl+f99").is_err());
        assert!(Chord::parse("").is_err());
    }

    #[test]
    fn chords_print_what_they_parse() {
        for s in ["ctrl+shift+t", "alt+enter", "ctrl++", "f11", "ctrl+shift+alt+super+pageup", "ctrl+,"] {
            assert_eq!(Chord::parse(s).unwrap().to_string(), s);
        }
        assert_eq!(Chord::parse("ctrl+shift+alt+pageup").unwrap().caps(), ["Ctrl", "Alt", "Shift", "PgUp"]);
        assert_eq!(Chord::parse("ctrl+t").unwrap().caps(), ["Ctrl", "T"]);
    }

    #[test]
    fn only_chords_that_leave_typing_alone_are_bindable() {
        for (s, ok) in
            [("t", false), ("shift+t", false), ("enter", false), ("ctrl+t", true), ("f5", true), ("shift+home", true)]
        {
            assert_eq!(Chord::parse(s).unwrap().is_bindable(), ok, "{s}");
        }
    }

    #[test]
    fn keys_that_belong_to_programs_are_free_by_default() {
        let b = Bindings::defaults(false);
        assert_eq!(b.get("t", &mods(true, true, false)), Some(Action::NewTab));
        assert_eq!(b.get("f", &mods(true, true, false)), Some(Action::Search));
        assert_eq!(b.get("pageup", &mods(false, true, false)), Some(Action::ScrollPageUp));
        for c in 'a'..='z' {
            let k = c.to_string();
            assert_eq!(b.get(&k, &mods(true, false, false)), None, "ctrl+{k}");
            assert_eq!(b.get(&k, &mods(false, false, true)), None, "alt+{k}");
            assert_eq!(b.get(&k, &mods(false, false, false)), None, "{k}");
        }
    }

    #[test]
    fn windows_adds_what_people_expect_there() {
        let b = Bindings::defaults(true);
        assert_eq!(b.get("c", &mods(true, false, false)), Some(Action::CopyOrInterrupt));
        assert_eq!(b.get("v", &mods(true, false, false)), Some(Action::Paste));
        assert_eq!(b.get("c", &mods(true, true, false)), Some(Action::Copy));
    }

    #[test]
    fn the_action_table_is_consistent() {
        let mut chords = HashMap::new();
        for (n, i) in ACTIONS.iter().enumerate() {
            assert_eq!(i.action as usize, n);
            assert_eq!(Action::from_name(i.name), Some(i.action));
            assert!(crate::assets::has_icon(i.icon), "{}: no icon {}", i.name, i.icon);
            for k in i.keys.split_whitespace().chain(i.windows_keys.split_whitespace()) {
                let c = Chord::parse(k).unwrap();
                assert!(c.is_bindable(), "{k}");
                assert_eq!(chords.insert(c, i.name), None, "{k} is a default for two actions");
            }
        }
        assert_eq!(Action::from_name("move_tab_left"), Some(Action::MoveTabUp));
        assert_eq!(Action::Tab1.tab_index(), Some(0));
        assert_eq!(Action::Tab8.tab_index(), Some(7));
        assert_eq!(Action::TabLast.tab_index(), Some(usize::MAX));
        assert_eq!(Action::SplitRight.tab_index(), None);
    }

    #[test]
    fn rebind_unbind_clear() {
        let mut b = Bindings::defaults(false);
        b.apply("alt+t new_tab").unwrap();
        assert_eq!(b.get("t", &mods(false, false, true)), Some(Action::NewTab));
        assert_eq!(b.chord(Action::NewTab).unwrap().to_string(), "alt+t", "the user's choice is shown first");
        b.apply("ctrl+shift+t none").unwrap();
        assert_eq!(b.get("t", &mods(true, true, false)), None);
        b.apply("ctrl+shift+d split_down").unwrap();
        assert_eq!(b.get("d", &mods(true, true, false)), Some(Action::SplitDown));
        assert!(b.apply("ctrl+x frobnicate").is_err());
        assert!(b.apply("ctrl+x").is_err());
        b.apply("clear").unwrap();
        assert_eq!(b.get("f", &mods(true, true, false)), None);
    }
}
