use serde::{Deserialize, Deserializer, Serialize};

/// Normalizes a linear volume to `0.0..=1.0`, mapping non-finite values to `0.0`.
const fn normalize_volume(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn deserialize_volume<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = f32::deserialize(deserializer)?;
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(serde::de::Error::custom(format!(
            "channel volume {value} is out of range (0.0..=1.0)"
        )));
    }
    Ok(value)
}

/// Stable identifier for a mixer channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelId {
    Master,
    Game,
    Chat,
    Media,
    Aux,
    Mic,
}

impl ChannelId {
    pub const ALL: [Self; 6] = [
        Self::Master,
        Self::Game,
        Self::Chat,
        Self::Media,
        Self::Aux,
        Self::Mic,
    ];

    pub const OUTPUTS: [Self; 4] = [Self::Game, Self::Chat, Self::Media, Self::Aux];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Master => "Master",
            Self::Game => "Game",
            Self::Chat => "Chat",
            Self::Media => "Media",
            Self::Aux => "Aux",
            Self::Mic => "Mic",
        }
    }

    /// Returns the role (`Master`, `Playback`, or `Capture`) for this channel.
    pub const fn kind(self) -> ChannelKind {
        match self {
            Self::Master => ChannelKind::Master,
            Self::Game | Self::Chat | Self::Media | Self::Aux => ChannelKind::Playback,
            Self::Mic => ChannelKind::Capture,
        }
    }

    pub const fn is_playback(self) -> bool {
        matches!(self, Self::Game | Self::Chat | Self::Media | Self::Aux)
    }
}

/// The role of a channel in the mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    /// Global master output bus.
    Master,
    /// Playback channel mixed to a physical output.
    Playback,
    /// Capture/input channel (microphone path).
    Capture,
}

/// User-visible channel definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: ChannelId,
    pub label: String,
    pub kind: ChannelKind,
}

impl Channel {
    pub fn new(id: ChannelId, label: impl Into<String>, kind: ChannelKind) -> Self {
        Self {
            id,
            label: label.into(),
            kind,
        }
    }

    /// Default `RustMix` channel set (Master, Game, Chat, Media, Aux, Mic).
    pub fn defaults() -> Vec<Self> {
        vec![
            Self::new(ChannelId::Master, "Master", ChannelKind::Master),
            Self::new(ChannelId::Game, "Game", ChannelKind::Playback),
            Self::new(ChannelId::Chat, "Chat", ChannelKind::Playback),
            Self::new(ChannelId::Media, "Media", ChannelKind::Playback),
            Self::new(ChannelId::Aux, "Aux", ChannelKind::Playback),
            Self::new(ChannelId::Mic, "Mic", ChannelKind::Capture),
        ]
    }
}

/// Runtime state for a channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelState {
    pub id: ChannelId,
    /// Linear volume in the range `0.0..=1.0`.
    #[serde(deserialize_with = "deserialize_volume")]
    pub volume: f32,
    pub muted: bool,
}

impl ChannelState {
    pub const fn new(id: ChannelId) -> Self {
        Self {
            id,
            volume: 1.0,
            muted: false,
        }
    }

    pub const fn volume(&self) -> f32 {
        self.volume
    }

    #[must_use]
    pub const fn with_volume(mut self, volume: f32) -> Self {
        self.volume = normalize_volume(volume);
        self
    }

    pub const fn set_volume(&mut self, volume: f32) {
        self.volume = normalize_volume(volume);
    }

    pub const fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_include_all_six_channels() {
        let channels = Channel::defaults();
        assert_eq!(channels.len(), 6);
        assert!(channels.iter().any(|c| c.id == ChannelId::Master));
        assert!(channels.iter().any(|c| c.id == ChannelId::Game));
        assert!(channels.iter().any(|c| c.id == ChannelId::Chat));
        assert!(channels.iter().any(|c| c.id == ChannelId::Media));
        assert!(channels.iter().any(|c| c.id == ChannelId::Aux));
        assert!(channels.iter().any(|c| c.id == ChannelId::Mic));
    }

    #[test]
    fn volume_is_clamped() {
        let state = ChannelState::new(ChannelId::Game).with_volume(2.0);
        assert!((state.volume - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn nan_volume_normalizes_to_zero() {
        let state = ChannelState::new(ChannelId::Game).with_volume(f32::NAN);
        assert!(state.volume.abs() < f32::EPSILON);
    }

    #[test]
    fn deserialize_rejects_out_of_range_volume() {
        let err =
            serde_json::from_str::<ChannelState>(r#"{"id":"game","volume":1.5,"muted":false}"#);
        assert!(err.is_err());
    }
}
