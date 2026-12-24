use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use smallvec::SmallVec;
use util::ResultExt;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0},
        Graphics::{
            Direct3D11::{ID3D11Device, ID3D11Device4},
            Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo},
        },
        System::{
            Performance::QueryPerformanceFrequency,
            Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
        },
    },
    core::Interface,
};

use crate::SafeHwnd;

static QPC_TICKS_PER_SECOND: LazyLock<u64> = LazyLock::new(|| {
    let mut frequency = 0;
    // On systems that run Windows XP or later, the function will always succeed and
    // will thus never return zero.
    unsafe { QueryPerformanceFrequency(&mut frequency).unwrap() };
    frequency as u64
});

const VSYNC_INTERVAL_THRESHOLD: Duration = Duration::from_millis(1);
const DEFAULT_VSYNC_INTERVAL: Duration = Duration::from_micros(16_666); // ~60Hz

pub(crate) struct VSyncProvider {
    interval: Duration,
    f: Box<dyn Fn() -> bool>,
}

impl VSyncProvider {
    pub(crate) fn new() -> Self {
        let interval = get_dwm_interval()
            .context("Failed to get DWM interval")
            .log_err()
            .unwrap_or(DEFAULT_VSYNC_INTERVAL);
        let f = Box::new(|| unsafe { DwmFlush().is_ok() });
        Self { interval, f }
    }

    /// Blocks until the next vblank. `last_frame` is when the previous frame was started.
    pub(crate) fn wait_for_vsync(&self, last_frame: Instant) {
        let vsync_start = Instant::now();
        let wait_succeeded = (self.f)();
        let elapsed = vsync_start.elapsed();
        // DwmFlush and DCompositionWaitForCompositorClock returns very early
        // instead of waiting until vblank when the monitor goes to sleep or is
        // unplugged (nothing to present due to desktop occlusion). We use 1ms as
        // a threshold for the duration of the wait functions and fallback to
        // Sleep() if it returns before that.
        //
        // accela patch: requests now arrive at any moment, so a short wait may just mean that
        // the vblank was near. It is only suspicious when the last frame is recent too.
        let since_last_frame = last_frame.elapsed();
        if (!wait_succeeded || elapsed < VSYNC_INTERVAL_THRESHOLD)
            && since_last_frame < self.interval / 2
        {
            log::trace!("VSyncProvider::wait_for_vsync() took less time than expected");
            std::thread::sleep(self.interval - since_last_frame);
        }
    }

    pub(crate) fn interval(&self) -> Duration {
        self.interval
    }
}

/// accela patch: windows ask for frames. Upstream invalidated every window on every vblank for
/// as long as the app ran, about 60 wakeups per second (twice: the vsync and the main thread)
/// with nothing to draw. Now the vsync thread sleeps in [`FramePacer::wait`] until a window
/// becomes dirty and goes back to it when nobody asks for another frame.
pub(crate) struct FramePacer {
    /// Auto-reset; signalled when `requests` stops being empty and when the app quits.
    wake: Event,
    /// Auto-reset; signalled by Direct3D when the device is removed, so that a lost GPU is noticed
    /// while idle as well.
    device_removed: Event,
    requests: Mutex<FrameRequests>,
}

#[derive(Default)]
struct FrameRequests {
    windows: SmallVec<[SafeHwnd; 4]>,
    stopped: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PacerSignal {
    FrameRequested,
    DeviceRemoved,
    Stopped,
}

impl FramePacer {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self {
            wake: Event::new()?,
            device_removed: Event::new()?,
            requests: Default::default(),
        })
    }

    /// Asks for one frame. Requests made before the frame is delivered are merged into it; one
    /// made while the window draws asks for the frame after.
    pub(crate) fn request(&self, window: HWND) {
        let mut requests = self.requests.lock();
        if requests.windows.iter().any(|w| w.as_raw() == window) {
            return;
        }
        let was_empty = requests.windows.is_empty();
        requests.windows.push(window.into());
        drop(requests);
        if was_empty {
            self.wake.set();
        }
    }

    pub(crate) fn take_requests(&self) -> SmallVec<[SafeHwnd; 4]> {
        std::mem::take(&mut self.requests.lock().windows)
    }

    pub(crate) fn stop(&self) {
        self.requests.lock().stopped = true;
        self.wake.set();
    }

    /// Blocks until there is something to do. No timeout: this is what makes idle cost nothing.
    pub(crate) fn wait(&self) -> PacerSignal {
        let events = [self.device_removed.0, self.wake.0];
        let signalled = unsafe { WaitForMultipleObjects(&events, false, INFINITE) };
        if self.requests.lock().stopped {
            PacerSignal::Stopped
        } else if signalled == WAIT_OBJECT_0 {
            PacerSignal::DeviceRemoved
        } else {
            PacerSignal::FrameRequested
        }
    }

    /// Best effort: without ID3D11Device4 (Windows 10 1703) a lost device is noticed on the next
    /// frame instead.
    pub(crate) fn watch_device(&self, device: &ID3D11Device) {
        if let Ok(device) = device.cast::<ID3D11Device4>() {
            unsafe { device.RegisterDeviceRemovedEvent(self.device_removed.0) }
                .context("RegisterDeviceRemovedEvent")
                .log_err();
        }
    }
}

struct Event(HANDLE);

// A kernel handle, usable from any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new() -> Result<Self> {
        Ok(Self(unsafe { CreateEventW(None, false, false, None) }?))
    }

    fn set(&self) {
        unsafe { SetEvent(self.0) }.log_err();
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) }.log_err();
    }
}

fn get_dwm_interval() -> Result<Duration> {
    let mut timing_info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing_info) }?;
    let interval = retrieve_duration(timing_info.qpcRefreshPeriod, *QPC_TICKS_PER_SECOND);
    // Check for interval values that are impossibly low. A 29 microsecond
    // interval was seen (from a qpcRefreshPeriod of 60).
    if interval < VSYNC_INTERVAL_THRESHOLD {
        Ok(retrieve_duration(
            timing_info.rateRefresh.uiDenominator as u64,
            timing_info.rateRefresh.uiNumerator as u64,
        ))
    } else {
        Ok(interval)
    }
}

#[inline]
fn retrieve_duration(counts: u64, ticks_per_second: u64) -> Duration {
    let ticks_per_microsecond = ticks_per_second / 1_000_000;
    Duration::from_micros(counts / ticks_per_microsecond)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn window(n: usize) -> HWND {
        HWND(n as _)
    }

    #[test]
    fn requests_are_merged_until_taken() {
        let pacer = FramePacer::new().unwrap();
        pacer.request(window(1));
        pacer.request(window(2));
        pacer.request(window(1));
        assert_eq!(pacer.wait(), PacerSignal::FrameRequested);
        let taken: Vec<_> = pacer.take_requests().iter().map(|w| w.as_raw()).collect();
        assert_eq!(taken, [window(1), window(2)]);
        assert!(pacer.take_requests().is_empty());

        // Asked for while the frame is being drawn: the thread has to come back for it.
        pacer.request(window(1));
        assert_eq!(pacer.wait(), PacerSignal::FrameRequested);
        assert_eq!(pacer.take_requests().len(), 1);
    }

    #[test]
    fn no_request_is_lost_between_threads() {
        const FRAMES: usize = 5_000;
        let pacer = Arc::new(FramePacer::new().unwrap());
        let (drawn_tx, drawn) = std::sync::mpsc::channel();
        let thread = std::thread::spawn({
            let pacer = pacer.clone();
            move || {
                loop {
                    match pacer.wait() {
                        PacerSignal::Stopped => return,
                        _ if pacer.take_requests().is_empty() => {}
                        _ => drawn_tx.send(()).unwrap(),
                    }
                }
            }
        });
        for frame in 0..FRAMES {
            pacer.request(window(1));
            drawn
                .recv_timeout(Duration::from_secs(20))
                .unwrap_or_else(|_| panic!("request {frame} never became a frame"));
        }
        pacer.stop();
        thread.join().unwrap();
    }

    #[test]
    fn a_vblank_that_is_near_does_not_cost_a_whole_interval() {
        let provider = VSyncProvider {
            interval: Duration::from_millis(200),
            f: Box::new(|| true),
        };
        // The last frame is an interval old: returning at once is just a near vblank.
        let old = Instant::now()
            .checked_sub(Duration::from_millis(200))
            .unwrap();
        let start = Instant::now();
        provider.wait_for_vsync(old);
        assert!(start.elapsed() < Duration::from_millis(100));

        // It is not, so the compositor isn't pacing us: sleep out the rest of the interval.
        let start = Instant::now();
        provider.wait_for_vsync(start);
        assert!(start.elapsed() >= Duration::from_millis(190));
    }
}
