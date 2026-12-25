use serde::{Deserialize, Serialize};

/// Stable identifier for a mixer channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelId {
    Game,
    Chat,
    Media,
    Aux,
    Mic,
}
