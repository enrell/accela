//! Windows backend: a program attached to a pseudoconsole (ConPTY).
//!
//! # How it ends
//!
//! A pseudoconsole keeps its output pipe open after the program is gone, so nothing would
//! ever tell the reader to stop. Each [`Pty`] has a supervisor thread, asleep until one of:
//!
//! - **The program exits.** The supervisor closes the pseudoconsole. The console host writes
//!   what it still holds and closes its end of the pipe: the reader gets the last output, then
//!   EOF. On Windows before 11 24H2 closing *waits* for that output to be read, which is why
//!   it happens neither on the reader nor on the UI thread.
//! - **[`Pty`] is dropped.** The supervisor closes the pseudoconsole first, as closing a tab of
//!   Windows Terminal does: every program attached to the console gets `CTRL_CLOSE_EVENT` (what
//!   SIGHUP is on Unix) and a few seconds to save its state, after which Windows ends it. If
//!   the program we started is still there after the grace period, it is terminated.
//!
//! There is deliberately no job object with `KILL_ON_JOB_CLOSE`. It would also kill what the
//! user started *from* the terminal but isn't part of it: `notepad`, `code .`, `start ...`.
//! Closing the console draws the right line, since those programs aren't attached to it. If
//! accela itself dies, its handles close with it and the console host ends the session.
//!
//! # For whoever reads the output
//!
//! - Start reading right after [`Pty::spawn`] and write the emulator's replies back. The
//!   console host opens with a query (`CSI c`, device attributes). Versions 1.22 to 1.24 of the
//!   redistributable hold the program back until it is answered, up to 3 seconds; others, such
//!   as the one `scripts/fetch-conpty.sh` pins, ask but don't wait.
//! - It also sends `CSI ? 9001 h` (win32-input-mode, optional) and `CSI ? 1004 h` (focus
//!   events). Input and output are UTF-8, whatever the code page of the programs.
//!
//! # Security notes
//!
//! - The program inherits no handle. `STARTF_USESTDHANDLES` with null handles also keeps a
//!   redirected stdin or stdout of ours from being duplicated into it.
//! - Programs are found by us, never in the current directory (see `resolve.rs`), and started
//!   by their full path. `conpty.dll` is only loaded from our own directory.
//! - Arguments of batch files are escaped for `cmd.exe` or refused (see `cmdline.rs`).
//! - The program starts with the default error mode and with Ctrl+C enabled, whatever the
//!   process that started accela had set.

mod conpty;
mod wine;

use crate::resolve::{self, Kind};
use crate::winenv::Env;
use crate::{Command, cmdline};
use conpty::{AttributeList, Console};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, ReadFile, WriteFile,
};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    CREATE_DEFAULT_ERROR_MODE, CREATE_UNICODE_ENVIRONMENT, CreateEventW, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, INFINITE, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, SetEvent,
    TerminateProcess, WaitForMultipleObjects, WaitForSingleObject,
};

pub use conpty::conpty_info;

/// Room for output the reader hasn't fetched yet. The default (4 KB) costs a context switch
/// per page of output.
const OUTPUT_BUFFER: u32 = 128 * 1024;

/// How long the program gets to end by itself after its console is closed. Windows allows a
/// `CTRL_CLOSE_EVENT` handler 5 seconds; this only has to be longer.
const GRACE_MS: u32 = 6_000;

/// A program running in a pseudoconsole. Dropping it closes the console, which ends the
/// programs attached to it, without blocking.
pub struct Pty {
    /// Our ends of the pipes. Holding `input` keeps the session alive while no writer exists.
    input: OwnedHandle,
    output: OwnedHandle,
    process: Arc<OwnedHandle>,
    pid: u32,
    session: Arc<Mutex<Session>>,
    /// Wakes the supervisor when this struct is dropped.
    dropped: Arc<OwnedHandle>,
}

struct Session {
    /// `None` once the program has exited.
    console: Option<Console>,
    size: (u16, u16),
}

/// The program's output. Independent of [`Pty`]: it can live on its own thread and outlive it.
pub struct PtyReader(OwnedHandle);

/// The program's input (what the user types). Independent of [`Pty`], like [`PtyReader`].
pub struct PtyWriter(OwnedHandle);

fn last_error(what: &str) -> io::Error {
    let e = io::Error::last_os_error();
    io::Error::new(e.kind(), format!("{what}: {e}"))
}

/// NUL-terminated UTF-16.
fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// Run `f` on a thread of its own. They only wait, so a small stack will do.
fn background(name: &str, f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new().name(name.into()).stack_size(128 * 1024).spawn(f).map(drop)
}

/// The (read, write) ends of an anonymous pipe, neither of them inheritable.
fn pipe(buffer: u32) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write): (HANDLE, HANDLE) = (null_mut(), null_mut());
    if unsafe { CreatePipe(&mut read, &mut write, null(), buffer) } == 0 {
        return Err(last_error("CreatePipe"));
    }
    // SAFETY: both handles are new and ours.
    Ok(unsafe { (OwnedHandle::from_raw_handle(read), OwnedHandle::from_raw_handle(write)) })
}

/// ConPTY sizes are signed 16-bit, and it refuses zero.
fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    let clamp = |n: u16| n.clamp(1, i16::MAX as u16);
    (clamp(cols), clamp(rows))
}

/// Like `Path::is_file`, but without opening the file: the Store's "app execution aliases"
/// (`WindowsApps\pwsh.exe`) can be started but not opened.
fn is_file(path: &str) -> bool {
    let attributes = unsafe { GetFileAttributesW(wide(path).as_ptr()) };
    attributes != INVALID_FILE_ATTRIBUTES && attributes & FILE_ATTRIBUTE_DIRECTORY == 0
}

/// `C:\Windows\System32`, from the system rather than from a variable anyone can set.
fn system_directory() -> String {
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len > buf.len() {
        return r"C:\Windows\System32".into();
    }
    String::from_utf16_lossy(&buf[..len])
}

pub(crate) fn default_shell() -> String {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    let system = system_directory();
    let find = |program: &str| resolve::resolve(program, &var("PATH"), &var("PATHEXT"), &system, &is_file);
    let powershell = format!(r"{system}\WindowsPowerShell\v1.0\powershell.exe");
    find("pwsh.exe")
        .or_else(|| is_file(&powershell).then_some(powershell))
        .or_else(|| Some(var("ComSpec")).filter(|p| Path::new(p).is_absolute() && is_file(p)))
        .unwrap_or_else(|| "cmd.exe".into())
}

/// The directory to start in, or `None` for the parent's.
fn start_directory(dir: Option<&Path>) -> Option<PathBuf> {
    let dir = std::path::absolute(dir.filter(|d| d.is_dir())?).ok()?;
    // `fs::canonicalize` returns `\\?\C:\dir`. Most programs, cmd.exe among them, can't work in
    // a directory spelled like that.
    let short = dir.to_str().and_then(|s| s.strip_prefix(r"\\?\")).filter(|s| s.as_bytes().get(1) == Some(&b':'));
    Some(short.map(PathBuf::from).unwrap_or(dir))
}

/// The program's full path and its command line, both NUL-terminated.
fn launch(cmd: &Command, env: &Env, cwd: Option<&Path>) -> io::Result<(Vec<u16>, Vec<u16>)> {
    let system = system_directory();
    let mut program = cmd.program.clone();
    if resolve::has_directory(&program) {
        // Relative to where the program will run, as on Unix.
        let path = cwd.map(|d| d.join(&program)).unwrap_or_else(|| PathBuf::from(&program));
        program = std::path::absolute(path)?.to_string_lossy().into_owned();
    }
    let (path, pathext) = (env.get("PATH").unwrap_or_default(), env.get("PATHEXT").unwrap_or_default());
    let program = resolve::resolve(&program, &path, &pathext, &system, &is_file)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{}: command not found", cmd.program)))?;
    match resolve::kind(&program) {
        Kind::Program => Ok((wide(&program), cmdline::standard(&cmd.program, &cmd.args)?)),
        Kind::CommandProcessor => Ok((wide(&program), cmdline::cmd_exe(&cmd.program, &cmd.args)?)),
        // Always the system's cmd.exe: the escaping is made for its parser, and %ComSpec% may
        // name another one.
        Kind::Batch => Ok((wide(format!(r"{system}\cmd.exe")), cmdline::batch(&program, &cmd.args)?)),
    }
}

/// Start the program inside `console`. Returns its process handle and id.
fn create_process(
    program: &[u16],
    line: &mut [u16],
    env: &[u16],
    cwd: Option<&Path>,
    console: &Console,
) -> io::Result<(OwnedHandle, u32)> {
    let handles = wine::console_handles();
    let inherit = handles.as_ref().map(|h| h.each_ref().map(|h| h.as_raw_handle()));
    let mut attributes = AttributeList::new(console, inherit.as_ref().map(|h| h.as_slice()))?;
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    // The standard handles stay null, and the console's take their place. Without the flag, a
    // parent with a redirected stdout would pass that on.
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    if let Some([input, output]) = inherit {
        startup.StartupInfo.hStdInput = input;
        startup.StartupInfo.hStdOutput = output;
        startup.StartupInfo.hStdError = output;
    }
    startup.lpAttributeList = attributes.as_mut_ptr();
    let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_DEFAULT_ERROR_MODE;
    // "Ignore Ctrl+C" is inherited, and launchers that use CREATE_NEW_PROCESS_GROUP set it:
    // the shell would never see ^C. It means nothing to a GUI process, so just switch it off.
    unsafe { SetConsoleCtrlHandler(None, 0) };
    let mut spawn = |cwd: Option<&Path>| {
        let cwd = cwd.map(wide);
        let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let created = unsafe {
            CreateProcessW(
                program.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                inherit.is_some() as i32,
                flags,
                env.as_ptr().cast(),
                cwd.as_ref().map_or(null(), |d| d.as_ptr()),
                &startup.StartupInfo,
                &mut process,
            )
        };
        if created == 0 { Err(io::Error::last_os_error()) } else { Ok(process) }
    };
    let process = match spawn(cwd) {
        // A directory that exists but can't be entered, or that has just gone.
        Err(_) if cwd.is_some() => spawn(None)?,
        r => r?,
    };
    // SAFETY: CreateProcessW returned both handles for us to close.
    unsafe {
        drop(OwnedHandle::from_raw_handle(process.hThread));
        Ok((OwnedHandle::from_raw_handle(process.hProcess), process.dwProcessId))
    }
}

/// Whether the process ended within `timeout_ms`.
fn has_exited(process: &OwnedHandle, timeout_ms: u32) -> io::Result<bool> {
    match unsafe { WaitForSingleObject(process.as_raw_handle(), timeout_ms) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(last_error("WaitForSingleObject")),
    }
}

fn lock(session: &Mutex<Session>) -> MutexGuard<'_, Session> {
    session.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The supervisor thread, see the module docs.
fn supervise(process: &OwnedHandle, dropped: &OwnedHandle, session: &Mutex<Session>) {
    let handles = [process.as_raw_handle(), dropped.as_raw_handle()];
    let woken_by = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
    // Out of the mutex before anything that can take long, or `resize` would wait for it.
    let console = lock(session).console.take();
    if woken_by == WAIT_OBJECT_0 {
        if let Some(c) = console {
            c.close();
        }
        return;
    }
    // Closes in the background: a reader that is still open but has stopped reading can hold
    // that up, and must not keep the program from being terminated.
    drop(console);
    let grace = if wine::is_wine() { 0 } else { GRACE_MS };
    if !has_exited(process, grace).unwrap_or(false) {
        unsafe { TerminateProcess(process.as_raw_handle(), 1) };
    }
}

impl Pty {
    /// Spawn `cmd` attached to a new pseudoconsole of the given size.
    pub fn spawn(cmd: &Command, cols: u16, rows: u16) -> io::Result<Self> {
        let parent = std::env::vars_os().map(|(k, v)| (k.encode_wide().collect(), v.encode_wide().collect()));
        let env = Env::new(parent, cmd);
        let cwd = start_directory(cmd.cwd.as_deref());
        let (program, mut line) = launch(cmd, &env, cwd.as_deref())?;
        let size = clamp_size(cols, rows);

        let (console_input, input) = pipe(0)?;
        let (output, console_output) = pipe(OUTPUT_BUFFER)?;
        let console = Console::new(size, &console_input, &console_output)?;
        // The console host has its own copies. Ours must go: as long as anyone holds the write
        // end, the reader doesn't get EOF.
        drop((console_input, console_output));

        let (process, pid) = create_process(&program, &mut line, &env.block(), cwd.as_deref(), &console)?;
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            let e = last_error("CreateEventW");
            unsafe { TerminateProcess(process.as_raw_handle(), 1) };
            return Err(e);
        }
        let pty = Pty {
            input,
            output,
            process: Arc::new(process),
            pid,
            session: Arc::new(Mutex::new(Session { console: Some(console), size })),
            // SAFETY: a new handle, checked above.
            dropped: Arc::new(unsafe { OwnedHandle::from_raw_handle(event) }),
        };
        let (process, dropped, session) = (pty.process.clone(), pty.dropped.clone(), pty.session.clone());
        if let Err(e) = background("pty-supervisor", move || supervise(&process, &dropped, &session)) {
            // Nobody else will end it. The console closes with `pty`.
            unsafe { TerminateProcess(pty.process.as_raw_handle(), 1) };
            return Err(e);
        }
        Ok(pty)
    }

    /// Change the size of the terminal (at least 1×1, at most 32767 each way). The pixel size
    /// has no meaning on Windows. Fine to call after the program has exited.
    pub fn resize(&self, cols: u16, rows: u16, _px_w: u16, _px_h: u16) -> io::Result<()> {
        let size = clamp_size(cols, rows);
        let mut session = lock(&self.session);
        // Older versions repaint everything on a resize, even to the same size.
        if session.size == size {
            return Ok(());
        }
        if let Some(console) = &session.console
            && let Err(e) = console.resize(size)
            && !wine::is_wine()
        {
            return Err(e);
        }
        session.size = size;
        Ok(())
    }

    /// Current (cols, rows).
    pub fn size(&self) -> io::Result<(u16, u16)> {
        Ok(lock(&self.session).size)
    }

    /// Independent handles for reading (blocking, own thread) and writing.
    pub fn reader(&self) -> io::Result<PtyReader> {
        Ok(PtyReader(self.output.try_clone()?))
    }
    pub fn writer(&self) -> io::Result<PtyWriter> {
        Ok(PtyWriter(self.input.try_clone()?))
    }

    /// The program's process id. It can't be reused while this struct exists.
    pub fn process_id(&self) -> u32 {
        self.pid
    }

    /// Windows has no foreground process group: always `None`.
    pub fn foreground_group(&self) -> Option<u32> {
        None
    }

    /// Wait for the child to exit and return its exit code. An exception code, such as
    /// 0xC000013A for Ctrl+C, comes out negative.
    pub fn wait(&mut self) -> io::Result<i32> {
        self.exit_code(INFINITE).map(|code| code.unwrap_or(-1))
    }

    /// Non-blocking [`Pty::wait`].
    pub fn try_wait(&mut self) -> io::Result<Option<i32>> {
        self.exit_code(0)
    }

    fn exit_code(&self, timeout_ms: u32) -> io::Result<Option<i32>> {
        if !has_exited(&self.process, timeout_ms)? {
            return Ok(None);
        }
        let mut code = 0;
        if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
            return Err(last_error("GetExitCodeProcess"));
        }
        Ok(Some(code as i32))
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        unsafe { SetEvent(self.dropped.as_raw_handle()) };
    }
}

impl PtyReader {
    /// Whether a read would return at once, be it with data or with the end of the output.
    pub(crate) fn ready(&self) -> bool {
        let mut waiting = 0;
        let h = self.0.as_raw_handle();
        // It fails when the pipe has ended and is empty, and then so does a read.
        unsafe { PeekNamedPipe(h, null_mut(), 0, null_mut(), &mut waiting, null_mut()) == 0 || waiting > 0 }
    }

    /// Read when [`PtyReader::ready`] has said that it won't block.
    pub(crate) fn read_ready(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read(buf)
    }
}

impl Read for PtyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        loop {
            let mut read = 0;
            if unsafe { ReadFile(self.0.as_raw_handle(), buf.as_mut_ptr(), len, &mut read, null_mut()) } == 0 {
                let e = io::Error::last_os_error();
                return if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) { Ok(0) } else { Err(e) };
            }
            // Somebody writing zero bytes also completes a read. That isn't the end.
            if read > 0 {
                return Ok(read as usize);
            }
        }
    }
}

impl Write for PtyWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0); // would wake the other side for nothing
        }
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let mut written = 0;
        if unsafe { WriteFile(self.0.as_raw_handle(), buf.as_ptr(), len, &mut written, null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(written as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_clamped_to_what_conpty_accepts() {
        assert_eq!(clamp_size(0, 0), (1, 1));
        assert_eq!(clamp_size(80, 24), (80, 24));
        assert_eq!(clamp_size(u16::MAX, 32768), (32767, 32767));
    }

    #[test]
    fn start_directories() {
        let temp = std::env::temp_dir();
        assert_eq!(start_directory(None), None);
        assert_eq!(start_directory(Some(&temp.join("no-such-directory"))), None);
        assert_eq!(start_directory(Some(Path::new("nul\0byte"))), None);
        let plain = start_directory(Some(&temp)).unwrap();
        assert!(plain.is_absolute());
        let verbatim = PathBuf::from(format!(r"\\?\{}", plain.display()));
        assert_eq!(start_directory(Some(&verbatim)), Some(plain));
        // A file is not a directory.
        assert_eq!(start_directory(std::env::current_exe().ok().as_deref()), None);
    }

    #[test]
    fn the_default_shell_exists() {
        let shell = default_shell();
        assert!(Path::new(&shell).is_absolute() && is_file(&shell), "{shell}");
    }

    #[test]
    fn a_pipe_ends_when_its_writer_is_gone() {
        let (read, write) = pipe(0).unwrap();
        let (mut reader, mut writer) = (PtyReader(read), PtyWriter(write));
        assert!(!reader.ready());
        writer.write_all(b"last words").unwrap();
        // A zero-byte write must not be mistaken for the end.
        let mut n = 0;
        unsafe { WriteFile(writer.0.as_raw_handle(), [0u8].as_ptr(), 0, &mut n, null_mut()) };
        writer.write_all(b"!").unwrap();
        drop(writer);
        let (mut all, mut buf, mut eof) = (Vec::new(), [0; 4], false);
        while !eof {
            let len;
            (len, eof) = reader.read_batch(&mut buf).unwrap();
            all.extend_from_slice(&buf[..len]);
        }
        assert_eq!(all, b"last words!");
        assert_eq!(reader.read_batch(&mut buf).unwrap(), (0, true));
    }

    #[test]
    fn writing_to_a_closed_pipe_is_an_error() {
        let (read, write) = pipe(0).unwrap();
        drop(read);
        let e = PtyWriter(write).write(b"x").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
    }
}
