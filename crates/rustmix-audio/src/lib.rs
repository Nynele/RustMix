//! Windows audio adapter for `RustMix`.
//!
//! This crate isolates all WASAPI / Core Audio COM interop behind safe traits
//! and domain types so the rest of the workspace stays platform-agnostic.
//!
//! - RMX-3: WASAPI per-application session enumeration, volume/mute control,
//!   and live session/volume notifications.
//! - RMX-4: Per-app routing adapter (follow-up).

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

/// Active WASAPI sessions grouped by application so multi-session apps
/// (e.g. Discord voice + UI, browsers, launchers) appear as one clean entry.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupedAppSession {
    /// Normalized lowercase `app_path` (or lowercase `display_name` when path is empty).
    pub app_key: String,
    /// Clean human-readable name without `.exe`.
    pub display_name: String,
    pub app_path: String,
    /// All active WASAPI session IDs belonging to this app.
    pub session_ids: Vec<String>,
    pub volume: f32,
    pub muted: bool,
    pub channel: Option<ChannelId>,
}

/// Returns `true` for Windows system/infrastructure audio sessions that should
/// be hidden from the user-facing mixer (e.g. `audiodg.exe`, `System Sounds`).
pub fn is_system_session(pid: u32, app_path: &str, display_name: &str) -> bool {
    const SYSTEM_EXES: &[&str] = &[
        "audiodg.exe",
        "conhost.exe",
        "csrss.exe",
        "dwm.exe",
        "lsass.exe",
        "searchhost.exe",
        "services.exe",
        "shellexperiencehost.exe",
        "sihost.exe",
        "smss.exe",
        "svchost.exe",
        "taskhostw.exe",
        "wininit.exe",
        "winlogon.exe",
    ];

    if pid == 0 {
        return true;
    }

    let file_name = app_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(app_path)
        .to_ascii_lowercase();
    if SYSTEM_EXES.contains(&file_name.as_str()) {
        return true;
    }

    let lower_display = display_name.trim().to_ascii_lowercase();
    lower_display == "system sounds" || SYSTEM_EXES.contains(&lower_display.as_str())
}

/// Formats a session display name cleanly for the UI:
/// - Ignores Windows indirect resource strings (`@%SystemRoot%\...`).
/// - Strips trailing `.exe` (case-insensitive).
pub fn clean_display_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('@') {
        return String::new();
    }
    let has_exe_ext = std::path::Path::new(trimmed)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    let without_exe = if has_exe_ext && trimmed.len() >= 4 {
        trimmed.get(..trimmed.len() - 4).unwrap_or(trimmed)
    } else {
        trimmed
    };
    without_exe.trim().to_owned()
}

/// Groups multiple WASAPI sessions belonging to the same app into a single
/// [`GroupedAppSession`], preserving all underlying `session_ids`.
pub fn group_sessions_by_app(sessions: &[AudioSession]) -> Vec<GroupedAppSession> {
    let mut grouped: Vec<GroupedAppSession> = Vec::new();
    for session in sessions {
        let key = if session.app_path.is_empty() {
            session.display_name.trim().to_ascii_lowercase()
        } else {
            session.app_path.trim().to_ascii_lowercase()
        };
        if let Some(existing) = grouped.iter_mut().find(|g| g.app_key == key) {
            if !existing.session_ids.contains(&session.id) {
                existing.session_ids.push(session.id.clone());
            }
            existing.volume = existing.volume.max(session.volume);
            existing.muted &= session.muted;
        } else {
            grouped.push(GroupedAppSession {
                app_key: key,
                display_name: clean_display_name(&session.display_name),
                app_path: session.app_path.clone(),
                session_ids: vec![session.id.clone()],
                volume: session.volume,
                muted: session.muted,
                channel: session.channel,
            });
        }
    }
    grouped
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
pub use policy_config::set_app_render_endpoint;
#[cfg(windows)]
pub use streams::{
    AudioCaptureStream, AudioRenderStream, is_invalidated_hresult, probe_render_endpoint_hresult,
};
#[cfg(windows)]
pub use wasapi::{WasapiBackend, enumerate_all_endpoint_names, enumerate_all_endpoints_with_bus};

mod worker;
pub use worker::WasapiThread;

#[cfg(not(windows))]
pub use stub::{is_invalidated_hresult, probe_render_endpoint_hresult};

#[cfg(not(windows))]
mod stub {
    use super::*;

    /// Returns `false` on non-Windows targets.
    pub const fn is_invalidated_hresult(_hr: i32) -> bool {
        false
    }

    /// Always returns `Ok(())` on non-Windows targets.
    pub fn probe_render_endpoint_hresult(_device_id: &str) -> Result<(), i32> {
        Ok(())
    }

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

#[cfg(not(windows))]
/// Non-Windows stub returning an empty endpoint history list.
pub fn enumerate_all_endpoint_names(_is_capture: bool) -> Result<Vec<(String, bool)>, AudioError> {
    Ok(Vec::new())
}

#[cfg(not(windows))]
/// Non-Windows stub returning an empty endpoint history list with bus hints.
pub fn enumerate_all_endpoints_with_bus(
    _is_capture: bool,
) -> Result<Vec<(String, bool, String)>, AudioError> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_system_sessions() {
        assert!(is_system_session(0, "", "System Sounds"));
        assert!(is_system_session(
            412,
            r"C:\Windows\System32\audiodg.exe",
            "audiodg.exe"
        ));
        assert!(is_system_session(
            800,
            r"C:\Windows\System32\svchost.exe",
            "svchost"
        ));
        assert!(!is_system_session(
            1234,
            r"C:\Users\me\AppData\Local\Discord\Discord.exe",
            "Discord"
        ));
        assert!(!is_system_session(
            5678,
            r"C:\Apps\Flow.Launcher.exe",
            "Flow.Launcher"
        ));
    }

    #[test]
    fn cleans_display_names_and_groups_duplicates() {
        assert_eq!(clean_display_name("Discord.exe"), "Discord");
        assert_eq!(clean_display_name("ShareX.EXE"), "ShareX");
        assert_eq!(clean_display_name("Flow.Launcher.exe"), "Flow.Launcher");
        assert_eq!(clean_display_name("@%SystemRoot%\\System32\\foo,-1"), "");

        let sessions = vec![
            AudioSession {
                id: "s1".to_owned(),
                pid: 100,
                app_path: r"C:\Apps\Discord.exe".to_owned(),
                display_name: "Discord.exe".to_owned(),
                volume: 0.5,
                muted: true,
                channel: Some(ChannelId::Chat),
            },
            AudioSession {
                id: "s2".to_owned(),
                pid: 101,
                app_path: r"c:\apps\discord.exe".to_owned(),
                display_name: "Discord.exe".to_owned(),
                volume: 0.8,
                muted: false,
                channel: Some(ChannelId::Chat),
            },
        ];
        let grouped = group_sessions_by_app(&sessions);
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].display_name, "Discord");
        assert_eq!(grouped[0].session_ids, vec!["s1", "s2"]);
        assert!((grouped[0].volume - 0.8).abs() < f32::EPSILON);
        assert!(!grouped[0].muted);
    }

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
