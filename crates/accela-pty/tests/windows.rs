//! Real processes in a real pseudoconsole. Mostly `examples/pty_probe.rs`, which reports what
//! it sees from the inside. The Unix counterparts are in `pty.rs`, what both platforms share
//! in `contract.rs`.
//!
//! They also run under Wine, whose ConPTY is a partial implementation: tests of what it
//! doesn't do return early there, see `wine`.
#![cfg(windows)]

mod common;

use accela_pty::{Command, Pty};
use common::{TIMEOUT, Terminal, run};
use std::io::ErrorKind;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows_sys::core::{s, w};

/// Whether this is Wine, with a note of what is being skipped.
fn wine(lacks: &str) -> bool {
    let wine = unsafe { GetProcAddress(GetModuleHandleW(w!("ntdll.dll")), s!("wine_get_version")) }.is_some();
    if wine {
        eprintln!("skipping on Wine: {lacks}");
    }
    wine
}

fn probe_path() -> PathBuf {
    // target/<triple>/debug/deps/windows-<hash>.exe -> target/<triple>/debug/examples
    let exe = std::env::current_exe().unwrap();
    let probe = exe.parent().unwrap().parent().unwrap().join(r"examples\pty_probe.exe");
    assert!(probe.is_file(), "{} is missing: run `cargo build --examples` or plain `cargo test`", probe.display());
    probe
}

fn probe(args: &[&str]) -> Command {
    args.iter().fold(Command::new(probe_path().to_str().unwrap()), |c, a| c.arg(*a))
}

/// What `pty_probe args` prints for these arguments.
fn echoed(args: &[&str]) -> String {
    args.iter().map(|a| format!("[{}]", a.escape_default())).collect()
}

fn without_line_breaks(text: &str) -> String {
    text.replace(['\r', '\n'], "")
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("accela pty {} {name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A process we only know by id, opened while it is certainly alive.
struct Process(OwnedHandle);

impl Process {
    fn open(pid: u32) -> Self {
        let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
        assert!(!h.is_null(), "process {pid}: {}", std::io::Error::last_os_error());
        Self(unsafe { OwnedHandle::from_raw_handle(h) })
    }

    fn ended_within(&self, time: Duration) -> bool {
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), time.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    fn kill(&self) {
        unsafe { TerminateProcess(self.0.as_raw_handle(), 1) };
    }
}

#[test]
fn reports_the_implementation_in_use() {
    let info = accela_pty::conpty_info();
    println!("pseudoconsole: {info}");
    assert!(info.contains("conpty.dll") || info.contains("kernel32.dll"), "{info}");
}

#[test]
fn arguments_arrive_unchanged() {
    let args = ["a b", "", "tab\there", r"C:\dir with space\", r#"say "hi""#, r#"\""#, "çã 日本 🦀", "%PATH%", "a&b"];
    let mut all = vec!["args"];
    all.extend(args);
    let (text, code) = run(&probe(&all));
    assert!(without_line_breaks(&text).contains(&echoed(&args)), "{text:?}");
    assert_eq!(code, 0);
}

#[test]
fn cmd_runs_its_command_as_written() {
    let out = |args: &[&str]| run(&args.iter().fold(Command::new("cmd"), |c, a| c.arg(*a))).0;
    let probe = probe_path();
    let probe = probe.to_str().unwrap();
    assert!(out(&["/d", "/c", "echo one& echo two"]).contains("two"));
    let quoted = format!(r#""{probe}" args "x y" z"#);
    assert!(without_line_breaks(&out(&["/d", "/c", &quoted])).contains("[x y][z]"));
    assert!(without_line_breaks(&out(&["/d", "/c", probe, "args", "x y", "z"])).contains("[x y][z]"));
}

/// The injection of CVE-2024-24576: arguments to a batch file are parsed by cmd.exe.
#[test]
fn batch_file_arguments_are_data() {
    let dir = TempDir::new("batch & 100% dir");
    let script = dir.0.join("forward me.cmd");
    std::fs::write(&script, format!("@\"{}\" args %*\r\n", probe_path().display())).unwrap();
    let marker = TempDir::new("marker");
    let pwned = marker.0.join("pwned");
    let attack = format!(r#"x" & echo > "{}" & rem ""#, pwned.display());
    let forward = |args: &[&str]| {
        let cmd = args.iter().fold(Command::new(script.to_str().unwrap()), |c, a| c.arg(*a));
        let (text, _) = run(&cmd);
        assert!(!pwned.exists(), "an argument ran as a command: {text:?}");
        assert!(without_line_breaks(&text).contains(&echoed(args)), "{text:?}");
    };
    forward(&["plain", "a b", "x&y|z", "^caret", "!bang!", r"back\", "", r#"q"t"#, &attack, "é日"]);
    let e = Pty::spawn(&Command::new(script.to_str().unwrap()).arg("a\nb"), 80, 24).err().unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    if !wine("cmd.exe expands percent signs differently") {
        forward(&["50%", "%PATH%", "%", "%%", "%1", "%cd%", r#"%"%"#]);
    }
}

#[test]
fn programs_are_never_taken_from_the_current_directory() {
    let dir = TempDir::new("planted");
    std::fs::copy(probe_path(), dir.0.join("accela-planted.exe")).unwrap();
    for name in ["accela-planted", "accela-planted.exe"] {
        let cmd = Command::new(name).arg("cwd").cwd(&dir.0);
        assert_eq!(Pty::spawn(&cmd, 80, 24).err().unwrap().kind(), ErrorKind::NotFound);
        // PATH entries that amount to the current directory don't count either.
        let e = Pty::spawn(&cmd.env("PATH", r".;;.\"), 80, 24).err().unwrap();
        assert_eq!(e.kind(), ErrorKind::NotFound);
    }
    // Asking for it is fine, and relative to the new directory, as on Unix.
    let explicit = Command::new(r".\accela-planted").arg("cwd").cwd(&dir.0);
    assert!(without_line_breaks(&run(&explicit).0).contains(dir.0.to_str().unwrap()));
    // PATH is the one the program will get.
    let on_path = Command::new("accela-planted").arg("args").arg("found").env("Path", dir.0.to_str().unwrap());
    assert!(run(&on_path).0.contains("[found]"));
}

#[test]
fn environment_of_the_program() {
    let names = ["env", "TERM", "term_program", "WSLENV", "ACCELA_TEST_EXTRA", "WINDIR", "SystemRoot"];
    let cmd = probe(&names).env("Accela_Test_Extra", "日本").env_remove("windir").env("WSLENV", "HOME/p");
    let text = without_line_breaks(&run(&cmd).0);
    for expected in [
        "[TERM=xterm-256color]",
        "[term_program=accela]",
        "[WSLENV=HOME/p:TERM:COLORTERM:TERM_PROGRAM:TERM_PROGRAM_VERSION:CLAUDE_CODE_FORCE_TERMINAL_IMAGES]",
        "[ACCELA_TEST_EXTRA=日本]",
        "[WINDIR unset]",
        "[SystemRoot=",
    ] {
        assert!(text.contains(expected), "{expected} not in {text:?}");
    }
}

#[test]
fn standard_handles_are_the_console_not_ours() {
    // Under `cargo test` or CI ours are pipes or files.
    assert!(run(&probe(&["stdio"])).0.contains("console=true,true,true."));
}

#[test]
fn canonicalized_directories_work() {
    let dir = TempDir::new("canonical");
    let verbatim = std::fs::canonicalize(&dir.0).unwrap();
    let (text, _) = run(&Command::new("cmd").arg("/c").arg("cd").cwd(&verbatim));
    let name = Path::new(dir.0.file_name().unwrap()).to_str().unwrap();
    assert!(text.contains(name) && !text.contains(r"\\?\"), "{text:?}");
}

#[test]
fn input_round_trip() {
    let mut t = Terminal::open(&probe(&["echo"]), 120, 30);
    t.wait_text("ready");
    let line = "olá çã 日本 €";
    t.send(&format!("{line}\r"));
    t.wait_text(&format!("got:{}", echoed(&[line])));
}

#[test]
fn ctrl_c_interrupts() {
    // Programs inherit "ignore Ctrl+C", which some launchers set.
    unsafe { SetConsoleCtrlHandler(None, 1) };
    let mut t = Terminal::open(&probe(&["wait"]), 80, 24);
    t.wait_text("waiting pid=");
    t.send("\x03");
    let (_, code) = t.finish();
    if !wine("the exit code after Ctrl+C is 0") {
        assert_eq!(code as u32, 0xC000_013A); // STATUS_CONTROL_C_EXIT
    }
}

#[test]
fn resize_reaches_the_program() {
    let mut t = Terminal::open(&probe(&["size"]), 100, 30);
    t.wait_text("size=100x30.");
    if wine("ResizePseudoConsole is a stub") {
        return;
    }
    t.pty.resize(132, 43, 0, 0).unwrap();
    // The console host applies it on a thread of its own: ask until it has.
    let deadline = Instant::now() + TIMEOUT;
    while !t.text().contains("size=132x43.") {
        assert!(Instant::now() < deadline, "{:?}", t.text());
        let answers = t.text().matches("size=").count();
        t.send("\r");
        t.wait_for("another answer", |text| text.matches("size=").count() > answers);
    }
}

#[test]
fn a_lot_of_output_arrives_to_the_last_line() {
    let (text, code) = run(&probe(&["flood", "20000"]));
    assert!(text.contains("line 19999") && text.contains("flood-done"));
    assert_eq!(code, 0);
}

#[test]
fn dropping_ends_the_program() {
    let mut t = Terminal::open(&probe(&["wait"]), 80, 24);
    t.wait_text("waiting pid=");
    let process = Process::open(t.pty.process_id());
    let start = Instant::now();
    drop(t);
    assert!(start.elapsed() < Duration::from_millis(500), "drop took {:?}", start.elapsed());
    assert!(process.ended_within(TIMEOUT));
}

#[test]
fn dropping_ends_everything_attached_to_the_console() {
    let mut t = Terminal::open(&probe(&["parent"]), 80, 24);
    t.wait_text("parent pid=");
    t.wait_text("waiting pid=");
    let child = Process::open(t.number_after("waiting pid="));
    let parent = Process::open(t.pty.process_id());
    drop(t);
    assert!(parent.ended_within(TIMEOUT));
    if wine("CTRL_CLOSE_EVENT is never sent") {
        return child.kill();
    }
    assert!(child.ended_within(TIMEOUT));
}

#[test]
fn the_session_ends_with_the_shell_even_if_something_stays_behind() {
    let mut t = Terminal::open(&probe(&["orphan"]), 80, 24);
    t.pty.wait().unwrap();
    // Nobody but the supervisor can end the output here: the orphan is still attached.
    let (text, code) = t.finish();
    assert_eq!(code, 0);
    if let Some((_, tail)) = text.rsplit_once("waiting pid=") {
        // It may have got as far as printing its id. Then it has to go too.
        let pid = tail.split('.').next().unwrap().parse().unwrap();
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
        if !handle.is_null() {
            let orphan = Process(unsafe { OwnedHandle::from_raw_handle(handle) });
            if wine("CTRL_CLOSE_EVENT is never sent") {
                return orphan.kill();
            }
            assert!(orphan.ended_within(TIMEOUT));
        }
    }
}

/// `notepad` or `code .` must survive the tab they were started from.
#[test]
fn programs_outside_the_console_survive() {
    let mut t = Terminal::open(&probe(&["launch"]), 80, 24);
    t.wait_text("launched pid=");
    let outside = Process::open(t.number_after("launched pid="));
    let shell = Process::open(t.pty.process_id());
    drop(t);
    assert!(shell.ended_within(TIMEOUT));
    assert!(!outside.ended_within(Duration::ZERO), "a detached program was killed with the tab");
    outside.kill();
}
