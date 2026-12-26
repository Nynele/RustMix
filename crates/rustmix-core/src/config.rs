use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::channel::{ChannelId, ChannelState};
use crate::chatmix::ChatMix;

/// Current schema version for persisted mixer configuration.
pub const CONFIG_VERSION: u32 = 1;

/// Normalizes a Windows executable path for consistent case-insensitive matching.
fn normalize_app_path(path: &str) -> String {
    path.trim().to_ascii_lowercase()
}

/// Stable key used to match an audio session to a channel assignment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionKey {
    /// Executable path when known. Required for persistent assignments so
    /// unrelated apps with the same display name do not share routing.
    pub app_path: String,
    /// Human-readable label shown in UI or CLI.
    pub display_name: String,
}

impl SessionKey {
    pub fn new(app_path: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            app_path: app_path.into(),
            display_name: display_name.into(),
        }
    }

    /// Normalized identity used for persisted assignments (`None` when `app_path` is empty).
    pub fn identity(&self) -> Option<String> {
        let normalized = normalize_app_path(&self.app_path);
        if normalized.is_empty() {
            None
        } else {
            Some(normalized)
        }
    }
}

/// Errors returned when loading or saving [`MixerConfig`].
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to write config {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse config {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("failed to serialize config: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("unsupported config version {found} (expected {supported})")]
    UnsupportedVersion { found: u32, supported: u32 },
    #[error("channel state id {state_id:?} does not match map key {key:?}")]
    MismatchedChannelId { key: ChannelId, state_id: ChannelId },
    #[error("unable to determine a persistent per-user config directory")]
    MissingConfigDir,
}

#[derive(Deserialize)]
struct VersionHeader {
    version: u32,
}

/// Serializable, versioned mixer configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerConfig {
    pub version: u32,
    pub channels: BTreeMap<ChannelId, ChannelState>,
    /// Normalized executable path -> assigned channel id.
    pub assignments: BTreeMap<String, ChannelId>,
    pub chat_mix: ChatMix,
}

impl Default for MixerConfig {
    fn default() -> Self {
        let mut channels = BTreeMap::new();
        for id in ChannelId::ALL {
            channels.insert(id, ChannelState::new(id));
        }
        Self {
            version: CONFIG_VERSION,
            channels,
            assignments: BTreeMap::new(),
            chat_mix: ChatMix::default(),
        }
    }
}

impl MixerConfig {
    pub fn channel(&self, id: ChannelId) -> Option<&ChannelState> {
        self.channels.get(&id)
    }

    pub fn channel_mut(&mut self, id: ChannelId) -> &mut ChannelState {
        self.channels
            .entry(id)
            .or_insert_with(|| ChannelState::new(id))
    }

    pub fn set_channel_volume(&mut self, id: ChannelId, volume: f32) {
        self.channel_mut(id).set_volume(volume);
    }

    pub fn set_channel_mute(&mut self, id: ChannelId, muted: bool) {
        self.channel_mut(id).set_muted(muted);
    }

    /// Assigns a session to `channel` using its normalized `app_path`.
    /// Returns `false` if `session.app_path` is empty (no stable identity).
    pub fn assign_app(&mut self, session: &SessionKey, channel: ChannelId) -> bool {
        let Some(key) = session.identity() else {
            return false;
        };
        self.assignments.insert(key, channel);
        true
    }

    /// Removes any assignment for `session`'s normalized `app_path`.
    pub fn unassign_app(&mut self, session: &SessionKey) -> bool {
        let Some(key) = session.identity() else {
            return false;
        };
        self.assignments.remove(&key).is_some()
    }

    pub fn assignment_for(&self, session: &SessionKey) -> Option<ChannelId> {
        let key = session.identity()?;
        self.assignments.get(&key).copied()
    }

    pub const fn set_chat_mix(&mut self, balance: f32) {
        self.chat_mix = ChatMix::new(balance);
    }

    /// Validates version and internal channel-map consistency.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.version != CONFIG_VERSION {
            return Err(ConfigError::UnsupportedVersion {
                found: self.version,
                supported: CONFIG_VERSION,
            });
        }
        for (&key, state) in &self.channels {
            if key != state.id {
                return Err(ConfigError::MismatchedChannelId {
                    key,
                    state_id: state.id,
                });
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let bytes = std::fs::read(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;

        // Check schema version first so incompatible future schemas report
        // UnsupportedVersion instead of a misleading Parse error.
        let header: VersionHeader =
            serde_json::from_slice(&bytes).map_err(|source| ConfigError::Parse {
                path: path.to_path_buf(),
                source,
            })?;
        if header.version != CONFIG_VERSION {
            return Err(ConfigError::UnsupportedVersion {
                found: header.version,
                supported: CONFIG_VERSION,
            });
        }

        let config: Self = serde_json::from_slice(&bytes).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        config.validate()?;
        Ok(config)
    }

    /// Saves the config atomically (write to sibling temp file, then rename).
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|source| ConfigError::Write {
                path: path.to_path_buf(),
                source,
            })?;
        }

        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config.json");
        let tmp_path = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));

        std::fs::write(&tmp_path, bytes).map_err(|source| ConfigError::Write {
            path: tmp_path.clone(),
            source,
        })?;

        std::fs::rename(&tmp_path, path).map_err(|source| {
            let _ = std::fs::remove_file(&tmp_path);
            ConfigError::Write {
                path: path.to_path_buf(),
                source,
            }
        })
    }

    /// Resolves a stable per-user config path without depending on the working directory.
    pub fn default_path() -> Result<PathBuf, ConfigError> {
        if let Some(base) = std::env::var_os("APPDATA") {
            return Ok(PathBuf::from(base).join("RustMix").join("config.json"));
        }
        if let Some(base) = std::env::var_os("USERPROFILE") {
            return Ok(PathBuf::from(base)
                .join("AppData")
                .join("Roaming")
                .join("RustMix")
                .join("config.json"));
        }
        if let Some(base) = std::env::var_os("HOME") {
            return Ok(PathBuf::from(base)
                .join(".config")
                .join("RustMix")
                .join("config.json"));
        }
        Err(ConfigError::MissingConfigDir)
    }
}

/// Computes the effective linear gain (`0.0..=1.0`) for a session on `channel`.
///
/// Applies Master volume/mute once (avoiding double attenuation when `channel == Master`),
/// channel volume/mute, and `ChatMix` balance (Game/Chat only).
pub fn effective_volume(config: &MixerConfig, channel: ChannelId, session_volume: f32) -> f32 {
    if session_volume.is_nan() {
        return 0.0;
    }
    let default_master = ChannelState::new(ChannelId::Master);
    let master = config.channel(ChannelId::Master).unwrap_or(&default_master);
    if master.muted {
        return 0.0;
    }

    if channel == ChannelId::Master {
        return (session_volume.clamp(0.0, 1.0) * master.volume()).clamp(0.0, 1.0);
    }

    let default_ch = ChannelState::new(channel);
    let ch = config.channel(channel).unwrap_or(&default_ch);
    if ch.muted {
        return 0.0;
    }

    let mix = config.chat_mix.factor_for(channel);
    (session_volume.clamp(0.0, 1.0) * master.volume() * ch.volume() * mix).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_config_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("rustmix-{name}-{nanos}.json"))
    }

    #[test]
    fn default_config_contains_all_channels() {
        let cfg = MixerConfig::default();
        for id in ChannelId::ALL {
            let ch = cfg.channel(id).expect("channel present");
            assert!((ch.volume() - 1.0).abs() < f32::EPSILON);
            assert!(!ch.muted);
        }
    }

    #[test]
    fn assignment_round_trip_is_case_insensitive() {
        let mut cfg = MixerConfig::default();
        let lower = SessionKey::new(r"c:\games\game.exe", "game.exe");
        let upper = SessionKey::new(r"C:\Games\GAME.EXE", "game.exe");
        assert!(cfg.assign_app(&lower, ChannelId::Game));
        assert_eq!(cfg.assignment_for(&upper), Some(ChannelId::Game));
        assert!(cfg.unassign_app(&upper));
        assert_eq!(cfg.assignment_for(&lower), None);
    }

    #[test]
    fn empty_path_does_not_share_assignment_by_display_name() {
        let mut cfg = MixerConfig::default();
        let s1 = SessionKey::new("", "App");
        let s2 = SessionKey::new("", "App");
        assert!(!cfg.assign_app(&s1, ChannelId::Chat));
        assert_eq!(cfg.assignment_for(&s2), None);
    }

    #[test]
    fn effective_volume_does_not_double_apply_master() {
        let mut cfg = MixerConfig::default();
        cfg.set_channel_volume(ChannelId::Master, 0.5);
        assert!((effective_volume(&cfg, ChannelId::Master, 1.0) - 0.5).abs() < 0.0001);
    }

    #[test]
    fn effective_volume_applies_master_channel_and_chatmix() {
        let mut cfg = MixerConfig::default();
        cfg.set_channel_volume(ChannelId::Master, 0.5);
        cfg.set_channel_volume(ChannelId::Game, 0.8);
        cfg.set_chat_mix(0.0);
        let v = effective_volume(&cfg, ChannelId::Game, 1.0);
        assert!((v - 0.4).abs() < 0.0001);
    }

    #[test]
    fn effective_volume_mute_and_nan_return_zero() {
        let mut cfg = MixerConfig::default();
        cfg.set_channel_mute(ChannelId::Chat, true);
        assert!(effective_volume(&cfg, ChannelId::Chat, 1.0).abs() < f32::EPSILON);
        assert!(effective_volume(&cfg, ChannelId::Game, f32::NAN).abs() < f32::EPSILON);
    }

    #[test]
    fn effective_volume_chatmix_full_chat_ducks_game() {
        let mut cfg = MixerConfig::default();
        cfg.set_chat_mix(1.0); // full Chat focus
        assert!(effective_volume(&cfg, ChannelId::Game, 1.0).abs() < f32::EPSILON);
        assert!((effective_volume(&cfg, ChannelId::Chat, 1.0) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn config_save_load_round_trip() {
        let path = temp_config_path("roundtrip");
        let mut cfg = MixerConfig::default();
        cfg.set_channel_volume(ChannelId::Media, 0.33);
        cfg.set_channel_mute(ChannelId::Mic, true);
        cfg.set_chat_mix(-0.25);
        assert!(cfg.assign_app(
            &SessionKey::new(r"C:\Apps\Spotify.exe", "Spotify"),
            ChannelId::Media,
        ));
        cfg.save(&path).expect("save");
        let loaded = MixerConfig::load(&path).expect("load");
        assert_eq!(cfg, loaded);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn config_rejects_unsupported_version_even_with_future_schema() {
        let path = temp_config_path("futurever");
        std::fs::write(&path, r#"{"version": 99, "future_field": true}"#).expect("write");
        let err = MixerConfig::load(&path).expect_err("should fail");
        assert!(matches!(
            err,
            ConfigError::UnsupportedVersion {
                found: 99,
                supported: CONFIG_VERSION
            }
        ));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn save_rejects_unsupported_version() {
        let path = temp_config_path("savebadver");
        let cfg = MixerConfig {
            version: 99,
            ..MixerConfig::default()
        };
        let err = cfg.save(&path).expect_err("should fail");
        assert!(matches!(
            err,
            ConfigError::UnsupportedVersion {
                found: 99,
                supported: CONFIG_VERSION
            }
        ));
    }

    #[test]
    fn validate_rejects_mismatched_channel_key_and_id() {
        let mut cfg = MixerConfig::default();
        cfg.channels
            .insert(ChannelId::Game, ChannelState::new(ChannelId::Chat));
        let err = cfg.validate().expect_err("should fail");
        assert!(matches!(
            err,
            ConfigError::MismatchedChannelId {
                key: ChannelId::Game,
                state_id: ChannelId::Chat
            }
        ));
    }
}
