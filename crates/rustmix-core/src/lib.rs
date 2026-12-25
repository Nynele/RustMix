//! Minimal core domain model for `RustMix` RMX-7 / RMX-9.
//!
//! Platform-agnostic (no Windows COM, no audio device handles). Contains
//! `ChannelId`, parametric EQ, preset library, and audio effects types.

pub mod channel;
pub mod effects;
pub mod eq;
pub mod preset;

pub use channel::ChannelId;
pub use effects::{
    ChannelEffects, DspCapability, SMART_VOLUME_MAX_DB, SMART_VOLUME_MIN_DB, SmartVolume,
    SpatialAudio, SpatialMode, VOLUME_BOOST_MAX_DB, VolumeBoost,
};
pub use eq::{
    EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MAX_Q, EQ_MIN_FREQ_HZ, EQ_MIN_GAIN_DB, EQ_MIN_Q, EqBand,
    EqMacroSliders, EqRegion, FilterKind, ParametricEq,
};
pub use preset::{ChannelPreset, MAX_FAVORITE_SLOTS, PresetError, PresetLibrary, PresetOrigin};
