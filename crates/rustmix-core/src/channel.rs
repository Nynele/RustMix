use serde::{Deserialize, Serialize};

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
    /// Linear volume in the range 0.0..=1.0.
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

    #[must_use]
    pub const fn with_volume(mut self, volume: f32) -> Self {
        self.volume = volume.clamp(0.0, 1.0);
        self
    }

    pub const fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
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
}
