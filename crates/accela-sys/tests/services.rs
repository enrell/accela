//! paths, git, watch, process, notify and ipc against real files, processes and sockets.
//! Nothing here sleeps to synchronize: it waits for a condition, or for an event.

use accela_sys::{git, ipc, paths, process, watch};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(20);

/// A directory of its own, removed at the end.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        // The clock, because pids repeat (under Wine, from one run to the next).
        let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap().as_micros();
        let (pid, n) = (std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        let name = format!("accela-services-{now:x}-{pid}-{n}");
        let dir = std::env::temp_dir().join(name);
        fs::create_dir(&dir).unwrap();
        // Without links in the way (macOS, some CI machines), so paths compare equal.
        let dir = fs::canonicalize(dir).unwrap();
        Self(dir.to_str().unwrap().trim_start_matches(r"\\?\").into())
    }

    fn join(&self, p: impl AsRef<Path>) -> PathBuf {
        self.0.join(p)
    }

    fn write(&self, p: &str, data: &str) -> PathBuf {
        let path = self.join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        // Windows doesn't delete programs that are still running, if on their way out.
        let start = Instant::now();
        while fs::remove_dir_all(&self.0).is_err() && self.0.exists() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn eventually<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < TIMEOUT, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ---- This binary as another program -------------------------------------------------------

/// Not a test: what [`helper_command`] runs.
#[test]
fn helper() {
    match std::env::var("ACCELA_TEST_HELPER").as_deref() {
        Ok("wait") => drop(std::io::stdin().read_to_end(&mut Vec::new())),
        Ok("instance") => run_instance(),
        #[cfg(unix)]
        Ok("notify") => unix::send_notifications(),
        _ => {}
    }
}

fn helper_command(program: &Path, role: &str) -> Command {
    let mut c = Command::new(program);
    c.args(["--exact", "helper", "--nocapture"]).env("ACCELA_TEST_HELPER", role);
    c
}

/// Killed at the end of the test, whatever the outcome.
struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ---- paths --------------------------------------------------------------------------------

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn write_atomic_creates_and_replaces() {
    let t = Temp::new();
    let file = t.join("a/b/config");
    paths::write_atomic(&file, b"one").unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"one");
    paths::write_atomic(&file, b"").unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"");
    paths::write_atomic(&file, "é\0".as_bytes()).unwrap();
    assert_eq!(fs::read(&file).unwrap(), "é\0".as_bytes());
    assert_eq!(files_in(&t.join("a/b")), ["config"], "no temporary files left");
}

#[test]
fn write_atomic_fails_without_a_trace() {
    let t = Temp::new();
    fs::create_dir(t.join("dir")).unwrap();
    t.write("file", "x");
    assert!(paths::write_atomic(&t.join("dir"), b"y").is_err(), "the target is a directory");
    assert!(paths::write_atomic(&t.join("file/below"), b"y").is_err(), "the parent is a file");
    assert!(paths::write_atomic(&t.join(".."), b"y").is_err());
    assert!(paths::write_atomic(Path::new(""), b"y").is_err());
    assert_eq!(files_in(&t.0), ["dir", "file"]);
    assert_eq!(fs::read(t.join("file")).unwrap(), b"x");
}

/// Whoever reads while others write sees one of the versions, whole.
#[test]
fn write_atomic_is_atomic() {
    let t = Temp::new();
    let file = t.join("f");
    let version = |b: u8| vec![b; 40_000 + b as usize];
    paths::write_atomic(&file, &version(b'a')).unwrap();
    let writers = std::sync::atomic::AtomicU32::new(2);
    std::thread::scope(|s| {
        for b in *b"bc" {
            let (file, writers) = (&file, &writers);
            s.spawn(move || {
                for _ in 0..30 {
                    // On Windows a reader or the other writer may be in the way for longer
                    // than write_atomic insists; the old contents must survive that too.
                    let r = paths::write_atomic(file, &version(b));
                    assert!(cfg!(windows) || r.is_ok(), "{r:?}");
                }
                writers.fetch_sub(1, Ordering::SeqCst);
            });
        }
        let mut reads = 0;
        while writers.load(Ordering::SeqCst) > 0 || reads == 0 {
            match fs::read(&file) {
                Ok(data) => {
                    assert!(data == version(data[0]), "{} bytes of {}", data.len(), data[0]);
                    reads += 1;
                }
                Err(e) if cfg!(windows) => drop(e),
                Err(e) => panic!("{e}"),
            }
        }
    });
    assert_eq!(files_in(&t.0), ["f"]);
}

// ---- git ----------------------------------------------------------------------------------

/// (branch, detached, state)
fn branch(dir: &Path) -> Option<(String, bool, Option<git::GitState>)> {
    git::info(dir).map(|i| (i.branch, i.detached, i.state))
}

fn on(name: &str) -> Option<(String, bool, Option<git::GitState>)> {
    Some((name.into(), false, None))
}

const SHA: &str = "0123456789abcdef0123456789abcdef01234567\n";

#[test]
fn git_repositories_made_by_hand() {
    let t = Temp::new();
    let head = t.write("repo/.git/HEAD", "ref: refs/heads/feature/a-b\n");
    fs::create_dir_all(t.join("repo/x/y")).unwrap();
    let info = git::info(&t.join("repo/x/y")).unwrap();
    assert_eq!((info.root, info.head_file), (t.join("repo"), head.clone()));
    assert_eq!(branch(&t.join("repo")), on("feature/a-b"));
    fs::write(&head, SHA).unwrap();
    assert_eq!(branch(&t.join("repo")), Some(("0123456".into(), true, None)));

    // Not repositories.
    for junk in ["", "garbage", "ref: \n", "ref: refs/heads/\n"] {
        fs::write(&head, junk).unwrap();
        assert_eq!(branch(&t.join("repo")), None, "{junk:?}");
    }
    assert_eq!(branch(&t.join("nowhere")), None);

    // An unusable .git doesn't hide the repository around it.
    fs::write(&head, "ref: refs/heads/outer").unwrap();
    fs::create_dir_all(t.join("repo/empty/.git")).unwrap();
    t.write("repo/text/.git", "what is this\n");
    t.write("repo/dangling/.git", "gitdir: ../gone\n");
    for dir in ["empty", "text", "dangling"] {
        assert_eq!(branch(&t.join("repo").join(dir)), on("outer"), "{dir}");
    }

    // Worktrees (absolute) and submodules (relative).
    let git_dir = t.join("repo/.git/worktrees/w");
    let head = t.write("repo/.git/worktrees/w/HEAD", "ref: refs/heads/w\n");
    t.write("w/.git", &format!("gitdir: {}\n", git_dir.display()));
    t.write("repo/sub/.git", "gitdir: ../.git/worktrees/w\r\n");
    for dir in ["w", "repo/sub"] {
        let info = git::info(&t.join(dir)).unwrap();
        assert_eq!((info.branch.as_str(), info.root, info.head_file), ("w", t.join(dir), head.clone()));
    }
}

#[test]
fn git_operations_in_progress() {
    use git::GitState::*;
    let t = Temp::new();
    let head = t.write(".git/HEAD", "ref: refs/heads/main\n");
    let state = || git::info(&t.0).unwrap().state;
    t.write(".git/BISECT_LOG", "");
    assert_eq!(state(), Some(Bisecting));
    t.write(".git/CHERRY_PICK_HEAD", SHA);
    assert_eq!(state(), Some(CherryPicking));
    t.write(".git/MERGE_HEAD", SHA);
    assert_eq!(state(), Some(Merging));
    fs::create_dir(t.join(".git/rebase-merge")).unwrap();
    fs::write(&head, SHA).unwrap();
    assert_eq!(branch(&t.0), Some(("0123456".into(), true, Some(Rebasing))));
    t.write(".git/rebase-merge/head-name", "refs/heads/topic/x\n");
    assert_eq!(branch(&t.0), Some(("topic/x".into(), true, Some(Rebasing))), "HEAD is detached, but not lost");
    t.write(".git/rebase-merge/head-name", "detached HEAD\n");
    assert_eq!(branch(&t.0), Some(("0123456".into(), true, Some(Rebasing))));
}

#[test]
fn git_files_of_absurd_size_and_depth() {
    let t = Temp::new();
    let head = t.write(".git/HEAD", "ref: refs/heads/");
    // Sparse: instant to make, and never read whole.
    fs::File::options().write(true).open(&head).unwrap().set_len(1 << 30).unwrap();
    let start = Instant::now();
    assert!(git::info(&t.0).is_none_or(|i| i.branch.len() < 2000));
    assert!(start.elapsed() < Duration::from_secs(2));

    fs::write(&head, "ref: refs/heads/main").unwrap();
    let below = |n: usize| t.join("d/".repeat(n));
    // Windows paths have a limit that Wine doesn't let us exceed.
    fs::create_dir_all(below(70)).unwrap();
    assert_eq!(branch(&below(63)), on("main"));
    assert_eq!(branch(&below(70)), None, "gives up");
}

/// Against the real thing, through the states only git itself gets a repository into.
#[test]
fn git_repositories_made_by_git() {
    use git::GitState::*;
    let t = Temp::new();
    let run = |dir: &str, args: &[&str]| {
        let mut c = Command::new("git");
        c.current_dir(t.join(dir)).args(["-c", "protocol.file.allow=always", "-c", "commit.gpgsign=false"]).args(args);
        c.env("GIT_CONFIG_GLOBAL", t.join("none")).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_EDITOR", "true");
        for who in ["AUTHOR", "COMMITTER"] {
            c.env(format!("GIT_{who}_NAME"), "t").env(format!("GIT_{who}_EMAIL"), "t@example.com");
        }
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    };
    if !run("", &["--version"]) {
        eprintln!("skipped: git isn't installed");
        return;
    }
    for format in ["files", "reftable"] {
        fs::create_dir(t.join(format)).unwrap();
        let init = ["init", "-b", "main", &format!("--ref-format={format}")];
        if !run(format, &init[..if format == "files" { 3 } else { 4 }]) {
            eprintln!("skipped: this git has no {format} format");
            continue;
        }
        let ok = |args: &[&str]| assert!(run(format, args), "git {args:?}");
        let repo = t.join(format);
        let commit = |text: &str| {
            fs::write(repo.join("f"), text).unwrap();
            ok(&["add", "f"]);
            ok(&["commit", "-m", text]);
        };
        assert_eq!(branch(&repo), on("main"), "before the first commit");
        commit("base");
        ok(&["checkout", "-b", "topic/one"]);
        assert_eq!(branch(&repo), on("topic/one"));
        commit("theirs");
        ok(&["checkout", "main"]);
        commit("ours");

        assert!(!run(format, &["merge", "topic/one"]), "conflicts");
        assert_eq!(branch(&repo), Some(("main".into(), false, Some(Merging))));
        ok(&["merge", "--abort"]);
        assert!(!run(format, &["cherry-pick", "topic/one"]));
        assert_eq!(branch(&repo), Some(("main".into(), false, Some(CherryPicking))));
        ok(&["cherry-pick", "--abort"]);
        assert!(!run(format, &["rebase", "topic/one"]));
        assert_eq!(branch(&repo), Some(("main".into(), true, Some(Rebasing))));
        ok(&["rebase", "--abort"]);
        ok(&["bisect", "start"]);
        assert_eq!(branch(&repo), Some(("main".into(), false, Some(Bisecting))));
        ok(&["bisect", "reset"]);
        assert_eq!(branch(&repo), on("main"));

        ok(&["checkout", "--detach"]);
        let (hash, detached, _) = branch(&repo).unwrap();
        assert!(detached && hash.len() == 7 && hash.bytes().all(|b| b.is_ascii_hexdigit()), "{hash}");
        ok(&["checkout", "-"]);

        let tree = format!("{format}-tree");
        ok(&["worktree", "add", &format!("../{tree}"), "-b", "in/tree"]);
        assert_eq!(branch(&t.join(&tree)), on("in/tree"));
        ok(&["submodule", "add", "./", "sub"]);
        let sub = git::info(&repo.join("sub")).unwrap();
        assert_eq!((sub.branch.as_str(), sub.root), ("main", repo.join("sub")));

        // What `head_file` is for.
        let (_watcher, changes) = watch_file(&git::info(&repo).unwrap().head_file);
        ok(&["checkout", "topic/one"]);
        expect_change(&changes);
        assert_eq!(branch(&repo), on("topic/one"));
    }
}

// ---- watch --------------------------------------------------------------------------------

fn watch_file(path: &Path) -> (watch::Watcher, Receiver<()>) {
    let (tx, rx) = mpsc::channel();
    let on_change = move || {
        let _ = tx.send(()); // the test may be over
    };
    let watcher = watch::watch_file(path, on_change).unwrap();
    (watcher, rx)
}

fn expect_change(rx: &Receiver<()>) {
    rx.recv_timeout(TIMEOUT).expect("the change wasn't noticed");
}

/// How many more calls come before things have been quiet for clearly longer than what a
/// burst is held back for.
fn calls_until_now(rx: &Receiver<()>) -> usize {
    let mut n = 0;
    while rx.recv_timeout(Duration::from_millis(150)).is_ok() {
        n += 1;
    }
    n
}

#[test]
fn watch_every_way_a_file_changes() {
    let t = Temp::new();
    let file = t.join("config");
    let (_w, rx) = watch_file(&file);
    let step = |what: &str, change: &mut dyn FnMut()| {
        change();
        rx.recv_timeout(TIMEOUT).unwrap_or_else(|_| panic!("not noticed: {what}"));
        // One save is one call. (At most two on a machine that stalls in the middle.)
        let more = calls_until_now(&rx);
        assert!(more <= 1, "{what}: {} calls", more + 1);
    };
    step("created", &mut || fs::write(&file, "1").unwrap());
    step("written", &mut || fs::write(&file, "2").unwrap());
    step("appended", &mut || writeln!(fs::File::options().append(true).open(&file).unwrap(), "3").unwrap());
    step("replaced", &mut || paths::write_atomic(&file, b"4").unwrap());
    step("replaced by hand", &mut || fs::rename(t.write("new", "5"), &file).unwrap());
    step("many times", &mut || (0..20).for_each(|i| fs::write(&file, i.to_string()).unwrap()));
    step("moved away", &mut || fs::rename(&file, t.join("old")).unwrap());
    step("moved back", &mut || fs::rename(t.join("old"), &file).unwrap());
    step("deleted", &mut || fs::remove_file(&file).unwrap());
    step("created again", &mut || fs::write(&file, "6").unwrap());
}

#[test]
fn watch_ignores_the_neighbours() {
    let t = Temp::new();
    let file = t.write("config", "");
    let (_w, rx) = watch_file(&file);
    for i in 0..100 {
        fs::write(t.join(format!("config{i}")), "x").unwrap();
    }
    fs::remove_file(t.join("config1")).unwrap();
    fs::create_dir(t.join("dir")).unwrap();
    assert_eq!(calls_until_now(&rx), 0);
    fs::write(&file, "x").unwrap();
    expect_change(&rx);
}

/// `~/.config/accela` often doesn't exist until the first setting is changed.
#[test]
fn watch_before_the_directory_exists() {
    let t = Temp::new();
    let file = t.join("a/b/c/config");
    let (_w, rx) = watch_file(&file);
    assert_eq!(files_in(&t.0), [""; 0], "nothing is created");
    fs::create_dir(t.join("a")).unwrap();
    assert_eq!(calls_until_now(&rx), 0, "still no file");
    paths::write_atomic(&file, b"1").unwrap();
    expect_change(&rx);
    calls_until_now(&rx);
    fs::write(&file, "22").unwrap();
    expect_change(&rx);
    calls_until_now(&rx);
    // And it survives the directory itself being replaced. Not in Wine, where deleting a
    // watched directory isn't reported, and doesn't even end until the watch does.
    if is_wine() {
        return;
    }
    fs::remove_dir_all(t.join("a")).unwrap();
    expect_change(&rx);
    calls_until_now(&rx);
    eventually("Windows lets go of the directory", || fs::create_dir_all(file.parent().unwrap()).ok());
    fs::write(&file, "333").unwrap();
    expect_change(&rx);
}

#[test]
fn watch_stops_when_dropped() {
    let t = Temp::new();
    let file = t.write("config", "");
    let (watcher, rx) = watch_file(&file);
    let start = Instant::now();
    drop(watcher);
    // The thread owns the callback, so this is the thread ending.
    assert_eq!(rx.recv_timeout(TIMEOUT), Err(RecvTimeoutError::Disconnected));
    assert!(start.elapsed() < Duration::from_secs(2));

    // From the callback itself, too.
    let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (mine, (tx, rx)) = (slot.clone(), mpsc::channel());
    let on_change = move || {
        mine.lock().unwrap().take().map(|w: watch::Watcher| drop(w)).unwrap();
        tx.send(()).unwrap();
    };
    *slot.lock().unwrap() = Some(watch::watch_file(&file, on_change).unwrap());
    fs::write(&file, "x").unwrap();
    expect_change(&rx);
    assert_eq!(rx.recv_timeout(TIMEOUT), Err(RecvTimeoutError::Disconnected));
}

// ---- process ------------------------------------------------------------------------------

#[cfg(windows)]
fn names(list: &[process::Process]) -> Vec<&str> {
    list.iter().map(|p| p.name.as_str()).collect()
}

/// A shell and the programs in it. The counterpart, with job control, is in `unix`.
#[test]
#[cfg(windows)]
fn processes_of_a_console() {
    let t = Temp::new();
    // Programs with names of our own, that run until their input ends.
    let program = |name: &str| {
        fs::copy(std::env::current_exe().unwrap(), t.join(name)).unwrap();
        t.join(name)
    };
    let (editor, script) = (program("Editor.EXE"), t.write("tool.cmd", "@\"%~dp0Editor.EXE\" --exact helper\r\n"));
    let shell = |line: &str| {
        let mut c = Command::new("cmd.exe");
        c.args(["/q", "/k"]).current_dir(&t.0).env("ACCELA_TEST_HELPER", "wait");
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // a console, without a window
        let mut c = Kill(c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let mut input = c.0.stdin.take().unwrap();
        write!(input, "{line}\r\n").unwrap();
        (c.0.id(), c, input)
    };
    let editor = editor.display();

    let (idle, _c, _i) = shell("");
    assert_eq!(process::foreground(idle, None), None);
    assert_eq!(process::running_children(idle, None), []);
    assert_eq!(process::cwd(idle), None);

    let (pid, _c, input) = shell(&format!("\"{editor}\" --exact helper"));
    let p = eventually("Editor runs", || process::foreground(pid, None));
    assert_eq!(p.name, "Editor");
    if !is_wine() {
        assert_eq!(p.cmdline[1..], ["--exact", "helper"]); // Wine 9 can't tell
    }
    assert_eq!(process::running_children(pid, None), [p]);
    drop(input);

    // Through a nested shell, and under the name of the script that started it.
    let (pid, _c, _i) = shell(&format!("cmd /q /k \"\"{editor}\" --exact helper\""));
    eventually("Editor in a nested cmd", || process::foreground(pid, None).filter(|p| p.name == "Editor"));
    assert_eq!(names(&process::running_children(pid, None)), ["Editor"]);
    let (pid, _c, _i) = shell(&format!("cmd /c \"{}\"", script.display()));
    let name = if is_wine() { "Editor" } else { "tool" };
    eventually("tool.cmd", || process::foreground(pid, None).filter(|p| p.name == name));
    assert_eq!(names(&process::running_children(pid, None)), [name]);

    // The pane's own process, when it isn't a shell.
    let mut c = helper_command(Path::new(&t.join("Editor.EXE")), "wait");
    let c = Kill(c.stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap());
    let p = process::foreground(c.0.id(), None).unwrap();
    assert_eq!((p.pid, p.name.as_str()), (c.0.id(), "Editor"));
    assert_eq!(process::running_children(c.0.id(), None), []);

    // Whose parent has exited: found by its console. Wine can't tell which that is.
    if is_wine() {
        return;
    }
    let (pid, _c, _i) = shell(&format!("cmd /c start /b \"\" \"{editor}\" --exact helper"));
    eventually("the orphan", || (names(&process::running_children(pid, None)) == ["Editor"]).then_some(()));
    // A console of its own: not in this pane.
    let (pid, _c, mut input) = shell(&format!("start \"\" /min \"{editor}\" --exact helper"));
    write!(input, "\"{editor}\" --exact helper\r\n").unwrap();
    eventually("the second one", || process::foreground(pid, None));
    assert_eq!(process::running_children(pid, None).len(), 1);
}

#[cfg(unix)]
fn is_wine() -> bool {
    false
}

#[cfg(windows)]
fn is_wine() -> bool {
    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const i8) -> *mut std::ffi::c_void;
        fn GetProcAddress(module: *mut std::ffi::c_void, name: *const i8) -> *const std::ffi::c_void;
    }
    unsafe { !GetProcAddress(GetModuleHandleA(c"ntdll.dll".as_ptr()), c"wine_get_version".as_ptr()).is_null() }
}

// ---- ipc ----------------------------------------------------------------------------------

/// `accela --new-tab <pid>` as far as this module goes. Prints what happens.
fn run_instance() {
    let me = std::process::id().to_string();
    let say = |s: String| println!("\n@{s}");
    loop {
        match ipc::send(&ipc::Message::new(vec!["--new-tab".into(), me.clone()])) {
            Ok(Some(reply)) => return say(format!("sent {me} {reply:?}")),
            Ok(None) => {}
            Err(e) => return say(format!("failed {me} {e}")),
        }
        let handler = |m: ipc::Message| {
            println!("\n@got {} {}", m.args[1], m.cwd.unwrap());
            ipc::Reply::Ok
        };
        if let Some(_server) = ipc::serve(handler).unwrap() {
            say(format!("serving {me}"));
            drop(std::io::stdin().read_to_end(&mut Vec::new()));
            return say(format!("quit {me}"));
        }
    }
}

struct Instance {
    process: Kill,
    input: Option<ChildStdin>,
}

/// Real processes: started together, killed without warning, and replaced.
#[test]
fn one_instance_among_processes() {
    let t = Temp::new();
    let (tx, rx) = mpsc::channel::<String>();
    let start = |name: &str| {
        let mut c = helper_command(&std::env::current_exe().unwrap(), "instance");
        c.env("ACCELA_INSTANCE", format!("{}/{name}", t.0.display())).env("XDG_RUNTIME_DIR", &t.0).current_dir(&t.0);
        let mut process = Kill(c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap());
        let out = BufReader::new(process.0.stdout.take().unwrap());
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if let Some(event) = line.strip_prefix('@') {
                    let _ = tx.send(event.to_owned());
                }
            }
        });
        Instance { input: process.0.stdin.take(), process }
    };
    let next = || rx.recv_timeout(TIMEOUT).expect("an event");
    // Wine ignores FILE_FLAG_FIRST_PIPE_INSTANCE, so there everyone gets to serve.
    let exclusive = !is_wine();

    let first = start("a");
    let id = first.process.0.id();
    assert_eq!(next(), format!("serving {id}"));
    let others: Vec<Instance> = (0..6).map(|_| start("a")).collect();
    let mut events: Vec<String> = (0..12).map(|_| next()).collect();
    events.sort();
    let mut expected: Vec<String> = Vec::new();
    for o in &others {
        let id = o.process.0.id();
        expected.push(format!("got {id} {}", t.0.display()));
        expected.push(format!("sent {id} Ok"));
    }
    expected.sort();
    assert_eq!(events, expected);

    // Another name is another accela.
    let other = start("b");
    assert_eq!(next(), format!("serving {}", other.process.0.id()));
    drop(other);

    // Killed: nothing gets to clean up, and yet the next one takes over.
    drop(first);
    let mut second = start("a");
    assert_eq!(next(), format!("serving {}", second.process.0.id()));
    // Closed properly.
    drop(second.input.take());
    assert_eq!(next(), format!("quit {}", second.process.0.id()));

    // All at once.
    let mut instances: Vec<Instance> = (0..8).map(|_| start("c")).collect();
    let events: Vec<String> = (0..if exclusive { 15 } else { 8 }).map(|_| next()).collect();
    assert!(!events.iter().any(|e| e.starts_with("failed")), "{events:?}");
    if exclusive {
        let count = |what: &str| events.iter().filter(|e| e.starts_with(what)).count();
        assert_eq!((count("serving"), count("sent"), count("got")), (1, 7, 7), "{events:?}");
    }
    instances.clear();
}

/// What each question costs, for a pane with a program running in it.
/// `cargo test -p accela-sys --release --test services -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn costs() {
    let time = |what: &str, f: &mut dyn FnMut() -> bool| {
        let start = Instant::now();
        assert!((0..200).all(|_| f()), "{what} has no answer");
        println!("{what}: {:?}", start.elapsed() / 200);
    };
    #[cfg(unix)]
    let pane = {
        let mut pane = unix::Pane::new(&std::env::temp_dir());
        pane.run("sleep 1000 & sleep 1000 | cat");
        pane.expect(Some("sleep"), &["sleep", "sleep"]);
        pane
    };
    #[cfg(windows)]
    let pane = {
        let mut c = helper_command(&std::env::current_exe().unwrap(), "wait");
        Kill(c.stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap())
    };
    #[cfg(unix)]
    let pid = pane.pid();
    #[cfg(windows)]
    let pid = std::process::id();
    time("process::foreground", &mut || process::foreground(pid, None).is_some());
    time("process::running_children", &mut || !process::running_children(pid, None).is_empty());
    time("process::cwd", &mut || process::cwd(pid).is_some() || cfg!(windows));
    drop(pane);
    let t = Temp::new();
    t.write("repo/.git/HEAD", "ref: refs/heads/main");
    fs::create_dir_all(t.join("repo/a/b/c")).unwrap();
    time("git::info, 3 levels down", &mut || git::info(&t.join("repo/a/b/c")).is_some());
    time("git::info, no repository", &mut || git::info(&t.0).is_none());
    time("ipc::send, nobody there", &mut || ipc::send(&ipc::Message::new(vec![])).unwrap().is_none());
}

#[cfg(unix)]
mod unix {
    use super::*;
    use accela_sys::notify;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::os::unix::process::CommandExt;

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o7777
    }

    fn fifo(p: &Path) {
        let p = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
    }

    #[test]
    fn write_atomic_keeps_the_mode() {
        let t = Temp::new();
        let file = t.join("d/f");
        paths::write_atomic(&file, b"1").unwrap();
        assert_eq!((mode(&t.join("d")), mode(&file)), (0o700, 0o600), "private by default");
        for m in [0o644, 0o640, 0o400, 0o755] {
            fs::set_permissions(&file, fs::Permissions::from_mode(m)).unwrap();
            paths::write_atomic(&file, b"2").unwrap();
            assert_eq!(mode(&file), m);
        }
    }

    #[test]
    fn write_atomic_goes_through_links() {
        let t = Temp::new();
        let real = t.write("dotfiles/accela", "old");
        fs::create_dir(t.join("config")).unwrap();
        let link = t.join("config/accela");
        symlink("../dotfiles/accela", &link).unwrap();
        symlink(&link, t.join("again")).unwrap();
        paths::write_atomic(&t.join("again"), b"new").unwrap();
        assert_eq!(fs::read(&real).unwrap(), b"new");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(files_in(&t.join("config")), ["accela"]);
        // The dotfiles were moved, or not cloned yet: the link says where they belong.
        fs::remove_dir_all(t.join("dotfiles")).unwrap();
        paths::write_atomic(&link, b"back").unwrap();
        assert_eq!(fs::read(&real).unwrap(), b"back");
        symlink("loop", t.join("loop")).unwrap();
        assert!(paths::write_atomic(&t.join("loop"), b"x").is_err());
    }

    #[test]
    fn write_atomic_only_replaces_files() {
        let t = Temp::new();
        fifo(&t.join("fifo"));
        for special in [t.join("fifo"), "/dev/null".into()] {
            assert!(paths::write_atomic(&special, b"x").is_err());
            assert!(!fs::metadata(&special).unwrap().is_file());
        }
    }

    /// Opening any of these the ordinary way would block for ever.
    #[test]
    fn git_does_not_wait_on_fifos() {
        let t = Temp::new();
        t.write(".git/HEAD", "ref: refs/heads/outer");
        fs::create_dir_all(t.join("a/.git")).unwrap();
        fifo(&t.join("a/.git/HEAD"));
        fs::create_dir(t.join("b")).unwrap();
        fifo(&t.join("b/.git"));
        t.write("c/.git", "gitdir: ../fifo");
        fifo(&t.join("fifo"));
        for dir in ["a", "b", "c"] {
            assert_eq!(branch(&t.join(dir)), on("outer"), "{dir}");
        }
        fs::remove_file(t.join("a/.git/HEAD")).unwrap();
        symlink("/dev/zero", t.join("a/.git/HEAD")).unwrap();
        assert_eq!(branch(&t.join("a")), on("outer"));
    }

    #[test]
    fn git_through_links() {
        let t = Temp::new();
        t.write("repo/.git/HEAD", "ref: refs/heads/main");
        fs::create_dir(t.join("repo/sub")).unwrap();
        symlink(t.join("repo/sub"), t.join("work")).unwrap();
        assert_eq!(git::info(&t.join("work")).unwrap().root, t.join("repo"));
        // How git itself used to write HEAD.
        fs::remove_file(t.join("repo/.git/HEAD")).unwrap();
        symlink("refs/heads/old/style", t.join("repo/.git/HEAD")).unwrap();
        assert_eq!(branch(&t.join("repo")), on("old/style"));
        // A name that isn't UTF-8.
        fs::remove_file(t.join("repo/.git/HEAD")).unwrap();
        fs::write(t.join("repo/.git/HEAD"), b"ref: refs/heads/caf\xe9\n").unwrap();
        assert_eq!(branch(&t.join("repo")), on("caf\u{fffd}"));
    }

    /// The config as dotfile managers leave it.
    #[test]
    fn watch_through_links() {
        let t = Temp::new();
        let real = t.write("dotfiles/one", "1");
        t.write("dotfiles/two", "22");
        fs::create_dir(t.join("config")).unwrap();
        let link = t.join("config/accela");
        symlink("../dotfiles/one", &link).unwrap();
        let (_w, rx) = watch_file(&link);
        let expect = |what: &str| {
            rx.recv_timeout(TIMEOUT).unwrap_or_else(|_| panic!("not noticed: {what}"));
            assert!(calls_until_now(&rx) <= 1);
        };
        fs::write(&real, "x").unwrap();
        expect("the target written");
        paths::write_atomic(&link, b"y").unwrap();
        expect("the target replaced");
        fs::remove_file(&link).unwrap();
        expect("the link removed");
        symlink("../dotfiles/two", &link).unwrap();
        expect("another target");
        fs::write(&real, "z").unwrap();
        assert_eq!(calls_until_now(&rx), 0, "the old target doesn't matter any more");
        fs::write(t.join("dotfiles/two"), "xx").unwrap();
        expect("the new target written");
        fs::remove_file(t.join("dotfiles/two")).unwrap();
        expect("the target deleted");
        fs::write(t.join("dotfiles/two"), "back").unwrap();
        expect("the target back");
        // A directory that is a link, moved elsewhere as a whole.
        fs::rename(t.join("config"), t.join("moved")).unwrap();
        expect("the directory moved");
        fs::rename(t.join("moved"), t.join("config")).unwrap();
        expect("and back");
    }

    /// 0 wakeups: with nothing going on, the threads are in poll(2) without a timeout.
    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn idle_threads_are_blocked_for_good() {
        let t = Temp::new();
        let _watcher = watch_file(&t.write("config", ""));
        let _pid = eventually("the thread is waiting", || {
            fs::read_dir("/proc/self/task").unwrap().flatten().find(|task| {
                let file = |f: &str| fs::read_to_string(task.path().join(f)).unwrap_or_default();
                let call = file("syscall");
                let call: Vec<&str> = call.split_whitespace().collect();
                // Number 7 is poll; its third argument is the timeout, -1 for none.
                let forever = |t: &str| t == "0xffffffff" || t == "0xffffffffffffffff";
                file("comm").trim() == "accela-watch" && call.len() > 3 && call[0] == "7" && forever(call[3])
            })
        });
    }

    /// A shell in a terminal, with job control, like in a pane.
    pub struct Pane {
        master: fs::File,
        shell: Kill,
    }

    impl Pane {
        pub fn new(dir: &Path) -> Self {
            unsafe {
                let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
                assert!(master >= 0 && libc::grantpt(master) == 0 && libc::unlockpt(master) == 0);
                let master = fs::File::from_raw_fd(master);
                let mut name = [0 as libc::c_char; 64];
                assert_eq!(libc::ptsname_r(master.as_raw_fd(), name.as_mut_ptr(), name.len()), 0);
                let slave = std::ffi::CStr::from_ptr(name.as_ptr()).to_str().unwrap();
                let slave = {
                    use std::os::unix::fs::OpenOptionsExt;
                    fs::File::options().read(true).write(true).custom_flags(libc::O_NOCTTY).open(slave).unwrap()
                };
                let mut c = Command::new("bash");
                c.args(["--norc", "--noprofile", "-i"]).current_dir(dir).env("HISTFILE", "").env("PS1", "$ ");
                c.stdin(slave.try_clone().unwrap()).stdout(slave.try_clone().unwrap()).stderr(slave);
                c.pre_exec(|| {
                    libc::setsid();
                    libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                    Ok(())
                });
                let shell = Kill(c.spawn().unwrap());
                let mut output = master.try_clone().unwrap();
                std::thread::spawn(move || {
                    let mut buf = [0; 4096];
                    while output.read(&mut buf).is_ok_and(|n| n > 0) {}
                });
                Self { master, shell }
            }
        }

        pub fn pid(&self) -> u32 {
            self.shell.0.id()
        }

        fn group(&self) -> Option<u32> {
            u32::try_from(unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) }).ok()
        }

        pub fn run(&mut self, line: &str) {
            writeln!(self.master, "{line}").unwrap();
        }

        /// Unlike Ctrl+C, this works at any moment of a program's life.
        fn kill_foreground(&self) {
            let group = self.group().filter(|&g| g != self.pid()).expect("a program in the foreground");
            unsafe { libc::kill(-(group as i32), libc::SIGKILL) };
        }

        fn state(&self, group: Option<u32>) -> (Option<String>, Vec<String>) {
            let jobs = process::running_children(self.pid(), group);
            (process::foreground(self.pid(), group).map(|p| p.name), jobs.into_iter().map(|p| p.name).collect())
        }

        pub fn expect(&self, foreground: Option<&str>, jobs: &[&str]) {
            let start = Instant::now();
            let expected = |(f, j): &(Option<String>, Vec<String>)| f.as_deref() == foreground && j == jobs;
            loop {
                let state = self.state(self.group());
                if expected(&state) {
                    break;
                }
                assert!(start.elapsed() < TIMEOUT, "expected {foreground:?} {jobs:?}, but it is {state:?}");
                std::thread::sleep(Duration::from_millis(2));
            }
            let state = self.state(None);
            assert!(expected(&state), "without being told the group: {state:?}");
        }
    }

    impl Drop for Pane {
        fn drop(&mut self) {
            // The jobs too: they are in groups of their own.
            for p in process::running_children(self.pid(), self.group()) {
                unsafe { libc::kill(p.pid as i32, libc::SIGKILL) };
            }
        }
    }

    #[test]
    fn processes_and_job_control() {
        let t = Temp::new();
        let mut pane = Pane::new(&t.0);
        pane.expect(None, &[]);
        assert_eq!(process::cwd(pane.pid()), Some(t.0.clone()));

        pane.run("sleep 1000");
        pane.expect(Some("sleep"), &["sleep"]);
        let p = process::foreground(pane.pid(), pane.group()).unwrap();
        assert_eq!(p.cmdline, ["sleep", "1000"]);
        assert_eq!(process::cwd(p.pid), Some(t.0.clone()));

        pane.master.write_all(b"\x1a").unwrap(); // Ctrl+Z
        pane.expect(None, &["sleep"]);
        pane.run("tail -f /dev/null &");
        pane.expect(None, &["sleep", "tail"]);
        pane.run("kill -9 %1 %2; wait");
        pane.expect(None, &[]);

        // A pipeline is its first command, while that runs.
        pane.run("sleep 1000 | cat");
        pane.expect(Some("sleep"), &["sleep"]);
        pane.kill_foreground();
        pane.expect(None, &[]);
        pane.run("true | sleep 1000 | cat");
        // Whatever comes last of it: they start in any order.
        eventually("true has exited", || {
            let (foreground, jobs) = pane.state(pane.group());
            foreground.filter(|n| (n == "cat" || n == "sleep") && jobs == [n.as_str()])
        });
        pane.kill_foreground();
        pane.expect(None, &[]);
    }

    #[test]
    fn processes_in_scripts_and_nested_shells() {
        let t = Temp::new();
        let script = t.write("deploy.sh", "#!/bin/sh\nsleep 1000\nexit\n");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let mut pane = Pane::new(&t.0);
        pane.run("./deploy.sh");
        pane.expect(Some("deploy.sh"), &["deploy.sh"]);
        pane.kill_foreground();
        pane.expect(None, &[]);

        pane.run("bash --norc --noprofile -i");
        pane.expect(Some("bash"), &["bash"]);
        pane.run("sleep 1000 & sleep 1000");
        pane.expect(Some("sleep"), &["sleep", "sleep"]);
        pane.kill_foreground();
        pane.expect(Some("bash"), &["sleep"]);
        pane.run("kill %1; wait; exit");
        pane.expect(None, &[]);

        // Outlives the terminal, so it isn't lost by closing it.
        pane.run("setsid -f sh -c 'echo $$ > pid.tmp; mv pid.tmp pid; exec sleep 1000'");
        let pid = eventually("it runs", || fs::read_to_string(t.join("pid")).ok());
        pane.expect(None, &[]);
        assert_eq!(unsafe { libc::kill(pid.trim().parse().unwrap(), libc::SIGKILL) }, 0, "still running");

        fs::create_dir(t.join("gone")).unwrap();
        pane.run("cd gone && rmdir ../gone");
        eventually("the directory is gone", || process::cwd(pane.pid()).is_none().then_some(()));

        pane.run("exec sleep 1000");
        pane.expect(Some("sleep"), &[]);
        assert_eq!(process::foreground(pane.pid(), None).unwrap().pid, pane.pid());
    }

    /// Runs in a process of its own, with a `notify-send` that notes its arguments.
    pub fn send_notifications() {
        let dir = PathBuf::from(std::env::var("ACCELA_TEST_DIR").unwrap());
        notify::init("My Terminal", "x.y", None);
        let start = Instant::now();
        for i in 0..1000 {
            notify::notify(if i == 0 { "" } else { "-t" }, &format!("{i} $(touch {}/pwned) `x` \\n", dir.display()));
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        eventually("they are delivered", || (files_in(&dir.join("sent")).len() == 5).then_some(()));
    }

    #[test]
    fn notifications_reach_notify_send() {
        let t = Temp::new();
        fs::create_dir(t.join("sent")).unwrap();
        let script = "#!/bin/sh\nprintf '%s|' \"$@\" > \"$ACCELA_TEST_DIR/$$\"\nmv \"$ACCELA_TEST_DIR/$$\" \"$ACCELA_TEST_DIR/sent\"\n";
        let fake = t.write("bin/notify-send", script);
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", t.join("bin").display(), std::env::var("PATH").unwrap());
        let mut c = helper_command(&std::env::current_exe().unwrap(), "notify");
        let out = c.env("PATH", path).env("ACCELA_TEST_DIR", &t.0).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
        let mut sent: Vec<String> =
            files_in(&t.join("sent")).iter().map(|f| fs::read_to_string(t.join("sent").join(f)).unwrap()).collect();
        sent.sort();
        assert_eq!(sent.len(), 5, "of a thousand");
        let body = |i: usize| format!("{i} $(touch {}/pwned) `x` \\\\n|", t.0.display());
        assert!(sent.contains(&format!("--app-name=My Terminal|--|My Terminal|{}", body(0))), "{sent:?}");
        assert!(sent.contains(&format!("--app-name=My Terminal|--|-t|{}", body(1))), "{sent:?}");
        assert!(!t.join("pwned").exists());
    }
}
