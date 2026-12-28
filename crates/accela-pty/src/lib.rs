//! accela-pty: run a program inside a pseudo terminal, with one API for Unix PTYs and the
//! Windows pseudoconsole (ConPTY).
//!
//! ```no_run
//! # fn main() -> std::io::Result<()> {
//! use accela_pty::{Command, Pty};
//! let mut pty = Pty::spawn(&Command::default_shell(), 80, 24)?;
//! let mut reader = pty.reader()?; // blocking: give it its own thread
//! let mut writer = pty.writer()?; // may block when the program isn't reading: same
//! let mut buf = vec![0; 256 * 1024];
//! loop {
//!     let (len, eof) = reader.read_batch(&mut buf)?;
//!     // ... feed &buf[..len] to the emulator and write its replies to `writer` ...
//!     if eof {
//!         break;
//!     }
//! }
//! let exit_code = pty.wait()?;
//! # Ok(()) }
//! ```
//!
//! What both platforms promise:
//! - The reader sees all the output of the program, including a program that prints and exits
//!   at once, and then EOF.
//! - Dropping [`Pty`] ends the program and returns immediately. Whatever takes time (a grace
//!   period, reaping, draining) happens on a background thread.
//! - Nothing of the parent leaks into the program: no descriptors or handles, no signal mask
//!   or "ignore Ctrl+C" state.
//! - A starting directory that doesn't exist falls back to the parent's.
//!
//! The security notes of each backend are in the docs of `unix.rs` and `windows.rs`.

use std::io::{self, Read};
use std::path::PathBuf;

#[cfg(any(windows, test))]
mod cmdline;
#[cfg(any(windows, test))]
mod resolve;
#[cfg(any(windows, test))]
mod winenv;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{Pty, PtyReader, PtyWriter};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Pty, PtyReader, PtyWriter, conpty_info};

/// How accela presents itself to every program it runs.
const TERM_ENV: [(&str, &str); 4] = [
    ("TERM", "xterm-256color"),
    ("COLORTERM", "truecolor"),
    ("TERM_PROGRAM", "accela"),
    ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION")),
];

/// What some programs need to hear to use what accela can do, unless the user says otherwise.
/// Claude Code asks whether there are images, but only believes the terminals it knows.
const HINT_ENV: [(&str, &str); 1] = [("CLAUDE_CODE_FORCE_TERMINAL_IMAGES", "1")];

/// What to run inside the PTY.
#[derive(Clone, Debug)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Extra environment variables (set after the built-in TERM variables).
    pub env: Vec<(String, String)>,
    /// Variables of the parent environment not to pass on.
    pub env_remove: Vec<String>,
}

impl Command {
    pub fn new(program: impl Into<String>) -> Self {
        Self { program: program.into(), args: Vec::new(), cwd: None, env: Vec::new(), env_remove: Vec::new() }
    }

    pub fn arg(mut self, a: impl Into<String>) -> Self {
        self.args.push(a.into());
        self
    }

    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    pub fn env_remove(mut self, k: impl Into<String>) -> Self {
        self.env_remove.push(k.into());
        self
    }

    pub fn env(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.env.push((k.into(), v.into()));
        self
    }

    /// The user's shell.
    ///
    /// - Unix: `$SHELL`, falling back to `/bin/sh`.
    /// - Windows: PowerShell 7 (`pwsh.exe`) if it is on `PATH`, else Windows PowerShell, else
    ///   `%ComSpec%`, else `cmd.exe`. `$SHELL` is ignored there: when it is set at all, it comes
    ///   from MSYS or Cygwin and holds a path Windows can't resolve.
    pub fn default_shell() -> Self {
        #[cfg(unix)]
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        #[cfg(windows)]
        let shell = windows::default_shell();
        Self::new(shell)
    }
}

impl PtyReader {
    /// Block for the first bytes, then take whatever else is already waiting, up to
    /// `buf.len()`, without blocking again. Returns how many bytes were read and whether that
    /// was the end of the output (both can happen in the same call).
    ///
    /// Programs that write line by line produce many tiny reads; handing each of them to the
    /// UI would wake it hundreds of thousands of times.
    pub fn read_batch(&mut self, buf: &mut [u8]) -> io::Result<(usize, bool)> {
        if buf.is_empty() {
            return Ok((0, false));
        }
        let mut len = self.read(buf)?;
        if len == 0 {
            return Ok((0, true));
        }
        while len < buf.len() && self.ready() {
            match self.read_ready(&mut buf[len..]) {
                Ok(0) => return Ok((len, true)),
                Ok(n) => len += n,
                // Deliver what we have; a persistent error comes back on the next call.
                Err(_) => break,
            }
        }
        Ok((len, false))
    }
}
