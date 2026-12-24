//! A minimal terminal for the tests: collects the output, answers the query a console host
//! starts with, and waits on what was printed instead of sleeping.
#![allow(dead_code)] // every test binary uses a part of it

use accela_pty::{Command, Pty, PtyWriter};
use std::io::Write;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const TIMEOUT: Duration = Duration::from_secs(20);

pub struct Terminal {
    pub pty: Pty,
    pub writer: PtyWriter,
    rx: mpsc::Receiver<Vec<u8>>,
    raw: Vec<u8>,
    eof: bool,
}

impl Terminal {
    pub fn open(cmd: &Command, cols: u16, rows: u16) -> Self {
        let pty = Pty::spawn(cmd, cols, rows).unwrap_or_else(|e| panic!("{}: {e}", cmd.program));
        let (mut reader, writer) = (pty.reader().unwrap(), pty.writer().unwrap());
        let mut replies = pty.writer().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = vec![0; 64 * 1024];
            loop {
                let (len, eof) = reader.read_batch(&mut buf).expect("read_batch");
                if buf[..len].windows(3).any(|w| w == b"\x1b[c") {
                    // Some versions of ConPTY hold the program back until this arrives.
                    let _ = replies.write_all(b"\x1b[?62c");
                }
                if (len > 0 && tx.send(buf[..len].to_vec()).is_err()) || eof {
                    return;
                }
            }
        });
        Self { pty, writer, rx, raw: Vec::new(), eof: false }
    }

    /// What was printed so far, without escape sequences.
    pub fn text(&self) -> String {
        strip(&String::from_utf8_lossy(&self.raw))
    }

    fn pump(&mut self, deadline: Instant, what: &str) {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.rx.recv_timeout(left) {
            Ok(chunk) => self.raw.extend_from_slice(&chunk),
            Err(mpsc::RecvTimeoutError::Disconnected) => self.eof = true,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("timed out waiting for {what}: {:?}", self.text()),
        }
    }

    pub fn wait_text(&mut self, needle: &str) {
        self.wait_for(needle, |text| text.contains(needle));
    }

    pub fn wait_for(&mut self, what: &str, condition: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !condition(&self.text()) {
            assert!(!self.eof, "EOF before {what:?}: {:?}", self.text());
            self.pump(deadline, what);
        }
    }

    pub fn send(&mut self, text: &str) {
        self.writer.write_all(text.as_bytes()).unwrap();
    }

    /// Everything up to EOF, and the exit code.
    pub fn finish(mut self) -> (String, i32) {
        let deadline = Instant::now() + TIMEOUT;
        while !self.eof {
            self.pump(deadline, "EOF");
        }
        (self.text(), self.pty.wait().unwrap())
    }

    /// The number after the last `marker` printed, which ends with a dot.
    pub fn number_after(&self, marker: &str) -> u32 {
        let text = self.text();
        let (_, tail) = text.rsplit_once(marker).unwrap_or_else(|| panic!("no {marker:?} in {text:?}"));
        tail.split('.').next().unwrap().parse().unwrap()
    }
}

/// Run a program to its end.
pub fn run(cmd: &Command) -> (String, i32) {
    Terminal::open(cmd, 200, 50).finish()
}

/// Remove CSI, OSC and two-byte escape sequences.
fn strip(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                // Moving the cursor to a new place separates words.
                if chars.by_ref().find(|c| ('@'..='~').contains(c)) == Some('H') {
                    out.push('\n');
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}
