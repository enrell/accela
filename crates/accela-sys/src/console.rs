//! The console we were started from.

/// GUI programs on Windows start detached from the console they were run in, so
/// `accela --help` would print nowhere. Attach to it, if there is one.
#[cfg(windows)]
pub fn attach_parent() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    // SAFETY: no pointers are involved. Output that is redirected to a file or pipe already
    // has a handle and must keep it.
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
pub fn attach_parent() {}
