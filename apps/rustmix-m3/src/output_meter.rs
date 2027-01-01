//! Lock-free background WASAPI peak meter & **Windows Master endpoint volume** sync.
//!
//! - Reads `[Master, Game, Chat, Media, Aux, Mic]` peak levels via `IAudioMeterInformation`.
//! - **Bidirectionally syncs `Master`** with the real Windows default output endpoint
//!   volume & mute state (`IAudioEndpointVolume`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const NO_PENDING_VOL: u32 = u32::MAX;
const NO_PENDING_MUTE: u8 = 2;

/// Shared lock-free meter + Windows Master volume bridge.
pub struct OutputMeterHandle {
    stop: Arc<AtomicBool>,
    peaks: Arc<[AtomicU32; 6]>,
    win_master_vol: Arc<AtomicU32>,
    win_master_muted: Arc<AtomicBool>,
    win_master_valid: Arc<AtomicBool>,
    pending_set_vol: Arc<AtomicU32>,
    pending_set_mute: Arc<std::sync::atomic::AtomicU8>,
    join: Option<JoinHandle<()>>,
}

impl OutputMeterHandle {
    pub fn spawn() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let peaks = Arc::new(std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())));
        let win_master_vol = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let win_master_muted = Arc::new(AtomicBool::new(false));
        let win_master_valid = Arc::new(AtomicBool::new(false));
        let pending_set_vol = Arc::new(AtomicU32::new(NO_PENDING_VOL));
        let pending_set_mute = Arc::new(std::sync::atomic::AtomicU8::new(NO_PENDING_MUTE));

        let stop_bg = Arc::clone(&stop);
        let peaks_bg = Arc::clone(&peaks);
        let vol_bg = Arc::clone(&win_master_vol);
        let mute_bg = Arc::clone(&win_master_muted);
        let valid_bg = Arc::clone(&win_master_valid);
        let pvol_bg = Arc::clone(&pending_set_vol);
        let pmute_bg = Arc::clone(&pending_set_mute);

        let join = thread::Builder::new()
            .name("rustmix-m3-output-meter".to_string())
            .spawn(move || {
                run_meter_loop(
                    &stop_bg, &peaks_bg, &vol_bg, &mute_bg, &valid_bg, &pvol_bg, &pmute_bg,
                );
            })
            .ok();

        Self {
            stop,
            peaks,
            win_master_vol,
            win_master_muted,
            win_master_valid,
            pending_set_vol,
            pending_set_mute,
            join,
        }
    }

    pub fn read_peaks(&self) -> [f32; 6] {
        std::array::from_fn(|i| f32::from_bits(self.peaks[i].load(Ordering::Relaxed)))
    }

    /// Current real Windows default output master volume (`0.0..=1.0`) and mute state.
    pub fn read_windows_master(&self) -> Option<(f32, bool)> {
        if !self.win_master_valid.load(Ordering::Relaxed) {
            return None;
        }
        Some((
            f32::from_bits(self.win_master_vol.load(Ordering::Relaxed)).clamp(0.0, 1.0),
            self.win_master_muted.load(Ordering::Relaxed),
        ))
    }

    /// Queue a Windows master volume update (`0.0..=1.0`) from the UI thread.
    pub fn set_windows_master_volume(&self, scalar: f32) {
        let clamped = scalar.clamp(0.0, 1.0);
        self.pending_set_vol
            .store(clamped.to_bits(), Ordering::Relaxed);
        self.win_master_vol
            .store(clamped.to_bits(), Ordering::Relaxed);
    }

    /// Queue a Windows master mute update from the UI thread.
    pub fn set_windows_master_muted(&self, muted: bool) {
        self.pending_set_mute
            .store(u8::from(muted), Ordering::Relaxed);
        self.win_master_muted.store(muted, Ordering::Relaxed);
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
fn run_meter_loop(
    stop: &AtomicBool,
    peaks: &Arc<[AtomicU32; 6]>,
    win_master_vol: &Arc<AtomicU32>,
    win_master_muted: &Arc<AtomicBool>,
    win_master_valid: &Arc<AtomicBool>,
    pending_set_vol: &Arc<AtomicU32>,
    pending_set_mute: &Arc<std::sync::atomic::AtomicU8>,
) {
    use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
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

    let activate_render = || unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .map_or((None, None), |dev| {
                (
                    dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                        .ok(),
                    dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok(),
                )
            })
    };

    let (mut cached_render, mut cached_ep_vol) = activate_render();
    let mut cached_capture = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .ok()
            .and_then(|dev| {
                dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                    .ok()
            })
    };

    let mut tick: u32 = 0;

    while !stop.load(Ordering::Relaxed) {
        tick = tick.wrapping_add(1);
        if tick.is_multiple_of(90) {
            let (rm, ev) = activate_render();
            cached_render = rm;
            cached_ep_vol = ev;
            if let Ok(dev) = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) } {
                cached_capture = unsafe {
                    dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                        .ok()
                };
            }
        }

        // Apply any queued UI changes to the real Windows master volume/mute.
        let pvol = pending_set_vol.swap(NO_PENDING_VOL, Ordering::Relaxed);
        if pvol != NO_PENDING_VOL
            && let Some(ev) = &cached_ep_vol
        {
            let scalar = f32::from_bits(pvol).clamp(0.0, 1.0);
            let _ = unsafe { ev.SetMasterVolumeLevelScalar(scalar, std::ptr::null()) };
        }
        let pmute = pending_set_mute.swap(NO_PENDING_MUTE, Ordering::Relaxed);
        if pmute != NO_PENDING_MUTE
            && let Some(ev) = &cached_ep_vol
        {
            let _ = unsafe { ev.SetMute(pmute != 0, std::ptr::null()) };
        }

        // Poll external Windows master volume changes (keyboard / Windows mixer) every ~100ms.
        if tick.is_multiple_of(3)
            && let Some(ev) = &cached_ep_vol
            && pvol == NO_PENDING_VOL
            && pmute == NO_PENDING_MUTE
        {
            if let Ok(scalar) = unsafe { ev.GetMasterVolumeLevelScalar() } {
                win_master_vol.store(scalar.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
                win_master_valid.store(true, Ordering::Relaxed);
            }
            if let Ok(muted) = unsafe { ev.GetMute() } {
                win_master_muted.store(muted.as_bool(), Ordering::Relaxed);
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

        for i in 0..5 {
            peaks[i].store(r_peak.to_bits(), Ordering::Relaxed);
        }
        peaks[5].store(c_peak.to_bits(), Ordering::Relaxed);

        thread::sleep(Duration::from_millis(33));
    }
}

#[cfg(not(target_os = "windows"))]
fn run_meter_loop(
    _stop: &AtomicBool,
    _peaks: &Arc<[AtomicU32; 6]>,
    _win_master_vol: &Arc<AtomicU32>,
    _win_master_muted: &Arc<AtomicBool>,
    _win_master_valid: &Arc<AtomicBool>,
    _pending_set_vol: &Arc<AtomicU32>,
    _pending_set_mute: &Arc<std::sync::atomic::AtomicU8>,
) {
}
