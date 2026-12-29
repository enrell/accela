//! accela-sys: everything accela needs from the operating system besides the PTY and the
//! window. No GUI types: each module is plain data in, plain data out, and is tested
//! against the real system.

pub mod console;
pub mod crash;
pub mod git;
pub mod integration;
pub mod ipc;
pub mod notify;
pub mod paths;
pub mod process;
pub mod profiles;
pub mod ssh;
#[cfg(windows)]
pub mod tray;
pub mod update;
pub mod watch;
#[cfg(windows)]
pub mod window;
