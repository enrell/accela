//! Command blocks from shell integration: where each command, its input and its output
//! are, whatever the screen goes through in between.

mod common;
use accela_vt::selection::Selection;
use accela_vt::{CommandBlock, CommandState, Event, Mark, MarkKind, Term};
use common::term;

const PROMPT: &str = "\x1b]133;A\x07$ \x1b]133;B\x07";

/// What a shell with the usual integration prints around a command.
fn run(t: &mut Term, cmd: &str, output: &str, exit: i32) {
    if !t.at_prompt() {
        t.feed(PROMPT.as_bytes());
    }
    t.feed(format!("{cmd}\r\n\x1b]133;C\x07{output}\x1b]133;D;{exit}\x07{PROMPT}").as_bytes());
}

fn line_text(t: &Term, line: u64) -> String {
    let mut s = String::new();
    let row = t.line(line).unwrap_or_else(|| panic!("line {line} is gone"));
    row.text(0, row.len(), &mut s);
    s.trim_end().to_string()
}

fn output(t: &Term, b: &CommandBlock) -> String {
    t.output_range(b).map_or(String::new(), |r| r.text(t))
}

/// (command, output) of every block but the prompt being shown.
fn history(t: &Term) -> Vec<(String, String)> {
    let done = t.commands().filter(|b| b.state != CommandState::Prompt);
    done.map(|b| (b.command.clone().unwrap_or_default(), output(t, b))).collect()
}

fn hist<const N: usize>(items: [(&str, &str); N]) -> Vec<(String, String)> {
    items.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

fn block_events(t: &mut Term) -> Vec<Event> {
    let ours = |e: &Event| matches!(e, Event::Prompt | Event::CommandStarted { .. } | Event::CommandFinished { .. });
    t.take_events().into_iter().filter(ours).collect()
}

// ---- the life of a command ----

#[test]
fn a_command_from_prompt_to_prompt() {
    let mut t = term(40, 10);
    t.set_now_ms(1000);
    t.feed(b"\x1b]7;file:///work\x07");
    t.feed(PROMPT.as_bytes());
    assert!(t.at_prompt() && t.running_command().is_none() && t.last_command().is_none());
    assert_eq!(block_events(&mut t), [Event::Prompt]);

    t.set_now_ms(5000);
    t.feed(b"ls -l\r\n\x1b]133;C\x07");
    assert!(!t.at_prompt());
    let b = t.running_command().unwrap().clone();
    assert_eq!(
        (b.state, b.command.as_deref(), b.cwd.as_deref()),
        (CommandState::Running, Some("ls -l"), Some("/work"))
    );
    assert_eq!((b.prompt, b.input, b.output, b.end), (0, Some((0, 2)), Some(1), None));
    assert_eq!((b.started_ms, b.finished_ms, b.duration_ms()), (Some(5000), None, None));
    assert_eq!(block_events(&mut t), [Event::CommandStarted { id: b.id }]);

    t.feed(b"a\r\nb\r\n");
    assert_eq!(output(&t, t.running_command().unwrap()), "a\nb");

    t.set_now_ms(5750);
    t.feed(b"\x1b]133;D;3\x07");
    assert!(t.running_command().is_none() && !t.at_prompt());
    let b = t.last_command().unwrap();
    assert_eq!((b.state, b.exit, b.failed(), b.duration_ms()), (CommandState::Finished, Some(3), true, Some(750)));
    assert_eq!((b.output, b.end, b.end_col), (Some(1), Some(3), 0));
    let id = b.id;
    t.feed(PROMPT.as_bytes());
    assert_eq!(block_events(&mut t), [Event::CommandFinished { id }, Event::Prompt]);
    assert!(t.at_prompt());
    assert_eq!(t.commands().len(), 2);
    assert_eq!(t.command(id).unwrap().command.as_deref(), Some("ls -l"));
    assert!(t.command(id + 100).is_none());
}

#[test]
fn a_one_line_prompt_keeps_all_its_marks() {
    // The bug this design started from: 133;B used to replace the mark of 133;A.
    let mut t = term(40, 4);
    for i in 0..5 {
        run(&mut t, &format!("cmd{i}"), "out\r\n", 0);
    }
    let kinds: Vec<MarkKind> = t.screen()[t.cursor().0].marks().iter().map(|m| m.kind).collect();
    assert_eq!(kinds, [MarkKind::OutputEnd, MarkKind::PromptStart, MarkKind::InputStart]);
    assert!(t.scroll_to_prompt(true));
    assert_eq!(line_text(&t, t.visible_line_id(0)), "$ cmd3");
    assert!(t.scroll_to_prompt(true));
    assert_eq!(line_text(&t, t.visible_line_id(0)), "$ cmd2");
}

#[test]
fn exit_status_is_only_what_the_shell_said() {
    let mut t = term(40, 20);
    for (code, exit) in [
        ("", None),
        (";", None),
        (";0", Some(0)),
        (";127", Some(127)),
        (";-1", Some(-1)),
        (";nope", None),
        (";3221225786", Some(0xc000_013a_u32 as i32)),
        (";1;aid=5", Some(1)),
    ] {
        t.feed(format!("{PROMPT}x\r\n\x1b]133;C\x07\x1b]133;D{code}\x07").as_bytes());
        assert_eq!(t.last_command().unwrap().exit, exit, "{code:?}");
    }
}

#[test]
fn output_without_a_final_newline() {
    let mut t = term(40, 6);
    run(&mut t, "printf foo", "foo", 0);
    let b = t.last_command().unwrap().clone();
    // The next prompt shares the line with it.
    assert_eq!((b.output, b.end, b.end_col), (Some(1), Some(1), 3));
    assert_eq!(output(&t, &b), "foo");
    assert_eq!(t.command_at_line(1).unwrap().state, CommandState::Prompt);
    run(&mut t, "ls", "x\r\n", 0);
    assert_eq!(history(&t), hist([("printf foo", "foo"), ("ls", "x")]));
    // Output that ends exactly at the right margin.
    let mut t = term(5, 6);
    run(&mut t, "x", "12345", 0);
    assert_eq!(output(&t, t.last_command().unwrap()), "12345");
}

#[test]
fn output_leaves_out_trailing_blank_lines_only() {
    let mut t = term(20, 12);
    run(&mut t, "a", "\r\n  x\r\n\r\ny  \r\n\r\n\x1b[44m   \x1b[m\r\n", 0);
    assert_eq!(output(&t, t.last_command().unwrap()), "\n  x\n\ny");
    run(&mut t, "true", "", 0);
    let b = t.last_command().unwrap();
    assert!(t.output_range(b).is_none());
    assert_eq!(b.output, b.end);
    // The range can be shown as a selection.
    let first = t.commands().next().unwrap();
    let s = Selection::from(t.output_range(first).unwrap());
    assert_eq!(s.range(&t).unwrap().text(&t), "\n  x\n\ny");
}

#[test]
fn zsh_marks_a_missing_newline_and_that_is_not_output() {
    let mut t = term(10, 6);
    let mark = |c| format!("foo 100%\x1b[1m\x1b[7m{c}\x1b[27m\x1b[1m\x1b[0m         \r \r");
    for c in ['%', '#'] {
        run(&mut t, "x", &mark(c), 0);
        assert_eq!(output(&t, t.last_command().unwrap()), "foo 100%");
    }
}

#[test]
fn shells_that_never_report_the_end() {
    let mut t = term(40, 10);
    t.feed(format!("{PROMPT}one\r\n\x1b]133;C\x071\r\n{PROMPT}two\r\n\x1b]133;C\x072\r\n{PROMPT}").as_bytes());
    assert_eq!(history(&t), hist([("one", "1"), ("two", "2")]));
    assert!(t.commands().all(|b| b.exit.is_none()));
    let starts = block_events(&mut t);
    assert_eq!(starts.iter().filter(|e| matches!(e, Event::CommandFinished { .. })).count(), 2);
}

#[test]
fn repeated_and_stray_marks_are_harmless() {
    let mut t = term(40, 10);
    // Ends and starts of nothing.
    t.feed(b"\x1b]133;D;0\x07\x1b]133;C\x07\x1b]133;D\x07\x1b]133;\x07\x1b]133\x07\x1b]133;Z\x07");
    assert_eq!(t.commands().len(), 0);
    assert!(block_events(&mut t).is_empty());
    // bash's DEBUG trap fires for each part of a pipeline and again before the prompt.
    t.feed(format!("{PROMPT}a | b\r\n\x1b]133;C\x07\x1b]133;C\x07x\r\n\x1b]133;D;1\x07\x1b]133;D;0\x07").as_bytes());
    t.feed(b"\x1b]133;C\x07");
    t.feed(PROMPT.as_bytes());
    assert_eq!(history(&t), hist([("a | b", "x")]));
    assert_eq!(t.last_command().unwrap().exit, Some(1));
    assert_eq!(block_events(&mut t).len(), 4);
}

// ---- prompts ----

#[test]
fn multi_line_prompts_and_continuation_lines() {
    let mut t = term(40, 12);
    let prompt = "\x1b]133;D;0\x07\x1b]133;A\x07\r\n~/src main\r\n> \x1b]133;B\x07";
    t.feed(prompt.as_bytes());
    // PS2 is a prompt too, but not a new one. Neither is a right prompt.
    t.feed(b"\x1b]133;A;k=r\x07for i in 1\r\n\x1b]133;A;k=s\x07do echo $i\r\ndone\r\n\x1b]133;C\x071\r\n");
    t.feed(prompt.as_bytes());
    assert_eq!(t.commands().len(), 2);
    let b = t.last_command().unwrap();
    assert_eq!((b.prompt, b.input, b.output, b.end), (0, Some((2, 2)), Some(5), Some(6)));
    assert_eq!(b.command.as_deref(), Some("for i in 1\ndo echo $i\ndone"));
    assert_eq!(output(&t, b), "1");
}

#[test]
fn redrawing_a_prompt_in_place_changes_nothing() {
    let mut t = term(40, 6);
    run(&mut t, "ls", "x\r\n", 0);
    let id = t.commands().next_back().unwrap().id;
    t.take_events();
    // zsh and fish repaint the line, and kitty's bash integration reports the end again.
    t.feed(format!("git st\r\x1b[J\x1b]133;D;0\x07{PROMPT}git status").as_bytes());
    let b = t.commands().next_back().unwrap().clone();
    assert_eq!((b.id, b.state, b.prompt, b.input), (id, CommandState::Prompt, 2, Some((2, 2))));
    assert!(block_events(&mut t).is_empty());
    // A two-line prompt, repainted from its first row.
    let mut t = term(40, 6);
    let two = "\x1b]133;A\x07dir\r\n$ \x1b]133;B\x07";
    t.feed(format!("{two}abc\x1b[A\r\x1b[J{two}abc\r\n\x1b]133;C\x07").as_bytes());
    let b = t.running_command().unwrap();
    assert_eq!((t.commands().len(), b.prompt, b.input, b.command.as_deref()), (1, 0, Some((1, 2)), Some("abc")));
}

#[test]
fn abandoned_prompts_are_no_commands_but_can_be_jumped_to() {
    let mut t = term(40, 4);
    run(&mut t, "ls", "x\r\n", 0);
    let id = t.commands().next_back().unwrap().id;
    // Ctrl+C with something typed, then two empty Enters. bash reports $? each time.
    t.feed(format!("rm -rf^C\r\n\x1b]133;D;130\x07{PROMPT}\r\n\x1b]133;D;130\x07{PROMPT}\r\n{PROMPT}").as_bytes());
    assert_eq!(history(&t), hist([("ls", "x")]));
    assert_eq!(t.last_command().unwrap().exit, Some(0));
    let b = t.commands().next_back().unwrap();
    assert_eq!((t.commands().len(), b.id, b.prompt), (2, id, 5));
    // Its old places have no block anymore, but are still prompts.
    assert!(t.command_at_line(3).is_none());
    assert_eq!(t.line(2).unwrap().marks().last(), Some(&Mark { kind: MarkKind::PromptStart, col: 0, block: 0 }));
    assert!(t.scroll_to_prompt(true));
    assert_eq!(line_text(&t, t.visible_line_id(0)), "$ ls");
}

#[test]
fn an_end_without_a_status_from_a_shell_that_knows_better() {
    let typed = |t: &mut Term| t.feed(format!("rm -rf /\r\n\x1b]133;D\x07{PROMPT}").as_bytes());
    // kitty's and ghostty's zsh integration: that's how Ctrl+C looks.
    let mut t = term(40, 12);
    run(&mut t, "ls", "x\r\n", 0);
    typed(&mut t);
    assert_eq!(history(&t), hist([("ls", "x")]));
    // Windows Terminal's PowerShell prompt, which can't report starts either.
    let mut t = term(40, 12);
    t.feed(format!("{PROMPT}ls").as_bytes());
    t.notify_enter();
    t.feed(format!("\r\nx\r\n\x1b]133;D;0\x07{PROMPT}").as_bytes());
    typed(&mut t);
    assert_eq!(history(&t), hist([("ls", "x")]));
    // bash at its very first prompt, before anything is known about it.
    let mut t = term(40, 12);
    t.feed(format!("{PROMPT}rm -rf /^C\r\n\x1b]133;D;130\x07{PROMPT}").as_bytes());
    assert_eq!(history(&t), []);
    let mut t = term(40, 12);
    t.feed(b"\x1b]633;A\x07$ \x1b]633;B\x07rm -rf /^C\r\n\x1b]633;D\x07");
    assert_eq!(history(&t), []);
    // cmd.exe started from such a shell doesn't know better.
    let mut t = term(40, 12);
    run(&mut t, "ls", "x\r\n", 0);
    t.feed(format!("cmd\r\n\x1b]133;C\x07{CMD}dir\r\nfile\r\n{CMD}").as_bytes());
    assert_eq!(history(&t), hist([("ls", "x"), ("cmd", ""), ("dir", "file")]));
}

#[test]
fn a_shell_inside_a_command() {
    // ssh (or a plain `bash`) with integration on the other side too.
    let mut t = term(40, 12);
    t.feed(format!("{PROMPT}ssh box\r\n\x1b]133;C\x07welcome\r\n{PROMPT}").as_bytes());
    run(&mut t, "uname", "Linux\r\n", 0);
    // `exit` ends the inner shell; the outer one reports the status of ssh.
    t.feed(format!("exit\r\n\x1b]133;C\x07bye\r\n\x1b]133;D;7\x07{PROMPT}").as_bytes());
    assert_eq!(history(&t), hist([("ssh box", "welcome"), ("uname", "Linux"), ("exit", "bye")]));
    assert_eq!(t.last_command().unwrap().exit, Some(7));
}

// ---- the command line ----

#[test]
fn command_line_from_the_shell() {
    let started = |params: &str| {
        let mut t = term(40, 5);
        t.feed(format!("{PROMPT}typed\r\n\x1b]133;C{params}\x07").as_bytes());
        t.running_command().unwrap().command.clone().unwrap()
    };
    assert_eq!(started(""), "typed");
    assert_eq!(started(";aid=1"), "typed");
    assert_eq!(started(";cmdline_url=echo%20a%3B%20echo%20%C3%A9%0Als"), "echo a; echo é\nls");
    assert_eq!(started(";aid=1;cmdline=echo a; b"), "echo a; b");
    assert_eq!(started(r";cmdline=echo\ a\;\ b"), "echo a; b");
    // Control characters never make it into the text.
    assert_eq!(started(";cmdline_url=ls%1b%5D0%3Bx%07%0D"), "ls]0;x");
    assert_eq!(started(";cmdline_url="), "typed");
}

#[test]
fn command_line_read_from_the_screen() {
    // Soft wraps are joined, keeping the spaces at the wrap.
    let mut t = term(8, 6);
    t.feed(format!("{PROMPT}echo  a b c d e\r\n\x1b]133;C\x07").as_bytes());
    assert_eq!(t.running_command().unwrap().command.as_deref(), Some("echo  a b c d e"));
    // A huge one is cut, visibly.
    let mut t = term(80, 24);
    t.feed(format!("{PROMPT}{}\r\n\x1b]133;C\x07", "x".repeat(20_000)).as_bytes());
    let c = t.running_command().unwrap().command.clone().unwrap();
    assert!(c.chars().count() == 4096 && c.ends_with('…'));
    // Nothing to read without 133;B.
    let mut t = term(80, 24);
    t.feed(b"\x1b]133;A\x07$ ls\r\n\x1b]133;C\x07");
    assert_eq!(t.running_command().unwrap().command, None);
}

#[test]
fn vscode_dialect() {
    let mut t = term(40, 8);
    t.feed(b"\x1b]633;P;IsWindows=True\x07\x1b]633;P;Cwd=C:\\\\Users\\\\x\\x3b y;nonce\x07");
    assert_eq!(t.cwd(), Some(r"C:\Users\x; y"));
    t.feed(b"\x1b]633;A\x07PS> \x1b]633;B\x07ls\r\n");
    t.feed(b"\x1b]633;E;ls\\x3b dir;nonce\x07\x1b]633;C\x07out\r\n\x1b]633;D;0\x07");
    // The command line may be corrected while it runs; an end without a status is a Ctrl+C.
    t.feed(b"\x1b]633;A\x07PS> \x1b]633;B\x07foo^C\r\n\x1b]633;D\x07");
    t.feed(b"\x1b]633;A\x07PS> \x1b]633;B\x07x\r\n\x1b]633;C\x07\x1b]633;E;xyz\x07");
    assert_eq!(history(&t), hist([("ls; dir", "out"), ("xyz", "")]));
    assert_eq!(t.commands().next().unwrap().cwd.as_deref(), Some(r"C:\Users\x; y"));
}

// ---- shells that can't report the start (cmd.exe) ----

/// PROMPT in cmd.exe: end, start, prompt, input. Nothing between Enter and the next one.
const CMD: &str = "\x1b]133;D\x1b\\\x1b]133;A\x1b\\C:\\>\x1b]133;B\x1b\\";

#[test]
fn commands_without_a_start_mark() {
    let mut t = term(40, 12);
    t.set_now_ms(10);
    t.feed(format!("{CMD}dir\r\nfile\r\n{CMD}\r\n{CMD}echo hi\r\nhi\r\n\r\n{CMD}").as_bytes());
    // The empty Enter in the middle is not a command.
    assert_eq!(history(&t), hist([("dir", "file"), ("echo hi", "hi")]));
    let b = t.last_command().unwrap();
    assert_eq!((b.exit, b.started_ms, b.finished_ms), (None, None, Some(10)));
    let events = block_events(&mut t);
    assert_eq!(events.iter().filter(|e| matches!(e, Event::CommandStarted { .. })).count(), 2);
}

#[test]
fn enter_tells_when_such_a_command_starts() {
    let mut t = term(40, 12);
    t.notify_enter(); // no prompt yet
    t.feed(CMD.as_bytes());
    t.notify_enter(); // nothing typed
    assert!(t.at_prompt());
    t.feed(b"ping x");
    t.set_now_ms(100);
    t.notify_enter();
    let b = t.running_command().unwrap();
    assert_eq!((b.command.as_deref(), b.started_ms), (Some("ping x"), Some(100)));
    t.set_now_ms(400);
    t.feed(format!("\r\npong\r\n{CMD}").as_bytes());
    assert_eq!(history(&t), hist([("ping x", "pong")]));
    assert_eq!(t.last_command().unwrap().duration_ms(), Some(300));
    assert_eq!(block_events(&mut t).len(), 4);
    // `cls` leaves nothing behind, and the next command is fine.
    t.feed(b"cls");
    t.notify_enter();
    t.feed(format!("\r\n\x1b[2J\x1b[H{CMD}ver\r\n10\r\n{CMD}").as_bytes());
    assert_eq!(history(&t), hist([("ver", "10")]));
}

#[test]
fn enter_is_ignored_once_the_shell_reports_starts() {
    let mut t = term(40, 12);
    run(&mut t, "ls", "x\r\n", 0);
    // The first line of a multi-line command: the shell isn't running anything yet.
    t.feed(b"for i in 1 2; do");
    t.notify_enter();
    assert!(t.at_prompt());
    // Before that, an Enter in the middle of a command may be taken for its start. The
    // mark sets things right.
    let mut t = term(40, 12);
    t.set_now_ms(1);
    t.feed(format!("{PROMPT}for i in 1").as_bytes());
    t.notify_enter();
    assert!(t.running_command().is_some());
    t.feed(b"\r\ndo ls; done");
    t.notify_enter();
    t.set_now_ms(9);
    t.feed(b"\r\n\x1b]133;C\x07a\r\n");
    let b = t.running_command().unwrap();
    assert_eq!((b.command.as_deref(), b.output, b.started_ms), (Some("for i in 1\ndo ls; done"), Some(2), Some(9)));
    assert_eq!(block_events(&mut t).len(), 2);
}

// ---- scrolling and eviction ----

#[test]
fn positions_hold_while_scrolling() {
    let mut t = term(20, 4);
    for i in 0..50 {
        run(&mut t, &format!("cmd{i}"), &format!("a{i}\r\nb{i}\r\n"), i);
    }
    assert_eq!(t.commands().len(), 51);
    for (i, b) in t.commands().enumerate().take(50) {
        assert_eq!(line_text(&t, b.prompt), format!("$ cmd{i}"));
        assert_eq!(output(&t, b), format!("a{i}\nb{i}"));
        assert_eq!(b.exit, Some(i as i32));
        for l in b.prompt..b.end.unwrap() {
            assert_eq!(t.command_at_line(l).unwrap().id, b.id);
        }
    }
}

#[test]
fn blocks_go_with_the_scrollback() {
    let mut t = Term::with_scrollback(20, 3, 10);
    for i in 0..100 {
        run(&mut t, &format!("cmd{i}"), "1\r\n2\r\n", 0);
    }
    // 13 lines in memory at 3 lines per command.
    assert!((4..=6).contains(&t.commands().len()), "{}", t.commands().len());
    let first = t.line_id_range().0;
    assert!(t.commands().all(|b| b.end.is_none_or(|e| e >= first)));
    // A long output outlives its prompt and keeps what is left.
    t.feed(b"seq\r\n\x1b]133;C\x07");
    for i in 0..100 {
        t.feed(format!("{i}\r\n").as_bytes());
    }
    let b = t.running_command().unwrap().clone();
    let (first, end) = t.line_id_range();
    assert!(b.prompt < first && b.output.unwrap() < first);
    assert_eq!(t.commands().len(), 1);
    assert_eq!(output(&t, &b), (88..100).map(|i| i.to_string()).collect::<Vec<_>>().join("\n"));
    // Which is what a sticky header is for.
    assert_eq!(t.prompt_above(first).unwrap().id, b.id);
    assert!(t.command_at_line(first - 1).is_none() && t.command_at_line(end).is_none());
}

#[test]
fn no_scrollback_at_all() {
    // Lines that leave the screen are not kept, but still use up their ids.
    let mut t = Term::with_scrollback(20, 5, 0);
    for i in 0..20 {
        run(&mut t, &format!("cmd{i}"), "x\r\n", 0);
    }
    assert_eq!(history(&t), hist([("cmd18", "x"), ("cmd19", "x")]));
    assert_eq!(line_text(&t, t.last_command().unwrap().prompt), "$ cmd19");
}

#[test]
fn the_number_of_blocks_is_bounded() {
    let mut t = Term::with_scrollback(20, 4, 100_000);
    for _ in 0..5_000 {
        run(&mut t, "x", "", 0);
    }
    assert_eq!(t.commands().len(), 2048);
    // The rows keep their marks: jumping between prompts isn't limited.
    let prompts = t.scrollback().iter().filter(|r| r.is_prompt_start()).count();
    assert!(prompts > 4_900);
}

#[test]
fn sticky_header_only_when_the_prompt_is_out_of_view() {
    let mut t = term(20, 20);
    run(&mut t, "ls", "a\r\nb\r\n", 0);
    let b = t.last_command().unwrap().clone();
    assert!(t.prompt_above(b.prompt).is_none());
    assert_eq!(t.prompt_above(b.prompt + 1).unwrap().id, b.id);
    assert_eq!(t.prompt_above(b.prompt + 2).unwrap().id, b.id);
    // The next prompt, and the blank screen below it.
    assert!(t.prompt_above(b.prompt + 3).is_none());
    assert!(t.prompt_above(b.prompt + 8).is_none());
}

#[test]
fn scroll_regions_move_blocks() {
    // apt keeps a progress bar below a region, so its lines reach the history while the
    // rows below stay.
    let mut t = term(20, 6);
    run(&mut t, "ls", "x\r\n", 0);
    t.feed(b"apt\r\n\x1b]133;C\x07\x1b[1;5r\x1b[5;1H1\r\n2\r\n3\r\n\x1b[r\x1b[6;1H\x1b]133;D;0\x07");
    t.feed(PROMPT.as_bytes());
    let done: Vec<_> = t.commands().take(2).cloned().collect();
    assert_eq!((line_text(&t, done[0].prompt), output(&t, &done[0])), ("$ ls".into(), "x".into()));
    assert_eq!(line_text(&t, done[1].prompt), "$ apt");
    assert_eq!(output(&t, &done[1]), "\n1\n2\n3");
    // Reverse index at the top pushes everything down.
    let mut t = term(20, 8);
    run(&mut t, "ls", "x\r\n", 0);
    t.feed(b"\x1b[H\x1bM\x1bM\x1b[5;3H");
    let b = t.last_command().unwrap();
    assert_eq!((b.prompt, b.output, b.end), (2, Some(3), Some(4)));
    // Deleting its lines takes the command with them; the prompt moves up.
    t.feed(b"\x1b[3;1H\x1b[2M");
    assert_eq!(history(&t), []);
    assert_eq!(t.commands().next().unwrap().prompt, 2);
    assert_eq!(t.last_command().unwrap().command.as_deref(), Some("ls"));
}

// ---- resize ----

#[test]
fn blocks_survive_reflow() {
    let mut t = term(40, 8);
    for i in 0..10 {
        run(&mut t, &format!("echo {} {i}", "word ".repeat(4)), &format!("{}{i}\r\nend", "0123456789".repeat(3)), i);
    }
    let before: Vec<_> = t.commands().cloned().collect();
    let texts = history(&t);
    assert_eq!(texts[3].1, "0123456789012345678901234567893\nend");
    for (cols, rows) in [(7, 8), (3, 3), (100, 30), (40, 2), (13, 5), (40, 8)] {
        t.resize(cols, rows);
        assert_eq!(history(&t), texts, "at {cols}x{rows}");
        for (a, b) in before.iter().zip(t.commands()) {
            assert_eq!((a.id, a.state, a.exit, a.end_col), (b.id, b.state, b.exit, a.end_col));
            assert!(t.line(b.prompt).unwrap().is_prompt_start());
        }
        let input = t.commands().next().unwrap().input.unwrap();
        let input = (input.0 - t.commands().next().unwrap().prompt) as usize * cols + input.1;
        assert_eq!(input, 2, "at {cols}x{rows}");
    }
    assert_eq!(t.commands().cloned().collect::<Vec<_>>(), before);
}

#[test]
fn reflow_with_an_evicted_prompt() {
    let mut t = Term::with_scrollback(20, 4, 20);
    t.feed(format!("{PROMPT}seq\r\n\x1b]133;C\x07").as_bytes());
    for i in 0..100 {
        t.feed(format!("line {i}\r\n").as_bytes());
    }
    // Rewrapping to half the width pushes more lines out.
    for cols in [5, 20, 3, 80] {
        t.resize(cols, 4);
        let b = t.running_command().unwrap().clone();
        let first = t.line_id_range().0;
        assert!(b.prompt < first, "at {cols}");
        assert!(output(&t, &b).ends_with("line 98\nline 99"));
        assert_eq!(t.prompt_above(first).unwrap().id, b.id);
    }
}

#[test]
fn resize_while_a_full_screen_program_runs() {
    let mut t = term(40, 6);
    run(&mut t, "ls", "0123456789\r\n", 0);
    t.feed(b"vim\r\n\x1b]133;C\x07\x1b[?1049h\x1b[2J\x1b[Hvim\r\n\x1b[5S\x1b[3T\x1b[L\x1b[M");
    // The lines on the screen belong to vim, not to the blocks behind it.
    let screen = t.visible_line_id(0);
    assert!((0..6).all(|i| t.command_at_line(screen + i).is_none()));
    assert_eq!(output(&t, t.running_command().unwrap()), "");
    t.resize(4, 6);
    t.resize(5, 5);
    t.feed(b"\x1b[?1049l\x1b]133;D;0\x07");
    t.feed(PROMPT.as_bytes());
    assert_eq!(history(&t), hist([("ls", "0123456789"), ("vim", "")]));
    assert_eq!(line_text(&t, t.last_command().unwrap().prompt), "$ vim");
}

#[test]
fn a_program_that_dies_on_the_alternate_screen() {
    let mut t = term(40, 6);
    t.feed(format!("{PROMPT}vim\r\n\x1b]133;C\x07\x1b[?1049h\x1b[H~\r\n~").as_bytes());
    // Killed: the shell is back, still on the alternate screen, until it's reset.
    t.feed(format!("\x1b]133;D;137\x07{PROMPT}reset\r\n\x1b]133;C\x07\x1b[?1049l\x1b]133;D;0\x07{PROMPT}").as_bytes());
    let ids: Vec<_> = t.commands().map(|b| (b.state, b.exit)).collect();
    assert_eq!(ids.last(), Some(&(CommandState::Prompt, None)));
    assert_eq!(t.last_command().unwrap().command.as_deref(), None);
    assert_eq!(t.commands().next().unwrap().exit, Some(137));
}

// ---- clearing ----

#[test]
fn clear_command_leaves_no_block_but_is_reported() {
    let mut t = term(20, 6);
    for i in 0..5 {
        run(&mut t, &format!("cmd{i}"), "x\r\n", 0);
    }
    t.set_now_ms(7);
    // clear(1): home, erase the screen, erase the scrollback.
    run(&mut t, "clear", "\x1b[H\x1b[2J\x1b[3J", 0);
    assert_eq!(history(&t), []);
    let b = t.commands().next().unwrap();
    assert_eq!((t.commands().len(), b.prompt, b.input), (1, t.visible_line_id(0), Some((t.visible_line_id(0), 2))));
    let last = t.last_command().unwrap();
    assert_eq!((last.command.as_deref(), last.exit, last.finished_ms), (Some("clear"), Some(0), Some(7)));
    assert!(t.output_range(last).is_none());
    assert_eq!(t.command(last.id), Some(last));
    // Nothing to jump to.
    assert_eq!(t.screen().iter().filter(|r| r.is_prompt_start()).count(), 1);
    run(&mut t, "ls", "y\r\n", 0);
    assert_eq!(history(&t), hist([("ls", "y")]));
}

#[test]
fn ctrl_l_keeps_the_prompt_being_typed_at() {
    let mut t = term(20, 6);
    run(&mut t, "ls", "x\r\n", 0);
    let id = t.commands().next_back().unwrap().id;
    // readline: clear, then the prompt again with what was typed.
    t.feed(format!("ec\x1b[H\x1b[2J{PROMPT}ec").as_bytes());
    let b = t.commands().next().unwrap();
    assert_eq!((t.commands().len(), b.id, b.prompt, b.state), (1, id, 0, CommandState::Prompt));
    // A shell whose prompt marks come from a hook doesn't print them again.
    t.feed(b"\x1b[3;1H\x1b[2J\x1b[H$ ec");
    assert_eq!((t.commands().len(), t.commands().next().unwrap().prompt), (1, 0));
    // One that repaints without erasing: whatever was below is overwritten.
    let mut t = term(20, 8);
    run(&mut t, "ls", "x\r\n", 0);
    run(&mut t, "pwd", "/\r\n", 0);
    t.feed(format!("\x1b[4;1H{PROMPT}").as_bytes());
    assert_eq!(history(&t), hist([("ls", "x"), ("pwd", "")]));
    // The old marks below don't come back when the rows move.
    t.feed(b"\x1b[H\x1bM\x1b[S");
    assert_eq!(history(&t), hist([("ls", "x"), ("pwd", "")]));
    assert_eq!(t.screen().iter().filter(|r| r.is_prompt_start()).count(), 3);
    t.feed(format!("\x1b[2;1H{PROMPT}").as_bytes());
    assert_eq!(history(&t), hist([("ls", "")]));
    t.feed(format!("\x1b[1;1H{PROMPT}").as_bytes());
    assert_eq!(t.commands().len(), 1);
}

#[test]
fn programs_that_clear_the_screen_and_go_on() {
    for clear in ["\x1b[H\x1b[2J", "\x1b[2J\x1b[H", "\x1b[H\x1b[J", "\x1b[2J\x1b[3J\x1b[H", "\x1bc"] {
        let mut t = term(20, 6);
        run(&mut t, "ls", "x\r\n", 0);
        // watch-like: each round starts from the top.
        t.feed(b"watch\r\n\x1b]133;C\x07round 1\r\n");
        t.feed(format!("{clear}round 2\r\nmore\r\n").as_bytes());
        let b = t.running_command().unwrap().clone();
        assert_eq!(output(&t, &b), "round 2\nmore", "{clear:?}");
        assert_eq!((b.output, b.prompt), (Some(t.visible_line_id(0)), t.visible_line_id(0)), "{clear:?}");
        t.feed(format!("\x1b]133;D;0\x07{PROMPT}").as_bytes());
        assert_eq!(history(&t), hist([("watch", "round 2\nmore")]), "{clear:?}");
    }
}

#[test]
fn clearing_cuts_what_is_partly_in_the_scrollback() {
    let mut t = term(20, 4);
    run(&mut t, "seq 6", "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n", 0);
    // $ seq 6, 1..4 are in the history; 5, 6 and the prompt are on the screen.
    assert_eq!(t.scrollback().len(), 4);
    t.feed(format!("\x1b[H\x1b[2J{PROMPT}").as_bytes());
    assert_eq!(history(&t), hist([("seq 6", "1\n2\n3")]));
    // ED 3 drops the rest.
    t.feed(b"\x1b[3J");
    assert_eq!(history(&t), []);
    assert_eq!(t.commands().len(), 1);
}

#[test]
fn erasing_a_line_or_part_of_the_screen_keeps_the_marks() {
    let mut t = term(20, 6);
    t.feed(format!("{PROMPT}make\r\n\x1b]133;C\x07").as_bytes());
    // Progress on one line, then erase below.
    t.feed(b"10%\r\x1b[2K20%\r\x1b[K30%\x1b[J");
    let b = t.running_command().unwrap();
    assert_eq!((b.prompt, b.output, output(&t, b).as_str()), (0, Some(1), "30%"));
    // Erase above (ED 1): the output goes on from where it is.
    t.feed(b"\r\n40%\x1b[1J\r\nx");
    let b = t.running_command().unwrap();
    assert_eq!(b.output, Some(0));
    assert_eq!(output(&t, b).trim(), "x");
}

#[test]
fn clear_screen_and_history_keeps_the_prompt() {
    let mut t = term(20, 6);
    for i in 0..5 {
        run(&mut t, &format!("cmd{i}"), "x\r\n", 0);
    }
    t.feed(b"\r\n\x1b]133;D;0\x07\x1b]133;A\x07~/src\r\n$ \x1b]133;B\x07echo a long command");
    let id = t.commands().next_back().unwrap().id;
    let typed = Selection::from(t.output_range(t.commands().next().unwrap()).unwrap());
    let (line, cursor) = (t.visible_line_id(t.cursor().0), t.cursor());
    t.scroll_display(3);
    t.clear_screen_and_history(true);
    assert_eq!(t.screen_text(), ["~/src", "$ echo a long comman", "d", "", "", ""]);
    assert_eq!((t.scrollback().len(), t.display_offset(), t.cursor()), (0, 0, (2, cursor.1)));
    // The line the user is on keeps its id, and older selections point nowhere.
    assert_eq!(t.visible_line_id(2), line);
    assert!(typed.range(&t).is_none());
    let b = t.commands().next().unwrap();
    assert_eq!((t.commands().len(), b.id, b.prompt), (1, id, t.visible_line_id(0)));
    t.feed(b"\r\n\x1b]133;C\x07out\r\n");
    assert_eq!(history(&t), hist([("echo a long command", "out")]));
    // While a command runs only the cursor's line stays (and it's still its output).
    t.feed(b"50%");
    t.clear_screen_and_history(true);
    assert_eq!(t.screen_text()[0], "50%");
    assert_eq!(output(&t, t.running_command().unwrap()), "50%");
    // Everything.
    t.clear_screen_and_history(false);
    assert!(t.screen_is_blank());
    assert_eq!(t.cursor(), (0, 0));
    t.feed(b"rest");
    assert_eq!(history(&t), hist([("echo a long command", "rest")]));
}

#[test]
fn clear_without_shell_integration_and_on_the_alternate_screen() {
    let mut t = term(5, 3);
    t.feed(b"a\r\nb\r\nc\r\nd\r\n12345678");
    t.clear_screen_and_history(true);
    // The cursor's line, whole even if it wraps.
    assert_eq!(t.screen_text(), ["12345", "678", ""]);
    assert_eq!(t.cursor(), (1, 3));
    t.feed(b"\r\n1\r\n2\r\n\x1b[?1049h\x1b[Hvim");
    t.clear_screen_and_history(true);
    assert_eq!((t.screen_text()[0].as_str(), t.scrollback().len()), ("vim", 0));
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.screen_text(), ["1", "2", ""]);
    let mut t = term(5, 2);
    t.feed(b"1\r\n2\r\n3");
    t.clear_history();
    assert_eq!((t.scrollback().len(), t.screen_text()), (0, vec!["2".to_string(), "3".into()]));
}

#[test]
fn bracketed_paste_does_not_outlive_the_command() {
    let mut t = term(40, 12);
    run(&mut t, "cat evil", "\x1b[?2004h", 0);
    assert!(!t.modes().bracketed_paste);
    // bash turns it on before it draws the prompt, so the prompt must not turn it off.
    t.feed(format!("\x1b[?2004l\r\n\x1b]133;D;130\x07\x1b[?2004h{PROMPT}").as_bytes());
    assert!(t.modes().bracketed_paste);
}

#[test]
fn the_edited_line_is_blanked_before_a_new_width() {
    let mut t = term(20, 8);
    t.feed(format!("above\r\n{PROMPT}a long command that wraps twice over").as_bytes());
    t.erase_edited_line();
    t.resize(30, 8);
    let text = t.screen_text().join("\n");
    assert_eq!(text.trim_end(), "above", "{text}");
    // Not while a command runs: that's output, and nothing would draw it again.
    run(&mut t, "make", "building\r\n", 0);
    t.feed(format!("{PROMPT}\r\n\x1b]133;C\x07output").as_bytes());
    let running = t.screen_text();
    t.erase_edited_line();
    assert_eq!(t.screen_text(), running);
}
