//! New releases: found and downloaded in the background, installed on the way out, so that no
//! running program is ever stopped for an update. "Restart to update" does it right away.
//!
//! Only an accela put there by the Windows installer updates itself; others are told.

use crate::workspace::Workspace;
use crate::{PRIVATE_ENV, app, tray};
use accela_sys::update::{self, Installer};
use gpui::{App, Global};
use std::path::PathBuf;
use std::time::Duration;

/// Not while accela is starting.
const FIRST_CHECK: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

struct Ready {
    version: String,
    setup: PathBuf,
    installer: Installer,
}

#[derive(Default)]
struct Updater {
    ready: Option<Ready>,
    checking: bool,
    /// Open accela again once installed.
    relaunch: bool,
    /// The version last announced.
    told: Option<String>,
}

impl Global for Updater {}

enum Found {
    Nothing,
    /// Newer, but not ours to install.
    Available(String),
    Ready(Ready),
}

/// The version that waits to be installed.
pub fn ready_version(cx: &App) -> Option<String> {
    Some(cx.try_global::<Updater>()?.ready.as_ref()?.version.clone())
}

/// Look now and then, if `auto_update` is on. Builds from `cargo run` never do.
pub fn start(cx: &mut App) {
    if cfg!(debug_assertions) || !app::state(cx).persist {
        return;
    }
    cx.spawn(async move |cx| {
        let mut wait = FIRST_CHECK;
        loop {
            cx.background_executor().timer(wait).await;
            wait = EVERY;
            let alive = cx.update(|cx| {
                if app::config(cx).auto_update {
                    check(false, cx);
                }
            });
            if alive.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// Look for a new release, and fetch it. `asked` says the user wants an answer either way.
pub fn check(asked: bool, cx: &mut App) {
    let updater = cx.default_global::<Updater>();
    if std::mem::replace(&mut updater.checking, true) {
        return;
    }
    let managed = std::env::current_exe().is_ok_and(|exe| update::installed_by_installer(&exe));
    let dir = accela_sys::paths::state_dir().map(|d| d.join("updates"));
    let work = cx.background_executor().spawn(async move {
        let release = update::latest()?;
        if !update::is_newer(&release.version, env!("CARGO_PKG_VERSION")) {
            return Ok(Found::Nothing);
        }
        let version = release.version;
        Ok::<_, std::io::Error>(match (release.installer.filter(|_| managed), dir) {
            (Some(installer), Some(dir)) => {
                let setup = update::download(&installer, &dir)?;
                Found::Ready(Ready { version, setup, installer })
            }
            _ => Found::Available(version),
        })
    });
    cx.spawn(async move |cx| {
        let found = work.await;
        let _ = cx.update(|cx| report(found, asked, cx));
    })
    .detach();
}

fn report(found: std::io::Result<Found>, asked: bool, cx: &mut App) {
    cx.default_global::<Updater>().checking = false;
    // Without being asked, each version is announced once and failures stay quiet.
    let news = |version: &str, cx: &mut App| {
        let told = &mut cx.default_global::<Updater>().told;
        let new = told.as_deref() != Some(version);
        *told = Some(version.to_string());
        new || asked
    };
    match found {
        Err(e) if asked => announce(format!("Couldn't check for updates: {e}"), cx),
        Err(e) => eprintln!("accela: update: {e}"),
        Ok(Found::Nothing) if asked => {
            announce(format!("accela {} is the latest version", env!("CARGO_PKG_VERSION")), cx);
        }
        Ok(Found::Nothing) => {}
        Ok(Found::Available(version)) => {
            if news(&version, cx) {
                announce(format!("accela {version} is out: github.com/{}/releases", update::REPOSITORY), cx);
            }
        }
        Ok(Found::Ready(ready)) => {
            let version = ready.version.clone();
            cx.default_global::<Updater>().ready = Some(ready);
            tray::sync(cx);
            if news(&version, cx) {
                let how = if app::config(cx).auto_update {
                    "it installs when you quit, or restart to update"
                } else {
                    "restart to update"
                };
                announce(format!("accela {version} is ready: {how}"), cx);
            }
        }
    }
}

/// A toast in every window, or a notification if none is in sight.
fn announce(text: String, cx: &mut App) {
    let mut seen = false;
    for window in cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()) {
        let shown = window.update(cx, |ws, _, cx| {
            ws.toast("info", text.clone(), cx);
            !ws.is_hidden()
        });
        seen |= shown.unwrap_or(false);
    }
    if !seen {
        accela_sys::notify::notify("accela", &text);
    }
}

/// Whether another process of this very program is running: the installer would end it.
pub fn blocked() -> bool {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        return accela_sys::process::others_running(&exe);
    }
    false
}

/// Have the next quit open accela again.
pub fn relaunch_after_quit(cx: &mut App) {
    cx.default_global::<Updater>().relaunch = true;
}

/// Start the installer if a version waits. Call as the last thing before leaving.
pub fn on_quit(cx: &mut App) {
    let auto = app::config(cx).auto_update;
    let Some(updater) = cx.try_global::<Updater>() else { return };
    let Some(ready) = updater.ready.as_ref().filter(|_| auto || updater.relaunch) else { return };
    // The file has been lying around: look at it again before running it.
    if blocked() || !update::verify(&ready.setup, &ready.installer) {
        return;
    }
    let private = PRIVATE_ENV.get().map_or(&[][..], Vec::as_slice);
    if let Err(e) = update::install(&ready.setup, updater.relaunch, private) {
        eprintln!("accela: update: {e}");
    }
}
