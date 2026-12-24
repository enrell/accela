//! What every platform must offer, exercised through exactly the same calls: this is the API
//! the application is written against.

mod common;

use accela_pty::{Command, Pty, PtyReader, PtyWriter};
use common::{TIMEOUT, Terminal, run};
use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

fn shell(script: &str) -> Command {
    if cfg!(windows) {
        Command::new("cmd.exe").arg("/d").arg("/c").arg(script)
    } else {
        Command::new("sh").arg("-c").arg(script)
    }
}

/// Runs until it gets a line of input.
fn until_enter() -> Command {
    shell(if cfg!(windows) { "echo started& set /p x=" } else { "echo started; read x" })
}

#[test]
fn everything_can_move_to_another_thread() {
    fn send<T: Send + 'static>() {}
    send::<Pty>();
    send::<PtyReader>();
    send::<PtyWriter>();
    fn traits<R: Read, W: Write>() {}
    traits::<PtyReader, PtyWriter>();
}

#[test]
fn output_then_eof_then_exit_code() {
    assert!(run(&shell("echo hello-pty")).0.contains("hello-pty"));
    let (_, code) = run(&shell("exit 3"));
    assert_eq!(code, 3);
}

#[test]
fn the_output_of_a_short_lived_program_is_never_lost() {
    for i in 0..25 {
        let token = format!("token-{i}-end");
        let (text, code) = run(&shell(&format!("echo {token}")));
        assert!(text.contains(&token), "run {i}: {text:?}");
        assert_eq!(code, 0);
    }
}

#[test]
fn the_exit_code_can_be_asked_for_again() {
    let mut t = Terminal::open(&until_enter(), 80, 24);
    t.wait_text("started");
    assert_eq!(t.pty.try_wait().unwrap(), None);
    t.send("\r");
    let first = t.pty.wait().unwrap();
    assert_eq!(t.pty.wait().unwrap(), first);
    assert_eq!(t.pty.try_wait().unwrap(), Some(first));
}

#[test]
fn size_is_what_was_asked_for() {
    let mut t = Terminal::open(&until_enter(), 80, 24);
    t.wait_text("started");
    assert_eq!(t.pty.size().unwrap(), (80, 24));
    t.pty.resize(132, 43, 1320, 860).unwrap();
    t.pty.resize(132, 43, 1320, 860).unwrap();
    assert_eq!(t.pty.size().unwrap(), (132, 43));
    t.pty.resize(0, 0, 0, 0).unwrap();
    assert_eq!(t.pty.size().unwrap(), (1, 1));
    t.pty.resize(80, 24, 0, 0).unwrap();
    t.send("\r");
    t.pty.wait().unwrap();
    // The window can still be resized while it shows the last output.
    t.pty.resize(100, 30, 0, 0).unwrap();
}

#[test]
fn zero_size_is_made_valid() {
    let t = Terminal::open(&shell("echo hi"), 0, 0);
    assert_eq!(t.pty.size().unwrap(), (1, 1));
    t.finish();
}

#[test]
fn process_ids() {
    let mut t = Terminal::open(&until_enter(), 80, 24);
    t.wait_text("started");
    let pid = t.pty.process_id();
    assert!(pid != 0 && pid != std::process::id());
    // `read` is a builtin: the shell itself is in the foreground.
    assert_eq!(t.pty.foreground_group(), if cfg!(unix) { Some(pid) } else { None });
}

#[test]
fn environment() {
    let print = if cfg!(windows) {
        "echo [%TERM%][%COLORTERM%][%TERM_PROGRAM%][%EXTRA%]"
    } else {
        "echo \"[$TERM][$COLORTERM][$TERM_PROGRAM][$EXTRA]\""
    };
    // `env` has the last word, even over the terminal's own variables.
    let (text, _) = run(&shell(print).env("EXTRA", "çã").env("TERM", "vt100"));
    assert!(text.contains("[vt100][truecolor][accela][çã]"), "{text:?}");
}

#[test]
fn a_directory_that_does_not_exist_falls_back_to_ours() {
    let here = std::env::current_dir().unwrap();
    let print = shell(if cfg!(windows) { "cd" } else { "pwd" });
    let (text, code) = run(&print.clone().cwd(here.join("no-such-directory")));
    assert_eq!(code, 0);
    assert!(text.contains(&*here.to_string_lossy()), "{text:?}");
    let parent = here.parent().unwrap().to_path_buf();
    let (text, _) = run(&print.cwd(&parent));
    assert!(text.lines().any(|l| l.trim() == parent.to_string_lossy()), "{text:?}");
}

#[test]
fn unusable_commands_are_errors() {
    let missing = Pty::spawn(&Command::new("definitely-not-a-real-program-accela"), 80, 24).err().unwrap();
    assert_eq!(missing.kind(), ErrorKind::NotFound);
    assert!(missing.to_string().contains("definitely-not-a-real-program-accela"), "{missing}");
    assert!(Pty::spawn(&shell("echo a\0b"), 80, 24).is_err());
    assert!(Pty::spawn(&Command::new(""), 80, 24).is_err());
    let missing = Pty::spawn(&Command::new("./no-such-shell"), 80, 24).err().unwrap();
    assert_eq!(missing.kind(), ErrorKind::NotFound);
    assert!(missing.to_string().contains("no-such-shell"), "{missing}");
    // A file, but not a program.
    assert!(Pty::spawn(&Command::new("./Cargo.toml"), 80, 24).is_err());
}

#[test]
fn read_batch_with_no_room_does_not_claim_the_end() {
    let t = Terminal::open(&until_enter(), 80, 24);
    assert_eq!(t.pty.reader().unwrap().read_batch(&mut []).unwrap(), (0, false));
}

#[test]
fn drop_returns_at_once_even_with_unread_output() {
    let endless = if cfg!(windows) { "for /l %i in () do @echo noise-%i" } else { "while :; do echo noise; done" };
    let pty = Pty::spawn(&shell(endless), 80, 24).unwrap();
    // Somebody holds the output open and doesn't read it: the pipe fills up.
    let mut reader = pty.reader().unwrap();
    reader.read_exact(&mut [0; 4096]).unwrap();
    let start = Instant::now();
    drop(pty);
    assert!(start.elapsed() < Duration::from_millis(500), "drop took {:?}", start.elapsed());
    // Once it is read again, the end arrives.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(std::io::copy(&mut reader, &mut std::io::sink())));
    rx.recv_timeout(TIMEOUT).expect("no EOF after drop").unwrap();
}
