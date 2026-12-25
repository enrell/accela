//! The mouse: selecting text, reporting to programs, links, the wheel and the scrollbar.

use super::info::is_local;
use super::{TerminalEvent, TerminalView};
use crate::app;
use crate::config::RightClick;
use crate::frame;
use accela_vt::MouseTracking;
use accela_vt::input::{InputModes, Key, KeyAction, KeyEvent, Mods, encode_key};
use accela_vt::mouse::{MouseAction, MouseButton, MouseEvent, encode_mouse};
use accela_vt::selection::{Point as SelPoint, Selection, SelectionKind, URL_SCHEMES, url_at};
use gpui::{
    App, Context, Modifiers, MouseButton as Button, MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection,
    Pixels, Point, ScrollWheelEvent, Task, Window, px,
};
use std::path::PathBuf;
use std::time::Duration;

/// Width of the scrollbar's mouse hit zone at the right edge of a pane.
const SCROLLBAR_HIT: f32 = 12.0;
const AUTOSCROLL_INTERVAL: Duration = Duration::from_millis(40);

#[derive(Default)]
pub(super) struct Mouse {
    pub selecting: bool,
    last_cell: Option<(usize, usize)>,
    /// Viewport row and link id under the pointer while Ctrl is held.
    pub link: Option<(usize, u16)>,
    /// Where a Ctrl+click would go.
    pub url: Option<String>,
    wheel_remainder: f32,
    /// Scrollbar drag in progress: grab point as a fraction of the thumb height.
    pub scrollbar_drag: Option<f32>,
    pub scrollbar_hover: bool,
    /// Selecting past the edge keeps scrolling: lines per tick, positive is up.
    autoscroll: isize,
    autoscroll_task: Option<Task<()>>,
    position: Point<Pixels>,
    /// The button a program was told is down. It must hear of the release wherever it is.
    reported: Option<Button>,
    /// Where the button went down, which is where a selection starts.
    anchor: Option<SelPoint>,
}

impl Mouse {
    /// The pointer stays ours even outside the pane.
    pub fn captured(&self) -> bool {
        self.selecting || self.scrollbar_drag.is_some() || self.reported.is_some()
    }
}

fn map_button(b: Button) -> MouseButton {
    match b {
        Button::Left => MouseButton::Left,
        Button::Middle => MouseButton::Middle,
        Button::Right => MouseButton::Right,
        Button::Navigate(NavigationDirection::Back) => MouseButton::Back,
        Button::Navigate(NavigationDirection::Forward) => MouseButton::Forward,
    }
}

impl TerminalView {
    /// Window position → (viewport row, col, pixel offset inside the grid).
    pub(super) fn cell_at(&self, pos: Point<Pixels>) -> (usize, usize, (usize, usize)) {
        let Some(m) = self.metrics else { return (0, 0, (0, 0)) };
        let o = self.grid_bounds.origin;
        let x = (f32::from(pos.x) - f32::from(o.x)).max(0.0);
        let y = (f32::from(pos.y) - f32::from(o.y)).max(0.0);
        let col = ((x / f32::from(m.cell_w)) as usize).min(self.term.cols() - 1);
        let row = ((y / f32::from(m.cell_h)) as usize).min(self.term.rows() - 1);
        (row, col, (x as usize, y as usize))
    }

    fn sel_point(&self, row: usize, col: usize) -> SelPoint {
        SelPoint { line: self.term.visible_line_id(row), col }
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = Selection::all(&self.term);
        cx.notify();
    }

    fn mouse_reporting(&self, m: &Modifiers) -> bool {
        self.term.modes().mouse != MouseTracking::None && !m.shift
    }

    fn report_mouse(&mut self, button: MouseButton, action: MouseAction, pos: Point<Pixels>, m: &Modifiers) {
        let (row, col, px) = self.cell_at(pos);
        let mods = Mods { shift: m.shift, alt: m.alt, ctrl: m.control, super_: false };
        let ev = MouseEvent { button, action, col, row, px, mods };
        if let Some(bytes) = encode_mouse(&ev, self.term.modes()) {
            self.write(bytes);
        }
    }

    pub(super) fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        self.hints = None;
        if self.failed {
            return;
        }
        if ev.button == Button::Left && (self.scrollbar_start(ev.position, cx) || self.sticky_click(ev.position, cx)) {
            return;
        }
        let (row, col, _) = self.cell_at(ev.position);
        if ev.button == Button::Left
            && ev.modifiers.control
            && let Some(url) = self.link_at(row, col)
        {
            open_link(&url, cx);
            return;
        }
        if self.mouse_reporting(&ev.modifiers) {
            self.mouse.reported = Some(ev.button);
            cx.notify();
            return self.report_mouse(map_button(ev.button), MouseAction::Press, ev.position, &ev.modifiers);
        }
        match ev.button {
            Button::Left => {
                let kind = match (ev.click_count, ev.modifiers.alt) {
                    (_, true) => SelectionKind::Block,
                    (1, _) => SelectionKind::Simple,
                    (2, _) => SelectionKind::Word,
                    _ => SelectionKind::Line,
                };
                let at = self.sel_point(row, col);
                match &mut self.selection {
                    // Shift+click extends what's selected.
                    Some(s) if ev.modifiers.shift && ev.click_count == 1 => s.update(at),
                    _ => {
                        self.selection = (ev.click_count > 1 || ev.modifiers.alt).then(|| Selection::new(kind, at));
                    }
                }
                self.mouse.selecting = true;
                self.mouse.anchor = Some(at);
                self.mouse.last_cell = Some((row, col));
                cx.notify();
            }
            Button::Middle => self.paste(app::read_primary(cx), cx),
            Button::Right if self.config.right_click == RightClick::Paste => {
                // The Windows console habit: copy if something is selected, else paste.
                if self.has_selection() {
                    self.copy(cx);
                    self.selection = None;
                    cx.notify();
                } else {
                    self.paste(app::read_clipboard(cx), cx);
                }
            }
            Button::Right => {
                let link = self.link_at(row, col);
                cx.emit(TerminalEvent::Menu { position: ev.position, link });
            }
            _ => {}
        }
    }

    pub(super) fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.mouse.position = ev.position;
        let pressed = ev.pressed_button == Some(Button::Left);
        if self.mouse.scrollbar_drag.is_some() && pressed {
            return self.scrollbar_move(ev.position, cx);
        }
        let hover = self.in_scrollbar_zone(ev.position);
        if hover != self.mouse.scrollbar_hover {
            self.mouse.scrollbar_hover = hover;
            cx.notify();
        }
        if self.mouse.selecting && pressed {
            self.extend_selection(cx);
            return self.update_autoscroll(cx);
        }
        let (row, col, _) = self.cell_at(ev.position);
        self.update_hover(row, col, ev.modifiers.control, cx);
        let wants_motion = match self.term.modes().mouse {
            MouseTracking::AnyEvent => true,
            MouseTracking::ButtonEvent => ev.pressed_button.is_some(),
            _ => false,
        };
        // A drag that started as the program's stays the program's, Shift or not.
        let theirs = self.mouse.reported.is_some() || self.mouse_reporting(&ev.modifiers);
        if theirs && wants_motion && self.mouse.last_cell != Some((row, col)) {
            self.mouse.last_cell = Some((row, col));
            let b = ev.pressed_button.map_or(MouseButton::None, map_button);
            self.report_mouse(b, MouseAction::Motion, ev.position, &ev.modifiers);
        }
    }

    fn extend_selection(&mut self, cx: &mut Context<Self>) {
        let (row, col, _) = self.cell_at(self.mouse.position);
        if self.mouse.autoscroll == 0 && self.mouse.last_cell == Some((row, col)) {
            return;
        }
        let p = self.sel_point(row, col);
        match &mut self.selection {
            Some(s) => s.update(p),
            None => {
                // By line, not by row: output may have scrolled since the press.
                let start = self.mouse.anchor.unwrap_or(p);
                let mut s = Selection::new(SelectionKind::Simple, start);
                s.update(p);
                self.selection = Some(s);
            }
        }
        self.mouse.last_cell = Some((row, col));
        cx.notify();
    }

    /// Dragging above or below the pane scrolls, faster the farther away.
    fn update_autoscroll(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.metrics else { return };
        let (b, y) = (self.grid_bounds, self.mouse.position.y);
        let speed = |d: Pixels| 1 + (f32::from(d) / f32::from(m.cell_h)) as isize;
        self.mouse.autoscroll = match y {
            y if y < b.top() => speed(b.top() - y),
            y if y > b.bottom() => -speed(y - b.bottom()),
            _ => 0,
        };
        if self.mouse.autoscroll == 0 {
            self.mouse.autoscroll_task = None;
        } else if self.mouse.autoscroll_task.is_none() {
            self.mouse.autoscroll_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(AUTOSCROLL_INTERVAL).await;
                    let more = this.update(cx, |v, cx| {
                        if !v.mouse.selecting || v.term.modes().alt_screen {
                            return false;
                        }
                        v.term.scroll_display(v.mouse.autoscroll);
                        v.extend_selection(cx);
                        true
                    });
                    if !matches!(more, Ok(true)) {
                        return;
                    }
                }
            }));
        }
    }

    pub(super) fn on_mouse_up(&mut self, ev: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.mouse.autoscroll = 0;
        self.mouse.autoscroll_task = None;
        if self.mouse.scrollbar_drag.take().is_some() {
            return cx.notify();
        }
        if self.mouse.selecting && ev.button == Button::Left {
            self.mouse.selecting = false;
            if let Some(text) = self.selection_text() {
                if self.config.copy_on_select {
                    app::write_clipboard(cx, text.clone());
                }
                app::write_primary(cx, text);
            }
            return cx.notify();
        }
        if self.mouse.reported == Some(ev.button) || self.mouse_reporting(&ev.modifiers) {
            self.mouse.reported = None;
            self.report_mouse(map_button(ev.button), MouseAction::Release, ev.position, &ev.modifiers);
            cx.notify();
        }
    }

    pub(super) fn on_scroll(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.metrics else { return };
        let dy = f32::from(ev.delta.pixel_delta(m.cell_h).y) / f32::from(m.cell_h) * self.config.scroll_speed;
        let modes = *self.term.modes();
        let reporting = self.mouse_reporting(&ev.modifiers);
        let ours = !reporting && !(modes.alt_screen && modes.alternate_scroll);
        // A notch arrives as three lines: that's how far we scroll, but a program counts
        // notches. A touchpad follows the fingers.
        let gain = if reporting && !ev.delta.precise() { 1.0 / 3.0 } else { 1.0 };
        let dy = dy * gain + self.mouse.wheel_remainder;
        let lines = dy.trunc() as isize;
        self.mouse.wheel_remainder = dy.fract();
        if lines == 0 {
            return;
        }
        if ev.modifiers.control && !reporting {
            return self.zoom_wheel(lines, cx);
        }
        let times = lines.unsigned_abs().min(10);
        if reporting {
            let b = if lines > 0 { MouseButton::WheelUp } else { MouseButton::WheelDown };
            for _ in 0..times {
                self.report_mouse(b, MouseAction::Press, ev.position, &ev.modifiers);
            }
        } else if !ours {
            let key = if lines > 0 { Key::Up } else { Key::Down };
            let ev = KeyEvent { key, mods: Mods::NONE, text: None, action: KeyAction::Press };
            if let Some(bytes) = encode_key(&ev, &InputModes { kitty_flags: 0, ..InputModes::from_term(&self.term) }) {
                self.write(bytes.repeat(times));
            }
        } else {
            self.term.scroll_display(lines);
            cx.notify();
        }
    }

    fn zoom_wheel(&mut self, lines: isize, cx: &mut Context<Self>) {
        self.font_size = (self.font_size + lines.signum() as f32).clamp(6.0, 72.0);
        cx.notify();
    }

    // ---- scrollbar ----

    fn total_lines(&self) -> usize {
        self.term.scrollback().len() + self.term.rows()
    }

    pub(super) fn thumb(&self) -> Option<(f32, f32)> {
        if self.term.modes().alt_screen {
            return None;
        }
        frame::scrollbar_thumb(self.total_lines(), self.term.rows(), self.term.display_offset())
    }

    fn in_scrollbar_zone(&self, pos: Point<Pixels>) -> bool {
        let b = self.grid_bounds;
        let right = f32::from(b.origin.x + b.size.width) + self.config.padding;
        self.thumb().is_some()
            && f32::from(pos.x) >= right - SCROLLBAR_HIT
            && f32::from(pos.x) <= right
            && pos.y >= b.origin.y
            && pos.y <= b.origin.y + b.size.height
    }

    /// Start a scrollbar drag if `pos` is on the scrollbar. A click on the track jumps there.
    fn scrollbar_start(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        if !self.in_scrollbar_zone(pos) {
            return false;
        }
        let Some((top, height)) = self.thumb() else { return false };
        let b = self.grid_bounds;
        let frac = (f32::from(pos.y - b.origin.y) / f32::from(b.size.height)).clamp(0.0, 1.0);
        let grab = if (top..top + height).contains(&frac) { (frac - top) / height } else { 0.5 };
        self.mouse.scrollbar_drag = Some(grab);
        self.scrollbar_move(pos, cx);
        true
    }

    fn scrollbar_move(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(grab), Some((_, height))) = (self.mouse.scrollbar_drag, self.thumb()) else { return };
        let b = self.grid_bounds;
        let frac = f32::from(pos.y - b.origin.y) / f32::from(b.size.height);
        let offset = frame::scrollbar_offset(self.total_lines(), self.term.rows(), frac - grab * height);
        let delta = offset as isize - self.term.display_offset() as isize;
        if delta != 0 {
            self.term.scroll_display(delta);
            cx.notify();
        }
    }

    // ---- links ----

    fn link_at(&self, row: usize, col: usize) -> Option<String> {
        let url = match self.term.hyperlink_at(row, col) {
            Some(l) => l.uri.clone(),
            None => url_at(&self.term, self.term.visible_line_id(row), col)?,
        };
        safe_url(&url).then_some(url)
    }

    #[cfg(test)]
    pub fn reported_button(&self) -> Option<Button> {
        self.mouse.reported
    }

    #[cfg(test)]
    pub fn wants_mouse(&self) -> bool {
        self.term.modes().mouse != MouseTracking::None
    }

    fn update_hover(&mut self, row: usize, col: usize, ctrl: bool, cx: &mut Context<Self>) {
        let (link, url) = if ctrl {
            let ext = self.term.visible_row(row).cells.get(col).map(|c| c.attrs.ext).unwrap_or(0);
            let osc8 = (ext != 0 && self.term.ext(ext).link.is_some()).then_some((row, ext));
            (osc8, self.link_at(row, col))
        } else {
            (None, None)
        };
        if link != self.mouse.link || url != self.mouse.url {
            self.mouse.link = link;
            self.mouse.url = url;
            cx.notify();
        }
    }
}

/// Only open schemes we trust; never `javascript:`, custom handlers, etc.
pub(super) fn safe_url(url: &str) -> bool {
    URL_SCHEMES.iter().any(|s| url.starts_with(s))
}

/// What following a link does. Links are program output, so none may ever run anything.
#[derive(Debug, PartialEq)]
pub enum Target {
    /// Hand to the system: a web or mail address.
    Url,
    /// A file or folder on this machine, to be shown, never started.
    Local(PathBuf),
    /// A file on another machine: not touched at all.
    Elsewhere,
}

pub fn target(url: &str) -> Target {
    let Some(rest) = url.strip_prefix("file://") else { return Target::Url };
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut bytes = Vec::with_capacity(path.len());
    let mut i = 0;
    while i < path.len() {
        let hex = path.get(i + 1..i + 3).filter(|_| path.as_bytes()[i] == b'%');
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(b) => (bytes.push(b), i += 3),
            None => (bytes.push(path.as_bytes()[i]), i += 1),
        };
    }
    let mut path = String::from_utf8_lossy(&bytes).into_owned();
    if cfg!(windows) {
        // "/C:/x" is C:\x.
        if path.as_bytes().get(2) == Some(&b':') {
            path.remove(0);
        }
        path = path.replace('/', "\\");
    }
    let share = path.starts_with(r"\\") || path.starts_with("//");
    if !is_local(host) || share || path.is_empty() {
        return Target::Elsewhere;
    }
    Target::Local(path.into())
}

/// Follow a link. Says what was done, for a notice.
pub fn open_link(url: &str, cx: &mut App) {
    match target(url) {
        Target::Url => cx.open_url(url),
        // A folder opens; anything else is pointed at in its folder.
        Target::Local(path) if path.is_dir() => cx.open_with_system(&path),
        Target::Local(path) => cx.reveal_path(&path),
        Target::Elsewhere => eprintln!("accela: not opening a file on another machine: {url}"),
    }
}

/// Room the scrollbar needs, for things that must not sit under it.
pub(super) fn scrollbar_room() -> Pixels {
    px(SCROLLBAR_HIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_never_run_anything() {
        assert_eq!(target("https://example.com/a%20b"), Target::Url);
        let local = |p: &str| Target::Local(if cfg!(windows) { p.replace('/', "\\") } else { p.to_string() }.into());
        let file = if cfg!(windows) { "file:///C:/x/pwn.bat" } else { "file:///x/pwn.sh" };
        assert_eq!(target(file), local(if cfg!(windows) { "C:/x/pwn.bat" } else { "/x/pwn.sh" }));
        assert_eq!(target("file://localhost/tmp/a%20b"), local("/tmp/a b"));
        for remote in ["file://evil.example/share/x.exe", "file:////evil.example/share/x.exe", "file://host"] {
            assert_eq!(target(remote), Target::Elsewhere, "{remote}");
        }
    }
}
