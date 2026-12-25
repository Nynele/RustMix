//! Core domain model for `RustMix`: `ChatMix` Game/Chat balance slider (RMX-8).

pub mod channel;
pub mod chatmix;

pub use channel::{Channel, ChannelId, ChannelKind, ChannelState};
pub use chatmix::ChatMix;
