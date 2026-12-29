//! The icon in the notification area: a click brings accela back, a right click offers a menu.
//!
//! It lives in a hidden window of the thread that creates it, which has to run a message loop
//! (the GUI's does). `on_event` is called from inside that loop, so it should only pass the
//! event on.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetSystemMetrics, GetWindowLongPtrW, HICON, IDI_APPLICATION, IMAGE_ICON, LoadIconW, LoadImageW,
    MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON,
    SetForegroundWindow, SetWindowLongPtrW, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP,
    WM_CONTEXTMENU, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
};

/// The class of the hidden window.
pub const CLASS: &str = "accela-tray";
/// What the shell sends that window about the icon.
pub const CALLBACK: u32 = WM_APP + 1;
/// Our one icon.
const ICON_ID: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A click on the icon.
    Open,
    /// The id of the menu entry that was picked.
    Chosen(u32),
}

/// An entry of the menu; `id` 0 is a separator.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: u32,
    pub label: String,
}

struct State {
    items: RefCell<Vec<Item>>,
    on_event: Box<dyn Fn(Event)>,
    icon: HICON,
    tip: String,
    /// Sent when Explorer restarts and every icon is gone.
    taskbar_created: u32,
}

pub struct Tray {
    window: HWND,
    state: Rc<State>,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    // SAFETY: a plain structure for which all zeros is a valid value.
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = window;
    data.uID = ICON_ID;
    data
}

fn add(window: HWND, state: &State) {
    let mut data = data(window);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = CALLBACK;
    data.hIcon = state.icon;
    let tip = wide(&state.tip);
    let len = tip.len().min(data.szTip.len() - 1);
    data.szTip[..len].copy_from_slice(&tip[..len]);
    // Fails without a shell to show it: `TaskbarCreated` brings it when there is one.
    // SAFETY: `data` is complete and lives through the call.
    unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
}

/// The icon embedded in the program, at the size of the notification area.
fn icon() -> HICON {
    // SAFETY: resource 1 of this module, or a system icon; neither needs to be freed by us.
    unsafe {
        let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let own = LoadImageW(GetModuleHandleW(std::ptr::null()), std::ptr::without_provenance(1), IMAGE_ICON, w, h, 0);
        if own.is_null() { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) } else { own }
    }
}

impl Tray {
    pub fn new(tip: &str, items: Vec<Item>, on_event: impl Fn(Event) + 'static) -> io::Result<Self> {
        let class = wide(CLASS);
        // SAFETY: the strings outlive the calls, and the state outlives the window (see Drop).
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(window_proc);
            wc.hInstance = instance;
            wc.lpszClassName = class.as_ptr();
            // Fails from the second time on, which is fine.
            RegisterClassW(&wc);
            // Not a message-only window: those miss the `TaskbarCreated` broadcast.
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            let state = Rc::new(State {
                items: RefCell::new(items),
                on_event: Box::new(on_event),
                icon: icon(),
                tip: tip.to_string(),
                taskbar_created: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            });
            SetWindowLongPtrW(window, GWLP_USERDATA, Rc::into_raw(state.clone()) as isize);
            add(window, &state);
            Ok(Self { window, state })
        }
    }

    pub fn set_items(&self, items: Vec<Item>) {
        *self.state.items.borrow_mut() = items;
    }

    #[cfg(test)]
    fn window(&self) -> HWND {
        self.window
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: our window; the pointer in it is the one `new` leaked, taken back once.
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data(self.window));
            let state = SetWindowLongPtrW(self.window, GWLP_USERDATA, 0) as *const State;
            DestroyWindow(self.window);
            if !state.is_null() {
                drop(Rc::from_raw(state));
            }
        }
    }
}

/// Show the menu at the pointer and wait for the choice.
fn menu(window: HWND, state: &State) {
    let items = state.items.borrow().clone();
    // SAFETY: the menu is ours until destroyed below; the labels are copied by AppendMenuW.
    let chosen = unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        for item in &items {
            if item.id == 0 {
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            } else {
                AppendMenuW(menu, MF_STRING, item.id as usize, wide(&item.label).as_ptr());
            }
        }
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        // Without the foreground, a click elsewhere would not close the menu.
        SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, 0, window, std::ptr::null());
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
        chosen
    };
    if chosen > 0 {
        (state.on_event)(Event::Chosen(chosen as u32));
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the pointer is null or the `Rc` that `new` leaked. A count of our own keeps the
    // state alive if the icon is dropped while the menu is open.
    let state = unsafe {
        let ptr = GetWindowLongPtrW(window, GWLP_USERDATA) as *const State;
        (!ptr.is_null()).then(|| {
            Rc::increment_strong_count(ptr);
            Rc::from_raw(ptr)
        })
    };
    if let Some(state) = state {
        if message == CALLBACK {
            match lparam as u32 {
                WM_LBUTTONUP => (state.on_event)(Event::Open),
                WM_RBUTTONUP | WM_CONTEXTMENU => menu(window, &state),
                _ => {}
            }
            return 0;
        }
        if message == state.taskbar_created {
            add(window, &state);
        }
    }
    // SAFETY: the arguments are the ones we were given.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};

    #[test]
    fn a_click_is_reported() {
        let clicks = Rc::new(Cell::new(0));
        let seen = clicks.clone();
        let tray = Tray::new("accela test", Vec::new(), move |e| {
            assert_eq!(e, Event::Open);
            seen.set(seen.get() + 1);
        })
        .unwrap();
        // What the shell posts for a left click.
        // SAFETY: our own window and thread.
        unsafe {
            PostMessageW(tray.window(), CALLBACK, ICON_ID as usize, WM_LBUTTONUP as isize);
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, tray.window(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
        }
        assert_eq!(clicks.get(), 1);
    }
}
