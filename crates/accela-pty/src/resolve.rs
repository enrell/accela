//! Finding the program to run on Windows.
//!
//! `CreateProcessW` and `cmd.exe` look in the current directory before `PATH`, so opening a
//! terminal in a hostile checkout that contains a `git.exe` would run it. Here a bare name is
//! only looked up in the absolute directories of `PATH`, then in the system directory, and
//! the process is started by its full path.

/// What the loader can start, directly or (batch files) through `cmd.exe`. Other `PATHEXT`
/// entries, such as `.JS`, are documents that need a shell to find their interpreter.
const RUNNABLE: [&str; 4] = [".com", ".exe", ".bat", ".cmd"];

/// How a program has to be started.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Program,
    /// `cmd.exe` itself, with its own command line syntax.
    CommandProcessor,
    /// Runs inside `cmd.exe`.
    Batch,
}

pub(crate) fn kind(path: &str) -> Kind {
    let name = file_name(path);
    match extension(name) {
        Some(e) if e.eq_ignore_ascii_case(".bat") || e.eq_ignore_ascii_case(".cmd") => Kind::Batch,
        _ if name.eq_ignore_ascii_case("cmd.exe") => Kind::CommandProcessor,
        _ => Kind::Program,
    }
}

/// Whether `program` says where it is, instead of asking for a search.
pub(crate) fn has_directory(program: &str) -> bool {
    program.contains(['\\', '/', ':'])
}

/// Find `program`. `path` and `pathext` are those of the environment the program will get.
/// A program with a directory (see [`has_directory`]) must already be absolute.
pub(crate) fn resolve(
    program: &str,
    path: &str,
    pathext: &str,
    system_dir: &str,
    is_file: &dyn Fn(&str) -> bool,
) -> Option<String> {
    // Windows ignores trailing dots and spaces when it opens a file, so `x.bat.` is `x.bat`:
    // drop them before looking at the extension.
    let program = program.trim_end_matches(['.', ' ']);
    if program.is_empty() || program.contains(['\0', '"']) || file_name(program).is_empty() {
        return None;
    }
    let mut extensions: Vec<&str> =
        pathext.split(';').map(str::trim).filter(|e| RUNNABLE.iter().any(|r| r.eq_ignore_ascii_case(e))).collect();
    if extensions.is_empty() {
        extensions = RUNNABLE.to_vec();
    }
    let runnable = extension(program).is_some_and(|e| RUNNABLE.iter().any(|r| r.eq_ignore_ascii_case(e)));
    let candidates = |base: &str| {
        let exact = runnable.then(|| base.to_string());
        exact.into_iter().chain(extensions.iter().map(|e| format!("{base}{e}"))).find(|p| is_file(p))
    };
    if has_directory(program) {
        // An explicit path may also name a program without a known extension. It comes last:
        // next to `npm.cmd` there is an `npm`, a shell script for MSYS.
        return candidates(program).or_else(|| is_file(program).then(|| program.to_string()));
    }
    path.split(';')
        .map(|d| d.trim().trim_matches('"'))
        .filter(|d| is_absolute(d))
        .chain([system_dir])
        .find_map(|dir| candidates(&format!("{}\\{program}", dir.trim_end_matches(['\\', '/']))))
}

/// `C:\dir` or `\\server\share`. Relative entries, `C:dir` and `\dir` depend on the current
/// directory or drive.
fn is_absolute(dir: &str) -> bool {
    let b = dir.as_bytes();
    let separator = |c: u8| c == b'\\' || c == b'/';
    match b {
        [d, b':', s, ..] => d.is_ascii_alphabetic() && separator(*s),
        [a, b, _, ..] => separator(*a) && separator(*b),
        _ => false,
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/', ':']).next().unwrap_or(path)
}

/// The extension of the last component, with its dot.
fn extension(path: &str) -> Option<&str> {
    let name = file_name(path);
    name.rfind('.').map(|i| &name[i..])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSTEM: &str = r"C:\Windows\System32";
    const PATHEXT: &str = ".COM;.EXE;.BAT;.CMD;.VBS;.JS";

    /// Resolve against a made-up, case-insensitive file system.
    fn find(files: &[&str], program: &str, path: &str) -> Option<String> {
        find_ext(files, program, path, PATHEXT)
    }

    fn find_ext(files: &[&str], program: &str, path: &str, pathext: &str) -> Option<String> {
        let is_file = |p: &str| files.iter().any(|f| f.eq_ignore_ascii_case(p));
        resolve(program, path, pathext, SYSTEM, &is_file).map(|s| s.to_ascii_lowercase())
    }

    #[test]
    fn searches_path_in_order_and_then_the_system_directory() {
        let files = [r"C:\b\tool.exe", r"C:\a\tool.exe", r"C:\Windows\System32\cmd.exe"];
        assert_eq!(find(&files, "tool", r"C:\a;C:\b").as_deref(), Some(r"c:\a\tool.exe"));
        assert_eq!(find(&files, "TOOL.EXE", r"C:\none;C:\b\").as_deref(), Some(r"c:\b\tool.exe"));
        assert_eq!(find(&files, "tool", r#""C:\b""#).as_deref(), Some(r"c:\b\tool.exe"));
        assert_eq!(find(&files, "cmd", "").as_deref(), Some(r"c:\windows\system32\cmd.exe"));
        assert_eq!(find(&files, "missing", r"C:\a;C:\b"), None);
    }

    #[test]
    fn never_uses_the_current_directory() {
        // The fake file system "contains" the relative spellings, as the real one would.
        let files = ["git.exe", r".\git.exe", r"\git.exe", r"sub\git.exe", r"C:git.exe", r"C:sub\git.exe"];
        for path in ["", ".", ";;", r".\", "sub", r"\", "C:", "C:sub", r".;sub;C:", " "] {
            assert_eq!(find(&files, "git", path), None, "{path:?}");
        }
    }

    #[test]
    fn pathext_decides_between_siblings() {
        // npm ships a shell script, a batch file and a PowerShell script side by side.
        let npm = [r"C:\n\npm", r"C:\n\npm.cmd", r"C:\n\npm.ps1"];
        assert_eq!(find(&npm, "npm", r"C:\n").as_deref(), Some(r"c:\n\npm.cmd"));
        assert_eq!(find(&npm, r"C:\n\npm", "").as_deref(), Some(r"c:\n\npm.cmd"));
        let both = [r"C:\n\x.cmd", r"C:\n\x.exe"];
        assert_eq!(find(&both, "x", r"C:\n").as_deref(), Some(r"c:\n\x.exe"));
        assert_eq!(find_ext(&both, "x", r"C:\n", ".CMD;.EXE").as_deref(), Some(r"c:\n\x.cmd"));
        // Scripts of other languages can't be started, so they don't hide the real program.
        assert_eq!(find_ext(&[r"C:\n\x.js"], "x", r"C:\n", ".JS"), None);
        assert_eq!(find_ext(&both, "x", r"C:\n", "").as_deref(), Some(r"c:\n\x.exe"));
    }

    #[test]
    fn names_with_dots() {
        let files = [r"C:\n\python3.11.exe", r"C:\n\a.bat.exe", r"C:\n\tool.bin"];
        assert_eq!(find(&files, "python3.11", r"C:\n").as_deref(), Some(r"c:\n\python3.11.exe"));
        assert_eq!(find(&files, "a.bat", r"C:\n").as_deref(), Some(r"c:\n\a.bat.exe"));
        assert_eq!(find(&files, "tool.bin", r"C:\n"), None);
        assert_eq!(find(&files, r"C:\n\tool.bin", "").as_deref(), Some(r"c:\n\tool.bin"));
    }

    #[test]
    fn trailing_dots_do_not_disguise_a_batch_file() {
        let files = [r"C:\n\x.bat"];
        for name in ["x.bat", "x.bat.", "x.bat. . ", "X.BAT "] {
            let found = find(&files, name, r"C:\n").unwrap();
            assert_eq!(kind(&found), Kind::Batch, "{name:?}");
        }
        assert_eq!(kind(&find(&files, r"C:\n\x.bat..", "").unwrap()), Kind::Batch);
    }

    #[test]
    fn malformed_names_are_not_found() {
        for name in ["", ".", "..", " ", "a\0b", "a\"b", r"C:\", r"C:\n\", r"\\"] {
            let anything = |_: &str| true;
            assert_eq!(resolve(name, r"C:\n", PATHEXT, SYSTEM, &anything), None, "{name:?}");
        }
    }

    #[test]
    fn kinds() {
        assert_eq!(kind(r"C:\Windows\System32\CMD.EXE"), Kind::CommandProcessor);
        assert_eq!(kind(r"C:\x\run.Cmd"), Kind::Batch);
        assert_eq!(kind(r"C:\x.bat\run.exe"), Kind::Program);
        assert_eq!(kind(r"C:\x.bat\run"), Kind::Program);
    }
}
