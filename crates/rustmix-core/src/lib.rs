//! Core domain model for `RustMix`.
//!
//! This crate is platform-agnostic: no Windows COM, no audio device handles.
//! It defines the concepts the rest of the workspace builds on (channels,
//! routing rules, profiles, and `ChatMix` math).

pub mod channel;
pub mod chatmix;
pub mod config;
pub mod profile;
pub mod routing;

pub use channel::{Channel, ChannelId, ChannelKind, ChannelState};
pub use chatmix::ChatMix;
pub use config::{CONFIG_VERSION, ConfigError, MixerConfig, SessionKey, effective_volume};
pub use profile::Profile;
pub use routing::{RouteDecision, RoutingRule};
