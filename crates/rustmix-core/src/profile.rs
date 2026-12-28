use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

use crate::channel::{ChannelId, ChannelState};
use crate::chatmix::ChatMix;
use crate::effects::SpatialPresetConfig;
use crate::routing::RoutingRule;

fn deserialize_unique_channels<'de, D>(deserializer: D) -> Result<Vec<ChannelState>, D::Error>
where
    D: Deserializer<'de>,
{
    let channels = Vec::<ChannelState>::deserialize(deserializer)?;
    let mut seen = HashSet::with_capacity(channels.len());
    for state in &channels {
        if !seen.insert(state.id) {
            return Err(D::Error::custom(format!(
                "duplicate channel state for {:?}",
                state.id
            )));
        }
    }
    Ok(channels)
}

/// A saved mixer configuration snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(deserialize_with = "deserialize_unique_channels")]
    pub channels: Vec<ChannelState>,
    pub chatmix: ChatMix,
    pub routing_rules: Vec<RoutingRule>,
    #[serde(default)]
    pub spatial_presets: BTreeMap<ChannelId, SpatialPresetConfig>,
}

impl Profile {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            channels: Vec::new(),
            chatmix: ChatMix::default(),
            routing_rules: Vec::new(),
            spatial_presets: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::ChannelId;

    #[test]
    fn profile_roundtrips_through_json() {
        let mut profile = Profile::new("Default");
        profile.channels.push(ChannelState::new(ChannelId::Game));
        profile.spatial_presets.insert(
            ChannelId::Game,
            SpatialPresetConfig {
                preset: crate::effects::SpatialPreset::MitKemarLarge,
                custom_sofa_path: None,
            },
        );
        let json = serde_json::to_string(&profile).expect("serialize");
        let decoded: Profile = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(profile, decoded);
    }

    #[test]
    fn profile_rejects_duplicate_channel_states() {
        let json = r#"{
            "name": "Dup",
            "channels": [
                {"id": "game", "volume": 0.5, "muted": false},
                {"id": "game", "volume": 0.8, "muted": true}
            ],
            "chatmix": {"balance": 0.0},
            "routing_rules": []
        }"#;
        let err = serde_json::from_str::<Profile>(json).expect_err("duplicate channel must fail");
        assert!(err.to_string().contains("duplicate channel state"));
    }
}
