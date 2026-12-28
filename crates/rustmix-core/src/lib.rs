//! Core domain model for `RustMix`.
//!
//! This crate is platform-agnostic: no Windows COM, no audio device handles.
//! It defines the concepts the rest of the workspace builds on (channels,
//! routing rules, profiles, `ChatMix` math, versioned config persistence,
//! parametric EQ, preset library, and audio effects).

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
    SpatialAudio, SpatialMode, SpatialPreset, SpatialPresetConfig, VOLUME_BOOST_MAX_DB,
    VolumeBoost,
};
pub use eq::{
    EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MAX_Q, EQ_MIN_FREQ_HZ, EQ_MIN_GAIN_DB, EQ_MIN_Q, EqBand,
    EqMacroSliders, EqRegion, FilterKind, ParametricEq,
};
pub use preset::{ChannelPreset, MAX_FAVORITE_SLOTS, PresetError, PresetLibrary, PresetOrigin};
pub use profile::Profile;
pub use routing::{RouteDecision, RoutingRule};
