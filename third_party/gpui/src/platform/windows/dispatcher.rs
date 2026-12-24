use std::{
    ffi::c_void,
    ptr::NonNull,
    thread::{ThreadId, current},
    time::Duration,
};

use async_task::Runnable;
use flume::Sender;
use util::ResultExt;
use windows::{
    Win32::{
        Foundation::{FILETIME, LPARAM, WPARAM},
        System::Threading::{
            CloseThreadpoolTimer, CreateThreadpoolTimer, PTP_CALLBACK_INSTANCE, PTP_TIMER,
            SetThreadpoolTimer, TrySubmitThreadpoolCallback,
        },
        UI::WindowsAndMessaging::PostMessageW,
    },
};

use crate::{
    HWND, PlatformDispatcher, SafeHwnd, TaskLabel, WM_GPUI_TASK_DISPATCHED_ON_MAIN_THREAD,
};

pub(crate) struct WindowsDispatcher {
    main_sender: Sender<Runnable>,
    main_thread_id: ThreadId,
    platform_window_handle: SafeHwnd,
    validation_number: usize,
}

impl WindowsDispatcher {
    pub(crate) fn new(
        main_sender: Sender<Runnable>,
        platform_window_handle: HWND,
        validation_number: usize,
    ) -> Self {
        let main_thread_id = current().id();
        let platform_window_handle = platform_window_handle.into();

        WindowsDispatcher {
            main_sender,
            main_thread_id,
            platform_window_handle,
            validation_number,
        }
    }

    // accela patch: the Win32 thread pool instead of the WinRT one, which is built on it. It
    // needs no COM activation, exists everywhere (Wine has no WinRT timers), and when it
    // fails the task still runs: dropping it would panic whoever awaits it.
    fn dispatch_on_threadpool(&self, runnable: Runnable) {
        let context = runnable.into_raw();
        let submitted = unsafe {
            TrySubmitThreadpoolCallback(Some(run_work), Some(context.as_ptr().cast()), None)
        };
        if let Err(error) = submitted {
            log::error!("thread pool: {error}");
            let runnable = unsafe { Runnable::<()>::from_raw(context) };
            std::thread::spawn(move || runnable.run());
        }
    }

    fn dispatch_on_threadpool_after(&self, runnable: Runnable, duration: Duration) {
        let context = runnable.into_raw();
        match unsafe {
            CreateThreadpoolTimer(Some(run_timer), Some(context.as_ptr().cast()), None)
        } {
            Ok(timer) => {
                // Negative means relative to now, in units of 100 ns.
                let due = -i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX);
                let due = FILETIME {
                    dwLowDateTime: due as u32,
                    dwHighDateTime: (due >> 32) as u32,
                };
                unsafe { SetThreadpoolTimer(timer, Some(&due), 0, None) };
            }
            Err(error) => {
                log::error!("thread pool timer: {error}");
                let runnable = unsafe { Runnable::<()>::from_raw(context) };
                std::thread::spawn(move || {
                    std::thread::sleep(duration);
                    runnable.run()
                });
            }
        }
    }
}

/// The context is a `Runnable` given up with `into_raw`, and each callback runs once.
unsafe extern "system" fn run_work(_: PTP_CALLBACK_INSTANCE, context: *mut c_void) {
    if let Some(context) = NonNull::new(context.cast()) {
        unsafe { Runnable::<()>::from_raw(context) }.run();
    }
}

unsafe extern "system" fn run_timer(_: PTP_CALLBACK_INSTANCE, context: *mut c_void, timer: PTP_TIMER) {
    // Frees the timer once this callback returns.
    unsafe { CloseThreadpoolTimer(timer) };
    if let Some(context) = NonNull::new(context.cast()) {
        unsafe { Runnable::<()>::from_raw(context) }.run();
    }
}

impl PlatformDispatcher for WindowsDispatcher {
    fn is_main_thread(&self) -> bool {
        current().id() == self.main_thread_id
    }

    fn dispatch(&self, runnable: Runnable, label: Option<TaskLabel>) {
        self.dispatch_on_threadpool(runnable);
        if let Some(label) = label {
            log::debug!("TaskLabel: {label:?}");
        }
    }

    fn dispatch_on_main_thread(&self, runnable: Runnable) {
        match self.main_sender.send(runnable) {
            Ok(_) => unsafe {
                PostMessageW(
                    Some(self.platform_window_handle.as_raw()),
                    WM_GPUI_TASK_DISPATCHED_ON_MAIN_THREAD,
                    WPARAM(self.validation_number),
                    LPARAM(0),
                )
                .log_err();
            },
            Err(runnable) => {
                // NOTE: Runnable may wrap a Future that is !Send.
                //
                // This is usually safe because we only poll it on the main thread.
                // However if the send fails, we know that:
                // 1. main_receiver has been dropped (which implies the app is shutting down)
                // 2. we are on a background thread.
                // It is not safe to drop something !Send on the wrong thread, and
                // the app will exit soon anyway, so we must forget the runnable.
                std::mem::forget(runnable);
            }
        }
    }

    fn dispatch_after(&self, duration: Duration, runnable: Runnable) {
        self.dispatch_on_threadpool_after(runnable, duration);
    }
}
