//! What it takes to run a program in Wine's pseudoconsole. Real Windows gets none of this.
//!
//! Wine attaches the program to the console but leaves its standard handles null, where
//! Windows opens them: the program runs, and everything it prints goes nowhere. So open them
//! here and let the program inherit exactly those two. In Wine, `\Device\ConDrv\Input` and
//! `\Output` mean "the console of whoever uses the handle", so they need no console of ours.
//! (Wine 9: `init_console` in dlls/kernelbase/console.c, `console_input` in server/console.c.)
//!
//! Wine also ignores resizes and never sends `CTRL_CLOSE_EVENT`.

use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
};
use windows_sys::Win32::Foundation::{OBJ_INHERIT, UNICODE_STRING};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
    FILE_WRITE_DATA, SYNCHRONIZE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::core::{s, w};

pub fn is_wine() -> bool {
    static WINE: OnceLock<bool> = OnceLock::new();
    *WINE.get_or_init(|| unsafe { GetProcAddress(GetModuleHandleW(w!("ntdll.dll")), s!("wine_get_version")).is_some() })
}

/// The program's stdin and stdout/stderr, inheritable. `None` on Windows.
pub fn console_handles() -> Option<[OwnedHandle; 2]> {
    if !is_wine() {
        return None;
    }
    Some([open(r"\Device\ConDrv\Input")?, open(r"\Device\ConDrv\Output")?])
}

fn open(name: &str) -> Option<OwnedHandle> {
    let mut name: Vec<u16> = name.encode_utf16().collect();
    let bytes = size_of_val(name.as_slice()) as u16;
    let name = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: name.as_mut_ptr() };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: null_mut(),
        ObjectName: &name,
        Attributes: OBJ_INHERIT,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut handle = null_mut();
    let mut status: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
    let access = FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE;
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut status,
            null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    // SAFETY: on success the handle is new and ours.
    (result >= 0).then(|| unsafe { OwnedHandle::from_raw_handle(handle) })
}
