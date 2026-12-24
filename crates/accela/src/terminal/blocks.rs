//! Commands as blocks: a mark next to each prompt with how it went, the command kept in
//! view while scrolling its output, and copying a command's output whole.

use super::{Metrics, TerminalEvent, TerminalView};
use crate::app;
use crate::skin::Skin;
use crate::ui;
use accela_vt::{CommandBlock, CommandState};
use gpui::{Bounds, Context, Hsla, Pixels, Point, SharedString, px};

/// Commands quicker than this don't show how long they took.
const SLOW_MS: u64 = 2_000;

/// A command as the context menu sees it.
pub struct BlockRef {
    pub id: u32,
    pub command: String,
    pub has_output: bool,
}

/// The mark in the margin of a prompt, and a note on the right of its row.
pub(super) struct Mark {
    pub row: usize,
    pub color: Hsla,
    pub note: Option<(SharedString, Hsla)>,
}

/// The command pinned to the top while its output is being scrolled.
pub(super) struct Sticky {
    pub command: SharedString,
    pub note: Option<(SharedString, Hsla)>,
    pub color: Hsla,
}

fn outcome(b: &CommandBlock, skin: &Skin) -> (Hsla, Option<(SharedString, Hsla)>) {
    let slow = b.duration_ms().filter(|ms| *ms >= SLOW_MS).map(ui::duration);
    match (b.state, b.exit) {
        // No time while it runs, because nothing would update it when the program is quiet.
        (CommandState::Running, _) => (skin.accent, None),
        (CommandState::Finished, Some(code)) if code != 0 => {
            let what = match code {
                130 => "interrupted".to_string(),
                c => format!("exit {c}"),
            };
            let text = slow.map_or(what.clone(), |t| format!("{what} · {t}"));
            (skin.error, Some((text.into(), skin.error)))
        }
        _ => (Hsla { a: 0.35, ..skin.muted }, slow.map(|t| (t.into(), skin.faint))),
    }
}

impl TerminalView {
    pub(super) fn visible_marks(&self, skin: &Skin) -> Vec<Mark> {
        if !self.config.command_marks || self.term.modes().alt_screen {
            return Vec::new();
        }
        let first = self.term.visible_line_id(0);
        let last = first + self.term.rows() as u64;
        let commands = self.term.commands().rev();
        commands
            .skip_while(|b| b.prompt >= last)
            .take_while(|b| b.prompt >= first)
            .map(|b| {
                let (color, note) = outcome(b, skin);
                let row = (b.prompt - first) as usize;
                Mark { row, color, note: note.filter(|(t, _)| self.is_free(row, t.chars().count() + 2)) }
            })
            .collect()
    }

    /// Whether the last `cells` columns of a row are blank, so a note can go there.
    fn is_free(&self, row: usize, cells: usize) -> bool {
        let cols = self.term.cols();
        let row = self.term.visible_row(row);
        cells < cols && row.cells.iter().skip(cols - cells).all(|c| c.is_default_blank())
    }

    /// The command whose output fills the top of the view, when its prompt is above it.
    pub(super) fn sticky(&self, skin: &Skin) -> Option<Sticky> {
        // At the bottom the program owns the whole pane: never cover it.
        if !self.config.sticky_command || self.term.display_offset() == 0 || self.term.modes().alt_screen {
            return None;
        }
        let b = self.sticky_block()?;
        let command = b.command.as_deref()?.lines().next().filter(|l| !l.trim().is_empty())?.to_string();
        let (color, note) = outcome(b, skin);
        Some(Sticky { command: command.into(), note, color })
    }

    fn sticky_block(&self) -> Option<&CommandBlock> {
        self.term.prompt_above(self.term.visible_line_id(0))
    }

    /// Clicking the pinned command goes to where it was typed.
    pub(super) fn sticky_click(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.metrics else { return false };
        if !self.sticky_bounds(m).contains(&pos) || self.sticky(&app::skin(cx)).is_none() {
            return false;
        }
        let top = self.term.visible_line_id(0);
        let Some(up) = self.sticky_block().map(|b| top - b.prompt) else { return false };
        self.term.scroll_display(up as isize);
        cx.notify();
        true
    }

    pub(super) fn sticky_bounds(&self, m: Metrics) -> Bounds<Pixels> {
        let (b, pad) = (self.grid_bounds, px(self.config.padding));
        let origin = gpui::point(b.left() - pad, b.top() - pad);
        Bounds::new(origin, gpui::size(b.size.width + pad * 2.0, m.cell_h + pad + px(6.0)))
    }

    pub fn command_at(&self, pos: Point<Pixels>) -> Option<BlockRef> {
        if self.term.modes().alt_screen {
            return None;
        }
        let line = self.term.visible_line_id(self.cell_at(pos).0);
        let b = self.term.command_at_line(line)?;
        let command = b.command.clone().unwrap_or_default();
        let has_output = self.term.output_range(b).is_some();
        (has_output || !command.is_empty()).then_some(BlockRef { id: b.id, command, has_output })
    }

    pub fn copy_output(&mut self, id: u32, cx: &mut Context<Self>) {
        let block = self.term.command(id);
        let text = block.and_then(|b| self.term.output_range(b)).map(|r| r.text(&self.term)).filter(|t| !t.is_empty());
        let note = match text {
            Some(t) => {
                let n = t.lines().count();
                app::write_clipboard(cx, t);
                if n == 1 { "Copied one line".to_string() } else { format!("Copied {n} lines") }
            }
            None => "That command printed nothing".to_string(),
        };
        cx.emit(TerminalEvent::Toast("copy", note.into()));
    }

    pub(super) fn copy_last_output(&mut self, cx: &mut Context<Self>) {
        match self.term.last_command().map(|b| b.id) {
            Some(id) => self.copy_output(id, cx),
            None => cx.emit(TerminalEvent::Toast(
                "info",
                "No finished command here. Is shell integration on for this shell?".into(),
            )),
        }
    }

    /// Put a command on the prompt, without running it: any program can claim that a block's
    /// command was something else (`cat` of a hostile file is enough), so it has to be seen
    /// before Enter is pressed.
    pub fn type_again(&mut self, command: &str, cx: &mut Context<Self>) {
        if self.term.at_prompt() {
            self.paste(Some(command.to_string()), cx);
        } else {
            cx.emit(TerminalEvent::Toast("info", "Something is still running here".into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// The block left by a command that took `ms` and ended with `end` (the end of `133;D`).
    fn block(ms: u64, end: &str) -> CommandBlock {
        let mut t = accela_vt::Term::new(40, 5);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07");
        t.set_now_ms(ms);
        t.feed(format!("\x1b]133;D{end}\x07").as_bytes());
        t.last_command().unwrap().clone()
    }

    #[test]
    fn outcomes() {
        let skin = Skin::new(&Config::default().scheme(true));
        let note = |ms, end: &str| outcome(&block(ms, end), &skin).1.map(|(t, _)| t.to_string());
        assert_eq!(note(500, ";0"), None, "quick and fine: nothing to say");
        assert_eq!(note(83_000, ";0").as_deref(), Some("1m 23s"));
        assert_eq!(note(10, ";127").as_deref(), Some("exit 127"));
        assert_eq!(note(5_000, ";130").as_deref(), Some("interrupted · 5.0s"));
        assert_eq!(note(9_000, "").as_deref(), Some("9.0s"), "an unknown status isn't a failure");
        assert_eq!(outcome(&block(9_000, ";1"), &skin).0, skin.error);
        let running = CommandBlock { state: CommandState::Running, ..block(0, ";0") };
        assert_eq!(outcome(&running, &skin), (skin.accent, None));
    }
}
