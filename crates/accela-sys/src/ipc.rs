//! One accela per desktop session: a second `accela` hands its request over to the one
//! already running and exits.
//!
//! Start-up is: [`send`]; if nobody is listening, [`serve`]; if that says somebody is after
//! all (two were started at the same moment), [`send`] again. On any error, just open a
//! window: running twice is better than not running.
//!
//! The endpoint belongs to one user in one display session, and both ends check that the
//! other is the same user: a Unix socket in a private directory, or a named pipe with an
//! ACL. On Windows an accela running as administrator has its own, since whoever can talk
//! to it can run commands. Debug builds have another, and `$ACCELA_INSTANCE` names yet
//! another one.
//!
//! On the wire: a length (u32, little endian) and that many bytes, once in each direction.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// What a second instance was asked to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    /// Command line, without the program name.
    pub args: Vec<String>,
    /// Directory it was started from, which relative paths in `args` refer to.
    pub cwd: Option<String>,
    /// Variables about the desktop, such as the token that lets the running instance take
    /// the focus. Only the names in [`FORWARDED_ENV`] ever arrive.
    pub env: Vec<(String, String)>,
}

pub const FORWARDED_ENV: [&str; 4] = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID", "WAYLAND_DISPLAY", "DISPLAY"];

impl Message {
    /// `args` with the directory and environment of this process.
    pub fn new(args: Vec<String>) -> Self {
        let cwd = std::env::current_dir().ok().and_then(|d| d.into_os_string().into_string().ok());
        let env = FORWARDED_ENV.iter().filter_map(|k| Some((k.to_string(), std::env::var(k).ok()?))).collect();
        Self { args, cwd, env }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Ok,
    /// The running instance won't do it, and why.
    Refused(String),
}

const MAX_MESSAGE: usize = 256 << 10;
const MAX_REPLY: usize = 4 << 10;
const MAX_STRINGS: usize = 4096;
const VERSION: u8 = 1;
/// How long a new instance waits for the running one, everything included.
const SEND_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a client may take to send its request, or to read the answer.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(1);
/// Clients served at the same time; more are turned away.
const MAX_CLIENTS: usize = 16;

/// Whether this process runs as administrator while the user's others don't. Such an accela is
/// an instance of its own and must keep its state apart, too. (On Unix that's another user.)
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    return sys::is_elevated();
    #[cfg(not(windows))]
    false
}

/// Hand `msg` to the running instance. `Ok(None)` if there isn't one; an error if there is
/// but it doesn't answer within about a second, or is somebody else's.
pub fn send(msg: &Message) -> io::Result<Option<Reply>> {
    send_to(&sys::Endpoint::current()?, msg, Instant::now() + SEND_TIMEOUT)
}

fn send_to(endpoint: &sys::Endpoint, msg: &Message, deadline: Instant) -> io::Result<Option<Reply>> {
    let request = encode(msg)?;
    let Some(mut conn) = sys::connect(endpoint, deadline)? else { return Ok(None) };
    write_frame(&mut conn, &request, deadline)?;
    let reply = read_frame(&mut conn, MAX_REPLY, deadline)?;
    decode_reply(&reply).map(Some).ok_or_else(|| invalid("malformed reply"))
}

/// Receives messages until dropped, which frees the endpoint (on Windows, as soon as the
/// clients being answered at that moment are done).
pub struct Server {
    shared: Arc<Shared>,
    stop: sys::Stop,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct Shared {
    handler: Mutex<Box<dyn Fn(Message) -> Reply + Send>>,
    clients: AtomicUsize,
    stopped: AtomicBool,
}

/// Become the instance others talk to. `Ok(None)` if another one, alive, already is.
///
/// `handler` runs on a background thread, one message at a time. The sender waits for its
/// answer for less than a second, so it should pass the message on and return: a sender
/// that gave up will have opened its own window. Requests whose sender is already gone
/// when their turn comes are dropped for that reason.
pub fn serve(handler: impl Fn(Message) -> Reply + Send + 'static) -> io::Result<Option<Server>> {
    serve_on(&sys::Endpoint::current()?, handler)
}

fn serve_on(
    endpoint: &sys::Endpoint,
    handler: impl Fn(Message) -> Reply + Send + 'static,
) -> io::Result<Option<Server>> {
    let Some((mut listener, stop)) = sys::Listener::bind(endpoint)? else { return Ok(None) };
    let shared = Arc::new(Shared {
        handler: Mutex::new(Box::new(handler)),
        clients: AtomicUsize::new(0),
        stopped: AtomicBool::new(false),
    });
    let accepting = shared.clone();
    let thread = std::thread::Builder::new().name("accela-ipc".into()).spawn(move || {
        while let Some(conn) = listener.accept() {
            let client = Client::new(accepting.clone());
            if accepting.clients.load(Ordering::Relaxed) <= MAX_CLIENTS {
                // A thread each, so that a slow client only wastes its own time.
                let name = "accela-ipc-client".to_owned();
                let _ = std::thread::Builder::new().name(name).spawn(move || drop(client.serve(conn)));
            }
        }
    })?;
    Ok(Some(Server { shared, stop, thread: Some(thread) }))
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
        self.stop.signal();
        // Never waits on the handler, which runs on the clients' threads: this may well be
        // called from it, or while it waits for this thread.
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Counts itself while it exists, however it ends (the handler may panic).
struct Client(Arc<Shared>);

impl Client {
    fn new(shared: Arc<Shared>) -> Self {
        shared.clients.fetch_add(1, Ordering::Relaxed);
        Self(shared)
    }

    fn serve(self, mut conn: sys::Conn) -> io::Result<()> {
        let request = read_frame(&mut conn, MAX_MESSAGE, Instant::now() + CLIENT_TIMEOUT)?;
        let reply = match request.first() {
            Some(&VERSION) => {
                let msg = decode(&request).ok_or_else(|| invalid("malformed message"))?;
                let handler = self.0.handler.lock().unwrap_or_else(PoisonError::into_inner);
                if self.0.stopped.load(Ordering::Relaxed) || conn.peer_gone() {
                    return Ok(());
                }
                handler(msg)
            }
            // An update was installed while this one was running.
            Some(_) => Reply::Refused("the running accela is another version".into()),
            None => return Err(invalid("empty message")),
        };
        let deadline = Instant::now() + CLIENT_TIMEOUT;
        write_frame(&mut conn, &encode_reply(&reply), deadline)?;
        conn.finish(deadline)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::Relaxed);
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

fn write_frame(conn: &mut sys::Conn, payload: &[u8], deadline: Instant) -> io::Result<()> {
    conn.write_all(&[&(payload.len() as u32).to_le_bytes(), payload].concat(), deadline)
}

fn read_frame(conn: &mut sys::Conn, max: usize, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    conn.read_exact(&mut len, deadline)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > max {
        return Err(invalid("message too long"));
    }
    let mut payload = vec![0; len];
    conn.read_exact(&mut payload, deadline)?;
    Ok(payload)
}

/// A version byte, then lists as a count and strings as a length, both u32. The current
/// directory is a list of zero or one.
fn encode(msg: &Message) -> io::Result<Vec<u8>> {
    let mut out = vec![VERSION];
    let mut list = |items: &[&String]| {
        out.extend_from_slice(&(items.len() as u32).to_le_bytes());
        for s in items {
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        items.len()
    };
    let env: Vec<&String> = msg.env.iter().filter(|(k, _)| forwarded(k)).flat_map(|(k, v)| [k, v]).collect();
    let strings = list(&msg.args.iter().collect::<Vec<_>>()) + list(&msg.cwd.iter().collect::<Vec<_>>()) + list(&env);
    if out.len() > MAX_MESSAGE || strings > MAX_STRINGS {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "command line too long to hand over"));
    }
    Ok(out)
}

fn forwarded(name: &str) -> bool {
    FORWARDED_ENV.contains(&name)
}

fn decode(raw: &[u8]) -> Option<Message> {
    let mut raw = raw.strip_prefix(&[VERSION])?;
    let mut budget = MAX_STRINGS;
    let mut take = |n: usize| {
        let (head, rest) = raw.split_at_checked(n)?;
        raw = rest;
        Some(head)
    };
    let mut list = || {
        let n = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        budget = budget.checked_sub(n)?;
        let mut items = Vec::new();
        for _ in 0..n {
            let len = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
            let s = std::str::from_utf8(take(len)?).ok()?;
            // It would cut an argument short further on, where strings are C strings.
            items.push(Some(s).filter(|s| !s.contains('\0'))?.to_owned());
        }
        Some(items)
    };
    let (args, mut cwd, env) = (list()?, list()?, list()?);
    if !raw.is_empty() || cwd.len() > 1 || env.len() % 2 != 0 {
        return None;
    }
    let mut env = env.into_iter();
    let env = std::iter::from_fn(|| Some((env.next()?, env.next()?))).filter(|(k, _)| forwarded(k)).collect();
    Some(Message { args, cwd: cwd.pop(), env })
}

fn encode_reply(reply: &Reply) -> Vec<u8> {
    match reply {
        Reply::Ok => vec![0],
        Reply::Refused(why) => {
            let end = why.floor_char_boundary(MAX_REPLY - 1);
            [&[1], &why.as_bytes()[..end]].concat()
        }
    }
}

fn decode_reply(raw: &[u8]) -> Option<Reply> {
    match raw {
        [0] => Some(Reply::Ok),
        [1, why @ ..] => Some(Reply::Refused(std::str::from_utf8(why).ok()?.to_owned())),
        _ => None,
    }
}

/// `$ACCELA_INSTANCE`, which may be anything, as something to put in a file name.
fn instance() -> Option<String> {
    std::env::var_os("ACCELA_INSTANCE").filter(|v| !v.is_empty()).map(|v| hash(v.as_encoded_bytes()))
}

/// FNV-1a: stable between versions and builds, which `DefaultHasher` doesn't promise.
fn hash(data: &[u8]) -> String {
    let h = data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    format!("{h:016x}")
}

const BUILD: &str = if cfg!(debug_assertions) { "-debug" } else { "" };

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use std::fs::{self, File};
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};

    pub struct Endpoint {
        pub dir: PathBuf,
        pub name: String,
    }

    impl Endpoint {
        pub fn current() -> io::Result<Self> {
            let name = instance().map(|i| format!("instance-{i}")).unwrap_or_else(|| {
                let var = |k| std::env::var_os(k).filter(|v| !v.is_empty());
                hash(var("WAYLAND_DISPLAY").or_else(|| var("DISPLAY")).unwrap_or_default().as_bytes())
            });
            // Somebody else's after `su`, for example.
            let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
            let runtime = runtime.filter(|d| d.is_absolute() && fs::metadata(d).is_ok_and(|m| m.uid() == uid()));
            let dir = match runtime {
                Some(d) => d.join("accela"),
                None => PathBuf::from(format!("/tmp/accela-{}", uid())),
            };
            Ok(Self { dir, name: format!("{name}{BUILD}") })
        }

        fn socket(&self) -> PathBuf {
            self.dir.join(format!("{}.sock", self.name))
        }

        fn lock(&self) -> PathBuf {
            self.dir.join(format!("{}.lock", self.name))
        }

        /// Only we may enter the directory: in /tmp, anyone could have made it first.
        fn check_dir(&self) -> io::Result<()> {
            let m = fs::symlink_metadata(&self.dir)?;
            if m.is_dir() && m.uid() == uid() && m.mode() & 0o077 == 0 {
                return Ok(());
            }
            let what = format!("{} is not a private directory of this user", self.dir.display());
            Err(io::Error::new(io::ErrorKind::PermissionDenied, what))
        }
    }

    fn uid() -> u32 {
        unsafe { libc::geteuid() }
    }

    fn cvt(r: libc::c_int) -> io::Result<libc::c_int> {
        if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
    }

    /// Wait for `events` on any of `fds`, forever without a deadline. Returns what
    /// happened on each: all zero after the deadline.
    fn poll<const N: usize>(
        fds: [(BorrowedFd, libc::c_short); N],
        deadline: Option<Instant>,
    ) -> io::Result<[libc::c_short; N]> {
        let mut fds = fds.map(|(fd, events)| libc::pollfd { fd: fd.as_raw_fd(), events, revents: 0 });
        loop {
            // Rounded up, or the last millisecond would be spent spinning.
            let ms = deadline.map_or(-1, |d| remaining(d).as_micros().div_ceil(1000) as libc::c_int);
            match cvt(unsafe { libc::poll(fds.as_mut_ptr(), N as _, ms) }) {
                Ok(_) => return Ok(fds.map(|f| f.revents)),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Whoever holds this lock is the running instance; the kernel lets go of it when the
    /// process ends in any way. That makes a leftover socket recognizable, and replacing
    /// it safe: only the holder touches the socket. The file itself is never removed.
    ///
    /// Of the kinds of lock there are, this one belongs to the open file (not to the
    /// process, which would lose it by closing another copy) and can be asked about
    /// without taking it.
    fn lock_command(file: &File, command: libc::c_int) -> io::Result<libc::flock> {
        let mut l: libc::flock = unsafe { std::mem::zeroed() };
        l.l_type = libc::F_WRLCK as _;
        l.l_whence = libc::SEEK_SET as _;
        cvt(unsafe { libc::fcntl(file.as_raw_fd(), command, &mut l) })?;
        Ok(l)
    }

    fn is_locked(endpoint: &Endpoint) -> bool {
        let file = File::options().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(endpoint.lock());
        let lock = file.and_then(|f| lock_command(&f, libc::F_OFD_GETLK));
        lock.is_ok_and(|l| l.l_type != libc::F_UNLCK as libc::c_short)
    }

    pub fn connect(endpoint: &Endpoint, deadline: Instant) -> io::Result<Option<Conn>> {
        loop {
            match endpoint.check_dir().and_then(|_| connect_once(&endpoint.socket(), deadline)) {
                Ok(stream) => {
                    if peer_uid(&stream)? != uid() {
                        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the socket is another user's"));
                    }
                    return Conn::new(stream).map(Some);
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
                    if !is_locked(endpoint) {
                        return Ok(None);
                    }
                }
                Err(e) => return Err(e),
            }
            // Another instance is between taking the lock and listening: microseconds.
            if remaining(deadline).is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(5).min(remaining(deadline)));
        }
    }

    /// Like `UnixStream::connect`, but doesn't wait forever for a process that is stopped
    /// and has a full queue of connections.
    fn connect_once(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        addr.sun_family = libc::AF_UNIX as _;
        let path = path.as_os_str().as_bytes();
        if path.len() >= addr.sun_path.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "socket path too long"));
        }
        for (to, from) in addr.sun_path.iter_mut().zip(path) {
            *to = *from as libc::c_char;
        }
        let left = remaining(deadline).max(Duration::from_millis(1));
        let timeout = libc::timeval { tv_sec: left.as_secs() as _, tv_usec: left.subsec_micros() as _ };
        unsafe {
            let fd = cvt(libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0))?;
            let stream = UnixStream::from(OwnedFd::from_raw_fd(fd));
            let len = size_of_val(&timeout) as _;
            cvt(libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_SNDTIMEO, (&raw const timeout).cast(), len))?;
            match cvt(libc::connect(fd, (&raw const addr).cast(), size_of_val(&addr) as _)) {
                Ok(_) => Ok(stream),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(io::ErrorKind::TimedOut.into()),
                Err(e) => Err(e),
            }
        }
    }

    fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = size_of_val(&cred) as libc::socklen_t;
        let (fd, ptr) = (stream.as_raw_fd(), (&raw mut cred).cast());
        cvt(unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, ptr, &mut len) })?;
        Ok(cred.uid)
    }

    pub struct Conn(UnixStream);

    impl Conn {
        fn new(stream: UnixStream) -> io::Result<Self> {
            stream.set_nonblocking(true)?;
            Ok(Self(stream))
        }

        fn wait(&self, events: libc::c_short, deadline: Instant) -> io::Result<()> {
            use std::os::fd::AsFd;
            match poll([(self.0.as_fd(), events)], Some(deadline))? {
                [0] => Err(io::ErrorKind::TimedOut.into()),
                _ => Ok(()),
            }
        }

        pub fn read_exact(&mut self, mut buf: &mut [u8], deadline: Instant) -> io::Result<()> {
            while !buf.is_empty() {
                self.wait(libc::POLLIN, deadline)?;
                match self.0.read(buf) {
                    Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                    Ok(n) => buf = &mut buf[n..],
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }

        pub fn write_all(&mut self, mut buf: &[u8], deadline: Instant) -> io::Result<()> {
            while !buf.is_empty() {
                self.wait(libc::POLLOUT, deadline)?;
                match self.0.write(buf) {
                    Ok(n) => buf = &buf[n..],
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }

        pub fn peer_gone(&self) -> bool {
            use std::os::fd::AsFd;
            let gone = libc::POLLHUP | libc::POLLRDHUP | libc::POLLERR;
            poll([(self.0.as_fd(), libc::POLLRDHUP)], Some(Instant::now())).is_ok_and(|[r]| r & gone != 0)
        }

        /// What was written can still be read after closing.
        pub fn finish(self, _: Instant) -> io::Result<()> {
            Ok(())
        }
    }

    pub struct Stop(Arc<OwnedFd>);

    impl Stop {
        pub fn signal(&self) {
            let one = 1u64;
            unsafe { libc::write(self.0.as_raw_fd(), (&raw const one).cast(), 8) };
        }
    }

    pub struct Listener {
        socket: UnixListener,
        path: PathBuf,
        stop: Arc<OwnedFd>,
        _lock: File,
    }

    impl Listener {
        pub fn bind(endpoint: &Endpoint) -> io::Result<Option<(Self, Stop)>> {
            match fs::DirBuilder::new().mode(0o700).create(&endpoint.dir) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => endpoint.check_dir()?,
            }
            let mut open = File::options();
            open.read(true).write(true).create(true).truncate(false).mode(0o600).custom_flags(libc::O_NOFOLLOW);
            let lock = open.open(endpoint.lock())?;
            match lock_command(&lock, libc::F_OFD_SETLK) {
                Err(e) if matches!(e.raw_os_error(), Some(libc::EAGAIN | libc::EACCES)) => return Ok(None),
                r => r?,
            };
            let path = endpoint.socket();
            match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            let socket = UnixListener::bind(&path)?;
            socket.set_nonblocking(true)?;
            // The runtime directory may be cleaned of files not used for hours: the sticky
            // bit is how its spec says to opt out.
            for p in [&path, &endpoint.lock()] {
                fs::set_permissions(p, fs::Permissions::from_mode(0o1600))?;
            }
            let stop = unsafe { cvt(libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK))? };
            let stop = Arc::new(unsafe { OwnedFd::from_raw_fd(stop) });
            Ok(Some((Self { socket, path, stop: stop.clone(), _lock: lock }, Stop(stop))))
        }

        /// Block until a client of this user connects. `None` means stop.
        pub fn accept(&mut self) -> Option<Conn> {
            use std::os::fd::AsFd;
            loop {
                let fds = [(self.stop.as_fd(), libc::POLLIN), (self.socket.as_fd(), libc::POLLIN)];
                let [stop, _] = poll(fds, None).ok()?;
                if stop != 0 {
                    return None;
                }
                match self.socket.accept() {
                    Ok((stream, _)) if peer_uid(&stream).is_ok_and(|u| u == uid()) => {
                        if let Ok(conn) = Conn::new(stream) {
                            return Some(conn);
                        }
                    }
                    Ok(_) => {}
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                    // Out of file descriptors, most likely. The client is still in the
                    // queue, so trying again at once would spin.
                    Err(_) => {
                        let retry = Instant::now() + Duration::from_millis(500);
                        poll([(self.stop.as_fd(), libc::POLLIN)], Some(retry)).ok()?;
                    }
                }
            }
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            // Before the lock goes, or it could be the next instance's.
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use crate::paths::wide;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
        ERROR_PATH_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_SEM_TIMEOUT, GENERIC_READ, GENERIC_WRITE,
        GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_KERNEL_OBJECT,
    };
    use windows_sys::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        TOKEN_USER, TokenIntegrityLevel, TokenSessionId, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, PeekNamedPipe, WaitNamedPipeW,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, SetEvent, WaitForMultipleObjects,
        WaitForSingleObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

    pub struct Endpoint {
        pub name: String,
        /// The current user, as a SID string.
        pub user: String,
        /// Security descriptor of the pipe: see [`Endpoint::named`].
        pub sddl: String,
    }

    impl Endpoint {
        pub fn current() -> io::Result<Self> {
            Self::named(&instance().map(|i| format!("-{i}")).unwrap_or_default())
        }

        pub fn named(instance: &str) -> io::Result<Self> {
            let token = own_token()?;
            let user = token_info(&token, TokenUser)?;
            let user = unsafe { sid_string((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid)? };
            let session = token_info(&token, TokenSessionId)?[0] as u32;
            let level = integrity(&token)?;
            let admin = if level >= HIGH { "-admin" } else { "" };
            Ok(Self {
                name: format!(r"\\.\pipe\accela-{user}-{session}{admin}{BUILD}{instance}"),
                // Owned by the user (elevated programs create things for the Administrators
                // by default) and accessible to nobody else, nor to processes of the same
                // user that run with less privilege than this one.
                sddl: format!("O:{user}D:P(A;;GA;;;{user})S:(ML;;NWNR;;;S-1-16-{level})"),
                user,
            })
        }
    }

    const HIGH: u32 = 0x3000;

    fn own_token() -> io::Result<OwnedHandle> {
        let mut h = null_mut();
        check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h) })?;
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }

    fn integrity(token: &OwnedHandle) -> io::Result<u32> {
        let label = token_info(token, TokenIntegrityLevel)?;
        Ok(unsafe {
            let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
            *GetSidSubAuthority(sid, (*GetSidSubAuthorityCount(sid) as u32).saturating_sub(1))
        })
    }

    pub fn is_elevated() -> bool {
        own_token().and_then(|t| integrity(&t)).is_ok_and(|level| level >= HIGH)
    }

    fn check(ok: i32) -> io::Result<()> {
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    fn code(e: &io::Error) -> u32 {
        e.raw_os_error().unwrap_or_default() as u32
    }

    /// There is no pipe with that name, or not any more.
    fn gone(e: &io::Error) -> bool {
        matches!(code(e), ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
    }

    /// In u64s, so that it is aligned for any of the structures.
    fn token_info(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<u64>> {
        let mut buf = vec![0u64; 64];
        let len = (buf.len() * 8) as u32;
        check(unsafe { GetTokenInformation(token.as_raw_handle(), class, buf.as_mut_ptr().cast(), len, &mut 0) })?;
        Ok(buf)
    }

    unsafe fn sid_string(sid: PSID) -> io::Result<String> {
        unsafe {
            let mut text = null_mut();
            check(ConvertSidToStringSidW(sid, &mut text))?;
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(s)
        }
    }

    fn event() -> io::Result<OwnedHandle> {
        let h = unsafe { CreateEventW(null(), 1, 0, null()) };
        if h.is_null() { Err(io::Error::last_os_error()) } else { Ok(unsafe { OwnedHandle::from_raw_handle(h) }) }
    }

    fn millis(deadline: Instant) -> u32 {
        remaining(deadline).as_micros().div_ceil(1000) as u32
    }

    pub fn connect(endpoint: &Endpoint, deadline: Instant) -> io::Result<Option<Conn>> {
        let name = wide(&endpoint.name);
        let pipe = loop {
            let h = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    // Whoever is at the other end may learn who we are, not act as us.
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            };
            if h != INVALID_HANDLE_VALUE {
                break unsafe { OwnedHandle::from_raw_handle(h) };
            }
            match io::Error::last_os_error() {
                e if gone(&e) => return Ok(None),
                e if code(&e) != ERROR_PIPE_BUSY => return Err(e),
                _ if remaining(deadline).is_zero() => return Err(io::ErrorKind::TimedOut.into()),
                _ => {}
            }
            if unsafe { WaitNamedPipeW(name.as_ptr(), millis(deadline).max(1)) } == 0 {
                match io::Error::last_os_error() {
                    e if gone(&e) => return Ok(None),
                    e if code(&e) == ERROR_SEM_TIMEOUT => return Err(io::ErrorKind::TimedOut.into()),
                    e => return Err(e),
                }
            }
        };
        // Any user can create a pipe with any name, but not make it belong to another.
        if owner(&pipe)? != endpoint.user {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the pipe is another user's"));
        }
        // We were just started by the user, so we may take the focus: pass that on, or the
        // window that handles this would only flash in the taskbar.
        let mut pid = 0;
        unsafe {
            if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) != 0 {
                AllowSetForegroundWindow(pid);
            }
        }
        Conn::new(pipe).map(Some)
    }

    fn owner(pipe: &OwnedHandle) -> io::Result<String> {
        let (mut sid, mut sd): (PSID, PSECURITY_DESCRIPTOR) = (null_mut(), null_mut());
        unsafe {
            let (handle, none) = (pipe.as_raw_handle(), null_mut());
            let what = OWNER_SECURITY_INFORMATION;
            let r = GetSecurityInfo(handle, SE_KERNEL_OBJECT, what, &mut sid, none, null_mut(), null_mut(), &mut sd);
            if r != 0 {
                return Err(io::Error::from_raw_os_error(r as i32));
            }
            let s = if sid.is_null() { Err(invalid("pipe without an owner")) } else { sid_string(sid) };
            LocalFree(sd);
            s
        }
    }

    pub struct Conn {
        pipe: OwnedHandle,
        event: OwnedHandle,
    }

    impl Conn {
        fn new(pipe: OwnedHandle) -> io::Result<Self> {
            Ok(Self { pipe, event: event()? })
        }

        /// Run one overlapped operation to its end, or cancel it at the deadline. Either
        /// way the kernel is done with the buffers on return.
        fn run(&self, deadline: Instant, start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32) -> io::Result<usize> {
            let (pipe, event) = (self.pipe.as_raw_handle(), self.event.as_raw_handle());
            let mut n = 0;
            unsafe {
                let mut overlapped: OVERLAPPED = std::mem::zeroed();
                overlapped.hEvent = event;
                if start(pipe, &mut overlapped) == 0 {
                    let e = io::Error::last_os_error();
                    if code(&e) != ERROR_IO_PENDING {
                        return Err(e);
                    }
                    if WaitForSingleObject(event, millis(deadline)) != WAIT_OBJECT_0 {
                        CancelIoEx(pipe, &overlapped);
                    }
                }
                match check(GetOverlappedResult(pipe, &overlapped, &mut n, 1)) {
                    Ok(()) => Ok(n as usize),
                    Err(e) if code(&e) == ERROR_OPERATION_ABORTED => Err(io::ErrorKind::TimedOut.into()),
                    Err(e) => Err(e),
                }
            }
        }

        fn read(&self, buf: &mut [u8], deadline: Instant) -> io::Result<usize> {
            let (ptr, len) = (buf.as_mut_ptr(), buf.len() as u32);
            self.run(deadline, |pipe, o| unsafe { ReadFile(pipe, ptr, len, null_mut(), o) })
        }

        pub fn read_exact(&mut self, mut buf: &mut [u8], deadline: Instant) -> io::Result<()> {
            while !buf.is_empty() {
                match self.read(buf, deadline)? {
                    // An empty write by the client, not the end: that is an error.
                    0 if remaining(deadline).is_zero() => return Err(io::ErrorKind::TimedOut.into()),
                    n => buf = &mut buf[n..],
                }
            }
            Ok(())
        }

        pub fn write_all(&mut self, mut buf: &[u8], deadline: Instant) -> io::Result<()> {
            while !buf.is_empty() {
                let (ptr, len) = (buf.as_ptr(), buf.len() as u32);
                let n = self.run(deadline, |pipe, o| unsafe { WriteFile(pipe, ptr, len, null_mut(), o) })?;
                buf = &buf[n..];
            }
            Ok(())
        }

        pub fn peer_gone(&self) -> bool {
            let none = null_mut();
            unsafe { PeekNamedPipe(self.pipe.as_raw_handle(), null_mut(), 0, none, none, none) == 0 }
        }

        /// Give the client the time to read the reply: it closes the pipe when it has.
        pub fn finish(self, deadline: Instant) -> io::Result<()> {
            self.read(&mut [0], deadline).map(drop)
        }
    }

    pub struct Stop(Arc<OwnedHandle>);

    impl Stop {
        pub fn signal(&self) {
            unsafe { SetEvent(self.0.as_raw_handle()) };
        }
    }

    pub struct Listener {
        name: Vec<u16>,
        sddl: Vec<u16>,
        /// The instance of the pipe that waits for the next client. There always is one,
        /// so the name can't be taken by somebody else in between.
        pipe: OwnedHandle,
        connected: OwnedHandle,
        stop: Arc<OwnedHandle>,
    }

    impl Listener {
        pub fn bind(endpoint: &Endpoint) -> io::Result<Option<(Self, Stop)>> {
            let (name, sddl) = (wide(&endpoint.name), wide(&endpoint.sddl));
            // Creating the first instance either works or tells that there is another
            // process; there is nothing stale to clean up, nor time for a race.
            let pipe = match create(&name, &sddl, FILE_FLAG_FIRST_PIPE_INSTANCE) {
                Err(e) if matches!(code(&e), ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY) => return Ok(None),
                r => r?,
            };
            let stop = Arc::new(event()?);
            Ok(Some((Self { name, sddl, pipe, connected: event()?, stop: stop.clone() }, Stop(stop))))
        }

        /// Block until a client connects. `None` means stop.
        pub fn accept(&mut self) -> Option<Conn> {
            loop {
                match self.connect() {
                    Ok(false) => return None,
                    Ok(true) => {}
                    Err(e) => {
                        unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle()) };
                        // The client came and went. Anything else is not expected to get
                        // better by insisting.
                        if code(&e) != ERROR_NO_DATA && self.stopped_within(500) {
                            return None;
                        }
                        continue;
                    }
                }
                let next = loop {
                    match create(&self.name, &self.sddl, 0) {
                        Ok(next) => break next,
                        Err(_) if self.stopped_within(100) => return None,
                        Err(_) => {}
                    }
                };
                if let Ok(conn) = Conn::new(std::mem::replace(&mut self.pipe, next)) {
                    return Some(conn);
                }
            }
        }

        fn stopped_within(&self, ms: u32) -> bool {
            unsafe { WaitForSingleObject(self.stop.as_raw_handle(), ms) == WAIT_OBJECT_0 }
        }

        /// `false` means stop.
        fn connect(&self) -> io::Result<bool> {
            let pipe = self.pipe.as_raw_handle();
            unsafe {
                let mut overlapped: OVERLAPPED = std::mem::zeroed();
                overlapped.hEvent = self.connected.as_raw_handle();
                if ConnectNamedPipe(pipe, &mut overlapped) == 0 {
                    match GetLastError() {
                        ERROR_PIPE_CONNECTED => return Ok(!self.stopped_within(0)),
                        ERROR_IO_PENDING => {}
                        e => return Err(io::Error::from_raw_os_error(e as i32)),
                    }
                }
                let handles = [self.stop.as_raw_handle(), self.connected.as_raw_handle()];
                let stop = WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) != WAIT_OBJECT_0 + 1;
                if stop {
                    CancelIoEx(pipe, &overlapped);
                }
                let r = check(GetOverlappedResult(pipe, &overlapped, &mut 0, 1));
                if stop { Ok(false) } else { r.map(|_| true) }
            }
        }
    }

    fn create(name: &[u16], sddl: &[u16], first: u32) -> io::Result<OwnedHandle> {
        unsafe {
            let mut sd: PSECURITY_DESCRIPTOR = null_mut();
            let revision = SDDL_REVISION_1;
            check(ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), revision, &mut sd, null_mut()))?;
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let h = CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                MAX_REPLY as u32,
                64 << 10,
                0,
                &attributes,
            );
            let e = io::Error::last_os_error();
            LocalFree(sd);
            if h == INVALID_HANDLE_VALUE { Err(e) } else { Ok(OwnedHandle::from_raw_handle(h)) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// One of its own for each test.
    fn endpoint(name: &str) -> sys::Endpoint {
        let name = format!("test-{}-{name}", std::process::id());
        #[cfg(unix)]
        return sys::Endpoint { dir: std::env::temp_dir().join(format!("accela-{name}")), name: "x".into() };
        #[cfg(windows)]
        return sys::Endpoint::named(&format!("-{name}")).unwrap();
    }

    fn cleanup(_endpoint: &sys::Endpoint) {
        #[cfg(unix)]
        std::fs::remove_dir_all(&_endpoint.dir).unwrap();
    }

    /// Wine 9 ignores FILE_FLAG_FIRST_PIPE_INSTANCE, so there anyone can serve.
    #[cfg(windows)]
    fn is_exclusive() -> bool {
        #[link(name = "kernel32", kind = "raw-dylib")]
        unsafe extern "system" {
            fn GetModuleHandleW(name: *const u16) -> *mut core::ffi::c_void;
            fn GetProcAddress(module: *mut core::ffi::c_void, name: *const u8) -> *const core::ffi::c_void;
        }
        let ntdll = crate::paths::wide("ntdll.dll");
        unsafe { GetProcAddress(GetModuleHandleW(ntdll.as_ptr()), c"wine_get_version".as_ptr().cast()).is_null() }
    }

    #[cfg(unix)]
    fn is_exclusive() -> bool {
        true
    }

    fn msg(arg: &str) -> Message {
        Message { args: vec![arg.into()], cwd: None, env: vec![] }
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    /// Answers Ok to everything and passes it on.
    fn recorder(endpoint: &sys::Endpoint) -> (Server, mpsc::Receiver<Message>) {
        let (tx, rx) = mpsc::channel();
        let handler = move |m| {
            tx.send(m).unwrap();
            Reply::Ok
        };
        (serve_on(endpoint, handler).unwrap().expect("nobody else"), rx)
    }

    fn connect(endpoint: &sys::Endpoint) -> sys::Conn {
        sys::connect(endpoint, soon()).unwrap().expect("listening")
    }

    #[test]
    fn messages_survive_the_trip() {
        let m = Message {
            args: vec!["-d".into(), "/tmp/é".into(), "".into(), "-e".into(), "a b\n'\"".into()],
            cwd: Some("C:\\Users\\Zé".into()),
            env: vec![("DISPLAY".into(), ":0".into()), ("XDG_ACTIVATION_TOKEN".into(), "x=y".into())],
        };
        assert_eq!(decode(&encode(&m).unwrap()), Some(m));
        assert_eq!(decode(&encode(&Message::default()).unwrap()), Some(Message::default()));
        for r in [Reply::Ok, Reply::Refused("no".into()), Reply::Refused("".into())] {
            assert_eq!(decode_reply(&encode_reply(&r)), Some(r));
        }
        let long = encode_reply(&Reply::Refused("é".repeat(MAX_REPLY)));
        assert!(long.len() <= MAX_REPLY && decode_reply(&long).is_some());
    }

    #[test]
    fn only_known_variables_are_forwarded() {
        let env = |k: &str| (k.to_owned(), "x".to_owned());
        let m = Message { env: vec![env("LD_PRELOAD"), env("DISPLAY"), env("PATH")], ..Default::default() };
        let raw = encode(&m).unwrap();
        assert!(!raw.windows(4).any(|w| w == b"PATH"));
        assert_eq!(decode(&raw).unwrap().env, [env("DISPLAY")]);
        // And not accepted from a sender that does include them.
        let at = raw.windows(7).position(|w| w == b"DISPLAY").unwrap();
        let mut raw = raw;
        raw[at..at + 7].copy_from_slice(b"PRELOAD");
        assert_eq!(decode(&raw).unwrap().env, []);
    }

    #[test]
    fn too_long_to_send() {
        assert!(encode(&msg(&"x".repeat(MAX_MESSAGE - 100))).is_ok());
        assert!(encode(&msg(&"x".repeat(MAX_MESSAGE))).is_err());
        assert!(encode(&Message { args: vec![String::new(); MAX_STRINGS + 1], ..Default::default() }).is_err());
    }

    #[test]
    fn malformed_messages_are_rejected() {
        let m = Message { cwd: Some("/x".into()), env: vec![("DISPLAY".into(), ":0".into())], ..msg("abc") };
        let good = encode(&m).unwrap();
        for len in 0..good.len() {
            assert_eq!(decode(&good[..len]), None, "cut at {len}");
        }
        assert_eq!(decode(&[&good[..], &[0]].concat()), None, "something after the end");
        for at in 0..good.len() {
            for v in [0, 1, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[at] = v;
                decode(&bad); // whatever comes out, it doesn't panic
            }
        }
        let list = |n: u32| n.to_le_bytes();
        let raw = |parts: &[&[u8]]| [&[&[VERSION][..]], parts].concat().concat();
        assert_eq!(decode(&raw(&[&list(u32::MAX), &[0; 64]])), None, "more strings than bytes");
        assert_eq!(decode(&raw(&[&list(0), &list(2), &[0; 8], &list(0)])), None, "two directories");
        assert_eq!(decode(&raw(&[&list(0), &list(0), &list(1), &[0; 4]])), None, "a name without a value");
        assert_eq!(decode(&raw(&[&list(1), &list(1), &[0xff], &[0; 8]])), None, "not UTF-8");
        assert_eq!(decode(&raw(&[&list(1), &list(1), &[0], &[0; 8]])), None, "NUL");
        assert_eq!(decode(&raw(&[&list(1), &list(1), b"a", &[0; 8]])), Some(msg("a")));
    }

    #[test]
    fn one_server_at_a_time() {
        let e = endpoint("one");
        assert_eq!(send_to(&e, &msg("a"), soon()).unwrap(), None, "nobody is listening");
        let (server, rx) = recorder(&e);
        assert_eq!(send_to(&e, &msg("b"), soon()).unwrap(), Some(Reply::Ok));
        assert_eq!(rx.recv().unwrap(), msg("b"));
        assert!(!is_exclusive() || serve_on(&e, |_| Reply::Ok).unwrap().is_none(), "taken");
        assert_eq!(send_to(&e, &msg("c"), soon()).unwrap(), Some(Reply::Ok), "and unharmed by the attempt");
        drop(server);
        assert_eq!(send_to(&e, &msg("d"), soon()).unwrap(), None, "gone");
        let deadline = soon();
        let _server = loop {
            // On Windows the thread of the last client may be a moment behind.
            match serve_on(&e, |_| Reply::Refused("é".repeat(MAX_REPLY))).unwrap() {
                Some(server) => break server,
                None => assert!(!remaining(deadline).is_zero(), "never free again"),
            }
        };
        let Some(Reply::Refused(why)) = send_to(&e, &msg("e"), soon()).unwrap() else { panic!() };
        assert!(why.len() >= MAX_REPLY - 2 && why.chars().all(|c| c == 'é'));
        cleanup(&e);
    }

    #[test]
    fn a_big_message() {
        let e = endpoint("big");
        let (_server, rx) = recorder(&e);
        let m = msg(&"x".repeat(MAX_MESSAGE - 100));
        assert_eq!(send_to(&e, &m, soon()).unwrap(), Some(Reply::Ok));
        assert!(rx.recv().unwrap() == m);
        cleanup(&e);
    }

    #[test]
    fn hostile_clients_only_hurt_themselves() {
        let e = endpoint("hostile");
        let (_server, rx) = recorder(&e);
        // Stay connected in the middle of a message, for the whole test.
        let stalled: Vec<_> = (0..MAX_CLIENTS / 2)
            .map(|i| {
                let mut c = connect(&e);
                c.write_all(&[100, 0, 0, 0, VERSION][..i % 6], soon()).unwrap();
                c
            })
            .collect();
        let frames: [&[u8]; 6] = [
            &[0; 4],
            &[0xff; 64],
            &(MAX_MESSAGE as u32 + 1).to_le_bytes(),
            &[1, 0, 0, 0, VERSION],
            &[2, 0, 0, 0, VERSION, 7],
            b"GET / HTTP/1.1\r\n\r\n",
        ];
        for raw in frames {
            let mut c = connect(&e);
            c.write_all(raw, soon()).unwrap();
            assert!(c.read_exact(&mut [0], soon()).is_err(), "{raw:?} gets no answer");
        }
        drop(connect(&e));
        let mut newer = connect(&e);
        write_frame(&mut newer, &[VERSION + 1, 1, 2, 3], soon()).unwrap();
        let reply = read_frame(&mut newer, MAX_REPLY, soon()).unwrap();
        assert!(matches!(decode_reply(&reply), Some(Reply::Refused(_))), "another version is told so");

        assert_eq!(send_to(&e, &msg("hello"), soon()).unwrap(), Some(Reply::Ok));
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [msg("hello")], "nothing else reached the handler");
        // They are disconnected, not waited for.
        for mut c in stalled {
            let e = c.read_exact(&mut [0], soon()).unwrap_err();
            assert_ne!(e.kind(), io::ErrorKind::TimedOut);
        }
        cleanup(&e);
    }

    #[test]
    fn a_hung_instance_does_not_hang_the_new_one() {
        let e = endpoint("hung");
        let (release, wait) = mpsc::channel::<()>();
        let (tx, rx) = mpsc::channel();
        let handler = move |m| {
            tx.send(m).unwrap();
            let _ = wait.recv();
            Reply::Ok
        };
        let server = serve_on(&e, handler).unwrap().unwrap();
        let start = Instant::now();
        let r = send_to(&e, &msg("first"), start + Duration::from_millis(100));
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::TimedOut);
        let r = send_to(&e, &msg("second"), Instant::now() + Duration::from_millis(100));
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(5));
        // Once it recovers, the request that was given up on isn't carried out late.
        drop(release);
        assert_eq!(send_to(&e, &msg("third"), soon()).unwrap(), Some(Reply::Ok));
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [msg("first"), msg("third")]);
        drop(server);
        cleanup(&e);
    }

    #[test]
    fn a_panicking_handler_does_not_take_the_server_down() {
        let e = endpoint("panic");
        let handler = |m: Message| if m.args[0] == "bad" { panic!("on purpose") } else { Reply::Ok };
        let _server = serve_on(&e, handler).unwrap().unwrap();
        for _ in 0..3 {
            assert!(send_to(&e, &msg("bad"), soon()).is_err());
            assert_eq!(send_to(&e, &msg("good"), soon()).unwrap(), Some(Reply::Ok));
        }
        cleanup(&e);
    }

    #[test]
    fn dropped_from_its_own_handler() {
        let e = endpoint("suicide");
        let slot = Arc::new(Mutex::new(None::<Server>));
        let mine = slot.clone();
        let handler = move |_| {
            drop(mine.lock().unwrap().take());
            Reply::Ok
        };
        *slot.lock().unwrap() = serve_on(&e, handler).unwrap();
        assert_eq!(send_to(&e, &msg("quit"), soon()).unwrap(), Some(Reply::Ok), "still answered");
        assert_eq!(send_to(&e, &msg("again"), soon()).unwrap(), None);
        cleanup(&e);
    }

    /// The whole start-up sequence from several instances at the same moment: one of them
    /// serves, and what the others were asked reaches it.
    #[test]
    fn simultaneous_starts_have_one_winner() {
        const N: usize = 8;
        for round in 0..10 {
            let e = endpoint(&format!("race{round}"));
            let (tx, rx) = mpsc::channel();
            let barrier = std::sync::Barrier::new(N);
            let servers: Vec<Server> = std::thread::scope(|s| {
                let start = |i: usize| {
                    let (tx, e, barrier) = (tx.clone(), &e, &barrier);
                    move || {
                        barrier.wait();
                        loop {
                            if send_to(e, &msg(&i.to_string()), soon()).unwrap().is_some() {
                                return None;
                            }
                            let tx = tx.clone();
                            let handler = move |m| {
                                tx.send(m).unwrap();
                                Reply::Ok
                            };
                            if let Some(server) = serve_on(e, handler).unwrap() {
                                return Some(server);
                            }
                        }
                    }
                };
                let threads: Vec<_> = (0..N).map(|i| s.spawn(start(i))).collect();
                threads.into_iter().filter_map(|t| t.join().unwrap()).collect()
            });
            assert!(servers.len() == 1 || !is_exclusive());
            assert_eq!(rx.try_iter().count(), N - servers.len());
            drop(servers);
            cleanup(&e);
        }
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::fs;
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
        use std::os::unix::net::UnixListener;

        fn private(e: &sys::Endpoint) {
            fs::DirBuilder::new().mode(0o700).create(&e.dir).unwrap();
        }

        #[test]
        fn leftovers_of_a_crash_are_replaced() {
            let e = endpoint("stale");
            private(&e);
            drop(UnixListener::bind(e.dir.join("x.sock")).unwrap());
            fs::write(e.dir.join("x.lock"), "").unwrap();
            assert!(e.dir.join("x.sock").exists(), "closing a socket leaves the file");
            assert_eq!(send_to(&e, &msg("a"), soon()).unwrap(), None);
            let (server, rx) = recorder(&e);
            assert_eq!(send_to(&e, &msg("b"), soon()).unwrap(), Some(Reply::Ok));
            assert_eq!(rx.recv().unwrap(), msg("b"));
            let mode = |f| fs::metadata(e.dir.join(f)).unwrap().permissions().mode() & 0o7777;
            assert_eq!((mode("x.sock"), mode("x.lock")), (0o1600, 0o1600));
            drop(server);
            assert!(!e.dir.join("x.sock").exists());
            cleanup(&e);
        }

        #[test]
        fn a_directory_others_can_enter_is_not_used() {
            let e = endpoint("loose");
            private(&e);
            fs::set_permissions(&e.dir, fs::Permissions::from_mode(0o755)).unwrap();
            let denied = |r: io::Result<bool>| assert_eq!(r.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            denied(serve_on(&e, |_| Reply::Ok).map(|s| s.is_some()));
            denied(send_to(&e, &msg("a"), soon()).map(|r| r.is_some()));
            fs::set_permissions(&e.dir, fs::Permissions::from_mode(0o700)).unwrap();
            // Nor a link to a good one: whoever made it could point it elsewhere later.
            let link = sys::Endpoint { dir: e.dir.with_extension("link"), name: "x".into() };
            symlink(&e.dir, &link.dir).unwrap();
            denied(serve_on(&link, |_| Reply::Ok).map(|s| s.is_some()));
            fs::remove_file(&link.dir).unwrap();
            cleanup(&e);
        }

        #[test]
        fn a_process_that_never_accepts() {
            let e = endpoint("full");
            private(&e);
            let _listener = UnixListener::bind(e.dir.join("x.sock")).unwrap();
            // Until the queue of connections is full, and then some more.
            let mut waiting = Vec::new();
            let e2 = loop {
                match sys::connect(&e, Instant::now() + Duration::from_millis(50)) {
                    Ok(c) => waiting.push(c),
                    Err(e) => break e,
                }
            };
            assert_eq!(e2.kind(), io::ErrorKind::TimedOut, "after {} connections", waiting.len());
            cleanup(&e);
        }

        /// 0 wakeups: with nobody calling, the server is in poll(2) without a timeout.
        #[test]
        #[cfg(target_arch = "x86_64")]
        fn an_idle_server_is_blocked_for_good() {
            let e = endpoint("idle");
            let (server, _rx) = recorder(&e);
            let waiting = || {
                fs::read_dir("/proc/self/task").unwrap().flatten().any(|task| {
                    let file = |f: &str| fs::read_to_string(task.path().join(f)).unwrap_or_default();
                    // Number 7 is poll, and its third argument the timeout: -1 for none.
                    let call = file("syscall");
                    let call: Vec<&str> = call.split_whitespace().collect();
                    let forever = call.len() > 3 && call[0] == "7" && call[3].trim_start_matches("0x").len() >= 8;
                    file("comm").trim() == "accela-ipc" && forever
                })
            };
            let deadline = soon();
            while !waiting() {
                assert!(!remaining(deadline).is_zero());
                std::thread::yield_now();
            }
            drop(server);
            cleanup(&e);
        }

        #[test]
        fn a_long_path_is_an_error() {
            let e = sys::Endpoint { dir: endpoint("long").dir, name: "x".repeat(200) };
            private(&e);
            assert!(serve_on(&e, |_| Reply::Ok).is_err());
            assert!(send_to(&e, &msg("a"), soon()).is_err());
            cleanup(&e);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_pipe_of_another_owner_is_not_trusted() {
        let mut e = endpoint("owner");
        // The Administrators: possible only for one of them, so this may not apply.
        e.sddl = e.sddl.replace(&format!("O:{}", e.user), "O:BA");
        let Ok(Some(_server)) = serve_on(&e, |_| Reply::Ok) else { return };
        assert_eq!(send_to(&e, &msg("secret"), soon()).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
}
