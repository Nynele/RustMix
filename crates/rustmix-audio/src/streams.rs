use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, EDataFlow, ERole, IAudioCaptureClient, IAudioClient,
    IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture,
    eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::{HSTRING, PCWSTR};

use crate::wasapi::{ComGuard, pwstr_to_string_and_free};
use crate::{AudioError, PcmFormat};

/// `WAVE_FORMAT_IEEE_FLOAT` constant (`0x0003`).
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
/// Shared-mode buffer duration in 100-nanosecond units (~50 ms).
const BUFFER_DURATION_100NS: i64 = 200_000;
/// Bounded queue depth (in PCM chunks) for capture and render threads.
const STREAM_QUEUE_CHUNKS: usize = 6;
/// Sleep interval when polling shared-mode buffers.
const POLL_INTERVAL: Duration = Duration::from_millis(2);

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

fn open_endpoint(
    device_id: Option<&str>,
    flow: EDataFlow,
    default_role: ERole,
) -> Result<(IMMDevice, String), AudioError> {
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
    Ok((device, resolved_id))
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
    .map_err(|e| AudioError::Backend(format!("IAudioClient::Initialize: {e}")))?;

    Ok((client, pcm_format))
}

/// Dedicated MTA shared-mode microphone capture stream yielding interleaved `f32` PCM.
pub struct AudioCaptureStream {
    format: PcmFormat,
    device_id: String,
    rx: Receiver<Vec<f32>>,
    stop: Arc<AtomicBool>,
    healthy: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl AudioCaptureStream {
    /// Opens a shared-mode capture stream on `device_id` (or the default console
    /// capture endpoint when `device_id` is `None`).
    #[allow(clippy::too_many_lines)]
    pub fn open(device_id: Option<&str>) -> Result<Self, AudioError> {
        let requested = device_id.map(str::to_owned);
        let (init_tx, init_rx) = mpsc::channel::<Result<(PcmFormat, String), AudioError>>();
        let (pcm_tx, pcm_rx) = mpsc::sync_channel::<Vec<f32>>(STREAM_QUEUE_CHUNKS);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let healthy = Arc::new(AtomicBool::new(true));
        let healthy_worker = Arc::clone(&healthy);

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
                    let (device, resolved_id) =
                        open_endpoint(requested.as_deref(), eCapture, eConsole)?;
                    let (client, format) = init_shared_client(&device)?;
                    let capture: IAudioCaptureClient =
                        unsafe { client.GetService() }.map_err(|e| {
                            AudioError::Backend(format!("GetService(IAudioCaptureClient): {e}"))
                        })?;
                    unsafe { client.Start() }
                        .map_err(|e| AudioError::Backend(format!("IAudioClient::Start: {e}")))?;
                    Ok((client, capture, format, resolved_id))
                })();

                let (client, capture, format, resolved_id) = match init {
                    Ok(state) => {
                        let _ = init_tx.send(Ok((state.2, state.3.clone())));
                        state
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                let client_guard = ClientGuard { client };
                let channels = usize::from(format.channels);
                run_capture_loop(&capture, channels, &stop_worker, &pcm_tx);
                healthy_worker.store(false, Ordering::Release);
                let _ = (client_guard, resolved_id);
            })
            .map_err(|e| AudioError::Backend(format!("failed to spawn capture thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok((format, device_id))) => Ok(Self {
                format,
                device_id,
                rx: pcm_rx,
                stop,
                healthy,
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

    /// Returns `false` if the underlying WASAPI capture thread exited or was invalidated.
    pub fn is_healthy(&self) -> bool {
        self.healthy.load(Ordering::Acquire)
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
                    .map(|b| f32::from_le_bytes(*b))
                    .collect()
            };

            let _ = unsafe { capture.ReleaseBuffer(num_frames) };
            let _ = pcm_tx.try_send(chunk);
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
    tx: SyncSender<Vec<f32>>,
    stop: Arc<AtomicBool>,
    healthy: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl AudioRenderStream {
    /// Opens a shared-mode render stream on `device_id` (or the default multimedia
    /// playback endpoint when `device_id` is `None`).
    #[allow(clippy::too_many_lines)]
    pub fn open(device_id: Option<&str>) -> Result<Self, AudioError> {
        let requested = device_id.map(str::to_owned);
        let (init_tx, init_rx) = mpsc::channel::<Result<(PcmFormat, String), AudioError>>();
        let (pcm_tx, pcm_rx) = mpsc::sync_channel::<Vec<f32>>(STREAM_QUEUE_CHUNKS);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let healthy = Arc::new(AtomicBool::new(true));
        let healthy_worker = Arc::clone(&healthy);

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
                    let (device, resolved_id) =
                        open_endpoint(requested.as_deref(), eRender, eMultimedia)?;
                    let (client, format) = init_shared_client(&device)?;
                    let buffer_frames = unsafe { client.GetBufferSize() }
                        .map_err(|e| AudioError::Backend(format!("GetBufferSize: {e}")))?;
                    let render: IAudioRenderClient =
                        unsafe { client.GetService() }.map_err(|e| {
                            AudioError::Backend(format!("GetService(IAudioRenderClient): {e}"))
                        })?;
                    unsafe { client.Start() }
                        .map_err(|e| AudioError::Backend(format!("IAudioClient::Start: {e}")))?;
                    Ok((client, render, buffer_frames, format, resolved_id))
                })();

                let (client, render, buffer_frames, format, resolved_id) = match init {
                    Ok(state) => {
                        let _ = init_tx.send(Ok((state.3, state.4.clone())));
                        state
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                let client_guard = ClientGuard { client };
                let channels = usize::from(format.channels);
                let mut pending = VecDeque::<f32>::new();

                let max_pending_samples =
                    ((format.sample_rate as usize * 30) / 1_000).saturating_mul(channels);
                let mut consecutive_errors = 0u32;

                while !stop_worker.load(Ordering::Acquire) {
                    while let Ok(chunk) = pcm_rx.try_recv() {
                        pending.extend(chunk);
                    }
                    // Keep latency bounded to <= 30 ms; drop oldest whole frames on drift.
                    if pending.len() > max_pending_samples {
                        let excess = pending.len() - max_pending_samples;
                        let drop_samples = (excess / channels) * channels;
                        pending.drain(..drop_samples);
                    }

                    let Ok(padding) = (unsafe { client_guard.client.GetCurrentPadding() }) else {
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        if consecutive_errors >= 10 {
                            healthy_worker.store(false, Ordering::Release);
                            break;
                        }
                        thread::sleep(POLL_INTERVAL);
                        continue;
                    };
                    let available_frames = buffer_frames.saturating_sub(padding);
                    if available_frames == 0 {
                        consecutive_errors = 0;
                        thread::sleep(POLL_INTERVAL);
                        continue;
                    }

                    let Ok(data_ptr) = (unsafe { render.GetBuffer(available_frames) }) else {
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        if consecutive_errors >= 10 {
                            healthy_worker.store(false, Ordering::Release);
                            break;
                        }
                        thread::sleep(POLL_INTERVAL);
                        continue;
                    };

                    consecutive_errors = 0;
                    let sample_count = (available_frames as usize).saturating_mul(channels);
                    let out = unsafe {
                        std::slice::from_raw_parts_mut(data_ptr, sample_count.saturating_mul(4))
                    };
                    for slot in out.as_chunks_mut::<4>().0 {
                        let sample = pending.pop_front().unwrap_or(0.0);
                        slot.copy_from_slice(&sample.to_le_bytes());
                    }

                    if unsafe { render.ReleaseBuffer(available_frames, 0) }.is_err() {
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        if consecutive_errors >= 10 {
                            healthy_worker.store(false, Ordering::Release);
                            break;
                        }
                    }
                    let _ = resolved_id;
                    thread::sleep(POLL_INTERVAL);
                }
                healthy_worker.store(false, Ordering::Release);
            })
            .map_err(|e| AudioError::Backend(format!("failed to spawn render thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok((format, device_id))) => Ok(Self {
                format,
                device_id,
                tx: pcm_tx,
                stop,
                healthy,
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

    /// Returns `false` if the underlying WASAPI render thread exited or was invalidated.
    pub fn is_healthy(&self) -> bool {
        self.healthy.load(Ordering::Acquire)
    }

    /// Enqueues interleaved `f32` PCM samples for playback without blocking.
    /// Excess chunks are dropped when the bounded queue is full.
    pub fn push_samples(&self, samples: &[f32]) -> Result<(), AudioError> {
        if !self.is_healthy() {
            return Err(AudioError::Backend("render stream invalidated".to_owned()));
        }
        if samples.is_empty() {
            return Ok(());
        }
        match self.tx.try_send(samples.to_vec()) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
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
