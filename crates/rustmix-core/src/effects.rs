//! Per-channel audio effects and honest DSP capability reporting (RMX-9).
//!
//! Includes Spatial Audio (Headphone / Speaker, Performance–Immersion tuning,
//! distance), Volume Boost, and Smart Volume.
//!
//! In Phase 1 (no custom virtual audio driver), Windows' `ISimpleAudioVolume`
//! cannot apply DSP to another process's stream. UI layers MUST inspect
//! [`DspCapability`] and avoid presenting these controls as active when the
//! backend reports [`DspCapability::Unavailable`].

use serde::{Deserialize, Serialize};

/// Maximum positive gain offered by Volume Boost (dB).
pub const VOLUME_BOOST_MAX_DB: f32 = 12.0;
/// Minimum target normalization level for Smart Volume (dBFS).
pub const SMART_VOLUME_MIN_DB: f32 = -24.0;
/// Maximum target normalization level for Smart Volume (dBFS).
pub const SMART_VOLUME_MAX_DB: f32 = 0.0;

/// Reports whether real-time per-channel DSP can actually run right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DspCapability {
    /// Per-channel DSP is wired to an active audio path (Phase 2 virtual device).
    Active,
    /// Per-channel DSP cannot run in the current audio backend.
    Unavailable { reason: String },
}

impl DspCapability {
    /// Honest default for Phase 1 (WASAPI session-volume-only backend).
    pub fn phase1_unavailable() -> Self {
        Self::Unavailable {
            reason: "Requires a virtual audio driver (Phase 2); WASAPI session APIs only control volume and mute.".to_owned(),
        }
    }

    pub const fn is_active(&self) -> bool {
        matches!(self, Self::Active)
    }
}

/// Built-in or user-supplied spatial processing / HRTF preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpatialPreset {
    /// Original stereo width / crossfeed processor (no HRTF dataset required).
    #[default]
    Classic,
    /// Built-in MIT KEMAR dummy-head dataset (normal pinna, Gardner & Martin 1994).
    MitKemarNormal,
    /// Built-in MIT KEMAR dummy-head dataset (large pinna, Gardner & Martin 1994).
    MitKemarLarge,
    /// User-supplied AES69 `.sofa` file (path persisted alongside channel/profile state).
    Custom,
}

impl SpatialPreset {
    pub const ALL: [Self; 4] = [
        Self::Classic,
        Self::MitKemarNormal,
        Self::MitKemarLarge,
        Self::Custom,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::MitKemarNormal => "mit_kemar_normal",
            Self::MitKemarLarge => "mit_kemar_large",
            Self::Custom => "custom",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic (Stereo Width)",
            Self::MitKemarNormal => "MIT KEMAR (Normal Pinna)",
            Self::MitKemarLarge => "MIT KEMAR (Large Pinna)",
            Self::Custom => "Custom SOFA…",
        }
    }

    pub const fn is_hrtf(self) -> bool {
        !matches!(self, Self::Classic)
    }

    /// Attribution/origin notice for built-in presets.
    pub const fn attribution(self) -> &'static str {
        match self {
            Self::Classic => "Built-in stereo width & crossfeed",
            Self::MitKemarNormal | Self::MitKemarLarge => {
                "MIT Media Lab KEMAR (Gardner & Martin, 1994)"
            }
            Self::Custom => "User-provided AES69 SOFA file",
        }
    }

    /// Return the preset corresponding to a dropdown index in [`Self::ALL`].
    pub const fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::Classic),
            1 => Some(Self::MitKemarNormal),
            2 => Some(Self::MitKemarLarge),
            3 => Some(Self::Custom),
            _ => None,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Classic => 0,
            Self::MitKemarNormal => 1,
            Self::MitKemarLarge => 2,
            Self::Custom => 3,
        }
    }
}

/// Persisted preset selection + optional custom `.sofa` file path for a channel/profile.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SpatialPresetConfig {
    #[serde(default)]
    pub preset: SpatialPreset,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_sofa_path: Option<String>,
}

/// Output target mode for spatial audio processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpatialMode {
    #[default]
    Headphone,
    Speaker,
}

/// Spatial audio parameters for a playback channel.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpatialAudio {
    pub enabled: bool,
    pub mode: SpatialMode,
    #[serde(default)]
    pub preset: SpatialPreset,
    /// Performance (`-1.0`) to Immersion (`+1.0`) balance; `0.0` is neutral.
    pub tuning: f32,
    /// Perceived soundstage distance (`0.0` = near, `1.0` = far).
    pub distance: f32,
}

impl Default for SpatialAudio {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: SpatialMode::Headphone,
            preset: SpatialPreset::Classic,
            tuning: 0.0,
            distance: 0.25,
        }
    }
}

impl SpatialAudio {
    pub const fn set_tuning(&mut self, tuning: f32) {
        self.tuning = tuning.clamp(-1.0, 1.0);
    }

    pub const fn set_distance(&mut self, distance: f32) {
        self.distance = distance.clamp(0.0, 1.0);
    }
}

/// Extra linear/dB makeup gain above unity (`0.0..=12.0` dB).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VolumeBoost {
    pub enabled: bool,
    /// Boost amount in dB (`0.0..=12.0`).
    pub gain_db: f32,
}

impl Default for VolumeBoost {
    fn default() -> Self {
        Self {
            enabled: false,
            gain_db: 0.0,
        }
    }
}

impl VolumeBoost {
    pub const fn set_gain_db(&mut self, gain_db: f32) {
        self.gain_db = gain_db.clamp(0.0, VOLUME_BOOST_MAX_DB);
    }
}

/// Dynamic loudness leveling (Smart Volume) parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SmartVolume {
    pub enabled: bool,
    /// Strength of automatic leveling (`0.0..=1.0`).
    pub amount: f32,
    /// Target RMS level in dBFS (`-24.0..=0.0`).
    pub normalize_db: f32,
}

impl Default for SmartVolume {
    fn default() -> Self {
        Self {
            enabled: false,
            amount: 0.5,
            normalize_db: -14.0,
        }
    }
}

impl SmartVolume {
    pub const fn set_amount(&mut self, amount: f32) {
        self.amount = amount.clamp(0.0, 1.0);
    }

    pub const fn set_normalize_db(&mut self, normalize_db: f32) {
        self.normalize_db = normalize_db.clamp(SMART_VOLUME_MIN_DB, SMART_VOLUME_MAX_DB);
    }
}

/// Combined effects block for a single mixer channel.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct ChannelEffects {
    pub spatial: SpatialAudio,
    pub volume_boost: VolumeBoost,
    pub smart_volume: SmartVolume,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase1_capability_is_honestly_unavailable() {
        let cap = DspCapability::phase1_unavailable();
        assert!(!cap.is_active());
        assert!(matches!(cap, DspCapability::Unavailable { .. }));
    }

    #[test]
    fn effect_parameters_are_clamped() {
        let mut effects = ChannelEffects::default();
        effects.spatial.set_tuning(5.0);
        effects.spatial.set_distance(-1.0);
        effects.volume_boost.set_gain_db(24.0);
        effects.smart_volume.set_amount(2.0);
        effects.smart_volume.set_normalize_db(-40.0);

        assert!((effects.spatial.tuning - 1.0).abs() < f32::EPSILON);
        assert!(effects.spatial.distance.abs() < f32::EPSILON);
        assert!((effects.volume_boost.gain_db - VOLUME_BOOST_MAX_DB).abs() < f32::EPSILON);
        assert!((effects.smart_volume.amount - 1.0).abs() < f32::EPSILON);
        assert!((effects.smart_volume.normalize_db - SMART_VOLUME_MIN_DB).abs() < f32::EPSILON);
    }

    #[test]
    fn effects_roundtrip_through_json() {
        let mut effects = ChannelEffects::default();
        effects.spatial.enabled = true;
        effects.spatial.mode = SpatialMode::Speaker;
        effects.spatial.preset = SpatialPreset::MitKemarNormal;
        effects.volume_boost.enabled = true;
        effects.volume_boost.set_gain_db(4.0);
        let json = serde_json::to_string(&effects).expect("serialize");
        let decoded: ChannelEffects = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(effects, decoded);
    }

    #[test]
    fn legacy_spatial_json_defaults_to_classic_preset() {
        let json = r#"{"enabled":true,"mode":"headphone","tuning":0.2,"distance":0.5}"#;
        let decoded: SpatialAudio = serde_json::from_str(json).expect("deserialize legacy");
        assert_eq!(decoded.preset, SpatialPreset::Classic);
        assert!(!decoded.preset.is_hrtf());
    }

    #[test]
    fn spatial_preset_indices_roundtrip() {
        for (i, preset) in SpatialPreset::ALL.iter().copied().enumerate() {
            assert_eq!(preset.index(), i);
            assert_eq!(SpatialPreset::from_index(i), Some(preset));
        }
        assert_eq!(SpatialPreset::from_index(99), None);
    }
}
