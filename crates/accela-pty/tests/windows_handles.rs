//! Opening and closing tabs all day must not leak handles. Alone in its own process, because
//! the count is per process and other tests would move it.
#![cfg(windows)]

mod common;

use accela_pty::{Command, Pty};
use common::{TIMEOUT, run};
use std::time::Instant;
use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE};

/// How many handles this process has. Asked one by one: `GetProcessHandleCount` always says 0
/// on Wine. Handles are small multiples of four, and the lowest free one is reused.
fn handles() -> usize {
    let mut flags = 0;
    (1..4096usize).filter(|n| unsafe { GetHandleInformation((n * 4) as HANDLE, &mut flags) } != 0).count()
}

fn exercise() {
    let echo = Command::new("cmd").arg("/d").arg("/c").arg("echo hi");
    assert!(run(&echo).0.contains("hi"));
    // Closed while running, without ever reading; and one that never starts.
    drop(Pty::spawn(&Command::new("cmd"), 80, 24).unwrap());
    assert!(Pty::spawn(&Command::new("no-such-program-accela"), 80, 24).is_err());
}

#[test]
fn sessions_do_not_leak_handles() {
    // The first ones load DLLs and start thread pools.
    (0..3).for_each(|_| exercise());
    let before = handles();
    assert!(before > 0);
    const ROUNDS: usize = 15;
    (0..ROUNDS).for_each(|_| exercise());
    // Closing happens in the background: wait for it. A leak of one handle per round would
    // never get back below the limit.
    let limit = before + ROUNDS / 2;
    let start = Instant::now();
    while handles() > limit {
        assert!(start.elapsed() < TIMEOUT, "{before} handles before, {} after {ROUNDS} rounds", handles());
        std::thread::yield_now();
    }
}
