//! Minimal core domain re-exports required by `rustmix-audio` (RMX-3).
//!
//! Full domain model lives in RMX-2 (scaffold) / RMX-4 / RMX-8.

pub mod channel;

pub use channel::{Channel, ChannelId, ChannelKind, ChannelState};
