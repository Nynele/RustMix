use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_SERVICE_NOT_RUNNING,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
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
/// Shared-mode buffer duration in 100-nanosecond units (30 ms).
///
/// Increased slightly from 20 ms to give headroom against normal OS scheduling
/// jitter and prevent crackle/underruns while keeping end-to-end latency low.
const BUFFER_DURATION_100NS: i64 = 300_000;
/// Maximum queued render/capture latency in milliseconds inside the lock-free-friendly ring.
const RING_CAPACITY_MS: usize = 40;
/// Sleep interval when polling shared-mode buffers with a high-resolution waitable timer.
const POLL_INTERVAL: Duration = Duration::from_millis(4);
/// Consecutive transient WASAPI errors before declaring a stream unhealthy.
const MAX_CONSECUTIVE_ERRORS: u32 = 10;

/// Thread-owned Windows high-resolution waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`).
struct HighResTimer {
    handle: *mut std::ffi::c_void,
}

unsafe impl Send for HighResTimer {}

impl HighResTimer {
    fn new() -> Self {
        const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
        const TIMER_MODIFY_STATE: u32 = 0x0002;
        const SYNCHRONIZE: u32 = 0x0010_0000;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateWaitableTimerExW(
                security_attributes: *const std::ffi::c_void,
                timer_name: *const u16,
                flags: u32,
                desired_access: u32,
            ) -> *mut std::ffi::c_void;
        }

        let access = TIMER_MODIFY_STATE | SYNCHRONIZE;
        let mut handle = unsafe {
            CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                access,
            )
        };
        if handle.is_null() {
            handle =
                unsafe { CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), 0, access) };
        }
        Self { handle }
    }

    fn sleep(&self, duration: Duration) {
        const INFINITE: u32 = 0xFFFF_FFFF;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetWaitableTimer(
                timer: *mut std::ffi::c_void,
                due_time: *const i64,
                period: i32,
                completion_routine: *const std::ffi::c_void,
                arg_to_completion_routine: *const std::ffi::c_void,
                resume: i32,
            ) -> i32;
            fn WaitForSingleObject(handle: *mut std::ffi::c_void, milliseconds: u32) -> u32;
        }

        if duration.is_zero() {
            return;
        }
        if self.handle.is_null() {
            thread::sleep(duration);
            return;
        }
        let hundred_ns = duration.as_nanos() / 100;
        let due_100ns = -i64::try_from(hundred_ns.max(1)).unwrap_or(i64::MAX);
        let ok = unsafe {
            SetWaitableTimer(
                self.handle,
                &raw const due_100ns,
                0,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
        if ok == 0 {
            thread::sleep(duration);
            return;
        }
        let _ = unsafe { WaitForSingleObject(self.handle, INFINITE) };
    }
}

impl Drop for HighResTimer {
    fn drop(&mut self) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        if !self.handle.is_null() {
            let _ = unsafe { CloseHandle(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

/// Registers an audio pump thread with Windows MMCSS (`"Pro Audio"`) for
/// glitch-free scheduling priority, reverting cleanly on drop.
struct MmcssGuard {
    handle: *mut std::ffi::c_void,
}

impl MmcssGuard {
    fn enter_pro_audio() -> Self {
        #[link(name = "avrt")]
        unsafe extern "system" {
            fn AvSetMmThreadCharacteristicsW(
                task_name: *const u16,
                task_index: *mut u32,
            ) -> *mut std::ffi::c_void;
        }
        // "Pro Audio\0"
        const TASK_NAME: [u16; 10] = [
            b'P' as u16,
            b'r' as u16,
            b'o' as u16,
            b' ' as u16,
            b'A' as u16,
            b'u' as u16,
            b'd' as u16,
            b'i' as u16,
            b'o' as u16,
            0,
        ];
        let mut task_index = 0u32;
        let handle =
            unsafe { AvSetMmThreadCharacteristicsW(TASK_NAME.as_ptr(), &raw mut task_index) };
        Self { handle }
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        #[link(name = "avrt")]
        unsafe extern "system" {
            fn AvRevertMmThreadCharacteristics(avrt_handle: *mut std::ffi::c_void) -> i32;
        }
        if !self.handle.is_null() {
            let _ = unsafe { AvRevertMmThreadCharacteristics(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

/// Lock-free single-producer / single-consumer circular `f32` PCM ring buffer.
///
/// The WASAPI worker owns one endpoint directly (`SpscProducer` for capture,
/// `SpscConsumer` for render) with zero mutex synchronization against the caller.
/// Raw pointer storage avoids creating whole-slice `&mut [f32]` references that
/// would alias the peer thread's disjoint frame range.
struct SpscRingInner {
    buf: *mut f32,
    cap_frames: usize,
    mask: usize,
    channels: usize,
    /// Written only by [`SpscProducer`]; Acquire-loaded by [`SpscConsumer`].
    write_frame: AtomicUsize,
    /// Written only by [`SpscConsumer`]; Acquire-loaded by [`SpscProducer`].
    read_frame: AtomicUsize,
}

// SAFETY: `SpscProducer` and `SpscConsumer` hold exclusive write rights to
// `write_frame` and `read_frame` respectively, and only ever access disjoint
// frame ranges inside `buf` synchronized by Acquire/Release atomic indices.
unsafe impl Send for SpscRingInner {}
unsafe impl Sync for SpscRingInner {}

impl Drop for SpscRingInner {
    fn drop(&mut self) {
        let len = self.cap_frames * self.channels;
        unsafe {
            let _ = Box::from_raw(std::ptr::slice_from_raw_parts_mut(self.buf, len));
        }
    }
}

struct SpscProducer {
    inner: Arc<SpscRingInner>,
}

struct SpscConsumer {
    inner: Arc<SpscRingInner>,
}

fn spsc_ring_with_capacity_samples(
    min_samples: usize,
    channels: usize,
) -> (SpscProducer, SpscConsumer) {
    let ch = channels.max(1);
    let min_frames = min_samples.div_ceil(ch).max(1);
    let cap_frames = min_frames.next_power_of_two();
    let total_samples = cap_frames * ch;
    let boxed = vec![0.0_f32; total_samples].into_boxed_slice();
    let buf = Box::into_raw(boxed).cast::<f32>();
    let inner = Arc::new(SpscRingInner {
        buf,
        cap_frames,
        mask: cap_frames - 1,
        channels: ch,
        write_frame: AtomicUsize::new(0),
        read_frame: AtomicUsize::new(0),
    });
    (
        SpscProducer {
            inner: Arc::clone(&inner),
        },
        SpscConsumer { inner },
    )
}

impl SpscProducer {
    /// Push whole interleaved frames into the ring without blocking or allocating.
    /// When the ring is full, excess tail frames are dropped so already-queued
    /// contiguous PCM stays intact and latency remains bounded.
    fn push_slice(&mut self, data: &[f32]) -> usize {
        let ch = self.inner.channels;
        let in_frames = data.len() / ch;
        if in_frames == 0 {
            return 0;
        }
        let w = self.inner.write_frame.load(Ordering::Relaxed);
        let r = self.inner.read_frame.load(Ordering::Acquire);
        let used = w.wrapping_sub(r);
        let free = self.inner.cap_frames.saturating_sub(used);
        let frames_to_write = in_frames.min(free);
        if frames_to_write == 0 {
            return 0;
        }
        let start_frame = w & self.inner.mask;
        let first_frames = frames_to_write.min(self.inner.cap_frames - start_frame);
        let rest_frames = frames_to_write - first_frames;
        unsafe {
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                self.inner.buf.add(start_frame * ch),
                first_frames * ch,
            );
            if rest_frames > 0 {
                std::ptr::copy_nonoverlapping(
                    data.as_ptr().add(first_frames * ch),
                    self.inner.buf,
                    rest_frames * ch,
                );
            }
        }
        self.inner
            .write_frame
            .store(w.wrapping_add(frames_to_write), Ordering::Release);
        frames_to_write * ch
    }
}

impl SpscConsumer {
    /// Drain all currently available whole frames into `out` without blocking on the producer.
    fn drain_all_into(&mut self, out: &mut Vec<f32>) {
        let r = self.inner.read_frame.load(Ordering::Relaxed);
        let w = self.inner.write_frame.load(Ordering::Acquire);
        let avail_frames = w.wrapping_sub(r);
        if avail_frames == 0 {
            return;
        }
        let ch = self.inner.channels;
        let start_frame = r & self.inner.mask;
        let first_frames = avail_frames.min(self.inner.cap_frames - start_frame);
        let rest_frames = avail_frames - first_frames;
        out.reserve(avail_frames * ch);
        unsafe {
            let src = self.inner.buf.cast_const();
            out.extend_from_slice(std::slice::from_raw_parts(
                src.add(start_frame * ch),
                first_frames * ch,
            ));
            if rest_frames > 0 {
                out.extend_from_slice(std::slice::from_raw_parts(src, rest_frames * ch));
            }
        }
        self.inner
            .read_frame
            .store(r.wrapping_add(avail_frames), Ordering::Release);
    }

    /// Pop up to `out.len()` samples directly into `out`, zero-filling any tail underrun.
    fn pop_into_slice(&mut self, out: &mut [f32]) -> usize {
        let ch = self.inner.channels;
        let want_frames = out.len() / ch;
        let r = self.inner.read_frame.load(Ordering::Relaxed);
        let w = self.inner.write_frame.load(Ordering::Acquire);
        let avail_frames = w.wrapping_sub(r);
        let take_frames = avail_frames.min(want_frames);
        let take_samples = take_frames * ch;
        if take_frames > 0 {
            let start_frame = r & self.inner.mask;
            let first_frames = take_frames.min(self.inner.cap_frames - start_frame);
            let rest_frames = take_frames - first_frames;
            unsafe {
                let src = self.inner.buf.cast_const();
                std::ptr::copy_nonoverlapping(
                    src.add(start_frame * ch),
                    out.as_mut_ptr(),
                    first_frames * ch,
                );
                if rest_frames > 0 {
                    std::ptr::copy_nonoverlapping(
                        src,
                        out.as_mut_ptr().add(first_frames * ch),
                        rest_frames * ch,
                    );
                }
            }
            self.inner
                .read_frame
                .store(r.wrapping_add(take_frames), Ordering::Release);
        }
        if take_samples < out.len() {
            out[take_samples..].fill(0.0);
        }
        take_samples
    }
}

fn is_fatal_wasapi_error(err: &windows::core::Error) -> bool {
    let code = err.code();
    code == AUDCLNT_E_DEVICE_INVALIDATED || code == AUDCLNT_E_SERVICE_NOT_RUNNING
}

/// Returns `true` when `hr` indicates a wedged/invalidated audio endpoint
/// (`AUDCLNT_E_DEVICE_INVALIDATED = 0x88890004` or `AUDCLNT_E_SERVICE_NOT_RUNNING = 0x88890010`).
pub const fn is_invalidated_hresult(hr: i32) -> bool {
    hr == AUDCLNT_E_DEVICE_INVALIDATED.0 || hr == AUDCLNT_E_SERVICE_NOT_RUNNING.0
}

/// Lightweight shared-mode WASAPI health probe for a render endpoint.
///
/// Calls `IAudioClient::Initialize` with the endpoint's mix format and immediately
/// releases the client. Detects wedged virtual `usbip-win2` / `usbaudio.sys`
/// endpoints that still report `Status=OK` in `PnP` but reject every app with
/// `0x88890004` (`AUDCLNT_E_DEVICE_INVALIDATED`).
pub fn probe_render_endpoint_hresult(device_id: &str) -> Result<(), i32> {
    struct MixGuard(*mut WAVEFORMATEX);
    impl Drop for MixGuard {
        fn drop(&mut self) {
            unsafe { CoTaskMemFree(Some(self.0.cast())) };
        }
    }

    let _com = ComGuard::init_mta().map_err(|_| -1_i32)?;
    let (device, _) = open_endpoint(Some(device_id), eRender, eConsole).map_err(|_| -1_i32)?;
    let client: IAudioClient =
        unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|e| e.code().0)?;
    let mix_ptr = unsafe { client.GetMixFormat() }.map_err(|e| e.code().0)?;
    let _mix = MixGuard(mix_ptr);
    let init_res =
        unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 500_000, 0, mix_ptr, None) };
    init_res.map_err(|e| e.code().0)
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
    /// Only serializes concurrent external `&self` callers; the capture worker
    /// writes directly via [`SpscProducer`] with zero mutex contention.
    consumer: Mutex<SpscConsumer>,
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
        let (init_tx, init_rx) =
            mpsc::channel::<Result<(PcmFormat, String, SpscConsumer), AudioError>>();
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
                let _mmcss = MmcssGuard::enter_pro_audio();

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
                    let channels = usize::from(format.channels);
                    let cap_samples = ((format.sample_rate as usize * RING_CAPACITY_MS) / 1_000)
                        .saturating_mul(channels)
                        .max(channels * 480);
                    let (producer, consumer) =
                        spsc_ring_with_capacity_samples(cap_samples, channels);
                    Ok((client, capture, format, resolved_id, producer, consumer))
                })();

                let (client, capture, format, resolved_id, mut producer) = match init {
                    Ok((client, capture, format, resolved_id, producer, consumer)) => {
                        let _ = init_tx.send(Ok((format, resolved_id.clone(), consumer)));
                        (client, capture, format, resolved_id, producer)
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                let client_guard = ClientGuard { client };
                let channels = usize::from(format.channels);
                run_capture_loop(&capture, channels, &stop_worker, &mut producer);
                healthy_worker.store(false, Ordering::Release);
                let _ = (client_guard, resolved_id);
            })
            .map_err(|e| AudioError::Backend(format!("failed to spawn capture thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok((format, device_id, consumer))) => Ok(Self {
                format,
                device_id,
                consumer: Mutex::new(consumer),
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

    /// Lock-free drain against the capture worker thread.
    ///
    /// The internal `Mutex` only serializes concurrent external `&self` callers;
    /// the WASAPI capture thread never acquires it.
    pub fn drain_samples(&self, out: &mut Vec<f32>) {
        if let Ok(mut consumer) = self.consumer.lock() {
            consumer.drain_all_into(out);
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
    producer: &mut SpscProducer,
) {
    let timer = HighResTimer::new();
    let mut scratch = Vec::<f32>::with_capacity(2048);
    let mut consecutive_errors = 0u32;

    while !stop_worker.load(Ordering::Acquire) {
        let mut got_packet = false;
        let mut fatal = false;
        loop {
            let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(err) => {
                    if is_fatal_wasapi_error(&err) {
                        fatal = true;
                    } else {
                        consecutive_errors = consecutive_errors.saturating_add(1);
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
                if is_fatal_wasapi_error(&err) {
                    fatal = true;
                } else {
                    consecutive_errors = consecutive_errors.saturating_add(1);
                }
                break;
            }

            consecutive_errors = 0;
            let sample_count = (num_frames as usize).saturating_mul(channels);
            scratch.clear();
            scratch.resize(sample_count, 0.0);
            if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) == 0 && !data_ptr.is_null() {
                // Bulk copy little-endian IEEE f32 PCM samples instead of per-sample byte decoding.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        data_ptr,
                        scratch.as_mut_ptr().cast::<u8>(),
                        sample_count.saturating_mul(4),
                    );
                }
            }

            let release_res = unsafe { capture.ReleaseBuffer(num_frames) };
            if let Err(err) = release_res {
                if is_fatal_wasapi_error(&err) {
                    fatal = true;
                    break;
                }
                consecutive_errors = consecutive_errors.saturating_add(1);
            }

            producer.push_slice(&scratch);
            got_packet = true;
        }

        if fatal || consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
            break;
        }
        if !got_packet {
            timer.sleep(POLL_INTERVAL);
        }
    }
}

/// Dedicated MTA shared-mode render stream writing interleaved `f32` PCM to a
/// physical playback endpoint.
pub struct AudioRenderStream {
    format: PcmFormat,
    device_id: String,
    /// Only serializes concurrent external `&self` callers; the render worker
    /// reads directly via [`SpscConsumer`] with zero mutex contention.
    producer: Mutex<SpscProducer>,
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
        let (init_tx, init_rx) =
            mpsc::channel::<Result<(PcmFormat, String, SpscProducer), AudioError>>();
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
                let _mmcss = MmcssGuard::enter_pro_audio();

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
                    let channels = usize::from(format.channels);
                    let cap_samples = ((format.sample_rate as usize * RING_CAPACITY_MS) / 1_000)
                        .saturating_mul(channels)
                        .max(channels * 480);
                    let (producer, consumer) =
                        spsc_ring_with_capacity_samples(cap_samples, channels);
                    Ok((
                        client,
                        render,
                        buffer_frames,
                        format,
                        resolved_id,
                        producer,
                        consumer,
                    ))
                })();

                let (client, render, buffer_frames, format, resolved_id, mut consumer) = match init
                {
                    Ok((
                        client,
                        render,
                        buffer_frames,
                        format,
                        resolved_id,
                        producer,
                        consumer,
                    )) => {
                        let _ = init_tx.send(Ok((format, resolved_id.clone(), producer)));
                        (client, render, buffer_frames, format, resolved_id, consumer)
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                let client_guard = ClientGuard { client };
                let channels = usize::from(format.channels);
                let timer = HighResTimer::new();
                let mut consecutive_errors = 0u32;

                while !stop_worker.load(Ordering::Acquire) {
                    let padding = match unsafe { client_guard.client.GetCurrentPadding() } {
                        Ok(p) => p,
                        Err(err) => {
                            if is_fatal_wasapi_error(&err) {
                                break;
                            }
                            consecutive_errors = consecutive_errors.saturating_add(1);
                            if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                                break;
                            }
                            timer.sleep(POLL_INTERVAL);
                            continue;
                        }
                    };
                    let available_frames = buffer_frames.saturating_sub(padding);
                    if available_frames == 0 {
                        consecutive_errors = 0;
                        timer.sleep(POLL_INTERVAL);
                        continue;
                    }

                    let data_ptr = match unsafe { render.GetBuffer(available_frames) } {
                        Ok(p) => p,
                        Err(err) => {
                            if is_fatal_wasapi_error(&err) {
                                break;
                            }
                            consecutive_errors = consecutive_errors.saturating_add(1);
                            if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                                break;
                            }
                            timer.sleep(POLL_INTERVAL);
                            continue;
                        }
                    };

                    consecutive_errors = 0;
                    let sample_count = (available_frames as usize).saturating_mul(channels);
                    // Safe: WASAPI guarantees `f32`-aligned writable buffer for `WAVE_FORMAT_IEEE_FLOAT`.
                    #[allow(clippy::cast_ptr_alignment)]
                    let out = unsafe {
                        std::slice::from_raw_parts_mut(data_ptr.cast::<f32>(), sample_count)
                    };
                    consumer.pop_into_slice(out);

                    if let Err(err) = unsafe { render.ReleaseBuffer(available_frames, 0) } {
                        if is_fatal_wasapi_error(&err) {
                            break;
                        }
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                            break;
                        }
                    }
                    let _ = resolved_id;
                    timer.sleep(POLL_INTERVAL);
                }
                healthy_worker.store(false, Ordering::Release);
            })
            .map_err(|e| AudioError::Backend(format!("failed to spawn render thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok((format, device_id, producer))) => Ok(Self {
                format,
                device_id,
                producer: Mutex::new(producer),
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

    /// Lock-free enqueue against the render worker thread without allocating.
    /// Excess tail frames are dropped if the bounded SPSC ring is full.
    ///
    /// The internal `Mutex` only serializes concurrent external `&self` callers;
    /// the WASAPI render thread never acquires it.
    pub fn push_samples(&self, samples: &[f32]) -> Result<(), AudioError> {
        if !self.is_healthy() {
            return Err(AudioError::Backend("render stream invalidated".to_owned()));
        }
        if samples.is_empty() {
            return Ok(());
        }
        if let Ok(mut producer) = self.producer.lock() {
            producer.push_slice(samples);
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spsc_ring_round_trip_wraparound_and_underrun_silence() {
        let (mut prod, mut cons) = spsc_ring_with_capacity_samples(8, 2); // 4 stereo frames
        assert_eq!(prod.push_slice(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), 6);

        let mut out = [9.0_f32; 4];
        assert_eq!(cons.pop_into_slice(&mut out), 4);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);

        // Wrap around the end of the buffer.
        assert_eq!(prod.push_slice(&[7.0, 8.0, 9.0, 10.0, 11.0, 12.0]), 6);
        let mut drained = Vec::new();
        cons.drain_all_into(&mut drained);
        assert_eq!(drained, vec![5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0]);

        // Underrun fills tail with silence.
        let mut partial = [1.0_f32; 4];
        assert_eq!(prod.push_slice(&[42.0, -42.0]), 2);
        assert_eq!(cons.pop_into_slice(&mut partial), 2);
        assert_eq!(partial, [42.0, -42.0, 0.0, 0.0]);
    }

    #[test]
    fn spsc_ring_bounds_overflow_and_preserves_frame_alignment() {
        let (mut prod, mut cons) = spsc_ring_with_capacity_samples(4, 2); // 2 stereo frames = 4 samples
        assert_eq!(prod.push_slice(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), 4);
        let mut drained = Vec::new();
        cons.drain_all_into(&mut drained);
        assert_eq!(drained, vec![1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn spsc_ring_concurrent_producer_consumer_preserves_order() {
        let (mut prod, mut cons) = spsc_ring_with_capacity_samples(512, 2);
        let total_frames = 50_000usize;

        let writer = thread::spawn(move || {
            let mut next = 0usize;
            while next < total_frames {
                #[allow(clippy::cast_precision_loss)]
                let sample = next as f32;
                let frame = [sample, -sample];
                if prod.push_slice(&frame) == 2 {
                    next += 1;
                } else {
                    thread::yield_now();
                }
            }
        });

        let mut received = 0usize;
        let mut out = [0.0_f32; 2];
        while received < total_frames {
            if cons.pop_into_slice(&mut out) == 2 {
                #[allow(clippy::cast_precision_loss)]
                let expected = received as f32;
                assert_eq!(out, [expected, -expected]);
                received += 1;
            } else {
                thread::yield_now();
            }
        }
        writer.join().expect("producer thread panicked");
    }
}
