//! The real window with real terminals (shells in PTYs), driven through GPUI's headless
//! test platform: keys go through the same dispatch as in the app.

use crate::app::{self, AppState};
use crate::bindings::Action;
use crate::config::SidebarMode;
use crate::panes::{Dir, Node};
use crate::tabs::Place;
#[cfg_attr(windows, allow(unused_imports))] // some tests are for Unix only
use crate::terminal::{Status, TerminalView};
#[cfg_attr(windows, allow(unused_imports))]
use crate::workspace::{Badge, Overlay, Start, Workspace};
use crate::{Launch, config};
use accela_sys::profiles::{Profile, ShellKind};
use gpui::{Entity, EntityId, TestAppContext, VisualTestContext};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SHELL: &str = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };

fn setup(cx: &mut TestAppContext, extra: &str) {
    // PTY reader threads are real threads: let the executor wait for them.
    cx.executor().allow_parking();
    let (mut c, w) = config::parse(extra);
    assert!(w.is_empty(), "{w:?}");
    c.shell.get_or_insert(SHELL.into());
    cx.update(|cx| cx.set_global(AppState::new(c, vec![])));
}

fn open_with<'a>(
    cx: &'a mut TestAppContext,
    extra: &str,
    start: Start,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    setup(cx, extra);
    cx.add_window_view(|window, cx| Workspace::new(start, window, cx))
}

fn open<'a>(cx: &'a mut TestAppContext, extra: &str) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    open_with(cx, extra, Start::Fresh(Launch::default()))
}

/// Run the app until `cond` holds (real processes answer asynchronously).
fn wait_until(
    cx: &mut VisualTestContext,
    ws: &Entity<Workspace>,
    what: &str,
    cond: impl Fn(&Workspace, &gpui::App) -> bool,
) {
    let start = Instant::now();
    loop {
        // Timers run on the test's clock, which only moves when told to.
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        if ws.read_with(cx, |w, cx| cond(w, cx)) {
            return;
        }
        if start.elapsed() >= Duration::from_secs(20) {
            let dump: Vec<String> = ws.read_with(cx, |w, cx| {
                w.tabs
                    .list()
                    .iter()
                    .map(|t| {
                        let v = w.view(t.focused).unwrap().read(cx);
                        format!(
                            "{:?} {:?} screen={:?}",
                            t.id,
                            v.info(),
                            v.screen_text().iter().filter(|l| !l.is_empty()).collect::<Vec<_>>()
                        )
                    })
                    .collect()
            });
            let badges = ws.read_with(cx, |w, _| format!("{:?} active={:?}", w.badges, w.tabs.active_id()));
            panic!("timed out waiting for {what}: {badges}\n{}", dump.join("\n"));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Panes per tab, and which tab is active.
fn state(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> (Vec<usize>, usize) {
    ws.read_with(cx, |w, _| {
        let panes = w.tabs.list().iter().map(|t| t.root.leaves().len()).collect();
        (panes, w.tabs.active_id().and_then(|id| w.tabs.index(id)).unwrap())
    })
}

fn focused(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> EntityId {
    cx.update(|window, cx| ws.read(cx).current(window, cx)).unwrap()
}

fn view(ws: &Entity<Workspace>, cx: &mut VisualTestContext, pane: EntityId) -> Entity<TerminalView> {
    ws.read_with(cx, |w, _| w.view(pane).unwrap().clone())
}

fn screen_has(w: &Workspace, cx: &gpui::App, pane: EntityId, text: &str) -> bool {
    w.view(pane).is_some_and(|v| v.read(cx).screen_text().iter().any(|l| l.contains(text)))
}

/// Type a line into the focused pane.
fn enter(cx: &mut VisualTestContext, line: &str) {
    cx.simulate_input(line);
    cx.simulate_keystrokes("enter");
}

#[gpui::test]
fn ctrl_shift_c_copies_the_terminal_selection(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "copy_on_select = false");
    let pane = focused(&ws, cx);
    enter(cx, "echo accela-copy-test");
    wait_until(cx, &ws, "echo output", |w, cx| {
        w.view(pane).unwrap().read(cx).screen_text().iter().any(|line| line.trim() == "accela-copy-test")
    });
    ws.update_in(cx, |w, window, cx| w.run(Action::SelectAll, window, cx));
    cx.update(|_, cx| app::write_clipboard(cx, "before copying".into()));
    cx.simulate_keystrokes("ctrl-shift-c");
    let contents = cx.update(|_, cx| app::read_clipboard(cx)).unwrap();
    assert!(contents.lines().any(|line| line.trim() == "accela-copy-test"));
}

#[gpui::test]
fn tabs_open_switch_and_move(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    assert_eq!(state(&ws, cx), (vec![1], 0));
    cx.simulate_keystrokes("ctrl-shift-t ctrl-shift-t");
    assert_eq!(state(&ws, cx), (vec![1, 1, 1], 2));
    cx.simulate_keystrokes("ctrl-tab");
    assert_eq!(state(&ws, cx).1, 0, "wraps around");
    cx.simulate_keystrokes("ctrl-shift-tab");
    assert_eq!(state(&ws, cx).1, 2);
    let moved = focused(&ws, cx);
    cx.simulate_keystrokes("ctrl-shift-alt-pageup ctrl-shift-alt-pageup");
    assert_eq!(state(&ws, cx).1, 0);
    assert_eq!(focused(&ws, cx), moved, "the moved tab stays active, with the keyboard");
    cx.simulate_keystrokes("alt-2");
    assert_eq!(state(&ws, cx).1, 1);
    cx.simulate_keystrokes("alt-9");
    assert_eq!(state(&ws, cx).1, 2, "alt+9 is the last one, however many there are");
    cx.simulate_keystrokes("alt-8");
    assert_eq!(state(&ws, cx).1, 2);
}

#[gpui::test]
fn splits_focus_resize_and_close(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    let first = focused(&ws, cx);
    cx.simulate_keystrokes("ctrl-shift-d");
    let second = focused(&ws, cx);
    assert_ne!(first, second, "focus moves to the new pane");
    assert_eq!(state(&ws, cx).0, [2]);
    cx.simulate_keystrokes("ctrl-shift-h");
    assert_eq!(focused(&ws, cx), first);
    cx.simulate_keystrokes("ctrl-shift-l");
    assert_eq!(focused(&ws, cx), second);
    let ratio = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| {
        ws.read_with(cx, |w, _| match &w.tabs.active().unwrap().root {
            Node::Split { ratio, .. } => *ratio,
            _ => unreachable!(),
        })
    };
    // Grow the right pane: the divider moves left.
    cx.simulate_keystrokes("ctrl-shift-alt-l");
    assert!(ratio(&ws, cx) < 0.5);
    cx.simulate_keystrokes("ctrl-shift-alt-e");
    assert_eq!(ratio(&ws, cx), 0.5);
    cx.simulate_keystrokes("ctrl-shift-enter");
    assert!(ws.read_with(cx, |w, _| w.tabs.active().unwrap().zoomed));
    // Close the focused pane: the other one takes over, with focus.
    cx.simulate_keystrokes("ctrl-shift-w");
    assert_eq!(state(&ws, cx).0, [1]);
    assert_eq!(focused(&ws, cx), first);
    ws.read_with(cx, |w, _| {
        assert!(w.view(second).is_none(), "the closed terminal was dropped");
        assert!(!w.tabs.active().unwrap().zoomed);
    });
}

#[gpui::test]
fn panes_and_tabs_turn_into_each_other(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    let first = focused(&ws, cx);
    cx.simulate_keystrokes("ctrl-shift-d");
    let second = focused(&ws, cx);
    cx.simulate_keystrokes("ctrl-shift-m");
    assert_eq!(state(&ws, cx), (vec![1, 1], 1));
    assert_eq!(focused(&ws, cx), second);
    let source = ws.read_with(cx, |w, _| w.tabs.active_id().unwrap());
    ws.update_in(cx, |w, window, cx| w.merge_tab(source, first, Dir::Left, window, cx));
    assert_eq!(state(&ws, cx), (vec![2], 0));
    assert_eq!(ws.read_with(cx, |w, _| w.tabs.active().unwrap().root.leaves()), [second, first]);
    assert_eq!(focused(&ws, cx), second);
}

#[gpui::test]
fn custom_bindings_replace_defaults(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "bind = ctrl+shift+t none\nbind = alt+n new_tab\n");
    cx.simulate_keystrokes("ctrl-shift-t");
    assert_eq!(state(&ws, cx).0.len(), 1, "unbound shortcut does nothing");
    cx.simulate_keystrokes("alt-n");
    assert_eq!(state(&ws, cx).0.len(), 2);
}

#[gpui::test]
fn exiting_the_shell_closes_only_its_pane(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    let survivor = focused(&ws, cx);
    cx.simulate_keystrokes("ctrl-shift-e");
    // Typed into the focused (new) pane: key encoder -> PTY -> shell.
    enter(cx, "exit");
    wait_until(cx, &ws, "pane to close", |w, _| w.tabs.active().unwrap().root.leaves().len() == 1);
    assert_eq!(focused(&ws, cx), survivor);
}

#[gpui::test]
fn a_program_that_fails_at_once_leaves_its_message(cx: &mut TestAppContext) {
    let command: Vec<String> = match cfg!(windows) {
        true => ["cmd.exe", "/c", "echo broken& exit 3"].map(String::from).to_vec(),
        false => ["/bin/sh", "-c", "echo broken; exit 3"].map(String::from).to_vec(),
    };
    let launch = Launch { command: Some(command), ..Default::default() };
    let (ws, cx) = open_with(cx, "", Start::Fresh(launch));
    let pane = focused(&ws, cx);
    wait_until(cx, &ws, "the note", |w, cx| screen_has(w, cx, pane, "ended with code 3"));
    assert!(ws.read_with(cx, |w, cx| screen_has(w, cx, pane, "broken")));
    assert!(ws.read_with(cx, |w, cx| w.snapshot_for_test(cx).is_none()), "one-off windows aren't saved");
}

#[gpui::test]
fn broadcasting_types_in_every_pane(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    cx.simulate_keystrokes("ctrl-shift-i");
    assert!(!ws.read_with(cx, |w, _| w.tabs.active().unwrap().broadcast), "pointless with one pane");
    let first = focused(&ws, cx);
    cx.simulate_keystrokes("ctrl-shift-d ctrl-shift-i");
    let second = focused(&ws, cx);
    enter(cx, "echo to-all-of-you");
    for pane in [first, second] {
        wait_until(cx, &ws, "output in both panes", |w, cx| screen_has(w, cx, pane, "to-all-of-you"));
    }
    cx.simulate_keystrokes("ctrl-shift-i");
    enter(cx, "echo just-here");
    wait_until(cx, &ws, "output", |w, cx| screen_has(w, cx, second, "just-here"));
    assert!(!ws.read_with(cx, |w, cx| screen_has(w, cx, first, "just-here")));
}

#[gpui::test]
fn renaming_a_tab(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    let id = ws.read_with(cx, |w, _| w.tabs.active_id().unwrap());
    let title =
        |ws: &Entity<Workspace>, cx: &mut VisualTestContext| ws.read_with(cx, |w, cx| w.tab_title(id, cx).to_string());
    cx.simulate_keystrokes("ctrl-shift-r");
    cx.simulate_input("api server");
    cx.simulate_keystrokes("enter");
    assert_eq!(title(&ws, cx), "api server");
    // Escape forgets the edit; the keyboard goes back to the shell either way.
    cx.simulate_keystrokes("ctrl-shift-r");
    cx.simulate_input("oops");
    cx.simulate_keystrokes("escape");
    assert_eq!(title(&ws, cx), "api server");
    let pane = focused(&ws, cx);
    enter(cx, "echo typed-in-shell");
    wait_until(cx, &ws, "the shell to have the keyboard", |w, cx| screen_has(w, cx, pane, "typed-in-shell"));
    // Clearing the name goes back to the automatic title. (What that is depends on what the
    // shell has said so far, and on Windows a bare cmd.exe says nothing.)
    cx.simulate_keystrokes("ctrl-shift-r backspace enter");
    assert_eq!(ws.read_with(cx, |w, _| w.tabs.get(id).unwrap().name.clone()), None);
}

#[gpui::test]
fn groups_are_created_named_and_filled(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "sidebar = rail");
    cx.simulate_keystrokes("ctrl-shift-t ctrl-shift-g");
    assert_eq!(ws.read_with(cx, |w, _| w.sidebar.mode), SidebarMode::Expanded, "there must be room to type");
    cx.simulate_input("backend");
    cx.simulate_keystrokes("enter ctrl-shift-t");
    ws.read_with(cx, |w, _| {
        let g = &w.tabs.groups()[0];
        assert_eq!(g.name, "backend");
        let members: Vec<bool> = w.tabs.list().iter().map(|t| t.group == Some(g.id)).collect();
        assert_eq!(members, [false, true, true], "new tabs join the group they're opened from");
    });
}

#[gpui::test]
fn the_palette_finds_and_runs_commands(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    cx.simulate_keystrokes("ctrl-shift-p");
    assert!(ws.read_with(cx, |w, _| matches!(w.overlay, Some(Overlay::Palette { .. }))));
    cx.simulate_input("spl rig");
    cx.simulate_keystrokes("enter");
    assert_eq!(state(&ws, cx).0, [2]);
    assert!(ws.read_with(cx, |w, _| w.overlay.is_none()));
    // Escape gives the keyboard back.
    let pane = focused(&ws, cx);
    cx.simulate_keystrokes("ctrl-shift-p escape");
    enter(cx, "echo still-here");
    wait_until(cx, &ws, "typing", |w, cx| screen_has(w, cx, pane, "still-here"));
}

#[gpui::test]
fn themes_are_previewed_and_put_back(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "theme = nord");
    let pane = focused(&ws, cx);
    let v = view(&ws, cx, pane);
    let current = |cx: &mut VisualTestContext| v.read_with(cx, |v, cx| (v.background(), app::state(cx).scheme.id));
    let nord = current(cx);
    cx.simulate_keystrokes("ctrl-shift-alt-p");
    cx.simulate_input("dracula");
    let tried = current(cx);
    assert_eq!(tried.1, "dracula");
    assert_ne!(tried.0, nord.0, "the terminal itself changes colors");
    cx.simulate_keystrokes("escape");
    assert_eq!(current(cx), nord);
}

#[gpui::test]
fn config_changes_reach_open_windows(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    let (c, _) = config::parse("sidebar = hidden\ntheme = navi\nbind = alt+n new_tab");
    cx.update(|_, cx| app::set_config(cx, c, vec!["line 9: something".into()]));
    cx.run_until_parked();
    ws.read_with(cx, |w, _| {
        assert_eq!(w.sidebar.mode, SidebarMode::Hidden);
        assert!(w.toasts.iter().any(|t| t.text.contains("line 9")), "mistakes are shown in the window");
    });
    cx.simulate_keystrokes("alt-n");
    assert_eq!(state(&ws, cx).0.len(), 2);
}

#[gpui::test]
fn sessions_come_back_as_they_were(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    cx.simulate_keystrokes("ctrl-shift-d ctrl-shift-e ctrl-shift-t ctrl-shift-g");
    cx.simulate_input("ops");
    cx.simulate_keystrokes("enter alt-1");
    ws.update(cx, |w, _| {
        let id = w.tabs.list()[1].id;
        let t = w.tabs.get_mut(id).unwrap();
        (t.name, t.color) = (Some("logs".into()), Some(3));
    });
    let saved = ws.read_with(cx, |w, cx| w.snapshot_for_test(cx).unwrap());
    assert_eq!(saved.active, 0);
    let json = serde_json::to_string(&saved).unwrap();
    let start = Start::Restore(serde_json::from_str(&json).unwrap());
    let ws2 = cx.update(|window, cx| cx.new_workspace(start, window));
    cx.run_until_parked();
    let again = ws2.read_with(cx, |w, cx| w.snapshot_for_test(cx).unwrap());
    assert_eq!(again, saved);
}

#[gpui::test]
fn closed_tabs_can_be_reopened(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    cx.simulate_keystrokes("ctrl-shift-t ctrl-shift-d");
    let id = ws.read_with(cx, |w, _| w.tabs.active_id().unwrap());
    ws.update_in(cx, |w, window, cx| w.close_tab(id, window, cx));
    assert_eq!(state(&ws, cx).0, [1]);
    cx.simulate_keystrokes("ctrl-shift-z");
    assert_eq!(state(&ws, cx), (vec![1, 2], 1));
}

#[gpui::test]
fn dragging_a_tab_changes_order_and_group(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    cx.simulate_keystrokes("ctrl-shift-t ctrl-shift-t ctrl-shift-g enter");
    let (ids, group) =
        ws.read_with(cx, |w, _| (w.tabs.list().iter().map(|t| t.id).collect::<Vec<_>>(), w.tabs.groups()[0].id));
    ws.update(cx, |w, cx| w.move_tab(ids[0], Place::Before(ids[2]), cx));
    ws.read_with(cx, |w, _| {
        assert_eq!(w.tabs.list().iter().map(|t| t.id).collect::<Vec<_>>(), [ids[1], ids[0], ids[2]]);
        assert_eq!(w.tabs.get(ids[0]).unwrap().group, Some(group));
    });
}

/// Unix only: it needs a foreground process that the shell itself doesn't hide.
#[cfg(unix)]
#[gpui::test]
fn closing_asks_when_something_is_running(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    cx.simulate_keystrokes("ctrl-shift-t");
    let pane = focused(&ws, cx);
    enter(cx, "sleep 1000");
    // (Between fork and exec the child still looks like the shell.)
    wait_until(cx, &ws, "sleep to start", |w, cx| w.view(pane).unwrap().read(cx).running_programs() == ["sleep 1000"]);
    cx.simulate_keystrokes("ctrl-shift-w");
    let detail = ws.read_with(cx, |w, _| match &w.overlay {
        Some(Overlay::Dialog(d)) => d.detail.clone().unwrap(),
        _ => panic!("no question asked"),
    });
    assert_eq!(detail, "sleep 1000");
    cx.simulate_keystrokes("escape");
    assert_eq!(state(&ws, cx).0.len(), 2, "still open");
    cx.simulate_keystrokes("ctrl-shift-w enter");
    assert_eq!(state(&ws, cx).0.len(), 1);
}

#[gpui::test]
fn pasting_lines_asks_unless_the_program_can_take_them(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    let pane = focused(&ws, cx);
    cx.update(|_, cx| app::write_clipboard(cx, "echo one\necho two\n".into()));
    cx.simulate_keystrokes("ctrl-shift-v");
    assert!(ws.read_with(cx, |w, _| matches!(w.overlay, Some(Overlay::Dialog(_)))));
    cx.simulate_keystrokes("escape");
    // One line needs no question.
    cx.update(|_, cx| app::write_clipboard(cx, "echo pasted".into()));
    cx.simulate_keystrokes("ctrl-shift-v enter");
    assert!(ws.read_with(cx, |w, _| w.overlay.is_none()));
    wait_until(cx, &ws, "the paste", |w, cx| screen_has(w, cx, pane, "pasted"));
    assert!(!ws.read_with(cx, |w, cx| screen_has(w, cx, pane, "one")));
}

/// The whole chain: shell integration → blocks in the core → the sidebar.
#[cfg(unix)]
#[gpui::test]
fn commands_show_up_in_the_sidebar(cx: &mut TestAppContext) {
    if !std::path::Path::new("/bin/bash").exists() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("accela-gui-{}", std::process::id()));
    setup(cx, "shell = /bin/bash");
    let scripts = accela_sys::integration::prepare(&dir).unwrap();
    cx.update(|cx| cx.global_mut::<AppState>().integration = Some(scripts));
    let (ws, cx) = cx.add_window_view(|window, cx| {
        Workspace::new(Start::Fresh(Launch { cwd: Some("/tmp".into()), ..Default::default() }), window, cx)
    });
    let pane = focused(&ws, cx);
    let info = move |w: &Workspace, cx: &gpui::App| w.info(pane, cx).unwrap().clone();
    wait_until(cx, &ws, "the prompt", |w, cx| info(w, cx).title == "tmp");
    // `read` keeps the shell busy until something is typed. The echo says it is about to,
    // with the terminal back in the mode where a line ends.
    enter(cx, "echo reading; read answer; false");
    wait_until(cx, &ws, "the command in the title", |w, cx| {
        let i = info(w, cx);
        i.status == Status::Running && i.title == "echo reading; read answer; false"
    });
    wait_until(cx, &ws, "read", |w, cx| {
        w.view(pane).is_some_and(|v| v.read(cx).screen_text().iter().any(|l| l.trim_end() == "reading"))
    });
    // It ends while another tab is in front: that leaves a badge.
    let v = view(&ws, cx, pane);
    cx.simulate_keystrokes("ctrl-shift-t");
    v.update(cx, |v, cx| v.paste_text("x\r", cx));
    let first = ws.read_with(cx, |w, _| w.tabs.list()[0].id);
    wait_until(cx, &ws, "the badge", |w, _| w.badges.get(&first) == Some(&Badge::Done { ok: false }));
    cx.simulate_keystrokes("alt-1");
    assert!(ws.read_with(cx, |w, _| w.badges.is_empty()), "looking at it clears it");
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn shells_from_the_menu_keep_their_profile(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    let profile = Profile {
        id: "custom:Other".into(),
        name: "Other".into(),
        program: SHELL.into(),
        args: vec![],
        kind: ShellKind::Other,
    };
    cx.update(|_, cx| cx.global_mut::<AppState>().profiles = Arc::new(vec![profile.clone()]));
    ws.update_in(cx, |w, window, cx| w.open_shell(profile, window, cx));
    cx.simulate_keystrokes("ctrl-shift-d");
    let saved = ws.read_with(cx, |w, cx| w.snapshot_for_test(cx).unwrap());
    let json = serde_json::to_value(&saved.tabs[1].layout).unwrap();
    assert_eq!(json["row"][2]["pane"]["profile"], "custom:Other", "splitting uses the same shell: {json}");
}

#[gpui::test]
fn every_action_runs_without_a_window_manager(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "confirm_close = false");
    for info in crate::bindings::ACTIONS {
        // These leave the program: another window, the desktop's editor, real full screen.
        if matches!(info.action, Action::NewWindow | Action::EditConfig | Action::Fullscreen) {
            continue;
        }
        cx.simulate_keystrokes("ctrl-shift-t");
        ws.update_in(cx, |w, window, cx| w.run(info.action, window, cx));
        cx.run_until_parked();
        ws.update_in(cx, |w, window, cx| w.close_overlay(window, cx));
    }
    assert!(!state(&ws, cx).0.is_empty());
}

trait NewWorkspace {
    fn new_workspace(&mut self, start: Start, window: &mut gpui::Window) -> Entity<Workspace>;
}

impl NewWorkspace for gpui::App {
    fn new_workspace(&mut self, start: Start, window: &mut gpui::Window) -> Entity<Workspace> {
        use gpui::AppContext;
        self.new(|cx| Workspace::new(start, window, cx))
    }
}

impl Workspace {
    fn snapshot_for_test(&self, cx: &gpui::App) -> Option<crate::session::WindowState> {
        self.snapshot_with(None, cx)
    }
}

/// An ssh that has ended must not leave the tab on the remote machine, nor may a file that
/// is only printed move it anywhere.
#[cfg(target_os = "linux")]
#[gpui::test]
fn the_directory_comes_back_when_a_program_lied(cx: &mut TestAppContext) {
    if !std::path::Path::new("/bin/bash").exists() {
        return;
    }
    let (ws, cx) = open(cx, "shell = /bin/bash\nshell_integration = false");
    let pane = focused(&ws, cx);
    enter(cx, "cd /usr && printf '\\033]7;file://%s/usr\\a' \"$HOSTNAME\"");
    let at = |w: &Workspace, cx: &gpui::App| {
        let info = w.info(pane, cx).unwrap().clone();
        (info.host, info.cwd)
    };
    wait_until(cx, &ws, "/usr", |w, cx| at(w, cx) == (None, Some("/usr".into())));
    for lie in ["file://evil.example/srv/www", "file:///etc"] {
        enter(cx, &format!("printf '\\033]7;{lie}\\a'; echo lied"));
        wait_until(cx, &ws, "the truth", |w, cx| at(w, cx) == (None, Some("/usr".into())));
    }
}

#[gpui::test]
fn every_dropdown_in_settings_opens(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    cx.simulate_keystrokes("ctrl-,");
    let settings = ws.read_with(cx, |w, _| match &w.overlay {
        Some(Overlay::Settings { view, .. }) => view.clone(),
        _ => panic!("no settings"),
    });
    let lists = config::SETTINGS.iter().filter(|s| matches!(s.kind, config::Kind::Choice(_) | config::Kind::Font));
    let mut opened = 0;
    for s in lists {
        settings.update(cx, |v, cx| v.drop_down(s, cx));
        cx.run_until_parked();
        opened += 1;
    }
    assert!(opened > 5);
}

fn drag(cx: &mut VisualTestContext, from: gpui::Point<gpui::Pixels>, to: gpui::Point<gpui::Pixels>) {
    let none = gpui::Modifiers::default();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, none);
    // A first nudge starts the drag, the next move is over the target.
    cx.simulate_mouse_move(from + gpui::point(gpui::px(12.0), gpui::px(12.0)), gpui::MouseButton::Left, none);
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, none);
    cx.run_until_parked();
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, none);
    cx.run_until_parked();
}

#[gpui::test]
fn a_tab_dragged_onto_a_pane_splits_it(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    cx.simulate_keystrokes("ctrl-shift-t alt-1");
    cx.run_until_parked();
    assert_eq!(state(&ws, cx), (vec![1, 1], 0));
    let second = cx.debug_bounds("tab-1").expect("the second tab").center();
    let body = ws.read_with(cx, |w, _| w.body_bounds.get());
    drag(cx, second, body.center() + gpui::point(body.size.width / 3.0, gpui::px(0.0)));
    assert_eq!(state(&ws, cx), (vec![2], 0), "one tab, split in two");
}

#[gpui::test]
fn clicking_a_tab_opens_it_and_renaming_shows_a_field(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    let first = cx.debug_bounds("tab-0").unwrap().center();
    cx.simulate_click(first, gpui::Modifiers::default());
    assert_eq!(state(&ws, cx).1, 0);
    cx.simulate_keystrokes("ctrl-shift-r");
    cx.run_until_parked();
    let field = cx.debug_bounds("rename-field").expect("a field");
    assert!(field.size.width > gpui::px(80.0), "what is typed must be seen: {field:?}");
}

#[gpui::test]
fn the_search_bar_keeps_keys_from_the_program(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    let pane = focused(&ws, cx);
    wait_until(cx, &ws, "the prompt", |w, cx| {
        w.view(pane).is_some_and(|v| v.read(cx).screen_text().iter().any(|l| !l.trim().is_empty()))
    });
    cx.simulate_input("echo in-t");
    wait_until(cx, &ws, "the typed line", |w, cx| screen_has(w, cx, pane, "echo in-t"));
    // None of these may reach the shell: Ctrl+D would end it, Ctrl+C drop the line.
    cx.simulate_keystrokes("ctrl-shift-f left tab ctrl-c ctrl-d up ctrl-w escape");
    cx.simulate_input("act");
    cx.simulate_keystrokes("enter");
    // The output of the echo, on a line of its own: nothing cut it, moved in it or ended it.
    wait_until(cx, &ws, "the line to have survived", |w, cx| {
        w.view(pane).is_some_and(|v| v.read(cx).screen_text().iter().any(|l| l.trim_end() == "in-tact"))
    });
    assert_eq!(state(&ws, cx), (vec![1], 0));
}

#[gpui::test]
fn a_program_hears_of_a_release_outside_its_pane(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "");
    let pane = focused(&ws, cx);
    let terminal = view(&ws, cx, pane);
    enter(cx, if cfg!(windows) { "echo" } else { "printf '\\033[?1002h\\033[?1006h'; cat" });
    if cfg!(windows) {
        return;
    }
    wait_until(cx, &ws, "mouse reporting", |_, cx| terminal.read(cx).wants_mouse());
    let body = ws.read_with(cx, |w, _| w.body_bounds.get());
    drag(cx, body.center(), gpui::point(gpui::px(5.0), body.center().y));
    assert_eq!(terminal.read_with(cx, |v, _| v.reported_button()), None, "still held, as far as it knows");
}

#[gpui::test]
fn a_new_theme_does_not_fold_an_opened_sidebar(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, "sidebar = rail");
    cx.simulate_keystrokes("ctrl-shift-r");
    cx.update(|_, cx| {
        let (c, _) = config::parse("sidebar = rail\ntheme = dracula\nshell = /bin/sh");
        app::set_config(cx, c, vec![]);
    });
    cx.run_until_parked();
    assert_eq!(ws.read_with(cx, |w, _| w.sidebar.mode), SidebarMode::Expanded);
    cx.simulate_input("kept");
    cx.simulate_keystrokes("enter");
    let id = ws.read_with(cx, |w, _| w.tabs.active_id().unwrap());
    assert_eq!(ws.read_with(cx, |w, cx| w.tab_title(id, cx).to_string()), "kept");
}

#[gpui::test]
fn a_new_tab_in_a_group_starts_where_the_group_is(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().canonicalize().unwrap_or_else(|_| std::env::temp_dir());
    let cwd = dir.to_string_lossy().trim_start_matches(r"\\?\").trim_end_matches(['/', '\\']).to_string();
    let launch = Launch { cwd: Some(cwd.clone()), ..Default::default() };
    let (ws, cx) = open_with(cx, "", Start::Fresh(launch));
    cx.simulate_keystrokes("ctrl-shift-g enter");
    let group = ws.read_with(cx, |w, _| w.tabs.groups()[0].id);
    cx.update(|window, cx| ws.update(cx, |w, cx| w.open_in_group(group, window, cx)));
    cx.run_until_parked();
    ws.read_with(cx, |w, cx| {
        assert_eq!(w.tabs.list().len(), 2);
        let tab = &w.tabs.list()[1];
        assert_eq!(tab.group, Some(group));
        assert_eq!(w.view(tab.focused).unwrap().read(cx).launch_again().cwd.as_deref(), Some(cwd.as_str()));
    });
}

/// Against a real server: `ACCELA_TEST_SSH="ssh -i key user@host" cargo test pasting_over_ssh`.
/// The picture ends up in a file over there, and its path is what gets pasted. The login shell
/// there has to take pastes, as bash, zsh and fish do.
#[gpui::test]
fn pasting_over_ssh_sends_the_picture(cx: &mut TestAppContext) {
    let Ok(ssh) = std::env::var("ACCELA_TEST_SSH") else { return eprintln!("skipping: no ACCELA_TEST_SSH") };
    let (ws, cx) = open(cx, &format!("shell = {ssh}"));
    let pane = focused(&ws, cx);
    let mut bmp = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(3, 2).write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Bmp, bmp.into_inner());
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image)));
    wait_until(cx, &ws, "the shell over there", |w, cx| w.view(pane).unwrap().read(cx).on_ssh());
    cx.simulate_keystrokes("ctrl-v");
    wait_until(cx, &ws, "the path", |w, cx| {
        screen_has(w, cx, pane, "/accela-") && screen_has(w, cx, pane, "/image.png")
    });
}

/// What a program called `name` reads when an image is pasted into it.
#[cfg(windows)]
fn paste_an_image_into(cx: &mut TestAppContext, name: &str, expected: &str) {
    let dir = std::env::temp_dir().join(format!("accela-paste-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The program is known by the name of its file.
    let program = dir.join(format!("{name}.exe"));
    let system = std::env::var("SystemRoot").unwrap();
    std::fs::copy(format!(r"{system}\System32\WindowsPowerShell\v1.0\powershell.exe"), &program).unwrap();
    let script = dir.join("read.ps1");
    // Without VT input, which these programs turn on, the console drops the paste marks.
    std::fs::write(
        &script,
        "Add-Type -Name K -Namespace W -MemberDefinition '[DllImport(\"kernel32\")] public static extern IntPtr GetStdHandle(int n); [DllImport(\"kernel32\")] public static extern bool SetConsoleMode(IntPtr h, uint m);'\n\
         [void][W.K]::SetConsoleMode([W.K]::GetStdHandle(-10), 0x200); $e=[char]27; [Console]::Write(\"$e[?2004hready\"); $s=''\n\
         while (!$s.EndsWith('201~') -and !$s.EndsWith('v')) { $s += [Console]::ReadKey($true).KeyChar }\n\
         [Console]::Write('got<' + $s.Replace([string]$e, 'E') + '>'); Start-Sleep 30\n",
    )
    .unwrap();
    let shell = format!("shell = {} -NoProfile -ExecutionPolicy Bypass -File {}", program.display(), script.display());
    let (ws, cx) = open(cx, &shell);
    let pane = focused(&ws, cx);
    wait_until(cx, &ws, "the program", |w, cx| screen_has(w, cx, pane, "ready"));
    wait_until(cx, &ws, "its name", |w, cx| w.view(pane).unwrap().read(cx).program() == Some(name));
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![1, 2, 3]);
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image)));
    cx.simulate_keystrokes("ctrl-v");
    wait_until(cx, &ws, "the cue", |w, cx| screen_has(w, cx, pane, expected));
    // The program may still be holding its own file.
    let _ = std::fs::remove_dir_all(dir);
}

/// With an image in the clipboard there is no text to paste: the program gets an empty paste,
/// and looks at the clipboard itself (opencode).
#[cfg(windows)]
#[gpui::test]
fn pasting_without_text_tells_the_program(cx: &mut TestAppContext) {
    paste_an_image_into(cx, "agent", "got<E[200~E[201~>");
}

/// Claude Code ignores an empty paste on Windows, where its key for an image is Alt+V.
#[cfg(windows)]
#[gpui::test]
fn pasting_an_image_into_claude_code_presses_its_key(cx: &mut TestAppContext) {
    paste_an_image_into(cx, "claude", "got<Ev>");
}
