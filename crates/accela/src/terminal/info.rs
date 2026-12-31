//! What a pane is about: the directory, the git branch, the program that's running. It
//! feeds the sidebar, the title bar and the session.

use super::{TerminalEvent, TerminalView};
use accela_sys::profiles::ShellKind;
use accela_sys::{git, paths, process};
use accela_vt::Progress;
use gpui::Context;
use std::path::PathBuf;
use std::time::Duration;

/// Wait for a burst of output to settle before looking at processes and git.
const PROBE_DELAY: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// Waiting at a prompt (or running just one program, as asked).
    #[default]
    Idle,
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentStatus {
    Working,
    Ready,
    Attention,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaneInfo {
    pub title: String,
    pub icon: &'static str,
    /// Native path, or the path on `host`.
    pub cwd: Option<String>,
    /// Set when the shell is on another machine.
    pub host: Option<String>,
    pub branch: Option<String>,
    pub status: Status,
    pub agent_status: Option<AgentStatus>,
    pub progress: Option<Progress>,
}

impl PaneInfo {
    /// Codex puts its activity before the project or thread title. When the spinner goes away
    /// and the title stays the same, Codex is ready for input again.
    fn read_codex_activity(&mut self, previous: &Self) {
        if self.icon != "agent-codex" {
            return;
        }
        let title = self.title.as_str();
        let (status, name) = if let Some(name) =
            title.strip_prefix(|c: char| "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏".contains(c)).and_then(|tail| tail.strip_prefix(' '))
        {
            (AgentStatus::Working, name)
        } else if let Some(name) =
            title.strip_prefix("[ ! ] Action Required").or_else(|| title.strip_prefix("[ . ] Action Required"))
        {
            (AgentStatus::Attention, name.trim_start_matches([' ', '|']))
        } else if previous.icon == self.icon && previous.title == title && previous.agent_status.is_some() {
            (AgentStatus::Ready, title)
        } else {
            return;
        };
        self.agent_status = Some(status);
        self.title = if name.is_empty() { "Codex".into() } else { name.into() };
    }

    /// The directory, if it's one on this machine.
    pub fn local_cwd(&self) -> Option<String> {
        self.cwd.clone().filter(|_| self.host.is_none())
    }

    pub fn path(&self) -> String {
        match &self.cwd {
            Some(p) if self.host.is_none() => paths::display_path(p),
            Some(p) => p.clone(),
            None => String::new(),
        }
    }

    /// A short name for where this is: the last part of the path.
    pub fn place(&self) -> String {
        let path = self.path();
        let last = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
        if last.is_empty() { path } else { last.to_string() }
    }

    /// The second line in the sidebar: what the title above it (`shown`) doesn't already say.
    pub fn subtitle(&self, shown: &str) -> String {
        let path = self.path();
        // The root keeps its separator: `C:` alone means something else.
        let parent = path.trim_end_matches(['/', '\\']).rfind(['/', '\\']).map(|i| {
            let root = i == 0 || path[..i].ends_with(':');
            &path[..if root { i + 1 } else { i }]
        });
        let rest = if shown == self.place() { parent.unwrap_or("") } else { &path };
        let path = paths::shorten_path(rest, 34);
        match &self.host {
            Some(h) => format!("{h}  {path}").trim_end().to_string(),
            None => path,
        }
    }
}

struct Probe {
    process: Option<process::Process>,
    git: Option<git::GitInfo>,
    cwd: Option<String>,
    /// Where the shell really is, when that isn't what was reported last.
    correction: Option<String>,
}

/// What the terminal believes, to be checked.
struct Belief {
    pid: u32,
    group: Option<u32>,
    /// The directory last reported, if it's on this machine.
    cwd: Option<String>,
    /// It was reported for another machine.
    remote: bool,
    /// The last one on this machine.
    fallback: Option<String>,
    /// The pane runs a shell on this machine, so what it starts can be seen from here.
    shell: bool,
    /// And the shell's own process moves with `cd`, which PowerShell's doesn't.
    follows: bool,
}

fn probe(b: Belief) -> Probe {
    let process = process::foreground(b.pid, b.group);
    let own = process::cwd(b.pid).map(|p| p.to_string_lossy().into_owned());
    // With the local shell at its prompt, the pane is on this machine, in the shell's
    // directory. An ssh that has ended leaves the remote one behind, and any program can
    // print one that was never true.
    let idle = process.is_none() && b.shell;
    let real = |p: &str| std::fs::canonicalize(p).ok();
    let correction = match (&b.cwd, &own) {
        _ if !idle => None,
        _ if b.remote => b.fallback.or_else(|| own.clone().filter(|_| b.follows)),
        (Some(cwd), Some(own)) if cfg!(unix) && b.follows => {
            real(cwd).zip(real(own)).filter(|(a, b)| a != b).map(|_| own.clone())
        }
        _ => None,
    };
    let dir = correction.clone().or(b.cwd.clone()).or(own.clone().filter(|_| !b.remote)).map(PathBuf::from);
    let git = dir.and_then(|d| git::info(&d));
    Probe { process, git, cwd: own.filter(|_| b.cwd.is_none()), correction }
}

fn hostname() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let name = std::env::var("COMPUTERNAME").ok();
        let name = name.or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok());
        name.map(|n| n.trim().to_string()).unwrap_or_default()
    })
    .clone()
}

pub(super) fn is_local(host: &str) -> bool {
    let short = |h: &str| h.split('.').next().unwrap_or("").to_lowercase();
    host.is_empty() || host == "localhost" || short(host) == short(&hostname())
}

/// The icon for a program, by name.
fn program_icon(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    let stem = name.rsplit_once('.').filter(|(_, ext)| matches!(*ext, "exe" | "cmd" | "bat" | "ps1"));
    Some(match stem.map_or(name.as_str(), |(stem, _)| stem) {
        "vim" | "nvim" | "vi" | "view" | "gvim" | "neovim" => "vim",
        "nano" | "micro" | "hx" | "helix" | "emacs" | "kak" => "pencil",
        "git" | "lazygit" | "tig" | "gh" | "gitui" | "jj" | "glab" => "git",
        "node" | "npm" | "npx" | "pnpm" | "yarn" | "bun" | "deno" | "vite" | "next" => "node",
        "python" | "python3" | "ipython" | "pip" | "uv" | "poetry" | "pytest" | "jupyter" => "python",
        "cargo" | "rustc" | "rustup" | "bacon" => "rust",
        "docker" | "podman" | "docker-compose" | "lazydocker" => "docker",
        "kubectl" | "k9s" | "helm" | "terraform" | "tofu" | "ansible" => "container",
        "ssh" | "mosh" | "mosh-client" | "sftp" | "scp" | "rsync" => "server",
        "claude" => "agent-claude",
        "codex" => "agent-codex",
        "opencode" => "agent-opencode",
        "gemini" => "agent-gemini",
        "copilot" => "agent-copilot",
        "goose" => "agent-goose",
        "grok" => "agent-grok",
        "amp" => "agent-amp",
        "aider" => "bot",
        "htop" | "btop" | "top" | "btm" | "glances" | "nvtop" | "ntop" => "activity",
        "psql" | "mysql" | "sqlite3" | "redis-cli" | "mongosh" | "pgcli" | "duckdb" => "database",
        "make" | "ninja" | "cmake" | "just" | "gradle" | "mvn" | "bazel" | "go" | "dotnet" | "msbuild" => "box",
        "apt" | "apt-get" | "dnf" | "pacman" | "yay" | "paru" | "brew" | "nix" | "winget" | "scoop" | "choco" => {
            "package"
        }
        "less" | "more" | "man" | "bat" | "cat" | "tail" => "file-text",
        "tmux" | "zellij" | "screen" => "columns",
        "wsl" => "linux",
        _ => return None,
    })
}

fn shell_icon(kind: ShellKind) -> &'static str {
    match kind {
        ShellKind::Fish => "fish",
        ShellKind::PowerShell => "powershell",
        ShellKind::Bash => "bash",
        ShellKind::Nushell => "nushell",
        ShellKind::Wsl => "linux",
        ShellKind::Zsh | ShellKind::Cmd | ShellKind::Other => "terminal",
    }
}

fn git_state(s: git::GitState) -> &'static str {
    match s {
        git::GitState::Rebasing => "rebasing",
        git::GitState::Merging => "merging",
        git::GitState::CherryPicking => "cherry-picking",
        git::GitState::Bisecting => "bisecting",
    }
}

/// The program a command line runs, skipping `sudo`, `env` and `VAR=value` prefixes.
fn program_of(command: &str) -> &str {
    let mut words = command.trim_start().trim_start_matches("& ").split_whitespace().skip_while(|w| {
        matches!(*w, "sudo" | "doas" | "env" | "time" | "nohup" | "exec" | "command" | "builtin")
            || w.split_once('=')
                .is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c == '_' || c.is_alphanumeric()))
    });
    let word = words.next().unwrap_or("").trim_matches(['"', '\'']);
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}

/// cmd.exe names its window after itself (`Administrator: C:\Windows\system32\cmd.exe`) and
/// appends ` - command` while one runs. Only the command says something.
fn without_cmd_name(title: &str) -> &str {
    let lower = title.to_ascii_lowercase();
    let Some(at) = lower.find("cmd.exe") else { return title };
    let ours = at == 0 || lower[..at].ends_with('\\');
    match &title[at + "cmd.exe".len()..] {
        "" if ours => "",
        rest if ours => rest.strip_prefix(" - ").map_or(title, str::trim),
        _ => title,
    }
}

impl TerminalView {
    pub(super) fn set_title(&mut self, t: String) {
        // Our own shell integration puts the command in the title while it runs; only a
        // title chosen by the program itself says something new.
        let t = match self.shell {
            ShellKind::Cmd => without_cmd_name(&t).to_string(),
            _ => t,
        };
        let running = self.term.running_command();
        let command = running.and_then(|b| b.command.as_deref());
        if running.is_some() && command != Some(t.as_str()) && !t.is_empty() {
            self.program_title = Some(t.clone());
        }
        self.shell_title = t;
    }

    pub(super) fn make_info(&self) -> PaneInfo {
        let host = self.term.cwd_host().filter(|h| !is_local(h)).map(str::to_string);
        let cwd = match self.term.cwd() {
            Some(c) if host.is_some() || !cfg!(windows) => Some(c.to_string()),
            // "C:/Users/me" → "C:\Users\me"; paths inside WSL stay as they are.
            Some(c) if c.starts_with('/') => Some(c.to_string()),
            Some(c) => Some(c.replace('/', "\\")),
            None => self.probed_cwd.clone().or_else(|| self.launch.cwd.clone()),
        };
        let mut info = PaneInfo { cwd, host, ..Default::default() };
        info.branch = self.git.as_ref().filter(|_| info.host.is_none()).map(|g| match g.state {
            Some(s) => format!("{} ({})", g.branch, git_state(s)),
            None => g.branch.clone(),
        });
        info.progress = self.term.progress();

        let block = self.term.running_command();
        let command = block.and_then(|b| b.command.as_deref()).filter(|c| !c.trim().is_empty());
        let process = self.process.as_ref().map(|p| p.name.as_str());
        // Without shell integration the process list is all there is to go by.
        let integrated = self.term.commands().len() > 0;
        let running = command.is_some() || block.is_some() || (!integrated && process.is_some());
        let program = process.or(command.map(program_of)).filter(|p| !p.is_empty());

        if let Some(cmd) = &self.launch.command {
            // One program, no shell: the pane is that program.
            let name = program_of(&cmd[0]).to_string();
            info.icon = program_icon(&name).unwrap_or("terminal");
            info.title = if self.shell_title.is_empty() { name } else { self.shell_title.clone() };
            info.read_codex_activity(&self.info);
            return info;
        }
        if running {
            info.status = Status::Running;
            info.icon =
                command.map(program_of).and_then(program_icon).or(program.and_then(program_icon)).unwrap_or("play");
            let title = self.program_title.as_deref().or(command.and_then(|c| c.lines().next())).or(program);
            info.title = title.unwrap_or_default().chars().take(120).collect();
            info.read_codex_activity(&self.info);
        }
        if info.title.is_empty() {
            info.icon = if info.host.is_some() { "server" } else { shell_icon(self.shell) };
            info.title = info.place();
            if info.title.is_empty() {
                let profile = self.launch.profile.as_ref().map(|p| p.name.clone());
                info.title = profile.unwrap_or_else(|| self.shell_title.clone());
            }
        }
        info
    }

    pub(super) fn refresh_info(&mut self, cx: &mut Context<Self>) {
        let info = self.make_info();
        if info != self.info {
            self.info = info;
            cx.emit(TerminalEvent::Info);
        }
    }

    /// Look at the processes and the git repository soon. Only ever caused by output or
    /// input, so an idle terminal does nothing at all.
    pub(super) fn schedule_probe(&mut self, cx: &mut Context<Self>) {
        if self.probe.is_some() {
            self.probe_again = true;
            return;
        }
        self.probe_again = false;
        self.probe = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PROBE_DELAY).await;
            let Ok(belief) = this.update(cx, |v, _| {
                // Anything from here on is news.
                v.probe_again = false;
                let remote = v.info.host.is_some();
                Belief {
                    pid: v.pty.process_id(),
                    group: v.pty.foreground_group(),
                    cwd: v.term.cwd().filter(|_| !remote).and(v.info.cwd.clone()),
                    remote,
                    fallback: v.local_cwd.clone(),
                    shell: v.launch.command.is_none() && !matches!(v.shell, ShellKind::Wsl | ShellKind::Other),
                    follows: matches!(v.shell, ShellKind::Bash | ShellKind::Zsh | ShellKind::Fish),
                }
            }) else {
                return;
            };
            let probe = cx.background_executor().spawn(async move { probe(belief) }).await;
            let _ = this.update(cx, |v, cx| {
                v.probe = None;
                v.process = probe.process;
                v.git = probe.git;
                v.probed_cwd = probe.cwd;
                if let Some(dir) = probe.correction.filter(|_| !v.probe_again) {
                    v.term.correct_cwd(Some(&dir));
                    v.local_cwd = Some(dir);
                }
                v.refresh_info(cx);
                if v.probe_again {
                    v.schedule_probe(cx);
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_exe_does_not_name_tabs_after_itself() {
        for (title, shown) in [
            (r"C:\Windows\system32\cmd.exe", ""),
            (r"Administrator: C:\Windows\system32\cmd.exe - echo  hi", "echo  hi"),
            (r"C:\WINDOWS\SYSTEM32\CMD.EXE - ping localhost", "ping localhost"),
            ("cmd.exe", ""),
            ("my server", "my server"),
            ("vim notes-on-cmd.exe", "vim notes-on-cmd.exe"),
        ] {
            assert_eq!(without_cmd_name(title), shown, "{title}");
        }
    }

    #[test]
    fn programs_are_found_in_command_lines() {
        for (cmd, program) in [
            ("nvim src/main.rs", "nvim"),
            ("sudo apt install x", "apt"),
            ("RUST_LOG=debug FOO=1 cargo run", "cargo"),
            ("/usr/bin/python3 manage.py", "python3"),
            ("\"C:\\Git\\git.exe\" status", "git.exe"),
            ("env A=b time make", "make"),
            ("", ""),
        ] {
            assert_eq!(program_of(cmd), program, "{cmd}");
        }
        assert_eq!(program_icon("git.exe"), Some("git"));
        assert_eq!(program_icon(program_of(r"& C:\bin\Claude.CMD --continue")), Some("agent-claude"));
        assert_eq!(program_icon("CODEX.EXE"), Some("agent-codex"));
        assert_eq!(program_icon("opencode"), Some("agent-opencode"));
    }

    #[test]
    fn every_icon_exists() {
        for name in [
            "vim", "nano", "git", "npm", "pip", "cargo", "docker", "k9s", "ssh", "claude", "codex", "opencode",
            "gemini", "copilot", "goose", "grok", "amp", "aider", "top", "psql", "make", "apt", "man", "tmux", "wsl",
        ] {
            assert!(crate::assets::has_icon(program_icon(name).unwrap()), "{name}");
        }
        for icon in ["play", "server", "terminal", "fish", "powershell", "bash", "nushell", "linux"] {
            assert!(crate::assets::has_icon(icon), "{icon}");
        }
    }

    #[test]
    fn codex_spinner_gives_way_to_ready() {
        let info = |title: &str| PaneInfo { icon: "agent-codex", title: title.into(), ..Default::default() };
        let mut working = info("⠋ accela");
        working.read_codex_activity(&info("accela"));
        assert_eq!(working.agent_status, Some(AgentStatus::Working));
        assert_eq!(working.title, "accela");
        let mut ready = info("accela");
        ready.read_codex_activity(&working);
        assert_eq!(ready.agent_status, Some(AgentStatus::Ready));
        let mut attention = info("[ ! ] Action Required | accela");
        attention.read_codex_activity(&working);
        assert_eq!(attention.agent_status, Some(AgentStatus::Attention));
        assert_eq!(attention.title, "accela");
    }

    #[test]
    fn places() {
        let at = |cwd: &str| PaneInfo { cwd: Some(cwd.into()), ..Default::default() };
        assert_eq!(at("/srv/www/site").place(), "site");
        assert_eq!(at("/").place(), "/");
        let remote = PaneInfo { host: Some("db1".into()), ..at("/var/lib") };
        assert_eq!(remote.local_cwd(), None, "a remote path means nothing here");
        assert_eq!(remote.subtitle(&remote.title), "db1  /var/lib");
        let idle = PaneInfo { title: "site".into(), ..at("/srv/www/site") };
        assert_eq!(idle.subtitle(&idle.title), "/srv/www", "the title already says the rest");
        assert_eq!(idle.subtitle("server logs"), "/srv/www/site", "a name of its own says nothing about where");
        let root = PaneInfo { title: "/".into(), ..at("/") };
        assert_eq!(root.subtitle(&root.title), "");
        let windows = PaneInfo { title: "Windows".into(), cwd: Some(r"C:\Windows".into()), ..Default::default() };
        assert_eq!(windows.subtitle(&windows.title), r"C:\");
        assert!(is_local("localhost") && is_local("") && is_local(&hostname()));
        assert!(!is_local("some-other-machine.example"));
    }
}
