//! Real-process PTY tests. Each runs a short /bin/sh script; no sleeps are used for
//! synchronization (we wait on output or EOF), so they're fast and deterministic.
//! The Windows counterparts are in `windows.rs`.
#![cfg(unix)]

use accela_pty::{Command, Pty, PtyReader};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Read everything until EOF (or EIO, which Linux returns once the child is gone).
fn read_all(pty: &Pty) -> String {
    let mut r = pty.reader().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
            }
        }
        let _ = tx.send(out);
    });
    String::from_utf8_lossy(&rx.recv_timeout(TIMEOUT).expect("child output timed out")).into_owned()
}

/// Read until `needle` appears.
fn read_until(r: &mut PtyReader, needle: &str) -> String {
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    let start = Instant::now();
    while !String::from_utf8_lossy(&out).contains(needle) {
        assert!(start.elapsed() < TIMEOUT, "timed out waiting for {needle:?}, got {:?}", String::from_utf8_lossy(&out));
        let n = r.read(&mut buf).expect("read");
        assert!(n > 0, "EOF before {needle:?}");
        out.extend_from_slice(&buf[..n]);
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn sh(script: &str) -> Command {
    Command::new("/bin/sh").arg("-c").arg(script)
}

#[test]
fn runs_command_and_captures_output() {
    let mut p = Pty::spawn(&sh("printf 'hello pty'"), 80, 24).unwrap();
    assert!(read_all(&p).contains("hello pty"));
    assert_eq!(p.wait().unwrap(), 0);
}

#[test]
fn exit_status_is_reported() {
    let mut p = Pty::spawn(&sh("exit 3"), 80, 24).unwrap();
    read_all(&p);
    assert_eq!(p.wait().unwrap(), 3);
}

#[test]
fn killed_child_reports_signal() {
    let mut p = Pty::spawn(&sh("kill -9 $$"), 80, 24).unwrap();
    read_all(&p);
    assert_eq!(p.wait().unwrap(), 128 + 9);
}

#[test]
fn terminal_environment() {
    let p = Pty::spawn(&sh("echo \"[$TERM][$COLORTERM][$TERM_PROGRAM][$EXTRA]\"").env("EXTRA", "x"), 80, 24).unwrap();
    assert!(read_all(&p).contains("[xterm-256color][truecolor][accela][x]"));
}

#[test]
fn removed_variables_do_not_reach_the_child() {
    // HOME is always set in the test environment; PATH is needed to find `sh`'s tools.
    let p = Pty::spawn(&sh("echo \"[${HOME-unset}]\"").env_remove("HOME"), 80, 24).unwrap();
    assert!(read_all(&p).contains("[unset]"));
}

#[test]
fn has_controlling_tty_and_size() {
    let p = Pty::spawn(&sh("tty >/dev/null && echo has-tty; stty size"), 100, 30).unwrap();
    let out = read_all(&p);
    assert!(out.contains("has-tty"), "{out}");
    assert!(out.contains("30 100"), "{out}");
}

#[test]
fn resize_reaches_the_child() {
    let p = Pty::spawn(&sh("read x; stty size"), 80, 24).unwrap();
    p.resize(132, 43, 0, 0).unwrap();
    assert_eq!(p.size().unwrap(), (132, 43));
    p.writer().unwrap().write_all(b"\n").unwrap();
    assert!(read_all(&p).contains("43 132"));
}

#[test]
fn input_round_trip() {
    let p = Pty::spawn(&sh("read line; echo \"got:$line\""), 80, 24).unwrap();
    p.writer().unwrap().write_all("çã 日本\n".as_bytes()).unwrap();
    assert!(read_all(&p).contains("got:çã 日本"));
}

#[test]
fn cwd_is_applied() {
    let p = Pty::spawn(&sh("pwd").cwd("/tmp"), 80, 24).unwrap();
    assert!(read_all(&p).contains("/tmp"));
}

#[test]
fn parent_fds_do_not_leak() {
    // An fd opened *without* O_CLOEXEC must still not reach the child.
    let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
    assert!(fd > 2);
    // And 3 is what the pipe that reports a failed exec uses.
    let script = format!("[ -e /proc/$$/fd/{fd} ] || [ -e /proc/$$/fd/3 ] && echo LEAKED || echo clean");
    let p = Pty::spawn(&sh(&script), 80, 24).unwrap();
    let out = read_all(&p);
    unsafe { libc::close(fd) };
    assert!(out.contains("clean"), "{out}");
}

#[test]
fn signal_state_is_not_inherited() {
    // Block SIGINT in this thread. SIGPIPE is already ignored: Rust does that to every program.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
    // Not through a shell: dash cleans up the mask by itself.
    let grep = Command::new("grep").arg("-E").arg("SigBlk|SigIgn").arg("/proc/self/status");
    let out = read_all(&Pty::spawn(&grep, 80, 24).unwrap());
    assert_eq!(out.matches("0000000000000000").count(), 2, "{out}");
}

#[test]
fn missing_program_is_an_error() {
    let err = Pty::spawn(&Command::new("definitely-not-a-real-program-accela"), 80, 24).err().unwrap();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn nul_in_argument_is_rejected() {
    assert!(Pty::spawn(&sh("echo a\0b"), 80, 24).is_err());
}

#[test]
fn ctrl_c_interrupts_foreground_job() {
    // `exec` so the foreground job is the child itself; wait until it has really become
    // `sleep` before sending ^C (sending it while the shell is still between fork and exec
    // makes the shell defer the signal — a race in the test, not in the terminal).
    let mut p = Pty::spawn(&sh("exec sleep 30"), 80, 24).unwrap();
    let comm = format!("/proc/{}/comm", p.pid());
    let start = Instant::now();
    while std::fs::read_to_string(&comm).map(|c| c.trim() != "sleep").unwrap_or(true) {
        assert!(start.elapsed() < TIMEOUT, "child never became `sleep`");
        std::thread::yield_now();
    }
    p.writer().unwrap().write_all(&[0x03]).unwrap();
    assert_eq!(p.wait().unwrap(), 128 + libc::SIGINT);
    assert!(start.elapsed() < Duration::from_secs(5), "^C did not interrupt promptly");
}

#[test]
fn drop_terminates_and_reaps_child() {
    drop_ends("echo up; sleep 30");
}

#[test]
fn drop_lets_the_program_say_goodbye() {
    let p = Pty::spawn(&sh("trap 'echo bye; exit' HUP; echo up; read x"), 80, 24).unwrap();
    let mut r = p.reader().unwrap();
    read_until(&mut r, "up");
    drop(p);
    read_until(&mut r, "bye");
}

#[test]
fn drop_kills_a_program_that_ignores_the_hangup() {
    drop_ends("trap '' HUP; echo up; exec sleep 30");
}

/// Drop the terminal of `script` when it has printed "up", and wait until its process is gone.
fn drop_ends(script: &str) {
    let p = Pty::spawn(&sh(script), 80, 24).unwrap();
    let mut r = p.reader().unwrap();
    read_until(&mut r, "up");
    let pid = p.pid();
    drop(p);
    // The reaper thread collects the child shortly after SIGHUP.
    let start = Instant::now();
    loop {
        let gone = unsafe { libc::kill(pid, 0) } != 0;
        if gone {
            break;
        }
        assert!(start.elapsed() < TIMEOUT, "child {pid} still alive (or zombie) after drop");
        std::thread::yield_now();
    }
}

#[test]
fn one_batch_takes_everything_that_is_waiting() {
    // More than a terminal hands out in one read, less than what would block the writer.
    let mut p = Pty::spawn(&sh("printf %09000d 0"), 80, 24).unwrap();
    assert_eq!(p.wait().unwrap(), 0);
    let mut buf = vec![0; 64 * 1024];
    assert_eq!(p.reader().unwrap().read_batch(&mut buf).unwrap(), (9000, true));
}

/// A shell that starts `job` in the background like an interactive one (`set -m`: in a process
/// group of its own, which isn't hung up with the shell) and then runs `rest`.
fn with_job(job: &str, rest: &str) -> Command {
    sh(&format!("set -m; {job} & echo job=$!.; {rest}"))
}

/// Ends the job, whose id is in `out`. It must still have been running.
fn kill_job(out: &str) {
    let pid = out.split_once("job=").unwrap().1.split('.').next().unwrap().parse().unwrap();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0, "{out}");
}

#[test]
fn the_session_ends_with_the_shell_even_if_a_job_stays_behind() {
    // The job has the terminal open, so the kernel reports no end. Nor may the shell's last
    // words get lost now that it isn't the kernel who says when to stop.
    for i in 0..20 {
        let mut p = Pty::spawn(&with_job("sleep 60", &format!("echo token-{i}-end; exit 4")), 80, 24).unwrap();
        let out = read_all(&p);
        assert!(out.contains(&format!("token-{i}-end")), "{out:?}");
        // The code is there as soon as the output has ended.
        assert_eq!(p.try_wait().unwrap(), Some(4));
        kill_job(&out);
    }
}

#[test]
fn a_noisy_job_cannot_keep_the_session_open() {
    let mut p = Pty::spawn(&sh("read x"), 80, 24).unwrap();
    // The test is the job: it has the terminal open and never runs out of things to say.
    let tty = format!("/proc/{}/fd/0", p.pid());
    let mut job = File::options().write(true).custom_flags(libc::O_NOCTTY).open(tty).unwrap();
    p.writer().unwrap().write_all(b"\n").unwrap();
    p.wait().unwrap();
    let (mut r, mut len) = (p.reader().unwrap(), 0);
    loop {
        job.write_all(&[b'y'; 1000]).unwrap();
        match r.read(&mut [0; 4096]).unwrap() {
            0 => break,
            n => len += n,
        }
        assert!(len < 100_000, "this would go on forever");
    }
}

#[test]
fn the_reader_ends_after_drop_even_if_a_job_stays_behind() {
    let p = Pty::spawn(&with_job("sleep 60", "echo up; read x"), 80, 24).unwrap();
    let mut r = p.reader().unwrap();
    let out = read_until(&mut r, "up");
    drop(p);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(std::io::copy(&mut r, &mut std::io::sink())));
    rx.recv_timeout(TIMEOUT).expect("the reader is stuck").unwrap();
    kill_job(&out);
}
