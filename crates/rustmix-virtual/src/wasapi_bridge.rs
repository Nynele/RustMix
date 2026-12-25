//! Windows WASAPI bidirectional bridge connecting virtual `RustMix` USB Audio
//! ring buffers to physical playback and microphone endpoints.
//!
//! - **Render path:** drains `Game`, `Chat`, `Media`, `Aux` rings → DSP/gain/`ChatMix`
//!   → shared-mode `IAudioRenderClient` on the selected physical output (skips
//!   `RustMix - *` virtual devices automatically to prevent feedback loops).
//! - **Capture path:** reads shared-mode `IAudioCaptureClient` on the selected
//!   physical microphone → optional `MicDspHook` + gain/mute → pushes PCM into
//!   `RustMix - Mic`'s ring buffer.

#[allow(unsafe_code)]
mod imp {
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::{
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, IAudioCaptureClient,
        IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
        WAVEFORMATEX, eCapture, eConsole, eMultimedia, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize, STGM_READ,
    };
    use windows::core::{PCWSTR, PWSTR};

    use crate::RustMixChannel;
    use crate::mixer::{
        BridgeControls, BridgeStats, ChannelDspHook, MicDspHook, mix_render_block,
        process_mic_block,
    };
    use crate::ring::{DEFAULT_SAMPLE_RATE, PcmRingBuffer};

    /// `WAVE_FORMAT_IEEE_FLOAT` (3).
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    /// Shared-mode buffer duration in 100-ns units (30 ms).
    const BUFFER_DURATION_100NS: i64 = 300_000;
    /// Render pump interval (5 ms) for responsive <20 ms latency.
    const RENDER_POLL_MS: u64 = 5;

    pub struct WasapiBridgeHandle {
        stop: Arc<AtomicBool>,
        stats: Arc<Mutex<BridgeStats>>,
        render_thread: Option<JoinHandle<()>>,
        mic_thread: Option<JoinHandle<()>>,
    }

    impl WasapiBridgeHandle {
        pub fn start(
            render_rings: [(RustMixChannel, PcmRingBuffer); 4],
            mic_ring: PcmRingBuffer,
            controls: BridgeControls,
            channel_dsp: Option<ChannelDspHook>,
            mic_dsp: Option<MicDspHook>,
        ) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let stats = Arc::new(Mutex::new(BridgeStats::default()));

            let r_stop = Arc::clone(&stop);
            let r_stats = Arc::clone(&stats);
            let r_controls = controls.clone();
            let render_thread = thread::Builder::new()
                .name("rustmix-virtual-render".to_owned())
                .spawn(move || {
                    render_loop(&render_rings, &r_controls, channel_dsp, &r_stop, &r_stats);
                })
                .ok();

            let m_stop = Arc::clone(&stop);
            let m_stats = Arc::clone(&stats);
            let mic_thread = thread::Builder::new()
                .name("rustmix-virtual-mic".to_owned())
                .spawn(move || {
                    mic_loop(&mic_ring, &controls, mic_dsp, &m_stop, &m_stats);
                })
                .ok();

            Self {
                stop,
                stats,
                render_thread,
                mic_thread,
            }
        }

        pub fn stats(&self) -> BridgeStats {
            self.stats
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }

        pub fn shutdown(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(h) = self.render_thread.take() {
                let _ = h.join();
            }
            if let Some(h) = self.mic_thread.take() {
                let _ = h.join();
            }
        }
    }

    impl Drop for WasapiBridgeHandle {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    const fn stereo_f32_48k_format() -> WAVEFORMATEX {
        let channels = 2u16;
        let bits = 32u16;
        let block_align = channels * (bits / 8);
        WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: channels,
            nSamplesPerSec: DEFAULT_SAMPLE_RATE,
            nAvgBytesPerSec: DEFAULT_SAMPLE_RATE * block_align as u32,
            nBlockAlign: block_align,
            wBitsPerSample: bits,
            cbSize: 0,
        }
    }

    fn is_rustmix_virtual(name: &str) -> bool {
        name.contains("RustMix - ")
    }

    fn device_id(device: &IMMDevice) -> String {
        unsafe { device.GetId() }.map_or_else(|_| String::new(), pwstr_to_string_and_free)
    }

    fn device_name(device: &IMMDevice) -> String {
        unsafe { device.OpenPropertyStore(STGM_READ) }
            .ok()
            .and_then(|store| unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.ok())
            .map(|prop| {
                let s = unsafe { prop.Anonymous.Anonymous.Anonymous.pwszVal.to_string() }
                    .unwrap_or_default();
                drop(prop);
                s
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| device_id(device))
    }

    fn pwstr_to_string_and_free(ptr: PWSTR) -> String {
        if ptr.0.is_null() {
            return String::new();
        }
        let s = unsafe { ptr.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
        s
    }

    fn resolve_physical_device(
        enumerator: &IMMDeviceEnumerator,
        flow: windows::Win32::Media::Audio::EDataFlow,
        requested_id: Option<&str>,
    ) -> Result<(IMMDevice, String, String), String> {
        // 1. Honor explicit user selection if active and not a RustMix virtual device.
        if let Some(id) = requested_id
            && !id.is_empty()
        {
            let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
            if let Ok(dev) = unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) } {
                let name = device_name(&dev);
                if !is_rustmix_virtual(&name) {
                    return Ok((dev, id.to_owned(), name));
                }
            }
        }

        // 2. Try default endpoint if it is not a RustMix virtual device.
        let role = if flow == eCapture {
            eConsole
        } else {
            eMultimedia
        };
        if let Ok(dev) = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) } {
            let name = device_name(&dev);
            if !is_rustmix_virtual(&name) {
                let id = device_id(&dev);
                return Ok((dev, id, name));
            }
        }

        // 3. Fallback: first active non-RustMix physical endpoint.
        let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }
            .map_err(|e| format!("EnumAudioEndpoints: {e}"))?;
        let count = unsafe { collection.GetCount() }.map_err(|e| format!("GetCount: {e}"))?;
        for i in 0..count {
            if let Ok(dev) = unsafe { collection.Item(i) } {
                let name = device_name(&dev);
                if !is_rustmix_virtual(&name) {
                    let id = device_id(&dev);
                    return Ok((dev, id, name));
                }
            }
        }

        Err("no active non-RustMix physical audio endpoint found".to_owned())
    }

    fn init_com() -> Result<bool, String> {
        const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32.cast_signed();
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(true)
        } else if hr.0 == RPC_E_CHANGED_MODE {
            Ok(false)
        } else {
            Err(format!("CoInitializeEx failed: {hr:?}"))
        }
    }

    #[allow(clippy::too_many_lines)]
    fn render_loop(
        render_rings: &[(RustMixChannel, PcmRingBuffer); 4],
        controls: &BridgeControls,
        mut channel_dsp: Option<ChannelDspHook>,
        stop: &Arc<AtomicBool>,
        stats: &Arc<Mutex<BridgeStats>>,
    ) {
        let com_init = match init_com() {
            Ok(v) => v,
            Err(err) => {
                set_render_error(stats, err);
                return;
            }
        };

        let enumerator: IMMDeviceEnumerator =
            match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                Ok(e) => e,
                Err(err) => {
                    set_render_error(stats, format!("CoCreateInstance: {err}"));
                    if com_init {
                        unsafe { CoUninitialize() };
                    }
                    return;
                }
            };

        let mut raw_scratch = Vec::with_capacity(4096);
        let mut ch_scratch = Vec::with_capacity(2048);
        let mut mix_out = Vec::with_capacity(2048);
        let fmt = stereo_f32_48k_format();
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

        while !stop.load(Ordering::Relaxed) {
            let ctrl = controls.snapshot();
            let (dev, active_id, active_name) = match resolve_physical_device(
                &enumerator,
                eRender,
                ctrl.output_device_id.as_deref(),
            ) {
                Ok(v) => v,
                Err(err) => {
                    set_render_error(stats, err);
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };

            let client: IAudioClient = match unsafe { dev.Activate(CLSCTX_ALL, None) } {
                Ok(c) => c,
                Err(err) => {
                    set_render_error(stats, format!("Activate(render): {err}"));
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };

            if let Err(err) = unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    BUFFER_DURATION_100NS,
                    0,
                    &raw const fmt,
                    None,
                )
            } {
                set_render_error(stats, format!("Initialize(render): {err}"));
                thread::sleep(Duration::from_millis(500));
                continue;
            }

            let buffer_frames = match unsafe { client.GetBufferSize() } {
                Ok(n) => n,
                Err(err) => {
                    set_render_error(stats, format!("GetBufferSize(render): {err}"));
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };

            let render_client: IAudioRenderClient = match unsafe { client.GetService() } {
                Ok(s) => s,
                Err(err) => {
                    set_render_error(stats, format!("GetService(IAudioRenderClient): {err}"));
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };

            if let Err(err) = unsafe { client.Start() } {
                set_render_error(stats, format!("Start(render): {err}"));
                thread::sleep(Duration::from_millis(500));
                continue;
            }

            {
                let mut st = stats
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                st.render_running = true;
                st.render_device_name = Some(active_name);
                st.last_render_error = None;
            }

            while !stop.load(Ordering::Relaxed) {
                let latest = controls.snapshot();
                if latest
                    .output_device_id
                    .as_deref()
                    .is_some_and(|id| !id.is_empty() && id != active_id)
                {
                    break;
                }

                let padding = match unsafe { client.GetCurrentPadding() } {
                    Ok(p) => p,
                    Err(err) => {
                        set_render_error(stats, format!("GetCurrentPadding: {err}"));
                        break;
                    }
                };
                let frames_to_write = buffer_frames.saturating_sub(padding);
                if frames_to_write == 0 {
                    thread::sleep(Duration::from_millis(RENDER_POLL_MS));
                    continue;
                }

                let data_ptr = match unsafe { render_client.GetBuffer(frames_to_write) } {
                    Ok(p) => p,
                    Err(err) => {
                        set_render_error(stats, format!("GetBuffer(render): {err}"));
                        break;
                    }
                };

                mix_render_block(
                    render_rings,
                    &latest,
                    channel_dsp.as_mut(),
                    frames_to_write as usize,
                    &mut raw_scratch,
                    &mut ch_scratch,
                    &mut mix_out,
                );

                // Safe: WASAPI guarantees `f32`-aligned buffer for `WAVE_FORMAT_IEEE_FLOAT`.
                #[allow(clippy::cast_ptr_alignment)]
                unsafe {
                    let dst = data_ptr.cast::<f32>();
                    ptr::copy_nonoverlapping(mix_out.as_ptr(), dst, mix_out.len());
                }

                if let Err(err) = unsafe { render_client.ReleaseBuffer(frames_to_write, 0) } {
                    set_render_error(stats, format!("ReleaseBuffer(render): {err}"));
                    break;
                }

                {
                    let mut st = stats
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    st.render_frames_written = st
                        .render_frames_written
                        .saturating_add(u64::from(frames_to_write));
                }

                thread::sleep(Duration::from_millis(RENDER_POLL_MS));
            }

            let _ = unsafe { client.Stop() };
            let mut st = stats
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.render_running = false;
        }

        if com_init {
            unsafe { CoUninitialize() };
        }
    }

    #[allow(clippy::too_many_lines)]
    fn mic_loop(
        mic_ring: &PcmRingBuffer,
        controls: &BridgeControls,
        mut mic_dsp: Option<MicDspHook>,
        stop: &Arc<AtomicBool>,
        stats: &Arc<Mutex<BridgeStats>>,
    ) {
        let com_init = match init_com() {
            Ok(v) => v,
            Err(err) => {
                set_mic_error(stats, err);
                return;
            }
        };

        let enumerator: IMMDeviceEnumerator =
            match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                Ok(e) => e,
                Err(err) => {
                    set_mic_error(stats, format!("CoCreateInstance: {err}"));
                    if com_init {
                        unsafe { CoUninitialize() };
                    }
                    return;
                }
            };

        let fmt = stereo_f32_48k_format();
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let mut capture_scratch = Vec::with_capacity(2048);
        let mut pcm_out = Vec::with_capacity(4096);

        while !stop.load(Ordering::Relaxed) {
            let ctrl = controls.snapshot();
            let (dev, active_id, active_name) =
                match resolve_physical_device(&enumerator, eCapture, ctrl.mic_device_id.as_deref())
                {
                    Ok(v) => v,
                    Err(err) => {
                        set_mic_error(stats, err);
                        thread::sleep(Duration::from_millis(500));
                        continue;
                    }
                };

            let client: IAudioClient = match unsafe { dev.Activate(CLSCTX_ALL, None) } {
                Ok(c) => c,
                Err(err) => {
                    set_mic_error(stats, format!("Activate(mic): {err}"));
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };

            if let Err(err) = unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    BUFFER_DURATION_100NS,
                    0,
                    &raw const fmt,
                    None,
                )
            } {
                set_mic_error(stats, format!("Initialize(mic): {err}"));
                thread::sleep(Duration::from_millis(500));
                continue;
            }

            let capture_client: IAudioCaptureClient = match unsafe { client.GetService() } {
                Ok(s) => s,
                Err(err) => {
                    set_mic_error(stats, format!("GetService(IAudioCaptureClient): {err}"));
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };

            if let Err(err) = unsafe { client.Start() } {
                set_mic_error(stats, format!("Start(mic): {err}"));
                thread::sleep(Duration::from_millis(500));
                continue;
            }

            {
                let mut st = stats
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                st.mic_running = true;
                st.mic_device_name = Some(active_name);
                st.last_mic_error = None;
            }

            while !stop.load(Ordering::Relaxed) {
                let latest = controls.snapshot();
                if latest
                    .mic_device_id
                    .as_deref()
                    .is_some_and(|id| !id.is_empty() && id != active_id)
                {
                    break;
                }

                let mut packet_len = match unsafe { capture_client.GetNextPacketSize() } {
                    Ok(n) => n,
                    Err(err) => {
                        set_mic_error(stats, format!("GetNextPacketSize: {err}"));
                        break;
                    }
                };

                while packet_len > 0 && !stop.load(Ordering::Relaxed) {
                    let mut data_ptr: *mut u8 = ptr::null_mut();
                    let mut num_frames = 0u32;
                    let mut buf_flags = 0u32;
                    if let Err(err) = unsafe {
                        capture_client.GetBuffer(
                            &raw mut data_ptr,
                            &raw mut num_frames,
                            &raw mut buf_flags,
                            None,
                            None,
                        )
                    } {
                        set_mic_error(stats, format!("GetBuffer(mic): {err}"));
                        break;
                    }

                    let sample_count = num_frames as usize * 2;
                    capture_scratch.clear();
                    // AUDCLNT_BUFFERFLAGS_SILENT == 2
                    if (buf_flags & 2) != 0 || data_ptr.is_null() {
                        capture_scratch.resize(sample_count, 0.0);
                    } else {
                        #[allow(clippy::cast_ptr_alignment)]
                        let slice = unsafe {
                            std::slice::from_raw_parts(data_ptr.cast::<f32>(), sample_count)
                        };
                        capture_scratch.extend_from_slice(slice);
                    }

                    let _ = unsafe { capture_client.ReleaseBuffer(num_frames) };

                    process_mic_block(
                        mic_ring,
                        &latest,
                        mic_dsp.as_mut(),
                        &mut capture_scratch,
                        &mut pcm_out,
                    );

                    {
                        let mut st = stats
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        st.mic_frames_pushed =
                            st.mic_frames_pushed.saturating_add(u64::from(num_frames));
                    }

                    packet_len = unsafe { capture_client.GetNextPacketSize() }.unwrap_or(0);
                }

                thread::sleep(Duration::from_millis(RENDER_POLL_MS));
            }

            let _ = unsafe { client.Stop() };
            let mut st = stats
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.mic_running = false;
        }

        if com_init {
            unsafe { CoUninitialize() };
        }
    }

    fn set_render_error(stats: &Arc<Mutex<BridgeStats>>, msg: String) {
        let mut st = stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.render_errors = st.render_errors.saturating_add(1);
        st.last_render_error = Some(msg);
    }

    fn set_mic_error(stats: &Arc<Mutex<BridgeStats>>, msg: String) {
        let mut st = stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.mic_errors = st.mic_errors.saturating_add(1);
        st.last_mic_error = Some(msg);
    }
}

#[cfg(windows)]
pub use imp::WasapiBridgeHandle;

#[cfg(not(windows))]
mod stub {
    use crate::RustMixChannel;
    use crate::mixer::{BridgeControls, BridgeStats, ChannelDspHook, MicDspHook};
    use crate::ring::PcmRingBuffer;

    /// Non-Windows stub handle (no WASAPI audio bridge on this platform).
    pub struct WasapiBridgeHandle;

    impl WasapiBridgeHandle {
        pub fn start(
            _render_rings: [(RustMixChannel, PcmRingBuffer); 4],
            _mic_ring: PcmRingBuffer,
            _controls: BridgeControls,
            _channel_dsp: Option<ChannelDspHook>,
            _mic_dsp: Option<MicDspHook>,
        ) -> Self {
            Self
        }

        pub fn stats(&self) -> BridgeStats {
            BridgeStats::default()
        }

        pub const fn shutdown(&mut self) {}
    }
}

#[cfg(not(windows))]
pub use stub::WasapiBridgeHandle;
