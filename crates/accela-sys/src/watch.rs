//! Be told when a file changes, at no cost while it doesn't.
//!
//! What is watched is directories: editors replace files instead of writing to them, and a
//! file that doesn't exist yet can't be watched itself. For a symlink, the directories of
//! the link and of what it points at; for a directory that doesn't exist, the closest one
//! above it that does. The set is worked out again after every change, on a thread that
//! otherwise sits in a blocking system call.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Saving a file is several events (create, write, rename…): the callback runs once they
/// have been quiet for this long…
const QUIET: Duration = Duration::from_millis(50);
/// …or have been going on for this long without a pause.
const MAX_DELAY: Duration = Duration::from_millis(500);

/// Watches until dropped. Dropping never blocks: a callback that is already running may
/// still be finishing on its thread, but no other one starts.
pub struct Watcher {
    _stop: sys::Stop,
}

/// Call `on_change` (on a thread of its own) after `path` is modified, created, replaced
/// or deleted, once per burst of changes. Nothing is created, not even missing parent
/// directories. An occasional call without a change is possible. Changes the system itself
/// doesn't report are missed: those made to a network file system from another machine
/// and, on Windows, renaming the directory the file is in.
pub fn watch_file(path: &Path, on_change: impl Fn() + Send + 'static) -> io::Result<Watcher> {
    let path = std::path::absolute(path)?;
    let (stop, stopped) = sys::stop()?;
    // Armed before returning, so that whatever the caller does next is noticed.
    let mut armed = arm(&path)?;
    let mut seen = Identity::of(&path);
    std::thread::Builder::new().name("accela-watch".into()).spawn(move || {
        loop {
            let mut hit = match armed.wait(&stopped, None) {
                Wake::Stop => return,
                Wake::Timeout | Wake::Event(Hit::Nothing) => continue,
                Wake::Event(hit) => hit,
            };
            let started = Instant::now();
            while started.elapsed() < MAX_DELAY {
                match armed.wait(&stopped, Some(QUIET)) {
                    Wake::Stop => return,
                    Wake::Timeout => break,
                    Wake::Event(more) => hit = hit.max(more),
                }
            }
            // The directories to watch may be others now. Look at the file only after
            // watching them: a change from here on is a new event.
            if hit >= Hit::Path
                && let Ok(new) = arm(&path)
            {
                armed = new;
            }
            let now = Identity::of(&path);
            let changed = hit == Hit::File || now != seen;
            seen = now;
            if changed && !stopped.is_set() {
                on_change();
            }
        }
    })?;
    Ok(Watcher { _stop: stop })
}

enum Wake {
    Stop,
    Timeout,
    Event(Hit),
}

/// How much an event has to do with the watched file, least first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Hit {
    /// Another file in the same directory.
    Nothing,
    /// Might be the file under its other, short name: compare.
    #[cfg(windows)]
    Unclear,
    /// Something on the way to the file: a link, a missing directory, the directory itself.
    Path,
    File,
}

/// Enough to tell that a file was changed or replaced while a directory above it was moved
/// or a link redirected.
#[derive(PartialEq)]
struct Identity(Option<(SystemTime, Option<SystemTime>, u64, u64)>);

impl Identity {
    fn of(path: &Path) -> Self {
        Self(fs::metadata(path).ok().map(|m| {
            #[cfg(unix)]
            let inode = std::os::unix::fs::MetadataExt::ino(&m);
            #[cfg(windows)]
            let inode = 0;
            (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.created().ok(), m.len(), inode)
        }))
    }
}

/// Start watching every directory that matters for `path`.
fn arm(path: &Path) -> io::Result<sys::Armed> {
    let mut armed = sys::Armed::new()?;
    let mut path = path.to_owned();
    // One step per symlink; the limit is there for links that point at each other.
    for _ in 0..16 {
        let link = crate::paths::link_target(&path);
        let mut hit = if link.is_ok() { Hit::Path } else { Hit::File };
        let mut at = path.as_path();
        // The first directory that exists, looking upwards.
        loop {
            let (Some(dir), Some(name)) = (at.parent(), at.file_name()) else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{}: not a file", path.display())));
            };
            match armed.add(dir, name.to_owned(), hit) {
                Ok(()) => break,
                Err(e) if is_missing(&e) && dir.parent().is_some() => (at, hit) = (dir, Hit::Path),
                Err(e) => return Err(e),
            }
        }
        match link {
            Ok(to) => path = normalize(&to),
            Err(_) => break,
        }
    }
    Ok(armed)
}

fn is_missing(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    // On Windows, a directory that is being deleted refuses access until it is gone.
    matches!(e.kind(), NotFound | NotADirectory) || (cfg!(windows) && e.kind() == PermissionDenied)
}

/// `/a/link/../x` as the system would follow it, as far as the directories exist.
fn normalize(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => fs::canonicalize(dir).map_or_else(|_| path.to_owned(), |d| d.join(name)),
        _ => path.to_owned(),
    }
}

/// The entries of one watched directory that matter.
type Names = Vec<(OsString, Hit)>;

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::{CString, OsStr};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::sync::Arc;

    /// Sets an eventfd when dropped.
    pub struct Stop(Arc<OwnedFd>);
    pub struct Stopped(Arc<OwnedFd>);

    fn owned(fd: libc::c_int) -> io::Result<OwnedFd> {
        if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { OwnedFd::from_raw_fd(fd) }) }
    }

    pub fn stop() -> io::Result<(Stop, Stopped)> {
        let fd = Arc::new(owned(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) })?);
        Ok((Stop(fd.clone()), Stopped(fd)))
    }

    impl Drop for Stop {
        fn drop(&mut self) {
            let one = 1u64;
            unsafe { libc::write(self.0.as_raw_fd(), (&raw const one).cast(), 8) };
        }
    }

    impl Stopped {
        pub fn is_set(&self) -> bool {
            let mut fd = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut fd, 1, 0) > 0 }
        }
    }

    pub struct Armed {
        inotify: OwnedFd,
        dirs: HashMap<i32, Names>,
    }

    impl Armed {
        pub fn new() -> io::Result<Self> {
            let inotify = owned(unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) })?;
            Ok(Self { inotify, dirs: HashMap::new() })
        }

        pub fn add(&mut self, dir: &Path, name: OsString, hit: Hit) -> io::Result<()> {
            let path = CString::new(dir.as_os_str().as_bytes())?;
            let mask = libc::IN_MODIFY
                | libc::IN_CLOSE_WRITE
                | libc::IN_CREATE
                | libc::IN_DELETE
                | libc::IN_MOVED_FROM
                | libc::IN_MOVED_TO
                | libc::IN_DELETE_SELF
                | libc::IN_MOVE_SELF
                | libc::IN_ONLYDIR;
            let wd = unsafe { libc::inotify_add_watch(self.inotify.as_raw_fd(), path.as_ptr(), mask) };
            if wd < 0 {
                return Err(io::Error::last_os_error());
            }
            self.dirs.entry(wd).or_default().push((name, hit));
            Ok(())
        }

        pub fn wait(&mut self, stop: &Stopped, timeout: Option<Duration>) -> Wake {
            let poll = |fd: &OwnedFd| libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let mut fds = [poll(&stop.0), poll(&self.inotify)];
            let timeout = timeout.map_or(-1, |t| t.as_millis() as libc::c_int);
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
            match ready {
                0 => Wake::Timeout,
                1.. if fds[0].revents != 0 => Wake::Stop,
                1.. => Wake::Event(self.read()),
                _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => Wake::Event(Hit::Nothing),
                _ => Wake::Stop,
            }
        }

        fn read(&self) -> Hit {
            const HEADER: usize = size_of::<libc::inotify_event>();
            let mut buf = [0u8; 4096];
            let mut hit = Hit::Nothing;
            loop {
                let n = unsafe { libc::read(self.inotify.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    return hit;
                }
                let mut data = &buf[..n as usize];
                while data.len() >= HEADER {
                    let e = unsafe { std::ptr::read_unaligned(data.as_ptr().cast::<libc::inotify_event>()) };
                    let end = (HEADER + e.len as usize).min(data.len());
                    let name = data[HEADER..end].split(|&b| b == 0).next().unwrap_or_default();
                    hit = hit.max(self.classify(&e, OsStr::from_bytes(name)));
                    data = &data[end..];
                }
            }
        }

        fn classify(&self, e: &libc::inotify_event, name: &OsStr) -> Hit {
            if e.mask & libc::IN_Q_OVERFLOW != 0 {
                return Hit::Path; // events were lost: see for ourselves
            }
            if e.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_UNMOUNT | libc::IN_IGNORED) != 0 {
                return Hit::Path;
            }
            let names = self.dirs.get(&e.wd).into_iter().flatten();
            names.filter(|(n, _)| n == name).map(|(_, hit)| *hit).max().unwrap_or(Hit::Nothing)
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::{
        ERROR_IO_PENDING, HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_CREATION, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
        FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING, ReadDirectoryChangesW,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
    };

    /// Sets an event when dropped.
    pub struct Stop(Arc<OwnedHandle>);
    pub struct Stopped(Arc<OwnedHandle>);

    fn event() -> io::Result<OwnedHandle> {
        let h = unsafe { CreateEventW(null(), 1, 0, null()) };
        if h.is_null() { Err(io::Error::last_os_error()) } else { Ok(unsafe { OwnedHandle::from_raw_handle(h) }) }
    }

    pub fn stop() -> io::Result<(Stop, Stopped)> {
        let e = Arc::new(event()?);
        Ok((Stop(e.clone()), Stopped(e)))
    }

    impl Drop for Stop {
        fn drop(&mut self) {
            unsafe { SetEvent(self.0.as_raw_handle()) };
        }
    }

    impl Stopped {
        pub fn is_set(&self) -> bool {
            unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_OBJECT_0 }
        }
    }

    /// One directory being read. The kernel writes to `buf` and `overlapped` whenever it
    /// wants, so they live on the heap and are only freed after the read is cancelled.
    struct Dir {
        path: PathBuf,
        names: Names,
        handle: OwnedHandle,
        event: OwnedHandle,
        overlapped: Box<OVERLAPPED>,
        buf: Box<[u32; 2048]>,
        reading: bool,
    }

    // SAFETY: the raw pointers in OVERLAPPED are only used by the kernel.
    unsafe impl Send for Dir {}

    impl Dir {
        fn open(path: &Path) -> io::Result<Self> {
            let handle = unsafe {
                CreateFileW(
                    crate::paths::wide(path).as_ptr(),
                    FILE_LIST_DIRECTORY,
                    // Don't get in the way of anyone, not even of deleting the directory.
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                    null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let mut dir = Self {
                path: path.to_owned(),
                names: Vec::new(),
                handle: unsafe { OwnedHandle::from_raw_handle(handle) },
                event: event()?,
                overlapped: Box::new(unsafe { std::mem::zeroed() }),
                buf: Box::new([0; 2048]),
                reading: false,
            };
            dir.read()?;
            Ok(dir)
        }

        /// Ask for the next batch of changes. The kernel collects them from the first call
        /// on, so none is missed between one batch and the next.
        fn read(&mut self) -> io::Result<()> {
            *self.overlapped = unsafe { std::mem::zeroed() };
            self.overlapped.hEvent = self.event.as_raw_handle();
            let ok = unsafe {
                ReadDirectoryChangesW(
                    self.handle.as_raw_handle(),
                    self.buf.as_mut_ptr().cast(),
                    size_of_val(&*self.buf) as u32,
                    0,
                    FILE_NOTIFY_CHANGE_FILE_NAME
                        | FILE_NOTIFY_CHANGE_DIR_NAME
                        | FILE_NOTIFY_CHANGE_LAST_WRITE
                        | FILE_NOTIFY_CHANGE_SIZE
                        | FILE_NOTIFY_CHANGE_CREATION,
                    null_mut(),
                    &mut *self.overlapped,
                    None,
                )
            };
            let e = io::Error::last_os_error();
            if ok == 0 && e.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(e);
            }
            self.reading = true;
            Ok(())
        }

        /// The outcome of a finished read, and start the next.
        fn finish(&mut self) -> Hit {
            let mut n = 0;
            let ok = unsafe { GetOverlappedResult(self.handle.as_raw_handle(), &*self.overlapped, &mut n, 1) };
            self.reading = false;
            if ok == 0 {
                return Hit::Path; // the directory is gone
            }
            let hit = match n as usize {
                0 => Hit::Path, // more changes than fit in the buffer: see for ourselves
                n => self.classify(n),
            };
            if self.read().is_ok() { hit } else { hit.max(Hit::Path) }
        }

        /// A FILE_NOTIFY_INFORMATION is the offset of the next one (0 in the last), the
        /// action, the name's length in bytes, and the name in UTF-16.
        fn classify(&self, len: usize) -> Hit {
            let (_, bytes, _) = unsafe { self.buf.align_to::<u8>() };
            let mut rest = &bytes[..len.min(bytes.len())];
            let mut hit = Hit::Nothing;
            while let Some((header, name)) = rest.split_at_checked(12) {
                let word = |i: usize| u32::from_le_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]);
                let name = &name[..name.len().min(word(8) as usize)];
                let name: Vec<u16> = name.as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
                hit = hit.max(self.matches(&OsString::from_wide(&name)));
                match rest.get(word(0) as usize..) {
                    Some(next) if word(0) != 0 => rest = next,
                    _ => break,
                }
            }
            hit
        }

        fn matches(&self, name: &OsString) -> Hit {
            let name = name.to_string_lossy().to_lowercase();
            let ours = self.names.iter().filter(|(n, _)| n.to_string_lossy().to_lowercase() == name);
            // PROGRA~1: which of the two names is reported is not specified.
            let other = if name.contains('~') { Hit::Unclear } else { Hit::Nothing };
            ours.map(|(_, hit)| *hit).max().unwrap_or(other)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            if self.reading {
                let mut n = 0;
                unsafe {
                    CancelIoEx(self.handle.as_raw_handle(), &*self.overlapped);
                    GetOverlappedResult(self.handle.as_raw_handle(), &*self.overlapped, &mut n, 1);
                }
            }
        }
    }

    pub struct Armed {
        dirs: Vec<Dir>,
    }

    impl Armed {
        pub fn new() -> io::Result<Self> {
            Ok(Self { dirs: Vec::new() })
        }

        pub fn add(&mut self, dir: &Path, name: OsString, hit: Hit) -> io::Result<()> {
            let at = match self.dirs.iter().position(|d| d.path == dir) {
                Some(i) => i,
                None => {
                    self.dirs.push(Dir::open(dir)?);
                    self.dirs.len() - 1
                }
            };
            self.dirs[at].names.push((name, hit));
            Ok(())
        }

        pub fn wait(&mut self, stop: &Stopped, timeout: Option<Duration>) -> Wake {
            let mut handles: Vec<HANDLE> = vec![stop.0.as_raw_handle()];
            handles.extend(self.dirs.iter().map(|d| d.event.as_raw_handle()));
            let ms = timeout.map_or(INFINITE, |t| t.as_millis() as u32);
            let r = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, ms) };
            match r {
                WAIT_OBJECT_0 | WAIT_FAILED => Wake::Stop,
                WAIT_TIMEOUT => Wake::Timeout,
                i => {
                    let i = (i - WAIT_OBJECT_0) as usize - 1;
                    let hit = self.dirs[i].finish();
                    if !self.dirs[i].reading {
                        // It is gone, but not entirely while there is a handle to it.
                        self.dirs.remove(i);
                    }
                    Wake::Event(hit)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_without_a_name_cannot_be_watched() {
        let root = std::env::temp_dir().ancestors().last().unwrap().to_owned();
        let e = watch_file(&root, || {}).err().expect("the root has no parent to watch");
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    }
}
