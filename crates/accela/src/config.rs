//! The config file: a tiny `key = value` format. Unknown keys and invalid values produce
//! warnings and fall back to defaults; the terminal always starts.
//!
//! [`SETTINGS`] is the single source of truth: the parser, the settings screen and
//! `accela --default-config` all read it, so they can't disagree.

use crate::bindings::Bindings;
use crate::themes::{self, NamedTheme};
use accela_vt::color::{Rgb, Theme, parse_spec};
use std::path::PathBuf;

/// The font compiled into the binary, so accela looks the same on every machine.
pub const BUILTIN_FONT: &str = "JetBrains Mono";
pub const BUILTIN_UI_FONT: &str = "Inter";
pub const BUILTIN_SYMBOLS: &str = "Symbols Nerd Font Mono";

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub theme: ThemeSpec,
    pub colors: Colors,
    pub accent: Option<Rgb>,
    pub opacity: f32,
    pub blur: bool,
    pub pane_gap: f32,
    pub pane_radius: f32,
    pub dim_inactive: f32,
    pub decorations: Decorations,

    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub ligatures: bool,
    pub bold_is_bright: bool,
    pub ui_font: String,
    pub ui_font_size: f32,

    pub sidebar: SidebarMode,
    pub sidebar_width: f32,
    pub sidebar_side: Side,
    pub sidebar_details: bool,

    pub shell: Option<String>,
    pub scrollback: usize,
    pub padding: f32,
    pub cursor_shape: CursorStyle,
    pub cursor_blink: bool,
    pub scroll_speed: f32,
    pub copy_on_select: bool,
    pub right_click: RightClick,
    pub shell_integration: bool,
    pub command_marks: bool,
    pub sticky_command: bool,

    pub restore_session: bool,
    pub keep_running: bool,
    pub tray: bool,
    pub auto_update: bool,
    pub resume_programs: bool,
    pub launch: LaunchMode,
    pub confirm_close: bool,
    pub confirm_paste: bool,
    pub notify_after: u32,
    pub gpu: Gpu,

    pub bindings: Bindings,
    /// `profile = Name: command args…`, listed before the shells found on the machine.
    pub profiles: Vec<(String, String)>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeSpec::default(),
            colors: Colors::default(),
            accent: None,
            opacity: 1.0,
            blur: false,
            pane_gap: 6.0,
            pane_radius: 9.0,
            dim_inactive: 0.2,
            decorations: Decorations::Auto,
            font_family: BUILTIN_FONT.into(),
            font_size: 14.0,
            line_height: 1.3,
            ligatures: false,
            bold_is_bright: false,
            ui_font: BUILTIN_UI_FONT.into(),
            ui_font_size: 13.0,
            sidebar: SidebarMode::Expanded,
            sidebar_width: 232.0,
            sidebar_side: Side::Left,
            sidebar_details: true,
            shell: None,
            scrollback: 10_000,
            padding: 12.0,
            cursor_shape: CursorStyle::Block,
            cursor_blink: true,
            scroll_speed: 1.0,
            copy_on_select: false,
            right_click: RightClick::Menu,
            shell_integration: true,
            command_marks: true,
            sticky_command: true,
            restore_session: true,
            keep_running: false,
            tray: true,
            auto_update: true,
            resume_programs: false,
            launch: LaunchMode::Tab,
            confirm_close: true,
            confirm_paste: true,
            notify_after: 15,
            gpu: Gpu::Auto,
            bindings: Bindings::default(),
            profiles: Vec::new(),
        }
    }
}

/// `theme = nord`, or one per system appearance: `theme = light:github-light, dark:nord`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeSpec {
    pub light: &'static NamedTheme,
    pub dark: &'static NamedTheme,
}

impl Default for ThemeSpec {
    fn default() -> Self {
        Self::single(&themes::THEMES[0])
    }
}

impl ThemeSpec {
    pub fn single(t: &'static NamedTheme) -> Self {
        Self { light: t, dark: t }
    }

    pub fn follows_system(&self) -> bool {
        self.light.id != self.dark.id
    }

    pub fn parse(s: &str) -> Option<Self> {
        if !s.contains(',') {
            return themes::find(s).map(Self::single);
        }
        let mut spec = Self::default();
        let (mut light, mut dark) = (false, false);
        for part in s.split(',') {
            let (which, name) = part.split_once(':')?;
            let theme = themes::find(name.trim())?;
            match which.trim() {
                "light" => (spec.light, light) = (theme, true),
                "dark" => (spec.dark, dark) = (theme, true),
                _ => return None,
            }
        }
        (light && dark).then_some(spec)
    }

    fn write(&self) -> String {
        if self.follows_system() {
            format!("light:{}, dark:{}", self.light.id, self.dark.id)
        } else {
            self.dark.id.to_string()
        }
    }
}

/// Colors set by hand, applied over the theme whatever the order in the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Colors {
    pub foreground: Option<Rgb>,
    pub background: Option<Rgb>,
    pub cursor: Option<Rgb>,
    pub selection: Option<Rgb>,
    pub palette: Vec<(u8, Rgb)>,
}

/// The colors in effect: a theme plus the user's overrides.
#[derive(Clone, Debug, PartialEq)]
pub struct Scheme {
    pub id: &'static str,
    pub term: Theme,
    pub accent: Rgb,
}

macro_rules! choice {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($variant),+ }
        impl $name {
            pub const NAMES: &'static [&'static str] = &[$($text),+];
            pub fn parse(s: &str) -> Option<Self> {
                match s { $($text => Some(Self::$variant),)+ _ => None }
            }
            pub fn name(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }
    };
}

choice!(SidebarMode { Expanded = "expanded", Rail = "rail", Hidden = "hidden" });
choice!(Side { Left = "left", Right = "right" });
choice!(CursorStyle { Block = "block", Bar = "bar", Underline = "underline" });
choice!(RightClick { Menu = "menu", Paste = "paste" });
choice!(
    /// What running `accela` does when a window is already open.
    LaunchMode { Tab = "tab", Window = "window", Process = "process" }
);
choice!(
    /// Who draws the title bar. `auto` lets accela draw it unless the compositor insists.
    Decorations { Auto = "auto", System = "system" }
);
choice!(
    /// Which GPU renders the terminal on machines with more than one.
    Gpu { Auto = "auto", Discrete = "discrete", Any = "any" }
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Text,
    Sidebar,
    Terminal,
    Behavior,
}

impl Section {
    pub const ALL: [Section; 5] =
        [Section::Appearance, Section::Text, Section::Sidebar, Section::Terminal, Section::Behavior];

    pub fn title(self) -> &'static str {
        match self {
            Section::Appearance => "Appearance",
            Section::Text => "Text",
            Section::Sidebar => "Sidebar",
            Section::Terminal => "Terminal",
            Section::Behavior => "Behavior",
        }
    }
}

/// How a setting is edited (and what values it takes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool,
    Number {
        min: f32,
        max: f32,
        step: f32,
    },
    Choice(&'static [&'static str]),
    Theme,
    Font,
    Color,
    /// A command line, picked from the shells of this machine or typed.
    Shell,
}

pub struct Setting {
    pub key: &'static str,
    pub section: Section,
    pub title: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    get: fn(&Config) -> String,
    set: fn(&mut Config, &str) -> Option<()>,
}

impl Setting {
    pub fn get(&self, c: &Config) -> String {
        (self.get)(c)
    }

    /// Parse and store `value`; `None` (and no change) when it's invalid.
    pub fn set(&self, c: &mut Config, value: &str) -> Option<()> {
        if let Kind::Number { min, max, .. } = self.kind {
            value.parse::<f32>().ok().filter(|v| (min..=max).contains(v))?;
        }
        (self.set)(c, value)
    }

    fn expects(&self) -> String {
        match self.kind {
            Kind::Bool => "boolean".into(),
            Kind::Number { min, max, .. } => format!("number ({min}..{max})"),
            Kind::Choice(names) => format!("value ({})", names.join(", ")),
            Kind::Theme => "theme".into(),
            Kind::Color => "color".into(),
            Kind::Font | Kind::Shell => "value".into(),
        }
    }
}

pub fn setting(key: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.key == key)
}

fn parse_bool(v: &str) -> Option<bool> {
    match v {
        "true" | "yes" | "on" => Some(true),
        "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

macro_rules! def {
    ($section:ident, $key:literal, $title:literal, $help:literal, $kind:expr, $get:expr, $set:expr) => {
        Setting { key: $key, section: Section::$section, title: $title, help: $help, kind: $kind, get: $get, set: $set }
    };
}
macro_rules! boolean {
    ($section:ident, $field:ident, $title:literal, $help:literal) => {
        Setting {
            key: stringify!($field),
            section: Section::$section,
            title: $title,
            help: $help,
            kind: Kind::Bool,
            get: |c| c.$field.to_string(),
            set: |c, v| {
                c.$field = parse_bool(v)?;
                Some(())
            },
        }
    };
}
macro_rules! number {
    ($section:ident, $field:ident, $title:literal, $help:literal, $min:literal .. $max:literal, $step:literal) => {
        Setting {
            key: stringify!($field),
            section: Section::$section,
            title: $title,
            help: $help,
            kind: Kind::Number { min: $min, max: $max, step: $step },
            get: |c| c.$field.to_string(),
            set: |c, v| {
                c.$field = v.parse().ok()?;
                Some(())
            },
        }
    };
}
macro_rules! pick {
    ($section:ident, $field:ident, $ty:ident, $title:literal, $help:literal) => {
        Setting {
            key: stringify!($field),
            section: Section::$section,
            title: $title,
            help: $help,
            kind: Kind::Choice($ty::NAMES),
            get: |c| c.$field.name().to_string(),
            set: |c, v| {
                c.$field = $ty::parse(v)?;
                Some(())
            },
        }
    };
}
macro_rules! color {
    ($key:literal, $title:literal, $help:literal, $($field:ident).+) => {
        Setting {
            key: $key,
            section: Section::Appearance,
            title: $title,
            help: $help,
            kind: Kind::Color,
            get: |c| c.$($field).+.map(|v| format!("#{:06x}", v.to_u32())).unwrap_or_default(),
            set: |c, v| {
                c.$($field).+ = if v.is_empty() { None } else { Some(parse_spec(v.as_bytes())?) };
                Some(())
            },
        }
    };
}

pub static SETTINGS: &[Setting] = &[
    def!(
        Appearance,
        "theme",
        "Theme",
        "Pick one with a live preview. The config file can also follow the system: light:github-light, dark:tokyo-night",
        Kind::Theme,
        |c| c.theme.write(),
        |c, v| {
            c.theme = ThemeSpec::parse(v)?;
            Some(())
        }
    ),
    color!("accent", "Accent", "Highlights in the interface; empty uses the theme's", accent),
    number!(Appearance, opacity, "Opacity", "Window background opacity", 0.2..1.0, 0.05),
    boolean!(Appearance, blur, "Blur", "Blur what is behind a translucent window, where the system supports it"),
    number!(Appearance, pane_gap, "Pane gap", "Space around and between panes", 0.0..32.0, 1.0),
    number!(Appearance, pane_radius, "Corner radius", "Rounding of the panes", 0.0..24.0, 1.0),
    number!(Appearance, dim_inactive, "Dim inactive panes", "0 leaves them alone", 0.0..0.8, 0.05),
    pick!(
        Appearance,
        decorations,
        Decorations,
        "Title bar",
        "auto: drawn by accela; system: by the window manager. For new windows"
    ),
    def!(
        Text,
        "font_family",
        "Font",
        "Any installed monospace font; JetBrains Mono is built in",
        Kind::Font,
        |c| c.font_family.clone(),
        |c, v| {
            c.font_family = Some(v).filter(|v| !v.is_empty())?.to_string();
            Some(())
        }
    ),
    number!(Text, font_size, "Font size", "In pixels", 4.0..200.0, 1.0),
    number!(Text, line_height, "Line height", "Relative to the font size", 0.8..3.0, 0.05),
    boolean!(Text, ligatures, "Ligatures", "Join sequences such as => and != when the font has them"),
    boolean!(Text, bold_is_bright, "Bold is bright", "Bold text in colors 0-7 uses colors 8-15"),
    def!(
        Text,
        "ui_font",
        "Interface font",
        "For the sidebar and menus; Inter is built in",
        Kind::Font,
        |c| c.ui_font.clone(),
        |c, v| {
            c.ui_font = Some(v).filter(|v| !v.is_empty())?.to_string();
            Some(())
        }
    ),
    number!(Text, ui_font_size, "Interface size", "In pixels", 9.0..24.0, 1.0),
    pick!(Sidebar, sidebar, SidebarMode, "Sidebar", "expanded, rail (icons only) or hidden"),
    number!(Sidebar, sidebar_width, "Width", "Also set by dragging its edge", 160.0..480.0, 8.0),
    pick!(Sidebar, sidebar_side, Side, "Side", "Which side of the window it sits on"),
    boolean!(Sidebar, sidebar_details, "Details", "Show the directory and git branch under each tab"),
    def!(
        Terminal,
        "shell",
        "Shell",
        "What new tabs run",
        Kind::Shell,
        |c| c.shell.clone().unwrap_or_default(),
        |c, v| {
            c.shell = Some(v).filter(|v| !v.is_empty()).map(str::to_string);
            Some(())
        }
    ),
    number!(Terminal, scrollback, "Scrollback", "Lines of history kept per pane", 0.0..1000000.0, 1000.0),
    number!(Terminal, padding, "Padding", "Space between the text and the pane's edge", 0.0..200.0, 1.0),
    pick!(Terminal, cursor_shape, CursorStyle, "Cursor", "Programs can still change it"),
    boolean!(Terminal, cursor_blink, "Blinking cursor", "Off saves two redraws per second"),
    number!(Terminal, scroll_speed, "Scroll speed", "Multiplier for the wheel and touchpad", 0.1..10.0, 0.1),
    boolean!(Terminal, copy_on_select, "Copy on select", "Selecting text also copies it to the clipboard"),
    pick!(Terminal, right_click, RightClick, "Right click", "Open the menu, or paste"),
    boolean!(
        Terminal,
        shell_integration,
        "Shell integration",
        "Lets accela see where each command starts and ends (bash, zsh, fish, PowerShell, cmd)"
    ),
    boolean!(Terminal, command_marks, "Command marks", "Mark each prompt with its result and duration"),
    boolean!(Terminal, sticky_command, "Sticky command", "Keep the command visible while scrolling its output"),
    boolean!(Behavior, restore_session, "Restore session", "Reopen the tabs and splits of last time"),
    boolean!(
        Behavior,
        keep_running,
        "Keep running when closed",
        "Closing hides the window (Linux: minimizes it) and programs go on. Open accela again to return; Quit ends it"
    ),
    boolean!(Behavior, tray, "Tray icon", "Windows: an icon by the clock that brings accela back and can quit it"),
    boolean!(
        Behavior,
        auto_update,
        "Automatic updates",
        "Look for new releases on GitHub. The Windows installer's copy downloads them and installs them when you quit"
    ),
    boolean!(
        Behavior,
        resume_programs,
        "Resume programs",
        "After quitting, start agents (opencode, claude, codex) and editors again. Needs shell integration"
    ),
    pick!(
        Behavior,
        launch,
        LaunchMode,
        "Opening accela again",
        "Add a tab, a window, or start another process. After a restart"
    ),
    boolean!(Behavior, confirm_close, "Confirm closing", "Ask before closing a pane with a running program"),
    boolean!(
        Behavior,
        confirm_paste,
        "Confirm risky pastes",
        "Ask before pasting several lines into a program that would run them"
    ),
    number!(
        Behavior,
        notify_after,
        "Notify when done",
        "Desktop notification for commands longer than this many seconds, when you're elsewhere; 0 disables",
        0.0..86400.0,
        5.0
    ),
    pick!(Behavior, gpu, Gpu, "GPU", "auto follows the monitor (Linux: the integrated one); needs a restart"),
    color!("foreground", "Text color", "Overrides the theme", colors.foreground),
    color!("background", "Background color", "Overrides the theme", colors.background),
    color!("cursor", "Cursor color", "Overrides the theme", colors.cursor),
    color!("selection", "Selection color", "Overrides the theme", colors.selection),
];

impl Config {
    /// The colors to use when the system is in dark (or light) mode.
    pub fn scheme(&self, dark: bool) -> Scheme {
        let named = if dark { self.theme.dark } else { self.theme.light };
        let mut term = named.theme();
        let c = &self.colors;
        term.foreground = c.foreground.unwrap_or(term.foreground);
        term.background = c.background.unwrap_or(term.background);
        term.cursor = c.cursor.unwrap_or(term.cursor);
        term.selection = c.selection.unwrap_or(term.selection);
        for (i, v) in &c.palette {
            term.palette[*i as usize] = *v;
        }
        Scheme { id: named.id, term, accent: self.accent.unwrap_or(Rgb::from_u32(named.accent)) }
    }
}

pub fn config_path() -> Option<PathBuf> {
    accela_sys::paths::config_file()
}

/// Load the config file; a missing file means defaults.
pub fn load() -> (Config, Vec<String>) {
    let Some(path) = config_path() else { return Default::default() };
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => (Config::default(), vec![e.to_string()]),
    }
}

/// `value  # comment`: a `#` between spaces starts a comment (`#1a1b26` does not).
fn strip_comment(v: &str) -> &str {
    let b = v.as_bytes();
    let cut = (1..b.len())
        .find(|&i| b[i] == b'#' && b[i - 1].is_ascii_whitespace() && b.get(i + 1).is_none_or(u8::is_ascii_whitespace));
    cut.map_or(v, |i| &v[..i]).trim()
}

/// Split a line into key and value; `None` for blanks and comments.
fn split_line(line: &str) -> Option<Result<(&str, &str), ()>> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    Some(line.split_once('=').map(|(k, v)| (k.trim(), strip_comment(v.trim()))).ok_or(()))
}

pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let mut warnings = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let mut warn = |msg: String| warnings.push(format!("line {}: {msg}", n + 1));
        let (key, value) = match split_line(raw) {
            None => continue,
            Some(Ok(kv)) => kv,
            Some(Err(())) => {
                warn("expected `key = value`".into());
                continue;
            }
        };
        if let Some(s) = setting(key) {
            if s.set(&mut c, value).is_none() {
                warn(format!("invalid {} for `{key}`: {value:?}", s.expects()));
            }
            continue;
        }
        match key {
            "bind" => {
                if let Err(e) = c.bindings.apply(value) {
                    warn(format!("bind: {e}"));
                }
            }
            "profile" => match value.split_once(':').map(|(n, cmd)| (n.trim(), cmd.trim())) {
                Some((name, cmd)) if !name.is_empty() && !cmd.is_empty() => {
                    c.profiles.push((name.into(), cmd.into()));
                }
                _ => warn("profile: expected `Name: command`".into()),
            },
            _ => match key.strip_prefix("color").and_then(|i| i.parse::<u8>().ok()) {
                Some(i) => match parse_spec(value.as_bytes()) {
                    Some(v) => c.colors.palette.push((i, v)),
                    None => warn(format!("invalid color for `{key}`: {value:?}")),
                },
                None => warn(format!("unknown key `{key}`")),
            },
        }
    }
    (c, warnings)
}

/// `text` with `key` set to `value` (or removed), leaving comments, order and everything
/// else the user wrote untouched.
pub fn edit(text: &str, key: &str, value: Option<&str>) -> String {
    let is_key = |l: &str| matches!(split_line(l), Some(Ok((k, _))) if k == key);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    // The last assignment wins when parsing, so that's the one to change.
    let last = lines.iter().rposition(|l| is_key(l));
    match (last, value) {
        (Some(i), Some(v)) => {
            let old = lines[i].split_once('=').map_or("", |(_, v)| v.trim());
            let comment = old[strip_comment(old).len()..].to_string();
            lines[i] = format!("{key} = {v}{comment}");
        }
        (Some(_), None) => lines.retain(|l| !is_key(l)),
        (None, Some(v)) => lines.push(format!("{key} = {v}")),
        (None, None) => {}
    }
    finish(text, lines)
}

/// Bind `chord` to `action` (an action name, or `none`), replacing an earlier `bind` of
/// the same chord.
pub fn edit_binding(text: &str, chord: &str, action: &str) -> String {
    let same = |l: &str| {
        matches!(split_line(l), Some(Ok(("bind", v)))
            if v.split_whitespace().next().is_some_and(|c| Bindings::same_chord(c, chord)))
    };
    let mut lines: Vec<String> = text.lines().filter(|l| !same(l)).map(str::to_string).collect();
    lines.push(format!("bind = {chord} {action}"));
    finish(text, lines)
}

/// With the line endings the file had: Notepad's stay Notepad's.
fn finish(old: &str, lines: Vec<String>) -> String {
    let end = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let mut s = lines.join(end);
    s.push_str(end);
    s
}

/// A documented config file with every default, commented out.
pub fn template() -> String {
    let c = Config::default();
    let mut s = String::from("# accela configuration. Changes apply as soon as the file is saved.\n");
    for section in Section::ALL {
        s.push_str(&format!("\n# {}\n", section.title()));
        for d in SETTINGS.iter().filter(|d| d.section == section) {
            let options = match d.kind {
                Kind::Choice(names) => format!(" ({})", names.join(", ")),
                _ => String::new(),
            };
            s.push_str(&format!("\n# {}{options}\n#{} = {}\n", d.help, d.key, d.get(&c)));
        }
    }
    s.push_str(
        "\n# Colors 0-255, over the theme\n#color1 = #f7768e\n\
         \n# Shortcuts: `bind = <keys> <action>`, `bind = <keys> none` gives the keys back to\n\
         # programs, `bind = clear` drops every default. `accela --list-actions` lists them.\n\
         #bind = alt+t new_tab\n\
         \n# Extra entries for the new-tab menu\n#profile = Python: python3 -q\n",
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_keeps_the_line_endings() {
        assert_eq!(edit("opacity = 1\r\n# hi\r\n", "opacity", Some("0.9")), "opacity = 0.9\r\n# hi\r\n");
        assert_eq!(edit_binding("a = b\r\n", "ctrl+x", "none"), "a = b\r\nbind = ctrl+x none\r\n");
    }

    #[test]
    fn empty_is_default() {
        assert_eq!(parse(""), (Config::default(), vec![]));
    }

    #[test]
    fn parses_values_and_trailing_comments() {
        let (c, w) = parse(
            "# comment\nfont_family = Iosevka Term\nfont_size=13.5\nline_height = 1.1  # tight\npadding = 0\n\
             scrollback = 500\nshell = /bin/zsh -l\ncursor_blink = off\nbold_is_bright = yes\ngpu = discrete # hot\n\
             sidebar = rail\ntheme = nord\nprofile = Py: python3 -q\n\
             background = #000000\nforeground = rgb:ff/ff/ff\ncursor=#f00\nselection = #112233  # s\ncolor1 = #ff0000\ncolor255 = #010203\n",
        );
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.font_family, "Iosevka Term");
        assert_eq!((c.font_size, c.line_height, c.padding, c.scrollback), (13.5, 1.1, 0.0, 500));
        assert_eq!(c.shell.as_deref(), Some("/bin/zsh -l"));
        assert!(!c.cursor_blink && c.bold_is_bright);
        assert_eq!((c.gpu, c.sidebar), (Gpu::Discrete, SidebarMode::Rail));
        assert_eq!(c.profiles, [("Py".to_string(), "python3 -q".to_string())]);
        let s = c.scheme(true);
        assert_eq!(s.id, "nord");
        assert_eq!(s.term.background, Rgb(0, 0, 0));
        assert_eq!(s.term.foreground, Rgb(255, 255, 255));
        assert_eq!(s.term.cursor, Rgb(0xf0, 0, 0));
        assert_eq!(s.term.selection, Rgb(0x11, 0x22, 0x33));
        assert_eq!(s.term.palette[1], Rgb(255, 0, 0));
        assert_eq!(s.term.palette[255], Rgb(1, 2, 3));
    }

    #[test]
    fn colors_win_over_the_theme_in_any_order() {
        let a = parse("background = #010101\ntheme = dracula").0.scheme(true);
        let b = parse("theme = dracula\nbackground = #010101").0.scheme(true);
        assert_eq!(a, b);
        assert_eq!(a.term.background, Rgb(1, 1, 1));
    }

    #[test]
    fn themes_can_follow_the_system() {
        let (c, w) = parse("theme = light:github-light, dark:Tokyo Night");
        assert!(w.is_empty(), "{w:?}");
        assert!(c.theme.follows_system());
        assert_eq!((c.scheme(false).id, c.scheme(true).id), ("github-light", "tokyo-night"));
        assert_eq!(parse(&format!("theme = {}", c.theme.write())).0.theme, c.theme);
        for bad in ["nope", "light:nord", "light:nord,dark:wat", "dusk:nord,dark:nord"] {
            assert_eq!(parse(&format!("theme = {bad}")).1.len(), 1, "{bad}");
        }
    }

    #[test]
    fn invalid_values_warn_and_keep_defaults() {
        let (c, w) = parse(
            "font_size = 0\nscrollback = -1\nscrollback = 1.5\ncolor1 = nope\ncolor300 = #fff\nwat = 1\njunk line\n\
             cursor_blink = maybe\ngpu = turbo\nbind = ctrl+x explode\nprofile = x\nfont_family =\n",
        );
        assert_eq!(c, Config::default());
        assert_eq!(w.len(), 12, "{w:?}");
        assert!(w[0].starts_with("line 1: "), "{w:?}");
    }

    #[test]
    fn every_setting_round_trips_its_default() {
        let d = Config::default();
        for s in SETTINGS {
            let mut c = Config::default();
            assert!(s.set(&mut c, &s.get(&d)).is_some() || s.get(&d).is_empty(), "{}", s.key);
            assert_eq!(c, d, "{}", s.key);
        }
        let mut keys: Vec<_> = SETTINGS.iter().map(|s| s.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), SETTINGS.len());
    }

    #[test]
    fn the_template_is_a_valid_config() {
        assert_eq!(parse(&template()), (Config::default(), vec![]), "all commented out");
        let enabled: String = template()
            .lines()
            .map(|l| l.strip_prefix('#').filter(|r| !r.starts_with(' ')).unwrap_or(l))
            .filter(|l| !l.ends_with("= "))
            .map(|l| format!("{l}\n"))
            .collect();
        let (c, w) = parse(&enabled);
        assert!(w.is_empty(), "{w:?}\n{enabled}");
        assert_eq!(c.profiles.len(), 1);
    }

    #[test]
    fn editing_preserves_the_file() {
        let src = "# mine\nfont_size = 13  # small\n\ntheme = nord\nfont_size = 15 # big\n";
        assert_eq!(
            edit(src, "font_size", Some("18")),
            "# mine\nfont_size = 13  # small\n\ntheme = nord\nfont_size = 18 # big\n"
        );
        assert_eq!(edit(src, "font_size", None), "# mine\n\ntheme = nord\n");
        assert_eq!(edit(src, "padding", Some("4")), format!("{src}padding = 4\n"));
        assert_eq!(edit("", "background", Some("#010203")), "background = #010203\n");
        assert_eq!(edit("", "x", None), "\n");
    }

    #[test]
    fn editing_shortcuts_replaces_the_same_chord() {
        let src = "bind = alt+t new_tab\nbind = Shift+Ctrl+x copy\n";
        let out = edit_binding(src, "ctrl+shift+x", "paste");
        assert_eq!(out, "bind = alt+t new_tab\nbind = ctrl+shift+x paste\n");
        assert!(parse(&out).1.is_empty());
    }

    #[test]
    fn key_bindings() {
        let (c, w) = parse("bind = alt+t new_tab\nbind = ctrl+shift+t none\n");
        assert!(w.is_empty(), "{w:?}");
        let m = |ctrl, shift, alt| gpui::Modifiers { control: ctrl, shift, alt, ..Default::default() };
        assert_eq!(c.bindings.get("t", &m(false, false, true)), Some(crate::bindings::Action::NewTab));
        assert_eq!(c.bindings.get("t", &m(true, true, false)), None);
    }
}
