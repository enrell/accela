//! The shells of this machine, and how to start each one in a given directory.
//!
//! Only files, environment variables and (on Windows) the registry are looked at. No program
//! is run: `wsl.exe --list` alone can take seconds, because it may have to boot a VM.

use std::path::{Path, PathBuf};

/// Which family a shell belongs to: what integration it gets and how it takes a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
    /// PowerShell 7 (`pwsh`) and Windows PowerShell.
    PowerShell,
    Cmd,
    Nushell,
    /// `wsl.exe`, whatever shell the distribution uses.
    Wsl,
    Other,
}

impl ShellKind {
    /// The kind of a program, going by its file name: `/bin/bash`, `-zsh`, `C:\...\pwsh.exe`.
    pub fn from_program(program: &str) -> Self {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program).to_ascii_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        let name = name.strip_prefix('-').unwrap_or(name);
        // Side by side versions: bash-5.2, zsh-5.9, pwsh-preview.
        let base = match name.split_once('-') {
            Some((base, v)) if v == "preview" || v.starts_with(|c: char| c.is_ascii_digit()) => base,
            _ => name,
        };
        match base {
            "bash" => Self::Bash,
            "zsh" => Self::Zsh,
            "fish" => Self::Fish,
            "pwsh" | "powershell" => Self::PowerShell,
            "cmd" => Self::Cmd,
            "nu" | "nushell" => Self::Nushell,
            "wsl" => Self::Wsl,
            _ => Self::Other,
        }
    }

    /// A name for people.
    pub fn label(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::PowerShell => "PowerShell",
            Self::Cmd => "Command Prompt",
            Self::Nushell => "Nushell",
            Self::Wsl => "WSL",
            Self::Other => "shell",
        }
    }
}

/// A shell to offer in the "new tab" menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// Stable and unique: `zsh`, `pwsh`, `wsl-ubuntu`. Used in the config and in saved sessions.
    pub id: String,
    /// Shown to people: "zsh", "PowerShell 7", "Ubuntu (WSL)".
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub kind: ShellKind,
}

/// Every shell found, the best default first. Each one existed a moment ago; the list is only
/// empty on a system without even `/bin/sh`.
pub fn discover() -> Vec<Profile> {
    let mut list = platform::discover();
    // Two things can end up with the same slug ("Ubuntu" and "ubuntu"): number the later ones.
    for i in 1..list.len() {
        let base = list[i].id.clone();
        let mut n = 2;
        while list[..i].iter().any(|p| p.id == list[i].id) {
            list[i].id = format!("{base}-{n}");
            n += 1;
        }
    }
    list
}

/// What to spawn for `profile` in the directory `cwd`: the program, its arguments and the
/// working directory for the process.
///
/// `cwd` is what the shell reported or what was saved, so it may be gone: that means the home
/// directory. For WSL it may be a path inside the distribution, which only `wsl.exe` can resolve.
pub fn command_for(profile: &Profile, cwd: Option<&str>) -> (String, Vec<String>, Option<PathBuf>) {
    let mut args = profile.args.clone();
    let cwd = cwd.map(native_path);
    let cwd = cwd.as_deref().filter(|c| !c.is_empty());
    if profile.kind == ShellKind::Wsl {
        let inside = cwd.and_then(|c| linux_path(c, &args));
        let native = cwd.filter(|_| inside.is_none()).and_then(existing_dir);
        if native.is_none() {
            args.extend(["--cd".into(), inside.unwrap_or_else(|| "~".into())]);
        }
        return (profile.program.clone(), args, native.or_else(std::env::home_dir));
    }
    (profile.program.clone(), args, cwd.and_then(existing_dir).or_else(std::env::home_dir))
}

/// Not on another machine: `path` may come from a program's output, and asking whether it
/// exists would already contact the server (and block for as long as that takes).
fn existing_dir(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    (path.is_absolute() && !crate::git::is_remote(path) && path.is_dir()).then(|| path.to_path_buf())
}

/// OSC 7 URLs say `/C:/Users/me` where Windows says `C:\Users\me`.
fn native_path(path: &str) -> String {
    let drive = |p: &str| p.len() >= 2 && p.as_bytes()[0].is_ascii_alphabetic() && p.as_bytes()[1] == b':';
    let bare = path.strip_prefix('/').filter(|p| drive(p)).unwrap_or(path);
    match cfg!(windows) && drive(bare) {
        true => bare.replace('/', "\\"),
        false => path.to_string(),
    }
}

/// `path` as seen from inside the distribution that `args` start, if it is one of its paths.
fn linux_path(path: &str, args: &[String]) -> Option<String> {
    if path.starts_with('/') && !path.starts_with("//") {
        return Some(path.to_string());
    }
    // \\wsl.localhost\Ubuntu\home\me. Asking Windows about it could boot the distribution.
    let path = path.replace('/', "\\");
    let mut parts = path.strip_prefix("\\\\")?.splitn(3, '\\');
    let host = parts.next()?.to_ascii_lowercase();
    let name = parts.next()?;
    let ours = args.iter().skip_while(|a| *a != "-d").nth(1)?;
    let same = matches!(host.as_str(), "wsl$" | "wsl.localhost") && name.eq_ignore_ascii_case(ours);
    same.then(|| format!("/{}", parts.next().unwrap_or("").replace('\\', "/")))
}

/// Lowercase letters, digits and single dashes.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(out.trim_end_matches('-').len());
    if out.is_empty() { "shell".into() } else { out }
}

/// Whether the distribution (the default one if `None`) still has to ask for a user name and
/// password, which it only does the first time it is started without a command.
#[cfg(windows)]
pub(crate) fn wsl_needs_setup(distribution: Option<&str>) -> bool {
    platform::wsl_needs_setup(platform::LXSS, distribution)
}
#[cfg(not(windows))]
pub(crate) fn wsl_needs_setup(_: Option<&str>) -> bool {
    false
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::ffi::{CString, OsStr};
    use std::io::Read;
    use std::os::unix::ffi::OsStrExt;

    /// Found in /etc/shells or in $SHELL, but not something to open a tab with.
    const NOT_SHELLS: [&str; 16] = [
        "nologin",
        "false",
        "true",
        "sync",
        "halt",
        "shutdown",
        "git-shell",
        "tmux",
        "screen",
        "zellij",
        "byobu",
        "rbash",
        "rksh",
        "rzsh",
        "scponly",
        "systemd-home-fallback-shell",
    ];
    /// Often installed without being listed in /etc/shells.
    const WELL_KNOWN: [&str; 7] = ["zsh", "fish", "bash", "nu", "pwsh", "elvish", "xonsh"];

    pub fn discover() -> Vec<Profile> {
        let mut etc_shells = String::new();
        if let Ok(f) = std::fs::File::open("/etc/shells") {
            let _ = f.take(64 << 10).read_to_string(&mut etc_shells);
        }
        find(std::env::var("SHELL").ok().as_deref(), &etc_shells, std::env::var_os("PATH").as_deref())
    }

    pub(super) fn find(shell: Option<&str>, etc_shells: &str, path: Option<&OsStr>) -> Vec<Profile> {
        let dirs: Vec<PathBuf> =
            path.map(|p| std::env::split_paths(p).filter(|d| d.is_absolute()).collect()).unwrap_or_default();
        let on_path = |name: &str| {
            dirs.iter()
                .map(|d| d.join(name))
                .find(|p| is_executable(p))
                .and_then(|p| p.into_os_string().into_string().ok())
        };
        let mut candidates: Vec<String> = Vec::new();
        candidates.extend(shell.and_then(|s| if s.contains('/') { Some(s.to_string()) } else { on_path(s) }));
        let listed =
            etc_shells.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| l.starts_with('/'));
        // `sh` is a name of another shell nearly everywhere, and rarely what people want.
        let (plain, listed): (Vec<_>, Vec<_>) = listed.partition(|l| is_sh(file_name(l)));
        candidates.extend(listed.into_iter().map(String::from));
        candidates.extend(WELL_KNOWN.iter().filter_map(|n| on_path(n)));
        candidates.extend(plain.into_iter().map(String::from));
        candidates.push("/bin/sh".into());

        let mut found: Vec<(PathBuf, Profile)> = Vec::new();
        for program in candidates {
            let name = file_name(&program);
            if NOT_SHELLS.contains(&name) || !is_executable(Path::new(&program)) {
                continue;
            }
            let Ok(real) = Path::new(&program).canonicalize() else { continue };
            // /bin/bash and /usr/bin/bash are one, and so are zsh and zsh-5.9. When `sh` is a
            // link to bash, `sh` is the redundant one, unless it is the user's own choice.
            let duplicate = |(r, p): &(PathBuf, Profile)| {
                file_name(&p.program) == name || (*r == real && (is_sh(name) || !is_sh(file_name(&p.program))))
            };
            if found.iter().any(duplicate) {
                continue;
            }
            let kind = ShellKind::from_program(name);
            let name = match kind {
                ShellKind::PowerShell | ShellKind::Nushell => kind.label().to_string(),
                _ => name.to_string(),
            };
            found.push((real, Profile { id: slug(file_name(&program)), name, program, args: Vec::new(), kind }));
        }
        found.into_iter().map(|(_, p)| p).collect()
    }

    fn is_sh(name: &str) -> bool {
        matches!(name, "sh" | "dash" | "ash")
    }

    fn file_name(path: &str) -> &str {
        path.rsplit('/').next().unwrap_or(path)
    }

    fn is_executable(path: &Path) -> bool {
        let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return false };
        path.is_file() && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };

    pub const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";

    type Var<'a> = &'a dyn Fn(&str) -> Option<PathBuf>;

    pub fn discover() -> Vec<Profile> {
        find(&|name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from), LXSS)
    }

    fn profile(id: &str, name: &str, program: &Path, args: &[&str], kind: ShellKind) -> Option<Profile> {
        let args = args.iter().map(|a| a.to_string()).collect();
        Some(Profile { id: id.into(), name: name.into(), program: program.to_str()?.into(), args, kind })
    }

    pub(super) fn find(var: Var, lxss: &str) -> Vec<Profile> {
        let mut list: Vec<Option<Profile>> = Vec::new();
        let system = var("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()).join("System32");
        // Network directories in PATH can block for as long as the server takes to time out.
        let path: Vec<PathBuf> = var("PATH")
            .map(|p| std::env::split_paths(&p).filter(|d| d.is_absolute() && !d.starts_with(r"\\")).collect())
            .unwrap_or_default();
        let on_path = |exe: &str| path.iter().map(|d| d.join(exe)).find(|p| exists(p));

        let (stable, preview) = powershell(var, on_path("pwsh.exe"));
        if let Some(p) = &stable {
            list.push(profile("pwsh", &format!("PowerShell {}", major_version(p)), p, &[], ShellKind::PowerShell));
        }
        if let Some(p) = &preview {
            let name = format!("PowerShell {} Preview", major_version(p));
            list.push(profile("pwsh-preview", &name, p, &[], ShellKind::PowerShell));
        }
        let windows_powershell = Some(system.join(r"WindowsPowerShell\v1.0\powershell.exe")).filter(|p| exists(p));
        if let Some(p) = &windows_powershell {
            list.push(profile("windows-powershell", "Windows PowerShell", p, &[], ShellKind::PowerShell));
        }
        // %ComSpec% can be set to something else entirely.
        let comspec = var("ComSpec").filter(|p| p.is_absolute() && exists(p));
        let comspec = comspec.filter(|p| p.to_str().is_some_and(|p| ShellKind::from_program(p) == ShellKind::Cmd));
        let cmd = comspec.or_else(|| Some(system.join("cmd.exe")).filter(|p| exists(p)));
        if let Some(p) = &cmd {
            list.push(profile("cmd", "Command Prompt", p, &[], ShellKind::Cmd));
        }
        if let Some(p) = git_bash(var, on_path("git.exe")) {
            list.push(profile("git-bash", "Git Bash", &p, &["--login", "-i"], ShellKind::Bash));
        }
        if let Some(p) = nushell(var, on_path("nu.exe")) {
            list.push(profile("nushell", "Nushell", &p, &[], ShellKind::Nushell));
        }
        let wsl = system.join("wsl.exe");
        if exists(&wsl) {
            for name in distributions(lxss) {
                let id = format!("wsl-{}", slug(&name));
                list.push(profile(&id, &format!("{name} (WSL)"), &wsl, &["-d", &name], ShellKind::Wsl));
            }
        }
        list.extend(visual_studio(var, cmd.as_deref(), stable.as_deref().or(windows_powershell.as_deref())));
        list.into_iter().flatten().collect()
    }

    /// Whether there is something to run at `path`. Store aliases (`WindowsApps\pwsh.exe`) are
    /// reparse points that can be run but not opened, so don't follow the link.
    fn exists(path: &Path) -> bool {
        path.symlink_metadata().is_ok_and(|m| !m.is_dir())
    }

    /// PowerShell 7, stable and preview. The one on PATH is the user's choice.
    fn powershell(var: Var, on_path: Option<PathBuf>) -> (Option<PathBuf>, Option<PathBuf>) {
        let mut found: Vec<PathBuf> = on_path.into_iter().collect();
        if let Some(dir) = var("ProgramFiles").map(|p| p.join("PowerShell")) {
            let mut versions = subdirs(&dir);
            versions.sort_by_key(|v| std::cmp::Reverse(number(v)));
            found.extend(versions.iter().map(|v| dir.join(v).join("pwsh.exe")).filter(|p| exists(p)));
        }
        if let Some(apps) = var("LOCALAPPDATA").map(|p| p.join(r"Microsoft\WindowsApps")) {
            found.extend(["pwsh.exe", "pwsh-preview.exe"].iter().map(|e| apps.join(e)).filter(|p| exists(p)));
        }
        let is_preview = |p: &&PathBuf| p.to_string_lossy().to_ascii_lowercase().contains("preview");
        (found.iter().find(|p| !is_preview(p)).cloned(), found.iter().find(is_preview).cloned())
    }

    /// From `...\PowerShell\7\pwsh.exe`. Other locations don't say: Store alias, scoop, dotnet.
    fn major_version(pwsh: &Path) -> u32 {
        let dir = pwsh.parent().and_then(Path::file_name).and_then(|n| n.to_str()).unwrap_or("");
        match number(dir) {
            n @ 6..=99 => n,
            _ => 7,
        }
    }

    fn number(s: &str) -> u32 {
        let digits = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        s[..digits].parse().unwrap_or(0)
    }

    /// Never `bash.exe` from PATH: that one is likely to be WSL's.
    fn git_bash(var: Var, git: Option<PathBuf>) -> Option<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        for (hive, key) in [
            (HKEY_CURRENT_USER, r"SOFTWARE\GitForWindows"),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\GitForWindows"),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\GitForWindows"),
        ] {
            roots.extend(Key::open(hive, key).and_then(|k| k.string("InstallPath")).map(PathBuf::from));
        }
        // ...\Git\cmd\git.exe
        roots.extend(git.and_then(|g| Some(g.parent()?.parent()?.to_path_buf())));
        for (base, dir) in [
            ("ProgramFiles", "Git"),
            ("ProgramFiles(x86)", "Git"),
            ("LOCALAPPDATA", r"Programs\Git"),
            ("USERPROFILE", r"scoop\apps\git\current"),
        ] {
            roots.extend(var(base).map(|b| b.join(dir)));
        }
        // bin\bash.exe sets up the environment and starts usr\bin\bash.exe.
        roots.into_iter().map(|r| r.join(r"bin\bash.exe")).find(|p| p.is_absolute() && exists(p))
    }

    fn nushell(var: Var, on_path: Option<PathBuf>) -> Option<PathBuf> {
        let usual = [
            ("LOCALAPPDATA", r"Programs\nu\bin\nu.exe"),
            ("ProgramFiles", r"nu\bin\nu.exe"),
            ("USERPROFILE", r".cargo\bin\nu.exe"),
        ];
        on_path.or_else(|| usual.iter().filter_map(|(base, p)| Some(var(base)?.join(p))).find(|p| exists(p)))
    }

    /// Names of the installed distributions, the default one first.
    fn distributions(lxss: &str) -> Vec<String> {
        const INSTALLED: u32 = 1;
        let Some(root) = Key::open(HKEY_CURRENT_USER, lxss) else { return Vec::new() };
        let default = root.string("DefaultDistribution");
        let mut list = Vec::new();
        for id in root.subkeys() {
            let Some(key) = Key::open(HKEY_CURRENT_USER, &format!(r"{lxss}\{id}")) else { continue };
            let Some(name) = key.string("DistributionName") else { continue };
            // They belong to a program, have no shell worth opening, or only half exist.
            let internal = ["docker-desktop", "rancher-desktop", "podman-"]
                .iter()
                .any(|p| name.to_ascii_lowercase().starts_with(p));
            if !internal && key.dword("State").unwrap_or(INSTALLED) == INSTALLED {
                list.push((default.as_deref() != Some(&*id), name));
            }
        }
        list.sort();
        list.into_iter().map(|(_, name)| name).collect()
    }

    pub fn wsl_needs_setup(lxss: &str, distribution: Option<&str>) -> bool {
        let Some(root) = Key::open(HKEY_CURRENT_USER, lxss) else { return false };
        let default = root.string("DefaultDistribution");
        root.subkeys().iter().any(|id| {
            let Some(key) = Key::open(HKEY_CURRENT_USER, &format!(r"{lxss}\{id}")) else { return false };
            let asked = match distribution {
                Some(d) => key.string("DistributionName").is_some_and(|n| n.eq_ignore_ascii_case(d)),
                None => default.as_deref() == Some(id),
            };
            asked && key.dword("RunOOBE").unwrap_or(0) != 0
        })
    }

    /// The developer prompts of every Visual Studio, newest first.
    fn visual_studio(var: Var, cmd: Option<&Path>, powershell: Option<&Path>) -> Vec<Option<Profile>> {
        let mut found: Vec<(u32, String, PathBuf)> = Vec::new();
        for base in ["ProgramFiles", "ProgramFiles(x86)"] {
            let Some(root) = var(base).map(|p| p.join("Microsoft Visual Studio")) else { continue };
            for release in subdirs(&root) {
                // 2017, 2019, 2022, and since then the version number: 18 is Visual Studio 2026.
                let year = match number(&release) {
                    18 => 2026,
                    n => n,
                };
                for edition in if year > 2016 { subdirs(&root.join(&release)) } else { Vec::new() } {
                    found.push((year, edition.clone(), root.join(&release).join(edition)));
                }
            }
        }
        found.sort_by_key(|(year, ..)| std::cmp::Reverse(*year));
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let flags = [format!("-arch={arch}"), format!("-host_arch={arch}")];
        let mut list = Vec::new();
        for (year, edition, root) in found {
            let Some(path) = root.to_str() else { continue };
            let id = format!("vs-{year}-{}", slug(&edition));
            let suffix = format!("for VS {year} {edition}");
            let script = root.join(r"Common7\Tools\VsDevCmd.bat");
            if let Some(cmd) = cmd.filter(|_| exists(&script)) {
                // `call` first: cmd drops the quotes of a command line that starts with one.
                let args =
                    ["/k", "call", &script.to_string_lossy(), "-startdir=none", &flags[0], &flags[1]].map(String::from);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                list.push(profile(
                    &format!("{id}-cmd"),
                    &format!("Developer Command Prompt {suffix}"),
                    cmd,
                    &args,
                    ShellKind::Cmd,
                ));
            }
            let module = root.join(r"Common7\Tools\Microsoft.VisualStudio.DevShell.dll");
            if let Some(powershell) = powershell.filter(|_| exists(&module)) {
                // Not Launch-VsDevShell.ps1, which the default execution policy refuses to run.
                let enter = format!(
                    "Import-Module '{}'; Enter-VsDevShell -VsInstallPath '{}' -SkipAutomaticLocation -DevCmdArguments '{}'",
                    module.to_string_lossy().replace('\'', "''"),
                    path.replace('\'', "''"),
                    flags.join(" ")
                );
                let args = ["-NoExit", "-Command", &enter];
                let name = format!("Developer PowerShell {suffix}");
                list.push(profile(&format!("{id}-powershell"), &name, powershell, &args, ShellKind::PowerShell));
            }
        }
        list
    }

    fn subdirs(dir: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let dirs = entries.flatten().take(64).filter(|e| e.file_type().is_ok_and(|t| t.is_dir()));
        let mut names: Vec<String> = dirs.filter_map(|e| e.file_name().into_string().ok()).collect();
        names.sort();
        names
    }

    /// An open registry key.
    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            unsafe { RegCloseKey(self.0) };
        }
    }

    impl Key {
        fn open(hive: HKEY, path: &str) -> Option<Self> {
            let path = wide(path);
            let mut key: HKEY = std::ptr::null_mut();
            let r = unsafe { RegOpenKeyExW(hive, path.as_ptr(), 0, KEY_READ, &mut key) };
            (r == ERROR_SUCCESS).then_some(Self(key))
        }

        /// A string value of a reasonable length.
        fn string(&self, name: &str) -> Option<String> {
            let mut buf = [0u16; 1024];
            let mut size = size_of_val(&buf) as u32;
            let (name, data) = (wide(name), buf.as_mut_ptr().cast());
            // RegGetValueW checks the type and always terminates the string.
            let null = std::ptr::null_mut();
            let r =
                unsafe { RegGetValueW(self.0, std::ptr::null(), name.as_ptr(), RRF_RT_REG_SZ, null, data, &mut size) };
            let text = String::from_utf16(buf.split(|&c| c == 0).next()?).ok()?;
            (r == ERROR_SUCCESS && !text.is_empty()).then_some(text)
        }

        fn dword(&self, name: &str) -> Option<u32> {
            let (mut value, mut size) = (0u32, 4u32);
            let (name, data) = (wide(name), (&raw mut value).cast());
            let null = std::ptr::null_mut();
            let r = unsafe {
                RegGetValueW(self.0, std::ptr::null(), name.as_ptr(), RRF_RT_REG_DWORD, null, data, &mut size)
            };
            (r == ERROR_SUCCESS).then_some(value)
        }

        fn subkeys(&self) -> Vec<String> {
            let mut names = Vec::new();
            for i in 0..256 {
                let mut buf = [0u16; 256]; // the longest name Windows allows, plus the terminator
                let mut len = buf.len() as u32;
                let (none, null) = (std::ptr::null(), std::ptr::null_mut());
                let buf_ptr = buf.as_mut_ptr();
                let r =
                    unsafe { RegEnumKeyExW(self.0, i, buf_ptr, &mut len, none, null, &mut 0, std::ptr::null_mut()) };
                if r != ERROR_SUCCESS {
                    break;
                }
                names.extend(String::from_utf16(&buf[..len as usize]).ok());
            }
            names
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory that is removed when the test ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("accela-profiles-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// An executable file, with its directories.
        fn exe(&self, path: &str) -> PathBuf {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn profile(kind: ShellKind, args: &[&str]) -> Profile {
        let args = args.iter().map(|a| a.to_string()).collect();
        Profile { id: "x".into(), name: "x".into(), program: "x".into(), args, kind }
    }

    #[test]
    fn kind_from_program() {
        for (program, kind) in [
            ("/bin/bash", ShellKind::Bash),
            ("-zsh", ShellKind::Zsh),
            ("fish", ShellKind::Fish),
            (r"C:\Program Files\PowerShell\7\pwsh.exe", ShellKind::PowerShell),
            ("C:/Windows/System32/WindowsPowerShell/v1.0/POWERSHELL.EXE", ShellKind::PowerShell),
            (r"C:\WINDOWS\system32\cmd.exe", ShellKind::Cmd),
            ("nu.exe", ShellKind::Nushell),
            (r"C:\Windows\System32\wsl.exe", ShellKind::Wsl),
            ("/usr/local/bin/bash-5.2", ShellKind::Bash),
            ("pwsh-preview", ShellKind::PowerShell),
            ("/bin/sh", ShellKind::Other),
            ("git-shell", ShellKind::Other),
            ("bash-completion", ShellKind::Other),
            ("bashful", ShellKind::Other),
            ("", ShellKind::Other),
            ("/", ShellKind::Other),
            ("-", ShellKind::Other),
        ] {
            assert_eq!(ShellKind::from_program(program), kind, "{program:?}");
        }
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Ubuntu-24.04"), "ubuntu-24-04");
        assert_eq!(slug("  My  Distro! "), "my-distro");
        assert_eq!(slug("Área"), "área");
        assert_eq!(slug("***"), "shell");
    }

    #[test]
    fn discovered_profiles_are_usable_and_unique() {
        let list = discover();
        assert!(!list.is_empty());
        for (i, p) in list.iter().enumerate() {
            assert!(Path::new(&p.program).symlink_metadata().is_ok(), "{p:?}");
            assert!(!p.id.is_empty() && !p.name.is_empty());
            assert!(list[..i].iter().all(|q| q.id != p.id && q.name != p.name), "duplicate {p:?} in {list:#?}");
        }
        let start = std::time::Instant::now();
        for _ in 0..10 {
            discover();
        }
        eprintln!("{list:#?}\ndiscover: {:?}", start.elapsed() / 10);
    }

    #[test]
    fn command_in_a_directory_or_at_home() {
        let home = std::env::home_dir();
        let tmp = TempDir::new("cwd");
        let dir = tmp.0.to_str().unwrap();
        let gone = tmp.0.join("gone");
        let p = profile(ShellKind::Bash, &["--login", "-i"]);
        let (program, args, cwd) = command_for(&p, Some(dir));
        assert_eq!((program.as_str(), args, cwd.as_deref()), ("x", p.args.clone(), Some(&*tmp.0)));
        for cwd in [None, Some(""), Some("relative"), Some("."), gone.to_str(), Some("/dev/null"), Some("a\0b")] {
            assert_eq!(command_for(&p, cwd).2, home, "{cwd:?}");
        }
    }

    #[test]
    fn wsl_takes_paths_from_both_sides() {
        let tmp = TempDir::new("wsl");
        let p = profile(ShellKind::Wsl, &["-d", "Ubuntu"]);
        let extra = |cwd| command_for(&p, cwd).1[2..].to_vec();
        assert_eq!(extra(Some("/home/me/a b")), ["--cd", "/home/me/a b"]);
        assert_eq!(extra(Some(r"\\wsl.localhost\Ubuntu\home\me")), ["--cd", "/home/me"]);
        assert_eq!(extra(Some(r"\\wsl$\ubuntu")), ["--cd", "/"]);
        assert_eq!(extra(None), ["--cd", "~"]);
        assert_eq!(extra(Some(r"Z:\gone")), ["--cd", "~"]);
        // Another distribution's files: Windows can still get there, or not.
        assert_eq!(extra(Some(r"\\wsl$\No-Such-Distro\home")), ["--cd", "~"]);
        if cfg!(windows) {
            let (_, args, cwd) = command_for(&p, tmp.0.to_str());
            assert_eq!((args, cwd.as_deref()), (p.args.clone(), Some(&*tmp.0)));
        }
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::{PermissionsExt, symlink};

        #[test]
        fn order_and_duplicates() {
            let tmp = TempDir::new("order");
            let at = |p: &str| tmp.0.join(p).to_str().unwrap().to_string();
            for exe in [
                "usr/bin/bash",
                "usr/bin/zsh-5.9",
                "usr/bin/dash",
                "usr/bin/tmux",
                "usr/bin/nologin",
                "opt/fish",
                "opt/nu",
            ] {
                tmp.exe(exe);
            }
            symlink(at("usr/bin"), at("bin")).unwrap();
            symlink("zsh-5.9", at("usr/bin/zsh")).unwrap();
            symlink("dash", at("usr/bin/sh")).unwrap();
            tmp.exe("opt/xonsh");
            std::fs::set_permissions(at("opt/xonsh"), PermissionsExt::from_mode(0o644)).unwrap();
            std::fs::create_dir(at("opt/elvish")).unwrap();
            let etc =
                ["bin/sh", "usr/bin/sh", "bin/bash", "usr/bin/bash", "bin/zsh", "usr/bin/zsh-5.9", "usr/bin/dash"];
            let etc = etc.iter().chain(&["usr/bin/tmux", "usr/bin/nologin", "bin/gone"]).map(|p| at(p) + "\n");
            let etc = format!("# /etc/shells\n\nrelative/bash\n{}", etc.collect::<String>());
            let path = std::env::join_paths([tmp.0.join("opt"), "relative".into(), tmp.0.join("bin")]).unwrap();

            let names = |shell: Option<&str>| {
                let found = platform::find(shell, &etc, Some(&path));
                // Whatever the system's own /bin/sh is, it comes last.
                let ours = found.into_iter().filter(|p| p.program.starts_with(tmp.0.to_str().unwrap()));
                ours.map(|p| (p.id, p.program[at("").len()..].to_string())).collect::<Vec<_>>()
            };
            let pair = |id: &str, p: &str| (id.to_string(), p.to_string());
            let expected = [
                pair("zsh", "usr/bin/zsh"),
                pair("bash", "bin/bash"),
                pair("fish", "opt/fish"),
                pair("nu", "opt/nu"),
                pair("sh", "bin/sh"),
            ];
            assert_eq!(names(Some(&at("usr/bin/zsh"))), expected);
            // A bare name is looked up, and an unusable $SHELL is ignored.
            assert_eq!(names(Some("nu"))[0], pair("nu", "opt/nu"));
            assert_eq!(names(Some(&at("bin/gone")))[0], pair("bash", "bin/bash"));
            assert_eq!(names(Some(&at("opt/xonsh"))), names(None));
            assert_eq!(names(Some(&at("usr/bin/nologin"))), names(None));
            // sh as the user's choice stays first and doesn't hide the shell it really is.
            assert_eq!(names(Some(&at("bin/sh")))[0], pair("sh", "bin/sh"));
        }

        #[test]
        fn sh_that_is_bash() {
            let tmp = TempDir::new("arch");
            let at = |p: &str| tmp.0.join(p).to_str().unwrap().to_string();
            tmp.exe("bash");
            symlink("bash", at("sh")).unwrap();
            let etc = format!("{}\n{}\n", at("sh"), at("bash"));
            let ids = |shell: Option<&str>| {
                let found = platform::find(shell, &etc, None);
                let ours = found.into_iter().filter(|p| p.program.starts_with(tmp.0.to_str().unwrap()));
                ours.map(|p| p.id).collect::<Vec<_>>()
            };
            assert_eq!(ids(None), ["bash"]);
            assert_eq!(ids(Some(&at("sh"))), ["sh", "bash"]);
        }
    }

    #[cfg(windows)]
    mod windows {
        use super::*;
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RegDeleteTreeW, RegSetKeyValueW,
        };

        /// A stand-in for the Lxss key, removed when the test ends.
        struct Registry(String);

        impl Registry {
            fn new(name: &str) -> Self {
                Self(format!(r"Software\accela-test-{name}-{}", std::process::id()))
            }

            fn set(&self, key: &str, name: &str, kind: u32, data: &[u8]) {
                let (key, name) = (wide(&format!(r"{}\{key}", self.0)), wide(name));
                let len = data.len() as u32;
                let r = unsafe {
                    RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), kind, data.as_ptr().cast(), len)
                };
                assert_eq!(r, 0);
            }

            fn string(&self, key: &str, name: &str, value: &str) {
                self.set(key, name, REG_SZ, &wide(value).iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<_>>());
            }

            fn dword(&self, key: &str, name: &str, value: u32) {
                self.set(key, name, REG_DWORD, &value.to_le_bytes());
            }
        }

        impl Drop for Registry {
            fn drop(&mut self) {
                unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&self.0).as_ptr()) };
            }
        }

        fn wide(s: &str) -> Vec<u16> {
            s.encode_utf16().chain([0]).collect()
        }

        fn vars(tmp: &TempDir, path: &[&str]) -> impl Fn(&str) -> Option<PathBuf> {
            let root = tmp.0.clone();
            let path = std::env::join_paths(path.iter().map(|p| root.join(p))).unwrap();
            move |name| match name {
                "SystemRoot" => Some(root.join("Windows")),
                "ProgramFiles" => Some(root.join("Program Files")),
                "ProgramFiles(x86)" => Some(root.join("Program Files (x86)")),
                "LOCALAPPDATA" => Some(root.join("Local")),
                "USERPROFILE" => Some(root.join("me")),
                "PATH" => Some(PathBuf::from(&path)),
                _ => None,
            }
        }

        #[test]
        fn everything_installed() {
            let tmp = TempDir::new("full");
            for exe in [
                r"Windows\System32\cmd.exe",
                r"Windows\System32\bash.exe",
                r"Windows\System32\wsl.exe",
                r"Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
                r"Program Files\PowerShell\7\pwsh.exe",
                r"Program Files\PowerShell\7-preview\pwsh.exe",
                r"Local\Microsoft\WindowsApps\pwsh.exe",
                r"Program Files\Git\cmd\git.exe",
                r"Program Files\Git\bin\bash.exe",
                r"me\.cargo\bin\nu.exe",
                r"Program Files\Microsoft Visual Studio\2022\Community\Common7\Tools\VsDevCmd.bat",
                r"Program Files\Microsoft Visual Studio\2022\Community\Common7\Tools\Microsoft.VisualStudio.DevShell.dll",
                r"Program Files\Microsoft Visual Studio\18\Insiders\Common7\Tools\VsDevCmd.bat",
                r"Program Files (x86)\Microsoft Visual Studio\Installer\setup.exe",
            ] {
                tmp.exe(exe);
            }
            let lxss = Registry::new("full");
            lxss.string("", "DefaultDistribution", "{b}");
            for (key, name, state) in [
                ("{a}", "Debian", 1),
                ("{b}", "Ubuntu", 1),
                ("{c}", "docker-desktop", 1),
                ("{d}", "docker-desktop-data", 1),
                ("{e}", "Half", 3),
            ] {
                lxss.string(key, "DistributionName", name);
                lxss.dword(key, "State", state);
            }
            lxss.dword("{a}", "RunOOBE", 1);
            lxss.set("{f}", "DistributionName", REG_DWORD, &[1, 0, 0, 0]);

            let found = platform::find(
                &vars(&tmp, &[r"Windows\System32", r"Local\Microsoft\WindowsApps", r"me\.cargo\bin"]),
                &lxss.0,
            );
            // Git Bash comes from the real registry on machines that have it.
            let names: Vec<&str> = found.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(
                names,
                [
                    "PowerShell 7",
                    "PowerShell 7 Preview",
                    "Windows PowerShell",
                    "Command Prompt",
                    "Git Bash",
                    "Nushell",
                    "Ubuntu (WSL)",
                    "Debian (WSL)",
                    "Developer Command Prompt for VS 2026 Insiders",
                    "Developer Command Prompt for VS 2022 Community",
                    "Developer PowerShell for VS 2022 Community",
                ]
            );
            let get = |id: &str| found.iter().find(|p| p.id == id).unwrap();
            assert!(get("pwsh").program.ends_with(r"WindowsApps\pwsh.exe"), "the one on PATH wins");
            assert_eq!(get("wsl-ubuntu").args, ["-d", "Ubuntu"]);
            assert_eq!(get("git-bash").args, ["--login", "-i"]);
            assert_eq!(get("vs-2022-community-cmd").kind, ShellKind::Cmd);

            assert!(platform::wsl_needs_setup(&lxss.0, Some("debian")));
            assert!(!platform::wsl_needs_setup(&lxss.0, Some("Ubuntu")));
            assert!(!platform::wsl_needs_setup(&lxss.0, None));
            lxss.string("", "DefaultDistribution", "{a}");
            assert!(platform::wsl_needs_setup(&lxss.0, None));
        }

        #[test]
        fn nothing_installed() {
            let tmp = TempDir::new("empty");
            tmp.exe(r"Windows\System32\cmd.exe");
            let found = platform::find(&vars(&tmp, &["."]), r"Software\accela-no-such-key");
            let names: Vec<&str> = found.iter().map(|p| p.name.as_str()).filter(|n| *n != "Git Bash").collect();
            assert_eq!(names, ["Command Prompt"]);
            assert!(!platform::wsl_needs_setup(r"Software\accela-no-such-key", None));
        }

        #[test]
        fn shares_are_never_touched() {
            // Reserved names: a lookup would take seconds, if it didn't leak credentials.
            let start = std::time::Instant::now();
            for path in [r"\\server.invalid\share", "//server.invalid/share", r"\\?\UNC\server.invalid\share"] {
                assert_eq!(existing_dir(path), None, "{path}");
            }
            assert!(start.elapsed() < std::time::Duration::from_millis(200));
        }

        #[test]
        fn url_paths() {
            assert_eq!(native_path("/C:/Users/me"), r"C:\Users\me");
            assert_eq!(native_path("c:/"), r"c:\");
            assert_eq!(native_path("/home/me"), "/home/me");
        }
    }
}
