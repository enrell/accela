//! Unix backend: minimal, hardened PTY spawning on top of libc.
//!
//! Security notes:
//! - Every fd we create is `O_CLOEXEC`, and the child additionally closes every fd above 2
//!   (but for a close-on-exec pipe that says why `exec` failed), so no parent descriptor
//!   (sockets, GPU, files) leaks into the shell.
//! - The child gets a clean signal mask and default dispositions.
//! - Everything that allocates happens before `fork`; the child only performs
//!   async-signal-safe calls.

use crate::{Command, HINT_ENV, TERM_ENV};
use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// How long a program that ignores SIGHUP gets before SIGKILL.
const GRACE_MS: i32 = 2_000;

/// How long [`Pty::spawn`] waits to hear that the program has started. It takes about a
/// millisecond; a directory on a dead network drive must not freeze the window for longer.
const START_MS: i32 = 1_000;

/// How much to read once the program has exited. The kernel holds up to some 20 KB of its last
/// output; anything beyond comes from what it left in the background, which may never stop.
const TAIL: usize = 64 * 1024;

/// A program running in a pseudo terminal. Dropping it hangs the program up (SIGHUP, then
/// SIGKILL after a grace period) without blocking.
pub struct Pty {
    master: OwnedFd,
    pid: libc::pid_t,
    /// A pidfd: readable once the program has exited. `None` before Linux 5.3.
    exited: Option<OwnedFd>,
    /// Set once the child has been reaped; its pid may belong to someone else from then on.
    exit: Option<i32>,
}

/// The program's output. Independent of [`Pty`]: it can live on its own thread and outlive it.
///
/// It ends when the program exits. A terminal by itself only ends when nobody has it open any
/// more, which would keep a tab around for as long as anything started with `&` is running.
pub struct PtyReader {
    master: File,
    exited: Option<OwnedFd>,
    /// What is left of [`TAIL`], once the program has exited.
    tail: Option<usize>,
}

/// The program's input (what the user types). Independent of [`Pty`], like [`PtyReader`].
pub struct PtyWriter(File);

fn cvt(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

fn cstr(s: &[u8]) -> io::Result<CString> {
    CString::new(s).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "nul byte in argument"))
}

fn winsize(cols: u16, rows: u16, px_w: u16, px_h: u16) -> libc::winsize {
    libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: px_w, ws_ypixel: px_h }
}

fn pipe() -> io::Result<(File, File)> {
    let mut fds = [0; 2];
    unsafe {
        cvt(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC))?;
        Ok((File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])))
    }
}

/// Close every fd >= `first`. Async-signal-safe.
unsafe fn close_fds_from(first: libc::c_int) {
    // close_range(2) is available on Linux >= 5.9; fall back to a bounded loop.
    let r = unsafe { libc::syscall(libc::SYS_close_range, first, u32::MAX, 0u32) };
    if r != 0 {
        let max = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
        let max = if max <= 0 { 4096 } else { max.min(65536) } as libc::c_int;
        for fd in first..max {
            unsafe { libc::close(fd) };
        }
    }
}

impl Pty {
    /// Spawn `cmd` attached to a new PTY of the given size.
    pub fn spawn(cmd: &Command, cols: u16, rows: u16) -> io::Result<Self> {
        // Everything that allocates must happen before fork(): after it, only
        // async-signal-safe calls are allowed (no malloc, so no setenv/execvp).
        let env = build_env(cmd);
        let path_var = env.iter().find(|(k, _)| k.as_slice() == b"PATH").map(|(_, v)| v.clone());
        let program = resolve_program(&cmd.program, path_var.as_deref())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{}: command not found", cmd.program)))?;
        let prog = cstr(program.as_os_str().as_bytes())?;
        let argv_c: Vec<CString> = std::iter::once(cstr(cmd.program.as_bytes()))
            .chain(cmd.args.iter().map(|a| cstr(a.as_bytes())))
            .collect::<io::Result<_>>()?;
        let mut argv: Vec<*const libc::c_char> = argv_c.iter().map(|s| s.as_ptr()).collect();
        argv.push(std::ptr::null());
        let envp_c: Vec<CString> = env
            .iter()
            .filter_map(|(k, v)| {
                let mut kv = k.clone();
                kv.push(b'=');
                kv.extend_from_slice(v);
                CString::new(kv).ok()
            })
            .collect();
        let mut envp: Vec<*const libc::c_char> = envp_c.iter().map(|s| s.as_ptr()).collect();
        envp.push(std::ptr::null());
        let cwd = cmd.cwd.as_ref().map(|p| cstr(OsStr::new(p).as_bytes())).transpose()?;

        unsafe {
            let master = cvt(libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC))?;
            let master_fd = OwnedFd::from_raw_fd(master);
            cvt(libc::grantpt(master))?;
            cvt(libc::unlockpt(master))?;
            let mut name = [0 as libc::c_char; 128];
            cvt(libc::ptsname_r(master, name.as_mut_ptr(), name.len()))?;
            let ws = winsize(cols.max(1), rows.max(1), 0, 0);
            cvt(libc::ioctl(master, libc::TIOCSWINSZ, &ws))?;

            let slave = cvt(libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC))?;
            let slave_fd = OwnedFd::from_raw_fd(slave);
            let (mut failure, failure_in) = pipe()?;

            let pid = libc::fork();
            if pid < 0 {
                return Err(io::Error::last_os_error());
            }
            if pid == 0 {
                // Child: async-signal-safe calls only.
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
                for sig in 1..32 {
                    if sig != libc::SIGKILL && sig != libc::SIGSTOP {
                        libc::signal(sig, libc::SIG_DFL);
                    }
                }
                libc::setsid();
                libc::ioctl(slave, libc::TIOCSCTTY as _, 0);
                // dup2 clears O_CLOEXEC on the new descriptors.
                libc::dup2(slave, 0);
                libc::dup2(slave, 1);
                libc::dup2(slave, 2);
                // Refused if it already is 3, which is just as well.
                libc::dup3(failure_in.as_raw_fd(), 3, libc::O_CLOEXEC);
                close_fds_from(4);
                if let Some(dir) = &cwd {
                    libc::chdir(dir.as_ptr());
                }
                libc::execve(prog.as_ptr(), argv.as_ptr(), envp.as_ptr());
                let errno = io::Error::last_os_error().raw_os_error().unwrap_or(0);
                libc::write(3, (&raw const errno).cast(), size_of_val(&errno));
                libc::_exit(127);
            }
            drop((slave_fd, failure_in));
            let pidfd = libc::syscall(libc::SYS_pidfd_open, pid, 0) as libc::c_int;
            let exited = (pidfd >= 0).then(|| OwnedFd::from_raw_fd(pidfd));
            let mut pty = Pty { master: master_fd, pid, exited, exit: None };
            // A successful exec closes the pipe without a word.
            let mut errno = [0; size_of::<libc::c_int>()];
            if poll([failure.as_raw_fd()], START_MS)? != [0] && failure.read_exact(&mut errno).is_ok() {
                pty.wait()?;
                let e = io::Error::from_raw_os_error(libc::c_int::from_ne_bytes(errno));
                return Err(io::Error::new(e.kind(), format!("{}: {e}", cmd.program)));
            }
            Ok(pty)
        }
    }

    pub fn resize(&self, cols: u16, rows: u16, px_w: u16, px_h: u16) -> io::Result<()> {
        let ws = winsize(cols.max(1), rows.max(1), px_w, px_h);
        unsafe { cvt(libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws)) }.map(|_| ())
    }

    /// Current (cols, rows) as the kernel sees it.
    pub fn size(&self) -> io::Result<(u16, u16)> {
        let mut ws = winsize(0, 0, 0, 0);
        unsafe { cvt(libc::ioctl(self.master.as_raw_fd(), libc::TIOCGWINSZ, &mut ws))? };
        Ok((ws.ws_col, ws.ws_row))
    }

    /// Independent handles for reading (blocking, own thread) and writing.
    pub fn reader(&self) -> io::Result<PtyReader> {
        let exited = self.exited.as_ref().map(OwnedFd::try_clone).transpose()?;
        Ok(PtyReader { master: File::from(self.master.try_clone()?), exited, tail: None })
    }
    pub fn writer(&self) -> io::Result<PtyWriter> {
        Ok(PtyWriter(File::from(self.master.try_clone()?)))
    }

    pub fn pid(&self) -> libc::pid_t {
        self.pid
    }

    /// The program's process id. It names that process only until [`Pty::wait`] or
    /// [`Pty::try_wait`] reports the exit.
    pub fn process_id(&self) -> u32 {
        self.pid as u32
    }

    /// The process group in the foreground of the terminal: the shell itself at the prompt, the
    /// job it is running otherwise. `None` when there is none (the program has exited).
    pub fn foreground_group(&self) -> Option<u32> {
        let pgid = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        u32::try_from(pgid).ok().filter(|&p| p != 0)
    }

    /// Wait for the child to exit and return its exit code (128 + signal if killed).
    pub fn wait(&mut self) -> io::Result<i32> {
        self.reap(0).map(|code| code.unwrap_or(-1))
    }

    /// Non-blocking [`Pty::wait`].
    pub fn try_wait(&mut self) -> io::Result<Option<i32>> {
        self.reap(libc::WNOHANG)
    }

    fn reap(&mut self, options: libc::c_int) -> io::Result<Option<i32>> {
        if self.exit.is_some() {
            return Ok(self.exit);
        }
        let mut status = 0;
        loop {
            match unsafe { libc::waitpid(self.pid, &mut status, options) } {
                0 => return Ok(None),
                r if r == self.pid => {
                    self.exit = Some(decode_status(status));
                    return Ok(self.exit);
                }
                _ => {
                    let e = io::Error::last_os_error();
                    if e.kind() != io::ErrorKind::Interrupted {
                        return Err(e);
                    }
                }
            }
        }
    }
}

impl PtyReader {
    /// Whether a read would return at once, be it with data or with the end of the output.
    pub(crate) fn ready(&self) -> bool {
        poll([self.master.as_raw_fd()], 0).is_ok_and(|[events]| events != 0)
    }

    /// Block until there is something to read. `false`: the program has exited and there is
    /// nothing left of what it wrote.
    fn wait(&mut self) -> io::Result<bool> {
        let [_, exited] = poll([self.master.as_raw_fd(), raw(&self.exited)], -1)?;
        if exited == 0 {
            return Ok(true);
        }
        // Ask again: it may have written its last words between the two halves of that poll.
        // They are all visible by now, since polling a PTY waits for writes to come through.
        Ok(*self.tail.get_or_insert(TAIL) > 0 && self.ready())
    }

    /// Read when [`PtyReader::ready`] has said that it won't block.
    pub(crate) fn read_ready(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.master.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // Linux's way of saying that every program holding the terminal has gone.
                Err(e) if e.raw_os_error() == Some(libc::EIO) => return Ok(0),
                Ok(n) => {
                    self.tail = self.tail.map(|left| left.saturating_sub(n));
                    return Ok(n);
                }
                e => return e,
            }
        }
    }
}

impl Read for PtyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.wait()? { self.read_ready(buf) } else { Ok(0) }
    }
}

impl Write for PtyWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The parent environment plus terminal variables and `cmd.env` overrides.
fn build_env(cmd: &Command) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut env: Vec<(Vec<u8>, Vec<u8>)> = std::env::vars_os()
        .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec()))
        .filter(|(k, _)| !cmd.env_remove.iter().any(|r| r.as_bytes() == k.as_slice()))
        .collect();
    for (k, v) in HINT_ENV {
        if !env.iter().any(|(ek, _)| ek.as_slice() == k.as_bytes()) {
            env.push((k.as_bytes().to_vec(), v.as_bytes().to_vec()));
        }
    }
    let mut set = |k: &str, v: &str| {
        env.retain(|(ek, _)| ek.as_slice() != k.as_bytes());
        env.push((k.as_bytes().to_vec(), v.as_bytes().to_vec()));
    };
    for (k, v) in TERM_ENV {
        set(k, v);
    }
    for (k, v) in &cmd.env {
        set(k, v);
    }
    env
}

/// Resolve `program` like execvp would, but in the parent.
fn resolve_program(program: &str, path: Option<&[u8]>) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let is_exec = |p: &std::path::Path| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if program.contains('/') {
        return Some(PathBuf::from(program));
    }
    let path = path.unwrap_or(b"/usr/local/bin:/usr/bin:/bin");
    path.split(|&b| b == b':')
        .filter(|d| !d.is_empty())
        .map(|d| std::path::Path::new(OsStr::from_bytes(d)).join(program))
        .find(|p| is_exec(p))
}

/// The descriptor for [`poll`], which skips negative ones.
fn raw(fd: &Option<OwnedFd>) -> libc::c_int {
    fd.as_ref().map_or(-1, |fd| fd.as_raw_fd())
}

/// What happened to each of `fds` within `timeout_ms` (-1 = however long it takes).
fn poll<const N: usize>(fds: [libc::c_int; N], timeout_ms: i32) -> io::Result<[libc::c_short; N]> {
    let mut fds = fds.map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
    loop {
        if unsafe { libc::poll(fds.as_mut_ptr(), N as libc::nfds_t, timeout_ms) } >= 0 {
            return Ok(fds.map(|fd| fd.revents));
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

fn decode_status(status: libc::c_int) -> i32 {
    if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else if libc::WIFSIGNALED(status) {
        128 + libc::WTERMSIG(status)
    } else {
        -1
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if self.exit.is_some() {
            return;
        }
        let pid = self.pid;
        unsafe { libc::kill(pid, libc::SIGHUP) };
        let mut status = 0;
        if unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } == pid {
            return;
        }
        // Reap in the background so the UI never blocks and no zombie is left.
        // Programs that ignore SIGHUP get SIGKILL after a grace period.
        let exited = self.exited.take();
        let _ = std::thread::Builder::new().name("pty-reaper".into()).spawn(move || {
            // Without a pidfd there is nothing to poll, and this just lets the time pass.
            let _ = poll([raw(&exited)], GRACE_MS);
            unsafe {
                if libc::waitpid(pid, &mut status, libc::WNOHANG) == 0 {
                    libc::kill(pid, libc::SIGKILL);
                    libc::waitpid(pid, &mut status, 0);
                }
            }
        });
    }
}
