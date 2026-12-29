//! The icon in the notification area: the way back to a window that was closed but kept
//! running (`keep_running`), and a short menu. Windows only for now.

use gpui::App;

#[cfg(not(windows))]
pub fn init(_: &mut App) {}
#[cfg(not(windows))]
pub fn sync(_: &mut App) {}
#[cfg(not(windows))]
pub fn remove(_: &mut App) {}

#[cfg(windows)]
pub use windows::{init, remove, sync};

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::workspace::Workspace;
    use crate::{app, updater};
    use accela_sys::tray::{Event, Item, Tray};
    use gpui::{Context, Global, Window};

    const OPEN: u32 = 1;
    const CHECK: u32 = 2;
    const UPDATE: u32 = 3;
    const QUIT: u32 = 4;

    struct Icon(Tray);

    impl Global for Icon {}

    pub fn init(cx: &mut App) {
        sync(cx);
        cx.observe_global::<app::AppState>(sync).detach();
    }

    /// Show or hide the icon as `tray` says, with a menu that is up to date.
    pub fn sync(cx: &mut App) {
        // Only one accela has an icon: the one that later launches talk to.
        if !app::config(cx).tray || !app::state(cx).persist {
            return remove(cx);
        }
        let items = items(cx);
        if let Some(icon) = cx.try_global::<Icon>() {
            return icon.0.set_items(items);
        }
        let (tx, rx) = async_channel::unbounded();
        match Tray::new("accela", items, move |event| {
            let _ = tx.try_send(event);
        }) {
            Ok(tray) => cx.set_global(Icon(tray)),
            Err(e) => return eprintln!("accela: tray icon: {e}"),
        }
        cx.spawn(async move |cx| {
            while let Ok(event) = rx.recv().await {
                let _ = cx.update(|cx| handle(event, cx));
            }
        })
        .detach();
    }

    pub fn remove(cx: &mut App) {
        if cx.has_global::<Icon>() {
            cx.remove_global::<Icon>();
        }
    }

    fn items(cx: &App) -> Vec<Item> {
        let item = |id, label: &str| Item { id, label: label.to_string() };
        let mut items = vec![item(OPEN, "Open accela"), item(0, "")];
        match updater::ready_version(cx) {
            Some(v) => items.push(item(UPDATE, &format!("Restart to update to {v}"))),
            None => items.push(item(CHECK, "Check for updates")),
        }
        items.extend([item(0, ""), item(QUIT, "Quit accela and stop its programs")]);
        items
    }

    fn handle(event: Event, cx: &mut App) {
        match event {
            Event::Open | Event::Chosen(OPEN) => crate::show_windows(cx),
            Event::Chosen(CHECK) => {
                crate::show_windows(cx);
                updater::check(true, cx);
            }
            // Both may ask for confirmation, which needs the window in sight.
            Event::Chosen(UPDATE) => in_first_window(cx, Workspace::restart_to_update),
            Event::Chosen(QUIT) => in_first_window(cx, Workspace::quit),
            Event::Chosen(_) => {}
        }
    }

    fn in_first_window(cx: &mut App, f: fn(&mut Workspace, &mut Window, &mut Context<Workspace>)) {
        crate::show_windows(cx);
        let first = cx.windows().into_iter().find_map(|w| w.downcast::<Workspace>());
        if let Some(window) = first {
            let _ = window.update(cx, f);
        }
    }
}
