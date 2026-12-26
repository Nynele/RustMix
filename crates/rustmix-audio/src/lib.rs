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

/// Minimum peak level (`0.0..=1.0`) for an active audio session to refresh its
/// activity hold timer.
pub const ACTIVE_PEAK_THRESHOLD: f32 = 0.000_05;

/// How long (in milliseconds) a previously emitting active session stays visible
/// during brief pauses between peaks so apps do not flicker or disappear.
pub const ACTIVE_HOLD_MS: u64 = 2_500;

/// Returns `true` when a WASAPI session is actively playing/capturing audio
/// with measurable output above [`ACTIVE_PEAK_THRESHOLD`].
pub const fn is_session_emitting(is_active: bool, peak: f32) -> bool {
    is_active && peak.is_finite() && peak > ACTIVE_PEAK_THRESHOLD
}

/// Decides whether an audio session should be shown in the mixer.
///
/// Uses its state, optional peak meter reading (`None` when
/// `IAudioMeterInformation` is unavailable), and last emitting timestamp.
pub fn should_show_session(
    is_active: bool,
    peak: Option<f32>,
    last_emitting: Option<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    if !is_active {
        return false;
    }
    match peak {
        Some(p) if p.is_finite() && p > ACTIVE_PEAK_THRESHOLD => true,
        Some(_) => last_emitting.is_some_and(|t| {
            now.saturating_duration_since(t) <= std::time::Duration::from_millis(ACTIVE_HOLD_MS)
        }),
        // If the endpoint does not expose IAudioMeterInformation, fall back to
        // WASAPI's AudioSessionStateActive instead of hiding valid playing apps.
        None => true,
    }
}

/// Live peak meter reading for an active WASAPI audio session.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionPeak {
    pub session_id: String,
    pub pid: u32,
    /// Normalized lowercase app key matching [`clean_display_name`].
    pub app_key: String,
    /// Clamped instantaneous peak level (`0.0..=1.0`).
    pub peak: f32,
}

/// Maps live per-session peaks directly to the four render mixer channels
/// (`[Game, Chat, Media, Aux]`) based strictly on each app's current assignment.
///
/// Using session peaks indexed by assignment guarantees the visual meter follows
/// drag-and-drop immediately (e.g. `Media -> Aux` lights `Aux` and clears
/// `Media` on the very next frame) without relying on fragile `ring_origin`
/// heuristics or being blocked by silent apps assigned to the same channel.
pub fn map_session_peaks_to_channels<S: std::hash::BuildHasher>(
    peaks: &[SessionPeak],
    assignments: &std::collections::HashMap<String, ChannelId, S>,
) -> [f32; 4] {
    let mut out = [0.0_f32; 4];
    for entry in peaks {
        if !entry.peak.is_finite() || entry.peak <= 0.0 {
            continue;
        }
        let Some(&channel) = assignments.get(&entry.app_key) else {
            continue;
        };
        let slot = match channel {
            ChannelId::Game => 0,
            ChannelId::Chat => 1,
            ChannelId::Media => 2,
            ChannelId::Aux => 3,
            ChannelId::Master | ChannelId::Mic => continue,
        };
        let clamped = entry.peak.clamp(0.0, 1.0);
        if clamped > out[slot] {
            out[slot] = clamped;
        }
    }
    out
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
/// Display name prefix/substring for the virtual chat endpoint.
pub const VIRTUAL_CHAT_DEVICE_NAME: &str = "RustMix - Chat";
/// Display name prefix/substring for the virtual media endpoint.
pub const VIRTUAL_MEDIA_DEVICE_NAME: &str = "RustMix - Media";
/// Display name prefix/substring for the virtual aux endpoint.
pub const VIRTUAL_AUX_DEVICE_NAME: &str = "RustMix - Aux";
/// Display name prefix/substring for the virtual recording endpoint.
pub const VIRTUAL_MIC_DEVICE_NAME: &str = "RustMix - Mic";

/// Returns the expected Windows virtual endpoint name for `channel`, or `None`
/// for `ChannelId::Master` (which sums all playback buses).
pub const fn channel_endpoint_name(channel: ChannelId) -> Option<&'static str> {
    match channel {
        ChannelId::Game => Some(VIRTUAL_GAME_DEVICE_NAME),
        ChannelId::Chat => Some(VIRTUAL_CHAT_DEVICE_NAME),
        ChannelId::Media => Some(VIRTUAL_MEDIA_DEVICE_NAME),
        ChannelId::Aux => Some(VIRTUAL_AUX_DEVICE_NAME),
        ChannelId::Mic => Some(VIRTUAL_MIC_DEVICE_NAME),
        ChannelId::Master => None,
    }
}

/// Extracts the Core Audio endpoint ID (`{0.0.0.00000000}.{...}`) from a full
/// WASAPI session identifier (`<endpoint_id>|<device_path>%b<guid>`).
pub fn endpoint_id_for_session_id(session_id: &str) -> Option<&str> {
    let endpoint = session_id.split('|').next()?.trim();
    if endpoint.is_empty() {
        None
    } else {
        Some(endpoint)
    }
}

/// Converts a Core Audio endpoint ID (`{0.0.0.00000000}.{guid}`) into the
/// `SWD#MMDEVAPI#` device interface path required by
/// `IAudioPolicyConfigFactory::SetPersistedDefaultAudioEndpoint`.
pub fn format_mmdevapi_device_path(endpoint_id: &str, is_capture: bool) -> String {
    let trimmed = endpoint_id.trim();
    if trimmed.starts_with(r"\\?\SWD#MMDEVAPI#") {
        return trimmed.to_owned();
    }
    let class_guid = if is_capture {
        "{2eef81be-33fa-4800-9670-1cd474972c3f}"
    } else {
        "{e6327cad-dcec-4949-ae8a-991e976a79d2}"
    };
    format!(r"\\?\SWD#MMDEVAPI#{trimmed}#{class_guid}")
}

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

/// Live lock-free telemetry for a capture or render PCM stream.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StreamStats {
    pub frames_processed: u64,
    pub peak_level: f32,
    pub underruns_or_drops: u64,
    /// Estimated buffered latency in milliseconds (queue + WASAPI padding).
    pub latency_ms: f32,
}

/// Returns `true` when an endpoint friendly name looks like a virtual audio
/// device that must not be used as the bridge's physical render target.
pub fn is_virtual_device_name(name: &str) -> bool {
    const VIRTUAL_MARKERS: &[&str] = &[
        "rustmix",
        "steelseries sonar",
        "vb-audio",
        "voicemeeter",
        "virtual audio",
        "cable input",
        "cable output",
    ];
    let lower = name.to_ascii_lowercase();
    VIRTUAL_MARKERS.iter().any(|m| lower.contains(m))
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

        pub const fn stats(&self) -> StreamStats {
            StreamStats {
                frames_processed: 0,
                peak_level: 0.0,
                underruns_or_drops: 0,
                latency_ms: 0.0,
            }
        }
    }

    /// Stub render-to-physical-output stream on non-Windows platforms.
    #[derive(Debug)]
    pub struct AudioRenderStream;

    impl AudioRenderStream {
        pub fn open(_device_id: Option<&str>) -> Result<Self, AudioError> {
            Err(AudioError::Unimplemented)
        }

        pub fn open_physical(_preferred_device_id: Option<&str>) -> Result<Self, AudioError> {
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

        pub const fn set_gain(&self, _gain: f32) {}

        pub const fn gain(&self) -> f32 {
            1.0
        }

        pub const fn set_muted(&self, _muted: bool) {}

        pub const fn is_muted(&self) -> bool {
            false
        }

        pub const fn stats(&self) -> StreamStats {
            StreamStats {
                frames_processed: 0,
                peak_level: 0.0,
                underruns_or_drops: 0,
                latency_ms: 0.0,
            }
        }
    }
}

#[cfg(not(windows))]
pub use stub::{AudioCaptureStream, AudioRenderStream, WasapiBackend};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_session_endpoint_and_channel_device_names() {
        assert_eq!(
            channel_endpoint_name(ChannelId::Game),
            Some("RustMix - Game")
        );
        assert_eq!(
            channel_endpoint_name(ChannelId::Chat),
            Some("RustMix - Chat")
        );
        assert_eq!(
            channel_endpoint_name(ChannelId::Media),
            Some("RustMix - Media")
        );
        assert_eq!(channel_endpoint_name(ChannelId::Aux), Some("RustMix - Aux"));
        assert_eq!(channel_endpoint_name(ChannelId::Mic), Some("RustMix - Mic"));
        assert_eq!(channel_endpoint_name(ChannelId::Master), None);

        let sid = r"{0.0.0.00000000}.{db45e3c6-f540-4c23-a318-aa6b7dd3ad66}|\Device\HarddiskVolume3\Spotify.exe%b{00000000-0000-0000-0000-000000000000}";
        assert_eq!(
            endpoint_id_for_session_id(sid),
            Some("{0.0.0.00000000}.{db45e3c6-f540-4c23-a318-aa6b7dd3ad66}")
        );
        assert_eq!(
            format_mmdevapi_device_path("{0.0.0.00000000}.{abc}", false),
            r"\\?\SWD#MMDEVAPI#{0.0.0.00000000}.{abc}#{e6327cad-dcec-4949-ae8a-991e976a79d2}"
        );
        assert_eq!(
            format_mmdevapi_device_path("{0.0.1.00000000}.{def}", true),
            r"\\?\SWD#MMDEVAPI#{0.0.1.00000000}.{def}#{2eef81be-33fa-4800-9670-1cd474972c3f}"
        );
    }

    #[test]
    fn detects_virtual_devices_to_avoid_render_loops() {
        assert!(is_virtual_device_name("RustMix - Game"));
        assert!(is_virtual_device_name(
            "Gaming (SteelSeries Sonar Virtual Audio Device)"
        ));
        assert!(is_virtual_device_name(
            "CABLE Input (VB-Audio Virtual Cable)"
        ));
        assert!(!is_virtual_device_name(
            "Speakers (Realtek High Definition Audio)"
        ));
        assert!(!is_virtual_device_name("Headphones (USB Audio Device)"));
    }

    #[test]
    fn activity_hold_keeps_sessions_visible_between_peaks() {
        let start = std::time::Instant::now();
        assert!(should_show_session(true, Some(0.05), None, start));
        // Within 2.5s hold: stays visible even when instantaneous peak dips to 0.
        let within_hold = start + std::time::Duration::from_millis(1_500);
        assert!(should_show_session(
            true,
            Some(0.0),
            Some(start),
            within_hold
        ));
        // After hold expires: hidden when silent.
        let after_hold = start + std::time::Duration::from_millis(ACTIVE_HOLD_MS + 100);
        assert!(!should_show_session(
            true,
            Some(0.0),
            Some(start),
            after_hold
        ));
        // Missing meter falls back to active state.
        assert!(should_show_session(true, None, None, after_hold));
        // Inactive session is always hidden.
        assert!(!should_show_session(false, Some(0.5), Some(start), start));
    }

    #[test]
    fn emits_only_when_active_with_peak_above_threshold() {
        assert!(!is_session_emitting(false, 0.5));
        assert!(!is_session_emitting(true, 0.0));
        assert!(!is_session_emitting(true, ACTIVE_PEAK_THRESHOLD));
        assert!(!is_session_emitting(true, f32::NAN));
        assert!(is_session_emitting(true, 0.01));
    }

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
    fn map_session_peaks_follows_assignment_immediately_across_all_channels() {
        use std::collections::HashMap;

        let peaks = vec![
            SessionPeak {
                session_id: "s-spotify".to_owned(),
                pid: 25220,
                app_key: "spotify".to_owned(),
                peak: 0.72,
            },
            SessionPeak {
                session_id: "s-sharex".to_owned(),
                pid: 19224,
                app_key: "sharex".to_owned(),
                peak: 0.0,
            },
            SessionPeak {
                session_id: "s-bad".to_owned(),
                pid: 999,
                app_key: "glitch".to_owned(),
                peak: f32::NAN,
            },
        ];

        let assert_close = |actual: [f32; 4], expected: [f32; 4]| {
            for (a, e) in actual.iter().zip(expected.iter()) {
                assert!(
                    (a - e).abs() < 1e-6,
                    "expected {expected:?}, got {actual:?}"
                );
            }
        };

        // Start in Media.
        let mut assignments = HashMap::from([
            ("spotify".to_owned(), ChannelId::Media),
            ("sharex".to_owned(), ChannelId::Aux),
            ("glitch".to_owned(), ChannelId::Game),
        ]);
        let ch = map_session_peaks_to_channels(&peaks, &assignments);
        assert_close(ch, [0.0, 0.0, 0.72, 0.0]);

        // Move Spotify Media -> Aux (ShareX is already assigned to Aux and silent).
        assignments.insert("spotify".to_owned(), ChannelId::Aux);
        let ch = map_session_peaks_to_channels(&peaks, &assignments);
        assert_close(ch, [0.0, 0.0, 0.0, 0.72]);

        // Move Spotify Aux -> Chat -> Game -> Media.
        for (target, expected) in [
            (ChannelId::Chat, [0.0, 0.72, 0.0, 0.0]),
            (ChannelId::Game, [0.72, 0.0, 0.0, 0.0]),
            (ChannelId::Media, [0.0, 0.0, 0.72, 0.0]),
        ] {
            assignments.insert("spotify".to_owned(), target);
            assert_close(
                map_session_peaks_to_channels(&peaks, &assignments),
                expected,
            );
        }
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
