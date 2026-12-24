//! Where accela keeps its files, how paths are shown, and writing a file without ever
//! leaving a half-written one behind.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// The user's home directory. `None` if it is unknown or not an absolute path.
pub fn home_dir() -> Option<PathBuf> {
    std::env::home_dir().filter(|p| p.is_absolute())
}

/// The config file (which may not exist): `$ACCELA_CONFIG`, else
/// `$XDG_CONFIG_HOME/accela/config` or `~/.config/accela/config`; on Windows
/// `%APPDATA%\accela\config`.
pub fn config_file() -> Option<PathBuf> {
    config_file_in(&|k| std::env::var_os(k), home_dir())
}

/// Where accela keeps its own state (saved sessions…): `$ACCELA_STATE_DIR`, else
/// `$XDG_STATE_HOME/accela` or `~/.local/state/accela`; on Windows `%LOCALAPPDATA%\accela`.
/// It may not exist: [`write_atomic`] creates it.
pub fn state_dir() -> Option<PathBuf> {
    state_dir_in(&|k| std::env::var_os(k), home_dir())
}

type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn config_file_in(env: Env, home: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(p) = env("ACCELA_CONFIG").filter(|v| !v.is_empty()) {
        return Some(p.into());
    }
    let base = if cfg!(windows) {
        absolute(env("APPDATA")).or_else(|| Some(home?.join("AppData").join("Roaming")))
    } else {
        absolute(env("XDG_CONFIG_HOME")).or_else(|| Some(home?.join(".config")))
    };
    Some(base?.join("accela").join("config"))
}

fn state_dir_in(env: Env, home: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(p) = env("ACCELA_STATE_DIR").filter(|v| !v.is_empty()) {
        return Some(p.into());
    }
    let base = if cfg!(windows) {
        absolute(env("LOCALAPPDATA")).or_else(|| Some(home?.join("AppData").join("Local")))
    } else {
        absolute(env("XDG_STATE_HOME")).or_else(|| Some(home?.join(".local/state")))
    };
    Some(base?.join("accela"))
}

/// The XDG spec says relative paths in these variables are invalid and must be ignored.
fn absolute(v: Option<OsString>) -> Option<PathBuf> {
    v.map(PathBuf::from).filter(|p| p.is_absolute())
}

/// A path as people read it: home is `~` and, on Windows, `/C:/Users/me` (the form OSC 7
/// carries) is `~` or `C:\Users\me`. Paths of another system (WSL's `/home/me`, MSYS's
/// `/c/src`) keep their slashes.
pub fn display_path(path: &str) -> String {
    display_path_in(path, home_dir().as_deref().and_then(Path::to_str), cfg!(windows))
}

fn display_path_in(path: &str, home: Option<&str>, windows: bool) -> String {
    let path = if windows { native_windows(path) } else { path.to_owned() };
    let is_sep = |c: char| c == '/' || (windows && c == '\\');
    let home = home.map(|h| h.trim_end_matches(is_sep)).filter(|h| !h.is_empty());
    match home.and_then(|h| strip_prefix(&path, h, windows)) {
        Some(rest) if rest.trim_start_matches(is_sep).is_empty() => "~".into(),
        Some(rest) if rest.starts_with(is_sep) => format!("~{rest}"),
        _ => path,
    }
}

/// `path` without `prefix`; char by char so it can't split a UTF-8 sequence, and ignoring
/// case on Windows like its file systems do.
fn strip_prefix<'a>(path: &'a str, prefix: &str, ignore_case: bool) -> Option<&'a str> {
    if !ignore_case {
        return path.strip_prefix(prefix);
    }
    let mut chars = path.chars();
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let matches = prefix.chars().all(|p| chars.next().is_some_and(|c| same(c, p)));
    matches.then_some(chars.as_str())
}

/// `/C:/a/b` or `C:/a/b` -> `C:\a\b`, `//host/share` -> `\\host\share`; anything else as is.
fn native_windows(path: &str) -> String {
    let drive = |p: &str| {
        let b = p.as_bytes();
        b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b.get(2), None | Some(b'/' | b'\\'))
    };
    let p = path.strip_prefix('/').filter(|p| drive(p)).unwrap_or(path);
    if drive(p) || p.starts_with("//") { p.replace('/', "\\") } else { p.to_owned() }
}

/// Make a displayed path fit in `max_chars` characters by abbreviating the directories in
/// the middle, leftmost first: `~/projects/accela/src` -> `~/p/accela/src` -> `~/p/a/src`
/// -> `…/src` -> `src`. The last component stays whole; only if it alone doesn't fit is
/// its end cut (`very-long-na…`), so the result is never longer than asked.
pub fn shorten_path(path: &str, max_chars: usize) -> String {
    let len = |s: &str| s.chars().count();
    if len(path) <= max_chars {
        return path.to_owned();
    }
    let sep = if cfg!(windows) && !path.contains('/') { '\\' } else { '/' };
    let mut parts: Vec<&str> = path.trim_end_matches(sep).split(sep).collect();
    let last = parts.len() - 1;
    let mut total = parts.iter().map(|p| len(p)).sum::<usize>() + last;
    // The first part is the root, the drive or `~`: already short and worth keeping.
    for part in parts.iter_mut().take(last).skip(1) {
        if total <= max_chars {
            break;
        }
        let short = abbreviate(part);
        total -= len(part) - len(short);
        *part = short;
    }
    if total <= max_chars {
        return parts.join(sep.encode_utf8(&mut [0; 4]));
    }
    let name = parts[last];
    match len(name) {
        n if n + 2 <= max_chars => format!("…{sep}{name}"),
        n if n <= max_chars => name.to_owned(),
        _ if max_chars == 0 => String::new(),
        _ => name.chars().take(max_chars - 1).chain(['…']).collect(),
    }
}

/// The first letter, plus the dot of a hidden directory: `.config` -> `.c`.
fn abbreviate(part: &str) -> &str {
    let keep = if part.starts_with('.') { 2 } else { 1 };
    part.char_indices().nth(keep).map_or(part, |(i, _)| &part[..i])
}

/// Replace the contents of `path` in one step: a reader (or a crash) sees the old file or
/// the new one, never a mix. Missing directories are created. A new file is private to
/// the user (0600); an existing one keeps its mode. If `path` is a symlink, as dotfile
/// managers set up, the file it points at is replaced and the link stays.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let target = follow_links(path)?;
    let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidInput, format!("{}: {what}", target.display()));
    let name = target.file_name().ok_or_else(|| invalid("not a file name"))?;
    let dir = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    #[cfg_attr(windows, allow(unused_variables))]
    let old = match fs::metadata(&target) {
        // Renaming over a device or a FIFO (`ACCELA_CONFIG=/dev/null`) would destroy it.
        Ok(m) if !m.is_file() => return Err(invalid("not a regular file")),
        Ok(m) => Some(m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            create_private_dirs(dir)?;
            None
        }
        Err(e) => return Err(e),
    };
    let (tmp, mut file) = create_temp(dir, name)?;
    let result = (|| {
        file.write_all(data)?;
        #[cfg(unix)]
        if let Some(old) = &old {
            keep_mode(&file, old)?;
        }
        file.sync_all()?;
        drop(file);
        replace(&tmp, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
        return result;
    }
    // Make the rename itself durable. The file is in place either way.
    #[cfg(unix)]
    let _ = File::open(dir).and_then(|d| d.sync_all());
    Ok(())
}

/// The file at the end of a chain of symlinks, which doesn't have to exist (that is why
/// this isn't `canonicalize`).
fn follow_links(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_owned();
    for _ in 0..40 {
        match fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() => path = link_target(&path)?,
            _ => return Ok(path),
        }
    }
    Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{}: too many symbolic links", path.display())))
}

/// Where the symlink `path` points, resolved against the directory that holds it.
pub(crate) fn link_target(path: &Path) -> io::Result<PathBuf> {
    let to = fs::read_link(path)?;
    Ok(path.parent().map_or_else(|| to.clone(), |dir| dir.join(&to)))
}

fn create_private_dirs(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    // What the XDG base directory spec asks for.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

fn create_temp(dir: &Path, name: &std::ffi::OsStr) -> io::Result<(PathBuf, File)> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let mut opts = OpenOptions::new();
    // `create_new` never follows a symlink someone left at that name.
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut tries = 0;
    loop {
        let mut tmp = OsString::from(".");
        tmp.push(name);
        tmp.push(format!(".{}-{}.tmp", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        let tmp = dir.join(tmp);
        match opts.open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            // Left behind by a crashed process that had the same pid.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(unix)]
fn keep_mode(file: &File, old: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};
    let new = file.metadata()?;
    if (new.uid(), new.gid()) != (old.uid(), old.gid()) {
        // `sudo accela` must not take the user's config away from them. Best effort:
        // without the privilege there is nothing to do about it.
        let _ = fchown(file, Some(old.uid()), Some(old.gid()));
    }
    file.set_permissions(fs::Permissions::from_mode(old.mode() & 0o777))
}

#[cfg(unix)]
fn replace(tmp: &Path, target: &Path) -> io::Result<()> {
    fs::rename(tmp, target)
}

/// A plain rename, which since Windows 10 1607 is atomic and works while others have the
/// file open. ReplaceFile would keep the ACL too, but goes through steps in which there is
/// no file at all, and leaves files of its own behind when it is interrupted.
#[cfg(windows)]
fn replace(tmp: &Path, target: &Path) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
    // Antivirus and indexers open new files for a moment, which makes the rename fail.
    let mut wait = 5;
    loop {
        match fs::rename(tmp, target).map_err(|e| (e.raw_os_error().unwrap_or(0) as u32, e)) {
            Err((ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION, _)) if wait <= 80 => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                wait *= 2;
            }
            r => return r.map_err(|(_, e)| e),
        }
    }
}

/// NUL-terminated UTF-16, as the Windows API takes strings.
#[cfg(windows)]
pub(crate) fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_and_state_locations() {
        let home = std::env::temp_dir().join("home");
        let env = |pairs: &'static [(&'static str, PathBuf)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone().into_os_string())
        };
        let at = |parts: &[&str]| parts.iter().fold(home.clone(), |p, c| p.join(c));
        let none = env(&[]);
        if cfg!(windows) {
            let config = at(&["AppData", "Roaming", "accela", "config"]);
            assert_eq!(config_file_in(&none, Some(home.clone())), Some(config));
            assert_eq!(state_dir_in(&none, Some(home.clone())), Some(at(&["AppData", "Local", "accela"])));
        } else {
            assert_eq!(config_file_in(&none, Some(home.clone())), Some(at(&[".config", "accela", "config"])));
            assert_eq!(state_dir_in(&none, Some(home.clone())), Some(at(&[".local", "state", "accela"])));
        }
        assert_eq!(config_file_in(&none, None), None);
        assert_eq!(state_dir_in(&none, None), None);

        let base = std::env::temp_dir().join("xdg");
        let vars: &'static [(&str, PathBuf)] = Box::leak(Box::new([
            (if cfg!(windows) { "APPDATA" } else { "XDG_CONFIG_HOME" }, base.clone()),
            (if cfg!(windows) { "LOCALAPPDATA" } else { "XDG_STATE_HOME" }, base.clone()),
        ]));
        assert_eq!(config_file_in(&env(vars), Some(home.clone())), Some(base.join("accela").join("config")));
        assert_eq!(state_dir_in(&env(vars), None), Some(base.join("accela")));

        let relative: &'static [(&str, PathBuf)] = Box::leak(Box::new([
            ("XDG_CONFIG_HOME", "relative".into()),
            ("APPDATA", "relative".into()),
            ("ACCELA_CONFIG", "".into()),
        ]));
        assert_eq!(config_file_in(&env(relative), None), None, "relative and empty values are ignored");

        let own: &'static [(&str, PathBuf)] =
            Box::leak(Box::new([("ACCELA_CONFIG", "my.conf".into()), ("ACCELA_STATE_DIR", "st".into())]));
        assert_eq!(config_file_in(&env(own), None), Some("my.conf".into()));
        assert_eq!(state_dir_in(&env(own), None), Some("st".into()));
    }

    #[test]
    fn unix_display_paths() {
        let show = |p| display_path_in(p, Some("/home/zé"), false);
        assert_eq!(show("/home/zé"), "~");
        assert_eq!(show("/home/zé/"), "~");
        assert_eq!(show("/home/zé/src"), "~/src");
        assert_eq!(show("/home/zéca/src"), "/home/zéca/src");
        assert_eq!(show("/home/z"), "/home/z");
        assert_eq!(show("/home/zè"), "/home/zè", "same first byte of a two-byte letter");
        assert_eq!(show("/a\\b"), "/a\\b", "a backslash is an ordinary character here");
        assert_eq!(show(""), "");
        assert_eq!(display_path_in("/etc", Some("/"), false), "/etc", "home is the root (containers)");
        assert_eq!(display_path_in("/home/x/a", Some("/home/x/"), false), "~/a");
        assert_eq!(display_path_in("/home/x", None, false), "/home/x");
    }

    #[test]
    fn windows_display_paths() {
        let show = |p| display_path_in(p, Some(r"C:\Users\Zé"), true);
        assert_eq!(show("/C:/Users/Zé/src/x"), r"~\src\x");
        assert_eq!(show("c:/users/zÉ"), "~", "case doesn't matter on Windows");
        assert_eq!(show(r"C:\Users\Zéca"), r"C:\Users\Zéca");
        assert_eq!(show("/D:/"), r"D:\");
        assert_eq!(show("D:"), "D:");
        assert_eq!(show("//wsl$/Ubuntu/home"), r"\\wsl$\Ubuntu\home");
        assert_eq!(show("/home/me/src"), "/home/me/src", "a WSL path");
        assert_eq!(show("/c/src"), "/c/src", "an MSYS path");
        assert_eq!(show("/é:/x"), "/é:/x");
        assert_eq!(show("/"), "/");
    }

    #[test]
    fn shortening() {
        let s = |p: &str, n| shorten_path(p, n);
        assert_eq!(s("~/projects/accela/src", 21), "~/projects/accela/src");
        assert_eq!(s("~/projects/accela/src", 20), "~/p/accela/src");
        assert_eq!(s("~/projects/accela/src", 13), "~/p/a/src");
        assert_eq!(s("~/projects/accela/src", 9), "~/p/a/src");
        assert_eq!(s("~/projects/accela/src", 8), "…/src");
        assert_eq!(s("~/projects/accela/src", 4), "src");
        assert_eq!(s("~/projects/accela/src", 2), "s…");
        assert_eq!(s("~/projects/accela/src", 1), "…");
        assert_eq!(s("~/projects/accela/src", 0), "");
        assert_eq!(s("~/.config/accela/", 12), "~/.c/accela");
        assert_eq!(s("/usr/share/doc", 9), "/u/s/doc");
        assert_eq!(s("/日本語/ドキュメント/資料", 9), "/日/ド/資料");
        assert_eq!(s("/", 0), "");
        assert_eq!(s("", 0), "");
        assert_eq!(s("//////", 3), "");
        if cfg!(windows) {
            assert_eq!(s(r"C:\Users\me\src", 10), r"C:\U\m\src");
        } else {
            assert_eq!(s(r"/a\b/cde/f", 6), "/a/c/f", "a backslash is part of the name here");
        }
    }

    #[test]
    fn shortening_never_exceeds_the_limit() {
        for path in ["~/a/bb/ccc/dddd", "/é/èè/.ééé/日本", "x", "a//b///c", "/..//.../…/…"] {
            for max in 0..20 {
                let s = shorten_path(path, max);
                assert!(s.chars().count() <= max, "{path} in {max}: {s}");
            }
        }
    }
}
