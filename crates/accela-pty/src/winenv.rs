//! The environment of a Windows child process.
//!
//! Names are case-insensitive (`Path`, `PATH`), the block handed to `CreateProcessW` must be
//! sorted, and it carries hidden entries such as `=C:` (the current directory of each drive)
//! that `cmd.exe` relies on. Strings stay UTF-16 so that whatever the parent has, valid
//! Unicode or not, reaches the child untouched.

use crate::{Command, HINT_ENV, TERM_ENV};
use std::cmp::Ordering;

/// Lists the variables WSL carries over from the Windows side: `NAME[/flags]:NAME...`.
const WSLENV: &str = "WSLENV";

pub(crate) struct Env {
    vars: Vec<(Vec<u16>, Vec<u16>)>,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Uppercase like Windows compares names: unit by unit, without changing the length. The few
/// letters whose Unicode uppercase is an ASCII one (dotless i, long s) stay as they are.
fn upper(u: u16) -> u16 {
    if u < 0x80 {
        return if (b'a' as u16..=b'z' as u16).contains(&u) { u - 32 } else { u };
    }
    let mut mapped = char::from_u32(u as u32).into_iter().flat_map(char::to_uppercase);
    match (mapped.next(), mapped.next()) {
        (Some(c), None) if (0x80..0x10000).contains(&(c as u32)) => c as u16,
        _ => u,
    }
}

fn compare(a: &[u16], b: &[u16]) -> Ordering {
    a.iter().map(|&u| upper(u)).cmp(b.iter().map(|&u| upper(u)))
}

/// Whether the pair can be stored in a block without being read back as something else.
/// (An `=` in front is how the hidden variables look.)
fn is_storable(name: &[u16], value: &[u16]) -> bool {
    !name.is_empty() && !name[1..].contains(&(b'=' as u16)) && !name.contains(&0) && !value.contains(&0)
}

impl Env {
    /// The parent's variables, minus `cmd.env_remove`, plus the terminal's, plus `cmd.env`.
    pub fn new(parent: impl IntoIterator<Item = (Vec<u16>, Vec<u16>)>, cmd: &Command) -> Self {
        let mut env = Self { vars: parent.into_iter().filter(|(k, v)| is_storable(k, v)).collect() };
        for name in &cmd.env_remove {
            env.remove(&utf16(name));
        }
        for (name, value) in HINT_ENV {
            if env.get(name).is_none() {
                env.set(name, value);
            }
        }
        let own = cmd.env.iter().map(|(k, v)| (k.as_str(), v.as_str()));
        for (name, value) in TERM_ENV.into_iter().chain(own) {
            env.set(name, value);
        }
        let wslenv = with_terminal_variables(env.get(WSLENV).unwrap_or_default());
        env.set(WSLENV, &wslenv);
        env
    }

    fn remove(&mut self, name: &[u16]) {
        self.vars.retain(|(k, _)| compare(k, name).is_ne());
    }

    fn set(&mut self, name: &str, value: &str) {
        let (name, value) = (utf16(name), utf16(value));
        if is_storable(&name, &value) {
            self.remove(&name);
            self.vars.push((name, value));
        }
    }

    pub fn get(&self, name: &str) -> Option<String> {
        let name = utf16(name);
        self.vars.iter().find(|(k, _)| compare(k, &name).is_eq()).map(|(_, v)| String::from_utf16_lossy(v))
    }

    /// The block for `CREATE_UNICODE_ENVIRONMENT`: `NAME=value\0`... in order, then `\0`.
    pub fn block(mut self) -> Vec<u16> {
        self.vars.sort_by(|(a, _), (b, _)| compare(a, b));
        // A parent started by Cygwin can hold both `PATH` and `Path`. Lookups find the first.
        self.vars.dedup_by(|(b, _), (a, _)| compare(a, b).is_eq());
        let mut block = Vec::new();
        for (name, value) in &self.vars {
            block.extend_from_slice(name);
            block.push(b'=' as u16);
            block.extend_from_slice(value);
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        block
    }
}

/// `wslenv` with the terminal's variables added, so that a shell inside WSL knows where it
/// is running. Entries the user already has keep their flags.
fn with_terminal_variables(wslenv: String) -> String {
    let mut list = wslenv.trim_end_matches(':').to_string();
    for (name, _) in TERM_ENV.into_iter().chain(HINT_ENV) {
        if !wslenv.split(':').any(|entry| entry.split('/').next() == Some(name)) {
            if !list.is_empty() {
                list.push(':');
            }
            list.push_str(name);
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(parent: &[(&str, &str)], cmd: &Command) -> Env {
        Env::new(parent.iter().map(|(k, v)| (utf16(k), utf16(v))), cmd)
    }

    fn entries(env: Env) -> Vec<String> {
        let block = env.block();
        let body = block.strip_suffix(&[0, 0]).expect("double NUL at the end");
        body.split(|&u| u == 0).map(|e| String::from_utf16(e).unwrap()).collect()
    }

    fn cmd() -> Command {
        Command::new("x")
    }

    #[test]
    fn terminal_variables_replace_the_parents() {
        let e = env(&[("Term", "dumb"), ("term_program", "other"), ("X", "1")], &cmd());
        assert_eq!(e.get("TERM").as_deref(), Some("xterm-256color"));
        assert_eq!(e.get("ColorTerm").as_deref(), Some("truecolor"));
        assert_eq!(e.get("TERM_PROGRAM").as_deref(), Some("accela"));
        assert_eq!(e.get("TERM_PROGRAM_VERSION").as_deref(), Some(env!("CARGO_PKG_VERSION")));
        let all = entries(e);
        assert_eq!(all.iter().filter(|v| v.to_ascii_uppercase().starts_with("TERM=")).count(), 1, "{all:?}");
        assert!(all.contains(&"X=1".to_string()));
    }

    #[test]
    fn overrides_and_removals_ignore_case() {
        let c = cmd().env("PATH", r"C:\new").env("TERM", "vt100").env_remove("secret").env_remove("ÇA");
        let e = env(&[("Path", r"C:\old"), ("SECRET", "s"), ("Secret2", "kept"), ("ça", "x")], &c);
        assert_eq!(e.get("path").as_deref(), Some(r"C:\new"));
        assert_eq!(e.get("TERM").as_deref(), Some("vt100"));
        assert_eq!(e.get("SECRET"), None);
        assert_eq!(e.get("ça"), None);
        assert_eq!(e.get("SECRET2").as_deref(), Some("kept"));
        assert_eq!(entries(e).iter().filter(|v| v.to_ascii_uppercase().starts_with("PATH=")).count(), 1);
    }

    #[test]
    fn a_removed_variable_can_be_set_again() {
        let e = env(&[("A", "parent")], &cmd().env_remove("a").env("A", "own"));
        assert_eq!(e.get("A").as_deref(), Some("own"));
    }

    #[test]
    fn block_is_sorted_without_regard_to_case_and_keeps_hidden_variables() {
        let parent =
            [("b", "2"), ("=C:", r"C:\x"), ("A_", "u"), ("a", "1"), ("AB", "ab"), ("=::", r"::\"), ("Path", "p")];
        let all = entries(env(&parent, &cmd()));
        let names: Vec<&str> = all.iter().map(|e| &e[..e[1..].find('=').unwrap() + 1]).collect();
        let head =
            ["=::", "=C:", "a", "AB", "A_", "b", "CLAUDE_CODE_FORCE_TERMINAL_IMAGES", "COLORTERM", "Path", "TERM"];
        assert_eq!(names[..head.len()], head);
        assert!(all.contains(&r"=C:=C:\x".to_string()));
    }

    #[test]
    fn duplicates_of_the_parent_collapse_to_the_first() {
        let all = entries(env(&[("PATH", "first"), ("Path", "second")], &cmd()));
        let paths: Vec<_> = all.iter().filter(|e| e.to_ascii_uppercase().starts_with("PATH=")).collect();
        assert_eq!(paths, ["PATH=first"]);
    }

    #[test]
    fn malformed_variables_cannot_smuggle_others_in() {
        let c = cmd().env("A", "x\0EVIL=1").env("B\0EVIL", "1").env("", "x").env("C=EVIL", "1").env("OK", "a=b");
        let all = entries(env(&[], &c));
        assert!(!all.iter().any(|e| e.contains("EVIL")), "{all:?}");
        assert!(all.contains(&"OK=a=b".to_string()));
    }

    #[test]
    fn invalid_unicode_survives() {
        let lone = vec![0xd800u16, b'x' as u16];
        let block = Env::new([(utf16("V"), lone.clone())], &cmd()).block();
        assert!(block.windows(2).any(|w| w == lone));
    }

    #[test]
    fn an_empty_environment_is_still_terminated() {
        assert_eq!(Env { vars: Vec::new() }.block(), [0, 0]);
    }

    #[test]
    fn letters_that_fold_to_ascii_stay_apart() {
        for (a, b) in [("ı", "I"), ("ſ", "S"), ("ß", "SS")] {
            assert!(compare(&utf16(a), &utf16(b)).is_ne());
        }
        assert!(compare(&utf16("éÿ"), &utf16("ÉŸ")).is_eq());
    }

    #[test]
    fn hints_give_way_to_the_user() {
        let hint = |parent: &[(&str, &str)]| env(parent, &cmd()).get("CLAUDE_CODE_FORCE_TERMINAL_IMAGES");
        assert_eq!(hint(&[]).as_deref(), Some("1"));
        assert_eq!(hint(&[("CLAUDE_CODE_FORCE_TERMINAL_IMAGES", "0")]).as_deref(), Some("0"));
    }

    #[test]
    fn wslenv_is_extended_once() {
        const ALL: &str = "TERM:COLORTERM:TERM_PROGRAM:TERM_PROGRAM_VERSION:CLAUDE_CODE_FORCE_TERMINAL_IMAGES";
        let get = |v: &str| env(&[("WSLENV", v)], &cmd()).get("WSLENV").unwrap();
        assert_eq!(env(&[], &cmd()).get("WSLENV").as_deref(), Some(ALL));
        assert_eq!(get(ALL), ALL);
        assert_eq!(get("GOPATH/l:"), format!("GOPATH/l:{ALL}"));
        assert_eq!(get("TERM/u:X"), format!("TERM/u:X{}", &ALL[4..]));
        let own = env(&[("WSLENV", "PARENT")], &cmd().env("WSLENV", "MINE/p"));
        assert_eq!(own.get("WSLENV"), Some(format!("MINE/p:{ALL}")));
    }
}
