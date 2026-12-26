//! Per-channel preset library with search, 9 favorite slots, and custom presets (RMX-7).
//!
//! All built-in presets defined here are original neutral starting points for
//! `RustMix`. No third-party presets, names, or assets are copied.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::channel::ChannelId;
use crate::effects::ChannelEffects;
use crate::eq::ParametricEq;

/// Number of quick-access favorite slots per channel.
pub const MAX_FAVORITE_SLOTS: usize = 9;

/// Distinguishes shipped starter presets from user-created presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetOrigin {
    BuiltIn,
    Custom,
}

/// A saved EQ + effects preset scoped to a specific channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelPreset {
    pub id: String,
    pub name: String,
    pub channel: ChannelId,
    pub origin: PresetOrigin,
    pub eq: ParametricEq,
    pub effects: ChannelEffects,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl ChannelPreset {
    pub fn custom(
        id: impl Into<String>,
        name: impl Into<String>,
        channel: ChannelId,
        eq: ParametricEq,
        effects: ChannelEffects,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            channel,
            origin: PresetOrigin::Custom,
            eq,
            effects,
            tags: Vec::new(),
        }
    }

    pub fn matches_query(&self, query: &str) -> bool {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return true;
        }
        self.name.to_ascii_lowercase().contains(&needle)
            || self
                .tags
                .iter()
                .any(|tag| tag.to_ascii_lowercase().contains(&needle))
    }
}

/// Errors raised when mutating a [`PresetLibrary`].
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PresetError {
    #[error("preset name cannot be empty")]
    EmptyName,
    #[error("preset id `{0}` already exists")]
    DuplicateId(String),
    #[error("preset `{0}` not found")]
    NotFound(String),
    #[error("cannot delete built-in preset `{0}`")]
    CannotDeleteBuiltIn(String),
    #[error("favorite slot {0} is out of range (expected 0..{MAX_FAVORITE_SLOTS})")]
    InvalidSlot(usize),
    #[error("preset `{preset_id}` belongs to {actual:?}, not {expected:?}")]
    ChannelMismatch {
        preset_id: String,
        expected: ChannelId,
        actual: ChannelId,
    },
    #[error("expected custom preset origin for `{0}`")]
    NotCustom(String),
}

/// Collection of presets and per-channel favorite slot assignments.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PresetLibrary {
    pub presets: Vec<ChannelPreset>,
    pub favorites: BTreeMap<ChannelId, [Option<String>; MAX_FAVORITE_SLOTS]>,
}

impl PresetLibrary {
    /// Library pre-populated with a minimal set of original, neutral starter presets.
    #[allow(clippy::too_many_lines)]
    pub fn with_starter_presets() -> Self {
        let mut library = Self::default();
        for (channel, slug) in [
            (ChannelId::Game, "game"),
            (ChannelId::Chat, "chat"),
            (ChannelId::Media, "media"),
            (ChannelId::Aux, "aux"),
            (ChannelId::Mic, "mic"),
        ] {
            library.presets.push(ChannelPreset {
                id: format!("builtin.{slug}.flat"),
                name: "Flat".to_owned(),
                channel,
                origin: PresetOrigin::BuiltIn,
                eq: ParametricEq::flat(),
                effects: ChannelEffects::default(),
                tags: vec!["neutral".to_owned(), "default".to_owned()],
            });
        }

        // Game built-ins (original RustMix curves)
        let mut footsteps_eq = ParametricEq::flat();
        footsteps_eq.enabled = true;
        footsteps_eq.set_band_gain_db(0, -3.5);
        footsteps_eq.set_band_gain_db(1, -1.5);
        footsteps_eq.set_band_gain_db(3, 2.5);
        footsteps_eq.set_band_gain_db(4, 3.5);
        footsteps_eq.set_band_gain_db(5, 1.5);
        library.presets.push(ChannelPreset {
            id: "builtin.game.detail_focus".to_owned(),
            name: "Detail Focus".to_owned(),
            channel: ChannelId::Game,
            origin: PresetOrigin::BuiltIn,
            eq: footsteps_eq,
            effects: ChannelEffects::default(),
            tags: vec![
                "competitive".to_owned(),
                "cues".to_owned(),
                "fps".to_owned(),
            ],
        });

        let mut cinematic_eq = ParametricEq::flat();
        cinematic_eq.enabled = true;
        cinematic_eq.set_band_gain_db(0, 3.5);
        cinematic_eq.set_band_gain_db(1, 2.0);
        cinematic_eq.set_band_gain_db(3, 0.5);
        cinematic_eq.set_band_gain_db(5, 2.0);
        let mut cinematic_fx = ChannelEffects::default();
        cinematic_fx.spatial.enabled = true;
        cinematic_fx.spatial.tuning = 0.65;
        cinematic_fx.spatial.distance = 0.55;
        library.presets.push(ChannelPreset {
            id: "builtin.game.wide_cinema".to_owned(),
            name: "Wide Cinema".to_owned(),
            channel: ChannelId::Game,
            origin: PresetOrigin::BuiltIn,
            eq: cinematic_eq,
            effects: cinematic_fx,
            tags: vec!["story".to_owned(), "immersion".to_owned()],
        });

        // Media built-ins
        let mut warm_eq = ParametricEq::flat();
        warm_eq.enabled = true;
        warm_eq.set_band_gain_db(0, 2.5);
        warm_eq.set_band_gain_db(1, 2.0);
        warm_eq.set_band_gain_db(5, -1.0);
        library.presets.push(ChannelPreset {
            id: "builtin.media.warm".to_owned(),
            name: "Warm Balance".to_owned(),
            channel: ChannelId::Media,
            origin: PresetOrigin::BuiltIn,
            eq: warm_eq,
            effects: ChannelEffects::default(),
            tags: vec!["warm".to_owned(), "music".to_owned()],
        });

        let mut crisp_eq = ParametricEq::flat();
        crisp_eq.enabled = true;
        crisp_eq.set_band_gain_db(0, 1.5);
        crisp_eq.set_band_gain_db(2, -1.0);
        crisp_eq.set_band_gain_db(4, 2.0);
        crisp_eq.set_band_gain_db(5, 3.0);
        library.presets.push(ChannelPreset {
            id: "builtin.media.crisp_air".to_owned(),
            name: "Crisp Air".to_owned(),
            channel: ChannelId::Media,
            origin: PresetOrigin::BuiltIn,
            eq: crisp_eq,
            effects: ChannelEffects::default(),
            tags: vec![
                "bright".to_owned(),
                "music".to_owned(),
                "acoustic".to_owned(),
            ],
        });

        // Chat built-ins
        let mut clarity_eq = ParametricEq::flat();
        clarity_eq.enabled = true;
        clarity_eq.set_band_gain_db(0, -3.0);
        clarity_eq.set_band_gain_db(3, 2.0);
        clarity_eq.set_band_gain_db(4, 2.5);
        library.presets.push(ChannelPreset {
            id: "builtin.chat.clarity".to_owned(),
            name: "Voice Clarity".to_owned(),
            channel: ChannelId::Chat,
            origin: PresetOrigin::BuiltIn,
            eq: clarity_eq,
            effects: ChannelEffects::default(),
            tags: vec!["voice".to_owned(), "speech".to_owned()],
        });

        let mut smooth_talk_eq = ParametricEq::flat();
        smooth_talk_eq.enabled = true;
        smooth_talk_eq.set_band_gain_db(0, -4.0);
        smooth_talk_eq.set_band_gain_db(2, 1.5);
        smooth_talk_eq.set_band_gain_db(5, -1.5);
        let mut smooth_fx = ChannelEffects::default();
        smooth_fx.smart_volume.enabled = true;
        smooth_fx.smart_volume.amount = 0.45;
        library.presets.push(ChannelPreset {
            id: "builtin.chat.even_calls".to_owned(),
            name: "Even Calls".to_owned(),
            channel: ChannelId::Chat,
            origin: PresetOrigin::BuiltIn,
            eq: smooth_talk_eq,
            effects: smooth_fx,
            tags: vec!["calls".to_owned(), "level".to_owned()],
        });

        // Aux built-in
        let mut ambient_eq = ParametricEq::flat();
        ambient_eq.enabled = true;
        ambient_eq.set_band_gain_db(0, -1.5);
        ambient_eq.set_band_gain_db(3, -1.0);
        ambient_eq.set_band_gain_db(5, 1.5);
        library.presets.push(ChannelPreset {
            id: "builtin.aux.gentle_bg".to_owned(),
            name: "Gentle Background".to_owned(),
            channel: ChannelId::Aux,
            origin: PresetOrigin::BuiltIn,
            eq: ambient_eq,
            effects: ChannelEffects::default(),
            tags: vec!["background".to_owned(), "subtle".to_owned()],
        });

        library
    }

    pub fn get(&self, id: &str) -> Option<&ChannelPreset> {
        self.presets.iter().find(|p| p.id == id)
    }

    /// Return all presets for `channel` matching `query` (case-insensitive on name and tags).
    pub fn search(&self, channel: ChannelId, query: &str) -> Vec<&ChannelPreset> {
        self.presets
            .iter()
            .filter(|p| p.channel == channel && p.matches_query(query))
            .collect()
    }

    /// Add a user-created preset.
    pub fn add_custom(&mut self, preset: ChannelPreset) -> Result<(), PresetError> {
        if preset.origin != PresetOrigin::Custom {
            return Err(PresetError::NotCustom(preset.id));
        }
        if preset.name.trim().is_empty() {
            return Err(PresetError::EmptyName);
        }
        if self.presets.iter().any(|p| p.id == preset.id) {
            return Err(PresetError::DuplicateId(preset.id));
        }
        self.presets.push(preset);
        Ok(())
    }

    /// Rename a custom preset by ID.
    pub fn rename_custom(&mut self, id: &str, new_name: &str) -> Result<(), PresetError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(PresetError::EmptyName);
        }
        let Some(preset) = self.presets.iter_mut().find(|p| p.id == id) else {
            return Err(PresetError::NotFound(id.to_owned()));
        };
        if preset.origin == PresetOrigin::BuiltIn {
            return Err(PresetError::CannotDeleteBuiltIn(id.to_owned()));
        }
        trimmed.clone_into(&mut preset.name);
        Ok(())
    }

    /// Update the EQ and effects of an existing custom preset.
    pub fn update_custom(
        &mut self,
        id: &str,
        eq: ParametricEq,
        effects: ChannelEffects,
    ) -> Result<(), PresetError> {
        let Some(preset) = self.presets.iter_mut().find(|p| p.id == id) else {
            return Err(PresetError::NotFound(id.to_owned()));
        };
        if preset.origin == PresetOrigin::BuiltIn {
            return Err(PresetError::CannotDeleteBuiltIn(id.to_owned()));
        }
        preset.eq = eq;
        preset.effects = effects;
        Ok(())
    }

    /// Remove a custom preset and clear any favorite slot referencing it.
    pub fn remove_custom(&mut self, id: &str) -> Result<ChannelPreset, PresetError> {
        let Some(index) = self.presets.iter().position(|p| p.id == id) else {
            return Err(PresetError::NotFound(id.to_owned()));
        };
        if self.presets[index].origin == PresetOrigin::BuiltIn {
            return Err(PresetError::CannotDeleteBuiltIn(id.to_owned()));
        }
        let removed = self.presets.remove(index);
        for slots in self.favorites.values_mut() {
            for slot in slots.iter_mut() {
                if slot.as_deref() == Some(id) {
                    *slot = None;
                }
            }
        }
        Ok(removed)
    }

    /// Assign or clear a favorite slot (`0..9`) for `channel`.
    pub fn set_favorite_slot(
        &mut self,
        channel: ChannelId,
        slot: usize,
        preset_id: Option<String>,
    ) -> Result<(), PresetError> {
        if slot >= MAX_FAVORITE_SLOTS {
            return Err(PresetError::InvalidSlot(slot));
        }
        if let Some(ref id) = preset_id {
            let Some(preset) = self.get(id) else {
                return Err(PresetError::NotFound(id.clone()));
            };
            if preset.channel != channel {
                return Err(PresetError::ChannelMismatch {
                    preset_id: id.clone(),
                    expected: channel,
                    actual: preset.channel,
                });
            }
        }
        let entry = self
            .favorites
            .entry(channel)
            .or_insert_with(|| std::array::from_fn(|_| None));
        entry[slot] = preset_id;
        Ok(())
    }

    /// Resolve the 9 favorite slots for `channel`.
    pub fn favorite_slots(
        &self,
        channel: ChannelId,
    ) -> [Option<&ChannelPreset>; MAX_FAVORITE_SLOTS] {
        std::array::from_fn(|idx| {
            self.favorites
                .get(&channel)
                .and_then(|slots| slots[idx].as_deref())
                .and_then(|id| self.get(id))
        })
    }

    /// Number of occupied favorite slots for `channel` (`0..=9`).
    pub fn favorite_count(&self, channel: ChannelId) -> usize {
        self.favorites
            .get(&channel)
            .map_or(0, |slots| slots.iter().filter(|s| s.is_some()).count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_library_supports_search() {
        let lib = PresetLibrary::with_starter_presets();
        let all_media = lib.search(ChannelId::Media, "");
        assert_eq!(all_media.len(), 3);

        let music = lib.search(ChannelId::Media, "WARM");
        assert_eq!(music.len(), 1);
        assert_eq!(music[0].id, "builtin.media.warm");
    }

    #[test]
    fn custom_presets_and_nine_favorite_slots_work() {
        let mut lib = PresetLibrary::with_starter_presets();
        let custom = ChannelPreset::custom(
            "custom.game.my_mix",
            "My Mix",
            ChannelId::Game,
            ParametricEq::flat(),
            ChannelEffects::default(),
        );
        lib.add_custom(custom).expect("add custom");

        lib.set_favorite_slot(ChannelId::Game, 0, Some("builtin.game.flat".to_owned()))
            .expect("slot 0");
        lib.set_favorite_slot(ChannelId::Game, 8, Some("custom.game.my_mix".to_owned()))
            .expect("slot 8");
        assert_eq!(lib.favorite_count(ChannelId::Game), 2);
        assert_eq!(
            lib.set_favorite_slot(ChannelId::Game, 9, None),
            Err(PresetError::InvalidSlot(9))
        );
        assert!(matches!(
            lib.set_favorite_slot(ChannelId::Game, 1, Some("builtin.chat.clarity".to_owned())),
            Err(PresetError::ChannelMismatch { .. })
        ));

        lib.remove_custom("custom.game.my_mix")
            .expect("remove custom");
        assert_eq!(lib.favorite_count(ChannelId::Game), 1);
        assert!(lib.favorite_slots(ChannelId::Game)[8].is_none());
    }

    #[test]
    fn cannot_delete_builtin_preset() {
        let mut lib = PresetLibrary::with_starter_presets();
        assert_eq!(
            lib.remove_custom("builtin.game.flat"),
            Err(PresetError::CannotDeleteBuiltIn(
                "builtin.game.flat".to_owned()
            ))
        );
    }

    #[test]
    fn preset_library_roundtrips_through_json() {
        let mut lib = PresetLibrary::with_starter_presets();
        lib.set_favorite_slot(ChannelId::Chat, 0, Some("builtin.chat.clarity".to_owned()))
            .expect("favorite");
        let json = serde_json::to_string(&lib).expect("serialize");
        let decoded: PresetLibrary = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(lib, decoded);
    }
}
