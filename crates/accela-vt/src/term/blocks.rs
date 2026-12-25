//! Command blocks from shell integration (OSC 133, plus VS Code's OSC 633 dialect).
//!
//! Where things are is decided by the marks stored in the rows ([`crate::cell::Mark`]):
//! they scroll, reflow and disappear together with the text they sit on. A
//! [`CommandBlock`] caches those places as line ids. Scrolling the whole screen keeps line
//! ids, so printing never touches the cache; only what reorders rows (scroll regions,
//! inserted lines, erased screens, resizes) derives again the few blocks on the screen.
//!
//! The text of a block is untrusted: any program can print these sequences, so a command
//! line found here must never run without the user seeing and confirming it.

use super::{Event, Rows, State, Term, limits};
use crate::cell::{Mark, MarkKind, Row, flags};
use crate::selection::{Point, SelectionRange};
use crate::util::percent_decode;
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommandState {
    /// The shell shows its prompt and nothing was run yet. Only the newest block.
    Prompt,
    Running,
    Finished,
}

/// A prompt, the command typed at it and the command's output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandBlock {
    /// Unique and increasing for the life of the terminal.
    pub id: u32,
    pub state: CommandState,
    /// Line id of the prompt's first row. Lower than [`Term::line_id_range`] once that row
    /// left the scrollback. If the prompt was erased while the output stayed, the first
    /// line that is left.
    pub prompt: u64,
    /// Column where the prompt starts; 0 unless the output before it didn't end in a newline.
    pub prompt_col: usize,
    /// Line id and column where the user's input starts.
    pub input: Option<(u64, usize)>,
    /// Line id where the output starts.
    pub output: Option<u64>,
    /// Column where the output starts; 0 for every sane shell.
    pub output_col: usize,
    /// Line id where the command ended: the line after the output, unless `end_col` > 0.
    pub end: Option<u64>,
    /// How many columns of line `end` are still output (it didn't end in a newline).
    pub end_col: usize,
    /// The command line, if known. At most [`limits::MAX_COMMAND_CHARS`] characters; a
    /// longer one ends in "…", so that running it again can't silently do something else.
    pub command: Option<String>,
    /// Working directory when the command started.
    pub cwd: Option<String>,
    /// Exit status, if the shell reported one.
    pub exit: Option<i32>,
    /// Times on the clock given to [`Term::set_now_ms`]. `started_ms` is unknown for shells
    /// that don't announce the start (see [`Term::notify_enter`]).
    pub started_ms: Option<u64>,
    pub finished_ms: Option<u64>,
}

impl CommandBlock {
    pub fn duration_ms(&self) -> Option<u64> {
        Some(self.finished_ms?.saturating_sub(self.started_ms?))
    }

    /// Finished with a non-zero status.
    pub fn failed(&self) -> bool {
        self.exit.is_some_and(|c| c != 0)
    }

    fn forget_from(&mut self, line: u64) {
        if self.prompt >= line {
            self.prompt = LOST;
        }
        self.input = self.input.filter(|(l, _)| *l < line);
        self.output = self.output.filter(|l| *l < line);
        self.end = self.end.filter(|l| *l < line);
    }

    /// The last known position before the end ([`LOST`] if there is none). Later parts of
    /// the block can't precede it.
    fn progress(&self) -> (u64, usize) {
        let output = self.output.map(|l| (l, self.output_col));
        output.or(self.input).unwrap_or((self.prompt, self.prompt_col))
    }

    fn position(&self, kind: MarkKind) -> Option<u64> {
        match kind {
            MarkKind::PromptStart => Some(self.prompt),
            MarkKind::InputStart => self.input.map(|(l, _)| l),
            MarkKind::OutputStart => self.output,
            MarkKind::OutputEnd => self.end,
        }
    }

    fn set_position(&mut self, kind: MarkKind, line: u64, col: usize) {
        match kind {
            MarkKind::PromptStart => (self.prompt, self.prompt_col) = (line, col),
            MarkKind::InputStart => self.input = Some((line, col)),
            MarkKind::OutputStart => (self.output, self.output_col) = (Some(line), col),
            MarkKind::OutputEnd => (self.end, self.end_col) = (Some(line), col),
        }
    }
}

/// `prompt` of a block whose prompt mark is being looked for.
const LOST: u64 = u64::MAX;

#[derive(Default)]
pub(super) struct Blocks {
    /// Oldest first. Every block but the last one is finished.
    list: VecDeque<CommandBlock>,
    last_id: u32,
    /// The last command forgotten after finishing. `clear` leaves no trace of itself on
    /// the screen, but the UI still wants its exit status and duration.
    gone: Option<Box<CommandBlock>>,
    /// Command line announced ahead of its start (OSC 633;E).
    cmdline: Option<String>,
    /// The shell reports when a command starts (133;C). cmd.exe can't: it only has PROMPT.
    announces_start: bool,
    /// The shell says how commands ended (133;D;0). cmd.exe can't do that either.
    gives_status: bool,
    /// Scratch for [`Blocks::unpin`]: (prompt, output, end) before the rows moved.
    before: Vec<(u64, Option<u64>, Option<u64>)>,
}

impl Blocks {
    fn find(&self, id: u32) -> Option<usize> {
        self.list.binary_search_by_key(&id, |b| b.id).ok()
    }

    fn forget(&mut self, b: CommandBlock) {
        if b.state == CommandState::Finished && self.gone.as_ref().is_none_or(|g| g.id < b.id) {
            self.gone = Some(Box::new(CommandBlock { input: None, output: None, end: None, ..b }));
        }
    }

    /// Forget every position from line `base` on, to be set again from the marks. Returns
    /// the index of the first block involved.
    pub(super) fn unpin(&mut self, base: u64) -> usize {
        let settled = |b: &CommandBlock| b.end.is_some_and(|e| e < base);
        let from = self.list.iter().rposition(settled).map_or(0, |i| i + 1);
        self.before.clear();
        for b in self.list.range_mut(from..) {
            self.before.push((b.prompt, b.output, b.end));
            b.forget_from(base);
        }
        from
    }

    pub(super) fn pin(&mut self, from: usize, m: Mark, line: u64) {
        if let Some(i) = self.find(m.block).filter(|&i| i >= from) {
            self.list[i].set_position(m.kind, line, m.col as usize);
        }
    }
}

impl State {
    pub(super) fn first_screen_line(&self) -> u64 {
        self.evicted + self.scrollback.len() as u64
    }

    fn primary(&self) -> &Rows {
        if self.modes.alt_screen { &self.other } else { &self.screen }
    }

    fn primary_line(&self, id: u64) -> Option<&Row> {
        let i = id.checked_sub(self.evicted)? as usize;
        let sb = self.scrollback.len();
        if i < sb { self.scrollback.get(i) } else { self.primary().get(i - sb) }
    }

    fn primary_line_mut(&mut self, id: u64) -> Option<&mut Row> {
        let i = id.checked_sub(self.evicted)? as usize;
        let sb = self.scrollback.len();
        if i < sb {
            self.scrollback.get_mut(i)
        } else if self.modes.alt_screen {
            self.other.get_mut(i - sb)
        } else {
            self.screen.get_mut(i - sb)
        }
    }

    /// Where a mark printed now belongs: (line id, column). Blocks live on the primary
    /// screen; if a program died on the alternate one, that's where its cursor was saved.
    fn mark_position(&self) -> (u64, usize) {
        let c = if self.modes.alt_screen { &self.saved[0].cursor } else { &self.cursor };
        let col = if c.pending_wrap { self.cols } else { c.col.min(self.cols - 1) };
        (self.first_screen_line() + c.row.min(self.rows - 1) as u64, col)
    }

    /// Put a mark of block `i` on a line, taking it off the line it was on.
    fn move_mark(&mut self, i: usize, kind: MarkKind, line: u64, col: usize) {
        let b = &mut self.blocks.list[i];
        let (block, old) = (b.id, b.position(kind));
        b.set_position(kind, line, col);
        if let Some(r) = old.filter(|l| *l != line).and_then(|l| self.primary_line_mut(l)) {
            r.clear_mark(kind, block);
        }
        if let Some(r) = self.primary_line_mut(line) {
            r.set_mark(Mark { kind, col: col as u16, block });
        }
    }

    // ---- the protocol ----

    pub(super) fn osc_shell(&mut self, args: &[&[u8]], vscode: bool) {
        let Some((&cmd, args)) = args.split_first() else { return };
        match cmd {
            // Continuation (PS2) and right-hand prompts are part of the prompt being shown.
            b"A" | b"N" if args.iter().any(|a| matches!(*a, b"k=s" | b"k=c" | b"k=r")) => {}
            b"A" | b"N" => self.prompt_start(),
            b"B" => self.input_start(),
            b"C" => {
                let explicit = if vscode { None } else { explicit_command(args) };
                self.command_start(explicit);
            }
            b"D" => {
                // Windows reports NTSTATUS codes as unsigned: keep their bits.
                let exit = args.first().and_then(|c| std::str::from_utf8(c).ok()?.parse::<i64>().ok());
                self.command_end(exit.map(|c| c as i32), vscode);
            }
            b"E" if vscode => {
                let Some(text) = args.first().and_then(|t| clean_command(&vscode_unescape(t))) else { return };
                match self.blocks.list.back_mut() {
                    Some(b) if b.state == CommandState::Running => b.command = Some(text),
                    _ => self.blocks.cmdline = Some(text),
                }
            }
            b"P" if vscode => {
                if let Some(dir) = args.first().and_then(|a| a.strip_prefix(b"Cwd=")) {
                    self.set_cwd(&vscode_unescape(dir), None);
                }
            }
            _ => {}
        }
    }

    fn prompt_start(&mut self) {
        // A program that died without clearing its progress bar.
        self.set_progress(None);
        let (line, col) = self.mark_position();
        let mut moved = None;
        match self.blocks.list.back().map(|b| (b.state, b.prompt)) {
            Some((CommandState::Prompt, at)) if at == line => {
                // The shell is just drawing its prompt again.
                let i = self.blocks.list.len() - 1;
                self.move_mark(i, MarkKind::PromptStart, line, col);
                let b = &mut self.blocks.list[i];
                if let Some(input) = b.input.take_if(|input| *input < (line, col)) {
                    let id = b.id;
                    if let Some(r) = self.primary_line_mut(input.0) {
                        r.clear_mark(MarkKind::InputStart, id);
                    }
                }
                return;
            }
            Some((CommandState::Prompt, at)) => {
                // Nothing ran at the last prompt (Ctrl+C, empty Enter, Ctrl+L): the block
                // follows the shell. The prompt left behind can still be jumped to.
                moved = self.blocks.list.pop_back();
                if let Some(b) = &moved {
                    for line in [Some(at), b.input.map(|p| p.0)].into_iter().flatten() {
                        if let Some(r) = self.primary_line_mut(line) {
                            r.retain_marks(|m| m.block != b.id);
                        }
                    }
                }
                if let Some(r) = self.primary_line_mut(at) {
                    r.set_mark(Mark { kind: MarkKind::PromptStart, col: 0, block: 0 });
                }
            }
            // The shell doesn't report the end, or another one was started inside it.
            Some((CommandState::Running, _)) => self.finish_command(None),
            _ => {}
        }
        self.blocks.cmdline = None;

        // The prompt is drawn over whatever was here (Ctrl+L without erasing, a shell that
        // redraws higher up after a resize): nothing older reaches past this line.
        while let Some(b) = self.blocks.list.pop_back_if(|b| b.prompt >= line) {
            self.blocks.forget(b);
        }
        let last = self.blocks.list.back().map(|b| b.id);
        let row = (line - self.first_screen_line()) as usize;
        let screen = if self.modes.alt_screen { &mut self.other } else { &mut self.screen };
        screen[row].retain_marks(|m| Some(m.block) == last);
        screen.range_mut(row + 1..).for_each(Row::clear_marks);
        if let Some(b) = self.blocks.list.back_mut() {
            b.forget_from(line + 1);
            if b.end.is_none() {
                let (line, col) = b.progress().max((line, 0));
                self.move_mark(self.blocks.list.len() - 1, MarkKind::OutputEnd, line, col);
            }
        }

        let block = moved.unwrap_or_else(|| {
            self.blocks.last_id += 1;
            CommandBlock {
                id: self.blocks.last_id,
                state: CommandState::Prompt,
                prompt: line,
                prompt_col: col,
                input: None,
                output: None,
                output_col: 0,
                end: None,
                end_col: 0,
                command: None,
                cwd: None,
                exit: None,
                started_ms: None,
                finished_ms: None,
            }
        });
        self.blocks.list.push_back(CommandBlock { prompt: line, input: None, ..block });
        self.move_mark(self.blocks.list.len() - 1, MarkKind::PromptStart, line, col);
        if self.blocks.list.len() > limits::MAX_COMMANDS
            && let Some(b) = self.blocks.list.pop_front()
        {
            self.blocks.forget(b);
        }
        self.events.push(Event::Prompt);
    }

    fn input_start(&mut self) {
        match self.blocks.list.back().map(|b| b.state) {
            Some(CommandState::Prompt) => {}
            Some(CommandState::Running) => return,
            // A shell that only marks the end of its prompt.
            _ => self.prompt_start(),
        }
        let (line, col) = self.mark_position();
        let i = self.blocks.list.len() - 1;
        let b = &self.blocks.list[i];
        // With the cursor above the prompt it makes no sense.
        if (line, col) >= (b.prompt, b.prompt_col) {
            self.move_mark(i, MarkKind::InputStart, line, col);
        }
    }

    fn command_start(&mut self, explicit: Option<String>) {
        self.blocks.announces_start = true;
        let explicit = explicit.or(self.blocks.cmdline.take());
        let Some(b) = self.blocks.list.back() else { return };
        let i = self.blocks.list.len() - 1;
        let (line, col) = self.mark_position().max(b.progress());
        let state = b.state;
        if state == CommandState::Finished || b.output.is_some() {
            // From a hook that fires more than once (bash's DEBUG trap).
            return;
        }
        let command = explicit.or_else(|| self.typed_text(i, (line, col)));
        self.move_mark(i, MarkKind::OutputStart, line, col);
        if state == CommandState::Prompt {
            self.start_command(i, command, Some(self.now_ms));
        } else {
            // `notify_enter` took an Enter for the start, maybe one in the middle of a
            // multi-line command. This is the real one.
            let b = &mut self.blocks.list[i];
            b.command = command.or(b.command.take());
            b.started_ms = Some(self.now_ms);
        }
    }

    fn start_command(&mut self, i: usize, command: Option<String>, now: Option<u64>) {
        let b = &mut self.blocks.list[i];
        b.state = CommandState::Running;
        b.command = command;
        b.started_ms = now;
        b.cwd = self.cwd.clone();
        self.events.push(Event::CommandStarted { id: b.id });
    }

    fn command_end(&mut self, exit: Option<i32>, vscode: bool) {
        let state = self.blocks.list.back().map(|b| b.state);
        // Left on by a program that died, or printed by a file, this mode would turn pastes at
        // the next prompt into something the shell doesn't expect. Shells that want it ask
        // for it again before they read a line.
        self.modes.bracketed_paste = false;
        // No start was reported. Either nothing ran (Ctrl+C, empty Enter) or this shell never
        // reports it, like cmd.exe. What it did so far tells which.
        let nothing_ran = match exit {
            Some(130) => true,
            Some(_) => self.blocks.announces_start,
            None => vscode || self.blocks.gives_status,
        };
        if exit.is_some() {
            self.blocks.gives_status = true;
        } else if state == Some(CommandState::Running) {
            // The command turned out to be another shell, one that can't tell.
            (self.blocks.gives_status, self.blocks.announces_start) = (false, false);
        }
        match state {
            Some(CommandState::Running) => self.finish_command(exit),
            Some(CommandState::Prompt) if !nothing_ran => {
                let i = self.blocks.list.len() - 1;
                let command = self.blocks.cmdline.take().or_else(|| self.typed_line(i));
                if command.is_some() {
                    self.blocks.announces_start = false;
                    self.start_command(i, command, None);
                    self.finish_command(exit);
                }
            }
            _ => {}
        }
    }

    /// Close the running (last) block at the cursor.
    fn finish_command(&mut self, exit: Option<i32>) {
        let i = self.blocks.list.len() - 1;
        let at = self.mark_position();
        let b = &self.blocks.list[i];
        if b.output.is_none() {
            // The output starts below the line where the command was typed.
            let typed = b.progress();
            let below = (self.logical_end(typed.0) + 1, 0);
            let (line, col) = if below <= at { below } else { at.max(typed) };
            self.move_mark(i, MarkKind::OutputStart, line, col);
        }
        let b = &self.blocks.list[i];
        // A program may leave the cursor above where it started: then nothing is left.
        let (line, col) = at.max(b.progress());
        self.move_mark(i, MarkKind::OutputEnd, line, col);
        let now = self.now_ms;
        let b = &mut self.blocks.list[i];
        b.state = CommandState::Finished;
        b.exit = exit;
        b.finished_ms = Some(now);
        self.events.push(Event::CommandFinished { id: b.id });
    }

    fn logical_end(&self, mut line: u64) -> u64 {
        while self.primary_line(line).is_some_and(|r| r.wrapped) {
            line += 1;
        }
        line
    }

    /// The text between the start of block `i`'s input and `end` (exclusive).
    fn typed_text(&self, i: usize, end: (u64, usize)) -> Option<String> {
        let (mut line, mut from) = self.blocks.list[i].input?;
        let mut out = String::new();
        while line <= end.0 && out.len() <= limits::MAX_COMMAND_CHARS * 4 {
            let Some(row) = self.primary_line(line) else { break };
            let last = line == end.0;
            let start = out.len();
            row.text(from, if last { end.1 } else { usize::MAX }, &mut out);
            if last || !row.wrapped {
                out.truncate(start + out[start..].trim_end().len());
                out.push('\n');
            }
            line += 1;
            from = 0;
        }
        clean_command(&out)
    }

    /// The input of block `i` when all we know is that it's a single line.
    fn typed_line(&self, i: usize) -> Option<String> {
        let (line, _) = self.blocks.list[i].input?;
        self.typed_text(i, (self.logical_end(line), usize::MAX))
    }

    // ---- keeping up with the screen ----

    /// Rows `from..to` of the current screen were erased whole, marks included. What is
    /// still going on (the prompt, the running command) continues from the top of them.
    pub(super) fn erase_marks(&mut self, from: usize, to: usize) {
        if self.modes.alt_screen || from >= to {
            return;
        }
        self.screen.range_mut(from..to).for_each(Row::clear_marks);
        let Some(i) = self.blocks.list.len().checked_sub(1) else { return };
        let base = self.first_screen_line();
        let top = base + from as u64;
        let erased = |l: u64| (top..base + to as u64).contains(&l);
        let b = &self.blocks.list[i];
        match b.state {
            CommandState::Prompt if erased(b.prompt) => self.move_mark(i, MarkKind::PromptStart, top, 0),
            CommandState::Running if erased(b.progress().0) => self.move_mark(i, MarkKind::OutputStart, top, 0),
            _ => {}
        }
        self.sync_blocks();
    }

    /// Rows of the current screen changed places or were lost.
    pub(super) fn sync_blocks(&mut self) {
        if self.modes.alt_screen || self.blocks.list.is_empty() {
            return;
        }
        let base = self.first_screen_line();
        let from = self.blocks.unpin(base);
        for (row, line) in self.screen.iter().zip(base..) {
            for m in row.marks() {
                self.blocks.pin(from, *m, line);
            }
        }
        self.repair_blocks(from);
    }

    /// After [`Blocks::unpin`] and pinning: settle the blocks whose marks are gone, and
    /// keep the list in order.
    pub(super) fn repair_blocks(&mut self, from: usize) {
        let base = self.first_screen_line();
        let mut limit = base + self.rows as u64 - 1;
        let cursor = self.mark_position().0;
        for i in (from..self.blocks.list.len()).rev() {
            let (prompt, output, end) = self.blocks.before[i - from];
            // What reaches into the next block, or was on one of the rows that a resize
            // dropped because they didn't fit below the cursor.
            let b = &mut self.blocks.list[i];
            let (id, lines) = (b.id, [b.prompt, b.input.map_or(0, |p| p.0), b.output.unwrap_or(0), b.end.unwrap_or(0)]);
            b.forget_from(limit + 1);
            for line in lines.into_iter().filter(|l| *l > limit) {
                if let Some(r) = self.primary_line_mut(line) {
                    r.retain_marks(|m| m.block != id);
                }
            }
            let b = &self.blocks.list[i];
            match b.state {
                CommandState::Prompt if b.prompt == LOST => {
                    let at = (prompt.clamp(base, cursor), 0);
                    let (line, col) = b.input.map_or(at, |input| at.min(input));
                    self.move_mark(i, MarkKind::PromptStart, line, col);
                }
                CommandState::Running if b.output.is_none() && (output.is_some() || b.progress().0 == LOST) => {
                    let at = (output.unwrap_or(prompt).clamp(base, limit), 0);
                    let known = b.progress();
                    let (line, col) = if known.0 == LOST { at } else { at.max(known) };
                    self.move_mark(i, MarkKind::OutputStart, line, col);
                }
                CommandState::Finished => {
                    let start = b.progress();
                    if start.0 > limit {
                        // Includes LOST: there is nothing left.
                        if let Some(b) = self.blocks.list.remove(i) {
                            self.blocks.forget(b);
                        }
                        continue;
                    }
                    if b.end.is_none() {
                        let line = end.unwrap_or(start.0).min(limit);
                        let (line, col) = start.max((line, 0));
                        self.move_mark(i, MarkKind::OutputEnd, line, col);
                    }
                }
                _ => {}
            }
            let b = &mut self.blocks.list[i];
            if b.prompt == LOST {
                let first = b.input.or(b.output.map(|l| (l, b.output_col)));
                (b.prompt, b.prompt_col) = first.unwrap_or((limit, 0));
            }
            limit = b.prompt;
        }
    }

    /// Drop the blocks whose last line left the scrollback.
    pub(super) fn prune_blocks(&mut self) {
        let first = self.evicted;
        let gone = |b: &mut CommandBlock| {
            b.prompt < first && b.end.is_some_and(|e| e < first || (e == first && b.end_col == 0))
        };
        while let Some(b) = self.blocks.list.pop_front_if(gone) {
            self.blocks.forget(b);
        }
    }
}

impl Term {
    /// The time commands start and finish at, in milliseconds on any monotonic clock. Call
    /// it before [`Term::feed`]; this crate has no clock of its own.
    pub fn set_now_ms(&mut self, now: u64) {
        self.s.now_ms = now;
    }

    /// Commands with something left in memory, oldest first. The last one is the current
    /// prompt when the shell is waiting (see [`CommandState::Prompt`]).
    pub fn commands(&self) -> impl DoubleEndedIterator<Item = &CommandBlock> + ExactSizeIterator {
        self.s.blocks.list.iter()
    }

    /// A command by id: any of [`Term::commands`], or the last one that finished.
    pub fn command(&self, id: u32) -> Option<&CommandBlock> {
        let b = &self.s.blocks;
        b.find(id).map(|i| &b.list[i]).or_else(|| b.gone.as_deref().filter(|g| g.id == id))
    }

    /// The block line `line` belongs to. Lines of the alternate screen belong to none.
    pub fn command_at_line(&self, line: u64) -> Option<&CommandBlock> {
        let s = &self.s;
        let end = if s.modes.alt_screen { s.first_screen_line() } else { self.line_id_range().1 };
        if !(s.evicted..end).contains(&line) {
            return None;
        }
        let i = s.blocks.list.partition_point(|b| b.prompt <= line).checked_sub(1)?;
        let b = &s.blocks.list[i];
        let past = |e: u64| line > e || (line == e && b.end_col == 0 && line > b.prompt);
        (!b.end.is_some_and(past)).then_some(b)
    }

    /// The last command that finished. Commands that wiped the screen (`clear`) are still
    /// reported, with no `output`.
    pub fn last_command(&self) -> Option<&CommandBlock> {
        let listed = self.commands().rev().find(|b| b.state == CommandState::Finished);
        listed.into_iter().chain(self.s.blocks.gone.as_deref()).max_by_key(|b| b.id)
    }

    pub fn running_command(&self) -> Option<&CommandBlock> {
        self.s.blocks.list.back().filter(|b| b.state == CommandState::Running)
    }

    /// The shell is waiting for the user at its prompt.
    pub fn at_prompt(&self) -> bool {
        self.s.blocks.list.back().is_some_and(|b| b.state == CommandState::Prompt)
    }

    /// The command whose output covers `line` while its prompt is further up: what a sticky
    /// header should show when `line` is the top of the viewport.
    pub fn prompt_above(&self, line: u64) -> Option<&CommandBlock> {
        self.command_at_line(line).filter(|b| b.prompt < line && b.state != CommandState::Prompt)
    }

    /// What is left of a command's output, without trailing blank lines. Up to the bottom
    /// of the screen while it's running.
    pub fn output_range(&self, b: &CommandBlock) -> Option<SelectionRange> {
        let first = self.s.evicted;
        let mut start = Point { line: b.output?, col: b.output_col };
        if start.line < first {
            start = Point { line: first, col: 0 };
        }
        // On the alternate screen only the scrollback part of the primary one can be read.
        let end = if self.s.modes.alt_screen { self.s.first_screen_line() } else { self.line_id_range().1 };
        let (mut line, mut to) = b.end.filter(|e| *e < end).map_or((end, 0), |e| (e, b.end_col));
        // zsh shows that the output didn't end in a newline with a character of its own.
        let mut eol_mark = b.end_col == 0 && b.end.is_some();
        while line >= start.line {
            let from = if line == start.line { start.col } else { 0 };
            if let Some(row) = self.line(line)
                && let cells = &row.cells[..to.min(row.len())]
                && let Some(col) = cells.iter().rposition(|c| c.c != ' ').filter(|c| *c >= from)
            {
                let cell = &cells[col];
                let bold_inverse = cell.attrs.has(flags::BOLD) && cell.attrs.has(flags::INVERSE);
                if std::mem::take(&mut eol_mark) && bold_inverse && matches!(cell.c, '%' | '#') {
                    to = col;
                    continue;
                }
                let col = if cell.attrs.has(flags::WIDE) { col + 1 } else { col };
                return Some(SelectionRange { start, end: Point { line, col }, block: false });
            }
            line = line.checked_sub(1)?;
            to = usize::MAX;
        }
        None
    }

    /// Tell the terminal that the user pressed Enter. Some shells can't announce that a
    /// command starts (cmd.exe only has PROMPT, which marks prompts and ends); for those,
    /// this is when it does. Harmless otherwise: ignored unless the shell is waiting with
    /// something typed, and once a shell has announced a start by itself.
    pub fn notify_enter(&mut self) {
        if self.s.blocks.announces_start || !self.at_prompt() {
            return;
        }
        let s = &mut self.s;
        let i = s.blocks.list.len() - 1;
        let command = s.typed_line(i);
        if command.is_some() {
            s.start_command(i, command, Some(s.now_ms));
        }
    }
}

/// Make a command line safe to store and show, or `None` if it's blank.
fn clean_command(s: &str) -> Option<String> {
    let s = s.trim();
    let mut chars = s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    let mut out: String = chars.by_ref().take(limits::MAX_COMMAND_CHARS).collect();
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    (!out.is_empty()).then_some(out)
}

/// The command line in the parameters of 133;C, following kitty: `cmdline_url=` is
/// percent-encoded and `cmdline=` is quoted like bash's `printf %q`.
fn explicit_command(args: &[&[u8]]) -> Option<String> {
    args.iter().enumerate().find_map(|(i, a)| {
        if let Some(url) = a.strip_prefix(b"cmdline_url=") {
            clean_command(&String::from_utf8_lossy(&percent_decode(url)))
        } else if a.starts_with(b"cmdline=") {
            // Its semicolons are escaped for the shell, not for the OSC parser.
            clean_command(&shell_unquote(&args[i..].join(&b';')[b"cmdline=".len()..]))
        } else {
            None
        }
    })
}

/// Undo `printf %q`: backslash escapes and `$'…'`. Text with a bare space can't come from
/// it, so it's kept as it is.
fn shell_unquote(s: &[u8]) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b' ' | b'\t' => return String::from_utf8_lossy(s).into_owned(),
            b'\\' if i + 1 < s.len() => {
                out.push(s[i + 1]);
                i += 2;
            }
            b'$' if s.get(i + 1) == Some(&b'\'') => {
                i += 2;
                while i < s.len() && s[i] != b'\'' {
                    i += if s[i] == b'\\' { ansi_c_escape(&s[i + 1..], &mut out) + 1 } else { push(&mut out, s[i]) };
                }
                i += 1;
            }
            b => i += push(&mut out, b),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn push(out: &mut Vec<u8>, b: u8) -> usize {
    out.push(b);
    1
}

/// Decode what follows a backslash inside `$'…'`; returns how many bytes it took.
fn ansi_c_escape(s: &[u8], out: &mut Vec<u8>) -> usize {
    let Some(&c) = s.first() else { return push(out, b'\\') };
    let digits = |radix: u32, max: usize| s.iter().take(max).take_while(|b| (**b as char).is_digit(radix)).count();
    match c {
        b'0'..=b'7' => {
            let n = digits(8, 3);
            out.push(s[..n].iter().fold(0u8, |v, b| v.wrapping_mul(8).wrapping_add(b - b'0')));
            n
        }
        b'n' => push(out, b'\n'),
        b't' => push(out, b'\t'),
        b'r' => push(out, b'\r'),
        b'a' => push(out, 7),
        b'b' => push(out, 8),
        b'e' | b'E' => push(out, 0x1b),
        b'f' => push(out, 0xc),
        b'v' => push(out, 0xb),
        c => push(out, c),
    }
}

/// Undo the escaping of OSC 633 values: `\\` and `\xHH`.
fn vscode_unescape(s: &[u8]) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' {
            let hex = s.get(i + 2..i + 4).and_then(|h| std::str::from_utf8(h).ok());
            match (s.get(i + 1), hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
                (Some(b'\\'), _) => {
                    out.push(b'\\');
                    i += 2;
                    continue;
                }
                (Some(b'x' | b'X'), Some(b)) => {
                    out.push(b);
                    i += 4;
                    continue;
                }
                _ => {}
            }
        }
        out.push(s[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quoting() {
        let q = |s: &str| shell_unquote(s.as_bytes());
        assert_eq!(q("ls"), "ls");
        assert_eq!(q(r"echo\ hi\;\ ls"), "echo hi; ls");
        assert_eq!(q(r"echo\ \\\\"), r"echo \\");
        assert_eq!(q(r"$'a\nb\'c\\d\303\251'"), "a\nb'c\\dé");
        assert_eq!(q(r"foo$'\n'bar"), "foo\nbar");
        // Not quoted at all.
        assert_eq!(q(r#"echo "a\b""#), r#"echo "a\b""#);
        // Cut short.
        assert_eq!(q(r"a\"), r"a\");
        assert_eq!(q(r"$'a\"), r"a\");
        assert_eq!(q(r"$'a"), "a");
    }

    #[test]
    fn vscode_escapes() {
        let u = |s: &str| vscode_unescape(s.as_bytes());
        assert_eq!(u(r"echo a\x3b echo b\x0ac\\x3b"), "echo a; echo b\nc\\x3b");
        assert_eq!(u(r"\x3"), r"\x3");
        assert_eq!(u(r"\xzz\"), r"\xzz\");
        assert_eq!(u(r"C:\\Users\\é"), r"C:\Users\é");
    }

    #[test]
    fn commands_are_cleaned_and_capped() {
        assert_eq!(clean_command("  ls \x1b[31m\u{9b}\n"), Some("ls [31m".into()));
        assert_eq!(clean_command("a\n\tb"), Some("a\n\tb".into()));
        assert_eq!(clean_command(" \n"), None);
        let long = clean_command(&"x".repeat(10_000)).unwrap();
        assert_eq!(long.chars().count(), limits::MAX_COMMAND_CHARS);
        assert!(long.ends_with('…'));
    }
}
