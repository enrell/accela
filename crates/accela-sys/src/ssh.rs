//! Hand a file to the machine an `ssh` is connected to, so that a program over there can
//! open it: pasting a picture into an agent that runs on a server.
//!
//! The terminal only sees the text of that session, so this makes a connection of its own,
//! to the same place and with the same options. It never asks for anything: it works when a
//! key, an agent or a shared connection (`ControlPath`) lets the user in.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Files larger than this aren't sent. What opencode accepts, and more than others do.
pub const MAX_BYTES: usize = 20 << 20;

/// Where an `ssh` command line goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// `host`, `user@host`, `ssh://...` or a name from the configuration.
    pub destination: String,
    /// The options that decide where and how to connect.
    options: Vec<String>,
    /// The program, if it was started by its full path.
    program: Option<PathBuf>,
}

/// The options of ssh that take a value.
const WITH_VALUE: &str = "BbcDEeFIiJLlmOopPQRSWw";
/// Those that matter for connecting. Forwardings, the command and the like belong to the
/// user's session.
const TO_CONNECT: &str = "BbcFIiJlmopPS";
const FLAGS_TO_CONNECT: &str = "46C";
/// `-o` settings that would keep the connection from running a command with our input.
const SESSION_SETTINGS: [&str; 3] = ["sessiontype", "stdinnull", "forkafterauthentication"];

impl Target {
    /// From the command line of a running `ssh`.
    pub fn parse(cmdline: &[String]) -> Option<Self> {
        let (program, mut args) = cmdline.split_first()?;
        let program = Some(PathBuf::from(program)).filter(|p| p.is_absolute());
        let mut options = Vec::new();
        let mut destination = None;
        while let Some((arg, rest)) = args.split_first() {
            args = rest;
            let Some(letters) = arg.strip_prefix('-').filter(|l| !l.is_empty()) else {
                if destination.is_some() {
                    break; // the command to run there
                }
                destination = Some(arg.clone());
                continue;
            };
            if letters == "-" {
                destination = destination.or_else(|| args.first().cloned());
                break;
            }
            for (i, letter) in letters.char_indices() {
                if !WITH_VALUE.contains(letter) {
                    if FLAGS_TO_CONNECT.contains(letter) {
                        options.push(format!("-{letter}"));
                    }
                    continue;
                }
                let mut value = letters[i + letter.len_utf8()..].to_string();
                if value.is_empty() {
                    let (next, rest) = args.split_first()?;
                    (value, args) = (next.clone(), rest);
                }
                let name = value.split(['=', ' ']).next().unwrap_or("").to_ascii_lowercase();
                let ours = letter == 'o' && SESSION_SETTINGS.contains(&name.as_str());
                if TO_CONNECT.contains(letter) && !ours {
                    options.extend([format!("-{letter}"), value]);
                }
                break;
            }
        }
        let destination = destination.filter(|d| !d.is_empty() && !d.starts_with('-'))?;
        Some(Self { destination, options, program })
    }

    /// The host, for people.
    pub fn host(&self) -> String {
        let name = self.destination.trim_start_matches("ssh://");
        let name = name.rsplit_once('@').map_or(name, |(_, host)| host);
        name.chars().filter(|c| !c.is_control()).take(64).collect()
    }

    /// Everything after the program. For most settings ssh keeps the first value it sees, so
    /// ours go before the user's.
    fn arguments(&self) -> Vec<String> {
        let settings = [
            "BatchMode=yes",
            "ConnectTimeout=10",
            "ServerAliveInterval=5",
            "ServerAliveCountMax=3",
            "ClearAllForwardings=yes",
            "PermitLocalCommand=no",
            "RemoteCommand=none",
            "RequestTTY=no",
        ];
        let mut out: Vec<String> = settings.iter().flat_map(|s| ["-o".to_string(), s.to_string()]).collect();
        out.extend(["-T".into(), "-a".into(), "-x".into()]);
        out.extend(self.options.iter().cloned());
        out.extend(["--".into(), self.destination.clone()]);
        out
    }
}

/// What comes before the path in the answer: login scripts may print things too.
const ANSWER: &str = "accela-file:";

/// Store standard input in a new directory only the user can enter, and say where. For any
/// login shell: the outer command is one that all of them understand.
fn script(extension: &str) -> String {
    format!(
        "exec sh -c 'umask 077; d=$(mktemp -d \"${{TMPDIR:-/tmp}}/accela-XXXXXX\") && \
         cat > \"$d/image.{extension}\" && echo \"{ANSWER}$d/image.{extension}\"'"
    )
}

fn answer(stdout: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(stdout).ok()?;
    let path = text.lines().rev().find_map(|l| l.trim_end().strip_prefix(ANSWER))?;
    (path.starts_with('/') && !path.chars().any(char::is_control)).then(|| path.to_string())
}

/// Copy `data` to a new file on the other machine and return its path there. `dir` is where
/// the user's `ssh` was started: `-i` and `-F` may be relative to it. Takes as long as the
/// network does; don't call it from the UI thread.
pub fn send(target: &Target, data: &[u8], extension: &str, dir: Option<&Path>) -> io::Result<String> {
    if data.len() > MAX_BYTES {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("larger than {} MB", MAX_BYTES >> 20)));
    }
    if extension.is_empty() || !extension.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let program = target.program.as_deref().unwrap_or(Path::new("ssh"));
    let mut cmd = Command::new(program);
    cmd.args(target.arguments()).arg(script(extension));
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = dir.filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;
    // If it doesn't take it all, it says why on its way out.
    let written = child.stdin.take().expect("piped").write_all(data);
    let out = child.wait_with_output()?;
    match answer(&out.stdout) {
        Some(path) if out.status.success() && written.is_ok() => Ok(path),
        _ => Err(io::Error::other(reason(&out.stderr))),
    }
}

/// The last thing ssh, or the other machine, said.
fn reason(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no answer");
    line.chars().filter(|c| !c.is_control()).take(160).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Option<Target> {
        Target::parse(&line.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    fn options(line: &str) -> String {
        parse(line).unwrap().options.join(" ")
    }

    #[test]
    fn destinations() {
        let to = |line: &str| parse(line).map(|t| t.destination);
        assert_eq!(to("ssh box").as_deref(), Some("box"));
        assert_eq!(to("ssh -p 22 me@box tmux attach").as_deref(), Some("me@box"));
        assert_eq!(to("ssh -tp2222 box -v uptime").as_deref(), Some("box"));
        assert_eq!(to("ssh -- box").as_deref(), Some("box"));
        assert_eq!(to("ssh"), None);
        assert_eq!(to("ssh -p"), None);
        assert_eq!(to("ssh -- -oProxyCommand=x"), None);
        assert_eq!(parse("ssh ssh://me@box:22").unwrap().host(), "box:22");
    }

    #[test]
    fn only_what_it_takes_to_connect_is_kept() {
        assert_eq!(options("ssh -i key -J jump -p2222 -4 box"), "-i key -J jump -p 2222 -4");
        assert_eq!(options("ssh -NfL 8080:localhost:80 -R 1:2:3 -D 9 -A -X -t box"), "");
        assert_eq!(options("ssh box -l me -o User=x cmd -p 1"), "-l me -o User=x");
        assert_eq!(options("ssh -o SessionType=none -oStdinNull=yes -o Port=5 box"), "-o Port=5");
        let args = parse("ssh -o BatchMode=no box").unwrap().arguments();
        let at = |s: &str| args.iter().position(|a| a == s).unwrap();
        assert!(at("BatchMode=yes") < at("BatchMode=no"));
        assert_eq!(args[args.len() - 2..], ["--", "box"]);
    }

    #[test]
    fn answers() {
        assert_eq!(
            answer(b"motd\naccela-file:/tmp/accela-x/image.png\r\n").as_deref(),
            Some("/tmp/accela-x/image.png")
        );
        assert_eq!(answer(b"motd\n"), None);
        assert_eq!(answer(b"accela-file:relative\n"), None);
        assert_eq!(answer(b"accela-file:/tmp/\x1b[31m\n"), None);
        assert_eq!(reason(b"Warning: x\r\nPermission denied (publickey).\r\n"), "Permission denied (publickey).");
        assert_eq!(reason(b""), "no answer");
    }

    /// The script does what it says, whatever ssh hands it to.
    #[cfg(unix)]
    #[test]
    fn the_script_stores_its_input() {
        use std::os::unix::fs::PermissionsExt;
        let mut child = Command::new("sh")
            .args(["-c", &script("png")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"\x89PNG\0\r\n").unwrap();
        let path = PathBuf::from(answer(&child.wait_with_output().unwrap().stdout).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"\x89PNG\0\r\n");
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let dir = path.parent().unwrap();
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
