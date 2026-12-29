//! What is running in a pane, for its title and for "still running, close anyway?".
//!
//! Everything is looked up when asked, by pid, from what the system already knows: there is
//! nothing to keep up to date and no work while nobody asks.
//!
//! The answer is the command the user typed, not whatever process happens to be busy: for
//! `cargo build` it is `cargo`, not the `rustc` of the moment. Shells the user started by
//! hand are looked through, so `vim` run from a `bash` inside `fish` is `vim`.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// Short name for people: `nvim`, `cargo`; without `.exe`, and with interpreters
    /// replaced by what they run (`npm` rather than `node`, `manage.py` rather than
    /// `python3`) and `sudo vim` shown as `vim`. No control characters, at most
    /// [`MAX_NAME`] of them, never empty.
    pub name: String,
    /// The command line as the program was given it (or as it rewrote it): untrusted, at
    /// most [`MAX_ARGS`] arguments and a few KB. Empty if it can't be read.
    pub cmdline: Vec<String>,
}

pub const MAX_NAME: usize = 64;
pub const MAX_ARGS: usize = 64;
/// Bytes of command line looked at.
const MAX_CMDLINE: usize = 4096;
/// Processes looked at per question, for a shell with an absurd number of them.
const MAX_VISITED: usize = 512;

/// The program the user is interacting with in the pane whose first process is
/// `shell_pid`, or `None` when that is the shell itself, waiting for a command.
///
/// If the pane's own process isn't a shell (`accela -e htop`, or after `exec vim`), it is
/// what is returned, with `pid == shell_pid`.
///
/// `foreground_group` is what `tcgetpgrp` says about the PTY; on Linux it is looked up if
/// missing, and Windows has no such thing: there it is the newest program started from
/// the shell that is still running.
pub fn foreground(shell_pid: u32, foreground_group: Option<u32>) -> Option<Process> {
    sys::foreground(shell_pid, foreground_group)
}

/// The programs started from the shell that would be killed by closing the pane: the
/// foreground one and the background jobs, oldest first. Empty for an idle shell.
///
/// The pane's own process is never in the list, even if it isn't a shell. On Linux,
/// programs that left the session (`setsid`, daemons) survive the pane and don't count;
/// on Windows, neither do programs with a window of their own. What runs inside WSL can't
/// be seen from Windows.
pub fn running_children(shell_pid: u32, foreground_group: Option<u32>) -> Vec<Process> {
    sys::running_children(shell_pid, foreground_group)
}

/// Whether another process runs the program at `exe`: an update would have to end it.
#[cfg(windows)]
pub fn others_running(exe: &std::path::Path) -> bool {
    sys::others_running(exe)
}

/// The current directory of a process. `None` on Windows, where it can't be asked for
/// (shells there report it with OSC 7 or 9;9), if the process belongs to someone else, or
/// if the directory no longer exists.
pub fn cwd(pid: u32) -> Option<PathBuf> {
    sys::cwd(pid)
}

/// Whether `name` (as in [`Process::name`]) is a command interpreter people type into.
pub fn is_shell(name: &str) -> bool {
    const SHELLS: [&str; 24] = [
        "ash",
        "bash",
        "cmd",
        "csh",
        "dash",
        "elvish",
        "fish",
        "hush",
        "ion",
        "ksh",
        "ksh93",
        "mksh",
        "murex",
        "nu",
        "oksh",
        "osh",
        "powershell",
        "pwsh",
        "rbash",
        "sh",
        "tcsh",
        "xonsh",
        "ysh",
        "zsh",
    ];
    SHELLS.iter().any(|s| name.eq_ignore_ascii_case(s))
}

fn process(pid: u32, exe: &str, cmdline: Vec<String>) -> Process {
    let name = [display_name(exe, &cmdline), exe.to_owned()]
        .iter()
        .map(|n| n.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect::<String>())
        .find(|n| !n.trim().is_empty())
        .unwrap_or_else(|| pid.to_string());
    Process { pid, name, cmdline }
}

/// `exe` is the program's own name, already without directory and extension.
fn display_name(exe: &str, cmdline: &[String]) -> String {
    let args = cmdline.get(1..).unwrap_or_default();
    match exe.to_ascii_lowercase().as_str() {
        "sudo" | "doas" | "gsudo" => match skip_options(args, "ughpCrtTUDRac") {
            // `sudo -e` takes files. Environment assignments come before the command.
            Some(at) if !args[..at].iter().any(|a| a == "-e") => match args[at..].iter().position(|a| !a.contains('='))
            {
                Some(cmd) => display_name(&program_name(&args[at + cmd]), &args[at + cmd..]),
                None => exe.into(),
            },
            _ => exe.into(),
        },
        "cmd" => batch_file(args).unwrap_or_else(|| exe.into()),
        "powershell" | "pwsh" => {
            let file = args.iter().position(|a| a.eq_ignore_ascii_case("-file"));
            file.and_then(|i| args.get(i + 1)).map_or_else(|| exe.into(), |f| file_name(f).into())
        }
        lower => script(lower, args).unwrap_or_else(|| exe.into()),
    }
}

/// The script an interpreter is running, if `exe` is one and there is one.
fn script(exe: &str, args: &[String]) -> Option<String> {
    // Options that take their value in the next argument, and those that carry the
    // program itself or none at all, after which there is no script to name.
    let family = exe.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let (with_value, no_script) = match family {
        "python" | "pypy" => ("WXQ", "c"),
        "node" | "nodejs" => ("rC", "ep"),
        "ruby" => ("IrEC", "e"),
        "perl" => ("I", "eE"),
        "php" => ("cdz", "r"),
        "lua" | "luajit" => ("l", "e"),
        "sh" | "bash" | "dash" | "ash" | "zsh" | "ksh" | "mksh" | "fish" => ("oOC", "cs"),
        _ => return None,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(option) = arg.strip_prefix('-') else { return Some(script_name(arg)) };
        if let Some(long) = option.strip_prefix('-') {
            match long {
                "" => return args.next().map(|a| script_name(a)),
                "eval" | "print" | "command" => return None,
                "require" | "import" | "loader" | "experimental-loader" | "env-file" | "rcfile" | "init-file" => {
                    args.next();
                }
                _ => {}
            }
            continue;
        }
        if family == "python" && option.starts_with('m') {
            // `-m http.server`, `-mpytest`
            let module = Some(&option[1..]).filter(|m| !m.is_empty()).or(args.next().map(String::as_str));
            return module.map(Into::into);
        }
        // `-c` alone or at the end of a cluster: `bash -lc '…'`.
        if option.is_empty()
            || option.ends_with(|c| no_script.contains(c))
            || option.starts_with(|c| no_script.contains(c))
        {
            return None;
        }
        // `-I lib` and `-euo pipefail`, but not `-Ilib`.
        if option.ends_with(|c| with_value.contains(c))
            && (option.len() == 1 || !option.starts_with(|c| with_value.contains(c)))
        {
            args.next();
        }
    }
    None
}

/// `/usr/bin/npm` -> `npm`, `…/node_modules/npm/bin/npm-cli.js` -> `npm`; a script that
/// isn't an installed tool keeps its extension: `server.js`.
fn script_name(path: &str) -> String {
    let file = file_name(path);
    let Some((_, inside)) = path.rsplit_once("node_modules").filter(|(_, p)| p.starts_with(['/', '\\'])) else {
        return file.into();
    };
    let stem = file.strip_suffix("js").and_then(|f| f.strip_suffix(['c', 'm']).unwrap_or(f).strip_suffix('.'));
    let stem = stem.unwrap_or(file);
    let stem = stem.strip_suffix("-cli").unwrap_or(stem);
    if !matches!(stem, "index" | "cli" | "main" | "bin" | "run" | "start") {
        return stem.into();
    }
    // Named after its package: node_modules/[@scope/]package/…
    let package = inside.split(['/', '\\']).find(|p| !p.is_empty() && !p.starts_with(['@', '.']));
    package.unwrap_or(stem).into()
}

/// The batch file in `cmd /c …`. npm and friends install themselves as `.cmd` files on
/// Windows, so those lose the extension. cmd has its own quoting rules, which survive
/// neither CommandLineToArgv nor analysis, hence the search.
fn batch_file(args: &[String]) -> Option<String> {
    let run = args.iter().position(|a| a.eq_ignore_ascii_case("/c") || a.eq_ignore_ascii_case("/k"))?;
    let command = args[run + 1..].join(" ");
    let ends = |ext: &str| {
        let lower = command.to_ascii_lowercase();
        let at = lower.match_indices(ext).map(|(i, _)| i + ext.len());
        at.into_iter().find(|&end| !lower[end..].starts_with(|c: char| c.is_alphanumeric() || c == '.' || c == '\\'))
    };
    if let Some(end) = ends(".cmd") {
        return Some(file_name(&command[..end - 4]).into());
    }
    Some(file_name(&command[..ends(".bat")?]).into())
}

/// Index of the first argument that is neither an option nor the value of one.
fn skip_options(args: &[String], with_value: &str) -> Option<usize> {
    let mut i = 0;
    while let Some(option) = args.get(i)?.strip_prefix('-') {
        if option == "-" {
            return Some(i + 1).filter(|&i| i < args.len());
        }
        i += if option.len() == 1 && with_value.contains(option) { 2 } else { 1 };
    }
    Some(i)
}

fn file_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\', '"']).rsplit(['/', '\\', '"']).next().unwrap_or(path)
}

/// A program's name from the way it was invoked: `-bash` (a login shell), `/usr/bin/vim`,
/// `C:\x\Code.EXE`.
fn program_name(arg0: &str) -> String {
    let name = file_name(arg0);
    let name = name.strip_prefix('-').unwrap_or(name);
    match name.len().checked_sub(4).and_then(|at| name.split_at_checked(at)) {
        Some((stem, ext)) if !stem.is_empty() && ext.eq_ignore_ascii_case(".exe") => stem.into(),
        _ => name.into(),
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use std::fs::{self, File};
    use std::io::Read;

    /// The fields of /proc/<pid>/stat used here.
    #[derive(Clone, Copy)]
    struct Stat {
        pid: u32,
        ppid: u32,
        group: u32,
        session: u32,
        foreground: Option<u32>,
        started: u64,
        zombie: bool,
    }

    fn read(path: &str, max: usize) -> Option<Vec<u8>> {
        let mut data = Vec::with_capacity(512);
        File::open(path).ok()?.take(max as u64).read_to_end(&mut data).ok()?;
        Some(data)
    }

    fn stat(pid: u32) -> Option<Stat> {
        let raw = read(&format!("/proc/{pid}/stat"), 1024)?;
        // The name is in parentheses and may itself contain any character, `)` included.
        let after = raw.iter().rposition(|&b| b == b')')? + 2;
        let fields: Vec<&str> = std::str::from_utf8(raw.get(after..)?).ok()?.split_ascii_whitespace().collect();
        let num = |i: usize| fields.get(i)?.parse().ok();
        Some(Stat {
            pid,
            ppid: num(1)?,
            group: num(2)?,
            session: num(3)?,
            foreground: num(5).filter(|&g| g != 0),
            started: fields.get(19)?.parse().ok()?,
            zombie: matches!(*fields.first()?, "Z" | "X"),
        })
    }

    fn describe(pid: u32) -> Option<Process> {
        // At the limit, the last argument may be cut in the middle.
        let raw = read(&format!("/proc/{pid}/cmdline"), MAX_CMDLINE)?;
        // Programs that rewrite their title leave the rest of the area zeroed.
        let used = raw.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        let args = raw[..used].split(|&b| b == 0).take(MAX_ARGS);
        let mut cmdline: Vec<String> = args.map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        if used == 0 {
            cmdline.clear();
            let comm = read(&format!("/proc/{pid}/comm"), 64)?;
            return Some(process(pid, String::from_utf8_lossy(&comm).trim(), cmdline));
        }
        let arg0 = &cmdline[0];
        let exe = match arg0.split_once(' ') {
            // A rewritten title (`npm run dev`, `nginx: worker process`) or a path with a
            // space in it? Only the latter names the executable.
            Some((word, _)) if cmdline.len() == 1 => {
                let exe = fs::read_link(format!("/proc/{pid}/exe")).ok();
                let is_path = exe.is_some_and(|e| e.to_str().is_some_and(|e| file_name(e) == file_name(arg0)));
                program_name(if is_path { arg0 } else { word.trim_end_matches(':') })
            }
            _ => program_name(arg0),
        };
        Some(process(pid, &exe, cmdline))
    }

    /// The children of a process. The kernel keeps them per thread (fish starts programs
    /// from more than one); kernels built without that list cost a walk over /proc.
    fn children(pid: u32, all: &mut Option<Vec<Stat>>) -> Vec<Stat> {
        let supported = || std::path::Path::new("/proc/thread-self/children").exists();
        let mut found = Vec::new();
        let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else { return found };
        for task in tasks.flatten().take(256) {
            let Ok(list) = fs::read_to_string(task.path().join("children")) else {
                if supported() {
                    continue; // the thread just ended
                }
                let all = all.get_or_insert_with(|| {
                    let pids = fs::read_dir("/proc").into_iter().flatten().flatten();
                    pids.filter_map(|e| stat(e.file_name().to_str()?.parse().ok()?)).collect()
                });
                return all.iter().filter(|s| s.ppid == pid).copied().collect();
            };
            found.extend(list.split_ascii_whitespace().take(MAX_VISITED).filter_map(|p| stat(p.parse().ok()?)));
        }
        found
    }

    /// The living children of a process in its session, oldest first.
    fn members(parent: &Stat, all: &mut Option<Vec<Stat>>) -> Vec<Stat> {
        let mut found = children(parent.pid, all);
        found.retain(|c| c.session == parent.session && !c.zombie);
        found.sort_by_key(|s| (s.started, s.pid));
        found
    }

    /// The leader of a group, if it is still running.
    fn leader(group: u32) -> Option<Stat> {
        stat(group).filter(|s| s.group == group && !s.zombie)
    }

    pub fn foreground(shell_pid: u32, foreground_group: Option<u32>) -> Option<Process> {
        let shell = stat(shell_pid)?;
        let group = foreground_group.filter(|&g| g != 0).or(shell.foreground)?;
        if group == shell.group {
            return describe(shell_pid).filter(|p| !is_shell(&p.name));
        }
        // A group is named after its leader: the first command of a pipeline or, once that
        // one is done (`cat file | less`), the last still running.
        if let Some(leader) = leader(group) {
            return describe(leader.pid);
        }
        let (mut next, mut all, mut visited) = (vec![shell], None, 0);
        while let Some(parent) = next.pop().filter(|_| visited < MAX_VISITED) {
            let found = members(&parent, &mut all);
            if let Some(last) = found.iter().rfind(|m| m.group == group) {
                return describe(last.pid);
            }
            visited += found.len();
            next.extend(found);
        }
        None
    }

    pub fn running_children(shell_pid: u32, foreground_group: Option<u32>) -> Vec<Process> {
        let mut out = Vec::new();
        let Some(shell) = stat(shell_pid) else { return out };
        jobs(&shell, 8, &mut None, &mut out);
        // The foreground job is somewhere else if it lost its parent, or if that isn't a
        // shell itself (`sudo -s`).
        let group = foreground_group.or(shell.foreground).filter(|&g| g != shell.group);
        if let Some(leader) = group.and_then(leader)
            && !out.iter().any(|p| stat(p.pid).is_some_and(|s| s.group == leader.group))
            && let Some(p) = describe(leader.pid)
            && (out.is_empty() || !is_shell(&p.name))
        {
            out.push(p);
        }
        out
    }

    /// The jobs of a shell, which are its children by process group. Shells started from
    /// it are replaced by their own jobs, if they have any, for `depth` levels.
    fn jobs(shell: &Stat, depth: u32, all: &mut Option<Vec<Stat>>, out: &mut Vec<Process>) {
        let members = members(shell, all);
        // A shell without job control (`sh -c`) runs its commands in its own group.
        let mut seen = vec![shell.group];
        for m in &members {
            if seen.contains(&m.group) || out.len() >= MAX_VISITED {
                continue;
            }
            seen.push(m.group);
            let last = || members.iter().rfind(|s| s.group == m.group).copied();
            let Some(job) = leader(m.group).or_else(last) else { continue };
            let Some(p) = describe(job.pid) else { continue };
            let before = out.len();
            if depth > 0 && is_shell(&p.name) {
                jobs(&job, depth - 1, all, out);
            }
            if out.len() == before {
                out.push(p);
            }
        }
    }

    pub fn cwd(pid: u32) -> Option<PathBuf> {
        let link = PathBuf::from(format!("/proc/{pid}/cwd"));
        let dir = fs::read_link(&link).ok()?;
        // The kernel marks removed directories in the text of the link, but a name may
        // really end like that.
        let gone = dir.to_string_lossy().ends_with(" (deleted)")
            && fs::metadata(&link).is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) == 0);
        (dir.is_absolute() && !gone).then_some(dir)
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE, LocalFree, UNICODE_STRING};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(
            process: HANDLE,
            class: i32,
            info: *mut core::ffi::c_void,
            len: u32,
            returned: *mut u32,
        ) -> i32;
    }
    const PROCESS_CONSOLE_HOST: i32 = 49;
    const PROCESS_COMMAND_LINE: i32 = 60;

    struct Entry {
        pid: u32,
        parent: u32,
        exe: String,
    }

    fn snapshot() -> Vec<Entry> {
        let mut list = Vec::with_capacity(256);
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return list;
            }
            let snap = OwnedHandle::from_raw_handle(snap);
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap.as_raw_handle(), &mut e);
            while more != 0 {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                let exe = program_name(&String::from_utf16_lossy(&e.szExeFile[..len]));
                list.push(Entry { pid: e.th32ProcessID, parent: e.th32ParentProcessID, exe });
                more = Process32NextW(snap.as_raw_handle(), &mut e);
            }
        }
        list
    }

    fn open(pid: u32) -> Option<OwnedHandle> {
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        (!h.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(h) })
    }

    fn started(process: &OwnedHandle) -> Option<u64> {
        let mut t = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
        let [created, exited, kernel, user] = &mut t;
        let ok = unsafe { GetProcessTimes(process.as_raw_handle(), created, exited, kernel, user) };
        (ok != 0).then_some((created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64)
    }

    /// The pid of the console host a process is attached to, 0 if it has no console. Not
    /// documented, but what every process viewer uses; without it (Wine) programs aren't
    /// told apart by console, that's all.
    fn console(process: &OwnedHandle) -> Option<usize> {
        let mut host = 0usize;
        let (ptr, len) = ((&raw mut host).cast(), size_of::<usize>() as u32);
        let status =
            unsafe { NtQueryInformationProcess(process.as_raw_handle(), PROCESS_CONSOLE_HOST, ptr, len, &mut 0) };
        // The two low bits are flags.
        (status >= 0).then_some(host & !3)
    }

    fn cmdline(process: &OwnedHandle) -> Vec<String> {
        // A UNICODE_STRING followed by the text; command lines are at most 32K characters.
        let mut buf = vec![0u64; (size_of::<UNICODE_STRING>() + 65536 + 16) / 8];
        let len = (buf.len() * 8) as u32;
        unsafe {
            let ptr = buf.as_mut_ptr().cast();
            if NtQueryInformationProcess(process.as_raw_handle(), PROCESS_COMMAND_LINE, ptr, len, &mut 0) < 0 {
                return Vec::new();
            }
            let s = std::ptr::read(buf.as_ptr().cast::<UNICODE_STRING>());
            if s.Buffer.is_null() {
                return Vec::new();
            }
            split_arguments(std::slice::from_raw_parts(s.Buffer, s.Length as usize / 2))
        }
    }

    pub fn split_arguments(line: &[u16]) -> Vec<String> {
        let mut line = line[..line.len().min(MAX_CMDLINE)].to_vec();
        if line.is_empty() {
            return Vec::new(); // for which CommandLineToArgvW answers with our own path
        }
        line.push(0);
        let mut n = 0;
        unsafe {
            let argv = CommandLineToArgvW(line.as_ptr(), &mut n);
            if argv.is_null() {
                return Vec::new();
            }
            let args = std::slice::from_raw_parts(argv, (n.max(0) as usize).min(MAX_ARGS)).iter();
            let args = args.map(|&a| {
                let len = (0..).take_while(|&i| *a.add(i) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(a, len))
            });
            let args = args.collect();
            LocalFree(argv.cast());
            args
        }
    }

    fn describe(e: &Entry) -> Process {
        process(e.pid, &e.exe, open(e.pid).map(|h| cmdline(&h)).unwrap_or_default())
    }

    struct Tree {
        all: Vec<Entry>,
        /// Console of the pane, if known.
        console: Option<usize>,
        /// When the pane's process started, if known.
        born: Option<u64>,
    }

    impl Tree {
        fn new(shell_pid: u32) -> Option<(Self, usize)> {
            let all = snapshot();
            let shell = all.iter().position(|e| e.pid == shell_pid)?;
            let h = open(shell_pid);
            let console = h.as_ref().and_then(console).filter(|&c| c != 0);
            Some((Self { all, console, born: h.as_ref().and_then(started) }, shell))
        }

        /// Programs started by `parent` in this console, oldest first, as indices.
        fn children(&self, parent: usize) -> Vec<usize> {
            let pid = self.all[parent].pid;
            let mut found: Vec<(u64, usize)> = Vec::new();
            let mut parent_started = None;
            for (i, e) in self.all.iter().enumerate() {
                if e.parent != pid || e.pid == pid || is_plumbing(e) {
                    continue;
                }
                let h = open(e.pid);
                // A program run as administrator can't be opened: assume it is recent.
                let start = h.as_ref().and_then(started).unwrap_or(u64::MAX);
                // Windows reuses pids and never clears the parent's: a "child" older than
                // its parent belongs to an earlier process with the same number.
                let parent_started = *parent_started.get_or_insert_with(|| open(pid).as_ref().and_then(started));
                if parent_started.is_some_and(|p| start < p) || self.elsewhere(h.as_ref()) {
                    continue;
                }
                found.push((start, i));
            }
            found.sort();
            found.into_iter().map(|(_, i)| i).collect()
        }

        /// Whether a process is known to use another console, or none: a window opened
        /// from the shell isn't running in the pane, and survives it.
        fn elsewhere(&self, process: Option<&OwnedHandle>) -> bool {
            self.console.is_some() && process.and_then(console).is_some_and(|c| Some(c) != self.console)
        }

        /// Processes of this console whose parent is gone, oldest first. MSYS and Cygwin
        /// (Git Bash) start everything through a short-lived copy of the shell.
        fn orphans(&self) -> Vec<usize> {
            let (Some(_), Some(born)) = (self.console, self.born) else { return Vec::new() };
            let mut found: Vec<(u64, usize)> = Vec::new();
            for (i, e) in self.all.iter().enumerate() {
                if is_plumbing(e) || self.all.iter().any(|p| p.pid == e.parent) {
                    continue;
                }
                let Some(h) = open(e.pid) else { continue };
                if let Some(start) = started(&h).filter(|&s| s > born)
                    && console(&h) == self.console
                {
                    found.push((start, i));
                }
            }
            found.sort();
            found.into_iter().map(|(_, i)| i).collect()
        }

        /// Follow launchers: Git's bin\bash.exe runs usr\bin\bash.exe, and the wsl.exe in
        /// System32 runs the one that was installed. Also looks through a shell nested in
        /// one of the same kind, which is no loss while it is idle.
        fn real_shell(&self, mut shell: usize) -> usize {
            for _ in 0..8 {
                let same = |&c: &usize| self.all[c].exe.eq_ignore_ascii_case(&self.all[shell].exe);
                match self.children(shell).into_iter().find(same) {
                    Some(c) if is_launcher(&describe(&self.all[c]).name) => shell = c,
                    _ => break,
                }
            }
            shell
        }

        /// The jobs of a shell; `depth` levels of shells started from it are looked through.
        fn jobs(&self, shell: usize, depth: u32, out: &mut Vec<Process>) {
            for c in self.children(self.real_shell(shell)) {
                self.job(c, depth, out);
            }
        }

        fn job(&self, i: usize, depth: u32, out: &mut Vec<Process>) {
            if out.len() >= MAX_VISITED {
                return;
            }
            let p = describe(&self.all[i]);
            let before = out.len();
            if depth > 0 && is_shell(&p.name) {
                self.jobs(i, depth - 1, out);
            }
            if out.len() == before {
                out.push(p);
            }
        }
    }

    /// Console hosts, the process WSL keeps for running Windows programs from Linux, and
    /// what isn't a program at all (yet).
    fn is_plumbing(e: &Entry) -> bool {
        let known = ["conhost", "openconsole", "wslhost", "wslrelay"];
        e.pid == 0 || e.exe.is_empty() || known.iter().any(|p| e.exe.eq_ignore_ascii_case(p))
    }

    /// By its displayed name: `bash deploy.sh` is a script, not a shell in a shell.
    fn is_launcher(name: &str) -> bool {
        name.eq_ignore_ascii_case("wsl") || is_shell(name)
    }

    pub fn foreground(shell_pid: u32, _: Option<u32>) -> Option<Process> {
        let (tree, shell) = Tree::new(shell_pid)?;
        let mut current = shell;
        for _ in 0..32 {
            let real = tree.real_shell(current);
            let next = tree.children(real).pop();
            let Some(next) = next.or_else(|| (current == shell).then(|| tree.orphans().pop()).flatten()) else { break };
            current = next;
            if !is_shell(&describe(&tree.all[current]).name) {
                break;
            }
        }
        let p = describe(&tree.all[current]);
        (current != shell || !is_shell(&p.name)).then_some(p)
    }

    pub fn running_children(shell_pid: u32, _: Option<u32>) -> Vec<Process> {
        let mut out = Vec::new();
        if let Some((tree, shell)) = Tree::new(shell_pid) {
            tree.jobs(shell, 8, &mut out);
            for i in tree.orphans() {
                tree.job(i, 8, &mut out);
            }
        }
        out
    }

    pub fn cwd(_: u32) -> Option<PathBuf> {
        None
    }

    fn image(process: &OwnedHandle) -> Option<String> {
        let mut path = vec![0u16; 1024];
        let mut len = path.len() as u32;
        // SAFETY: `len` is the size of the buffer, and becomes that of the name.
        let ok = unsafe { QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len) };
        (ok != 0).then(|| String::from_utf16_lossy(&path[..len as usize]))
    }

    pub fn others_running(exe: &std::path::Path) -> bool {
        let (name, path) = (program_name(&exe.to_string_lossy()), exe.to_string_lossy().to_lowercase());
        let others =
            snapshot().into_iter().filter(|e| e.pid != std::process::id() && e.exe.eq_ignore_ascii_case(&name));
        others.filter_map(|e| image(&open(e.pid)?)).any(|i| i.to_lowercase() == path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(line: &[&str]) -> String {
        let cmdline: Vec<String> = line.iter().map(|s| s.to_string()).collect();
        process(1, &program_name(line[0]), cmdline).name
    }

    #[test]
    fn names_people_recognize() {
        for (line, expected) in [
            (&["/usr/bin/nvim", "x.rs"][..], "nvim"),
            (&["cargo", "build"], "cargo"),
            (&["-bash"], "bash"),
            (&["bash", "-i"], "bash"),
            (&["bash", "-lc", "sleep 1"], "bash"),
            (&["sh", "-c", "x"], "sh"),
            (&["bash", "./deploy.sh", "-c"], "deploy.sh"),
            (&["bash", "-eu", "-o", "pipefail", "build.sh"], "build.sh"),
            (&["bash", "-euo", "pipefail", "build.sh"], "build.sh"),
            (&["bash", "--", "-odd.sh"], "-odd.sh"),
            (&["python3", "manage.py", "runserver"], "manage.py"),
            (&["python3.12", "-u", "-X", "dev", "/usr/bin/ranger"], "ranger"),
            (&["python", "-m", "http.server", "80"], "http.server"),
            (&["python", "-mpytest"], "pytest"),
            (&["python", "-m"], "python"),
            (&["python3", "-c", "print()"], "python3"),
            (&["python3"], "python3"),
            (&["node", "/usr/bin/npm", "run", "dev"], "npm"),
            (&["node", "--require", "x.js", "server.js"], "server.js"),
            (&["node", "-e", "1"], "node"),
            (&["node", "--eval", "1"], "node"),
            (&["node", "/usr/lib/node_modules/npm/bin/npm-cli.js", "i"], "npm"),
            (&["node", "/x/node_modules/.bin/vite"], "vite"),
            (&["node", "/x/node_modules/typescript/bin/tsc"], "tsc"),
            (&["node", "/x/node_modules/@scope/claude-code/cli.js"], "claude-code"),
            (&["node", "/x/node_modules/pnpm/bin/pnpm.cjs"], "pnpm"),
            (&[r"C:\nodejs\node.exe", r"C:\nodejs\node_modules\npm\bin\npm-cli.js"], "npm"),
            (&["perl", "-I", "lib", "/usr/bin/ack", "x"], "ack"),
            (&["perl", "-Ilib", "x.pl"], "x.pl"),
            (&["perl", "-pe", "s/a/b/"], "perl"),
            (&["ruby", "/usr/bin/irb"], "irb"),
            (&["sudo", "vim", "/etc/hosts"], "vim"),
            (&["sudo", "-u", "www", "-E", "A=b", "python3", "x.py"], "x.py"),
            (&["sudo", "--", "/sbin/fdisk"], "fdisk"),
            (&["sudo", "-i"], "sudo"),
            (&["sudo", "A=b"], "sudo"),
            (&["sudo", "-u"], "sudo"),
            (&["sudo", "-e", "/etc/hosts"], "sudo"),
            (&["sudo", "sudo", "sudo"], "sudo"),
            (&["doas", "apk", "add"], "apk"),
            (&[r"C:\Windows\System32\cmd.EXE"], "cmd"),
            (&["cmd.exe", "/c", r#""C:\Program Files\nodejs\npm.cmd" run dev"#], "npm"),
            (&["cmd", "/C", r"C:\Program", r"Files\nodejs\npm.cmd run dev"], "npm"),
            (&["cmd", "/d", "/s", "/c", "build.bat all"], "build.bat"),
            (&["cmd", "/c", "dir x.cmdline"], "cmd"),
            (&["cmd", "/c"], "cmd"),
            (&["CMD.EXE", "/c", "go.bat"], "go.bat"),
            (&["pwsh.exe", "-NoLogo", "-File", r"C:\x\run.ps1"], "run.ps1"),
            (&["pwsh", "-File"], "pwsh"),
            (&["a\u{1b}]0;x\u{7}b\n"], "a]0;xb"),
            (&["/"], "1"),
            (&[""], "1"),
        ] {
            assert_eq!(name(line), expected, "{line:?}");
        }
        assert_eq!(name(&[&"é".repeat(1000)]).chars().count(), MAX_NAME);
        assert_eq!(process(7, "kthreadd", vec![]).name, "kthreadd");
    }

    #[test]
    fn a_long_chain_of_sudos_does_not_overflow() {
        assert_eq!(name(&["sudo"; MAX_ARGS]), "sudo");
    }

    #[test]
    fn shells() {
        assert!(is_shell("fish") && is_shell("pwsh") && !is_shell("vim") && !is_shell("deploy.sh"));
    }

    #[test]
    #[cfg(windows)]
    fn windows_command_lines() {
        let split = |s: &str| sys::split_arguments(&s.encode_utf16().collect::<Vec<_>>());
        assert_eq!(split(r#""C:\a b\x.exe" -c "a \"b\"" é"#), [r"C:\a b\x.exe", "-c", "a \"b\"", "é"]);
        assert_eq!(split(""), [""; 0]);
        assert_eq!(split(&"x ".repeat(20_000)).len(), MAX_ARGS);
        assert_eq!(split(&"é".repeat(20_000))[0].chars().count(), MAX_CMDLINE);
    }

    #[test]
    fn processes_that_do_not_exist() {
        // Pids are multiples of 4 on Windows and below 2^22 on Linux.
        let nobody = 0x7fff_fffd;
        assert_eq!(foreground(nobody, None), None);
        assert_eq!(foreground(nobody, Some(nobody)), None);
        assert_eq!(running_children(nobody, None), []);
        assert_eq!(cwd(nobody), None);
    }
}
