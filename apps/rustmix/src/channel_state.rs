//! Persistent per-channel EQ, effects, Mic DSP, presets, and favorites state.
//!
//! Stored in `%APPDATA%\RustMix\channel_settings.json` (or `$XDG_CONFIG_HOME` on
//! non-Windows). All built-in presets are original to `RustMix`; no third-party
//! preset names, curves, or text are copied.

use std::fs;
use std::path::PathBuf;

use rustmix_core::{
    ChannelEffects, ChannelId, ChannelPreset, MAX_FAVORITE_SLOTS, ParametricEq, PresetLibrary,
    PresetOrigin, SpatialMode,
};
use rustmix_dsp::{MicDspConfig, MicPreset, MicPresetStore};
use serde::{Deserialize, Serialize};

const SETTINGS_VERSION: u32 = 1;

/// Convert a playback [`ChannelId`] (`Game`/`Chat`/`Media`/`Aux`) to array index `0..4`.
pub const fn playback_index(id: ChannelId) -> Option<usize> {
    match id {
        ChannelId::Game => Some(0),
        ChannelId::Chat => Some(1),
        ChannelId::Media => Some(2),
        ChannelId::Aux => Some(3),
        ChannelId::Master | ChannelId::Mic => None,
    }
}

/// Build an original `RustMix` preset library with balanced starter presets on all 4 playback channels.
pub fn build_original_preset_library() -> PresetLibrary {
    let mut lib = PresetLibrary::with_starter_presets();

    let add_if_missing = |lib: &mut PresetLibrary, preset: ChannelPreset| {
        if lib.get(&preset.id).is_none() {
            lib.presets.push(preset);
        }
    };

    // Game starter presets (original curves & names).
    let mut detail_eq = ParametricEq::flat();
    detail_eq.enabled = true;
    detail_eq.set_band_gain_db(0, -2.5);
    detail_eq.set_band_gain_db(1, -1.0);
    detail_eq.set_band_gain_db(4, 3.0);
    detail_eq.set_band_gain_db(5, 2.0);
    add_if_missing(
        &mut lib,
        ChannelPreset {
            id: "builtin.game.crisp_detail".to_owned(),
            name: "Crisp Detail".to_owned(),
            channel: ChannelId::Game,
            origin: PresetOrigin::BuiltIn,
            eq: detail_eq,
            effects: ChannelEffects::default(),
            tags: vec![
                "detail".to_owned(),
                "competitive".to_owned(),
                "clear".to_owned(),
            ],
        },
    );

    let mut cinema_eq = ParametricEq::flat();
    cinema_eq.enabled = true;
    cinema_eq.set_band_gain_db(0, 3.5);
    cinema_eq.set_band_gain_db(1, 2.5);
    cinema_eq.set_band_gain_db(3, -1.0);
    cinema_eq.set_band_gain_db(5, 1.5);
    let mut cinema_fx = ChannelEffects::default();
    cinema_fx.spatial.enabled = true;
    cinema_fx.spatial.mode = SpatialMode::Headphone;
    cinema_fx.spatial.set_tuning(0.6);
    cinema_fx.spatial.set_distance(0.7);
    add_if_missing(
        &mut lib,
        ChannelPreset {
            id: "builtin.game.wide_stage".to_owned(),
            name: "Wide Stage".to_owned(),
            channel: ChannelId::Game,
            origin: PresetOrigin::BuiltIn,
            eq: cinema_eq,
            effects: cinema_fx,
            tags: vec!["story".to_owned(), "wide".to_owned(), "spatial".to_owned()],
        },
    );

    // Chat starter preset.
    let mut smooth_voice = ParametricEq::flat();
    smooth_voice.enabled = true;
    smooth_voice.set_band_gain_db(0, -4.0);
    smooth_voice.set_band_gain_db(1, -1.5);
    smooth_voice.set_band_gain_db(3, 1.5);
    smooth_voice.set_band_gain_db(5, -1.5);
    let mut chat_fx = ChannelEffects::default();
    chat_fx.smart_volume.enabled = true;
    chat_fx.smart_volume.set_amount(0.45);
    add_if_missing(
        &mut lib,
        ChannelPreset {
            id: "builtin.chat.calm_voice".to_owned(),
            name: "Calm Voice".to_owned(),
            channel: ChannelId::Chat,
            origin: PresetOrigin::BuiltIn,
            eq: smooth_voice,
            effects: chat_fx,
            tags: vec!["voice".to_owned(), "gentle".to_owned(), "level".to_owned()],
        },
    );

    // Media starter preset.
    let mut bright_media = ParametricEq::flat();
    bright_media.enabled = true;
    bright_media.set_band_gain_db(1, 1.0);
    bright_media.set_band_gain_db(4, 2.0);
    bright_media.set_band_gain_db(5, 3.0);
    add_if_missing(
        &mut lib,
        ChannelPreset {
            id: "builtin.media.airy_detail".to_owned(),
            name: "Airy Detail".to_owned(),
            channel: ChannelId::Media,
            origin: PresetOrigin::BuiltIn,
            eq: bright_media,
            effects: ChannelEffects::default(),
            tags: vec!["bright".to_owned(), "music".to_owned(), "treble".to_owned()],
        },
    );

    // Aux starter preset.
    let mut night_eq = ParametricEq::flat();
    night_eq.enabled = true;
    night_eq.set_band_gain_db(0, -3.5);
    night_eq.set_band_gain_db(5, -2.0);
    let mut night_fx = ChannelEffects::default();
    night_fx.smart_volume.enabled = true;
    night_fx.smart_volume.set_amount(0.65);
    add_if_missing(
        &mut lib,
        ChannelPreset {
            id: "builtin.aux.late_night".to_owned(),
            name: "Late Night".to_owned(),
            channel: ChannelId::Aux,
            origin: PresetOrigin::BuiltIn,
            eq: night_eq,
            effects: night_fx,
            tags: vec![
                "night".to_owned(),
                "quiet".to_owned(),
                "balanced".to_owned(),
            ],
        },
    );

    lib
}

/// Complete persisted state for all channel pages (`Game`, `Chat`, `Media`, `Aux`, `Mic`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelPagesState {
    pub version: u32,
    pub playback_eqs: [ParametricEq; 4],
    pub playback_effects: [ChannelEffects; 4],
    pub active_playback_presets: [String; 4],
    pub preset_library: PresetLibrary,
    pub mic_config: MicDspConfig,
    pub active_mic_preset: String,
    pub mic_favorites: [Option<String>; MAX_FAVORITE_SLOTS],
    #[serde(skip)]
    pub mic_preset_store: MicPresetStore,
}

impl Default for ChannelPagesState {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            playback_eqs: [
                ParametricEq::flat(),
                ParametricEq::flat(),
                ParametricEq::flat(),
                ParametricEq::flat(),
            ],
            playback_effects: [ChannelEffects::default(); 4],
            active_playback_presets: [
                "builtin.game.flat".to_owned(),
                "builtin.chat.flat".to_owned(),
                "builtin.media.flat".to_owned(),
                "builtin.aux.flat".to_owned(),
            ],
            preset_library: build_original_preset_library(),
            mic_config: MicDspConfig::default(),
            active_mic_preset: "balanced_voice".to_owned(),
            mic_favorites: std::array::from_fn(|_| None),
            mic_preset_store: MicPresetStore::default(),
        }
    }
}

impl ChannelPagesState {
    fn dir() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        base.join("RustMix")
    }

    fn settings_path() -> PathBuf {
        Self::dir().join("channel_settings.json")
    }

    fn mic_presets_path() -> PathBuf {
        Self::dir().join("mic_presets.json")
    }

    pub fn load() -> Self {
        let mut state = fs::read_to_string(Self::settings_path())
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .filter(|s| s.version == SETTINGS_VERSION)
            .unwrap_or_default();

        // Ensure any newly introduced built-in playback presets exist.
        let builtins = build_original_preset_library();
        for preset in builtins.presets {
            if preset.origin == PresetOrigin::BuiltIn
                && state.preset_library.get(&preset.id).is_none()
            {
                state.preset_library.presets.push(preset);
            }
        }

        // Load custom Mic presets alongside built-ins.
        let mic_path = Self::mic_presets_path();
        let mut store = MicPresetStore::new();
        let _ = store.load_from_path(&mic_path);
        state.mic_preset_store = store;
        state
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = Self::dir();
        fs::create_dir_all(&dir).map_err(|e| format!("create config dir failed: {e}"))?;
        let json =
            serde_json::to_string_pretty(self).map_err(|e| format!("serialize settings: {e}"))?;
        fs::write(Self::settings_path(), json)
            .map_err(|e| format!("write settings failed: {e}"))?;
        self.mic_preset_store
            .save_to_path(&Self::mic_presets_path())
            .map_err(|e| format!("write mic presets failed: {e}"))?;
        Ok(())
    }

    /// Apply a playback preset to channel `idx`.
    pub fn apply_playback_preset(&mut self, idx: usize, preset_id: &str) -> bool {
        let Some(preset) = self.preset_library.get(preset_id).cloned() else {
            return false;
        };
        if playback_index(preset.channel) != Some(idx) {
            return false;
        }
        self.playback_eqs[idx] = preset.eq;
        self.playback_effects[idx] = preset.effects;
        self.active_playback_presets[idx] = preset.id;
        true
    }

    /// Apply a Mic preset by ID.
    pub fn apply_mic_preset(&mut self, preset_id: &str) -> bool {
        let Some(preset) = self.mic_preset_store.get(preset_id).cloned() else {
            return false;
        };
        self.mic_config = preset.config;
        self.active_mic_preset = preset.id;
        true
    }

    /// Active playback preset display name.
    pub fn active_playback_preset_name(&self, idx: usize) -> String {
        let id = &self.active_playback_presets[idx];
        self.preset_library
            .get(id)
            .map_or_else(|| "Custom".to_owned(), |p| p.name.clone())
    }

    /// Active Mic preset display name.
    pub fn active_mic_preset_name(&self) -> String {
        self.mic_preset_store
            .get(&self.active_mic_preset)
            .map_or_else(|| "Custom".to_owned(), |p| p.name.clone())
    }

    /// Helper to search Mic presets case-insensitively.
    pub fn search_mic_presets(&self, query: &str) -> Vec<&MicPreset> {
        let needle = query.trim().to_ascii_lowercase();
        self.mic_preset_store
            .list()
            .into_iter()
            .filter(|p| {
                needle.is_empty()
                    || p.name.to_ascii_lowercase().contains(&needle)
                    || p.description.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }

    /// Map a single normalized compressor `level` slider (`0.0..=1.0`) to `CompressorConfig`.
    pub const fn compressor_level_from_config(cfg: &MicDspConfig) -> f32 {
        let ratio_t = ((cfg.compressor.ratio - 1.0) / 5.0).clamp(0.0, 1.0);
        ratio_t
    }

    pub const fn apply_compressor_level(cfg: &mut MicDspConfig, level: f32) {
        let t = level.clamp(0.0, 1.0);
        cfg.compressor.ratio = t.mul_add(5.0, 1.0);
        cfg.compressor.threshold_db = t.mul_add(-20.0, -10.0);
        cfg.compressor.makeup_gain_db = t * 6.0;
    }

    /// Number of occupied Mic favorite slots.
    pub fn mic_favorite_count(&self) -> usize {
        self.mic_favorites.iter().filter(|s| s.is_some()).count()
    }

    /// Next empty slot index (`0..9`) for playback favorites.
    pub fn next_free_playback_slot(&self, ch: ChannelId) -> Option<usize> {
        let slots = self.preset_library.favorites.get(&ch)?;
        slots.iter().position(Option::is_none)
    }

    /// Check if `preset_id` is currently starred in favorites for `ch`.
    pub fn is_playback_favorited(&self, ch: ChannelId, preset_id: &str) -> Option<usize> {
        let slots = self.preset_library.favorites.get(&ch)?;
        slots.iter().position(|s| s.as_deref() == Some(preset_id))
    }

    /// Check if `preset_id` is currently starred in Mic favorites.
    pub fn is_mic_favorited(&self, preset_id: &str) -> Option<usize> {
        self.mic_favorites
            .iter()
            .position(|s| s.as_deref() == Some(preset_id))
    }
}
