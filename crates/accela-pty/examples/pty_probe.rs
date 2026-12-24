//! A console program that reports what it sees, for the tests of the Windows backend: Unix
//! has `sh`, `stty` and `/proc`, and `cmd.exe` has nothing comparable.
//!
//!     pty_probe args A B ...    each argument on a line, escaped
//!     pty_probe env NAME ...    NAME=value, or NAME unset
//!     pty_probe size            the console size, again after every line of input
//!     pty_probe echo            every line of input, escaped
//!     pty_probe stdio           whether stdin, stdout and stderr are the console
//!     pty_probe cwd             the current directory
//!     pty_probe wait            "waiting" and its process id, then nothing: it expects to be
//!                               killed, and gives up after a minute
//!     pty_probe parent          starts `wait`, then waits too
//!     pty_probe orphan          starts `wait` and exits
//!     pty_probe launch          starts `wait` outside the console, as a GUI program would be,
//!                               prints "launched pid=...", then waits
//!     pty_probe flood N         N numbered lines, then "flood-done"

use std::io::{IsTerminal, Write};

#[cfg(windows)]
fn console_size() -> String {
    use windows_sys::Win32::System::Console::*;
    unsafe {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) == 0 {
            return format!("none ({})", std::io::Error::last_os_error());
        }
        let w = info.srWindow;
        format!("{}x{}", w.Right - w.Left + 1, w.Bottom - w.Top + 1)
    }
}

#[cfg(not(windows))]
fn console_size() -> String {
    "unknown".into()
}

fn wait() -> ! {
    std::thread::sleep(std::time::Duration::from_secs(60));
    std::process::exit(0);
}

fn waiter() -> std::process::Command {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.arg("wait");
    cmd
}

fn launch_outside_the_console() -> u32 {
    let mut cmd = waiter();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::DETACHED_PROCESS);
    }
    let null = std::process::Stdio::null;
    cmd.stdin(null()).stdout(null()).stderr(null()).spawn().unwrap().id()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    let mut lines = std::io::stdin().lines().map_while(Result::ok);
    match mode.as_str() {
        "args" => args.for_each(|a| println!("[{}]", a.escape_default())),
        "env" => args.for_each(|name| match std::env::var(&name) {
            Ok(v) => println!("[{name}={v}]"),
            Err(_) => println!("[{name} unset]"),
        }),
        "size" => {
            println!("size={}.", console_size());
            lines.by_ref().for_each(|_| println!("size={}.", console_size()));
        }
        "echo" => {
            println!("ready");
            lines.by_ref().for_each(|l| println!("got:[{}]", l.escape_default()));
        }
        "stdio" => println!(
            "console={},{},{}.",
            std::io::stdin().is_terminal(),
            std::io::stdout().is_terminal(),
            std::io::stderr().is_terminal()
        ),
        "cwd" => println!("[{}]", std::env::current_dir().unwrap().display()),
        "wait" => {
            println!("waiting pid={}.", std::process::id());
            wait();
        }
        "parent" => {
            let mut child = waiter().spawn().unwrap();
            println!("parent pid={}.", std::process::id());
            child.wait().unwrap();
        }
        "orphan" => drop(waiter().spawn().unwrap()),
        "launch" => {
            println!("launched pid={}.", launch_outside_the_console());
            wait();
        }
        "flood" => {
            let n: usize = args.next().and_then(|n| n.parse().ok()).unwrap_or(1000);
            let mut out = std::io::stdout().lock();
            for i in 0..n {
                writeln!(out, "line {i}").unwrap();
            }
            writeln!(out, "flood-done").unwrap();
        }
        _ => {
            eprintln!("pty_probe: unknown mode {mode:?}");
            std::process::exit(2);
        }
    }
}
