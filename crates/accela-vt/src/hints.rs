//! Things in the visible text worth acting on without the mouse: URLs, file paths, git
//! hashes, IP addresses and UUIDs.
//!
//! Matching is by shape only. A relative path is a guess ("and/or" looks like one), so the
//! UI should check that it exists before offering to open it.

use crate::cell::flags;
use crate::selection::{Point, SelectionRange, URL_SCHEMES, is_url_char, trim_url};
use crate::term::{Hyperlink, Term};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HintKind {
    /// A URL in the text, or an OSC 8 hyperlink whatever its text is.
    Url,
    /// Unix (`/x`, `~/x`, `a/b`) or Windows (`C:\x`, `\\host\x`), with an optional
    /// `:line:col` that [`split_position`] takes apart.
    Path,
    /// An abbreviated or full git commit id.
    Hash,
    /// IPv4, with an optional port.
    Ip,
    Uuid,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hint {
    pub range: SelectionRange,
    pub kind: HintKind,
    /// The text on the screen, soft wraps joined.
    pub text: String,
    /// Where an OSC 8 hyperlink points to. Show it to the user: its text can say anything.
    pub uri: Option<String>,
}

impl Hint {
    /// What to open or copy.
    pub fn target(&self) -> &str {
        self.uri.as_deref().unwrap_or(&self.text)
    }
}

/// Rows above and below the viewport followed to complete a wrapped line.
const MAX_EXTRA_ROWS: u64 = 64;

/// All hints in the viewport, in reading order. They never overlap; when a piece of text
/// could be several things, URLs win.
pub fn find(term: &Term) -> Vec<Hint> {
    let first = term.visible_line_id(0);
    let last = first + term.rows() as u64 - 1;
    let mut line = first;
    while line > 0 && first - line < MAX_EXTRA_ROWS && term.continues(line - 1) {
        line -= 1;
    }
    let mut out = Vec::new();
    let mut l = Logical::default();
    while line <= last {
        line = l.read(term, line, last + MAX_EXTRA_ROWS);
        for (from, to, kind, uri) in l.scan() {
            let end = l.cells[to - 1];
            let wide = term.line(end.line).is_some_and(|r| r.is_paired_spacer(end.col + 1));
            let end = Point { col: end.col + wide as usize, ..end };
            if end.line < first || l.cells[from].line > last {
                continue;
            }
            let range = SelectionRange { start: l.cells[from], end, block: false };
            out.push(Hint { range, kind, text: range.text(term), uri });
        }
    }
    out
}

/// Split the `:line:col` off the text of a [`HintKind::Path`].
pub fn split_position(path: &str) -> (&str, Option<u32>, Option<u32>) {
    let cut = |s| -> Option<(_, u32)> {
        let (head, n): (&str, &str) = str::rsplit_once(s, ':')?;
        let digits = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
        Some((head, n.parse().ok().filter(|_| digits && head.len() > 1)?))
    };
    match cut(path) {
        None => (path, None, None),
        Some((head, b)) => match cut(head) {
            None => (head, Some(b), None),
            Some((head, a)) => (head, Some(a), Some(b)),
        },
    }
}

/// A line with its soft wraps joined: characters, the cells they came from and the
/// hyperlink of each.
#[derive(Default)]
struct Logical {
    chars: Vec<char>,
    cells: Vec<Point>,
    links: Vec<Option<Arc<Hyperlink>>>,
}

type Span = (usize, usize, HintKind, Option<String>);

impl Logical {
    /// Load the logical line starting at `line`; returns the line after it.
    fn read(&mut self, term: &Term, mut line: u64, limit: u64) -> u64 {
        self.chars.clear();
        self.cells.clear();
        self.links.clear();
        while let Some(row) = term.line(line) {
            for (col, cell) in row.cells.iter().enumerate() {
                if !cell.attrs.has(flags::WIDE_SPACER) {
                    self.chars.push(cell.c);
                    self.cells.push(Point { line, col });
                    self.links.push(term.ext(cell.attrs.ext).link.clone());
                }
            }
            line += 1;
            if !term.continues(line - 1) || line > limit {
                return line;
            }
        }
        line + 1
    }

    fn scan(&self) -> Vec<Span> {
        let mut out = Vec::new();
        let mut i = 0;
        // Hyperlinks cut the line in pieces that are searched on their own.
        while i < self.chars.len() {
            let same = |j: &usize| match (&self.links[i], &self.links[*j]) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            };
            let end = i + (i..self.chars.len()).take_while(same).count();
            match &self.links[i] {
                None => self.scan_urls(i, end, &mut out),
                Some(link) => {
                    let ink = |c: &char| !c.is_whitespace();
                    let text = &self.chars[i..end];
                    if let (Some(a), Some(b)) = (text.iter().position(ink), text.iter().rposition(ink)) {
                        out.push((i + a, i + b + 1, HintKind::Url, Some(link.uri.clone())));
                    }
                }
            }
            i = end;
        }
        out
    }

    fn scan_urls(&self, from: usize, to: usize, out: &mut Vec<Span>) {
        let c = &self.chars[..to];
        let (mut i, mut rest) = (from, from);
        while i < to {
            let scheme = URL_SCHEMES.iter().find(|s| starts_with(&c[i..], s));
            let Some(scheme) = scheme else {
                i += 1;
                continue;
            };
            let end = i + c[i..].iter().take_while(|c| is_url_char(**c)).count();
            let len = trim_url(&c[i..end]);
            if len <= scheme.len() {
                i += scheme.len();
                continue;
            }
            self.scan_words(rest, i, out);
            out.push((i, i + len, HintKind::Url, None));
            i += len;
            rest = i;
        }
        self.scan_words(rest, to, out);
    }

    fn scan_words(&self, from: usize, to: usize, out: &mut Vec<Span>) {
        let c = &self.chars[..to];
        let mut i = from;
        while i < to {
            // A quoted path may have spaces in it.
            if matches!(c[i], '"' | '\'' | '`')
                && let Some(len) = c[i + 1..].iter().position(|q| *q == c[i])
                && is_absolute(&c[i + 1..i + 1 + len])
                && c[i + len] != ' '
            {
                out.push((i + 1, i + 1 + len, HintKind::Path, None));
                i += len + 2;
                continue;
            }
            let len = c[i..].iter().take_while(|c| !is_separator(**c)).count();
            scan_word(c, i, i + len, out);
            i += len + 1;
        }
    }
}

fn starts_with(c: &[char], s: &str) -> bool {
    c.len() >= s.len() && s.chars().zip(c).all(|(a, b)| a == *b)
}

fn is_separator(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || "\"'`()[]{}<>|,;=“”‘’«»".contains(c)
        // Box drawing: tables and frames around the text.
        || ('\u{2500}'..='\u{259f}').contains(&c)
}

fn is_word(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || *c == '_')
}

/// Find what is in `c[from..to]`, which has no separators.
fn scan_word(c: &[char], from: usize, to: usize, out: &mut Vec<Span>) {
    let c = &c[..to];
    let mut i = from;
    while i < to {
        let w = &c[i..];
        let found = ip_len(w)
            .map(|n| (n, HintKind::Ip))
            .or_else(|| path_len(w).map(|n| (n, HintKind::Path)))
            .or_else(|| uuid_len(w).map(|n| (n, HintKind::Uuid)))
            .or_else(|| hash_len(w).map(|n| (n, HintKind::Hash)));
        if let Some((n, kind)) = found {
            out.push((i, i + n, kind, None));
            i += n;
        } else {
            // `sha:…`, `HEAD@…`, `old..new`: look again after the punctuation.
            let next = w.iter().position(|c| ":@#+&*!".contains(*c)).map(|p| p + 1);
            let dots = w.windows(2).position(|d| d == ['.', '.']).map(|p| p + 2);
            i += next.into_iter().chain(dots).min().unwrap_or(w.len());
        }
    }
}

fn digits(c: &[char]) -> usize {
    c.iter().take_while(|c| c.is_ascii_digit()).count()
}

fn number(c: &[char], max_digits: usize, max: u32) -> Option<usize> {
    let n = digits(c);
    let v = c[..n.min(max_digits)].iter().fold(0, |v, d| v * 10 + d.to_digit(10).unwrap_or(0));
    ((1..=max_digits).contains(&n) && v <= max).then_some(n)
}

fn ip_len(c: &[char]) -> Option<usize> {
    let mut n = number(c, 3, 255)?;
    for _ in 0..3 {
        if c.get(n) != Some(&'.') {
            return None;
        }
        n += 1 + number(&c[n + 1..], 3, 255)?;
    }
    // 1.2.3.4.5 is a version.
    if is_word(c.get(n)) || (c.get(n) == Some(&'.') && is_word(c.get(n + 1))) {
        return None;
    }
    let port = (c.get(n) == Some(&':')).then(|| number(&c[n + 1..], 5, 65535)).flatten();
    Some(port.map(|p| n + 1 + p).filter(|end| !is_word(c.get(*end))).unwrap_or(n))
}

/// The hash or UUID ends here: not in the middle of a file name or a longer word.
fn ends_id(c: &[char], n: usize) -> bool {
    !is_word(c.get(n))
        && !matches!(c.get(n), Some('/' | '\\'))
        && !(matches!(c.get(n), Some('.' | '-')) && is_word(c.get(n + 1)))
}

fn hash_len(c: &[char]) -> Option<usize> {
    let n = c.iter().take_while(|c| c.is_ascii_hexdigit()).count();
    let letters = c[..n].iter().filter(|c| c.is_ascii_alphabetic()).count();
    ((7..=40).contains(&n) && letters > 0 && letters < n && ends_id(c, n)).then_some(n)
}

fn uuid_len(c: &[char]) -> Option<usize> {
    let mut n = 0;
    for (i, part) in [8, 4, 4, 4, 12].into_iter().enumerate() {
        if i > 0 {
            if c.get(n) != Some(&'-') {
                return None;
            }
            n += 1;
        }
        if !c.get(n..n + part)?.iter().all(char::is_ascii_hexdigit) {
            return None;
        }
        n += part;
    }
    ends_id(c, n).then_some(n)
}

fn is_drive(c: &[char]) -> bool {
    matches!(c, [d, ':', '\\' | '/', ..] if d.is_ascii_alphabetic())
}

/// Something that is a path no matter which characters follow.
fn is_absolute(c: &[char]) -> bool {
    match c {
        ['/', next, ..] => *next != '/' && !next.is_whitespace(),
        ['~', '/', _, ..] => true,
        ['\\', '\\', next, rest @ ..] => next.is_alphanumeric() && rest.contains(&'\\'),
        _ => is_drive(c) && c.len() > 3,
    }
}

fn path_len(c: &[char]) -> Option<usize> {
    // A colon ends the path (`file:line`, `$PATH`), except after a drive letter.
    let skip = if is_drive(c) { 2 } else { 0 };
    let mut n = skip + c[skip..].iter().take_while(|c| **c != ':').count();
    // The full stop of a sentence, but not that of `../..`.
    while n > 0
        && matches!(c[n - 1], '.' | '!' | '?' | '…')
        && !matches!(c[..n], [.., '/' | '\\', '.'] | [.., '.', '.'])
    {
        n -= 1;
    }
    let path = &c[..n];
    let windows = matches!(path, ['\\', '\\', ..] | ['.', '\\', ..] | ['.', '.', '\\', ..]) || skip > 0;
    let relative = |p: &[char]| p.contains(&'/') && (is_word(p.first()) || matches!(p[0], '.' | '~' | '$' | '@' | '-'));
    let shape = is_absolute(path) || matches!(path, ['.' | '\\', .., _] if windows) || relative(path);
    // Fractions and dates are no paths, and neither are globs.
    let named = path.iter().any(|c| c.is_alphabetic());
    if !shape || !named || path.iter().any(|c| matches!(c, '*' | '?')) || (!windows && path.contains(&'\\')) {
        return None;
    }
    // `:line` and `:line:col`.
    for _ in 0..2 {
        if c.get(n) != Some(&':') {
            break;
        }
        match number(&c[n + 1..], 7, u32::MAX) {
            Some(d) if !is_word(c.get(n + 1 + d)) => n += 1 + d,
            _ => break,
        }
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::HintKind::*;
    use super::*;

    fn found(text: &str) -> Vec<(HintKind, String)> {
        found_in(&term(text, 200, 5))
    }

    fn term(text: &str, cols: usize, rows: usize) -> Term {
        let mut t = Term::new(cols, rows);
        t.feed(text.as_bytes());
        t
    }

    fn found_in(t: &Term) -> Vec<(HintKind, String)> {
        let hints = find(t);
        for h in &hints {
            assert_eq!(h.text, h.range.text(t));
            assert_eq!(h.text, h.text.trim());
        }
        hints.into_iter().map(|h| (h.kind, h.text)).collect()
    }

    /// `text` has exactly these hints, all of one kind.
    #[track_caller]
    fn check(text: &str, kind: HintKind, expected: &[&str]) {
        let expected: Vec<_> = expected.iter().map(|s| (kind, s.to_string())).collect();
        assert_eq!(found(text), expected, "in {text:?}");
    }

    #[test]
    fn urls() {
        check("see https://example.com/a_(b). (http://x.y/z) ok", Url, &["https://example.com/a_(b)", "http://x.y/z"]);
        check("url=https://x.y/usr/lib:10,", Url, &["https://x.y/usr/lib:10"]);
        check("https:// mailto:", Url, &[]);
        assert_eq!(
            found("/etc/hosts https://a.b/c/d ~/x"),
            [(Path, "/etc/hosts".into()), (Url, "https://a.b/c/d".into()), (Path, "~/x".into())]
        );
    }

    #[test]
    fn hyperlinks_cover_their_text() {
        let mut t = term(
            "a \x1b]8;;https://x.y/1\x07 /etc/pass\x1b[58;5;1mwd \x1b]8;;https://x.y/2\x07two\x1b]8;;\x07 b/c",
            80,
            2,
        );
        assert_eq!(found_in(&t), [(Url, "/etc/passwd".into()), (Url, "two".into()), (Path, "b/c".into())]);
        let h = find(&t);
        assert_eq!((h[0].target(), h[1].target(), h[2].target()), ("https://x.y/1", "https://x.y/2", "b/c"));
        // A blank label is nothing to click on.
        t.feed(b"\x1bc\x1b]8;;https://x.y/1\x07   \x1b]8;;\x07");
        assert!(find(&t).is_empty());
    }

    #[test]
    fn unix_paths() {
        check("vim /etc/passwd, ~/notes.txt and ./run.sh.", Path, &["/etc/passwd", "~/notes.txt", "./run.sh"]);
        check("error: src/main.rs:10:5: oops", Path, &["src/main.rs:10:5"]);
        check("--> crates/a-b/src/lib.rs:42", Path, &["crates/a-b/src/lib.rs:42"]);
        check("PATH=/usr/bin:/bin:$HOME/bin", Path, &["/usr/bin", "/bin", "$HOME/bin"]);
        check("cd ../.. && ls ../a/.", Path, &["../a/."]);
        check("a/b.c:12abc x/y:99999999", Path, &["a/b.c", "x/y"]);
        check("open '/tmp/my file.txt' \"/a b\"", Path, &["/tmp/my file.txt", "/a b"]);
        check("não/é/ação.txt node_modules/@types/node", Path, &["não/é/ação.txt", "node_modules/@types/node"]);
        check("│src/a.rs│", Path, &["src/a.rs"]);
    }

    #[test]
    fn windows_paths() {
        check(r"at C:\src\main.rs:7:3 D:/x/y.txt:1", Path, &[r"C:\src\main.rs:7:3", "D:/x/y.txt:1"]);
        check(r"\\server\share\f.txt .\a\b ..\c", Path, &[r"\\server\share\f.txt", r".\a\b", r"..\c"]);
        check(r#""C:\Program Files\x.exe" --go"#, Path, &[r"C:\Program Files\x.exe"]);
        check(r"PS C:\> \n \\ C: a\b", Path, &[]);
    }

    #[test]
    fn not_paths() {
        check("1/2 24/12/2026 // comment / a//* src/*.rs 50% 10/s? .", Path, &["10/s"]);
        check("//foo/bar", Path, &[]);
    }

    #[test]
    fn hashes() {
        check(
            "commit a1b2c3d, 0123456789abcdef0123456789abcdef01234567.",
            Hash,
            &["a1b2c3d", "0123456789abcdef0123456789abcdef01234567"],
        );
        check("d83eaa2..f321b3e main -> HEAD@f321b3e", Hash, &["d83eaa2", "f321b3e", "f321b3e"]);
        // Words, numbers, too short, too long, parts of something else.
        check("defaced 1234567 a1b2c3 xa1b2c3d a1b2c3d_ 0x1234abcd a1b2c3d4.diff", Hash, &[]);
        check(&format!("{}1", "a".repeat(40)), Hash, &[]);
    }

    #[test]
    fn addresses_and_uuids() {
        check(
            "ssh 192.168.0.1 at 10.0.0.1:8080, 0.0.0.0:99999 (8.8.8.8).",
            Ip,
            &["192.168.0.1", "10.0.0.1:8080", "0.0.0.0", "8.8.8.8"],
        );
        check("10.0.0.0/24 10.0.0.1-10.0.0.9", Ip, &["10.0.0.0", "10.0.0.1"]);
        check("256.1.1.1 1.2.3 1.2.3.4.5 v1.2.3.4 1.2.3.4a", Ip, &[]);
        check("id=123e4567-e89b-12d3-a456-426614174000;", Uuid, &["123e4567-e89b-12d3-a456-426614174000"]);
        check("123e4567-e89b-12d3-a456-4266141740001", Uuid, &[]);
    }

    #[test]
    fn follows_soft_wraps_past_the_viewport() {
        let mut t = term("go https://example.com/long/path.html now\r\n1\r\n2\r\n3", 12, 3);
        assert!(found_in(&t).is_empty());
        t.scroll_display(2);
        // The rows with its start are above the viewport and it is still found whole.
        assert_eq!(found_in(&t), [(Url, "https://example.com/long/path.html".into())]);
        // A hard line break ends it.
        assert_eq!(found_in(&term("https://a.bc\r\n/d", 12, 3))[0].1, "https://a.bc");
    }

    #[test]
    fn alternate_screen_does_not_continue_the_scrollback() {
        // The last scrollback row wraps into the primary screen, not into the other one.
        let t = term("https://example.com/aaaaaaaaaaaaa\x1b[?1049h\x1b[Hb/c", 10, 2);
        assert_eq!(found_in(&t), [(Path, "b/c".into())]);
    }

    #[test]
    fn wide_characters() {
        let t = term("x /日本/語 y", 20, 1);
        let h = find(&t);
        assert_eq!((h[0].text.as_str(), h[0].range.start.col, h[0].range.end.col), ("/日本/語", 2, 9));
        assert_eq!(found_in(&t).len(), 1);
    }

    #[test]
    fn positions() {
        assert_eq!(split_position("a/b.rs:10:5"), ("a/b.rs", Some(10), Some(5)));
        assert_eq!(split_position("a/b.rs:10"), ("a/b.rs", Some(10), None));
        assert_eq!(split_position("a/b.rs"), ("a/b.rs", None, None));
        assert_eq!(split_position(r"C:\x:3"), (r"C:\x", Some(3), None));
        assert_eq!(split_position(r"C:\x"), (r"C:\x", None, None));
        assert_eq!(split_position("a/b:+1"), ("a/b:+1", None, None));
    }
}
