//! The pseudoconsole API, found at run time.
//!
//! Two implementations speak the same protocol:
//! - Microsoft's redistributable (`conpty.dll` + `OpenConsole.exe`, see
//!   `scripts/fetch-conpty.sh`), when it is installed next to our executable. It is far ahead
//!   of what Windows 10 ships: it hands sequences it doesn't know to the terminal instead of
//!   dropping them.
//! - `kernel32.dll`, on Windows 10 1809 and later.
//!
//! Nothing is linked against, so the program starts (and can say what's wrong) on older
//! versions.

use super::last_error;
use std::ffi::c_void;
use std::io;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::{FARPROC, HANDLE, HMODULE};
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::Threading::{
    DeleteProcThreadAttributeList, InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, UpdateProcThreadAttribute,
};
use windows_sys::core::{HRESULT, PCSTR, s, w};

type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type CloseFn = unsafe extern "system" fn(HPCON);

/// Don't repaint the screen after a resize: the terminal reflows its own copy, and the two
/// would mix. Only recent versions of Windows know it; always on in the redistributable.
const RESIZE_QUIRK: u32 = 0x2;
/// Ask the terminal for full key events (`CSI ? 9001 h`). A terminal that ignores the request
/// loses nothing. Always on in the redistributable.
const WIN32_INPUT_MODE: u32 = 0x4;
/// Redistributable only: measure text by grapheme cluster, as accela-vt does (its mode 2027),
/// so that a joined emoji is two columns wide for both. Any disagreement about widths leaves
/// the cursor in the wrong column. If accela-vt goes back to counting code points, this has to
/// become 0x10.
///
/// The value belongs to a two-bit field at 0x18. It used to be an experimental "passthrough"
/// mode, which is gone: passing sequences through is simply what the redistributable does now.
const GLYPH_WIDTH_GRAPHEMES: u32 = 0x8;

/// The version pinned in `scripts/fetch-conpty.sh` (1.25.261218001) was built by a compiler
/// that let AVX instructions slip into code for every x64 CPU: `OpenConsole.exe` would crash
/// on those without, which include Pentium and Celeron models of the Windows 11 era. They get
/// the system's version instead. To be removed with the next update, which has the fix.
fn cpu_runs_bundled_host() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::is_x86_feature_detected!("avx");
    #[cfg(not(target_arch = "x86_64"))]
    true
}

/// One implementation of the API. Lives forever: the library is never unloaded.
struct Api {
    name: &'static str,
    /// Optional behaviour to ask for; dropped if the implementation refuses it.
    flags: u32,
    create: CreateFn,
    resize: ResizeFn,
    close: CloseFn,
}

impl Api {
    fn load(name: &'static str, flags: u32, module: HMODULE, exports: [PCSTR; 3]) -> Option<Self> {
        if module.is_null() {
            return None;
        }
        let [create, resize, close] = exports.map(|e| unsafe { GetProcAddress(module, e) });
        // SAFETY: the signatures are those of consoleapi.h and of the package's conpty.h.
        unsafe {
            Some(Self {
                name,
                flags,
                create: std::mem::transmute::<FARPROC, Option<CreateFn>>(create)?,
                resize: std::mem::transmute::<FARPROC, Option<ResizeFn>>(resize)?,
                close: std::mem::transmute::<FARPROC, Option<CloseFn>>(close)?,
            })
        }
    }

    fn bundled(dir: &Path) -> Option<Self> {
        // Without OpenConsole.exe next to it, conpty.dll would quietly drive the system's
        // console host, which it isn't meant for.
        let dll = dir.join("conpty.dll");
        if !dll.is_file() || !dir.join("OpenConsole.exe").is_file() || !cpu_runs_bundled_host() {
            return None;
        }
        // The path is absolute, so there is no search for the DLL itself, and what it imports
        // may only come from System32.
        let path: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
        let module = unsafe { LoadLibraryExW(path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        let exports =
            [s!("ConptyCreatePseudoConsole"), s!("ConptyResizePseudoConsole"), s!("ConptyClosePseudoConsole")];
        Self::load("bundled conpty.dll", GLYPH_WIDTH_GRAPHEMES, module, exports)
    }

    fn system() -> Option<Self> {
        let module = unsafe { GetModuleHandleW(w!("kernel32.dll")) };
        let exports = [s!("CreatePseudoConsole"), s!("ResizePseudoConsole"), s!("ClosePseudoConsole")];
        Self::load("Windows (kernel32.dll)", RESIZE_QUIRK | WIN32_INPUT_MODE, module, exports)
    }

    /// The available implementations, best first.
    fn all() -> &'static [Self] {
        static APIS: OnceLock<Vec<Api>> = OnceLock::new();
        APIS.get_or_init(|| {
            let exe = std::env::current_exe().ok();
            let bundled = exe.as_deref().and_then(Path::parent).filter(|d| d.is_absolute()).and_then(Self::bundled);
            bundled.into_iter().chain(Self::system()).collect()
        })
    }
}

/// The implementation behind the most recent pseudoconsole, as an index into [`Api::all`].
static IN_USE: AtomicUsize = AtomicUsize::new(0);

/// Which pseudoconsole is in use, for an "about" box or a bug report: the bundled
/// `conpty.dll`, the one in Windows, or none.
pub fn conpty_info() -> &'static str {
    let in_use = Api::all().get(IN_USE.load(Ordering::Relaxed));
    in_use.map_or("none (needs Windows 10 version 1809 or later)", |api| api.name)
}

/// A live pseudoconsole. Dropping it closes it on a background thread, see [`Console::close`].
pub(super) struct Console {
    handle: HPCON,
    api: &'static Api,
}

fn check(what: &str, hr: HRESULT) -> io::Result<()> {
    if hr >= 0 {
        return Ok(());
    }
    // HRESULT_FROM_WIN32 wraps an ordinary error code in 0x8007xxxx.
    let code = if hr as u32 >> 16 == 0x8007 { hr & 0xffff } else { hr };
    let e = io::Error::from_raw_os_error(code);
    Err(io::Error::new(e.kind(), format!("{what}: {e}")))
}

fn coord((cols, rows): (u16, u16)) -> COORD {
    // `Pty` clamps to 1..=i16::MAX.
    COORD { X: cols as i16, Y: rows as i16 }
}

impl Console {
    /// Create a pseudoconsole that reads from `input` and writes to `output`. It keeps its
    /// own duplicates of both; the caller should close its copies.
    pub fn new(size: (u16, u16), input: &OwnedHandle, output: &OwnedHandle) -> io::Result<Self> {
        let unsupported = "no pseudoconsole support: Windows 10 version 1809 or later is required";
        let mut error = io::Error::new(io::ErrorKind::Unsupported, unsupported);
        // Falling back covers a bundled copy that can't run: quarantined, blocked by policy.
        for (index, api) in Api::all().iter().enumerate() {
            for flags in [api.flags, 0] {
                let mut handle: HPCON = 0;
                let (input, output) = (input.as_raw_handle(), output.as_raw_handle());
                let hr = unsafe { (api.create)(coord(size), input, output, flags, &mut handle) };
                match check("CreatePseudoConsole", hr) {
                    Ok(()) => {
                        IN_USE.store(index, Ordering::Relaxed);
                        return Ok(Self { handle, api });
                    }
                    Err(e) => error = e,
                }
            }
        }
        Err(error)
    }

    pub fn resize(&self, size: (u16, u16)) -> io::Result<()> {
        check("ResizePseudoConsole", unsafe { (self.api.resize)(self.handle, coord(size)) })
    }

    /// Close the pseudoconsole: every program still attached gets `CTRL_CLOSE_EVENT`, and the
    /// output pipe ends once they are gone and the last output is written.
    ///
    /// Before Windows 11 24H2 this waits for all of that, which in turn waits for someone to
    /// read the output. Call it from a thread that has nothing better to do.
    pub fn close(self) {
        let (handle, close) = (self.handle, self.api.close);
        std::mem::forget(self);
        unsafe { close(handle) };
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let (handle, close) = (self.handle, self.api.close);
        // If there is no thread to be had, leak the handle: that beats freezing the caller.
        let _ = super::background("conpty-close", move || unsafe { close(handle) });
    }
}

/// `STARTUPINFOEXW::lpAttributeList`: the console to attach the program to and, optionally,
/// the only handles it may inherit.
pub(super) struct AttributeList<'a> {
    // `usize` elements for the alignment.
    memory: Vec<usize>,
    /// The list points at the console's and the handles' memory instead of copying it.
    _borrowed: PhantomData<(&'a Console, &'a [HANDLE])>,
}

impl<'a> AttributeList<'a> {
    pub fn new(console: &'a Console, inherit: Option<&'a [HANDLE]>) -> io::Result<Self> {
        let entries = 1 + inherit.is_some() as u32;
        let mut bytes = 0;
        // This call always "fails"; it is how the size is found out.
        unsafe { InitializeProcThreadAttributeList(null_mut(), entries, 0, &mut bytes) };
        let mut memory = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        if unsafe { InitializeProcThreadAttributeList(memory.as_mut_ptr().cast(), entries, 0, &mut bytes) } == 0 {
            return Err(last_error("InitializeProcThreadAttributeList"));
        }
        let mut list = Self { memory, _borrowed: PhantomData };
        // The console's value *is* the handle; unlike the others it isn't passed by address.
        list.set(PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, console.handle as *const _, size_of::<HPCON>())?;
        if let Some(handles) = inherit {
            list.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles.as_ptr().cast(), size_of_val(handles))?;
        }
        Ok(list)
    }

    fn set(&mut self, attribute: u32, value: *const c_void, size: usize) -> io::Result<()> {
        let list = self.as_mut_ptr();
        let ok = unsafe { UpdateProcThreadAttribute(list, 0, attribute as usize, value, size, null_mut(), null()) };
        if ok == 0 { Err(last_error("UpdateProcThreadAttribute")) } else { Ok(()) }
    }

    pub fn as_mut_ptr(&mut self) -> *mut c_void {
        self.memory.as_mut_ptr().cast()
    }
}

impl Drop for AttributeList<'_> {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}
