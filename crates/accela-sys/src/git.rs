//! The branch and state of the git repository a directory belongs to, read straight from
//! `.git`: no process is started and nothing in the repository is ever executed or
//! trusted (which is why no git configuration is read).
//!
//! This does a handful of small reads, so it is cheap, but it does touch the disk: call it
//! off the UI thread, and again when `head_file` changes (see [`crate::watch`]).

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    /// Top of the working tree.
    pub root: PathBuf,
    /// Branch name, or the first 7 characters of the commit if `detached`. While
    /// rebasing, HEAD is detached but this is still the branch being rebased.
    pub branch: String,
    pub detached: bool,
    /// The file that changes when another branch is checked out: `HEAD`, or the list of
    /// tables in repositories that use the reftable format.
    pub head_file: PathBuf,
    pub state: Option<GitState>,
}

/// An operation git has left unfinished, waiting for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitState {
    Rebasing,
    Merging,
    CherryPicking,
    Bisecting,
}

/// How far up a repository is looked for.
const MAX_LEVELS: usize = 64;
/// HEAD, `.git` files and the like hold one short line.
const MAX_LINE_FILE: u64 = 8 << 10;
/// What is read of each reftable file: the references looked up here sort before
/// everything under `refs/`, so they are at the start.
const MAX_TABLE: u64 = 64 << 10;
const MAX_TABLES: usize = 64;

/// The repository `dir` is in. `None` if there is none or it can't be understood.
///
/// Like git, this stops at the edge of the file system `dir` is on, which also avoids
/// waking up automounters. Network paths (`\\server\share`) are refused on Windows: `dir`
/// may come from a program's output, and merely touching such a path sends the user's
/// credentials to the server it names. Bare repositories are not reported.
pub fn info(dir: &Path) -> Option<GitInfo> {
    if share(dir).is_some_and(|s| !is_wsl(&s)) {
        return None;
    }
    // Symlinks resolved, as git does: ~/work -> /data/repo/sub is inside /data/repo.
    let dir = simplify(fs::canonicalize(dir).ok()?);
    let device = device(&dir)?;
    dir.ancestors().take(MAX_LEVELS).take_while(|d| self::device(d) == Some(device)).find_map(open)
}

fn open(root: &Path) -> Option<GitInfo> {
    let git_dir = git_dir(root)?;
    let mut head_file = git_dir.join("HEAD");
    let mut head = match fs::read_link(&head_file) {
        // Ancient repositories have a symlink to the branch.
        Ok(to) if to.starts_with("refs") => Head::Ref(to.to_str()?.replace('\\', "/")),
        _ => parse_head(&read_start(&head_file, MAX_LINE_FILE)?)?,
    };
    let reftable = head == Head::Ref("refs/heads/.invalid".into());
    if reftable {
        head_file = git_dir.join("reftable").join("tables.list");
        head = reftable_lookup(&git_dir, "HEAD")?;
    }
    let exists = |name: &str| git_dir.join(name).exists();
    let state = if exists("rebase-merge") || (exists("rebase-apply") && !exists("rebase-apply/applying")) {
        Some(GitState::Rebasing)
    } else if exists("MERGE_HEAD") {
        Some(GitState::Merging)
    } else if exists("CHERRY_PICK_HEAD") || (reftable && reftable_lookup(&git_dir, "CHERRY_PICK_HEAD").is_some()) {
        Some(GitState::CherryPicking)
    } else if exists("BISECT_LOG") {
        Some(GitState::Bisecting)
    } else {
        None
    };
    let (branch, detached) = match head {
        Head::Ref(name) => (short_name(&name), false),
        Head::Commit(hash) => (hash, true),
    };
    let rebased = || {
        let name = ["rebase-merge/head-name", "rebase-apply/head-name"]
            .iter()
            .find_map(|f| read_start(&git_dir.join(f), MAX_LINE_FILE))?;
        // "detached HEAD" when there was no branch to begin with.
        first_line(&name).strip_prefix("refs/heads/").map(short_name)
    };
    let branch = (detached && state == Some(GitState::Rebasing)).then(rebased).flatten().unwrap_or(branch);
    (!branch.is_empty()).then(|| GitInfo { root: root.to_owned(), branch, detached, head_file, state })
}

/// `.git` itself, or where the `.git` file of a worktree or submodule points.
fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    let kind = fs::metadata(&dot_git).ok()?;
    if kind.is_dir() {
        return Some(dot_git);
    }
    let raw = read_start(&dot_git, MAX_LINE_FILE)?;
    let to = raw.strip_prefix(b"gitdir:")?.trim_ascii();
    #[cfg(unix)]
    let to = Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(to));
    #[cfg(windows)]
    let to = Path::new(std::str::from_utf8(to).ok()?);
    let to = root.join(to);
    // A downloaded project must not be able to send us to a server (see `info`).
    if share(&to).is_some_and(|s| share(root) != Some(s)) {
        return None;
    }
    fs::canonicalize(to).ok().map(simplify)
}

#[derive(Debug, PartialEq)]
enum Head {
    Ref(String),
    /// Already shortened.
    Commit(String),
}

fn parse_head(raw: &[u8]) -> Option<Head> {
    let line = first_line(raw);
    if let Some(name) = line.strip_prefix("ref:") {
        return Some(Head::Ref(name.trim().to_owned()));
    }
    // SHA-1 or SHA-256.
    (line.len() >= 40 && line.bytes().all(|b| b.is_ascii_hexdigit())).then(|| Head::Commit(line[..7].to_owned()))
}

fn first_line(raw: &[u8]) -> String {
    let line = raw.split(|&b| b == b'\n').next().unwrap_or_default();
    String::from_utf8_lossy(line).trim().to_owned()
}

/// `refs/heads/feature/x` -> `feature/x`. The name comes from a file anyone may have
/// written and ends up in the interface: git allows no control characters in it, and a
/// name long enough to matter isn't readable anyway.
fn short_name(name: &str) -> String {
    let name = name.strip_prefix("refs/heads/").or_else(|| name.strip_prefix("refs/")).unwrap_or(name);
    let odd = |c: char| {
        c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    name.chars().filter(|&c| !odd(c)).take(256).collect()
}

/// Up to `max` bytes from the start of a regular file. Anything else (a FIFO nobody
/// writes to would block forever, a device) is refused.
fn read_start(path: &Path, max: u64) -> Option<Vec<u8>> {
    let mut opts = File::options();
    opts.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut opts, libc::O_NONBLOCK | libc::O_NOCTTY);
    let file = opts.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    file.take(max).read_to_end(&mut data).ok()?;
    Some(data)
}

/// Find a reference in the reftable stack of `git_dir`: newest table first.
/// Format: <https://git-scm.com/docs/reftable>.
fn reftable_lookup(git_dir: &Path, name: &str) -> Option<Head> {
    let dir = git_dir.join("reftable");
    let list = read_start(&dir.join("tables.list"), MAX_TABLE)?;
    for table in std::str::from_utf8(&list).ok()?.lines().rev().take(MAX_TABLES) {
        if table.contains(['/', '\\', ':']) {
            return None;
        }
        if let Some(found) = find_in_table(&read_start(&dir.join(table), MAX_TABLE)?, name.as_bytes()) {
            return found;
        }
    }
    None
}

/// Look `name` up in the first block of a table. `Some(None)` means this table deletes
/// it; `None` that it isn't there, or that the table is malformed.
fn find_in_table(data: &[u8], name: &[u8]) -> Option<Option<Head>> {
    let (header, hash_len) = match (data.get(..4)?, data.get(4)?, data.get(24..28)) {
        (b"REFT", 1, _) => (24, 20),
        (b"REFT", 2, Some(b"s256")) => (28, 32),
        (b"REFT", 2, _) => (28, 20),
        _ => return None,
    };
    let block = data.get(header..header + 4)?;
    if block[0] != b'r' {
        return None;
    }
    // The length counts from the start of the file, and the block ends with a table of
    // `restarts` 3-byte offsets and their count.
    let end = u32::from_be_bytes([0, block[1], block[2], block[3]]) as usize;
    let records = match data.get(..end) {
        Some(block) => {
            let restarts = u16::from_be_bytes(block.get(end.checked_sub(2)?..)?.try_into().ok()?) as usize;
            block.get(header + 4..end.checked_sub(2 + 3 * restarts)?)?
        }
        // A block bigger than what we read: what we want is at the start.
        None => &data[header + 4..],
    };
    let mut r = Reader(records);
    let mut key = Vec::new();
    while !r.0.is_empty() {
        let shared = r.varint()?;
        let tail = r.varint()?;
        if shared > key.len() {
            return None;
        }
        key.truncate(shared);
        key.extend_from_slice(r.take(tail >> 3)?);
        let _update_index = r.varint()?;
        let value = match tail & 7 {
            0 => None,
            kind @ (1 | 2) => {
                let hash = r.take(hash_len * kind)?;
                Some(Head::Commit(hash[..4].iter().map(|b| format!("{b:02x}")).collect::<String>()[..7].to_owned()))
            }
            3 => {
                let len = r.varint()?;
                Some(Head::Ref(String::from_utf8_lossy(r.take(len)?).into_owned()))
            }
            _ => return None,
        };
        match key.as_slice().cmp(name) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal => return Some(value),
            std::cmp::Ordering::Greater => return None,
        }
    }
    None
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    /// Git's offset encoding: 7 bits a byte, most significant first, with a bias.
    fn varint(&mut self) -> Option<usize> {
        let mut b = self.take(1)?[0];
        let mut v = (b & 0x7f) as usize;
        while b & 0x80 != 0 {
            b = self.take(1)?[0];
            v = v.checked_add(1)?.checked_mul(128)? | (b & 0x7f) as usize;
        }
        Some(v)
    }
}

#[cfg(unix)]
fn device(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|m| std::os::unix::fs::MetadataExt::dev(&m))
}

/// A path can't leave its drive on Windows (mounted folders aside).
#[cfg(windows)]
fn device(_: &Path) -> Option<u64> {
    Some(0)
}

/// The (server, share) a Windows path is on, if it isn't on a local drive.
#[cfg(windows)]
fn share(path: &Path) -> Option<(String, String)> {
    use std::path::{Component, Prefix::*};
    let lower = |s: &std::ffi::OsStr| s.to_string_lossy().to_lowercase();
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            UNC(server, share) | VerbatimUNC(server, share) => Some((lower(server), lower(share))),
            DeviceNS(name) | Verbatim(name) => Some((String::new(), lower(name))),
            Disk(_) | VerbatimDisk(_) => None,
        },
        _ => None,
    }
}

#[cfg(unix)]
fn share(_: &Path) -> Option<(String, String)> {
    None
}

/// Whether `path` names another machine (`\\\\server\\share`). Merely touching such a path sends the
/// user's credentials there, so one that comes from a program's output must not be.
pub(crate) fn is_remote(path: &Path) -> bool {
    share(path).is_some_and(|s| !is_wsl(&s))
}

/// The file systems of WSL distributions look like a server, but are this machine.
fn is_wsl((server, _): &(String, String)) -> bool {
    server == "wsl$" || server == "wsl.localhost"
}

/// Drop the `\\?\` that `canonicalize` adds on Windows and few programs understand.
fn simplify(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(p) if p.starts_with(r"UNC\") => PathBuf::from(format!(r"\{}", &p[3..])),
        Some(p) if p.as_bytes().get(1) == Some(&b':') => p.into(),
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `git init --ref-format=reftable -b main`, git 2.56.1: HEAD is a symref to refs/heads/main.
    const REAL_TABLE: &str = "52454654010010000000000000000001000000000000000172000038002348454144000f726566732f68656164732f6d61696e00001c000152454654010010000000000000000001000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000000b6bff78a";

    fn unhex(s: &str) -> Vec<u8> {
        s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect()
    }

    fn head_ref(name: &str) -> Head {
        Head::Ref(name.into())
    }

    #[test]
    fn reads_a_table_written_by_git() {
        let table = unhex(REAL_TABLE);
        assert_eq!(find_in_table(&table, b"HEAD"), Some(Some(head_ref("refs/heads/main"))));
        assert_eq!(find_in_table(&table, b"CHERRY_PICK_HEAD"), None);
        assert_eq!(find_in_table(&table, b"refs/heads/main"), None);
    }

    /// Records as (shared prefix length, suffix, value type, value).
    fn table(version: u8, records: &[(u8, &str, u8, Vec<u8>)]) -> Vec<u8> {
        let mut t = b"REFT".to_vec();
        t.push(version);
        t.resize(24, 0);
        if version == 2 {
            t.extend_from_slice(b"s256");
        }
        let block = t.len();
        t.extend_from_slice(&[b'r', 0, 0, 0]);
        for (shared, suffix, kind, value) in records {
            t.extend_from_slice(&[*shared, (suffix.len() as u8) << 3 | kind]);
            t.extend_from_slice(suffix.as_bytes());
            t.push(0);
            t.extend_from_slice(value);
        }
        t.extend_from_slice(&[0, 0, 28, 0, 1]);
        let len = (t.len() as u32).to_be_bytes();
        t[block + 1..block + 4].copy_from_slice(&len[1..]);
        t
    }

    #[test]
    fn reftable_records() {
        let symref = |to: &str| [&[to.len() as u8], to.as_bytes()].concat();
        let t = table(
            1,
            &[
                (0, "AUTO_MERGE", 1, vec![7; 20]),
                (0, "HEAD", 3, symref("refs/heads/a/b")),
                (4, "S", 2, [vec![0xab; 20], vec![1; 20]].concat()),
                (0, "refs/heads/x", 0, vec![]),
            ],
        );
        assert_eq!(find_in_table(&t, b"HEAD"), Some(Some(head_ref("refs/heads/a/b"))));
        assert_eq!(find_in_table(&t, b"HEADS"), Some(Some(Head::Commit("abababa".into()))), "prefix-compressed key");
        assert_eq!(find_in_table(&t, b"refs/heads/x"), Some(None), "deleted here, whatever older tables say");
        assert_eq!(find_in_table(&t, b"B"), None);
        let t = table(2, &[(0, "HEAD", 1, vec![0x12; 32])]);
        assert_eq!(find_in_table(&t, b"HEAD"), Some(Some(Head::Commit("1212121".into()))));
    }

    #[test]
    fn malformed_tables_are_harmless() {
        let good = unhex(REAL_TABLE);
        for len in 0..good.len() {
            find_in_table(&good[..len], b"HEAD");
        }
        for at in 0..good.len() {
            for v in [0, 1, 0x7f, 0x80, 0xff] {
                let mut bad = good.clone();
                bad[at] = v;
                find_in_table(&bad, b"HEAD");
                bad[at..].fill(v);
                find_in_table(&bad, b"HEAD");
            }
        }
    }

    #[test]
    fn head_contents() {
        let branch = |raw: &str| match parse_head(raw.as_bytes()) {
            Some(Head::Ref(r)) => short_name(&r),
            other => panic!("{raw:?}: {other:?}"),
        };
        assert_eq!(branch("ref: refs/heads/main\n"), "main");
        assert_eq!(branch("ref:refs/heads/feature/a-b\r\n"), "feature/a-b");
        assert_eq!(branch("ref: refs/remotes/origin/x"), "remotes/origin/x");
        assert_eq!(branch("ref: refs/heads/a\u{1b}]0;x\u{7}\u{202e}b"), "a]0;xb");
        assert_eq!(branch(&format!("ref: refs/heads/{}", "é".repeat(4000))).chars().count(), 256);
        let sha = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(parse_head(sha.as_bytes()), Some(Head::Commit("0123456".into())));
        for junk in ["", "\n", "0123", "main", &sha.replace('0', "g"), "\u{0}\u{0}", "éééééééééééééééééééééééé"]
        {
            assert_eq!(parse_head(junk.as_bytes()), None, "{junk:?}");
        }
    }

    #[test]
    #[cfg(windows)]
    fn network_paths() {
        for p in [r"\\srv\Share\x", "//srv/share/x", r"\\?\UNC\srv\share\x"] {
            assert_eq!(share(Path::new(p)), Some(("srv".into(), "share".into())), "{p}");
            assert_eq!(info(Path::new(p)), None);
        }
        assert!(share(Path::new(r"\\.\pipe\x")).is_some());
        assert_eq!(share(Path::new(r"C:\x")), None);
        assert_eq!(share(Path::new(r"\\?\C:\x")), None);
        assert!(is_wsl(&share(Path::new("//wsl.localhost/Ubuntu/home")).unwrap()));
        assert_eq!(simplify(r"\\?\C:\x".into()), Path::new(r"C:\x"));
        assert_eq!(simplify(r"\\?\UNC\wsl$\Ubuntu\x".into()), Path::new(r"\\wsl$\Ubuntu\x"));
    }
}
