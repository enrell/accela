//! Hiding a window while its programs go on.

use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW, ShowWindowAsync};

/// Show or hide the window `handle`. Asynchronous: the window's own messages arrive later,
/// not while the caller still holds its state.
pub fn set_visible(handle: isize, visible: bool) {
    // SAFETY: a stale handle only makes the call fail.
    unsafe { ShowWindowAsync(handle as *mut _, if visible { SW_SHOW } else { SW_HIDE }) };
}
