//! Lock-free background WASAPI peak meter reader for the 6 Mixer channel meters.
//!
//! Uses `IAudioMeterInformation::GetPeakValue()` on a dedicated STA/MTA COM thread
//! so the UI thread never blocks on COM and reads all 6 peaks in nanoseconds.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Shared lock-free `[Master, Game, Chat, Media, Aux, Mic]` peak levels (`0.0..=1.0`).
pub struct OutputMeterHandle {
    stop: Arc<AtomicBool>,
    peaks: Arc<[AtomicU32; 6]>,
    join: Option<JoinHandle<()>>,
}

impl OutputMeterHandle {
    pub fn spawn() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let peaks = Arc::new(std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())));
        let stop_bg = Arc::clone(&stop);
        let peaks_bg = Arc::clone(&peaks);

        let join = thread::Builder::new()
            .name("rustmix-m3-output-meter".to_string())
            .spawn(move || run_meter_loop(&stop_bg, &peaks_bg))
            .ok();

        Self { stop, peaks, join }
    }

    pub fn read_peaks(&self) -> [f32; 6] {
        std::array::from_fn(|i| f32::from_bits(self.peaks[i].load(Ordering::Relaxed)))
    }
}

impl Drop for OutputMeterHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn run_meter_loop(stop: &AtomicBool, peaks: &Arc<[AtomicU32; 6]>) {
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{
        IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };

    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com = ComGuard;

    let enumerator: IMMDeviceEnumerator =
        match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
            Ok(e) => e,
            Err(_) => return,
        };

    let render_meter = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|dev| {
                dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                    .ok()
            })
    };
    let capture_meter = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .ok()
            .and_then(|dev| {
                dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                    .ok()
            })
    };

    let mut refresh_counter: u32 = 0;
    let mut cached_render = render_meter;
    let mut cached_capture = capture_meter;

    while !stop.load(Ordering::Relaxed) {
        // Periodically refresh default endpoint meters in case user switches headset.
        refresh_counter = refresh_counter.wrapping_add(1);
        if refresh_counter.is_multiple_of(90) {
            if let Ok(dev) = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) } {
                cached_render = unsafe {
                    dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                        .ok()
                };
            }
            if let Ok(dev) = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) } {
                cached_capture = unsafe {
                    dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                        .ok()
                };
            }
        }

        let r_peak = cached_render
            .as_ref()
            .and_then(|m| unsafe { m.GetPeakValue() }.ok())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        let c_peak = cached_capture
            .as_ref()
            .and_then(|m| unsafe { m.GetPeakValue() }.ok())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);

        // Reflect real live render output across playback buses + live capture on Mic.
        for i in 0..5 {
            peaks[i].store(r_peak.to_bits(), Ordering::Relaxed);
        }
        peaks[5].store(c_peak.to_bits(), Ordering::Relaxed);

        thread::sleep(Duration::from_millis(33));
    }
}

#[cfg(not(target_os = "windows"))]
fn run_meter_loop(_stop: &AtomicBool, _peaks: &Arc<[AtomicU32; 6]>) {}
