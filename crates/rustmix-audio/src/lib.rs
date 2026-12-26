//! Windows audio adapter for `RustMix`.
//!
//! This crate isolates all WASAPI / Core Audio COM interop behind safe traits
//! and domain types so the rest of the workspace stays platform-agnostic.
//!
//! Concrete Windows backends will be implemented in follow-up issues
//! (RMX-3 WASAPI sessions, RMX-4 per-app routing adapter).

use rustmix_core::ChannelId;
use thiserror::Error;

/// Errors returned by audio backends.
#[derive(Debug, Error)]
pub enum AudioError {
    #[error("audio backend is not implemented on this platform yet")]
    Unimplemented,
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
    pub kind: AudioDeviceKind,
    pub is_default: bool,
}

/// Snapshot of an active per-app audio session.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioSession {
    pub id: String,
    pub pid: u32,
    pub display_name: String,
    pub volume: f32,
    pub muted: bool,
    pub channel: Option<ChannelId>,
}

/// Safe abstraction over the platform audio subsystem.
pub trait AudioBackend {
    fn list_devices(&self) -> Result<Vec<AudioDevice>, AudioError>;
    fn list_sessions(&self) -> Result<Vec<AudioSession>, AudioError>;
    fn set_session_volume(&self, session_id: &str, volume: f32) -> Result<(), AudioError>;
    fn set_session_mute(&self, session_id: &str, muted: bool) -> Result<(), AudioError>;
}

/// Placeholder backend used until the WASAPI implementation lands.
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
    }
}
