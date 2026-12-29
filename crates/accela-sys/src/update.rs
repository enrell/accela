//! New versions: what the latest release on GitHub is, its Windows installer checked against
//! the digest GitHub publishes, and running it once accela has left.
//!
//! The transport is the system's curl, so TLS and proxies stay the system's business. Only
//! HTTPS, and only the files of our own repository.

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const REPOSITORY: &str = "enrell/accela";
const MAX_ANSWER: usize = 1 << 20;
const MAX_INSTALLER: u64 = 100 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// `0.5.0`, without the `v`.
    pub version: String,
    /// For this architecture, if the release has one with a digest.
    pub installer: Option<Installer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installer {
    pub name: String,
    pub url: String,
    /// Lower-case hex.
    pub sha256: String,
}

/// `v1.2.3` or `1.2.3`. Anything else, pre-releases included, is not a version of ours.
fn numbers(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.strip_prefix('v').unwrap_or(version).split('.');
    let mut out = [0; 3];
    for n in &mut out {
        let part = parts.next().filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))?;
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((numbers(candidate), numbers(current)), (Some(a), Some(b)) if a > b)
}

/// The architecture as the installers are named.
fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" }
}

/// Read GitHub's answer about one release.
fn parse_release(json: &[u8], arch: &str) -> Option<Release> {
    let release: serde_json::Value = serde_json::from_slice(json).ok()?;
    if release["draft"].as_bool() == Some(true) || release["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let tag = release["tag_name"].as_str()?;
    numbers(tag)?;
    let version = tag.strip_prefix('v')?.to_string();
    let name = format!("accela-v{version}-{arch}-setup.exe");
    // Built here and compared, so an answer can't send us anywhere else.
    let url = format!("https://github.com/{REPOSITORY}/releases/download/v{version}/{name}");
    let installer = release["assets"].as_array().and_then(|assets| {
        let asset = assets.iter().find(|a| a["name"].as_str() == Some(&name))?;
        if asset["browser_download_url"].as_str() != Some(&url) {
            return None;
        }
        let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?.to_ascii_lowercase();
        let hex = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
        hex.then(|| Installer { name: name.clone(), url: url.clone(), sha256 })
    });
    Some(Release { version, installer })
}

fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: we have no console, and curl must not open one.
        command.creation_flags(0x0800_0000);
    }
    command
}

fn curl(args: &[&str]) -> io::Result<Vec<u8>> {
    // By its full path on Windows: never whatever is called curl in the current directory.
    let program = match std::env::var_os("SystemRoot").filter(|_| cfg!(windows)) {
        Some(root) => PathBuf::from(root).join(r"System32\curl.exe"),
        None => "curl".into(),
    };
    let fixed = ["-q", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "20"];
    let out = command(program).args(fixed).args(["-A", "accela"]).args(args).output()?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(io::Error::other(if why.is_empty() { format!("curl: {}", out.status) } else { why }));
    }
    Ok(out.stdout)
}

/// Ask GitHub for the latest release. Blocks for as long as the network takes.
pub fn latest() -> io::Result<Release> {
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let answer = curl(&["--max-time", "30", "-H", "Accept: application/vnd.github+json", &url])?;
    let release = (answer.len() <= MAX_ANSWER).then(|| parse_release(&answer, arch())).flatten();
    release.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unexpected answer about the latest release"))
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?.take(MAX_INSTALLER);
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1 << 16];
    loop {
        match file.read(&mut buf)? {
            0 => break,
            n => hash.update(&buf[..n]),
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether the file is still the one the release published.
pub fn verify(path: &Path, installer: &Installer) -> bool {
    sha256(path).is_ok_and(|h| h == installer.sha256)
}

/// Fetch the installer into `dir`, which is emptied of earlier ones. A file that doesn't match
/// its digest is deleted.
pub fn download(installer: &Installer, dir: &Path) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(&installer.name);
    if verify(&path, installer) {
        return Ok(path);
    }
    for old in std::fs::read_dir(dir)?.flatten() {
        let name = old.file_name();
        if name.to_string_lossy().starts_with("accela-v") {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let partial = dir.join(format!("{}.part", installer.name));
    let target = partial.to_string_lossy().into_owned();
    let max = MAX_INSTALLER.to_string();
    curl(&["--max-time", "900", "--max-filesize", &max, "-o", &target, &installer.url])?;
    if !verify(&partial, installer) {
        let _ = std::fs::remove_file(&partial);
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the download does not match its checksum"));
    }
    std::fs::rename(&partial, &path)?;
    Ok(path)
}

/// Whether this accela was put there by the Windows installer, which can then update it. A
/// portable copy or a build of one's own is left alone.
pub fn installed_by_installer(exe: &Path) -> bool {
    cfg!(windows) && exe.parent().is_some_and(|dir| dir.join("unins000.exe").is_file())
}

/// Start the installer, silently. It waits for this process to end before touching anything,
/// and opens accela again if `relaunch`. `private_env` are variables it must not pass on.
pub fn install(setup: &Path, relaunch: bool, private_env: &[&str]) -> io::Result<()> {
    let mut command = Command::new(setup);
    command.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"]);
    command.arg(format!("/WAITPID={}", std::process::id()));
    if relaunch {
        command.arg("/RELAUNCH=1");
    }
    for name in private_env {
        command.env_remove(name);
    }
    command.spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, url_version: &str, digest: &str) -> String {
        let name = "accela-v0.5.0-x64-setup.exe";
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"assets":[{{"name":"{name}",
            "browser_download_url":"https://github.com/enrell/accela/releases/download/v{url_version}/{name}",
            "digest":"{digest}"}}]}}"#
        )
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(is_newer("0.10.0", "0.9.9") && is_newer("v1.0.0", "0.4.1"));
        assert!(!is_newer("0.4.1", "0.4.1") && !is_newer("0.4.0", "0.4.1"));
        for odd in ["1.0.0-rc1", "1.0", "1.0.0.0", "", "v+1.0.0", "1..0"] {
            assert!(!is_newer(odd, "0.0.0"), "{odd}");
        }
    }

    #[test]
    fn only_our_installer_with_a_digest_is_taken() {
        let digest = format!("sha256:{}", "AB".repeat(32));
        let found = parse_release(release("v0.5.0", "0.5.0", &digest).as_bytes(), "x64").unwrap();
        assert_eq!(found.version, "0.5.0");
        assert_eq!(found.installer.unwrap().sha256, "ab".repeat(32));
        // Another architecture, a file from elsewhere, or no usable digest: nothing to install.
        for (json, arch) in [
            (release("v0.5.0", "0.5.0", &digest), "arm64"),
            (release("v0.5.0", "0.4.0", &digest), "x64"),
            (release("v0.5.0", "0.5.0", "sha256:1234"), "x64"),
            (release("v0.5.0", "0.5.0", ""), "x64"),
        ] {
            assert_eq!(parse_release(json.as_bytes(), arch).unwrap().installer, None);
        }
        assert_eq!(parse_release(release("../x", "0.5.0", &digest).as_bytes(), "x64"), None);
        assert_eq!(parse_release(b"<html>", "x64"), None);
    }

    #[test]
    fn a_changed_file_fails_the_check() {
        let dir = std::env::temp_dir().join(format!("accela-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("setup.exe");
        std::fs::write(&path, b"abc").unwrap();
        let installer = Installer {
            name: "setup.exe".into(),
            url: String::new(),
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        assert!(verify(&path, &installer));
        std::fs::write(&path, b"abd").unwrap();
        assert!(!verify(&path, &installer));
        assert!(!installed_by_installer(&path));
        std::fs::write(dir.join("unins000.exe"), b"").unwrap();
        assert_eq!(installed_by_installer(&path), cfg!(windows));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Against GitHub itself: `ACCELA_TEST_NETWORK=1 cargo test -p accela-sys latest_release`.
    #[test]
    fn latest_release_downloads_and_checks_out() {
        if std::env::var_os("ACCELA_TEST_NETWORK").is_none() {
            return eprintln!("skipping: no ACCELA_TEST_NETWORK");
        }
        let release = latest().unwrap();
        let installer = release.installer.expect("an installer");
        let dir = std::env::temp_dir().join(format!("accela-download-{}", std::process::id()));
        let path = download(&installer, &dir).unwrap();
        assert!(verify(&path, &installer));
        eprintln!("{} {} bytes, checksum ok", installer.name, path.metadata().unwrap().len());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
