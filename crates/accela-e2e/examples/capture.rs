//! Run a program in the real PTY and emulator, answer its queries, and show what it does with
//! images: `cargo run -p accela-e2e --example capture -- SECONDS PASTE PROGRAM [ARGS]`.
//! PASTE is pasted half way through (empty: nothing).

use accela_pty::{Command, Pty};
use accela_vt::{Term, input::encode_paste};
use std::io::Write;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Escape sequences made readable, long payloads cut.
fn readable(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).chars().take(220).flat_map(char::escape_default).collect()
}

/// The APC and DCS strings in `raw`, and the queries.
fn strings(raw: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < raw.len() {
        if raw[i] == 0x1b && matches!(raw[i + 1], b'_' | b'P') {
            let end = raw[i..].windows(2).position(|w| w == b"\x1b\\").map_or(raw.len(), |n| i + n);
            out.push(format!("{} ({} bytes)", readable(&raw[i..end]), end - i));
            i = end;
        }
        i += 1;
    }
    out
}

fn main() {
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args.next().and_then(|s| s.parse().ok()).expect("SECONDS");
    let mut paste = args.next().filter(|p| !p.is_empty());
    let program = args.next().expect("PROGRAM");
    let cmd = args.fold(Command::new(program), |c, a| c.arg(a));
    let (cols, rows) = (120, 40);
    let pty = Pty::spawn(&cmd, cols, rows).expect("spawn");
    let (mut reader, mut writer) = (pty.reader().unwrap(), pty.writer().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 1 << 16];
        while let Ok((len, eof)) = reader.read_batch(&mut buf) {
            if tx.send(buf[..len].to_vec()).is_err() || eof {
                break;
            }
        }
    });
    let mut term = Term::new(cols as usize, rows as usize);
    term.set_cell_size(10, 20);
    let (mut raw, start, mut replies) = (Vec::new(), Instant::now(), Vec::new());
    while start.elapsed() < Duration::from_secs(seconds) {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(50)) {
            term.feed(&chunk);
            raw.extend(chunk);
        }
        let reply = term.take_output();
        if !reply.is_empty() {
            let _ = writer.write_all(&reply);
            replies.extend(reply);
        }
        let _ = term.take_events();
        if start.elapsed() > Duration::from_secs(seconds / 2)
            && let Some(p) = paste.take()
        {
            let _ = writer.write_all(&encode_paste(&p, term.modes().bracketed_paste));
        }
    }
    println!("== strings from the program");
    let all = strings(&raw);
    for s in all.iter().take(60) {
        println!("{s}");
    }
    println!("({} in total)\n== replies\n{}", all.len(), String::from_utf8_lossy(&replies).escape_debug());
    println!("== placeholders: {}", String::from_utf8_lossy(&raw).matches('\u{10EEEE}').count());
    println!("== placements: {:?}", term.visible_placements());
    println!("== screen");
    for line in term.screen_text() {
        println!("{line}");
    }
}
