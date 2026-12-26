//! Windows audio adapter for `RustMix`.
//!
//! This crate isolates all WASAPI / Core Audio COM interop behind safe traits
//! and domain types so the rest of the workspace stays platform-agnostic.
//!
//! - RMX-3: WASAPI per-application session enumeration, volume/mute control,
//!   and live session/volume notifications.
//! - RMX-4: Per-app routing adapter (follow-up).
//! - RMX-6: Microphone capture, level metering, and mute.

pub mod capture;

pub use capture::{CaptureBackend, CaptureDevice, CaptureFormat, CaptureLevel, StubCaptureBackend};
#[cfg(windows)]
pub use capture::{WasapiCaptureBackend, play_mono_test_buffer};

use rustmix_core::ChannelId;
use thiserror::Error;

/// Errors returned by audio backends.
#[derive(Debug, Error)]
pub enum AudioError {
    #[error("audio backend is not implemented on this platform yet")]
    Unimplemented,
    #[error("audio session not found: {0}")]
    NotFound(String),
    #[error("audio operation failed: {0}")]
    Backend(String),
}

/// Direction/role of a physical audio endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioDeviceKind {
    Playback,
    Capture,
}

/// Snapshot of a physical playback or capture endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Snapshot of an active per-app audio session.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioSession {
    pub id: String,
    pub pid: u32,
    pub app_path: String,
    pub display_name: String,
    pub volume: f32,
    pub muted: bool,
    pub channel: Option<ChannelId>,
}

/// Live events emitted when audio sessions are created, updated, or removed.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// Signals that a new session was created by the audio engine.
    /// Callers should call `list_sessions()` outside the COM callback to inspect it
    /// without blocking the audio engine or racing stale snapshots.
    Created,
    VolumeChanged {
        session_id: String,
        volume: f32,
        muted: bool,
    },
    Removed {
        session_id: String,
        pid: u32,
    },
}

/// Display name prefix/substring for the virtual playback endpoint.
pub const VIRTUAL_GAME_DEVICE_NAME: &str = "RustMix - Game";
/// Display name prefix/substring for the virtual recording endpoint.
pub const VIRTUAL_MIC_DEVICE_NAME: &str = "RustMix - Mic";

/// Snapshot of whether Windows default playback/recording endpoints point to
/// the `RustMix` virtual devices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefaultEndpointStatus {
    pub playback_default_id: Option<String>,
    pub playback_default_name: Option<String>,
    pub playback_is_rustmix_game: bool,
    pub capture_default_id: Option<String>,
    pub capture_default_name: Option<String>,
    pub capture_is_rustmix_mic: bool,
}

impl DefaultEndpointStatus {
    /// Returns `true` when both playback (`RustMix - Game`) and capture
    /// (`RustMix - Mic`) default endpoints point to `RustMix`.
    pub const fn all_configured(&self) -> bool {
        self.playback_is_rustmix_game && self.capture_is_rustmix_mic
    }
}

/// Combined snapshot of active endpoints and per-app sessions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioSnapshot {
    pub devices: Vec<AudioDevice>,
    pub sessions: Vec<AudioSession>,
}

/// Interleaved `f32` PCM format shared by capture and render streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

/// Safe abstraction over the platform audio subsystem.
pub trait AudioBackend {
    fn list_devices(&self) -> Result<Vec<AudioDevice>, AudioError>;
    /// Lists active capture (microphone) endpoints.
    fn list_capture_devices(&self) -> Result<Vec<AudioDevice>, AudioError> {
        Ok(Vec::new())
    }
    fn list_sessions(&self) -> Result<Vec<AudioSession>, AudioError>;
    fn set_session_volume(&self, session_id: &str, volume: f32) -> Result<(), AudioError>;
    fn set_session_mute(&self, session_id: &str, muted: bool) -> Result<(), AudioError>;
    /// Non-blocking drain of live session events emitted since the last call.
    fn drain_events(&self) -> Vec<SessionEvent> {
        Vec::new()
    }
}

/// Placeholder backend used in tests and non-Windows environments.
#[derive(Debug, Default)]
pub struct StubAudioBackend;

impl AudioBackend for StubAudioBackend {
    fn list_devices(&self) -> Result<Vec<AudioDevice>, AudioError> {
        Ok(Vec::new())
    }

    fn list_sessions(&self) -> Result<Vec<AudioSession>, AudioError> {
        Ok(Vec::new())
    }

    fn set_session_volume(&self, _session_id: &str, _volume: f32) -> Result<(), AudioError> {
        Err(AudioError::Unimplemented)
    }

    fn set_session_mute(&self, _session_id: &str, _muted: bool) -> Result<(), AudioError> {
        Err(AudioError::Unimplemented)
    }
}

#[cfg(windows)]
#[allow(unsafe_code, clippy::ref_as_ptr, clippy::inline_always)]
mod policy_config;
#[cfg(windows)]
#[allow(unsafe_code, clippy::ref_as_ptr, clippy::inline_always)]
mod streams;
#[cfg(windows)]
#[allow(unsafe_code, clippy::ref_as_ptr, clippy::inline_always)]
mod wasapi;
#[cfg(windows)]
pub use streams::{AudioCaptureStream, AudioRenderStream};
#[cfg(windows)]
pub use wasapi::WasapiBackend;

mod worker;
pub use worker::WasapiThread;

#[cfg(not(windows))]
mod stub {
    use super::*;

    #[derive(Debug, Default)]
    pub struct WasapiBackend;

    impl WasapiBackend {
        pub const fn new() -> Result<Self, AudioError> {
            Err(AudioError::Unimplemented)
        }
    }

    impl AudioBackend for WasapiBackend {
        fn list_devices(&self) -> Result<Vec<AudioDevice>, AudioError> {
            Err(AudioError::Unimplemented)
        }

        fn list_sessions(&self) -> Result<Vec<AudioSession>, AudioError> {
            Err(AudioError::Unimplemented)
        }

        fn set_session_volume(&self, _session_id: &str, _volume: f32) -> Result<(), AudioError> {
            Err(AudioError::Unimplemented)
        }

        fn set_session_mute(&self, _session_id: &str, _muted: bool) -> Result<(), AudioError> {
            Err(AudioError::Unimplemented)
        }
    }

    /// Stub mic-capture stream on non-Windows platforms.
    #[derive(Debug)]
    pub struct AudioCaptureStream;

    impl AudioCaptureStream {
        pub fn open(_device_id: Option<&str>) -> Result<Self, AudioError> {
            Err(AudioError::Unimplemented)
        }

        pub const fn format(&self) -> PcmFormat {
            PcmFormat {
                sample_rate: 0,
                channels: 0,
            }
        }

        pub const fn device_id(&self) -> &str {
            ""
        }

        pub const fn drain_samples(&self, _out: &mut Vec<f32>) {}
    }

    /// Stub render-to-physical-output stream on non-Windows platforms.
    #[derive(Debug)]
    pub struct AudioRenderStream;

    impl AudioRenderStream {
        pub fn open(_device_id: Option<&str>) -> Result<Self, AudioError> {
            Err(AudioError::Unimplemented)
        }

        pub const fn format(&self) -> PcmFormat {
            PcmFormat {
                sample_rate: 0,
                channels: 0,
            }
        }

        pub const fn device_id(&self) -> &str {
            ""
        }

        pub const fn push_samples(&self, _samples: &[f32]) -> Result<(), AudioError> {
            Err(AudioError::Unimplemented)
        }
    }
}

#[cfg(not(windows))]
pub use stub::{AudioCaptureStream, AudioRenderStream, WasapiBackend};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_backend_returns_empty_lists() {
        let backend = StubAudioBackend;
        assert_eq!(
            backend.list_devices().expect("devices"),
            [] as [AudioDevice; 0]
        );
        assert_eq!(
            backend.list_sessions().expect("sessions"),
            [] as [AudioSession; 0]
        );
        assert_eq!(backend.drain_events(), [] as [SessionEvent; 0]);
    }
}
