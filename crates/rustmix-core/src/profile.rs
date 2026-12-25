use serde::{Deserialize, Serialize};

use crate::channel::ChannelState;
use crate::chatmix::ChatMix;
use crate::routing::RoutingRule;

/// A saved mixer configuration snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub channels: Vec<ChannelState>,
    pub chatmix: ChatMix,
    pub routing_rules: Vec<RoutingRule>,
}

impl Profile {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            channels: Vec::new(),
            chatmix: ChatMix::default(),
            routing_rules: Vec::new(),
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
        let json = serde_json::to_string(&profile).expect("serialize");
        let decoded: Profile = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(profile, decoded);
    }
}
