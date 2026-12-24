//! Building Windows command lines.
//!
//! A Windows process receives one string and splits it itself, so the quoting has to match
//! whoever does the splitting. There are three of them:
//! - almost every program: the `CommandLineToArgvW` / C runtime rules ([`standard`]);
//! - `cmd.exe`: its own language, in which everything after `/c` is code ([`cmd_exe`]);
//! - batch files, which only `cmd.exe` can run, so their arguments go through its parser even
//!   though the caller asked for a program with arguments ([`batch`]). Quoting those with the
//!   standard rules lets an argument run commands (CVE-2024-24576, "BatBadBut").

use std::io;

/// `CreateProcessW` takes at most this many UTF-16 units, including the final NUL.
const MAX_LINE: usize = 32767;
/// `cmd.exe` stops here.
const MAX_CMD_LINE: usize = 8191;

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what)
}

/// NUL-terminated UTF-16, ready for `CreateProcessW`.
fn finish(line: String, max: usize) -> io::Result<Vec<u16>> {
    if line.contains('\0') {
        return Err(invalid("nul byte in argument"));
    }
    let line: Vec<u16> = line.encode_utf16().chain([0]).collect();
    if line.len() > max { Err(invalid("command line too long")) } else { Ok(line) }
}

/// A command line for a program that splits its arguments the usual way.
pub(crate) fn standard(program: &str, args: &[String]) -> io::Result<Vec<u16>> {
    let mut line = program_name(program)?;
    for a in args {
        line.push(' ');
        push_arg(&mut line, a);
    }
    finish(line, MAX_LINE)
}

/// The first word follows simpler rules than the rest: quotes group, nothing escapes them.
fn program_name(program: &str) -> io::Result<String> {
    if program.contains('"') {
        return Err(invalid("quote in program name"));
    }
    Ok(if program.contains(char::is_whitespace) { format!("\"{program}\"") } else { program.to_string() })
}

/// Quote `arg` so that `CommandLineToArgvW` and the C runtime give it back unchanged:
/// backslashes are literal except in front of a quote, where they come in pairs.
fn push_arg(line: &mut String, arg: &str) {
    let quote = arg.is_empty() || arg.contains(char::is_whitespace);
    if quote {
        line.push('"');
    }
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        line.push(c);
    }
    if quote {
        line.extend(std::iter::repeat_n('\\', backslashes));
        line.push('"');
    }
}

/// A command line for `cmd.exe` itself.
///
/// What follows `/c` or `/k` is not a list of arguments but a command in cmd's language, the
/// way a script follows `sh -c`: it is handed over as written, never escaped, so that
/// `["/c", "dir \"C:\\My Files\" & pause"]` means what it says. As with `sh -c`, text from an
/// untrusted source doesn't belong there. With several words after the switch, those with
/// spaces are quoted, as they must have been when the user typed them.
pub(crate) fn cmd_exe(program: &str, args: &[String]) -> io::Result<Vec<u16>> {
    let is_command = |a: &String| ["/c", "/k", "/r"].iter().any(|s| a.eq_ignore_ascii_case(s));
    let switches = args.iter().position(is_command).map_or(args.len(), |i| i + 1);
    let (switches, command) = args.split_at(switches);
    let mut line = program_name(program)?;
    for a in switches {
        line.push(' ');
        push_arg(&mut line, a);
    }
    if !command.is_empty() {
        // cmd removes the first and the last quote and keeps everything in between.
        line.push_str(" \"");
        for (i, word) in command.iter().enumerate() {
            if i > 0 {
                line.push(' ');
            }
            let bare = command.len() == 1 || word.contains('"');
            if !bare && (word.is_empty() || word.contains(char::is_whitespace)) {
                line.push('"');
                line.push_str(word);
                line.push('"');
            } else {
                line.push_str(word);
            }
        }
        line.push('"');
    }
    finish(line, MAX_CMD_LINE)
}

/// A `cmd.exe` command line that runs the batch file `script` with `args` as plain data.
///
/// Every argument that isn't obviously harmless is quoted, which disarms `& | < > ( ) ^`.
/// Two characters stay active inside quotes and need more:
/// - `"` is doubled, which cmd reads as "still quoted";
/// - `%` becomes `%%cd:~,%`: a percent sign followed by an empty slice of a variable that
///   always exists, so no `%NAME%` can form around the caller's text.
///
/// `!` is inert because delayed expansion is switched off. A line break ends a command
/// whatever the quoting, so it is refused.
pub(crate) fn batch(script: &str, args: &[String]) -> io::Result<Vec<u16>> {
    if script.contains('"') || script.ends_with('\\') {
        return Err(invalid("invalid batch file name"));
    }
    // /e:ON: the `%cd:~,%` trick needs command extensions. /v:OFF: no `!NAME!` expansion.
    // /d: no AutoRun commands from the registry. /s: strip exactly the outer quotes.
    let mut line = String::from("cmd.exe /e:ON /v:OFF /d /s /c \"\"");
    for c in script.chars() {
        push_batch_char(&mut line, c)?;
    }
    line.push('"');
    for a in args {
        line.push(' ');
        push_batch_arg(&mut line, a)?;
    }
    line.push('"');
    finish(line, MAX_CMD_LINE)
}

fn push_batch_arg(line: &mut String, arg: &str) -> io::Result<()> {
    let harmless = |c: char| c.is_alphanumeric() || r"#$*+-./:?@\_".contains(c);
    // A trailing backslash would escape the quote of a script that uses `"%~1"`.
    let quote = arg.is_empty() || arg.ends_with('\\') || !arg.chars().all(harmless);
    if !quote {
        line.push_str(arg);
        return Ok(());
    }
    line.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '"' {
            // The script may pass its arguments on to a program with the standard rules.
            line.extend(std::iter::repeat_n('\\', backslashes));
            line.push('"');
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        push_batch_char(line, c)?;
    }
    line.extend(std::iter::repeat_n('\\', backslashes));
    line.push('"');
    Ok(())
}

fn push_batch_char(line: &mut String, c: char) -> io::Result<()> {
    match c {
        '\r' | '\n' => return Err(invalid("line break in an argument to a batch file")),
        '%' => line.push_str("%%cd:~,%"),
        c => line.push(c),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn text(line: io::Result<Vec<u16>>) -> String {
        let line = line.unwrap();
        assert_eq!(line.iter().filter(|&&u| u == 0).count(), 1, "one NUL, at the end");
        String::from_utf16(line.strip_suffix(&[0]).unwrap()).unwrap()
    }

    /// `CommandLineToArgvW` as documented, for the platforms that don't have it.
    fn split(line: &str) -> Vec<String> {
        let mut chars = line.chars().peekable();
        let mut first = String::new();
        let mut quoted = false;
        while let Some(c) = chars.next_if(|c| quoted || !matches!(c, ' ' | '\t')) {
            if c == '"' { quoted = !quoted } else { first.push(c) }
        }
        let mut out = vec![first];
        loop {
            while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
            if chars.peek().is_none() {
                return out;
            }
            let (mut arg, mut quoted) = (String::new(), false);
            while let Some(c) = chars.next_if(|c| quoted || !matches!(c, ' ' | '\t')) {
                match c {
                    '\\' => {
                        let mut n = 1;
                        while chars.next_if_eq(&'\\').is_some() {
                            n += 1;
                        }
                        let before_quote = chars.peek() == Some(&'"');
                        arg.extend(std::iter::repeat_n('\\', if before_quote { n / 2 } else { n }));
                        if before_quote && n % 2 == 1 {
                            arg.push('"');
                            chars.next();
                        }
                    }
                    // Two quotes inside a quoted part are one literal quote.
                    '"' if quoted && chars.next_if_eq(&'"').is_some() => arg.push('"'),
                    '"' => quoted = !quoted,
                    c => arg.push(c),
                }
            }
            out.push(arg);
        }
    }

    /// The real thing.
    #[cfg(windows)]
    fn system_split(line: &str) -> Vec<String> {
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn CommandLineToArgvW(line: *const u16, argc: *mut i32) -> *mut *mut u16;
        }
        let line: Vec<u16> = line.encode_utf16().chain([0]).collect();
        let mut n = 0;
        // Leaked: it's a test.
        let argv = unsafe { CommandLineToArgvW(line.as_ptr(), &mut n) };
        assert!(!argv.is_null());
        (0..n as usize)
            .map(|i| unsafe {
                let p = *argv.add(i);
                let len = (0..).take_while(|&k| *p.add(k) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
            })
            .collect()
    }

    fn assert_round_trip(list: &[&str]) {
        let line = text(standard("prog", &args(list)));
        let want: Vec<&str> = std::iter::once("prog").chain(list.iter().copied()).collect();
        assert_eq!(split(&line), want, "{line}");
        #[cfg(windows)]
        assert_eq!(system_split(&line), want, "{line}");
    }

    #[test]
    fn standard_quoting() {
        let q = |a: &str| text(standard("p", &args(&[a])));
        assert_eq!(q("plain"), "p plain");
        assert_eq!(q(""), r#"p """#);
        assert_eq!(q("a b"), r#"p "a b""#);
        assert_eq!(q(r"C:\dir\"), r"p C:\dir\");
        assert_eq!(q(r"C:\my dir\"), r#"p "C:\my dir\\""#);
        assert_eq!(q(r#"say "hi""#), r#"p "say \"hi\"""#);
        assert_eq!(text(standard(r"C:\Program Files\x.exe", &[])), r#""C:\Program Files\x.exe""#);
    }

    #[test]
    fn standard_round_trip() {
        assert_round_trip(&["a", "b c", "", "\t", r"\", r"\\", r#"""#, r#"\""#, r#"\\""#, r#"a\\\"b"#]);
        assert_round_trip(&[r"c:\a b\", r"x\\ y\\", "\"\"\"", "çã 日本 🦀", "%PATH%", "a&b|c", "--x=\"y z\""]);
        // Every string of up to 5 characters over the ones that matter.
        const ALPHABET: [char; 5] = ['a', ' ', '"', '\\', '\t'];
        for len in 0..=5u32 {
            for mut n in 0..ALPHABET.len().pow(len) {
                let mut s = String::new();
                for _ in 0..len {
                    s.push(ALPHABET[n % ALPHABET.len()]);
                    n /= ALPHABET.len();
                }
                let line = text(standard("p", &args(&[&s, "end"])));
                assert_eq!(split(&line), ["p", &s, "end"], "{line}");
            }
        }
    }

    #[test]
    fn hostile_names_and_lengths_are_refused() {
        for r in [
            standard("a\"b", &[]),
            standard("a", &args(&["x\0y"])),
            standard("a", &args(&[&"x".repeat(MAX_LINE)])),
            cmd_exe("cmd", &args(&["/c", "echo a\0b"])),
            cmd_exe("cmd", &args(&["/c", &"x".repeat(MAX_CMD_LINE)])),
            batch("a.bat", &args(&["x\0"])),
            batch("a.bat", &args(&["x\ncalc"])),
            batch("a.bat", &args(&["x\r"])),
            batch("a\nb.bat", &[]),
            batch("a\".bat", &[]),
            batch("dir\\", &[]),
        ] {
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
        assert_eq!(standard("a", &args(&[&"x".repeat(MAX_LINE - 3)])).unwrap().len(), MAX_LINE);
    }

    #[test]
    fn cmd_gets_its_command_as_written() {
        let q = |a: &[&str]| text(cmd_exe("cmd.exe", &args(a)));
        assert_eq!(q(&[]), "cmd.exe");
        assert_eq!(q(&["/q", "/v:on"]), "cmd.exe /q /v:on");
        assert_eq!(q(&["/c"]), "cmd.exe /c");
        assert_eq!(q(&["/c", "echo hi"]), r#"cmd.exe /c "echo hi""#);
        assert_eq!(q(&["/Q", "/K", r#"dir "C:\a b" & cd"#]), r#"cmd.exe /Q /K "dir "C:\a b" & cd""#);
        assert_eq!(q(&["/c", "echo", "a", "&", "echo", "b c"]), r#"cmd.exe /c "echo a & echo "b c"""#);
        assert_eq!(q(&["/c", "echo", r#""x y""#]), r#"cmd.exe /c "echo "x y"""#);
    }

    #[test]
    fn batch_arguments_are_data() {
        let q = |a: &[&str]| text(batch(r"C:\my dir\x.cmd", &args(a)));
        let head = r#"cmd.exe /e:ON /v:OFF /d /s /c ""C:\my dir\x.cmd""#;
        assert_eq!(q(&[]), format!("{head}\""));
        assert_eq!(q(&["-v", r"C:\x", "é"]), format!("{head} -v C:\\x é\""));
        assert_eq!(q(&[r#"" & calc & ""#]), format!(r#"{head} """ & calc & """""#));
        assert_eq!(q(&["%PATH%"]), format!(r#"{head} "%%cd:~,%PATH%%cd:~,%"""#));
        assert_eq!(q(&[r"dir\"]), format!(r#"{head} "dir\\"""#));
        assert_eq!(q(&["", "a^b", "!x!"]), format!(r#"{head} "" "a^b" "!x!"""#));
    }

    /// Follow cmd's own notion of "inside quotes" (every `"` toggles it) through the line and
    /// check that no metacharacter is ever outside, whatever the arguments are.
    #[test]
    fn batch_metacharacters_never_leave_the_quotes() {
        const ALPHABET: [char; 8] = ['a', '"', '\\', '&', '%', ' ', '^', '\''];
        let mut seed = 0x2545_f491u32;
        for _ in 0..20_000 {
            let mut arg = String::new();
            for _ in 0..seed % 9 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                arg.push(ALPHABET[seed as usize % ALPHABET.len()]);
            }
            seed = seed.wrapping_mul(0x9e37_79b1).max(1);
            let line = text(batch("x.bat", &args(&[&arg, "z"])));
            let inner = line.split_once(" /c \"").unwrap().1.strip_suffix('"').unwrap();
            let mut quoted = false;
            for c in inner.replace("%%cd:~,%", "%").chars() {
                match c {
                    '"' => quoted = !quoted,
                    '&' | '^' => assert!(quoted, "{arg:?} -> {line}"),
                    _ => {}
                }
            }
            assert!(!quoted, "{arg:?} -> {line}");
            assert!(!line.replace("%%cd:~,%", "").contains('%'), "{line}");
        }
    }
}
