//! A record of why accela died. It has no console to say it on, on Windows in particular,
//! and a fault in a window callback ends the process without a word.

use std::backtrace::Backtrace;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Keep the last reports only: a few, not a history.
const MAX_LOG: u64 = 64 << 10;

static LOG: OnceLock<PathBuf> = OnceLock::new();

fn append(path: &Path, report: &str) {
    let fresh = std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG);
    let file = std::fs::OpenOptions::new().create(true).append(!fresh).write(true).truncate(fresh).open(path);
    if let Ok(mut file) = file {
        let _ = file.write_all(report.as_bytes());
    }
}

fn record(what: &str) {
    let when = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
    let report = format!("accela {} at {when}: {what}\n{}\n", env!("CARGO_PKG_VERSION"), Backtrace::force_capture());
    let _ = std::io::stderr().write_all(report.as_bytes());
    if let Some(path) = LOG.get() {
        append(path, &report);
    }
}

/// Write panics, and on Windows memory faults, to `dir/crash.log` as well as to stderr.
pub fn report_to(dir: &Path) {
    if std::fs::create_dir_all(dir).is_err() || LOG.set(dir.join("crash.log")).is_err() {
        return;
    }
    std::panic::set_hook(Box::new(|info| record(&info.to_string())));
    #[cfg(windows)]
    windows::watch_faults();
}

#[cfg(windows)]
mod windows {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS};
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
        GetModuleHandleExW,
    };

    /// Access violation, illegal instruction, failed page-in, corrupt heap. Not stack
    /// overflow: there's no stack left to write a report with.
    const FATAL: [u32; 4] = [0xc000_0005, 0xc000_001d, 0xc000_0006, 0xc000_0374];
    static REPORTED: AtomicBool = AtomicBool::new(false);

    pub fn watch_faults() {
        // First in line: once a fault crosses a window callback, nobody else is asked.
        unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
    }

    fn module_of(address: *const core::ffi::c_void) -> String {
        let mut module = std::ptr::null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        if unsafe { GetModuleHandleExW(flags, address.cast(), &mut module) } == 0 {
            return "unknown module".into();
        }
        let mut name = [0u16; 512];
        let len = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) } as usize;
        let name = String::from_utf16_lossy(&name[..len.min(name.len())]);
        format!("{name}+{:#x}", address as usize - module as usize)
    }

    unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system hands the handler a valid record.
        let record = unsafe { &*(*info).ExceptionRecord };
        let code = record.ExceptionCode as u32;
        if FATAL.contains(&code) && !REPORTED.swap(true, Ordering::Relaxed) {
            super::record(&format!("exception {code:#010x} in {}", module_of(record.ExceptionAddress)));
        }
        0 // Keep looking: this only takes notes.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_does_not_grow_without_end() {
        let dir = std::env::temp_dir().join(format!("accela-crash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("crash.log");
        append(&log, "one\n");
        append(&log, "two\n");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "one\ntwo\n");
        append(&log, &"x".repeat(MAX_LOG as usize));
        append(&log, "new\n");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "new\n");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
