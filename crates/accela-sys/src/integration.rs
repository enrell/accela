//! Shell integration without setup: the shell is started so that it marks its prompts and
//! commands (OSC 133), reports its directory (OSC 7, or 9;9 for cmd.exe) and sets the window
//! title (OSC 2), and in every other respect starts as it would without us.
//!
//! The scripts live in `shell/` and explain themselves. How each shell gets to run its script:
//!
//! | shell | mechanism |
//! |---|---|
//! | bash | `--rcfile`, or `--posix` + `$ENV` for login shells; the script runs the user's files |
//! | zsh | `$ZDOTDIR` points at a `.zshenv` that restores it and runs the user's |
//! | fish | a `vendor_conf.d` directory in `$XDG_DATA_DIRS` |
//! | PowerShell | `-NoExit -Command`, after the profile, as text: no execution policy applies |
//! | cmd.exe | the `PROMPT` variable; it can't say when a command starts or how it ended |
//! | WSL | a one-line `sh` bootstrap that does the above for the user's shell in there |
//! | Nushell | nothing: it does all of this by itself |

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::profiles::ShellKind;

const BASH: &str = "accela.bash";
const ZSHENV: &str = "zsh/.zshenv";
const FISH: &str = "fish/vendor_conf.d/accela-shell-integration.fish";
const POWERSHELL: &str = "accela.ps1";

const FILES: [(&str, &str); 5] = [
    (BASH, include_str!("../shell/accela.bash")),
    (ZSHENV, include_str!("../shell/zsh/.zshenv")),
    ("zsh/accela.zsh", include_str!("../shell/zsh/accela.zsh")),
    (FISH, include_str!("../shell/fish/vendor_conf.d/accela-shell-integration.fish")),
    (POWERSHELL, include_str!("../shell/accela.ps1")),
];

/// What an unset `$XDG_DATA_DIRS` means.
const XDG_DEFAULT: &str = "/usr/local/share:/usr/share";

const WSL_BOOTSTRAP: &str = include_str!("../shell/wsl.sh");

/// How to start a shell with integration: these arguments instead of the profile's, and these
/// variables on top of the environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Injection {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Write the scripts to `<state_dir>/shell-integration`, private to the user, and return that
/// directory. Files that are already right aren't touched.
pub fn prepare(state_dir: &Path) -> io::Result<PathBuf> {
    let root = state_dir.join("shell-integration");
    // Not `root.join("")`: the trailing slash would make a symlink look like a directory.
    private_dir(&root)?;
    for dir in ["zsh", "fish", "fish/vendor_conf.d"] {
        private_dir(&root.join(dir))?;
    }
    for (name, text) in FILES {
        let path = root.join(name);
        if !is_current(&path, text) {
            replace(&path, text)?;
        }
    }
    Ok(root)
}

/// How to start `program` with integration, given the arguments it would have been started
/// with. `None` when the shell isn't supported, or when an argument means it isn't a plain
/// interactive shell, or makes our way in unsafe: then start it as it is.
pub fn inject(kind: ShellKind, program: &str, args: &[String], dir: &Path) -> Option<Injection> {
    let native = dir.to_str()?;
    // MSYS and PowerShell take forward slashes too, and they need no escaping anywhere.
    let dir = if cfg!(windows) { native.replace('\\', "/") } else { native.to_string() };
    let ready = |file: &str| Path::new(&dir).join(file).is_file();
    let var = |name: &str| std::env::var(name).ok();
    match kind {
        ShellKind::Bash if ready(BASH) => bash(args, &dir, var("ENV")),
        ShellKind::Zsh if ready(ZSHENV) && !system_sets_zdotdir() => zsh(args, &dir, var("ZDOTDIR")),
        ShellKind::Fish if ready(FISH) => fish(args, &dir, var("XDG_DATA_DIRS")),
        ShellKind::PowerShell if ready(POWERSHELL) => powershell(args, &dir),
        ShellKind::Cmd => cmd(args, var("PROMPT")),
        ShellKind::Wsl if ready(BASH) => wsl(program, args, native, var("WSLENV")),
        _ => None,
    }
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn owned<const N: usize>(env: [(&str, String); N]) -> Vec<(String, String)> {
    env.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// Whether bash or zsh arguments ask for a login shell; `None` if they ask for anything beyond
/// "interactive" and "login".
fn posix_login(args: &[String]) -> Option<bool> {
    let mut login = false;
    for arg in args {
        match arg.as_str() {
            "-i" => {}
            "-l" | "--login" | "-il" | "-li" => login = true,
            _ => return None,
        }
    }
    Some(login)
}

fn bash(args: &[String], dir: &str, user_env: Option<String>) -> Option<Injection> {
    let script = format!("{dir}/{BASH}");
    let mode = |m: &str| ("ACCELA_BASH_INJECT".to_string(), m.to_string());
    let mut out;
    let mut env;
    // Long options have to come first.
    if posix_login(args)? {
        out = strings(&["--posix"]);
        // bash expands $ENV like a word between double quotes.
        let mut quoted = String::with_capacity(script.len());
        for c in script.chars() {
            if matches!(c, '$' | '`' | '"' | '\\') {
                quoted.push('\\');
            }
            quoted.push(c);
        }
        env = vec![mode("login"), ("ENV".into(), quoted)];
        env.extend(user_env.map(|v| ("ACCELA_BASH_ENV".into(), v)));
    } else {
        out = vec!["--rcfile".into(), script];
        env = vec![mode("rc")];
    }
    out.extend_from_slice(args);
    Some(Injection { args: out, env })
}

fn zsh(args: &[String], dir: &str, user_zdotdir: Option<String>) -> Option<Injection> {
    posix_login(args)?;
    let ours = format!("{dir}/zsh");
    let mut env = Vec::new();
    env.extend(user_zdotdir.filter(|v| *v != ours).map(|v| ("ACCELA_ZDOTDIR".into(), v)));
    env.push(("ZDOTDIR".into(), ours));
    Some(Injection { args: args.to_vec(), env })
}

/// A system-wide zshenv runs before the user's and may look at `$ZDOTDIR` or set it (a common
/// way to move zsh's files to ~/.config). It must not see ours.
fn system_sets_zdotdir() -> bool {
    ["/etc/zshenv", "/etc/zsh/zshenv"].iter().any(|path| {
        let mut text = Vec::new();
        match std::fs::File::open(path).and_then(|f| f.take(1 << 20).read_to_end(&mut text)) {
            Ok(_) => sets_zdotdir(&String::from_utf8_lossy(&text)),
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        }
    })
}

fn sets_zdotdir(zshenv: &str) -> bool {
    zshenv.lines().any(|l| l.split('#').next().is_some_and(|code| code.contains("ZDOTDIR")))
}

fn fish(args: &[String], dir: &str, data_dirs: Option<String>) -> Option<Injection> {
    let plain = ["-i", "--interactive", "-l", "--login", "-il", "-li", "-P", "--private"];
    if dir.contains(':') || !args.iter().all(|a| plain.contains(&a.as_str())) {
        return None;
    }
    let env = match data_dirs.filter(|d| !d.is_empty()) {
        Some(user) => owned([("XDG_DATA_DIRS", format!("{dir}:{user}"))]).to_vec(),
        // Ours alone, so that fish looks in the same other places as when it isn't set. The
        // script needs the default value to put things right again.
        None => owned([("XDG_DATA_DIRS", dir.into()), ("ACCELA_DATA_DIRS", XDG_DEFAULT.into())]),
    };
    Some(Injection { args: args.to_vec(), env })
}

fn powershell(args: &[String], dir: &str) -> Option<Injection> {
    // As text for a script block, because no execution policy lets us run a file for sure. In
    // Constrained Language Mode this does nothing. PowerShell takes curly quotes for quotes.
    let mut path = String::new();
    for c in format!("{dir}/{POWERSHELL}").chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            path.push(c);
        }
        path.push(c);
    }
    let mut load = format!("try{{. ([scriptblock]::Create([IO.File]::ReadAllText('{path}')))}}catch{{}}");

    let mut out = Vec::new();
    let (mut no_exit, mut no_logo) = (false, false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.to_ascii_lowercase().as_str() {
            "-noexit" | "-noe" => no_exit = true,
            "-nologo" | "-nol" => no_logo = true,
            "-noprofile" | "-nop" | "-login" | "-l" | "-interactive" | "-i" | "-mta" | "-sta" => {}
            "-executionpolicy" | "-ex" | "-ep" | "-workingdirectory" | "-wd" => {
                out.push(arg.clone());
                out.push(rest.next()?.clone());
                continue;
            }
            // `-NoExit -Command X` (a developer prompt) is interactive after X.
            "-command" | "-c" if no_exit => {
                let user = rest.next()?;
                if rest.next().is_some() || user == "-" {
                    return None;
                }
                load = format!("{user}; {load}");
                continue;
            }
            _ => return None,
        }
        out.push(arg.clone());
    }
    if !no_logo {
        out.push("-NoLogo".into());
    }
    if !no_exit {
        out.push("-NoExit".into());
    }
    out.extend(["-Command".into(), load]);
    Some(Injection { args: out, env: Vec::new() })
}

fn cmd(args: &[String], user_prompt: Option<String>) -> Option<Injection> {
    // `cmd /c` runs one command. Options can be glued together, as in `/d/c`.
    let once = |a: &String| a.to_ascii_lowercase().split('/').skip(1).any(|o| o.starts_with(['c', 'r']));
    let options = args.iter().take_while(|a| !a.to_ascii_lowercase().contains("/k"));
    if options.into_iter().any(once) {
        return None;
    }
    let prompt = user_prompt.filter(|p| !p.is_empty()).unwrap_or_else(|| "$P$G".into());
    if prompt.contains("]133;") {
        return None;
    }
    // $e is ESC and $P the current directory.
    let prompt = format!(r"$e]133;D$e\$e]133;A$e\$e]9;9;$P$e\{prompt}$e]133;B$e\");
    Some(Injection { args: args.to_vec(), env: owned([("PROMPT", prompt)]) })
}

fn wsl(program: &str, args: &[String], dir: &str, user_wslenv: Option<String>) -> Option<Injection> {
    if ShellKind::from_program(program) != ShellKind::Wsl {
        return None; // ubuntu.exe and the like take other arguments
    }
    let mut distribution = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "-d" | "--distribution" => distribution = Some(rest.next()?),
            "--cd" | "-u" | "--user" => _ = rest.next()?,
            // Anything else may be a command, or an option we'd put ours in the way of.
            _ => return None,
        }
    }
    // The first start of a new distribution asks for a user name and password, but only if
    // wsl.exe is given no command.
    if crate::profiles::wsl_needs_setup(distribution.map(String::as_str)) {
        return None;
    }
    let mut out = args.to_vec();
    out.extend(strings(&["--exec", "/bin/sh", "-c"]));
    out.push(wsl_bootstrap());
    out.extend(["accela".into(), dir.to_string()]);

    // Windows variables only cross over if they are listed.
    let mut list = user_wslenv.unwrap_or_default();
    for name in ["TERM_PROGRAM", "TERM_PROGRAM_VERSION", "COLORTERM", "ACCELA_NO_TITLE"] {
        if !list.split(':').any(|v| v.split('/').next() == Some(name)) {
            if !list.is_empty() {
                list.push(':');
            }
            list.push_str(name);
        }
    }
    Some(Injection { args: out, env: owned([("WSLENV", list)]) })
}

/// The bootstrap without comments and indentation, which would only make the command line longer.
fn wsl_bootstrap() -> String {
    let code = WSL_BOOTSTRAP.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    code.collect::<Vec<_>>().join("\n")
}

fn is_current(path: &Path, text: &str) -> bool {
    // Not through a symlink: what it points at could change under us.
    if !path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == text.len() as u64) {
        return false;
    }
    let mut have = Vec::with_capacity(text.len() + 1);
    let read = std::fs::File::open(path).and_then(|f| f.take(text.len() as u64 + 1).read_to_end(&mut have));
    read.is_ok() && have == text.as_bytes()
}

/// Replace `path` in one step, so a shell starting right now sees either version, whole.
/// Renaming replaces a symlink instead of writing through it.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let tmp = path.with_file_name(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true); // never opens something that is already there
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = match options.open(&tmp) {
        // Left by a process with our pid that died half way.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            std::fs::remove_file(&tmp)?;
            options.open(&tmp)?
        }
        r => r?,
    };
    let written = file.write_all(text.as_bytes()).and_then(|()| {
        drop(file);
        std::fs::rename(&tmp, path)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Make sure `path` is a real directory of ours that nobody else can write to.
#[cfg(unix)]
fn private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    let meta = path.symlink_metadata()?;
    // Whoever controls this directory runs code in every shell.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
        let message = format!("{}: not a directory owned by the current user", path.display());
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, message));
    }
    if meta.mode() & 0o777 != 0o700 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The user's profile directory is already private on Windows.
#[cfg(not(unix))]
fn private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    if path.symlink_metadata()?.is_dir() {
        return Ok(());
    }
    Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{}: not a directory", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("accela-integration-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn env(injection: &Injection, name: &str) -> Option<String> {
        injection.env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    }

    #[test]
    fn prepare_writes_what_is_missing_or_different() {
        let tmp = TempDir::new("prepare");
        let state = tmp.0.join("not/there yet");
        let dir = prepare(&state).unwrap();
        assert_eq!(dir, state.join("shell-integration"));
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        for (name, text) in FILES {
            assert_eq!(read(name), text, "{name}");
        }
        let modified = |name: &str| dir.join(name).metadata().unwrap().modified().unwrap();
        let before = FILES.map(|(name, _)| modified(name));
        // Same length, other content.
        std::fs::write(dir.join(BASH), FILES[0].1.replacen("accela", "ACCELA", 1)).unwrap();
        std::fs::remove_file(dir.join(FISH)).unwrap();
        prepare(&state).unwrap();
        for (name, text) in FILES {
            assert_eq!(read(name), text, "{name}");
        }
        let unchanged: Vec<_> =
            FILES.iter().zip(before).filter(|((n, _), t)| modified(n) == *t).map(|((n, _), _)| *n).collect();
        assert!(unchanged.contains(&ZSHENV) && unchanged.contains(&POWERSHELL), "{unchanged:?}");
        let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, [BASH, POWERSHELL, "fish", "zsh"], "temporary files were left behind");
    }

    #[test]
    fn prepare_from_many_places_at_once() {
        let tmp = TempDir::new("race");
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| prepare(&tmp.0).unwrap());
            }
        });
        let dir = prepare(&tmp.0).unwrap();
        assert!(FILES.iter().all(|(name, text)| is_current(&dir.join(name), text)));
    }

    #[cfg(unix)]
    #[test]
    fn prepare_trusts_nobody() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let tmp = TempDir::new("trust");
        let dir = prepare(&tmp.0).unwrap();
        let mode = |p: &Path| p.metadata().unwrap().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&dir.join("zsh")), mode(&dir.join(BASH))), (0o700, 0o700, 0o600));

        // A link with the right content is still a link to something others may change.
        let victim = tmp.0.join("victim");
        std::fs::write(&victim, FILES[0].1).unwrap();
        std::fs::remove_file(dir.join(BASH)).unwrap();
        symlink(&victim, dir.join(BASH)).unwrap();
        std::fs::remove_file(dir.join(POWERSHELL)).unwrap();
        symlink("/dev/full", dir.join(POWERSHELL)).unwrap();
        std::fs::set_permissions(&dir, PermissionsExt::from_mode(0o777)).unwrap();
        prepare(&tmp.0).unwrap();
        for name in [BASH, POWERSHELL] {
            assert!(dir.join(name).symlink_metadata().unwrap().is_file(), "{name}");
        }
        assert_eq!(mode(&dir), 0o700);

        // And a linked directory isn't used at all.
        std::fs::rename(&dir, tmp.0.join("elsewhere")).unwrap();
        symlink(tmp.0.join("elsewhere"), &dir).unwrap();
        assert_eq!(prepare(&tmp.0).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        std::fs::remove_file(&dir).unwrap();
        std::fs::write(&dir, "").unwrap();
        assert!(prepare(&tmp.0).is_err());
    }

    #[test]
    fn nothing_without_the_scripts() {
        let missing = Path::new("/no/such/directory");
        for kind in [ShellKind::Bash, ShellKind::Zsh, ShellKind::Fish, ShellKind::PowerShell, ShellKind::Wsl] {
            assert_eq!(inject(kind, "wsl.exe", &[], missing), None, "{kind:?}");
        }
        for kind in [ShellKind::Nushell, ShellKind::Other] {
            let tmp = TempDir::new("none");
            assert_eq!(inject(kind, "x", &[], &prepare(&tmp.0).unwrap()), None, "{kind:?}");
        }
    }

    #[test]
    fn only_plain_interactive_shells() {
        let tmp = TempDir::new("args");
        let dir = prepare(&tmp.0).unwrap();
        let ok = |kind, program: &str, args: &[&str]| inject(kind, program, &strings(args), &dir).is_some();
        for args in [&[][..], &["-i"], &["-l"], &["--login", "-i"], &["-il"]] {
            assert!(ok(ShellKind::Bash, "bash", args), "{args:?}");
            // A drive letter can't be in $XDG_DATA_DIRS, and there is no fish for Windows.
            assert_eq!(ok(ShellKind::Fish, "fish", args), cfg!(unix), "{args:?}");
        }
        for args in [
            &["-c", "ls"][..],
            &["--rcfile", "x"],
            &["--norc"],
            &["--posix"],
            &["script.sh"],
            &["-lc", "x"],
            &["-x"],
            &["-"],
            &["--"],
        ] {
            assert!(!ok(ShellKind::Bash, "bash", args), "{args:?}");
            assert!(!ok(ShellKind::Zsh, "zsh", args), "{args:?}");
            assert!(!ok(ShellKind::Fish, "fish", args), "{args:?}");
        }
        for args in [&[][..], &["-NoLogo", "-NoProfile"], &["-ExecutionPolicy", "Bypass"], &["-noexit", "-c", "cls"]] {
            assert!(ok(ShellKind::PowerShell, "pwsh", args), "{args:?}");
        }
        for args in [
            &["-Command", "ls"][..],
            &["-c", "ls"],
            &["-File", "x.ps1"],
            &["x.ps1"],
            &["-EncodedCommand", "eA=="],
            &["-NonInteractive"],
            &["-NoExit", "-Command", "-"],
            &["-NoExit", "-Command", "ls", "-la"],
            &["-NoExit", "-Command"],
            &["-ExecutionPolicy"],
        ] {
            assert!(!ok(ShellKind::PowerShell, "pwsh", args), "{args:?}");
        }
        for args in [&[][..], &["/d"], &["/k", "call", r"C:\x\VsDevCmd.bat", "/c"], &["/q", "/k", "cls"]] {
            assert!(ok(ShellKind::Cmd, "cmd.exe", args), "{args:?}");
        }
        for args in
            [&["/c", "dir"][..], &["/C", "dir"], &["/d/c", "dir"], &["/s", "/c", "dir"], &["/r", "dir"], &["/cdir"]]
        {
            assert!(!ok(ShellKind::Cmd, "cmd.exe", args), "{args:?}");
        }
        for args in [&[][..], &["-d", "Ubuntu"], &["-d", "Ubuntu", "--cd", "~"], &["-u", "root"]] {
            assert!(ok(ShellKind::Wsl, "wsl.exe", args), "{args:?}");
        }
        for args in
            [&["-d", "Ubuntu", "--", "ls"][..], &["-e", "ls"], &["ls"], &["--shutdown"], &["-d"], &["~"], &["--list"]]
        {
            assert!(!ok(ShellKind::Wsl, "wsl.exe", args), "{args:?}");
        }
        assert!(!ok(ShellKind::Wsl, "ubuntu.exe", &[]));
    }

    #[test]
    fn posix_shells() {
        let i = bash(&strings(&["-i"]), "/s", Some("mine".into())).unwrap();
        assert_eq!(
            (i.args, i.env),
            (strings(&["--rcfile", "/s/accela.bash", "-i"]), owned([("ACCELA_BASH_INJECT", "rc".into())]))
        );
        let i = bash(&strings(&["--login"]), "/a $b`c", Some("mine".into())).unwrap();
        assert_eq!(i.args, ["--posix", "--login"]);
        assert_eq!(env(&i, "ENV").unwrap(), r"/a \$b\`c/accela.bash");
        assert_eq!(env(&i, "ACCELA_BASH_ENV").unwrap(), "mine");
        assert_eq!(env(&bash(&strings(&["-l"]), "/s", None).unwrap(), "ACCELA_BASH_ENV"), None);

        let i = zsh(&strings(&["-l"]), "/s", None).unwrap();
        assert_eq!((i.args, i.env), (strings(&["-l"]), owned([("ZDOTDIR", "/s/zsh".into())])));
        assert_eq!(
            env(&zsh(&[], "/s", Some("/home/me/.zsh".into())).unwrap(), "ACCELA_ZDOTDIR").unwrap(),
            "/home/me/.zsh"
        );
        // accela started from something that passes our own value on.
        assert_eq!(env(&zsh(&[], "/s", Some("/s/zsh".into())).unwrap(), "ACCELA_ZDOTDIR"), None);

        let i = fish(&[], "/s", Some("/usr/share".into())).unwrap();
        assert_eq!(i.env, owned([("XDG_DATA_DIRS", "/s:/usr/share".into())]));
        for unset in [None, Some(String::new())] {
            let i = fish(&[], "/s", unset).unwrap();
            assert_eq!(env(&i, "XDG_DATA_DIRS").unwrap(), "/s");
            assert_eq!(env(&i, "ACCELA_DATA_DIRS").unwrap(), XDG_DEFAULT);
        }
        assert_eq!(fish(&[], "/a:b", None), None); // can't be written in a list of directories
    }

    #[test]
    fn system_wide_zshenv() {
        assert!(sets_zdotdir("if [[ -z $X ]]; then\n  export ZDOTDIR=~/.config/zsh\nfi"));
        assert!(sets_zdotdir(": ${ZDOTDIR:=$HOME/.zsh} # XDG"));
        assert!(!sets_zdotdir("# see $ZDOTDIR/.zshenv\nPATH=/bin # not ZDOTDIR\n"));
    }

    #[test]
    fn powershell_command_line() {
        let load = "try{. ([scriptblock]::Create([IO.File]::ReadAllText('/it''s/accela.ps1')))}catch{}";
        let i = powershell(&[], "/it's").unwrap();
        assert_eq!(i.args, ["-NoLogo", "-NoExit", "-Command", load]);
        let i = powershell(&strings(&["-NoLogo", "-ep", "Bypass", "-NoExit", "-Command", "Enter-X"]), "/it's").unwrap();
        assert_eq!(i.args, ["-NoLogo", "-ep", "Bypass", "-NoExit", "-Command", &format!("Enter-X; {load}")]);
        // PowerShell ends a string at any of these.
        assert!(powershell(&[], "/O\u{2019}Neil").unwrap().args[3].contains("('/O\u{2019}\u{2019}Neil/"));
    }

    /// The script is sent to Windows PowerShell 5.1 as text in whatever encoding it guesses, and
    /// CreateProcess takes 32767 characters.
    #[test]
    fn scripts_travel_well() {
        assert!(FILES.iter().find(|(n, _)| *n == POWERSHELL).unwrap().1.is_ascii());
        // See shell/.gitattributes: bash, zsh and sh choke on Windows line endings.
        assert!(FILES.iter().all(|(_, text)| !text.contains('\r')) && !WSL_BOOTSTRAP.contains('\r'));
        let bootstrap = wsl_bootstrap();
        assert!(!bootstrap.contains(['"', '\\', '\t']), "{bootstrap}");
        assert!(bootstrap.is_ascii() && bootstrap.len() < 2000, "{}", bootstrap.len());
    }

    #[test]
    fn cmd_prompt() {
        let prompt = |user: Option<&str>| env(&cmd(&[], user.map(String::from)).unwrap(), "PROMPT").unwrap();
        assert_eq!(prompt(None), r"$e]133;D$e\$e]133;A$e\$e]9;9;$P$e\$P$G$e]133;B$e\");
        assert_eq!(prompt(Some("")), prompt(None));
        assert_eq!(prompt(Some("$T $G")), r"$e]133;D$e\$e]133;A$e\$e]9;9;$P$e\$T $G$e]133;B$e\");
        assert_eq!(cmd(&[], Some(prompt(None))), None); // accela started from such a cmd
    }

    #[test]
    fn wsl_variables_cross_over() {
        let list =
            |user: Option<&str>| env(&wsl("wsl.exe", &[], r"C:\s", user.map(String::from)).unwrap(), "WSLENV").unwrap();
        assert_eq!(list(None), "TERM_PROGRAM:TERM_PROGRAM_VERSION:COLORTERM:ACCELA_NO_TITLE");
        assert_eq!(
            list(Some("GOPATH/l:COLORTERM/u")),
            "GOPATH/l:COLORTERM/u:TERM_PROGRAM:TERM_PROGRAM_VERSION:ACCELA_NO_TITLE"
        );
        let i = wsl("wsl.exe", &strings(&["-d", "X"]), r"C:\s", None).unwrap();
        assert_eq!(i.args[..5], ["-d", "X", "--exec", "/bin/sh", "-c"]);
        assert_eq!(i.args[6..], ["accela", r"C:\s"]);
    }
}
