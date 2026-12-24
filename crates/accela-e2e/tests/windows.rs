//! Windows' own shells, driven through ConPTY and accela-vt like the GUI does it. This is also
//! what proves that the emulator answers the queries a console host starts with.
//!
//! `cmd.exe` exists everywhere, Wine included; the PowerShell in Wine is an empty shell.
#![cfg(windows)]

use accela_e2e::Session;
use accela_vt::input::{Key, Mods};
use std::path::Path;

/// `cmd.exe` with a prompt that can't be confused with anything else.
fn cmd() -> Session {
    let mut s = Session::spawn("cmd", &["/d", "/k", "prompt accela$g"], 80, 25);
    s.wait_text("accela>");
    s
}

/// Lines of the screen that are exactly `text`.
fn count(s: &Session, text: &str) -> usize {
    s.term.screen_text().iter().filter(|l| l.trim_end() == text).count()
}

#[test]
fn cmd_interactive_session() {
    let mut s = cmd();
    s.type_text("echo one^&two\r");
    s.wait_for("the output on a line of its own", |t| t.screen_text().iter().any(|l| l.trim_end() == "one&two"));
    s.type_text("exit 7\r");
    assert_eq!(s.wait_exit(), 7);
}

#[test]
fn cmd_history_and_line_editing() {
    let mut s = cmd();
    s.type_text("echo first\r");
    s.wait_text("first");
    s.wait_for("a new prompt", |t| t.screen_text().iter().filter(|l| l.starts_with("accela>")).count() >= 2);
    s.key(Key::Up, Mods::NONE);
    s.wait_for("the recalled command", |t| {
        t.screen_text().iter().filter(|l| l.trim_end() == "accela>echo first").count() == 2
    });
    s.key(Key::Backspace, Mods::NONE);
    s.type_text("e\r"); // firse
    s.wait_for("the edited output", |t| t.screen_text().iter().any(|l| l.trim_end() == "firse"));
    assert_eq!(count(&s, "first"), 1);
    s.type_text("exit\r");
    s.wait_exit();
}

#[test]
fn cmd_unicode_both_ways() {
    let mut s = cmd();
    s.type_text("echo olá çã 日本\r");
    s.wait_for("the echoed text", |t| t.screen_text().iter().any(|l| l.trim_end() == "olá çã 日本"));
    s.type_text("exit\r");
    s.wait_exit();
}

#[test]
fn powershell_colours() {
    let powershell = Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    // Wine's is a stub of a few kilobytes that does nothing.
    if powershell.metadata().map_or(0, |m| m.len()) < 200_000 {
        eprintln!("skipping: no real PowerShell");
        return;
    }
    let script = "Write-Host accela-red -ForegroundColor Red; Read-Host";
    let mut s = Session::spawn(powershell.to_str().unwrap(), &["-NoProfile", "-NoLogo", "-Command", script], 80, 25);
    s.wait_text("accela-red");
    let row = s.term.screen_text().iter().position(|l| l.starts_with("accela-red")).unwrap();
    assert_ne!(s.term.screen()[row].cells[0].attrs.fg, accela_vt::Attrs::default().fg);
    s.type_text("\r");
    assert_eq!(s.wait_exit(), 0);
}
