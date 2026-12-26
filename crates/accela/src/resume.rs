//! Which programs can be started again when a session comes back, and how.
//!
//! The command line comes from shell integration, so it is untrusted: any program can print
//! those marks. Only known programs, by their bare name and without any shell syntax, are
//! ever typed again.

/// Coding agents: they come back into their last conversation.
const AGENTS: [&str; 3] = ["opencode", "claude", "codex"];
/// Editors and monitors: started again with the files they had.
const TOOLS: [&str; 9] = ["nvim", "vim", "vi", "hx", "helix", "nano", "micro", "lazygit", "btop"];
const MAX_LINE: usize = 300;

/// The line to type to get back what `line` was running, if it is safe to do so.
pub fn command(line: &str) -> Option<String> {
    let line = line.trim();
    let plain = |c: char| c.is_alphanumeric() || " _./\\~@=:+,-".contains(c);
    if line.len() > MAX_LINE || !line.chars().all(plain) {
        return None;
    }
    let mut words: Vec<&str> = line.split_whitespace().collect();
    let (&program, args) = words.split_first()?;
    // A path could name anything, `./vim` in a downloaded folder included.
    if program.contains(['/', '\\']) {
        return None;
    }
    let name = program.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".cmd")).unwrap_or(&name);
    if TOOLS.contains(&name) {
        // Options of editors can run scripts.
        return args.iter().all(|a| !a.starts_with(['-', '+'])).then(|| words.join(" "));
    }
    if !AGENTS.contains(&name) {
        return None;
    }
    // Subcommands (`claude mcp list`) and one-shot runs are not a conversation to go back to.
    let value = |i: usize| !args[i].starts_with('-') && (i == 0 || !args[i - 1].starts_with('-'));
    let has = |flags: &[&str]| args.iter().any(|a| flags.contains(&a.split('=').next().unwrap_or(a)));
    if name == "codex" {
        if args.first() == Some(&"resume") {
            return Some(words.join(" "));
        }
        return (0..args.len()).all(|i| !value(i)).then(|| format!("{program} resume --last"));
    }
    if (0..args.len()).any(value) || has(&["-p", "--print", "-h", "--help", "-v", "--version"]) {
        return None;
    }
    let resumes: &[&str] = match name {
        "opencode" => &["-c", "--continue", "-s", "--session"],
        _ => &["-c", "--continue", "-r", "--resume", "--session-id"],
    };
    if !has(resumes) {
        words.push("--continue");
    }
    Some(words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::command;

    #[test]
    fn agents_continue_their_conversation() {
        for (line, again) in [
            ("opencode", "opencode --continue"),
            ("opencode --auto", "opencode --auto --continue"),
            ("opencode --auto --continue", "opencode --auto --continue"),
            ("opencode -s ses_1", "opencode -s ses_1"),
            ("claude --model opus", "claude --model opus --continue"),
            ("claude --resume", "claude --resume"),
            ("codex", "codex resume --last"),
            ("codex resume abc", "codex resume abc"),
            ("nvim src/main.rs", "nvim src/main.rs"),
        ] {
            assert_eq!(command(line).as_deref(), Some(again), "{line}");
        }
    }

    #[test]
    fn nothing_else_is_ever_typed() {
        for line in [
            "",
            "rm -rf .",
            "cargo run",
            "sudo vim x",
            "./vim x",
            "/tmp/opencode",
            "vim x; rm y",
            "vim $(id)",
            "vim x\nid",
            "vim -S evil.vim",
            "vim +q x",
            "claude mcp list",
            "claude -p hi",
            "opencode run fix",
            "codex exec ls",
            "opencode | tee log",
        ] {
            assert_eq!(command(line), None, "{line:?}");
        }
    }
}
