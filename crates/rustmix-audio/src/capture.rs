//! Microphone capture abstraction and Windows WASAPI backend (RMX-6).
//!
//! Provides:
//! - Safe enumeration of active capture endpoints (`IMMDeviceEnumerator` / `eCapture`)
//! - Device selection (default or explicit endpoint ID)
//! - Shared-mode WASAPI audio capture yielding mono `f32` samples
//! - Mute state and peak level tracking
//! - Local playback helper for auditioning the processed `TEST` recording
//!
//! Phase 2 note (RMX-1): sending the processed microphone stream to other apps
//! (e.g. Discord, games) requires a signed virtual microphone driver. This
//! module intentionally avoids simulating virtual-mic output.

use crate::AudioError;

/// Metadata for a physical capture endpoint (microphone / line-in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Active capture stream format reported by the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

/// Instantaneous microphone level snapshot computed from a captured mono buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureLevel {
    pub peak: f32,
    pub rms: f32,
    pub peak_db: f32,
    pub rms_db: f32,
}

const MIN_LEVEL_DB: f32 = -96.0;

fn amp_to_db(amplitude: f32) -> f32 {
    if amplitude <= 0.0 {
        MIN_LEVEL_DB
    } else {
        (20.0 * amplitude.log10()).max(MIN_LEVEL_DB)
    }
}

impl CaptureLevel {
    /// Measure peak and RMS level of a slice of mono `f32` samples.
    #[allow(clippy::cast_precision_loss)]
    pub fn from_samples(samples: &[f32]) -> Self {
        if samples.is_empty() {
            return Self {
                peak: 0.0,
                rms: 0.0,
                peak_db: MIN_LEVEL_DB,
                rms_db: MIN_LEVEL_DB,
            };
        }
        let mut peak = 0.0_f32;
        let mut sq_sum = 0.0_f32;
        for &s in samples {
            peak = peak.max(s.abs());
            sq_sum = s.mul_add(s, sq_sum);
        }
        let rms = (sq_sum / samples.len() as f32).sqrt();
        Self {
            peak,
            rms,
            peak_db: amp_to_db(peak),
            rms_db: amp_to_db(rms),
        }
    }
}

/// Safe trait for platform microphone capture.
pub trait CaptureBackend {
    /// Enumerate all active capture devices.
    fn list_capture_devices(&self) -> Result<Vec<CaptureDevice>, AudioError>;

    /// Select a capture device by endpoint ID (`None` picks the system default).
    fn select_capture_device(&mut self, device_id: Option<&str>) -> Result<(), AudioError>;

    /// Currently selected device ID (`None` means system default).
    fn selected_device_id(&self) -> Option<&str>;

    /// Start capturing audio from the selected device.
    fn start_capture(&mut self) -> Result<CaptureFormat, AudioError>;

    /// Stop the active capture stream.
    fn stop_capture(&mut self);

    /// Whether capture is currently active.
    fn is_capturing(&self) -> bool;

    /// Set microphone mute state.
    fn set_muted(&mut self, muted: bool);

    /// Current microphone mute state.
    fn is_muted(&self) -> bool;

    /// Read available mono `f32` samples into `out`, returning the sample count read.
    fn read_samples(&mut self, out: &mut [f32]) -> Result<usize, AudioError>;
}

/// Non-Windows / test stub implementation of [`CaptureBackend`].
#[derive(Debug, Default)]
pub struct StubCaptureBackend {
    selected_device_id: Option<String>,
    capturing: bool,
    muted: bool,
}

impl CaptureBackend for StubCaptureBackend {
    fn list_capture_devices(&self) -> Result<Vec<CaptureDevice>, AudioError> {
        Ok(Vec::new())
    }

    fn select_capture_device(&mut self, device_id: Option<&str>) -> Result<(), AudioError> {
        self.selected_device_id = device_id.map(str::to_owned);
        Ok(())
    }

    fn selected_device_id(&self) -> Option<&str> {
        self.selected_device_id.as_deref()
    }

    fn start_capture(&mut self) -> Result<CaptureFormat, AudioError> {
        self.capturing = true;
        Ok(CaptureFormat {
            sample_rate: 48_000,
            channels: 1,
        })
    }

    fn stop_capture(&mut self) {
        self.capturing = false;
    }

    fn is_capturing(&self) -> bool {
        self.capturing
    }

    fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    fn is_muted(&self) -> bool {
        self.muted
    }

    fn read_samples(&mut self, _out: &mut [f32]) -> Result<usize, AudioError> {
        Ok(0)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod wasapi_capture {
    use std::ptr;

    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, IAudioCaptureClient, IAudioClient,
        IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
        WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize, STGM_READ,
    };
    use windows::core::PCWSTR;

    use super::{AudioError, CaptureBackend, CaptureDevice, CaptureFormat};

    const WAVE_FORMAT_PCM: u16 = 1;
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
    // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: {00000003-0000-0010-8000-00aa00389b71}
    const IEEE_FLOAT_SUBFORMAT_DATA1: u32 = 0x0000_0003;
    const BUFFER_DURATION_100NS: i64 = 1_000_000; // 100 ms

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init() -> Result<Self, AudioError> {
            // S_OK (0) or S_FALSE (1) means COM is initialized on this thread.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_ok() {
                Ok(Self {
                    should_uninit: true,
                })
            } else if hr.0 == windows::Win32::Foundation::RPC_E_CHANGED_MODE.0 {
                // Already initialized in STA mode; safe to continue without uninitializing.
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(AudioError::Backend(format!(
                    "CoInitializeEx failed: {hr:?}"
                )))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    #[derive(Debug, Clone, Copy)]
    enum SampleEncoding {
        Float32,
        Int16,
    }

    struct ActiveStream {
        audio_client: IAudioClient,
        capture_client: IAudioCaptureClient,
        channels: u16,
        encoding: SampleEncoding,
    }

    /// Windows WASAPI shared-mode microphone capture backend.
    pub struct WasapiCaptureBackend {
        _com: ComGuard,
        selected_device_id: Option<String>,
        muted: bool,
        stream: Option<ActiveStream>,
    }

    impl WasapiCaptureBackend {
        /// Initialize COM and construct a new WASAPI capture backend.
        pub fn new() -> Result<Self, AudioError> {
            Ok(Self {
                _com: ComGuard::init()?,
                selected_device_id: None,
                muted: false,
                stream: None,
            })
        }

        fn create_enumerator() -> Result<IMMDeviceEnumerator, AudioError> {
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| AudioError::Backend(format!("MMDeviceEnumerator failed: {e}")))
        }

        fn device_id(device: &IMMDevice) -> Result<String, AudioError> {
            let pwstr = unsafe { device.GetId() }
                .map_err(|e| AudioError::Backend(format!("IMMDevice::GetId failed: {e}")))?;
            let id = unsafe { pwstr.to_string() }
                .map_err(|e| AudioError::Backend(format!("invalid device id UTF-16: {e}")))?;
            unsafe { CoTaskMemFree(Some(pwstr.0.cast())) };
            Ok(id)
        }

        fn device_friendly_name(device: &IMMDevice) -> String {
            let Ok(store) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
                return "Unknown Microphone".to_owned();
            };
            let Ok(prop) = (unsafe { store.GetValue(&PKEY_Device_FriendlyName) }) else {
                return "Unknown Microphone".to_owned();
            };
            let Ok(pwstr) = (unsafe { PropVariantToStringAlloc(&raw const prop) }) else {
                return "Unknown Microphone".to_owned();
            };
            let name = unsafe { pwstr.to_string() }.unwrap_or_else(|_| "Unknown Microphone".into());
            unsafe { CoTaskMemFree(Some(pwstr.0.cast())) };
            name
        }

        fn detect_encoding(format: *const WAVEFORMATEX) -> Result<SampleEncoding, AudioError> {
            let fmt = unsafe { &*format };
            let tag = fmt.wFormatTag;
            let bits = fmt.wBitsPerSample;

            if tag == WAVE_FORMAT_IEEE_FLOAT && bits == 32 {
                return Ok(SampleEncoding::Float32);
            }
            if tag == WAVE_FORMAT_PCM && bits == 16 {
                return Ok(SampleEncoding::Int16);
            }
            if tag == WAVE_FORMAT_EXTENSIBLE && bits == 32 {
                let ext = unsafe { &*(format.cast::<WAVEFORMATEXTENSIBLE>()) };
                if ext.SubFormat.data1 == IEEE_FLOAT_SUBFORMAT_DATA1 {
                    return Ok(SampleEncoding::Float32);
                }
            }
            Err(AudioError::Backend(format!(
                "unsupported WASAPI capture format: tag={tag:#x}, bits={bits}"
            )))
        }
    }

    impl Drop for WasapiCaptureBackend {
        fn drop(&mut self) {
            self.stop_capture();
        }
    }

    impl CaptureBackend for WasapiCaptureBackend {
        fn list_capture_devices(&self) -> Result<Vec<CaptureDevice>, AudioError> {
            let enumerator = Self::create_enumerator()?;
            let default_id = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) }
                .ok()
                .and_then(|d| Self::device_id(&d).ok());

            let collection = unsafe {
                enumerator
                    .EnumAudioEndpoints(eCapture, windows::Win32::Media::Audio::DEVICE_STATE_ACTIVE)
            }
            .map_err(|e| AudioError::Backend(format!("EnumAudioEndpoints failed: {e}")))?;

            let count = unsafe { collection.GetCount() }
                .map_err(|e| AudioError::Backend(format!("GetCount failed: {e}")))?;

            let mut devices = Vec::with_capacity(count as usize);
            for i in 0..count {
                let device = unsafe { collection.Item(i) }
                    .map_err(|e| AudioError::Backend(format!("Item({i}) failed: {e}")))?;
                let id = Self::device_id(&device)?;
                let name = Self::device_friendly_name(&device);
                let is_default = default_id.as_deref() == Some(id.as_str());
                devices.push(CaptureDevice {
                    id,
                    name,
                    is_default,
                });
            }
            Ok(devices)
        }

        fn select_capture_device(&mut self, device_id: Option<&str>) -> Result<(), AudioError> {
            let was_capturing = self.is_capturing();
            if was_capturing {
                self.stop_capture();
            }
            self.selected_device_id = device_id.map(str::to_owned);
            if was_capturing {
                let _ = self.start_capture()?;
            }
            Ok(())
        }

        fn selected_device_id(&self) -> Option<&str> {
            self.selected_device_id.as_deref()
        }

        fn start_capture(&mut self) -> Result<CaptureFormat, AudioError> {
            self.stop_capture();

            let enumerator = Self::create_enumerator()?;
            let device = if let Some(ref id) = self.selected_device_id {
                let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
                unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }
                    .map_err(|e| AudioError::Backend(format!("GetDevice({id}) failed: {e}")))?
            } else {
                unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) }.map_err(|e| {
                    AudioError::Backend(format!("default capture endpoint failed: {e}"))
                })?
            };

            let audio_client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
                .map_err(|e| AudioError::Backend(format!("Activate(IAudioClient) failed: {e}")))?;

            let mix_format = unsafe { audio_client.GetMixFormat() }
                .map_err(|e| AudioError::Backend(format!("GetMixFormat failed: {e}")))?;

            let (channels, sample_rate, encoding) = {
                let fmt = unsafe { &*mix_format };
                let enc = Self::detect_encoding(mix_format);
                let result = (fmt.nChannels, fmt.nSamplesPerSec, enc);
                unsafe { CoTaskMemFree(Some(mix_format.cast())) };
                (result.0, result.1, result.2?)
            };

            let mix_format_init = unsafe { audio_client.GetMixFormat() }
                .map_err(|e| AudioError::Backend(format!("GetMixFormat failed: {e}")))?;
            let init_res = unsafe {
                audio_client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    0,
                    BUFFER_DURATION_100NS,
                    0,
                    mix_format_init,
                    None,
                )
            };
            unsafe { CoTaskMemFree(Some(mix_format_init.cast())) };
            init_res.map_err(|e| AudioError::Backend(format!("IAudioClient::Initialize: {e}")))?;

            let capture_client: IAudioCaptureClient = unsafe { audio_client.GetService() }
                .map_err(|e| AudioError::Backend(format!("GetService(capture) failed: {e}")))?;

            unsafe { audio_client.Start() }
                .map_err(|e| AudioError::Backend(format!("IAudioClient::Start failed: {e}")))?;

            self.stream = Some(ActiveStream {
                audio_client,
                capture_client,
                channels: channels.max(1),
                encoding,
            });

            Ok(CaptureFormat {
                sample_rate,
                channels: channels.max(1),
            })
        }

        fn stop_capture(&mut self) {
            if let Some(stream) = self.stream.take() {
                let _ = unsafe { stream.audio_client.Stop() };
            }
        }

        fn is_capturing(&self) -> bool {
            self.stream.is_some()
        }

        fn set_muted(&mut self, muted: bool) {
            self.muted = muted;
        }

        fn is_muted(&self) -> bool {
            self.muted
        }

        #[allow(
            clippy::cast_ptr_alignment,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        fn read_samples(&mut self, out: &mut [f32]) -> Result<usize, AudioError> {
            let Some(ref stream) = self.stream else {
                return Ok(0);
            };
            if out.is_empty() {
                return Ok(0);
            }

            let mut written = 0_usize;
            let channels = stream.channels as usize;

            while written < out.len() {
                let packet_frames = unsafe { stream.capture_client.GetNextPacketSize() }
                    .map_err(|e| AudioError::Backend(format!("GetNextPacketSize failed: {e}")))?;
                if packet_frames == 0 {
                    break;
                }

                let mut data_ptr = ptr::null_mut();
                let mut frames_available = 0_u32;
                let mut flags = 0_u32;

                unsafe {
                    stream.capture_client.GetBuffer(
                        &raw mut data_ptr,
                        &raw mut frames_available,
                        &raw mut flags,
                        None,
                        None,
                    )
                }
                .map_err(|e| AudioError::Backend(format!("GetBuffer failed: {e}")))?;

                let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                let frames_to_copy = (frames_available as usize).min(out.len() - written);

                if is_silent || self.muted || data_ptr.is_null() {
                    out[written..written + frames_to_copy].fill(0.0);
                } else {
                    match stream.encoding {
                        SampleEncoding::Float32 => {
                            let src = unsafe {
                                std::slice::from_raw_parts(
                                    data_ptr.cast::<f32>(),
                                    frames_available as usize * channels,
                                )
                            };
                            for (i, dst) in out[written..written + frames_to_copy]
                                .iter_mut()
                                .enumerate()
                            {
                                let base = i * channels;
                                let sum: f32 = src[base..base + channels].iter().sum();
                                *dst = sum / channels as f32;
                            }
                        }
                        SampleEncoding::Int16 => {
                            let src = unsafe {
                                std::slice::from_raw_parts(
                                    data_ptr.cast::<i16>(),
                                    frames_available as usize * channels,
                                )
                            };
                            for (i, dst) in out[written..written + frames_to_copy]
                                .iter_mut()
                                .enumerate()
                            {
                                let base = i * channels;
                                let sum: f32 = src[base..base + channels]
                                    .iter()
                                    .map(|&s| f32::from(s) / 32_768.0)
                                    .sum();
                                *dst = sum / channels as f32;
                            }
                        }
                    }
                }

                written += frames_to_copy;
                unsafe { stream.capture_client.ReleaseBuffer(frames_available) }
                    .map_err(|e| AudioError::Backend(format!("ReleaseBuffer failed: {e}")))?;
            }

            Ok(written)
        }
    }

    /// Play back a mono `f32` buffer on the default Windows playback device
    /// (used for auditioning the processed microphone **TEST** recording).
    #[allow(
        clippy::cast_ptr_alignment,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    pub fn play_mono_test_buffer(samples: &[f32], sample_rate: u32) -> Result<(), AudioError> {
        if samples.is_empty() {
            return Ok(());
        }
        let _com = ComGuard::init()?;
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| AudioError::Backend(format!("MMDeviceEnumerator failed: {e}")))?;

        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(|e| AudioError::Backend(format!("default render endpoint failed: {e}")))?;

        let audio_client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| AudioError::Backend(format!("Activate(render) failed: {e}")))?;

        let mix_format = unsafe { audio_client.GetMixFormat() }
            .map_err(|e| AudioError::Backend(format!("GetMixFormat(render) failed: {e}")))?;

        let (channels, device_sr, encoding) = {
            let fmt = unsafe { &*mix_format };
            let enc = WasapiCaptureBackend::detect_encoding(mix_format);
            let info = (fmt.nChannels.max(1) as usize, fmt.nSamplesPerSec, enc);
            let init_res = unsafe {
                audio_client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    0,
                    BUFFER_DURATION_100NS,
                    0,
                    mix_format,
                    None,
                )
            };
            unsafe { CoTaskMemFree(Some(mix_format.cast())) };
            init_res.map_err(|e| AudioError::Backend(format!("Initialize(render) failed: {e}")))?;
            (info.0, info.1, info.2?)
        };

        let buffer_frames = unsafe { audio_client.GetBufferSize() }
            .map_err(|e| AudioError::Backend(format!("GetBufferSize failed: {e}")))?
            as usize;

        let render_client: IAudioRenderClient = unsafe { audio_client.GetService() }
            .map_err(|e| AudioError::Backend(format!("GetService(render) failed: {e}")))?;

        unsafe { audio_client.Start() }
            .map_err(|e| AudioError::Backend(format!("Start(render) failed: {e}")))?;

        #[allow(clippy::cast_precision_loss)]
        let step = if sample_rate > 0 {
            f64::from(sample_rate) / f64::from(device_sr.max(1))
        } else {
            1.0
        };
        let total_out_frames = ((samples.len() as f64 / step).ceil() as usize).max(1);
        let mut out_pos = 0_usize;

        while out_pos < total_out_frames {
            let padding = unsafe { audio_client.GetCurrentPadding() }
                .map_err(|e| AudioError::Backend(format!("GetCurrentPadding failed: {e}")))?
                as usize;
            let available = buffer_frames.saturating_sub(padding);
            if available == 0 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            let frames_to_write = available.min(total_out_frames - out_pos);
            let dst_ptr = unsafe { render_client.GetBuffer(frames_to_write as u32) }
                .map_err(|e| AudioError::Backend(format!("render GetBuffer failed: {e}")))?;

            match encoding {
                SampleEncoding::Float32 => {
                    let dst = unsafe {
                        std::slice::from_raw_parts_mut(
                            dst_ptr.cast::<f32>(),
                            frames_to_write * channels,
                        )
                    };
                    for i in 0..frames_to_write {
                        let src_idx = (((out_pos + i) as f64 * step) as usize)
                            .min(samples.len().saturating_sub(1));
                        let v = samples[src_idx];
                        let base = i * channels;
                        dst[base..base + channels].fill(v);
                    }
                }
                SampleEncoding::Int16 => {
                    let dst = unsafe {
                        std::slice::from_raw_parts_mut(
                            dst_ptr.cast::<i16>(),
                            frames_to_write * channels,
                        )
                    };
                    for i in 0..frames_to_write {
                        let src_idx = (((out_pos + i) as f64 * step) as usize)
                            .min(samples.len().saturating_sub(1));
                        #[allow(clippy::cast_possible_truncation)]
                        let v = (samples[src_idx].clamp(-1.0, 1.0) * 32_767.0) as i16;
                        let base = i * channels;
                        dst[base..base + channels].fill(v);
                    }
                }
            }

            unsafe { render_client.ReleaseBuffer(frames_to_write as u32, 0) }
                .map_err(|e| AudioError::Backend(format!("render ReleaseBuffer failed: {e}")))?;
            out_pos += frames_to_write;
        }

        // Wait briefly for the remaining queued audio to finish playing out.
        std::thread::sleep(std::time::Duration::from_millis(60));
        let _ = unsafe { audio_client.Stop() };
        Ok(())
    }
}

#[cfg(windows)]
pub use wasapi_capture::{WasapiCaptureBackend, play_mono_test_buffer};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_level_measures_silence_and_signal() {
        let silent = CaptureLevel::from_samples(&[0.0_f32; 64]);
        assert!(silent.peak.abs() < f32::EPSILON);
        assert!((silent.peak_db - MIN_LEVEL_DB).abs() < f32::EPSILON);

        let loud = CaptureLevel::from_samples(&[0.5_f32, -0.5, 0.5, -0.5]);
        assert!((loud.peak - 0.5).abs() < f32::EPSILON);
        assert!((loud.rms - 0.5).abs() < f32::EPSILON);
        assert!(loud.peak_db > -7.0 && loud.peak_db < -5.5);
    }

    #[test]
    fn stub_capture_tracks_state() {
        let mut backend = StubCaptureBackend::default();
        assert!(!backend.is_capturing());
        assert!(!backend.is_muted());
        backend
            .select_capture_device(Some("mic-1"))
            .expect("select");
        assert_eq!(backend.selected_device_id(), Some("mic-1"));
        let fmt = backend.start_capture().expect("start");
        assert_eq!(fmt.sample_rate, 48_000);
        assert!(backend.is_capturing());
        backend.set_muted(true);
        assert!(backend.is_muted());
        let mut buf = [0.0_f32; 64];
        assert_eq!(backend.read_samples(&mut buf).expect("read"), 0);
        backend.stop_capture();
        assert!(!backend.is_capturing());
    }
}
