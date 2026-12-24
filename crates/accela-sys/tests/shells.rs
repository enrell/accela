//! Real shells, started the way accela starts them, in a home directory of their own: what
//! they send to the terminal, and that the user's setup can't tell the difference.
//!
//! Shells that aren't installed are skipped. `ACCELA_TEST_SHELLS` (separated like PATH) adds
//! programs to test, such as other versions: `ACCELA_TEST_SHELLS=/opt/bash-4.4/bin/bash`.

use accela_pty::{Command, Pty};
use accela_sys::integration::{Injection, inject, prepare};
use accela_sys::profiles::ShellKind;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(30);

/// A home directory with a space and a non-ASCII character in its name, removed at the end.
struct Home {
    root: PathBuf,
    scripts: PathBuf,
}

impl Home {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let name = format!("accela-shells-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
        // Without symbolic links in the way (macOS, some CI machines), as $PWD won't have them.
        let tmp = std::env::temp_dir();
        let root = if cfg!(unix) { tmp.canonicalize().unwrap() } else { tmp }.join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let home = Self { scripts: prepare(&root.join("state $x")).unwrap(), root };
        std::fs::create_dir_all(home.path("")).unwrap();
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        // Wine can only create names that its own locale can write.
        #[cfg(windows)]
        if windows::is_wine() {
            return self.root.join("home").join(name);
        }
        self.root.join("joão home").join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default().replace("\r\n", "\n")
    }

    fn inject(&self, program: &str, args: &[&str]) -> Injection {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        inject(ShellKind::from_program(program), program, &args, &self.scripts).expect("integration")
    }

    /// A clean environment: nothing of the machine's own setup may show up in a test.
    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program).cwd(self.path(""));
        cmd.env_remove = std::env::vars()
            .map(|(k, _)| k)
            .filter(|k| {
                let keep = [
                    "PATH",
                    "USER",
                    "LOGNAME",
                    "TMPDIR",
                    "SYSTEMROOT",
                    "SYSTEMDRIVE",
                    "TEMP",
                    "TMP",
                    "PATHEXT",
                    "COMSPEC",
                ];
                !keep.contains(&k.to_ascii_uppercase().as_str()) && !k.to_ascii_uppercase().starts_with("PROGRAM")
            })
            .collect();
        let home = self.path("").to_str().unwrap().trim_end_matches(['/', '\\']).to_string();
        cmd.env =
            [("HOME", home.as_str()), ("LC_ALL", "C.UTF-8"), ("POWERSHELL_TELEMETRY_OPTOUT", "1"), ("SHELL", program)]
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .to_vec();
        if cfg!(windows) {
            cmd.env.push(("USERPROFILE".into(), home));
        }
        cmd
    }

    fn integrated(&self, program: &str, args: &[&str]) -> Command {
        let injection = self.inject(program, args);
        let mut cmd = self.command(program);
        cmd.args = injection.args;
        cmd.env.extend(injection.env);
        // `inject` looked at the variables of this process, which the shell doesn't get.
        cmd.env.retain(|(k, _)| !["ACCELA_ZDOTDIR", "ACCELA_BASH_ENV", "ACCELA_DATA_DIRS"].contains(&k.as_str()));
        if let Some((_, dirs)) = cmd.env.iter_mut().find(|(k, _)| k == "XDG_DATA_DIRS") {
            *dirs = self.scripts.to_str().unwrap().into();
            cmd.env.push(("ACCELA_DATA_DIRS".into(), "/usr/local/share:/usr/share".into()));
        }
        cmd
    }

    #[cfg(unix)]
    fn plain(&self, program: &str, args: &[&str]) -> Command {
        let mut cmd = self.command(program);
        cmd.args = args.iter().map(|a| a.to_string()).collect();
        cmd
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A shell in a terminal, seen as the OSC sequences it sends.
struct Shell {
    pty: Pty,
    writer: Box<dyn Write>,
    output: Receiver<Vec<u8>>,
    seen: Vec<u8>,
    /// Up to where `seen` has been handed out.
    taken: usize,
    /// Up to where questions to the terminal have been answered.
    answered: usize,
}

impl Shell {
    fn start(cmd: &Command) -> Self {
        let pty = Pty::spawn(cmd, 100, 24).unwrap();
        let (mut reader, writer) = (pty.reader().unwrap(), Box::new(pty.writer().unwrap()));
        let (tx, output) = channel();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self { pty, writer, output, seen: Vec::new(), taken: 0, answered: 0 }
    }

    fn send(&mut self, input: &str) {
        self.writer.write_all(input.as_bytes()).unwrap();
        self.writer.flush().unwrap();
    }

    fn transcript(&self) -> String {
        String::from_utf8_lossy(&self.seen).replace('\x1b', "␛").replace('\x07', "␇")
    }

    /// Read until `done` likes what came since the last call.
    fn wait(&mut self, what: &str, done: impl Fn(&[u8]) -> bool) {
        let end = Instant::now() + TIMEOUT;
        while !done(&self.seen[self.taken..]) {
            match self.output.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(bytes) => {
                    self.seen.extend(bytes);
                    self.answer();
                }
                Err(RecvTimeoutError::Timeout) => panic!("timeout waiting for {what} in:\n{}", self.transcript()),
                Err(RecvTimeoutError::Disconnected) => panic!("the shell ended before {what}:\n{}", self.transcript()),
            }
        }
    }

    /// fish >= 4 wants to know what the terminal is, and .NET where the cursor is, before they
    /// read what is typed.
    fn answer(&mut self) {
        const ANSWERS: [(&[u8], &str); 3] =
            [(b"\x1b[c", "\x1b[?62;22c"), (b"\x1b[0c", "\x1b[?62;22c"), (b"\x1b[6n", "\x1b[1;1R")];
        let next = |bytes: &[u8]| {
            let found =
                ANSWERS.iter().filter_map(|(q, a)| Some((bytes.windows(q.len()).position(|w| w == *q)? + q.len(), *a)));
            found.min()
        };
        while let Some((end, answer)) = next(&self.seen[self.answered..]) {
            self.answered += end;
            self.send(answer);
        }
    }

    /// Type something that brings a new prompt, and return the sequences up to its end.
    fn run(&mut self, input: &str) -> Vec<String> {
        self.send(input);
        self.until("133;B")
    }

    /// Type and wait for the echo.
    fn type_text(&mut self, text: &str) {
        self.send(text);
        self.wait_text(text);
    }

    #[cfg(unix)]
    /// Press Ctrl+C at the prompt. Shells print the prompt a moment before they start to wait
    /// for a key, and lose a Ctrl+C that comes in between (bash without us, too).
    fn interrupt(&mut self) -> Vec<String> {
        #[cfg(target_os = "linux")]
        {
            let stat = format!("/proc/{}/stat", self.pty.pid());
            let asleep = || std::fs::read_to_string(&stat).is_ok_and(|s| s.contains(") S "));
            let end = Instant::now() + TIMEOUT;
            while !asleep() && Instant::now() < end {
                std::thread::yield_now();
            }
        }
        self.run("\x03")
    }

    /// The sequences up to and including the first one equal to `last`.
    fn until(&mut self, last: &str) -> Vec<String> {
        self.wait(last, |new| osc(new).iter().any(|(s, _)| s == last));
        let mut found = Vec::new();
        for (s, end) in osc(&self.seen[self.taken..]) {
            let stop = s == last;
            found.push(s);
            if stop {
                self.taken += end;
                break;
            }
        }
        found
    }

    fn wait_text(&mut self, text: &str) {
        self.wait(text, |new| String::from_utf8_lossy(new).contains(text));
        let at = String::from_utf8_lossy(&self.seen[self.taken..]).find(text).unwrap();
        self.taken += at; // may be off for invalid UTF-8, which nothing here prints
    }

    /// Everything left, until the shell is gone.
    fn finish(mut self) -> (Vec<String>, i32) {
        let end = Instant::now() + TIMEOUT;
        loop {
            match self.output.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(bytes) => {
                    self.seen.extend(bytes);
                    self.answer();
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => panic!("the shell doesn't end:\n{}", self.transcript()),
            }
        }
        let rest = osc(&self.seen[self.taken..]).into_iter().map(|(s, _)| s).collect();
        (rest, self.pty.wait().unwrap())
    }
}

/// The complete OSC sequences in `bytes` that are ours to care about, and where each one ends.
fn osc(bytes: &[u8]) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = bytes[at..].windows(2).position(|w| w == b"\x1b]").map(|i| at + i + 2) {
        let Some(len) = bytes[start..].iter().position(|&b| b == 0x07 || b == 0x1b) else { break };
        let text = String::from_utf8_lossy(&bytes[start..start + len]).into_owned();
        // The terminator is BEL or ESC \.
        at = start + len + if bytes[start + len] == 0x1b { 2 } else { 1 };
        if at > bytes.len() {
            break;
        }
        if ["2;", "7;", "9;9;", "133;"].iter().any(|p| text.starts_with(p)) {
            found.push((text, at));
        }
    }
    found
}

fn on_path(name: &str) -> Option<String> {
    let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let dirs = std::env::split_paths(&std::env::var_os("PATH")?).collect::<Vec<_>>();
    dirs.iter().map(|d| d.join(&exe)).find(|p| p.is_file())?.to_str().map(String::from)
}

/// The installed shell and whatever $ACCELA_TEST_SHELLS adds of its kind.
fn shells(name: &str) -> Vec<String> {
    let extra = std::env::var_os("ACCELA_TEST_SHELLS").unwrap_or_default();
    let extra = std::env::split_paths(&extra).filter_map(|p| p.to_str().map(String::from));
    let extra = extra.filter(|p| ShellKind::from_program(p) == ShellKind::from_program(name));
    let found: Vec<String> = on_path(name).into_iter().chain(extra).collect();
    if found.is_empty() {
        eprintln!("skipped: {name} is not installed");
    }
    found
}

/// Percent-encode like the scripts do.
fn encode(s: &str) -> String {
    let safe = |b: u8| b.is_ascii_alphanumeric() || b"/._~-".contains(&b);
    s.bytes().map(|b| if safe(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(unix)]
fn assert_osc<S: AsRef<str>>(shell: &Shell, got: Vec<String>, expected: &[S]) {
    let expected: Vec<&str> = expected.iter().map(|s| s.as_ref()).collect();
    assert_eq!(got, expected, "\n{}", shell.transcript());
}

#[cfg(unix)]
fn cwd_url(got: &[String], dir: &Path) -> String {
    // The host name is the shell's business; the path isn't.
    let url = got.iter().find(|s| s.starts_with("7;")).unwrap_or_else(|| panic!("no OSC 7 in {got:?}"));
    let host = url.strip_prefix("7;file://").unwrap().split('/').next().unwrap();
    let dir = dir.to_str().unwrap().trim_end_matches('/');
    format!("7;file://{host}{}", encode(dir))
}

#[cfg(unix)]
/// `assert_eq` for long lists: only shows the lines that aren't in both.
fn assert_same(native: &[String], ours: &[String]) {
    let missing: Vec<_> = native.iter().filter(|l| !ours.contains(l)).collect();
    let added: Vec<_> = ours.iter().filter(|l| !native.contains(l)).collect();
    assert!(native == ours, "only without us: {missing:#?}\nonly with us: {added:#?}");
}

const PROMPT: [&str; 2] = ["133;A", "133;B"];

#[cfg(unix)]
mod unix {
    use super::*;

    /// The conversation every shell must have the same way. Returns a shell at its prompt.
    fn conversation(home: &Home, cmd: &Command) -> Shell {
        let mut sh = Shell::start(cmd);
        let start = sh.until("133;B");
        let here = cwd_url(&start, &home.path(""));
        assert_osc(&sh, start, &[&*here, "2;~", "133;A", "133;B"]);

        let ran = |line: &str, code: i32| {
            let (title, c) = (format!("2;{line}"), format!("133;C;cmdline_url={}", encode(line)));
            [title, c, format!("133;D;{code}"), "2;~".into(), "133;A".into(), "133;B".into()]
        };
        let got = sh.run("true\r");
        assert_osc(&sh, got, &ran("true", 0));
        let got = sh.run("(exit 3)\r");
        assert_osc(&sh, got, &ran("(exit 3)", 3));
        let got = sh.run("no-such-command-here\r");
        assert_osc(&sh, got, &ran("no-such-command-here", 127));
        // Nothing runs, so nothing is reported, not even the last exit code again.
        let got = sh.run("\r");
        assert_osc(&sh, got, &PROMPT);
        let got = sh.interrupt();
        assert_osc(&sh, got, &PROMPT);
        sh.type_text("half a line");
        let got = sh.interrupt();
        assert_osc(&sh, got, &PROMPT);
        let line = "echo 'a;b' 100% \"ção ☃\" \\$HOME && (exit 7)";
        let got = sh.run(&format!("{line}\r"));
        assert_osc(&sh, got, &ran(line, 7));
        assert!(sh.transcript().contains("a;b 100% ção ☃ $HOME\r\n"));

        // Interrupted, as opposed to failed.
        sh.send("sh -c 'echo $((40 + 2)); exec sleep 60'\r");
        sh.wait_text("42\r\n");
        let got = sh.run("\x03");
        assert_osc(&sh, got, &["133;D;130", "2;~", "133;A", "133;B"]);

        let got = sh.run("mkdir 'x é'; cd 'x é'\r");
        let there = cwd_url(&got, &home.path("x é"));
        assert_osc(&sh, got[2..].to_vec(), &["133;D;0", &there, "2;~/x é", "133;A", "133;B"]);
        let got = sh.run("cd /\r");
        assert!(got.len() == 7 && got[3].ends_with('/') && got[4] == "2;/", "{got:?}\n{}", sh.transcript());
        let got = sh.run("cd\r");
        assert_osc(&sh, got[3..].to_vec(), &[&*here, "2;~", "133;A", "133;B"]);
        sh
    }

    mod bash {
        use super::*;

        const RC: &str = r#"
            echo "rc:$TERM_PROGRAM" >>~/log
            PS1='\s\$ ' # ASCII only: readline 8.3 draws other prompts twice, marks or not
            HISTCONTROL=
        "#;

        #[test]
        fn conversation() {
            for bash in shells("bash") {
                let home = Home::new();
                home.write(".bashrc", RC);
                let mut sh = super::conversation(&home, &home.integrated(&bash, &["-i"]));

                // bash remembers a command of several lines as one.
                let got = sh.run("for i in 1 2\rdo echo n$i\rdone\r");
                assert_eq!(got[1], format!("133;C;cmdline_url={}", encode("for i in 1 2; do echo n$i; done")));
                assert_eq!(got[2], "133;D;0");
                let got = sh.run("echo )\r");
                assert_osc(&sh, got, &PROMPT); // a syntax error doesn't run

                // A shell in the shell is a program like any other.
                sh.send("bash --norc --noprofile\r");
                sh.until("133;C;cmdline_url=bash%20--norc%20--noprofile");
                sh.send("echo in-$((40 + 2))\r");
                sh.wait_text("in-42");
                let got = sh.run("exit 5\r");
                assert_osc(&sh, got, &["133;D;5", "2;~", "133;A", "133;B"]);

                sh.send("exit 9\r");
                let (rest, code) = sh.finish();
                assert_eq!((rest, code), (vec!["2;exit 9".into(), "133;C;cmdline_url=exit%209".into()], 9));
                assert_eq!(home.read("log"), "rc:accela\n");
            }
        }

        #[test]
        fn login_shell() {
            for bash in shells("bash") {
                let home = Home::new();
                home.write(".bash_profile", "echo profile >>~/log; . ~/.bashrc; ENV_SEEN=${ENV-unset}");
                home.write(".profile", "echo wrong >>~/log");
                home.write(".bashrc", RC);
                home.write(".bash_logout", "echo logout >>~/log");
                let mut sh = super::conversation(&home, &home.integrated(&bash, &["--login", "-i"]));
                sh.run("echo \"$ENV_SEEN $HISTFILE $(shopt -oq posix || echo off) ${POSIXLY_CORRECT-ok}\" >state; shopt -q login_shell && echo login >>state\r");
                sh.send("logout\r");
                assert_eq!(sh.finish().1, 0);
                let state = format!("unset {} off ok\nlogin\n", home.path(".bash_history").display());
                assert_eq!(home.read("state"), state);
                assert_eq!(home.read("log"), "profile\nrc:accela\nlogout\n");
            }
        }

        #[test]
        fn login_shell_gives_env_back() {
            for bash in shells("bash") {
                let home = Home::new();
                home.write(".profile", "PS1='$ '; echo \"$ENV\" >env; env | grep -c ^ACCELA_ >>env");
                let mut cmd = home.integrated(&bash, &["-l"]);
                cmd.env.push(("ACCELA_BASH_ENV".into(), "/the user's $ENV".into()));
                Shell::start(&cmd).until("133;B");
                assert_eq!(home.read("env"), "/the user's $ENV\n0\n");
            }
        }

        /// The user's hooks see the same $?, PIPESTATUS and commands as without us.
        #[test]
        fn hooks() {
            for bash in shells("bash") {
                let rc = r#"
                    PS1='${n}$ '
                    trap 'echo "debug:$?:$BASH_COMMAND" >>~/log' DEBUG
                    PROMPT_COMMAND='echo "prompt:$?:${PIPESTATUS[*]}" >>~/log'
                "#;
                let (native, ours) = (Home::new(), Home::new());
                for home in [&native, &ours] {
                    home.write(".bashrc", rc);
                }
                let script = ["false\r", "true\r", "(exit 4)\r", "\r", "trap - DEBUG; trap\r"];
                let mut sh = Shell::start(&native.plain(&bash, &[]));
                sh.wait_text("$ ");
                for line in script {
                    sh.taken = sh.seen.len();
                    sh.send(line);
                    sh.wait_text("\n");
                    sh.wait_text("$ ");
                }
                let mut sh = Shell::start(&ours.integrated(&bash, &[]));
                sh.until("133;B");
                let got: Vec<_> = script.iter().flat_map(|line| sh.run(line)).filter(|s| s.contains(";D")).collect();
                assert_eq!(got, ["133;D;1", "133;D;0", "133;D;4", "133;D;0"]);
                // One line at the very start, from installing us.
                let log = ours.read("log");
                let log: Vec<&str> = log.lines().filter(|l| !l.contains("__accela")).collect();
                assert_eq!(log, native.read("log").lines().collect::<Vec<_>>());
                assert!(log.contains(&"prompt:4:4") && log.contains(&"debug:0:false"), "{log:?}");
            }
        }

        /// PROMPT_COMMAND may hold several stages, but only bash >= 5.1 keeps PIPESTATUS.
        #[test]
        fn pipestatus() {
            for bash in shells("bash") {
                let home = Home::new();
                home.write(".bashrc", "PS1='$ '; PROMPT_COMMAND='echo \"$BASH_VERSION:${PIPESTATUS[*]}\" >pipestatus'");
                let mut sh = Shell::start(&home.integrated(&bash, &[]));
                sh.until("133;B");
                let got = sh.run("false | true | (exit 2)\r");
                assert_eq!(got[2], "133;D;2");
                let result = home.read("pipestatus");
                assert!(
                    result.ends_with(":1 0 2\n") || result.starts_with("4.") || result.starts_with("5.0"),
                    "{result}"
                );
            }
        }

        /// Themes that build PS1 at every prompt, `activate` scripts that prepend to it, options
        /// that break careless scripts.
        #[test]
        fn prompts_and_options() {
            for bash in shells("bash") {
                let home = Home::new();
                home.write(".bashrc", "theme() { PS1=\"[$?]\\$ \"; }; PROMPT_COMMAND=theme");
                let mut sh = Shell::start(&home.integrated(&bash, &[]));
                sh.until("133;B");
                sh.run("(exit 6)\r");
                assert!(
                    sh.transcript().contains("133;A␇[6]# ␛]133;B") || sh.transcript().contains("133;A␇[6]$ ␛]133;B")
                );
                sh.run("PROMPT_COMMAND=${PROMPT_COMMAND/theme/:}; PS1='> '\r");
                sh.run("PS1=\"(venv) $PS1\"\r");
                assert!(sh.transcript().ends_with("133;A␇(venv) > ␛]133;B␇"), "{}", sh.transcript());
                for line in [
                    "set -u",
                    "set -f",
                    "set -C",
                    "set -e",
                    "IFS=0123456789acde",
                    "shopt -s nullglob failglob nocasematch",
                ] {
                    let got = sh.run(&format!("{line}\r"));
                    assert_osc(
                        &sh,
                        got[1..].to_vec(),
                        &[&*format!("133;C;cmdline_url={}", encode(line)), "133;D;0", "2;~", "133;A", "133;B"],
                    );
                }
                let got = sh.interrupt(); // $? is 130 now, which must not end a `set -e` shell
                assert_osc(&sh, got, &PROMPT);
                let got = sh.run("set +e; shopt -u promptvars\r");
                assert_eq!(got[2], "133;D;0");
                // Without expansion in prompts the command is not known, and must not be made up.
                let got = sh.run("(exit 2)\r");
                assert_osc(&sh, got, &["133;C", "133;D;2", "2;~", "133;A", "133;B"]);
                let got = sh.run("\r");
                assert_osc(&sh, got, &PROMPT);
            }
        }

        /// A line that didn't go to the history must not be reported as the one before it.
        #[test]
        fn lines_kept_out_of_the_history() {
            for bash in shells("bash") {
                let home = Home::new();
                home.write(".bashrc", "PS1='$ '; HISTCONTROL=ignoreboth; HISTTIMEFORMAT='%F %T '");
                let mut sh = Shell::start(&home.integrated(&bash, &[]));
                sh.until("133;B");
                assert_eq!(sh.run("echo one\r")[1], "133;C;cmdline_url=echo%20one");
                assert_eq!(sh.run(" echo secret\r")[0], "133;C");
                assert_eq!(sh.run("HISTCONTROL=ignoredups\r")[1], "133;C;cmdline_url=HISTCONTROL%3Dignoredups");
                sh.run("echo dup\r");
                assert_eq!(sh.run("echo dup\r")[1], "133;C;cmdline_url=echo%20dup");
                assert_eq!(sh.run("set +o history\r")[1], "133;C;cmdline_url=set%20%2Bo%20history");
                assert_eq!(sh.run("echo hidden\r")[0], "133;C");
                // Too long to send whole, so not sent at all.
                sh.run("set -o history\r");
                sh.send(&format!("echo {}\r", "x".repeat(4000)));
                let got = sh.until("133;D;0");
                assert!(got.contains(&"133;C".into()) && !got.iter().any(|s| s.contains("cmdline_url")), "{got:?}");
            }
        }

        #[test]
        fn quiet_when_not_wanted() {
            for bash in shells("bash") {
                let home = Home::new();
                home.write(".bashrc", RC);
                let mut cmd = home.integrated(&bash, &[]);
                cmd.env.push(("ACCELA_NO_TITLE".into(), "1".into()));
                let mut sh = Shell::start(&cmd);
                let start = sh.until("133;B");
                assert!(start[0].starts_with("7;") && start[1..] == PROMPT, "{start:?}");
                assert_eq!(sh.run("true\r"), ["133;C;cmdline_url=true", "133;D;0", "133;A", "133;B"]);

                cmd.env.push(("TERM_PROGRAM".into(), "tmux".into()));
                let mut sh = Shell::start(&cmd);
                sh.send("declare -p | grep -c __accela; exit\r");
                assert_eq!(sh.finish().0, [""; 0]);
                assert_eq!(home.read("log"), "rc:accela\nrc:tmux\n");
            }
        }

        #[test]
        fn sourced_again_or_by_hand() {
            for bash in shells("bash") {
                let home = Home::new();
                let script = home.scripts.join("accela.bash");
                let source = format!(". '{}'\n", script.display());
                home.write(".bashrc", &format!("{RC}\n{source}{source}"));
                for cmd in [home.integrated(&bash, &[]), home.plain(&bash, &[])] {
                    let mut sh = Shell::start(&cmd);
                    let start = sh.until("133;B");
                    assert_eq!(start[1..], ["2;~", "133;A", "133;B"]);
                    assert_eq!(sh.run("true\r")[2..], ["133;D;0", "2;~", "133;A", "133;B"]);
                    assert!(!sh.transcript().contains("not found"), "{}", sh.transcript());
                }
            }
        }

        /// Exported prompts must not make other shells call functions they don't have.
        #[test]
        fn exported_prompts() {
            for bash in shells("bash") {
                let home = Home::new();
                home.write(".bashrc", "export PS1='> ' PS0='' PROMPT_COMMAND='pc=1'");
                let mut sh = Shell::start(&home.integrated(&bash, &[]));
                sh.until("133;B");
                sh.run("export PS1 PS0\r");
                sh.send("bash --norc\r");
                sh.until("133;C;cmdline_url=bash%20--norc");
                sh.send("echo in-$((40 + 2))\r");
                sh.wait_text("in-42");
                assert_eq!(sh.run("exit\r"), ["133;D;0", "2;~", "133;A", "133;B"]);
                assert!(!sh.transcript().contains("not found"), "{}", sh.transcript());
            }
        }

        /// Options, variables, aliases, functions, traps: the same as in a shell without us.
        #[test]
        fn same_state_as_without_us() {
            for bash in shells("bash") {
                for args in [&[][..], &["--login"][..]] {
                    let dump = |home: &Home, cmd: &Command| {
                        home.write(".bash_profile", ". ~/.bashrc");
                        home.write(
                            ".bashrc",
                            "PS1='$ '; declare -i n=5; alias ll=ls; shopt -s histappend; f() { :; }; (exit 3)",
                        );
                        let mut sh = Shell::start(cmd);
                        sh.send("{ echo \"$? $- $SHELLOPTS\"; declare -p; declare -F; shopt -p; set -o; alias; trap -p; env; } >dump 2>&1; echo dum''ped\r");
                        sh.wait_text("dumped");
                        home.read("dump").replace(home.root.to_str().unwrap(), "ROOT")
                    };
                    let (native, ours) = (Home::new(), Home::new());
                    let native = dump(&native, &native.plain(&bash, args));
                    let ours = dump(&ours, &ours.integrated(&bash, args));
                    let expected = |l: &&str| {
                        let volatile = [
                            "BASHPID",
                            "PPID",
                            "RANDOM",
                            "SRANDOM",
                            "EPOCH",
                            "SECONDS",
                            "HISTCMD",
                            "BASH_LINENO",
                            "_=",
                        ];
                        !l.contains("__accela") && !l.contains(" PS1=") && !volatile.iter().any(|v| l.contains(v))
                    };
                    // `declare -p` prints arrays bash fills in even if we look at them first.
                    let strip = |s: &str| s.lines().filter(expected).map(String::from).collect::<Vec<_>>();
                    assert_same(&strip(&native), &strip(&ours));
                    assert!(ours.starts_with("3 "), "$? of ~/.bashrc: {ours}");
                }
            }
        }
    }

    mod zsh {
        use super::*;

        const RC: &str = "echo rc >>~/log; PS1='%1~%# '; unsetopt prompt_cr prompt_sp\n";

        #[test]
        fn conversation() {
            for zsh in shells("zsh") {
                let home = Home::new();
                home.write(".zshenv", "echo env >>~/log");
                home.write(".zshrc", RC);
                let mut sh = super::conversation(&home, &home.integrated(&zsh, &["-i"]));

                let got = sh.run("for i in 1 2\rdo echo n$i\rdone\r");
                assert_eq!(got[0], "2;for i in 1 2");
                assert_eq!(got[1], format!("133;C;cmdline_url={}", encode("for i in 1 2\ndo echo n$i\ndone")));
                assert_eq!(got[2], "133;D;0");

                sh.send("zsh\r");
                sh.until("133;C;cmdline_url=zsh");
                sh.send("echo in-$((40 + 2)) $+functions[__accela_init] $+ACCELA_ZDOTDIR $+ZDOTDIR\r");
                sh.wait_text("in-42 0 0 0");
                let got = sh.run("exit 5\r");
                assert_osc(&sh, got, &["133;D;5", "2;~", "133;A", "133;B"]);
                assert_eq!(sh.run(&format!("echo {}\r", "x".repeat(4000)))[1], "133;C");

                sh.send("exec zsh\r");
                sh.send("echo in-$((40 + 3)); exit 9\r");
                let (rest, code) = sh.finish();
                assert_eq!((rest, code), (vec!["2;exec zsh".into(), "133;C;cmdline_url=exec%20zsh".into()], 9));
                assert_eq!(home.read("log"), "env\nrc\n".repeat(3));
            }
        }

        /// The files run in zsh's order and from the user's $ZDOTDIR, wherever that is set.
        #[test]
        fn startup_files() {
            for zsh in shells("zsh") {
                for (exported, in_zshenv) in [(false, false), (true, false), (false, true)] {
                    let home = Home::new();
                    let dir = if exported || in_zshenv { "zd/" } else { "" };
                    let set = if in_zshenv { "ZDOTDIR=~/zd" } else { "" };
                    home.write(
                        &format!("{}.zshenv", if exported { dir } else { "" }),
                        &format!("echo env:${{ZDOTDIR-unset}} >>~/log; {set}\nfalse"),
                    );
                    for file in ["zprofile", "zlogin", "zlogout"] {
                        home.write(&format!("{dir}.{file}"), &format!("echo {file} >>~/log"));
                    }
                    home.write(&format!("{dir}.zshrc"), "echo zshrc:$? >>~/log; PS1='$ '");
                    let mut cmd = home.integrated(&zsh, &["-l"]);
                    let zd = home.path("zd").to_str().unwrap().to_string();
                    if exported {
                        cmd.env.push(("ACCELA_ZDOTDIR".into(), zd.clone()));
                    }
                    let mut sh = Shell::start(&cmd);
                    sh.until("133;B");
                    let got = sh.run("echo ${ZDOTDIR-unset} ${(t)ZDOTDIR} >where\r");
                    assert_eq!(got[2..], ["133;D;0", "2;~", "133;A", "133;B"]);
                    sh.send("exit\r");
                    assert_eq!(sh.finish().1, 0);
                    let first = if exported { &zd } else { "unset" };
                    assert_eq!(home.read("log"), format!("env:{first}\nzprofile\nzshrc:0\nzlogin\nzlogout\n"));
                    let expected = match (exported, in_zshenv) {
                        (true, _) => format!("{zd} scalar-export\n"),
                        (_, true) => format!("{zd} scalar\n"),
                        _ => "unset\n".into(),
                    };
                    assert_eq!(home.read("where"), expected);
                }
            }
        }

        /// Themes that build the prompt in a hook, options that break careless scripts, and
        /// aliases in the way.
        #[test]
        fn hostile_setup() {
            for zsh in shells("zsh") {
                let home = Home::new();
                home.write(".zshenv", "alias builtin=false emulate=false local=false; alias -g print=false; setopt ksh_arrays sh_word_split no_unset\nsyntax error here (");
                home.write(
                    ".zshrc",
                    "theme() { PS1=\"[$?]%# \" }; precmd_functions+=(theme); precmd() { echo hook:$? }\n\
                     preexec() { echo pre:$1 }; setopt no_unset ksh_arrays warn_create_global nomatch",
                );
                let mut sh = Shell::start(&home.integrated(&zsh, &[]));
                let start = sh.until("133;B");
                assert_eq!(start[1..], ["2;~", "133;A", "133;B"]);
                let got = sh.run("(exit 6)\r");
                assert_eq!(got[1..], ["133;C;cmdline_url=%28exit%206%29", "133;D;6", "2;~", "133;A", "133;B"]);
                let text = sh.transcript();
                assert!(text.contains("pre:(exit 6)\r\n") && text.contains("hook:6\r\n"), "{text}");
                assert!(!text.contains("command not found") && !text.contains("not set"), "{text}");
                // The prompt is the user's while commands run.
                sh.run("\\print -r -- \"<$PS1>\" >ps1\r");
                assert_eq!(home.read("ps1"), "<[6]%# >\n");
                // A prompt that ends in a lone %, which means itself only at the end.
                sh.run("setopt no_ksh_arrays\r");
                sh.run("precmd_functions=(${precmd_functions:#theme}); PS1='100%'\r");
                sh.run("\r");
                assert!(sh.transcript().contains("133;A␇100%␛"), "{}", sh.transcript());
            }
        }

        #[test]
        fn quiet_when_not_wanted() {
            for zsh in shells("zsh") {
                let home = Home::new();
                home.write(".zshrc", RC);
                let mut cmd = home.integrated(&zsh, &[]);
                cmd.env.push(("ACCELA_NO_TITLE".into(), "1".into()));
                let mut sh = Shell::start(&cmd);
                assert_eq!(sh.until("133;B")[1..], PROMPT);
                assert_eq!(sh.run("true\r"), ["133;C;cmdline_url=true", "133;D;0", "133;A", "133;B"]);

                cmd.env.push(("TERM_PROGRAM".into(), "tmux".into()));
                let mut sh = Shell::start(&cmd);
                sh.send("typeset -m '*accela*' >vars; exit\r");
                assert_eq!(sh.finish().0, [""; 0]);
                assert_eq!((home.read("vars"), home.read("log")), (String::new(), "rc\nrc\n".into()));
            }
        }

        #[test]
        fn same_state_as_without_us() {
            for zsh in shells("zsh") {
                let dump = |home: &Home, cmd: &Command| {
                    home.write(".zshrc", "PS1='$ '; typeset -i n=5; alias ll=ls; setopt extended_glob; f() { : }");
                    let mut sh = Shell::start(cmd);
                    sh.send("{ setopt; typeset -p; alias; trap; zle -l; bindkey; print -l ${(ok)functions}; env } >dump 2>&1; echo dum''ped\r");
                    sh.wait_text("dumped");
                    home.read("dump").replace(home.root.to_str().unwrap(), "ROOT")
                };
                let (native, ours) = (Home::new(), Home::new());
                let native = dump(&native, &native.plain(&zsh, &[]));
                let ours = dump(&ours, &ours.integrated(&zsh, &[]));
                let strip = |s: &str| {
                    let volatile =
                        ["RANDOM", "SECONDS", "EPOCH", "TTY", "PPID", "HISTCMD", "_=", "funcstack", "-A functions"];
                    let keep = s.lines().filter(|l| !l.contains("__accela") && !volatile.iter().any(|v| l.contains(v)));
                    keep.map(String::from).collect::<Vec<_>>()
                };
                assert_same(&strip(&native), &strip(&ours));
            }
        }
    }

    mod fish {
        use super::*;

        /// fish >= 4 has marks of its own, with parameters, and repaints the prompt when it
        /// likes. Reduce both to what counts.
        fn normal(got: Vec<String>) -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            for s in got {
                let s = if s.starts_with("133;A;") { "133;A".into() } else { s };
                if s == "133;A" && out.ends_with(&PROMPT.map(String::from)) {
                    out.truncate(out.len() - 2);
                }
                out.push(s);
            }
            out
        }

        fn ran(line: &str, code: i32) -> [String; 4] {
            [format!("133;C;cmdline_url={}", encode(line)), format!("133;D;{code}"), "133;A".into(), "133;B".into()]
        }

        /// Run a line and return what it caused, skipping repaints that were still on their way.
        fn run(sh: &mut Shell, line: &str) -> Vec<String> {
            sh.send(&format!("{line}\r"));
            sh.wait("the end of the command", |new| osc(new).iter().any(|(s, _)| s.starts_with("133;D;")));
            let mut got = Vec::new();
            while !got.iter().any(|s: &String| s.starts_with("133;D;")) {
                got.extend(sh.until("133;B"));
            }
            let start = got.iter().position(|s| s.starts_with("133;C")).expect("133;C");
            normal(got.split_off(start))
        }

        #[test]
        fn conversation() {
            for fish in shells("fish") {
                let home = Home::new();
                home.write(".config/fish/config.fish", "echo rc >>~/log; set -g fish_greeting");
                home.write(
                    ".config/fish/functions/fish_prompt.fish",
                    "function fish_prompt; printf 'two lines [%s %s]\\n> \\n' $status \"$pipestatus\"; end",
                );
                let mut sh = Shell::start(&home.integrated(&fish, &["-i"]));
                let start = normal(sh.until("133;B"));
                let here = cwd_url(&start, &home.path(""));
                assert_eq!(start, [&*here, "133;A", "133;B"]);

                assert_eq!(run(&mut sh, "true"), ran("true", 0));
                assert_eq!(run(&mut sh, "false | true | sh -c 'exit 3'"), ran("false | true | sh -c 'exit 3'", 3));
                // The prompt sees the status of the command, and is printed as fish would.
                assert!(sh.transcript().contains("two lines [3 1 0 3]"), "{}", sh.transcript());
                assert!(sh.transcript().contains("> ␛]133;B␇"), "{}", sh.transcript());
                let line = "echo 'a;b' 100% \"ção ☃\" \\$HOME";
                assert_eq!(run(&mut sh, line), ran(line, 0));
                assert_eq!(run(&mut sh, "no-such-command-here"), ran("no-such-command-here", 127));
                // Nothing runs: no C, no D.
                sh.run("\r");
                sh.type_text("#");
                sh.run("\x03\x7f\r"); // fish 4 clears the line, fish 3 shows a new prompt
                let line = "echo one\necho two";
                sh.send("\x1b[200~echo one\necho two\x1b[201~"); // a paste isn't run
                assert_eq!(run(&mut sh, ""), ran(line, 0));
                assert_eq!(
                    osc(&sh.seen).iter().filter(|(s, _)| s.starts_with("133;D")).count(),
                    5,
                    "{}",
                    sh.transcript()
                );

                let got = run(&mut sh, "mkdir 'x é'; cd 'x é'");
                assert!(got.contains(&cwd_url(&got, &home.path("x é"))), "{got:?}");
                let got = run(&mut sh, "cd");
                assert!(got.contains(&here), "{got:?}");

                sh.send("exit 9\r");
                assert_eq!(sh.finish().1, 9);
                assert_eq!(home.read("log"), "rc\n");
            }
        }

        /// While a command runs, nothing shows that the prompt is wrapped: `funcsave` would
        /// otherwise write our function to the user's files.
        #[test]
        fn prompt_function_is_the_users() {
            for fish in shells("fish") {
                let home = Home::new();
                let prompt = |text: &str| format!("function fish_prompt\n    echo '{text}> '\nend\n");
                home.write(".config/fish/functions/fish_prompt.fish", &prompt("one"));
                let mut sh = Shell::start(&home.integrated(&fish, &[]));
                sh.until("133;B");
                run(&mut sh, "functions fish_prompt >body; functions -n | string match '*fish_prompt*' >names");
                assert!(home.read("body").contains("echo 'one> '") && !home.read("body").contains("133"));
                assert_eq!(home.read("names").split([',', '\n']).filter(|n| n.contains("fish_prompt")).count(), 1);
                // fish picks up edits to the file, and we don't get in the way of that.
                home.write("new", &prompt("two"));
                if !fish_is_older_than_path_builtin(&mut sh, &home) {
                    // Not in the same second: that is all the time stamp can tell.
                    run(&mut sh, "touch -d '+5 seconds' new; mv new ~/.config/fish/functions/fish_prompt.fish");
                    assert!(sh.transcript().contains("two> ␛]133;B"), "{}", sh.transcript());
                }
                run(&mut sh, "function fish_prompt; echo 'three> '; end");
                assert!(sh.transcript().contains("three> ␛]133;B"), "{}", sh.transcript());
            }
        }

        fn fish_is_older_than_path_builtin(sh: &mut Shell, home: &Home) -> bool {
            run(sh, "builtin -q path; echo $status >has-path");
            home.read("has-path") != "0\n"
        }

        #[test]
        fn data_dirs_are_restored() {
            for fish in shells("fish") {
                for user in [None, Some("/opt/share:/usr/local/share:/usr/share")] {
                    let home = Home::new();
                    let look = "set -q XDG_DATA_DIRS; and echo $XDG_DATA_DIRS >dirs; set | grep -e shell-integration -e ACCELA >leaks; exit";
                    let mut ours = home.integrated(&fish, &[]);
                    let mut native = home.plain(&fish, &[]);
                    if let Some(user) = user {
                        ours.env.retain(|(k, _)| !k.contains("DATA_DIRS"));
                        ours.env.push(("XDG_DATA_DIRS".into(), format!("{}:{user}", home.scripts.display())));
                        native.env.push(("XDG_DATA_DIRS".into(), user.into()));
                    }
                    let [ours, native] = [ours, native].map(|cmd| {
                        home.write("dirs", "unset");
                        let mut sh = Shell::start(&cmd);
                        sh.send(&format!("{look}\r"));
                        sh.finish();
                        assert_eq!(home.read("leaks"), "");
                        home.read("dirs")
                    });
                    assert_eq!(ours, native);
                    assert!(user.is_none_or(|u| ours.starts_with(u)), "{ours}");
                }
            }
        }

        #[test]
        fn same_state_as_without_us() {
            for fish in shells("fish") {
                let dump = |home: &Home, cmd: &Command| {
                    let mut sh = Shell::start(cmd);
                    sh.send("begin; set; bind; functions -na; env | sort; end >dump 2>&1; echo dum''ped\r");
                    sh.wait_text("dumped");
                    home.read("dump").replace(home.root.to_str().unwrap(), "ROOT")
                };
                let (native, ours) = (Home::new(), Home::new());
                let native = dump(&native, &native.plain(&fish, &[]));
                let ours = dump(&ours, &ours.integrated(&fish, &[]));
                let strip = |s: &str| {
                    let volatile = ["fish_pid", "last_pid", "CMD_DURATION", "history", "status_generation"];
                    let lines = s.lines().flat_map(|l| l.split(", ")).map(|l| l.trim_end_matches(','));
                    let keep = lines.filter(|l| !l.contains("__accela") && !volatile.iter().any(|v| l.contains(v)));
                    keep.map(String::from).collect::<Vec<_>>()
                };
                assert_same(&strip(&native), &strip(&ours));
            }
        }
    }

    /// What runs inside a WSL distribution, with `wsl.exe` left out: it only passes the
    /// arguments after `--exec` along.
    #[test]
    fn wsl_bootstrap() {
        use std::os::unix::fs::PermissionsExt;
        let home = Home::new();
        home.write("bin/wslpath", "#!/bin/sh\n[ \"$1 $2\" = \"-u $WINPATH\" ] && echo \"$UNIXPATH\"\n");
        home.write("bin/oddsh", "#!/bin/sh\necho \"odd $*\"\n");
        for exe in ["bin/wslpath", "bin/oddsh"] {
            std::fs::set_permissions(home.path(exe), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        home.write(".bash_profile", "PS1='$ '; echo profile:$ACCELA_BASH_INJECT:$ENV >>~/log");
        home.write(".zshrc", "PS1='$ '; echo zshrc:$ZDOTDIR >>~/log");
        home.write(".zlogin", "echo zlogin >>~/log");
        let args = ["-d", "Ubuntu", "--cd", "/home/me"].map(String::from);
        let injection = inject(ShellKind::Wsl, r"C:\Windows\System32\wsl.exe", &args, &home.scripts).unwrap();
        assert_eq!(injection.args[..5], ["-d", "Ubuntu", "--cd", "/home/me", "--exec"]);
        let path = format!("{}:{}", home.path("bin").display(), std::env::var("PATH").unwrap());
        // A path without `$`, which the bootstrap refuses to put into $ENV.
        let scripts = prepare(&home.path("state")).unwrap();
        let start = |shell: &str, scripts: &Path| {
            let mut cmd = home.command(&injection.args[5]);
            cmd.args = injection.args[6..].to_vec();
            cmd.env.extend(
                [
                    ("SHELL", shell),
                    ("PATH", &path),
                    ("WINPATH", injection.args.last().unwrap()),
                    ("UNIXPATH", scripts.to_str().unwrap()),
                ]
                .map(|(k, v)| (k.to_string(), v.to_string())),
            );
            Shell::start(&cmd)
        };
        let mut expected = String::new();
        for (shell, log) in [("bash", "profile::\n"), ("zsh", "zshrc:\nzlogin\n"), ("fish", "")] {
            for program in on_path(shell).iter() {
                let mut sh = start(program, &scripts);
                sh.until("133;B");
                sh.send("exit 3\r");
                assert_eq!(sh.finish().1, 3);
                expected += log;
                assert_eq!(home.read("log"), expected);
                // The scripts can't be reached (automount off, wslpath missing): still a login
                // shell.
                let mut sh = start(program, Path::new("/nonexistent"));
                sh.send("exit 4\r");
                let (seen, code) = sh.finish();
                assert_eq!(code, 4);
                assert!(shell == "fish" || !seen.iter().any(|s| s.starts_with("133")), "{seen:?}");
                expected += log;
                assert_eq!(home.read("log"), expected);
            }
        }
        // Shells we don't know, or that aren't there.
        let mut sh = start(home.path("bin/oddsh").to_str().unwrap(), &scripts);
        sh.wait_text("odd -l");
        let mut sh = start("/bin/gone", &scripts);
        sh.send("echo $((40 + 2)); exit 6\r");
        assert_eq!(sh.finish().1, 6);
    }
}

/// PowerShell, on whatever system it is installed.
mod powershell {
    use super::*;

    const PROFILE: &str = "
        Set-StrictMode -Version Latest
        $ErrorActionPreference = 'Stop'
        Add-Content log profile
        function prompt { $ok = $?; Write-Host -NoNewline \"[$ok]\"; '> ' }
    ";

    /// Only the marks and the directory: on Windows the console host in between decides when
    /// and how to pass a title on.
    fn marks(got: Vec<String>) -> Vec<String> {
        got.into_iter().filter(|s| !s.starts_with("2;")).collect()
    }

    fn encode_all(s: &str) -> String {
        encode(s).replace('/', "%2F")
    }

    fn check(program: &str) {
        let home = Home::new();
        let windows = program.to_ascii_lowercase().ends_with("powershell.exe");
        let mut cmd = home.integrated(program, &[]);
        cmd.env.push(("POWERSHELL_UPDATECHECK".into(), "Off".into()));
        if cfg!(unix) {
            home.write(".config/powershell/profile.ps1", PROFILE);
        } else {
            // The profile is found through the registry, not the environment: use its text.
            let load = cmd.args.pop().unwrap();
            cmd.args.pop();
            cmd.args.extend(["-NoProfile".into(), "-Command".into(), format!("{PROFILE}; {load}")]);
        }
        let mut sh = Shell::start(&cmd);
        let start = marks(sh.until("133;B"));
        assert!(start[0].starts_with("7;file://"), "{start:?}");
        assert!(start[0].ends_with(&encode("/joão home")), "{start:?}");
        assert_eq!(start[1..], PROMPT);

        let ran = |line: &str, code: i32| {
            [format!("133;C;cmdline_url={}", encode_all(line)), format!("133;D;{code}"), "133;A".into(), "133;B".into()]
        };
        let fail = if cfg!(windows) { "cmd /c exit 3" } else { "sh -c 'exit 3'" };
        assert_eq!(marks(sh.run("echo 'a;b' 100%\r")), ran("echo 'a;b' 100%", 0));
        assert_eq!(marks(sh.run(&format!("{fail}\r"))), ran(fail, 3));
        // An error of PowerShell's own, with the exit code of the last program still around.
        assert_eq!(marks(sh.run("gi nope\r")), ran("gi nope", 1));
        assert_eq!(marks(sh.run("\r")), PROMPT);
        sh.type_text("#"); // or a Ctrl+C this early would be lost
        assert_eq!(marks(sh.run("\x03")), PROMPT);
        assert!(sh.transcript().contains("[True]") && sh.transcript().contains("[False]"), "{}", sh.transcript());
        let line = "Set-Content e.txt $Error.Count; Set-Content h.txt ((Get-History).CommandLine -join '|'); mkdir 'x é' >$null; cd 'x é'";
        let got = marks(sh.run(&format!("{line}\r")));
        assert_eq!(got[..2], ran(line, 0)[..2]);
        assert!(got[2].starts_with("7;") && got[2].ends_with(&encode("home/x é")), "{got:?}");
        // Without us in the history. Our own commands leave nothing in $Error.
        assert_eq!(home.read("h.txt"), format!("echo 'a;b' 100%|{fail}|gi nope\n"));
        let errors: u32 = home.read("e.txt").trim().parse().unwrap();
        assert!((1..=2).contains(&errors), "{errors}"); // `Stop` adds a second record on 7
        sh.send("exit 9\r");
        assert_eq!(sh.finish().1, 9);
        assert!(windows || home.read("log") == "profile\n");
    }

    #[test]
    fn conversation() {
        for program in shells("pwsh") {
            check(&program);
        }
    }

    /// Constrained Language Mode refuses nearly everything we do: then we aren't there.
    #[cfg(unix)]
    #[test]
    fn constrained_language_mode() {
        for program in shells("pwsh") {
            let home = Home::new();
            home.write(
                ".config/powershell/profile.ps1",
                "$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'",
            );
            let mut cmd = home.integrated(&program, &[]);
            cmd.env.push(("POWERSHELL_UPDATECHECK".into(), "Off".into()));
            let mut sh = Shell::start(&cmd);
            sh.wait_text("> ");
            sh.send("echo in-$(40 + 2)\r");
            sh.wait_text("in-42");
            sh.send("exit 7\r");
            let (seen, code) = sh.finish();
            assert_eq!((code, seen.iter().filter(|s| s.starts_with("133")).count()), (7, 0));
        }
    }

    /// The version that comes with Windows, under the default execution policy.
    #[cfg(windows)]
    #[test]
    fn windows_powershell() {
        if super::windows::is_wine() {
            eprintln!("skipped: Wine's powershell.exe does nothing");
            return;
        }
        for program in shells("powershell") {
            check(&program);
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;

    pub fn is_wine() -> bool {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleHandleA(name: *const u8) -> *mut std::ffi::c_void;
            fn GetProcAddress(module: *mut std::ffi::c_void, name: *const u8) -> *mut std::ffi::c_void;
        }
        // Only Wine's ntdll exports this.
        unsafe {
            !GetProcAddress(GetModuleHandleA(c"ntdll.dll".as_ptr().cast()), c"wine_get_version".as_ptr().cast())
                .is_null()
        }
    }

    /// cmd prints its prompt to a pipe just the same, and no console host gets in between.
    #[test]
    fn command_prompt() {
        let home = Home::new();
        let program = std::env::var("ComSpec").unwrap();
        let injection = home.inject(&program, &["/d"]);
        // Wine's cmd starts by overwriting PROMPT, and only reads one line from a pipe.
        let set = if is_wine() { format!("prompt {}\r\n", injection.env[0].1) } else { String::new() };
        let mut child = std::process::Command::new(&program)
            .args(&injection.args)
            .envs(injection.env)
            .current_dir(&home.root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let script = format!("{set}mkdir sub\r\ncd sub\r\nexit 5\r\n");
        child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(is_wine() || out.status.code() == Some(5), "{:?}", out.status);
        let got: Vec<String> = osc(&out.stdout).into_iter().map(|(s, _)| s).collect();
        let prompt = |dir: &Path| ["133;D".into(), "133;A".into(), format!("9;9;{}", dir.display()), "133;B".into()];
        let (root, sub) = (home.root.clone(), home.root.join("sub"));
        let expected = [prompt(&root), prompt(&root), prompt(&sub)].concat();
        let expected = if is_wine() { &expected[..4] } else { &expected };
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(got, expected, "{text}");
        assert!(text.contains(&format!("{}>\x1b]133;B", root.display())), "{text}");
    }

    #[test]
    fn git_bash() {
        if is_wine() {
            return; // MSYS programs don't run there
        }
        let Some(profile) = accela_sys::profiles::discover().into_iter().find(|p| p.id == "git-bash") else {
            eprintln!("skipped: Git Bash is not installed");
            return;
        };
        let home = Home::new();
        home.write(".bash_profile", "echo profile >>~/log; PS1='$ '");
        let args: Vec<&str> = profile.args.iter().map(String::as_str).collect();
        let mut sh = Shell::start(&home.integrated(&profile.program, &args));
        let start = sh.until("133;B");
        let url = start.iter().find(|s| s.starts_with("7;")).unwrap();
        // The Windows path: /C:/Users/..., not /c/Users/...
        assert!(url.contains(":/") && url.ends_with(&encode("joão home")), "{url}");
        let got = sh.run("(exit 3)\r");
        let marks: Vec<&str> = got.iter().map(String::as_str).filter(|s| s.starts_with("133")).collect();
        assert_eq!(marks, ["133;C;cmdline_url=%28exit%203%29", "133;D;3", "133;A", "133;B"]);
        sh.send("exit 4\r");
        assert_eq!(sh.finish().1, 4);
        assert_eq!(home.read("log"), "profile\n");
    }
}
