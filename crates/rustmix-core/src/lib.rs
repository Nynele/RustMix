//! Core domain model for `RustMix`: channels, routing rules, profiles,
//! `ChatMix` math, parametric EQ, presets, audio effects, and versioned persistence.
//!
//! This crate is platform-agnostic: no Windows COM, no audio device handles.

pub mod channel;
pub mod chatmix;
pub mod config;
pub mod effects;
pub mod eq;
pub mod preset;
pub mod profile;
pub mod routing;

pub use channel::{Channel, ChannelId, ChannelKind, ChannelState};
pub use chatmix::ChatMix;
pub use config::{CONFIG_VERSION, ConfigError, MixerConfig, SessionKey, effective_volume};
pub use effects::{
    ChannelEffects, DspCapability, SMART_VOLUME_MAX_DB, SMART_VOLUME_MIN_DB, SmartVolume,
    SpatialAudio, SpatialMode, VOLUME_BOOST_MAX_DB, VolumeBoost,
};
pub use eq::{
    EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MAX_Q, EQ_MIN_FREQ_HZ, EQ_MIN_GAIN_DB, EQ_MIN_Q, EqBand,
    EqMacroSliders, EqRegion, FilterKind, ParametricEq,
};
pub use preset::{ChannelPreset, MAX_FAVORITE_SLOTS, PresetError, PresetLibrary, PresetOrigin};
pub use profile::Profile;
pub use routing::{RouteDecision, RoutingRule};
