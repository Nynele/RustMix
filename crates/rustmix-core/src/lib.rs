//! Core domain model for `RustMix`: channels, routing rules, profiles,
//! `ChatMix` math, and versioned persistence (RMX-4).
//!
//! This crate is platform-agnostic: no Windows COM, no audio device handles.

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
