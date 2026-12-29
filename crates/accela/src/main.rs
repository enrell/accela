//! accela: a fast GPU terminal.

// Release builds on Windows are GUI programs: no console window behind ours.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod assets;
mod bindings;
mod boxdraw;
mod chrome;
mod config;
mod frame;
mod fuzzy;
#[cfg(test)]
mod gui_tests;
mod images;
mod keymap;
mod menu;
mod palette;
mod panes;
mod resume;
mod session;
mod settings;
mod sidebar;
mod skin;
mod tabs;
mod terminal;
mod text_field;
mod themes;
mod tray;
mod ui;
mod updater;
mod workspace;

use accela_sys::profiles::Profile;
use accela_sys::{ipc, notify, watch};
use config::{Config, Decorations, LaunchMode};
use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, Window, WindowAppearance, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowHandle, WindowOptions, point, px, size,
};
use session::WindowState;
use std::path::Path;
use std::sync::Arc;
use workspace::{Start, Workspace};

gpui::actions!(accela, [CloseWindow]);

/// Environment variables accela sets for itself that shells must not inherit.
pub static PRIVATE_ENV: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();

/// Windows application id; also names our toasts.
const APP_ID: &str = "enrell.accela";

/// What a new tab runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Launch {
    /// Program and arguments (`-e`); `None` means a shell.
    pub command: Option<Vec<String>>,
    /// Which shell; `None` is the default one.
    pub profile: Option<Profile>,
    pub cwd: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
struct Options {
    launch: Launch,
    /// Where to open when accela is already running; `None` follows the config.
    mode: Option<LaunchMode>,
    profile: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Cli {
    Run(Options),
    /// Print something and leave.
    Print(String),
}

const HELP: &str = "\
accela — a fast GPU terminal

usage: accela [options] [DIR] [-e PROGRAM [ARGS...]]

  DIR, -d, --working-directory DIR   start in DIR
  -e, --command PROGRAM ARGS...      run PROGRAM instead of the shell (must be last)
  -p, --profile NAME                 use this shell (see --list-profiles)
      --tab, --window                where to open if accela is already running
      --new-process                  don't talk to a running accela
      --list-profiles                shells found on this machine
      --list-themes                  built-in themes
      --list-actions                 actions for `bind`, with their shortcuts
      --default-config               print a commented config file
  -V, --version                      print version
  -h, --help                         print this help

config: ~/.config/accela/config, or %APPDATA%\\accela\\config on Windows (or $ACCELA_CONFIG)";

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
    let mut o = Options::default();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-V" | "--version" => return Ok(Cli::Print(format!("accela {}", env!("CARGO_PKG_VERSION")))),
            "-h" | "--help" => return Ok(Cli::Print(HELP.into())),
            "--default-config" => return Ok(Cli::Print(config::template())),
            "--list-themes" => {
                let kind = |dark| if dark { "dark" } else { "light" };
                let lines = themes::THEMES.iter().map(|t| format!("{:<22} {:<5}  {}", t.id, kind(t.dark), t.name));
                return Ok(Cli::Print(lines.collect::<Vec<_>>().join("\n")));
            }
            "--list-actions" => {
                let b = config::load().0.bindings;
                let keys = |a| b.chords(a).iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", ");
                let lines =
                    bindings::ACTIONS.iter().map(|i| format!("{:<18} {:<44} {}", i.name, i.title, keys(i.action)));
                return Ok(Cli::Print(lines.collect::<Vec<_>>().join("\n")));
            }
            "--list-profiles" => {
                let mut state = app::AppState::new(config::load().0, vec![]);
                state.profiles = Arc::new(accela_sys::profiles::discover());
                let lines = state.all_profiles().into_iter();
                let lines =
                    lines.map(|p| format!("{:<28} {} {}", p.name, p.program, p.args.join(" ")).trim_end().to_string());
                return Ok(Cli::Print(lines.collect::<Vec<_>>().join("\n")));
            }
            "-d" | "--working-directory" => o.launch.cwd = Some(it.next().ok_or("missing directory after -d")?),
            "-p" | "--profile" => o.profile = Some(it.next().ok_or("missing name after -p")?),
            "--tab" => o.mode = Some(LaunchMode::Tab),
            "--window" => o.mode = Some(LaunchMode::Window),
            "--new-process" => o.mode = Some(LaunchMode::Process),
            "-e" | "--command" => {
                let rest: Vec<String> = it.by_ref().collect();
                if rest.is_empty() {
                    return Err("missing program after -e".into());
                }
                o.launch.command = Some(rest);
            }
            other if other.starts_with('-') => return Err(format!("unknown argument: {other}")),
            // `accela ~/project`, and what "Open in accela" passes.
            dir if o.launch.cwd.is_none() => o.launch.cwd = Some(dir.to_string()),
            other => return Err(format!("unexpected argument: {other}")),
        }
    }
    Ok(Cli::Run(o))
}

/// Make a directory given on the command line absolute, as seen from `base`.
fn resolve_dir(dir: &str, base: Option<&str>) -> String {
    // Explorer's menu entry passes "C:\Users\." because a final backslash would escape the quote.
    let dir = match dir.strip_suffix(['.']).filter(|d| d.ends_with(['/', '\\'])) {
        Some(root) if root.len() == 1 || root[..root.len() - 1].ends_with(':') => root,
        Some(d) => &d[..d.len() - 1],
        None => dir,
    };
    let path = Path::new(dir);
    match base {
        Some(b) if path.is_relative() => Path::new(b).join(path).to_string_lossy().into_owned(),
        _ => dir.to_string(),
    }
}

/// Open a new terminal window.
pub fn open_window(start: Start, cx: &mut App) -> Option<WindowHandle<Workspace>> {
    let config = app::config(cx);
    // Never larger than the screen it opens on.
    let screen = cx.primary_display().map(|d| d.bounds().size);
    let want = size(px(1080.0), px(680.0));
    let fit = screen.map_or(want, |s| size(want.width.min(s.width * 0.94), want.height.min(s.height * 0.9)));
    let mut bounds = WindowBounds::Windowed(Bounds::centered(None, fit, cx));
    if let Start::Restore(WindowState { bounds: Some([x, y, w, h]), maximized, .. }) = &start {
        let b = Bounds::new(point(px(*x), px(*y)), size(px(*w), px(*h)));
        // The monitor it was on may be gone.
        let visible = cx.displays().iter().any(|d| d.bounds().intersects(&b));
        let b = if visible { b } else { Bounds::centered(None, b.size, cx) };
        bounds = if *maximized { WindowBounds::Maximized(b) } else { WindowBounds::Windowed(b) };
    }
    let system = config.decorations == Decorations::System;
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(bounds),
            app_id: Some("accela".into()),
            titlebar: Some(TitlebarOptions {
                title: Some("accela".into()),
                appears_transparent: !system,
                traffic_light_position: None,
            }),
            window_decorations: Some(if system { WindowDecorations::Server } else { WindowDecorations::Client }),
            window_background: background(&config, config.decorations),
            window_min_size: Some(size(px(360.0), px(240.0))),
            ..Default::default()
        },
        move |window, cx| {
            follow_appearance(window, cx);
            cx.new(|cx| Workspace::new(start, window, cx))
        },
    );
    opened.map_err(|e| eprintln!("accela: cannot open window: {e}")).ok()
}

/// How the window is composited.
pub fn background(config: &Config, decorations: Decorations) -> WindowBackgroundAppearance {
    match (config.opacity < 1.0, config.blur) {
        (false, _) if cfg!(windows) || decorations == Decorations::System => WindowBackgroundAppearance::Opaque,
        (true, true) => WindowBackgroundAppearance::Blurred,
        // Our own rounded corners and shadow need transparency around them.
        _ => WindowBackgroundAppearance::Transparent,
    }
}

/// Match the system's light or dark mode (for `theme = light:…, dark:…`).
pub fn follow_appearance(window: &mut Window, cx: &mut App) {
    let dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
    cx.defer(move |cx| app::set_dark(cx, dark));
}

/// Open a text file with whatever the system uses for text.
/// Whether something was started to show it.
pub fn open_in_editor(path: &Path) -> bool {
    use std::process::{Command, Stdio};
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("notepad.exe");
        c.arg(path);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(path);
        c
    };
    match cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
            true
        }
        Err(e) => {
            eprintln!("accela: cannot open {}: {e}", path.display());
            false
        }
    }
}

/// The Vulkan loader loads *every* installed driver to probe it — including Mesa
/// drivers for hardware that isn't there and lavapipe (CPU rendering) — and several of
/// them pull in LLVM (~40 MB). Select only the drivers for the GPUs actually present.
///
/// `vendors` are the PCI vendor ids of the DRM render nodes. Returns the value for
/// `VK_LOADER_DRIVERS_SELECT`, or `None` to leave the loader alone (user override, no
/// GPU, or a vendor we don't know — then software rendering stays available).
fn vulkan_driver_filter(
    user_configured: bool,
    vendors: &[u32],
    nvidia_proprietary: bool,
    gpu: config::Gpu,
) -> Option<String> {
    if user_configured || vendors.is_empty() {
        return None;
    }
    // Hybrid laptops: the integrated GPU drives the display; waking the discrete one for
    // a terminal costs battery and ~100 MB of driver libraries.
    let hybrid = vendors.contains(&0x10de) && vendors.iter().any(|v| *v != 0x10de);
    let vendors: Vec<u32> = match gpu {
        config::Gpu::Auto if hybrid => vendors.iter().copied().filter(|v| *v != 0x10de).collect(),
        config::Gpu::Discrete if hybrid => vec![0x10de],
        _ => vendors.to_vec(),
    };
    let mut globs: Vec<&str> = Vec::new();
    for v in &vendors {
        let g: &[&str] = match v {
            0x8086 => &["*intel*"],
            0x1002 => &["*radeon*"],
            0x10de if nvidia_proprietary => &["*nvidia*"],
            0x10de => &["*nouveau*"],
            0x1af4 => &["*virtio*"],
            _ => return None,
        };
        for x in g {
            if !globs.contains(x) {
                globs.push(x);
            }
        }
    }
    Some(globs.join(","))
}

fn gpu_vendors() -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/sys/class/drm") else { return Vec::new() };
    let mut v: Vec<u32> = dir
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"))
        .filter_map(|e| std::fs::read_to_string(e.path().join("device/vendor")).ok())
        .filter_map(|s| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// GPU choice for our own renderer. Programs started in the terminal must see the user's
/// real environment, so the variables are taken out of theirs.
fn select_gpu(config: &Config) {
    if cfg!(windows) {
        let name = match config.gpu {
            config::Gpu::Auto => "display",
            config::Gpu::Discrete => "discrete",
            config::Gpu::Any => "any",
        };
        if std::env::var_os("ACCELA_GPU").is_none() {
            // SAFETY: still single-threaded: nothing has spawned a thread yet.
            unsafe { std::env::set_var("ACCELA_GPU", name) };
            let _ = PRIVATE_ENV.set(vec!["ACCELA_GPU"]);
        }
        return;
    }
    let user_configured =
        ["VK_LOADER_DRIVERS_DISABLE", "VK_LOADER_DRIVERS_SELECT", "VK_ICD_FILENAMES", "VK_DRIVER_FILES"]
            .iter()
            .any(|v| std::env::var_os(v).is_some());
    let nvidia = Path::new("/dev/nvidia0").exists();
    if let Some(filter) = vulkan_driver_filter(user_configured, &gpu_vendors(), nvidia, config.gpu) {
        // SAFETY: as above.
        unsafe { std::env::set_var("VK_LOADER_DRIVERS_SELECT", filter) };
        let _ = PRIVATE_ENV.set(vec!["VK_LOADER_DRIVERS_SELECT"]);
    }
}

/// Hand the request to an accela that's already running. True if it took it.
fn forward(args: &[String]) -> bool {
    let env = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"];
    let env = env.iter().filter_map(|k| Some((k.to_string(), std::env::var(k).ok()?))).collect();
    let cwd = std::env::current_dir().ok().map(|d| d.to_string_lossy().into_owned());
    match ipc::send(&ipc::Message { args: args.to_vec(), cwd, env }) {
        Ok(Some(ipc::Reply::Ok)) => true,
        Ok(Some(ipc::Reply::Refused(why))) => {
            eprintln!("accela: {why}");
            false
        }
        Ok(None) => false,
        Err(e) => {
            eprintln!("accela: the running accela did not answer: {e}");
            false
        }
    }
}

/// Show the windows that were closed but kept running. True if there was one.
fn bring_back(cx: &mut App) -> bool {
    let mut returned = false;
    for w in cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()) {
        returned |= w.update(cx, |ws, window, _| ws.show(window)).unwrap_or(false);
    }
    returned
}

/// Put accela in front of the user: its windows, hidden or not.
#[cfg(windows)]
pub fn show_windows(cx: &mut App) {
    if !bring_back(cx) {
        for w in cx.windows() {
            let _ = w.update(cx, |_, window, _| window.activate_window());
        }
    }
    cx.activate(true);
}

/// Open what another launch of accela asked for.
fn open_request(msg: ipc::Message, cx: &mut App) {
    let Ok(Cli::Run(mut o)) = parse_args(msg.args) else { return };
    // Windows that were closed but kept running come back first.
    let returned = bring_back(cx);
    // Just opening accela again is not asking for another tab.
    if returned && o.launch == Launch::default() && o.mode.is_none() && o.profile.is_none() {
        return cx.activate(true);
    }
    o.launch.cwd = match &o.launch.cwd {
        Some(d) => Some(resolve_dir(d, msg.cwd.as_deref())),
        None => msg.cwd.filter(|d| !meaningless(Path::new(d))).or_else(home),
    };
    o.launch.profile = o.profile.as_deref().and_then(|name| find_profile(name, cx));
    let mode = o.mode.unwrap_or(app::config(cx).launch);
    // A window that runs one command is not a place for more tabs.
    let usable = |w: &gpui::AnyWindowHandle, cx: &App| {
        w.downcast::<Workspace>().filter(|w| w.read(cx).is_ok_and(|ws| !ws.is_transient()))
    };
    let existing = cx.active_window().and_then(|w| usable(&w, cx));
    let existing = existing.or_else(|| cx.windows().iter().find_map(|w| usable(w, cx)));
    let token = msg.env.iter().find(|(k, _)| k == "XDG_ACTIVATION_TOKEN").map(|(_, v)| v.clone());
    let shown = match existing.filter(|_| mode != LaunchMode::Window) {
        Some(w) => {
            let launch = o.launch.clone();
            w.update(cx, |ws, window, cx| ws.open_launch(launch, window, cx)).ok().map(|()| w)
        }
        // The first normal window since this accela started: the saved tabs belong in it.
        None if existing.is_none() && o.launch.command.is_none() && restore_saved(cx) => {
            let w = cx.windows().iter().rev().find_map(|w| usable(w, cx));
            if let Some(w) = w {
                let launch = o.launch.clone();
                let _ = w.update(cx, |ws, window, cx| ws.open_launch(launch, window, cx));
            }
            w
        }
        None => None,
    };
    let shown = shown.or_else(|| open_window(Start::Fresh(o.launch), cx));
    cx.activate(true);
    if let (Some(w), Some(token)) = (shown, token) {
        let _ = w.update(cx, |_, window, _| window.activate_window_with_token(&token));
    }
}

/// Bring back the windows of last time. False if there are none, or they aren't ours.
fn restore_saved(cx: &mut App) -> bool {
    let saved = app::memory(cx).session.windows.clone();
    if !app::state(cx).persist || !app::config(cx).restore_session || saved.is_empty() {
        return false;
    }
    for w in saved {
        open_window(Start::Restore(w), cx);
    }
    true
}

fn find_profile(name: &str, cx: &App) -> Option<Profile> {
    let wanted = name.to_lowercase();
    let all = app::state(cx).all_profiles();
    let exact = all.iter().position(|p| p.id == name || p.name.to_lowercase() == wanted);
    let i = exact.or_else(|| all.iter().position(|p| p.name.to_lowercase().contains(&wanted)));
    if i.is_none() {
        eprintln!("accela: no shell called {name}; see accela --list-profiles");
    }
    Some(all[i?].clone())
}

fn run(o: Options, config: Config, warnings: Vec<String>, cx: &mut App) {
    assets::load_fonts(cx);
    let mut state = app::AppState::new(config, warnings);
    cx.set_global(app::Memory::new(session::load()));
    if state.config.shell_integration
        && let Some(dir) = accela_sys::paths::state_dir()
    {
        match accela_sys::integration::prepare(&dir) {
            Ok(dir) => state.integration = Some(dir),
            Err(e) => eprintln!("accela: shell integration: {e}"),
        }
    }
    state.profiles = Arc::new(accela_sys::profiles::discover());
    cx.set_global(state);
    // Only one accela at a time keeps the session, or each would undo the other's.
    let owner = listen(cx);
    cx.global_mut::<app::AppState>().persist = owner;
    notify::init("accela", APP_ID, None);

    cx.on_window_closed(|cx| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        app::save_session_now(cx);
        tray::remove(cx);
        updater::on_quit(cx);
        async {}
    })
    .detach();

    let mut launch = o.launch;
    launch.cwd = launch.cwd.map(|d| {
        let base = std::env::current_dir().ok().map(|b| b.to_string_lossy().into_owned());
        resolve_dir(&d, base.as_deref())
    });
    launch.profile = o.profile.as_deref().and_then(|name| find_profile(name, cx));
    let asked = launch != Launch::default();
    // (`accela -e command` is only that command.)
    if launch.command.is_none() && restore_saved(cx) {
        // `accela ~/project` with a saved session: bring it back and add the new tab.
        if asked && let Some(w) = cx.windows().last().and_then(|w| w.downcast::<Workspace>()) {
            let _ = w.update(cx, |ws, window, cx| ws.open_launch(launch, window, cx));
        }
    } else {
        launch.cwd = launch.cwd.or_else(start_dir);
        open_window(Start::Fresh(launch), cx);
    }
    cx.activate(true);
    watch_config(cx);
    tray::init(cx);
    updater::start(cx);
}

/// Where the first tab starts: the directory accela was run from, unless a launcher or
/// the installer left us somewhere meaningless.
fn start_dir() -> Option<String> {
    let cwd = std::env::current_dir().ok().filter(|d| !meaningless(d));
    cwd.map(|d| d.to_string_lossy().into_owned()).or_else(home)
}

fn home() -> Option<String> {
    Some(accela_sys::paths::home_dir()?.to_string_lossy().into_owned())
}

fn meaningless(dir: &Path) -> bool {
    let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    dir.parent().is_none() || Some(dir) == exe.as_deref() || dir.ends_with("System32") || dir.ends_with("system32")
}

/// Accept requests from later launches. Returns whether this is the accela that keeps the
/// session: there is no other one.
fn listen(cx: &mut App) -> bool {
    let (tx, rx) = async_channel::unbounded();
    let separate = app::config(cx).launch == LaunchMode::Process;
    let server = ipc::serve(move |msg| match tx.send_blocking(msg) {
        _ if separate => ipc::Reply::Refused("set to open every launch by itself".into()),
        Ok(()) => ipc::Reply::Ok,
        Err(_) => ipc::Reply::Refused("shutting down".into()),
    });
    let server = match server {
        Ok(Some(s)) => s,
        // Another accela got there first.
        Ok(None) => return false,
        Err(e) => {
            eprintln!("accela: single instance: {e}");
            return true;
        }
    };
    // Runs once the windows are up: requests wait in the channel until then.
    cx.spawn(async move |cx| {
        let _server = server;
        while let Ok(msg) = rx.recv().await {
            let _ = cx.update(|cx| open_request(msg, cx));
        }
    })
    .detach();
    true
}

/// Apply the config file whenever it's saved.
fn watch_config(cx: &mut App) {
    let Some(path) = config::config_path() else { return };
    let (tx, rx) = async_channel::bounded(1);
    let watcher = watch::watch_file(&path, move || {
        let _ = tx.try_send(());
    });
    // The directory may not exist yet: nothing to watch until accela creates the file.
    let Ok(watcher) = watcher else { return };
    cx.spawn(async move |cx| {
        let _watcher = watcher;
        while rx.recv().await.is_ok() {
            let _ = cx.update(app::reload);
        }
    })
    .detach();
}

/// Release builds have no console on Windows; borrow the one we were started from.
fn print(text: &str) {
    accela_sys::console::attach_parent();
    println!("{text}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse_args(args.iter().cloned()) {
        Ok(Cli::Run(o)) => o,
        Ok(Cli::Print(text)) => return print(&text),
        Err(e) => {
            print(&format!("accela: {e}\n\n{HELP}"));
            std::process::exit(2);
        }
    };
    if let Some(dir) = accela_sys::paths::state_dir() {
        accela_sys::crash::report_to(&dir);
    }
    let (config, warnings) = config::load();
    for w in &warnings {
        eprintln!("accela: config: {w}");
    }
    let mode = options.mode.unwrap_or(config.launch);
    if mode != LaunchMode::Process && forward(&args) {
        return;
    }
    select_gpu(&config);
    Application::new().with_assets(assets::Assets).run(move |cx: &mut App| run(options, config, warnings, cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Result<Cli, String> {
        parse_args(a.iter().map(|s| s.to_string()))
    }

    #[test]
    fn vulkan_drivers_match_present_gpus() {
        use config::Gpu::*;
        let f = |user, v: &[u32], nv, g| vulkan_driver_filter(user, v, nv, g);
        // Hybrid Intel + NVIDIA laptop: integrated by default, discrete or both on request.
        assert_eq!(f(false, &[0x10de, 0x8086], true, Auto).as_deref(), Some("*intel*"));
        assert_eq!(f(false, &[0x10de, 0x8086], true, Discrete).as_deref(), Some("*nvidia*"));
        assert_eq!(f(false, &[0x10de, 0x8086], true, Any).as_deref(), Some("*nvidia*,*intel*"));
        // Single GPU: use it.
        assert_eq!(f(false, &[0x10de], false, Auto).as_deref(), Some("*nouveau*"));
        assert_eq!(f(false, &[0x10de], true, Auto).as_deref(), Some("*nvidia*"));
        assert_eq!(f(false, &[0x1002], false, Auto).as_deref(), Some("*radeon*"));
        // No GPU, unknown vendor, or user override: leave the loader alone (lavapipe stays).
        assert_eq!(f(false, &[], false, Auto), None);
        assert_eq!(f(false, &[0x8086, 0x1234], false, Auto), None);
        assert_eq!(f(true, &[0x8086], false, Auto), None);
    }

    #[test]
    fn cli() {
        assert_eq!(args(&[]), Ok(Cli::Run(Options::default())));
        let launch = Launch {
            command: Some(vec!["htop".into(), "-d".into(), "x".into()]),
            cwd: Some("/tmp".into()),
            profile: None,
        };
        let expected = Options { launch, mode: Some(LaunchMode::Window), profile: Some("fish".into()) };
        assert_eq!(args(&["--window", "-p", "fish", "/tmp", "-e", "htop", "-d", "x"]), Ok(Cli::Run(expected)));
        for bad in [&["-e"][..], &["-d"], &["-p"], &["--bogus"], &["/a", "/b"]] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
        for info in ["-V", "--help", "--list-themes", "--list-actions", "--default-config"] {
            assert!(matches!(args(&[info]), Ok(Cli::Print(t)) if !t.is_empty()), "{info}");
        }
    }

    #[test]
    fn directories_resolve_against_the_caller() {
        assert_eq!(resolve_dir("/abs", Some("/home/me")), "/abs");
        assert_eq!(resolve_dir("proj", None), "proj");
        assert_eq!(resolve_dir(r"C:\Users\me\.", None), r"C:\Users\me");
        assert_eq!(resolve_dir(r"C:\.", None), r"C:\", "a bare drive letter means something else");
        assert_eq!(resolve_dir("/.", None), "/");
        assert_eq!(resolve_dir("dir.", None), "dir.");
        if cfg!(unix) {
            assert_eq!(resolve_dir("proj", Some("/home/me")), "/home/me/proj");
        }
    }
}
