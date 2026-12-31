//! A terminal pane: owns a [`Term`] and its PTY, turns GPUI input into terminal input and
//! paints [`crate::frame::Frame`]s.

mod blocks;
mod find;
mod hints;
mod info;
mod keyboard;
mod mouse;
mod paint;
mod send_image;

pub use info::{AgentStatus, PaneInfo, Status};
pub use keyboard::Input;
pub use mouse::open_link;

use crate::Launch;
use crate::app;
use crate::config::{Config, CursorStyle as CursorSetting};
use crate::session::PaneState;
use accela_pty::{Command, Pty};
use accela_sys::profiles::{self, Profile, ShellKind};
use accela_sys::{git::GitInfo, integration, process::Process};
use accela_vt::selection::Selection;
use accela_vt::{CursorShape, Event, Term};
use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, Font, FontFallbacks, FontFeatures, Pixels, Point, SharedString, Task,
    Window, font, prelude::*, px,
};
use std::cell::Cell;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Max bytes parsed per UI turn; keeps the UI responsive under `cat /dev/urandom`.
const MAX_BATCH: usize = 1 << 20;
/// Programs get this long to finish a synchronized update (mode 2026) before we draw anyway.
const SYNC_TIMEOUT: Duration = Duration::from_millis(150);
const BLINK_INTERVAL: Duration = Duration::from_millis(530);
/// A shell that fails this soon never worked: keep its message on screen.
const EARLY_EXIT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq)]
struct Metrics {
    font_size: f32,
    /// The display's: cells are whole device pixels, which differ between monitors.
    scale: f32,
    cell_w: Pixels,
    cell_h: Pixels,
}

/// What a terminal tells its window.
#[derive(Clone, Debug)]
pub enum TerminalEvent {
    /// The program exited: close this pane.
    Exited,
    /// Something in [`PaneInfo`] changed.
    Info,
    Bell,
    AgentDone,
    CommandDone {
        command: String,
        exit: Option<i32>,
        elapsed_ms: u64,
    },
    /// Input to repeat in the other panes of the tab.
    Input(Input),
    /// Pasting this would run it line by line.
    ConfirmPaste(String),
    Menu {
        position: Point<Pixels>,
        link: Option<String>,
    },
    Toast(&'static str, SharedString),
}

impl gpui::EventEmitter<TerminalEvent> for TerminalView {}

pub struct TerminalView {
    term: Term,
    pty: Pty,
    writer: mpsc::Sender<Vec<u8>>,
    launch: Launch,
    shell: ShellKind,
    started: Instant,
    /// The program ended with an error right away; waiting for a key to close.
    failed: bool,

    focus: FocusHandle,
    focused: bool,
    config: Arc<Config>,
    font: Font,
    font_size: f32,
    metrics: Option<Metrics>,
    /// The cell grid's area in window coordinates (from the last prepaint).
    grid_bounds: Bounds<Pixels>,
    /// Don't resize the grid while the pane is changing size step by step.
    hold: Cell<bool>,

    info: PaneInfo,
    process: Option<Process>,
    git: Option<GitInfo>,
    /// Directory according to the system, for shells that don't report it.
    probed_cwd: Option<String>,
    /// The last directory on this machine: where the shell is once an ssh has ended.
    local_cwd: Option<String>,
    /// Where the last prompt was, so that a visit counts once.
    visited: Option<String>,
    /// Title set by the running program (not by the shell).
    program_title: Option<String>,
    shell_title: String,
    probe: Option<Task<()>>,
    probe_again: bool,

    search: Option<find::Search>,
    hints: Option<hints::Hints>,
    selection: Option<Selection>,
    mouse: mouse::Mouse,
    marked_text: Option<String>,
    broadcast: bool,
    /// Waiting for the first prompt: what the restored pane was running.
    resume: Option<String>,

    cursor_on: bool,
    blink_epoch: u64,
    blink_task: Option<Task<()>>,
    sync_task: Option<Task<()>>,
    images: crate::images::ImageCache,
}

/// A program running in a PTY, with the threads that talk to it.
pub struct Started {
    pty: Pty,
    launch: Launch,
    shell: ShellKind,
    /// Why this isn't the program that was asked for.
    problem: Option<String>,
    output: async_channel::Receiver<Vec<u8>>,
    writer: mpsc::Sender<Vec<u8>>,
}

/// Start the program for `launch` and its reader and writer threads.
pub fn start(mut launch: Launch, cx: &App) -> io::Result<Started> {
    let (pty, shell, problem) = start_program(&mut launch, &app::config(cx), cx)?;

    // Reader thread → bounded channel: if the UI falls behind, the PTY applies
    // backpressure to the program instead of us buffering unboundedly.
    let mut reader = pty.reader()?;
    let (tx, output) = async_channel::bounded::<Vec<u8>>(16);
    std::thread::Builder::new().name("pty-reader".into()).spawn(move || {
        let mut buf = vec![0u8; 256 * 1024];
        // `read_batch` drains everything already available: programs that write line by line
        // would otherwise wake the UI thread for every line.
        while let Ok((len, eof)) = reader.read_batch(&mut buf) {
            if (len > 0 && tx.send_blocking(buf[..len].to_vec()).is_err()) || eof {
                break;
            }
        }
    })?;

    // Writer thread: a big paste into a program that isn't reading must not block the UI.
    let mut w = pty.writer()?;
    let (writer, input) = mpsc::channel::<Vec<u8>>();
    std::thread::Builder::new().name("pty-writer".into()).spawn(move || {
        for chunk in input {
            if w.write_all(&chunk).is_err() {
                break;
            }
        }
    })?;
    Ok(Started { pty, launch, shell, problem, output, writer })
}

/// If the program can't be started, say why in the terminal and fall back to a shell that
/// always exists. Fails when not even that one starts (no processes, files or memory left).
fn start_program(launch: &mut Launch, config: &Config, cx: &App) -> io::Result<(Pty, ShellKind, Option<String>)> {
    let state = app::state(cx);
    let base = |program: &str, args: &[String]| {
        let cmd = args.iter().fold(Command::new(program), |c, a| c.arg(a.clone()));
        crate::PRIVATE_ENV.get().into_iter().flatten().fold(cmd, |c, var| c.env_remove(*var))
    };
    let mut kind = ShellKind::Other;
    let cmd = match launch.command.as_deref() {
        Some([program, args @ ..]) => {
            let cmd = base(program, args);
            match launch.cwd.as_ref().filter(|d| std::path::Path::new(d).is_dir()) {
                Some(dir) => cmd.cwd(dir),
                None => cmd,
            }
        }
        _ => {
            let profile = launch.profile.clone().unwrap_or_else(|| state.default_profile());
            kind = profile.kind;
            let (program, args, dir) = profiles::command_for(&profile, launch.cwd.as_deref());
            let scripts = state.integration.as_deref().filter(|_| config.shell_integration);
            let injected = scripts.and_then(|s| integration::inject(kind, &program, &args, s));
            let cmd = match injected {
                Some(i) => i.env.iter().fold(base(&program, &i.args), |c, (k, v)| c.env(k.clone(), v.clone())),
                None => base(&program, &args),
            };
            match dir {
                Some(d) => cmd.cwd(d),
                None => cmd,
            }
        }
    };
    let (cols, rows) = (80, 24);
    match Pty::spawn(&cmd, cols, rows) {
        Ok(p) => Ok((p, kind, None)),
        Err(e) => {
            let message = format!("accela: cannot start {}: {e}", cmd.program);
            eprintln!("{message}");
            launch.command = None;
            launch.profile = None;
            let fallback = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
            let pty = Pty::spawn(&base(fallback, &[]), cols, rows)?;
            Ok((pty, ShellKind::from_program(fallback), Some(message)))
        }
    }
}

fn terminal_font(config: &Config) -> Font {
    Font {
        features: if config.ligatures { FontFeatures::default() } else { no_ligatures() },
        fallbacks: Some(FontFallbacks::from_fonts(vec![
            crate::config::BUILTIN_FONT.to_string(),
            crate::config::BUILTIN_SYMBOLS.to_string(),
        ])),
        ..font(config.font_family.clone())
    }
}

fn no_ligatures() -> FontFeatures {
    FontFeatures(Arc::new(["calt", "liga", "clig"].map(|f| (f.to_string(), 0)).to_vec()))
}

impl TerminalView {
    pub fn new(started: Started, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = app::config(cx);
        let Started { pty, launch, shell, problem, output, writer } = started;

        cx.spawn_in(window, async move |this, cx| {
            let mut batch = Vec::with_capacity(64 * 1024);
            while let Ok(chunk) = output.recv().await {
                batch.clear();
                batch.extend_from_slice(&chunk);
                while batch.len() < MAX_BATCH {
                    match output.try_recv() {
                        Ok(more) => batch.extend_from_slice(&more),
                        Err(_) => break,
                    }
                }
                if this.update(cx, |view, cx| view.process_output(&batch, cx)).is_err() {
                    return;
                }
            }
            Self::on_exit(this, cx).await;
        })
        .detach();

        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |view, _, cx| {
            view.focused = true;
            view.term.focus_changed(true);
            view.flush_output();
            view.restart_blink(cx);
            cx.notify();
        })
        .detach();
        cx.on_blur(&focus, window, |view, _, cx| {
            view.focused = false;
            view.term.focus_changed(false);
            view.flush_output();
            view.blink_task = None;
            view.cursor_on = true;
            cx.notify();
        })
        .detach();
        cx.observe_global::<app::AppState>(Self::on_app_state).detach();
        cx.on_release(|view, cx| {
            for tex in view.images.retain(|_| false) {
                cx.drop_image(tex, None);
            }
        })
        .detach();

        let mut term = Term::with_scrollback(80, 24, config.scrollback);
        if let Some(p) = &problem {
            term.feed(format!("\x1b[31m{p}\x1b[0m\r\n").as_bytes());
        }
        let mut view = Self {
            term,
            pty,
            writer,
            launch,
            shell,
            started: Instant::now(),
            failed: false,
            focus,
            focused: false,
            font: terminal_font(&config),
            font_size: config.font_size,
            config,
            metrics: None,
            grid_bounds: Bounds::default(),
            hold: Cell::new(false),
            info: PaneInfo::default(),
            process: None,
            git: None,
            probed_cwd: None,
            local_cwd: None,
            visited: None,
            program_title: None,
            shell_title: String::new(),
            probe: None,
            probe_again: false,
            search: None,
            hints: None,
            selection: None,
            mouse: Default::default(),
            marked_text: None,
            broadcast: false,
            resume: None,
            cursor_on: true,
            blink_epoch: 0,
            blink_task: None,
            sync_task: None,
            images: Default::default(),
        };
        view.apply_config(cx);
        view.info = view.make_info();
        view.schedule_probe(cx);
        view
    }

    /// The program closed its terminal: find out how it ended.
    async fn on_exit(this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncWindowContext) {
        let mut code = None;
        // The exit status can arrive a moment after the output ends.
        for _ in 0..50 {
            match this.update(cx, |v, _| v.pty.try_wait()) {
                Ok(Ok(Some(c))) => {
                    code = Some(c);
                    break;
                }
                Ok(Ok(None)) => cx.background_executor().timer(Duration::from_millis(10)).await,
                Ok(Err(_)) => break,
                Err(_) => return,
            }
        }
        let _ = this.update(cx, |v, cx| match code {
            Some(c) if c != 0 && v.started.elapsed() < EARLY_EXIT => {
                v.failed = true;
                let note = format!("\r\n\x1b[0;2m[ended with code {c}; press Enter to close]\x1b[0m\x1b[?25l");
                v.term.feed(note.as_bytes());
                cx.notify();
            }
            _ => cx.emit(TerminalEvent::Exited),
        });
    }

    // ---- what the window asks ----

    pub fn info(&self) -> &PaneInfo {
        &self.info
    }

    /// How to open another terminal like this one, in the same place.
    pub fn launch_again(&self) -> Launch {
        Launch { command: None, profile: self.launch.profile.clone(), cwd: self.info.local_cwd() }
    }

    pub fn state(&self) -> PaneState {
        PaneState {
            cwd: self.info.local_cwd(),
            profile: self.launch.profile.as_ref().map(|p: &Profile| p.id.clone()),
            resume: self.resumable(),
        }
    }

    /// What would have to be typed to get back the program running here.
    fn resumable(&self) -> Option<String> {
        if !self.config.resume_programs || self.info.host.is_some() {
            return None;
        }
        // Closed again before the shell was ready: still to be done.
        let running = || crate::resume::command(self.term.running_command()?.command.as_deref()?);
        self.resume.clone().or_else(running)
    }

    /// Type `command` once the shell shows its prompt. Without shell integration it never
    /// does, and nothing is typed.
    pub fn resume_with(&mut self, command: &str) {
        if self.config.resume_programs {
            self.resume = crate::resume::command(command);
        }
    }

    /// Names of the programs that closing this pane would stop.
    pub fn running_programs(&self) -> Vec<String> {
        if self.failed {
            return Vec::new();
        }
        let list = accela_sys::process::running_children(self.pty.process_id(), self.pty.foreground_group());
        let describe = |p: &Process| if p.cmdline.is_empty() { p.name.clone() } else { p.cmdline.join(" ") };
        list.iter().map(|p| describe(p).chars().take(80).collect()).collect()
    }

    #[cfg(test)]
    pub fn screen_text(&self) -> Vec<String> {
        self.term.screen_text()
    }

    #[cfg(all(test, windows))]
    pub fn program(&self) -> Option<&str> {
        self.process.as_ref().map(|p| p.name.as_str())
    }

    #[cfg(test)]
    pub fn background(&self) -> accela_vt::Rgb {
        self.term.background()
    }

    pub fn hold_size(&self, hold: bool) {
        self.hold.set(hold);
    }

    pub fn set_broadcast(&mut self, on: bool) {
        self.broadcast = on;
    }

    // ---- configuration ----

    fn on_app_state(&mut self, cx: &mut Context<Self>) {
        self.apply_config(cx);
        cx.notify();
    }

    fn apply_config(&mut self, cx: &mut Context<Self>) {
        let config = app::config(cx);
        let scheme = app::state(cx).scheme.clone();
        if *self.term.theme() != scheme.term {
            self.term.set_theme(scheme.term.clone());
            self.flush_output();
        }
        if config.font_size != self.config.font_size {
            self.font_size = config.font_size;
        }
        self.font = terminal_font(&config);
        self.metrics = None;
        let shape = match config.cursor_shape {
            CursorSetting::Block => CursorShape::Block,
            CursorSetting::Bar => CursorShape::Bar,
            CursorSetting::Underline => CursorShape::Underline,
        };
        self.term.set_default_cursor(shape, config.cursor_blink);
        self.config = config;
        self.restart_blink(cx);
    }

    // ---- output ----

    fn write(&self, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        if !bytes.is_empty() {
            let _ = self.writer.send(bytes);
        }
    }

    fn flush_output(&mut self) {
        if self.term.has_output() {
            let out = self.term.take_output();
            self.write(out);
        }
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn process_output(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let was_sync = self.term.modes().synchronized;
        let blink_before = self.term.modes().cursor_blink;
        self.term.set_now_ms(self.now_ms());
        self.term.feed(bytes);
        self.flush_output();
        self.handle_events(cx);
        self.schedule_probe(cx);
        if let Some(s) = &mut self.search {
            s.stale = true;
        }
        if self.hints.is_some() {
            // What the labels point at has moved.
            self.hints = None;
        }
        if self.term.modes().cursor_blink != blink_before {
            self.restart_blink(cx);
        }
        if self.term.modes().synchronized {
            // Hold the frame until the update completes, but never longer than SYNC_TIMEOUT.
            if !was_sync || self.sync_task.is_none() {
                self.sync_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SYNC_TIMEOUT).await;
                    let _ = this.update(cx, |v, cx| {
                        v.sync_task = None;
                        cx.notify();
                    });
                }));
            }
            return;
        }
        self.sync_task = None;
        if self.term.take_dirty() {
            cx.notify();
        }
    }

    fn handle_events(&mut self, cx: &mut Context<Self>) {
        for ev in self.term.take_events() {
            self.on_term_event(ev, cx);
        }
        self.refresh_info(cx);
    }

    fn on_term_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        match ev {
            Event::Title(t) => self.set_title(t),
            Event::Clipboard { target: 'p', data } => app::write_primary(cx, data),
            Event::Clipboard { data, .. } => app::write_clipboard(cx, data),
            Event::Notify { title, body } => {
                let info = self.make_info();
                let event = match (info.icon, body.as_str()) {
                    ("agent-codex", "Agent turn complete") | ("agent-opencode", "Session done") => {
                        TerminalEvent::AgentDone
                    }
                    _ => TerminalEvent::Bell,
                };
                cx.emit(event);
                let title = if title.is_empty() { self.info.title.clone() } else { title };
                accela_sys::notify::notify(&title, &body);
            }
            Event::Bell => cx.emit(TerminalEvent::Bell),
            Event::Cwd(_) => {
                self.git = None;
                self.local_cwd = self.make_info().local_cwd().or(self.local_cwd.take());
            }
            Event::CommandStarted { .. } => self.program_title = None,
            Event::CommandFinished { id } => {
                self.program_title = None;
                let Some(b) = self.term.command(id) else { return };
                let command = b.command.clone().unwrap_or_default();
                let elapsed_ms = b.duration_ms().unwrap_or(0);
                cx.emit(TerminalEvent::CommandDone { command, exit: b.exit, elapsed_ms });
            }
            Event::Prompt => {
                if let Some(mut command) = self.resume.take() {
                    command.push('\r');
                    self.write(command.into_bytes());
                }
                // A folder counts when somebody works in it, not whenever output names it.
                let dir = self.make_info().local_cwd();
                if dir.is_some() && dir != self.visited {
                    self.visited = dir.clone();
                    cx.defer(move |cx| app::visit_dir(cx, dir));
                }
            }
            Event::Progress(_) => {}
        }
    }

    // ---- cursor blink ----

    /// The blink timer only runs while it's visible work: focused and requested.
    fn should_blink(&self) -> bool {
        self.config.cursor_blink && self.term.modes().cursor_blink && self.focused && !self.failed
    }

    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_on = true;
        self.blink_epoch += 1;
        if !self.should_blink() {
            self.blink_task = None;
            return;
        }
        let epoch = self.blink_epoch;
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let alive = this.update(cx, |v, cx| {
                    if v.blink_epoch != epoch {
                        return false;
                    }
                    v.cursor_on = !v.cursor_on;
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        }));
    }

    // ---- geometry ----

    fn metrics(&mut self, window: &mut Window) -> Metrics {
        if let Some(m) = self.metrics
            && m.font_size == self.font_size
            && m.scale == window.scale_factor()
        {
            return m;
        }
        let ts = window.text_system();
        let font_id = ts.resolve_font(&self.font);
        let size_px = px(self.font_size);
        let cell_w = ts.advance(font_id, size_px, 'm').map(|s| s.width).unwrap_or(px(self.font_size * 0.6));
        // Whole device pixels: otherwise columns land between pixels and text looks uneven.
        let scale = window.scale_factor();
        let cell_w = px((f32::from(cell_w) * scale).round().max(1.0) / scale);
        let cell_h = px((self.font_size * self.config.line_height * scale).round().max(1.0) / scale);
        let m = Metrics { font_size: self.font_size, scale, cell_w, cell_h };
        self.metrics = Some(m);
        m
    }

    /// Size the grid to `bounds` (the pane's content area).
    fn fit(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Metrics {
        let m = self.metrics(window);
        self.grid_bounds = bounds;
        if self.hold.get() {
            return m;
        }
        let cols = (f32::from(bounds.size.width) / f32::from(m.cell_w)).floor().clamp(2.0, 4096.0) as usize;
        let rows = (f32::from(bounds.size.height) / f32::from(m.cell_h)).floor().clamp(1.0, 4096.0) as usize;
        let (cw, ch) = (f32::from(m.cell_w).round() as u16, f32::from(m.cell_h).round() as u16);
        self.term.set_cell_size(cw, ch);
        if cols != self.term.cols() || rows != self.term.rows() {
            // These shells draw the line again when told of a new size; ConPTY repaints.
            if cfg!(unix)
                && cols != self.term.cols()
                && matches!(self.shell, ShellKind::Bash | ShellKind::Zsh | ShellKind::Fish)
            {
                self.term.erase_edited_line();
            }
            self.term.resize(cols, rows);
            self.selection = None;
            self.hints = None;
            if let Some(s) = &mut self.search {
                s.stale = true;
            }
            let (cols, rows) = (cols as u16, rows as u16);
            let _ = self.pty.resize(cols, rows, cw.saturating_mul(cols), ch.saturating_mul(rows));
        }
        m
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_terminal(window, cx)
    }
}
