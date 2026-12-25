use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::channel::{ChannelId, ChannelState};
use crate::chatmix::ChatMix;

/// Current schema version for persisted mixer configuration.
pub const CONFIG_VERSION: u32 = 1;

/// Stable key used to match an audio session to a channel assignment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionKey {
    /// Executable path when known, or session identifier fallback.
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

    /// Match key used for persisted assignments.
    /// Prefers `app_path` and falls back to `display_name` when empty.
    pub fn identity(&self) -> &str {
        if self.app_path.is_empty() {
            &self.display_name
        } else {
            &self.app_path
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
}

/// Serializable, versioned mixer configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerConfig {
    pub version: u32,
    pub channels: BTreeMap<ChannelId, ChannelState>,
    /// App identity -> assigned channel id.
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

    pub fn assign_app(&mut self, session: &SessionKey, channel: ChannelId) {
        self.assignments
            .insert(session.identity().to_owned(), channel);
    }

    pub fn unassign_app(&mut self, session: &SessionKey) {
        self.assignments.remove(session.identity());
    }

    pub fn assignment_for(&self, session: &SessionKey) -> Option<ChannelId> {
        self.assignments
            .get(session.identity())
            .copied()
            .or_else(|| {
                if session.identity() == session.display_name {
                    None
                } else {
                    self.assignments.get(&session.display_name).copied()
                }
            })
    }

    pub const fn set_chat_mix(&mut self, balance: f32) {
        self.chat_mix = ChatMix::new(balance);
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let bytes = std::fs::read(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let config: Self = serde_json::from_slice(&bytes).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        if config.version != CONFIG_VERSION {
            return Err(ConfigError::UnsupportedVersion {
                found: config.version,
                supported: CONFIG_VERSION,
            });
        }
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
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
        std::fs::write(path, bytes).map_err(|source| ConfigError::Write {
            path: path.to_path_buf(),
            source,
        })
    }

    pub fn default_path() -> PathBuf {
        std::env::var_os("APPDATA").map_or_else(
            || PathBuf::from("rustmix-config.json"),
            |base| PathBuf::from(base).join("RustMix").join("config.json"),
        )
    }
}

/// Computes the effective linear gain (`0.0..=1.0`) for a session on `channel`.
///
/// Applies Master volume/mute, channel volume/mute, and `ChatMix` balance (Game/Chat only).
pub fn effective_volume(config: &MixerConfig, channel: ChannelId, session_volume: f32) -> f32 {
    let default_master = ChannelState::new(ChannelId::Master);
    let default_ch = ChannelState::new(channel);
    let master = config.channel(ChannelId::Master).unwrap_or(&default_master);
    let ch = config.channel(channel).unwrap_or(&default_ch);

    if master.muted || ch.muted {
        return 0.0;
    }

    let mix = config.chat_mix.factor_for(channel);
    (session_volume * master.volume * ch.volume * mix).clamp(0.0, 1.0)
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
            assert!((ch.volume - 1.0).abs() < f32::EPSILON);
            assert!(!ch.muted);
        }
    }

    #[test]
    fn assignment_round_trip_by_path() {
        let mut cfg = MixerConfig::default();
        let session = SessionKey::new(r"C:\Games\game.exe", "game.exe");
        cfg.assign_app(&session, ChannelId::Game);
        assert_eq!(cfg.assignment_for(&session), Some(ChannelId::Game));
        cfg.unassign_app(&session);
        assert_eq!(cfg.assignment_for(&session), None);
    }

    #[test]
    fn assignment_falls_back_to_display_name() {
        let mut cfg = MixerConfig::default();
        cfg.assignments
            .insert("Discord".to_owned(), ChannelId::Chat);
        let session = SessionKey::new(r"C:\Apps\Discord.exe", "Discord");
        assert_eq!(cfg.assignment_for(&session), Some(ChannelId::Chat));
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
    fn effective_volume_mute_wins() {
        let mut cfg = MixerConfig::default();
        cfg.set_channel_mute(ChannelId::Chat, true);
        assert!(effective_volume(&cfg, ChannelId::Chat, 1.0).abs() < f32::EPSILON);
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
        cfg.assign_app(
            &SessionKey::new(r"C:\Apps\Spotify.exe", "Spotify"),
            ChannelId::Media,
        );
        cfg.save(&path).expect("save");
        let loaded = MixerConfig::load(&path).expect("load");
        assert_eq!(cfg, loaded);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn config_rejects_unsupported_version() {
        let path = temp_config_path("badver");
        std::fs::write(
            &path,
            "{\n  \"version\": 99,\n  \"channels\": {},\n  \"assignments\": {},\n  \"chat_mix\": {\"balance\": 0.0}\n}\n",
        )
        .expect("write");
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
}
