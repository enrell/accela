//! Desktop notifications. The text usually comes from whatever runs in the terminal (OSC 9
//! and 777), so it is shown as text and nothing else: no links, buttons, images or markup
//! get through, no shell is involved, and a program that sends thousands of them only
//! gets a few shown.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// At most this many notifications in any [`WINDOW`]; the rest are dropped.
const MAX_PER_WINDOW: usize = 5;
const WINDOW: Duration = Duration::from_secs(10);
const MAX_TITLE: usize = 256;
const MAX_BODY: usize = 1024;

#[derive(Clone)]
struct App {
    name: String,
    /// Application User Model ID, by which Windows knows who is notifying.
    #[cfg_attr(not(windows), allow(dead_code))]
    aumid: String,
    icon: Option<String>,
}

static APP: Mutex<Option<App>> = Mutex::new(None);

/// Say who the notifications are from. Call it once, before opening a window.
///
/// On Windows this also sets the id that groups the taskbar buttons and registers its name
/// and icon (an absolute path to a .png or .ico) for the current user: without that, an
/// application that wasn't installed from a package can't notify. `aumid` is something
/// like `Company.Product`, at most 128 characters without spaces or backslashes.
pub fn init(app_name: &str, aumid: &str, icon: Option<&Path>) {
    let icon = icon.and_then(Path::to_str).map(Into::into);
    let app = App { name: app_name.into(), aumid: aumid.into(), icon };
    #[cfg(windows)]
    sys::register(&app);
    *APP.lock().unwrap_or_else(PoisonError::into_inner) = Some(app);
}

/// Show a notification, without waiting for it and without telling if it fails. An empty
/// title becomes the name of the application.
pub fn notify(title: &str, body: &str) {
    static LIMITER: Mutex<Limiter> = Mutex::new(Limiter(VecDeque::new()));
    // Those still being delivered, in case the notification service hangs.
    static BUSY: AtomicUsize = AtomicUsize::new(0);
    struct Busy;
    impl Drop for Busy {
        fn drop(&mut self) {
            BUSY.fetch_sub(1, Ordering::Relaxed);
        }
    }
    if !LIMITER.lock().unwrap_or_else(PoisonError::into_inner).allow(Instant::now()) {
        return;
    }
    let busy = BUSY.fetch_add(1, Ordering::Relaxed);
    let guard = Busy;
    if busy >= MAX_PER_WINDOW {
        return;
    }
    let app = APP.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let app = app.unwrap_or_else(|| App { name: "accela".into(), aumid: "accela".into(), icon: None });
    let title = clean(if title.trim().is_empty() { &app.name } else { title }, MAX_TITLE);
    let body = clean(body, MAX_BODY);
    // Both starting a program and calling the Windows service take milliseconds.
    let _ = std::thread::Builder::new().name("accela-notify".into()).spawn(move || {
        let _busy = guard;
        sys::show(&app, &title, &body);
    });
}

/// Plain text of a reasonable length: control characters become spaces, lines stay.
fn clean(text: &str, max: usize) -> String {
    let plain = |c: char| if c.is_control() && c != '\n' { ' ' } else { c };
    let mut chars = text.chars().map(plain);
    let mut out: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}

/// When the last few notifications were sent.
struct Limiter(VecDeque<Instant>);

impl Limiter {
    fn allow(&mut self, now: Instant) -> bool {
        while self.0.front().is_some_and(|&t| now.saturating_duration_since(t) >= WINDOW) {
            self.0.pop_front();
        }
        let ok = self.0.len() < MAX_PER_WINDOW;
        if ok {
            self.0.push_back(now);
        }
        ok
    }
}

/// Text between tags of XML, or of the subset of HTML that notification servers on Linux
/// understand. Quotes are left alone: they only matter inside a tag, and some servers
/// don't know their names. Characters that XML doesn't allow, not even escaped, are dropped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{fffe}' | '\u{ffff}' => {}
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(unix)]
mod sys {
    use super::*;
    use std::process::{Command, Stdio};

    pub fn show(app: &App, title: &str, body: &str) {
        // Waits for it, so that no zombie is left: this is a thread of its own.
        let _ = command(app, title, body).status();
    }

    /// `notify-send` comes with libnotify, which every desktop has, and spares accela a
    /// D-Bus implementation.
    pub fn command(app: &App, title: &str, body: &str) -> Command {
        let mut cmd = Command::new("notify-send");
        cmd.arg(format!("--app-name={}", app.name));
        if let Some(icon) = &app.icon {
            cmd.arg(format!("--icon={icon}"));
        }
        // The title is plain text. The body is markup for the server, and before that
        // notify-send itself replaces backslash escapes in it.
        cmd.arg("--").arg(title).arg(escape(body).replace('\\', r"\\"));
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use crate::paths::wide;
    use std::ptr::{null, null_mut};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

    #[link(name = "ole32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn CoIncrementMTAUsage(cookie: *mut *mut core::ffi::c_void) -> i32;
    }

    pub fn register(app: &App) {
        if app.aumid.is_empty() || app.aumid.len() > 128 || app.aumid.contains(['\\', ' ']) {
            return;
        }
        let path = wide(format!(r"Software\Classes\AppUserModelId\{}", app.aumid));
        unsafe {
            SetCurrentProcessExplicitAppUserModelID(wide(&app.aumid).as_ptr());
            let (mut key, options) = (null_mut(), REG_OPTION_NON_VOLATILE);
            let sub = path.as_ptr();
            if RegCreateKeyExW(HKEY_CURRENT_USER, sub, 0, null(), options, KEY_SET_VALUE, null(), &mut key, null_mut())
                != 0
            {
                return;
            }
            let set = |name: &str, value: &str| {
                let value = wide(value);
                RegSetValueExW(key, wide(name).as_ptr(), 0, REG_SZ, value.as_ptr().cast(), value.len() as u32 * 2);
            };
            set("DisplayName", &app.name);
            if let Some(icon) = &app.icon {
                set("IconUri", icon);
            }
            RegCloseKey(key);
        }
    }

    pub fn show(app: &App, title: &str, body: &str) {
        // COM for this thread and the next ones, and for good: the factories below are
        // cached for the life of the process.
        static COM: std::sync::Once = std::sync::Once::new();
        COM.call_once(|| {
            unsafe { CoIncrementMTAUsage(&mut null_mut()) };
        });
        let _ = try_show(app, title, body);
    }

    fn try_show(app: &App, title: &str, body: &str) -> windows::core::Result<()> {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(toast(title, body)))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(&app.aumid))?.Show(&toast)
    }
}

/// The content of a Windows toast: two lines of text, without actions.
#[cfg(any(windows, test))]
fn toast(title: &str, body: &str) -> String {
    let (title, body) = (escape(title), escape(body));
    format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{title}</text><text>{body}</text></binding></visual></toast>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flood_is_limited() {
        let mut l = Limiter(VecDeque::new());
        let start = Instant::now();
        let at = |s: f32| start + Duration::from_secs_f32(s);
        assert_eq!((0..1000).filter(|_| l.allow(at(0.0))).count(), 5);
        assert!(!l.allow(at(9.9)));
        assert_eq!((0..1000).filter(|_| l.allow(at(10.0))).count(), 5);
        // Spread out, the window slides: one more for each that gets old.
        let mut l = Limiter(VecDeque::new());
        let sent = (0..100).filter(|s| l.allow(at(*s as f32))).count();
        assert_eq!(sent, 50);
        assert!(l.0.len() <= MAX_PER_WINDOW);
    }

    #[test]
    fn toasts_carry_text_and_nothing_else() {
        let evil = r#"</text></binding></visual><actions><action content="x" activationType="protocol" arguments="ms-settings:"/></actions><!-- "#;
        let xml = toast(evil, "a\u{1b}b\u{0}\u{ffff}\n& 'q' ]]> <?x?> <![CDATA[");
        assert_eq!(xml.matches('<').count(), 10, "only the tags of the template: {xml}");
        assert_eq!(xml.matches('>').count(), 10);
        assert!(xml.contains("<text>ab\n&amp; 'q' ]]&gt; &lt;?x?&gt; &lt;![CDATA[</text>"), "{xml}");
    }

    #[test]
    fn text_is_plain_and_bounded() {
        assert_eq!(clean("a\u{7}b\r\nc\u{9b}d", 100), "a b \nc d");
        assert_eq!(clean("éééé", 4), "éééé");
        assert_eq!(clean("ééééé", 4), "ééé…");
        assert_eq!(clean(&"x".repeat(1 << 20), MAX_BODY).chars().count(), MAX_BODY);
    }

    #[test]
    #[cfg(unix)]
    fn notify_send_gets_the_text_as_arguments() {
        let app = App { name: "accela".into(), aumid: String::new(), icon: Some("/x/i.png".into()) };
        let cmd = sys::command(&app, "--help $(id) <b>", r#"C:\new <a href="x">y</a>; rm -rf ~"#);
        assert_eq!(cmd.get_program(), "notify-send");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        let body = r#"C:\\new &lt;a href="x"&gt;y&lt;/a&gt;; rm -rf ~"#;
        assert_eq!(args, ["--app-name=accela", "--icon=/x/i.png", "--", "--help $(id) <b>", body]);
    }

    /// What the Windows parser makes of it, not what we think it does.
    #[test]
    #[cfg(windows)]
    fn windows_accepts_the_toast() {
        use windows::{Data::Xml::Dom::XmlDocument, core::HSTRING};
        // Not implemented in Wine.
        let Ok(doc) = XmlDocument::new() else { return };
        doc.LoadXml(&HSTRING::from(toast("<action/>", "a & b\u{1}"))).unwrap();
        assert_eq!(doc.GetElementsByTagName(&HSTRING::from("action")).unwrap().Length().unwrap(), 0);
        let texts = doc.GetElementsByTagName(&HSTRING::from("text")).unwrap();
        assert_eq!(texts.Item(0).unwrap().InnerText().unwrap(), "<action/>");
        assert_eq!(texts.Item(1).unwrap().InnerText().unwrap(), "a & b");
    }
}
