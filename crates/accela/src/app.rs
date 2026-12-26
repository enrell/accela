//! State shared by every window: the configuration, the colors in effect, the shells of
//! this machine and the session. Windows and terminals observe it, so a change to the
//! config file shows up everywhere at once.

use crate::config::{self, Config, Scheme, ThemeSpec};
use crate::session::{self, Session};
use crate::skin::Skin;
use crate::themes::NamedTheme;
use accela_sys::profiles::{Profile, ShellKind};
use gpui::{App, BorrowAppContext, ClipboardItem, Global};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Wait for changes to settle before writing the session to disk.
const SAVE_DELAY: Duration = Duration::from_millis(1500);

pub struct AppState {
    pub config: Arc<Config>,
    pub scheme: Arc<Scheme>,
    pub skin: Skin,
    /// Problems found in the config file, shown once per load.
    pub warnings: Vec<String>,
    pub profiles: Arc<Vec<Profile>>,
    /// Where the shell integration scripts are, once written.
    pub integration: Option<PathBuf>,
    /// The system is in dark mode.
    dark: bool,
    /// Theme being tried out in the palette, not saved yet.
    preview: Option<&'static NamedTheme>,
    /// Off in tests, and when another accela owns the session.
    pub persist: bool,
}

impl Global for AppState {}

/// Bookkeeping that nothing on screen depends on. Apart from [`AppState`], whose observers
/// re-read the config and redraw whenever it is touched.
#[derive(Default)]
pub struct Memory {
    pub session: Session,
    /// What was written last.
    saved: Option<Session>,
    save_pending: bool,
    /// The primary selection, on systems that don't have one.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    selection: Option<String>,
}

impl Global for Memory {}

impl Memory {
    pub fn new(session: Session) -> Self {
        Self { session, ..Default::default() }
    }
}

pub fn memory(cx: &mut App) -> &mut Memory {
    cx.default_global::<Memory>()
}

pub fn recent(cx: &App) -> &[session::Recent] {
    cx.try_global::<Memory>().map_or(&[], |m| &m.session.recent)
}

impl AppState {
    pub fn new(config: Config, warnings: Vec<String>) -> Self {
        let scheme = config.scheme(true);
        Self {
            skin: Skin::new(&scheme),
            scheme: Arc::new(scheme),
            config: Arc::new(config),
            warnings,
            profiles: Arc::default(),
            integration: None,
            dark: true,
            preview: None,
            persist: false,
        }
    }

    fn refresh_scheme(&mut self) {
        let scheme = match self.preview {
            Some(t) => Config { theme: ThemeSpec::single(t), ..(*self.config).clone() }.scheme(t.dark),
            None => self.config.scheme(self.dark),
        };
        self.skin = Skin::new(&scheme);
        self.scheme = Arc::new(scheme);
    }

    /// The shell that new tabs run: `$ACCELA_SHELL`, `shell` in the config, or the best
    /// one found on the machine.
    pub fn default_profile(&self) -> Profile {
        let configured = std::env::var("ACCELA_SHELL").ok().or_else(|| self.config.shell.clone());
        match configured.as_deref().map(split_command).unwrap_or_default().split_first() {
            Some((program, args)) => {
                self.profile_running(program, args).unwrap_or_else(|| custom_profile("", program, args))
            }
            None => match self.profiles.first() {
                Some(p) => p.clone(),
                None => custom_profile("", &accela_pty::Command::default_shell().program, &[]),
            },
        }
    }

    /// Everything the new-tab menu offers: profiles from the config, then the machine's shells.
    pub fn all_profiles(&self) -> Vec<Profile> {
        let own = self.config.profiles.iter().filter_map(|(name, cmd)| {
            let words = split_command(cmd);
            let (program, args) = words.split_first()?;
            Some(custom_profile(name, program, args))
        });
        own.chain(self.profiles.iter().cloned()).collect()
    }

    /// The profile that runs this command, a bare program name standing for its path.
    pub fn profile_running(&self, program: &str, args: &[String]) -> Option<Profile> {
        let stem = |p: &str| {
            let name = p.rsplit(['/', '\\']).next().unwrap_or(p).to_ascii_lowercase();
            name.strip_suffix(".exe").map(str::to_string).unwrap_or(name)
        };
        let bare = !program.contains(['/', '\\']);
        self.all_profiles().into_iter().find(|p| {
            p.args == args && (p.program.eq_ignore_ascii_case(program) || bare && stem(&p.program) == stem(program))
        })
    }

    pub fn profile(&self, id: &str) -> Option<Profile> {
        self.all_profiles().into_iter().find(|p| p.id == id)
    }
}

fn custom_profile(name: &str, program: &str, args: &[String]) -> Profile {
    let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = if name.is_empty() { base } else { name };
    Profile {
        id: format!("custom:{name}"),
        name: name.to_string(),
        program: program.to_string(),
        args: args.to_vec(),
        kind: ShellKind::from_program(program),
    }
}

/// The words of a command as one line that [`split_command`] reads back.
pub fn join_command(program: &str, args: &[String]) -> String {
    let quote = |w: &str| {
        let q = if w.contains('"') { '\'' } else { '"' };
        if w.is_empty() || w.contains([' ', '\t', '"', '\'']) { format!("{q}{w}{q}") } else { w.to_string() }
    };
    std::iter::once(program).chain(args.iter().map(String::as_str)).map(quote).collect::<Vec<_>>().join(" ")
}

/// Split a command written in the config into words. Quotes group; backslashes are plain
/// characters, because Windows paths are full of them.
pub fn split_command(s: &str) -> Vec<String> {
    let (mut words, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => (quote, started) = (Some(c), true),
            (None, c) if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                }
                started = false;
            }
            (_, c) => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

pub fn state(cx: &App) -> &AppState {
    cx.global::<AppState>()
}

pub fn config(cx: &App) -> Arc<Config> {
    state(cx).config.clone()
}

pub fn skin(cx: &App) -> Skin {
    state(cx).skin
}

fn update<R>(cx: &mut App, f: impl FnOnce(&mut AppState) -> R) -> R {
    cx.update_global(|s: &mut AppState, _| f(s))
}

pub fn set_config(cx: &mut App, config: Config, warnings: Vec<String>) {
    update(cx, |s| {
        s.config = Arc::new(config);
        s.warnings = warnings;
        s.refresh_scheme();
        // Turned on while running: new shells get it.
        if s.persist
            && s.config.shell_integration
            && s.integration.is_none()
            && let Some(dir) = accela_sys::paths::state_dir()
        {
            s.integration = accela_sys::integration::prepare(&dir).ok();
        }
    });
}

/// Read the config file again.
pub fn reload(cx: &mut App) {
    let (config, warnings) = config::load();
    let s = state(cx);
    if *s.config != config || s.warnings != warnings {
        set_config(cx, config, warnings);
    }
}

/// Change the config file with `edit` and apply the result.
pub fn edit_config(cx: &mut App, edit: impl FnOnce(&str) -> String) -> Result<(), String> {
    let path = config::config_path().ok_or("no config directory: is HOME set?")?;
    let old = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Never overwrite something we couldn't read.
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let new = edit(&old);
    if new != old {
        accela_sys::paths::write_atomic(&path, new.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let (config, warnings) = config::parse(&new);
    set_config(cx, config, warnings);
    Ok(())
}

pub fn set_setting(cx: &mut App, key: &str, value: &str) -> Result<(), String> {
    edit_config(cx, |text| config::edit(text, key, Some(value)))
}

pub fn set_dark(cx: &mut App, dark: bool) {
    if state(cx).dark != dark {
        update(cx, |s| {
            s.dark = dark;
            s.refresh_scheme();
        });
    }
}

/// Try a theme on without saving it; `None` goes back.
pub fn preview_theme(cx: &mut App, theme: Option<&'static NamedTheme>) {
    if state(cx).preview.map(|t| t.id) != theme.map(|t| t.id) {
        update(cx, |s| {
            s.preview = theme;
            s.refresh_scheme();
        });
    }
}

// ---- session ----

/// Save the session soon. `collect` runs right before writing, once per batch of changes.
pub fn save_session_soon(cx: &mut App) {
    if !state(cx).persist || std::mem::replace(&mut memory(cx).save_pending, true) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DELAY).await;
        let snapshot = cx.update(|cx| {
            memory(cx).save_pending = false;
            let s = collect_session(cx)?;
            // A program animating its title must not keep the disk busy.
            (memory(cx).saved.as_ref() != Some(&s)).then(|| {
                memory(cx).saved = Some(s.clone());
                s
            })
        });
        if let Ok(Some(s)) = snapshot {
            cx.background_executor().spawn(async move { session::save(&s) }).await;
        }
    })
    .detach();
}

/// Save the session now (quitting).
pub fn save_session_now(cx: &mut App) {
    if state(cx).persist
        && let Some(s) = collect_session(cx)
    {
        session::save(&s);
    }
}

/// Save right before the last window closes, when it can no longer be asked.
pub fn save_session_now_with(window: Option<session::WindowState>, cx: &mut App) {
    if state(cx).persist
        && cx.windows().len() == 1
        && let Some(w) = window
    {
        session::save(&Session { windows: vec![w], recent: recent(cx).to_vec() });
    }
}

/// The last tab of the last window was closed on purpose: nothing should come back.
pub fn forget_session_tabs(cx: &mut App) {
    if state(cx).persist && cx.windows().len() == 1 {
        session::save(&Session { windows: Vec::new(), recent: recent(cx).to_vec() });
    }
}

fn collect_session(cx: &mut App) -> Option<Session> {
    let mut windows = Vec::new();
    for w in cx.windows() {
        let Some(w) = w.downcast::<crate::workspace::Workspace>() else { continue };
        windows.extend(w.update(cx, |ws, window, cx| ws.snapshot(window, cx)).ok().flatten());
    }
    // Closing the last window quits: what it had is what should come back.
    if windows.is_empty() {
        return None;
    }
    let session = Session { windows, recent: recent(cx).to_vec() };
    memory(cx).session = session.clone();
    Some(session)
}

/// Remember a folder for the palette, once it's known to exist.
pub fn visit_dir(cx: &mut App, path: Option<String>) {
    let Some(path) = path.filter(|p| !p.starts_with(r"\\") && !p.starts_with("//")) else { return };
    let exists = cx.background_executor().spawn(async move { std::path::Path::new(&path).is_dir().then_some(path) });
    cx.spawn(async move |cx| {
        if let Some(path) = exists.await {
            let _ = cx.update(|cx| {
                memory(cx).session.visit(&path);
                save_session_soon(cx);
            });
        }
    })
    .detach();
}

// ---- primary selection ----

#[cfg(target_os = "linux")]
pub fn write_primary(cx: &mut App, text: String) {
    cx.write_to_primary(ClipboardItem::new_string(text));
}

#[cfg(target_os = "linux")]
pub fn read_primary(cx: &App) -> Option<String> {
    cx.read_from_primary()?.text()
}

/// Windows has no primary selection: keep our own so the middle button works the same.
#[cfg(not(target_os = "linux"))]
pub fn write_primary(cx: &mut App, text: String) {
    memory(cx).selection = Some(text);
}

#[cfg(not(target_os = "linux"))]
pub fn read_primary(cx: &App) -> Option<String> {
    cx.try_global::<Memory>()?.selection.clone()
}

pub fn write_clipboard(cx: &mut App, text: String) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
}

pub fn read_clipboard(cx: &App) -> Option<String> {
    cx.read_from_clipboard()?.text()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_split_into_words() {
        let split = |s| split_command(s).join("|");
        assert_eq!(split("  /bin/zsh -l "), "/bin/zsh|-l");
        assert_eq!(
            split(r#""C:\Program Files\Git\bin\bash.exe" --login"#),
            r"C:\Program Files\Git\bin\bash.exe|--login"
        );
        assert_eq!(split("sh -c 'echo \"hi\"  there' ''"), "sh|-c|echo \"hi\"  there|");
        assert_eq!(split(""), "");
        assert_eq!(split("un'closed quote"), "unclosed quote");
    }

    #[test]
    fn a_configured_command_is_recognised_as_a_profile() {
        let mut s = AppState::new(Config::default(), vec![]);
        let args = ["-d".to_string(), "My Linux".to_string()];
        s.profiles = Arc::new(vec![custom_profile("My Linux (WSL)", r"C:\Windows\System32\wsl.exe", &args)]);
        assert_eq!(s.profile_running("wsl", &args).unwrap().name, "My Linux (WSL)");
        assert!(s.profile_running("wsl.exe", &[]).is_none());
        assert!(s.profile_running(r"D:\wsl.exe", &args).is_none());
        let line = join_command(&s.profiles[0].program, &args);
        assert_eq!(split_command(&line)[1..], args);
    }

    #[test]
    fn profiles_from_the_config_come_first() {
        let (config, _) = config::parse("shell = /bin/zsh -l\nprofile = Py: python3 -q\nprofile = Empty: ''");
        let mut s = AppState::new(config, vec![]);
        s.profiles = Arc::new(vec![custom_profile("Fish", "/usr/bin/fish", &[])]);
        let names: Vec<String> = s.all_profiles().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Py", "Empty", "Fish"]);
        assert_eq!(s.profile("custom:Py").unwrap().args, ["-q"]);
        if std::env::var_os("ACCELA_SHELL").is_none() {
            let d = s.default_profile();
            assert_eq!((d.program.as_str(), d.args.as_slice()), ("/bin/zsh", &["-l".to_string()][..]));
            assert_eq!(d.kind, ShellKind::Zsh);
        }
    }

    #[test]
    fn previews_do_not_touch_the_config() {
        let mut s = AppState::new(Config::default(), vec![]);
        let before = s.scheme.clone();
        s.preview = crate::themes::find("nord");
        s.refresh_scheme();
        assert_eq!(s.scheme.id, "nord");
        s.preview = None;
        s.refresh_scheme();
        assert_eq!(s.scheme, before);
    }
}
