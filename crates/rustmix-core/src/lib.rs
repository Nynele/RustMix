//! Core domain model for `RustMix`: channels, app assignment, and versioned persistence (RMX-4).

pub mod channel;
pub mod chatmix;
pub mod config;

pub use channel::{Channel, ChannelId, ChannelKind, ChannelState};
pub use chatmix::ChatMix;
pub use config::{CONFIG_VERSION, ConfigError, MixerConfig, SessionKey, effective_volume};
