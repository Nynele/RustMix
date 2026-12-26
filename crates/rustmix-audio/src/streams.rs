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
/// Shared-mode buffer duration in 100-nanosecond units (~50 ms).
const BUFFER_DURATION_100NS: i64 = 500_000;
/// Bounded queue depth (in PCM chunks) for capture and render threads.
const STREAM_QUEUE_CHUNKS: usize = 64;
/// Sleep interval when polling shared-mode buffers.
const POLL_INTERVAL: Duration = Duration::from_millis(5);
/// `PKEY_Device_FriendlyName` (`{a45c254e-df1c-4efd-8020-67d146a850e0}`, 14).
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c_254e_df1c_4efd_8020_67d1_46a8_50e0),
    pid: 14,
};

#[derive(Default)]
struct AtomicStats {
    frames: AtomicU64,
    peak_bits: AtomicU32,
    underruns_or_drops: AtomicU64,
}

impl AtomicStats {
    fn record_chunk(&self, frames: u64, peak: f32) {
        self.frames.fetch_add(frames, Ordering::Relaxed);
        self.peak_bits.store(peak.to_bits(), Ordering::Relaxed);
    }

    fn record_drop(&self, count: u64) {
        self.underruns_or_drops.fetch_add(count, Ordering::Relaxed);
    }

    fn snapshot(&self) -> StreamStats {
        StreamStats {
            frames_processed: self.frames.load(Ordering::Relaxed),
            peak_level: f32::from_bits(self.peak_bits.load(Ordering::Relaxed)),
            underruns_or_drops: self.underruns_or_drops.load(Ordering::Relaxed),
        }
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
    unsafe { device.OpenPropertyStore(STGM_READ) }
        .ok()
        .and_then(|store| unsafe { store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) }.ok())
        .map(|prop| {
            let s = unsafe { prop.Anonymous.Anonymous.Anonymous.pwszVal.to_string() }
                .unwrap_or_default();
            drop(prop);
            s
        })
        .unwrap_or_default()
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
        loop {
            let Ok(packet_frames) = (unsafe { capture.GetNextPacketSize() }) else {
                break;
            };
            if packet_frames == 0 {
                break;
            }
            let mut data_ptr = std::ptr::null_mut::<u8>();
            let mut num_frames = 0u32;
            let mut flags = 0u32;
            if unsafe {
                capture.GetBuffer(
                    &raw mut data_ptr,
                    &raw mut num_frames,
                    &raw mut flags,
                    None,
                    None,
                )
            }
            .is_err()
            {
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

            let _ = unsafe { capture.ReleaseBuffer(num_frames) };
            stats.record_chunk(u64::from(num_frames), peak);
            if pcm_tx.try_send(chunk).is_err() {
                stats.record_drop(1);
            }
            got_packet = true;
        }

        if !got_packet {
            thread::sleep(POLL_INTERVAL);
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
                let channels = usize::from(format.channels);
                run_render_loop(
                    &client_guard.client,
                    &render,
                    buffer_frames,
                    channels,
                    &stop_worker,
                    &pcm_rx,
                    &stats_worker,
                );
            })
            .map_err(|e| AudioError::Backend(format!("failed to spawn render thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok((format, device_id, device_name))) => Ok(Self {
                format,
                device_id,
                device_name,
                tx: pcm_tx,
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

fn run_render_loop(
    client: &IAudioClient,
    render: &IAudioRenderClient,
    buffer_frames: u32,
    channels: usize,
    stop_worker: &AtomicBool,
    pcm_rx: &Receiver<Vec<f32>>,
    stats: &AtomicStats,
) {
    let mut pending = VecDeque::<f32>::new();
    let max_pending_samples = (buffer_frames as usize)
        .saturating_mul(channels)
        .saturating_mul(4);

    while !stop_worker.load(Ordering::Acquire) {
        while let Ok(chunk) = pcm_rx.try_recv() {
            pending.extend(chunk);
        }
        if pending.len() > max_pending_samples {
            let excess = pending.len() - max_pending_samples;
            pending.drain(..excess);
            stats.record_drop(1);
        }

        let Ok(padding) = (unsafe { client.GetCurrentPadding() }) else {
            thread::sleep(POLL_INTERVAL);
            continue;
        };
        let available_frames = buffer_frames.saturating_sub(padding);
        if available_frames == 0 {
            thread::sleep(POLL_INTERVAL);
            continue;
        }

        let Ok(data_ptr) = (unsafe { render.GetBuffer(available_frames) }) else {
            thread::sleep(POLL_INTERVAL);
            continue;
        };

        let sample_count = (available_frames as usize).saturating_mul(channels);
        let out =
            unsafe { std::slice::from_raw_parts_mut(data_ptr, sample_count.saturating_mul(4)) };
        let mut peak = 0.0f32;
        for slot in out.as_chunks_mut::<4>().0 {
            let sample = pending.pop_front().unwrap_or(0.0);
            let abs = sample.abs();
            if abs > peak {
                peak = abs;
            }
            *slot = sample.to_le_bytes();
        }

        let _ = unsafe { render.ReleaseBuffer(available_frames, 0) };
        stats.record_chunk(u64::from(available_frames), peak);
        thread::sleep(POLL_INTERVAL);
    }
}
