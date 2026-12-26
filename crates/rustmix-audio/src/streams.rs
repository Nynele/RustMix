use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, EDataFlow, ERole,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{GUID, HSTRING, PCWSTR};

use crate::wasapi::{ComGuard, pwstr_to_string_and_free};
use crate::{AudioError, PcmFormat, StreamStats, is_virtual_device_name};

/// `WAVE_FORMAT_IEEE_FLOAT` constant (`0x0003`).
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
/// Returns `true` for fatal WASAPI `HRESULT` values indicating the audio
/// endpoint or service was invalidated (e.g., Bluetooth reconnect or cold-boot
/// audio engine restart). Callers must exit the worker loop so the bridge can
/// detect disconnection and reopen the stream instead of emitting silence forever.
const fn is_fatal_audclnt_hresult(hresult: i32) -> bool {
    matches!(
        hresult.cast_unsigned(),
        0x8889_0001 // AUDCLNT_E_NOT_INITIALIZED
            | 0x8889_0004 // AUDCLNT_E_DEVICE_INVALIDATED
            | 0x8889_000F // AUDCLNT_E_ENDPOINT_CREATE_FAILED
            | 0x8889_0010 // AUDCLNT_E_SERVICE_NOT_RUNNING
            | 0x8889_0026 // AUDCLNT_E_RESOURCES_INVALIDATED
    )
}

const fn is_fatal_stream_error(err: &windows::core::Error) -> bool {
    is_fatal_audclnt_hresult(err.code().0)
}

/// Shared-mode buffer duration in 100-nanosecond units (20 ms, low-latency target).
const BUFFER_DURATION_100NS: i64 = 200_000;
/// Target jitter-buffer fill in milliseconds (keeps added latency well under 30 ms).
const TARGET_BUFFER_MS: f32 = 12.0;
/// Hard ceiling for queued render audio in milliseconds before gentle trimming.
const MAX_BUFFER_MS: f32 = 28.0;
/// Maximum drift-compensation playback rate adjustment (±0.5%).
const MAX_RATE_ADJUST: f64 = 0.005;
/// Smooth decay factor applied per sample during brief underruns to avoid clicks.
const UNDERRUN_DECAY: f32 = 0.995;
/// Bounded queue depth (in PCM chunks) for capture and render threads.
const STREAM_QUEUE_CHUNKS: usize = 64;
/// Sleep interval when polling shared-mode buffers (2 ms for <30 ms latency).
const POLL_INTERVAL: Duration = Duration::from_millis(2);
/// `PKEY_Device_FriendlyName` (`{a45c254e-df1c-4efd-8020-67d146a850e0}`, 14).
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c_254e_df1c_4efd_8020_67d1_46a8_50e0),
    pid: 14,
};

#[derive(Default)]
struct AtomicStats {
    frames: AtomicU64,
    peak_bits: AtomicU32,
    latency_bits: AtomicU32,
    underruns_or_drops: AtomicU64,
}

impl AtomicStats {
    fn record_chunk(&self, frames: u64, peak: f32, latency_ms: f32) {
        self.frames.fetch_add(frames, Ordering::Relaxed);
        self.peak_bits.store(peak.to_bits(), Ordering::Relaxed);
        self.latency_bits
            .store(latency_ms.to_bits(), Ordering::Relaxed);
    }

    fn record_drop(&self, count: u64) {
        self.underruns_or_drops.fetch_add(count, Ordering::Relaxed);
    }

    fn snapshot(&self) -> StreamStats {
        StreamStats {
            frames_processed: self.frames.load(Ordering::Relaxed),
            peak_level: f32::from_bits(self.peak_bits.load(Ordering::Relaxed)),
            underruns_or_drops: self.underruns_or_drops.load(Ordering::Relaxed),
            latency_ms: f32::from_bits(self.latency_bits.load(Ordering::Relaxed)),
        }
    }
}

/// Adaptive linear-interpolating resampler for clock-drift compensation between
/// a producer (e.g. 1 ms USB isochronous pacing) and the physical WASAPI render clock.
struct DriftResampler {
    channels: usize,
    target_frames: f64,
    phase: f64,
    prev_frame: Vec<f32>,
    next_frame: Vec<f32>,
    has_next: bool,
    last_out: Vec<f32>,
}

impl DriftResampler {
    fn new(channels: usize, sample_rate: u32) -> Self {
        let target_frames =
            (f64::from(sample_rate) * f64::from(TARGET_BUFFER_MS) / 1000.0).max(1.0);
        Self {
            channels: channels.max(1),
            target_frames,
            phase: 0.0,
            prev_frame: vec![0.0; channels.max(1)],
            next_frame: vec![0.0; channels.max(1)],
            has_next: false,
            last_out: vec![0.0; channels.max(1)],
        }
    }

    /// Computes the gentle resampling ratio from current queued frames.
    /// Returns `1.0` at target fill, slightly `> 1.0` when overfull, slightly `< 1.0` when low.
    fn compute_ratio(&self, pending_frames: usize) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let error = (pending_frames as f64 - self.target_frames) / self.target_frames;
        (error * 0.004).clamp(-MAX_RATE_ADJUST, MAX_RATE_ADJUST) + 1.0
    }

    fn pull_frame(&mut self, pending: &mut VecDeque<f32>, ratio: f64, out: &mut [f32]) -> bool {
        if !self.has_next && !self.advance(pending) {
            // Brief underrun: decay smoothly instead of jumping straight to zero.
            for (dst, prev) in out.iter_mut().zip(self.last_out.iter_mut()) {
                *prev *= UNDERRUN_DECAY;
                *dst = *prev;
            }
            return false;
        }

        #[allow(clippy::while_float)]
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            if !self.advance(pending) {
                self.phase = 0.0;
                for (dst, prev) in out.iter_mut().zip(self.last_out.iter_mut()) {
                    *prev *= UNDERRUN_DECAY;
                    *dst = *prev;
                }
                return false;
            }
        }

        #[allow(clippy::cast_possible_truncation)]
        let t = self.phase as f32;
        for (ch, dst) in out.iter_mut().enumerate().take(self.channels) {
            let s = (self.next_frame[ch] - self.prev_frame[ch]).mul_add(t, self.prev_frame[ch]);
            self.last_out[ch] = s;
            *dst = s;
        }
        self.phase += ratio;
        true
    }

    fn advance(&mut self, pending: &mut VecDeque<f32>) -> bool {
        if pending.len() < self.channels {
            return false;
        }
        std::mem::swap(&mut self.prev_frame, &mut self.next_frame);
        for slot in &mut self.next_frame {
            *slot = pending.pop_front().unwrap_or(0.0);
        }
        self.has_next = true;
        true
    }
}

struct ClientGuard {
    client: IAudioClient,
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn device_friendly_name(device: &IMMDevice) -> String {
    let Ok(store) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
        return String::new();
    };
    let Ok(prop) = (unsafe { store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) }) else {
        return String::new();
    };
    let s = unsafe { prop.Anonymous.Anonymous.Anonymous.pwszVal.to_string() }.unwrap_or_default();
    drop(prop);
    s
}

fn open_endpoint(
    device_id: Option<&str>,
    flow: EDataFlow,
    default_role: ERole,
) -> Result<(IMMDevice, String, String), AudioError> {
    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }
    .map_err(|e| AudioError::Backend(format!("CoCreateInstance(MMDeviceEnumerator): {e}")))?;

    let device = match device_id {
        Some(id) if !id.is_empty() => {
            let wide = HSTRING::from(id);
            unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }
                .map_err(|e| AudioError::NotFound(format!("audio device '{id}': {e}")))?
        }
        _ => unsafe { enumerator.GetDefaultAudioEndpoint(flow, default_role) }
            .map_err(|e| AudioError::Backend(format!("GetDefaultAudioEndpoint: {e}")))?,
    };

    let resolved_id = pwstr_to_string_and_free(
        unsafe { device.GetId() }
            .map_err(|e| AudioError::Backend(format!("IMMDevice::GetId: {e}")))?,
    );
    let name = device_friendly_name(&device);
    Ok((device, resolved_id, name))
}

fn open_physical_render_endpoint(
    preferred_id: Option<&str>,
) -> Result<(IMMDevice, String, String), AudioError> {
    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }
    .map_err(|e| AudioError::Backend(format!("CoCreateInstance(MMDeviceEnumerator): {e}")))?;

    if let Some(id) = preferred_id.filter(|id| !id.is_empty()) {
        let wide = HSTRING::from(id);
        if let Ok(device) = unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) } {
            let name = device_friendly_name(&device);
            if !is_virtual_device_name(&name) {
                return Ok((device, id.to_owned(), name));
            }
        }
    }

    let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .map_err(|e| AudioError::Backend(format!("EnumAudioEndpoints(eRender): {e}")))?;
    let count = unsafe { collection.GetCount() }
        .map_err(|e| AudioError::Backend(format!("GetCount(render endpoints): {e}")))?;

    for i in 0..count {
        let Ok(device) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let name = device_friendly_name(&device);
        if is_virtual_device_name(&name) {
            continue;
        }
        let Ok(id_raw) = (unsafe { device.GetId() }) else {
            continue;
        };
        let id = pwstr_to_string_and_free(id_raw);
        return Ok((device, id, name));
    }

    Err(AudioError::NotFound(
        "no active physical playback endpoint found (all active outputs appear to be virtual devices)"
            .to_owned(),
    ))
}

fn build_f32_format(mix_fmt: *const WAVEFORMATEX) -> Result<(WAVEFORMATEX, PcmFormat), AudioError> {
    let (sample_rate, channels) = unsafe {
        if mix_fmt.is_null() {
            return Err(AudioError::Backend(
                "IAudioClient::GetMixFormat returned null".to_owned(),
            ));
        }
        ((*mix_fmt).nSamplesPerSec, (*mix_fmt).nChannels)
    };
    if sample_rate == 0 || channels == 0 {
        return Err(AudioError::Backend(format!(
            "invalid endpoint mix format: {sample_rate} Hz, {channels} ch"
        )));
    }
    let bytes_per_sample = 4u16; // f32
    let block_align = channels.saturating_mul(bytes_per_sample);
    let avg_bytes_per_sec = sample_rate.saturating_mul(u32::from(block_align));
    let wfx = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: channels,
        nSamplesPerSec: sample_rate,
        nAvgBytesPerSec: avg_bytes_per_sec,
        nBlockAlign: block_align,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    Ok((
        wfx,
        PcmFormat {
            sample_rate,
            channels,
        },
    ))
}

fn init_shared_client(device: &IMMDevice) -> Result<(IAudioClient, PcmFormat), AudioError> {
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| AudioError::Backend(format!("Activate(IAudioClient): {e}")))?;

    let mix_fmt = unsafe { client.GetMixFormat() }
        .map_err(|e| AudioError::Backend(format!("GetMixFormat: {e}")))?;
    let format_result = build_f32_format(mix_fmt);
    unsafe { CoTaskMemFree(Some(mix_fmt.cast())) };
    let (wfx, pcm_format) = format_result?;

    let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            BUFFER_DURATION_100NS,
            0,
            &raw const wfx,
            None,
        )
    }
    .map_err(|e| {
        AudioError::Backend(format!(
            "IAudioClient::Initialize({} Hz, {} ch, f32): {e}",
            pcm_format.sample_rate, pcm_format.channels
        ))
    })?;

    Ok((client, pcm_format))
}

/// Dedicated MTA shared-mode microphone capture stream yielding interleaved `f32` PCM.
pub struct AudioCaptureStream {
    format: PcmFormat,
    device_id: String,
    device_name: String,
    rx: Receiver<Vec<f32>>,
    stats: Arc<AtomicStats>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl AudioCaptureStream {
    /// Opens a shared-mode capture stream on `device_id` (or the default console
    /// capture endpoint when `device_id` is `None`).
    pub fn open(device_id: Option<&str>) -> Result<Self, AudioError> {
        let requested = device_id.map(str::to_owned);
        let (init_tx, init_rx) = mpsc::channel::<Result<(PcmFormat, String, String), AudioError>>();
        let (pcm_tx, pcm_rx) = mpsc::sync_channel::<Vec<f32>>(STREAM_QUEUE_CHUNKS);
        let stats = Arc::new(AtomicStats::default());
        let stats_worker = Arc::clone(&stats);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);

        let join = thread::Builder::new()
            .name("rustmix-capture".to_owned())
            .spawn(move || {
                let Ok(_com) = ComGuard::init_mta() else {
                    let _ = init_tx.send(Err(AudioError::Backend(
                        "failed to initialize COM MTA on capture thread".to_owned(),
                    )));
                    return;
                };

                let init = (|| {
                    let (device, resolved_id, name) =
                        open_endpoint(requested.as_deref(), eCapture, eConsole)?;
                    let (client, format) = init_shared_client(&device)?;
                    let capture: IAudioCaptureClient =
                        unsafe { client.GetService() }.map_err(|e| {
                            AudioError::Backend(format!("GetService(IAudioCaptureClient): {e}"))
                        })?;
                    unsafe { client.Start() }
                        .map_err(|e| AudioError::Backend(format!("IAudioClient::Start: {e}")))?;
                    Ok((client, capture, format, resolved_id, name))
                })();

                let (client, capture, format, _resolved_id, _name) = match init {
                    Ok(opened) => {
                        let _ = init_tx.send(Ok((opened.2, opened.3.clone(), opened.4.clone())));
                        opened
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                let client_guard = ClientGuard { client };
                let channels = usize::from(format.channels);
                run_capture_loop(&capture, channels, &stop_worker, &pcm_tx, &stats_worker);
                drop(client_guard);
            })
            .map_err(|e| AudioError::Backend(format!("failed to spawn capture thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok((format, device_id, device_name))) => Ok(Self {
                format,
                device_id,
                device_name,
                rx: pcm_rx,
                stats,
                stop,
                join: Some(join),
            }),
            Ok(Err(err)) => {
                let _ = join.join();
                Err(err)
            }
            Err(_) => {
                let _ = join.join();
                Err(AudioError::Backend(
                    "capture thread exited before initialization completed".to_owned(),
                ))
            }
        }
    }

    pub const fn format(&self) -> PcmFormat {
        self.format
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Returns lock-free telemetry (frames processed, peak level, dropped chunks).
    pub fn stats(&self) -> StreamStats {
        self.stats.snapshot()
    }

    /// Non-blocking drain of all currently queued interleaved `f32` samples.
    pub fn drain_samples(&self, out: &mut Vec<f32>) {
        while let Ok(chunk) = self.rx.try_recv() {
            out.extend_from_slice(&chunk);
        }
    }
}

impl Drop for AudioCaptureStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn run_capture_loop(
    capture: &IAudioCaptureClient,
    channels: usize,
    stop_worker: &AtomicBool,
    pcm_tx: &SyncSender<Vec<f32>>,
    stats: &AtomicStats,
) {
    while !stop_worker.load(Ordering::Acquire) {
        let mut got_packet = false;
        let mut fatal = false;
        loop {
            let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(err) => {
                    if is_fatal_stream_error(&err) {
                        fatal = true;
                    }
                    break;
                }
            };
            if packet_frames == 0 {
                break;
            }
            let mut data_ptr = std::ptr::null_mut::<u8>();
            let mut num_frames = 0u32;
            let mut flags = 0u32;
            if let Err(err) = unsafe {
                capture.GetBuffer(
                    &raw mut data_ptr,
                    &raw mut num_frames,
                    &raw mut flags,
                    None,
                    None,
                )
            } {
                if is_fatal_stream_error(&err) {
                    fatal = true;
                }
                break;
            }

            let sample_count = (num_frames as usize).saturating_mul(channels);
            let mut peak = 0.0f32;
            let chunk = if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null()
            {
                vec![0.0f32; sample_count]
            } else {
                let bytes =
                    unsafe { std::slice::from_raw_parts(data_ptr, sample_count.saturating_mul(4)) };
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&b| {
                        let s = f32::from_le_bytes(b);
                        let abs = s.abs();
                        if abs > peak {
                            peak = abs;
                        }
                        s
                    })
                    .collect()
            };

            if let Err(err) = unsafe { capture.ReleaseBuffer(num_frames) }
                && is_fatal_stream_error(&err)
            {
                fatal = true;
                break;
            }
            stats.record_chunk(u64::from(num_frames), peak, 0.0);
            if pcm_tx.try_send(chunk).is_err() {
                stats.record_drop(1);
            }
            got_packet = true;
        }

        if fatal {
            break;
        }
        if !got_packet {
            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// Lock-free normalized gain (`0.0..=1.0`, `NaN` -> `0.0`) and mute state.
const fn normalize_gain(gain: f32) -> f32 {
    if gain.is_nan() {
        0.0
    } else {
        gain.clamp(0.0, 1.0)
    }
}

/// Applies channel gain and mute to a sample slice in place.
/// Returns `0.0` when muted or gain is `0.0`.
fn apply_stream_gain(samples: &mut [f32], gain: f32, muted: bool) {
    let effective = if muted { 0.0 } else { normalize_gain(gain) };
    if effective == 0.0 {
        samples.fill(0.0);
    } else if (effective - 1.0).abs() > f32::EPSILON {
        for s in samples {
            *s *= effective;
        }
    }
}

/// Dedicated MTA shared-mode render stream writing interleaved `f32` PCM to a
/// physical playback endpoint.
pub struct AudioRenderStream {
    format: PcmFormat,
    device_id: String,
    device_name: String,
    tx: SyncSender<Vec<f32>>,
    gain_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    stats: Arc<AtomicStats>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl AudioRenderStream {
    /// Opens a shared-mode render stream on `device_id` (or the default multimedia
    /// playback endpoint when `device_id` is `None`).
    pub fn open(device_id: Option<&str>) -> Result<Self, AudioError> {
        Self::open_inner(device_id, false)
    }

    /// Opens a shared-mode render stream guaranteed NOT to target a virtual
    /// device (`RustMix`, `SteelSeries Sonar`, `VB-Audio`, etc.) so the bridge
    /// cannot enter a silent loopback.
    pub fn open_physical(preferred_device_id: Option<&str>) -> Result<Self, AudioError> {
        Self::open_inner(preferred_device_id, true)
    }

    fn open_inner(device_id: Option<&str>, require_physical: bool) -> Result<Self, AudioError> {
        let requested = device_id.map(str::to_owned);
        let (init_tx, init_rx) = mpsc::channel::<Result<(PcmFormat, String, String), AudioError>>();
        let (pcm_tx, pcm_rx) = mpsc::sync_channel::<Vec<f32>>(STREAM_QUEUE_CHUNKS);
        let gain_bits = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let gain_worker = Arc::clone(&gain_bits);
        let muted = Arc::new(AtomicBool::new(false));
        let muted_worker = Arc::clone(&muted);
        let stats = Arc::new(AtomicStats::default());
        let stats_worker = Arc::clone(&stats);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);

        let join = thread::Builder::new()
            .name("rustmix-render".to_owned())
            .spawn(move || {
                let Ok(_com) = ComGuard::init_mta() else {
                    let _ = init_tx.send(Err(AudioError::Backend(
                        "failed to initialize COM MTA on render thread".to_owned(),
                    )));
                    return;
                };

                let init = (|| {
                    let (device, resolved_id, name) = if require_physical {
                        open_physical_render_endpoint(requested.as_deref())?
                    } else {
                        open_endpoint(requested.as_deref(), eRender, eMultimedia)?
                    };
                    let (client, format) = init_shared_client(&device)?;
                    let buffer_frames = unsafe { client.GetBufferSize() }
                        .map_err(|e| AudioError::Backend(format!("GetBufferSize: {e}")))?;
                    let render: IAudioRenderClient =
                        unsafe { client.GetService() }.map_err(|e| {
                            AudioError::Backend(format!("GetService(IAudioRenderClient): {e}"))
                        })?;
                    unsafe { client.Start() }
                        .map_err(|e| AudioError::Backend(format!("IAudioClient::Start: {e}")))?;
                    Ok((client, render, buffer_frames, format, resolved_id, name))
                })();

                let (client, render, buffer_frames, format, _resolved_id, _name) = match init {
                    Ok(opened) => {
                        let _ = init_tx.send(Ok((opened.3, opened.4.clone(), opened.5.clone())));
                        opened
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                let client_guard = ClientGuard { client };
                run_render_loop(
                    &client_guard.client,
                    &render,
                    buffer_frames,
                    format,
                    &pcm_rx,
                    &RenderControls {
                        gain_bits: &gain_worker,
                        muted: &muted_worker,
                        stop: &stop_worker,
                        stats: &stats_worker,
                    },
                );
            })
            .map_err(|e| AudioError::Backend(format!("failed to spawn render thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok((format, device_id, device_name))) => Ok(Self {
                format,
                device_id,
                device_name,
                tx: pcm_tx,
                gain_bits,
                muted,
                stats,
                stop,
                join: Some(join),
            }),
            Ok(Err(err)) => {
                let _ = join.join();
                Err(err)
            }
            Err(_) => {
                let _ = join.join();
                Err(AudioError::Backend(
                    "render thread exited before initialization completed".to_owned(),
                ))
            }
        }
    }

    pub const fn format(&self) -> PcmFormat {
        self.format
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Sets the real-time linear gain (`0.0..=1.0`, `NaN` -> `0.0`) applied in
    /// the render thread before writing to the physical endpoint.
    pub fn set_gain(&self, gain: f32) {
        self.gain_bits
            .store(normalize_gain(gain).to_bits(), Ordering::Relaxed);
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain_bits.load(Ordering::Relaxed))
    }

    /// Sets the real-time mute flag applied in the render thread.
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    /// Returns lock-free telemetry (frames written, peak level, underruns/drops).
    pub fn stats(&self) -> StreamStats {
        self.stats.snapshot()
    }

    /// Enqueues interleaved `f32` PCM samples for playback without blocking.
    /// Excess chunks are dropped and counted in [`StreamStats::underruns_or_drops`].
    pub fn push_samples(&self, samples: &[f32]) -> Result<(), AudioError> {
        if samples.is_empty() {
            return Ok(());
        }
        match self.tx.try_send(samples.to_vec()) {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(_)) => {
                self.stats.record_drop(1);
                Ok(())
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                Err(AudioError::Backend("render stream closed".to_owned()))
            }
        }
    }
}

impl Drop for AudioRenderStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct RenderControls<'a> {
    gain_bits: &'a AtomicU32,
    muted: &'a AtomicBool,
    stop: &'a AtomicBool,
    stats: &'a AtomicStats,
}

fn run_render_loop(
    client: &IAudioClient,
    render: &IAudioRenderClient,
    buffer_frames: u32,
    format: PcmFormat,
    pcm_rx: &Receiver<Vec<f32>>,
    ctrl: &RenderControls<'_>,
) {
    let channels = usize::from(format.channels);
    let mut pending = VecDeque::<f32>::new();
    let mut resampler = DriftResampler::new(channels, format.sample_rate);
    let mut frame_buf = vec![0.0f32; channels.max(1)];
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let max_pending_frames =
        ((format.sample_rate as f32 * MAX_BUFFER_MS / 1000.0) as usize).max(buffer_frames as usize);
    let max_pending_samples = max_pending_frames.saturating_mul(channels);

    while !ctrl.stop.load(Ordering::Acquire) {
        while let Ok(chunk) = pcm_rx.try_recv() {
            pending.extend(chunk);
        }
        if pending.len() > max_pending_samples {
            let excess_frames = (pending.len() - max_pending_samples) / channels.max(1);
            pending.drain(..excess_frames.saturating_mul(channels));
            ctrl.stats.record_drop(1);
        }

        let padding = match unsafe { client.GetCurrentPadding() } {
            Ok(p) => p,
            Err(err) => {
                if is_fatal_stream_error(&err) {
                    break;
                }
                thread::sleep(POLL_INTERVAL);
                continue;
            }
        };
        let available_frames = buffer_frames.saturating_sub(padding);
        if available_frames == 0 {
            thread::sleep(POLL_INTERVAL);
            continue;
        }

        let data_ptr = match unsafe { render.GetBuffer(available_frames) } {
            Ok(p) => p,
            Err(err) => {
                if is_fatal_stream_error(&err) {
                    break;
                }
                thread::sleep(POLL_INTERVAL);
                continue;
            }
        };

        let pending_frames = pending.len() / channels.max(1);
        let ratio = resampler.compute_ratio(pending_frames);
        let sample_count = (available_frames as usize).saturating_mul(channels);
        let out =
            unsafe { std::slice::from_raw_parts_mut(data_ptr, sample_count.saturating_mul(4)) };
        let gain = f32::from_bits(ctrl.gain_bits.load(Ordering::Relaxed));
        let is_muted = ctrl.muted.load(Ordering::Relaxed);
        let mut peak = 0.0f32;
        let mut had_underrun = false;

        for frame_out in out.as_chunks_mut::<4>().0.chunks_mut(channels.max(1)) {
            if !resampler.pull_frame(&mut pending, ratio, &mut frame_buf) {
                had_underrun = true;
            }
            apply_stream_gain(&mut frame_buf, gain, is_muted);
            for (slot, &sample) in frame_out.iter_mut().zip(frame_buf.iter()) {
                let abs = sample.abs();
                if abs > peak {
                    peak = abs;
                }
                *slot = sample.to_le_bytes();
            }
        }

        if had_underrun {
            ctrl.stats.record_drop(1);
        }

        if let Err(err) = unsafe { render.ReleaseBuffer(available_frames, 0) }
            && is_fatal_stream_error(&err)
        {
            break;
        }
        let queued_frames = pending.len() / channels.max(1);
        #[allow(clippy::cast_precision_loss)]
        let latency_ms =
            ((queued_frames + padding as usize) as f32 * 1000.0) / format.sample_rate.max(1) as f32;
        ctrl.stats
            .record_chunk(u64::from(available_frames), peak, latency_ms);
        thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_gain_and_mute_apply_accurately() {
        let mut buf = [0.8f32, -0.4];
        apply_stream_gain(&mut buf, 0.5, false);
        assert!((buf[0] - 0.4).abs() < f32::EPSILON);
        assert!((buf[1] - -0.2).abs() < f32::EPSILON);

        apply_stream_gain(&mut buf, 0.0, false);
        assert!(buf.iter().all(|s| s.abs() < f32::EPSILON));

        let mut buf2 = [0.8f32, -0.4];
        apply_stream_gain(&mut buf2, 1.0, true);
        assert!(buf2.iter().all(|s| s.abs() < f32::EPSILON));

        let mut buf3 = [0.8f32, -0.4];
        apply_stream_gain(&mut buf3, f32::NAN, false);
        assert!(buf3.iter().all(|s| s.abs() < f32::EPSILON));
    }

    #[test]
    fn drift_resampler_adjusts_ratio_gently_around_target() {
        let r = DriftResampler::new(2, 48_000);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let target = r.target_frames as usize;
        let at_target = r.compute_ratio(target);
        assert!((at_target - 1.0).abs() < 1e-4);

        let high = r.compute_ratio(target * 2);
        assert!(high > 1.0 && high <= 1.0 + MAX_RATE_ADJUST);

        let low = r.compute_ratio(0);
        assert!((1.0 - MAX_RATE_ADJUST..1.0).contains(&low));
    }

    #[test]
    fn drift_resampler_decays_smoothly_on_underrun() {
        let mut r = DriftResampler::new(2, 48_000);
        let mut pending = VecDeque::from(vec![0.8f32, -0.8, 0.8, -0.8]);
        let mut out = [0.0f32; 2];

        assert!(r.pull_frame(&mut pending, 1.0, &mut out));
        assert!(r.pull_frame(&mut pending, 1.0, &mut out));
        let first = out[0].abs();
        assert!(first > 0.0);

        pending.clear();
        assert!(!r.pull_frame(&mut pending, 1.0, &mut out));
        assert!(out[0].abs() > 0.0 && out[0].abs() < first);
    }

    #[test]
    fn fatal_audclnt_hresult_detection() {
        assert!(is_fatal_audclnt_hresult(0x8889_0001_u32.cast_signed())); // AUDCLNT_E_NOT_INITIALIZED
        assert!(is_fatal_audclnt_hresult(0x8889_0004_u32.cast_signed())); // AUDCLNT_E_DEVICE_INVALIDATED
        assert!(is_fatal_audclnt_hresult(0x8889_000F_u32.cast_signed())); // AUDCLNT_E_ENDPOINT_CREATE_FAILED
        assert!(is_fatal_audclnt_hresult(0x8889_0010_u32.cast_signed())); // AUDCLNT_E_SERVICE_NOT_RUNNING
        assert!(is_fatal_audclnt_hresult(0x8889_0026_u32.cast_signed())); // AUDCLNT_E_RESOURCES_INVALIDATED
        assert!(!is_fatal_audclnt_hresult(0x8889_0006_u32.cast_signed())); // AUDCLNT_E_BUFFER_TOO_LARGE
        assert!(!is_fatal_audclnt_hresult(0));
    }
}
