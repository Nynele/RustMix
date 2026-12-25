use serde::{Deserialize, Deserializer, Serialize};

/// Stable identifier for a mixer channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelId {
    Game,
    Chat,
    Media,
    Aux,
    Mic,
}

impl ChannelId {
    /// Returns the role (`Playback` or `Capture`) for this channel.
    pub const fn kind(self) -> ChannelKind {
        match self {
            Self::Game | Self::Chat | Self::Media | Self::Aux => ChannelKind::Playback,
            Self::Mic => ChannelKind::Capture,
        }
    }
}

/// The role of a channel in the mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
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

    /// Default `RustMix` channel set.
    pub fn defaults() -> Vec<Self> {
        vec![
            Self::new(ChannelId::Game, "Game", ChannelKind::Playback),
            Self::new(ChannelId::Chat, "Chat", ChannelKind::Playback),
            Self::new(ChannelId::Media, "Media", ChannelKind::Playback),
            Self::new(ChannelId::Aux, "Aux", ChannelKind::Playback),
            Self::new(ChannelId::Mic, "Mic", ChannelKind::Capture),
        ]
    }
}

fn deserialize_clamped_volume<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = f32::deserialize(deserializer)?;
    Ok(if raw.is_finite() {
        raw.clamp(0.0, 1.0)
    } else {
        0.0
    })
}

/// Runtime state for a channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelState {
    pub id: ChannelId,
    /// Linear volume clamped to the range `0.0..=1.0`.
    #[serde(deserialize_with = "deserialize_clamped_volume")]
    volume: f32,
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

    pub const fn set_volume(&mut self, volume: f32) {
        self.volume = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    #[must_use]
    pub const fn with_volume(mut self, volume: f32) -> Self {
        self.set_volume(volume);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_include_five_channels() {
        let channels = Channel::defaults();
        assert_eq!(channels.len(), 5);
        assert!(channels.iter().any(|c| c.id == ChannelId::Game));
        assert!(channels.iter().any(|c| c.id == ChannelId::Mic));
    }

    #[test]
    fn volume_is_clamped() {
        let state = ChannelState::new(ChannelId::Game).with_volume(2.0);
        assert!((state.volume() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn deserialize_clamps_out_of_range_volume() {
        let state: ChannelState =
            serde_json::from_str(r#"{"id":"game","volume":2.5,"muted":false}"#)
                .expect("deserialize");
        assert!((state.volume() - 1.0).abs() < f32::EPSILON);

        let negative: ChannelState =
            serde_json::from_str(r#"{"id":"game","volume":-0.5,"muted":false}"#)
                .expect("deserialize");
        assert!(negative.volume().abs() < f32::EPSILON);
    }
}
