//! Custom microphone DSP presets and JSON persistence for `RustMix` (RMX-10).
//!
//! Built-in presets are original to `RustMix` and cannot be overwritten or
//! deleted; only user-created custom presets are serialized to disk so
//! built-in defaults stay cleanly versioned with the application.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::mic::{
    BackgroundReductionConfig, CompressorConfig, ImpactReductionConfig, MicDspConfig,
    NoiseCancellationConfig, NoiseGateConfig,
};

const PRESET_FILE_VERSION: u32 = 1;

/// Errors returned when validating or persisting microphone presets.
#[derive(Debug, Error)]
pub enum MicPresetError {
    #[error("preset name cannot be empty")]
    EmptyName,
    #[error("preset not found: {0}")]
    NotFound(String),
    #[error("a preset named '{0}' already exists")]
    DuplicateName(String),
    #[error("built-in preset '{0}' cannot be modified or deleted")]
    BuiltInProtected(String),
    #[error("unsupported preset file version {found} (supported: {supported})")]
    UnsupportedVersion { found: u32, supported: u32 },
    #[error("failed to read presets from {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to write presets to {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to parse presets from {path}: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("failed to serialize presets: {0}")]
    Serialize(#[from] serde_json::Error),
}

/// A named microphone DSP preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicPreset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub config: MicDspConfig,
    #[serde(default)]
    pub builtin: bool,
}

impl MicPreset {
    /// Build a custom (user-owned) microphone preset with sanitized DSP parameters.
    pub fn custom(
        id: impl Into<String>,
        name: impl Into<String>,
        description: impl Into<String>,
        config: &MicDspConfig,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into().trim().to_owned(),
            description: description.into().trim().to_owned(),
            config: config.sanitized(),
            builtin: false,
        }
    }

    /// Original `RustMix` built-in starter presets.
    #[allow(clippy::too_many_lines)]
    pub fn builtins() -> Vec<Self> {
        vec![
            Self {
                id: "balanced_voice".into(),
                name: "Balanced Voice".into(),
                description: "Gentle everyday cleanup with auto noise gate and light compression."
                    .into(),
                config: MicDspConfig::default(),
                builtin: true,
            },
            Self {
                id: "quiet_room".into(),
                name: "Quiet Room".into(),
                description: "Minimal processing for treated or naturally quiet spaces.".into(),
                config: MicDspConfig {
                    input_gain_db: 0.0,
                    muted: false,
                    noise_cancellation: NoiseCancellationConfig {
                        enabled: true,
                        intensity: 0.25,
                    },
                    background_reduction: BackgroundReductionConfig {
                        enabled: false,
                        amount: 0.0,
                    },
                    impact_reduction: ImpactReductionConfig {
                        enabled: true,
                        amount: 0.25,
                        sensitivity: 0.4,
                    },
                    noise_gate: NoiseGateConfig {
                        enabled: true,
                        auto_threshold: true,
                        auto_margin_db: 8.0,
                        ..Default::default()
                    },
                    compressor: CompressorConfig {
                        enabled: true,
                        threshold_db: -18.0,
                        ratio: 2.2,
                        knee_db: 8.0,
                        attack_ms: 10.0,
                        release_ms: 120.0,
                        makeup_gain_db: 1.5,
                    },
                },
                builtin: true,
            },
            Self {
                id: "noisy_desk".into(),
                name: "Noisy Desk".into(),
                description: "Stronger background and click suppression for mechanical keyboards."
                    .into(),
                config: MicDspConfig {
                    input_gain_db: 0.0,
                    muted: false,
                    noise_cancellation: NoiseCancellationConfig {
                        enabled: true,
                        intensity: 0.8,
                    },
                    background_reduction: BackgroundReductionConfig {
                        enabled: true,
                        amount: 0.75,
                    },
                    impact_reduction: ImpactReductionConfig {
                        enabled: true,
                        amount: 0.85,
                        sensitivity: 0.75,
                    },
                    noise_gate: NoiseGateConfig {
                        enabled: true,
                        auto_threshold: true,
                        auto_margin_db: 13.0,
                        hysteresis_db: 4.5,
                        attack_ms: 3.0,
                        hold_ms: 140.0,
                        release_ms: 120.0,
                        range_db: -60.0,
                        threshold_db: -38.0,
                    },
                    compressor: CompressorConfig {
                        enabled: true,
                        threshold_db: -21.0,
                        ratio: 3.5,
                        knee_db: 6.0,
                        attack_ms: 6.0,
                        release_ms: 100.0,
                        makeup_gain_db: 3.5,
                    },
                },
                builtin: true,
            },
            Self {
                id: "broadcast".into(),
                name: "Broadcast".into(),
                description: "Even, forward vocal presence with firmer compression.".into(),
                config: MicDspConfig {
                    input_gain_db: 1.5,
                    muted: false,
                    noise_cancellation: NoiseCancellationConfig {
                        enabled: true,
                        intensity: 0.45,
                    },
                    background_reduction: BackgroundReductionConfig {
                        enabled: true,
                        amount: 0.35,
                    },
                    impact_reduction: ImpactReductionConfig {
                        enabled: true,
                        amount: 0.5,
                        sensitivity: 0.5,
                    },
                    noise_gate: NoiseGateConfig {
                        enabled: true,
                        auto_threshold: true,
                        auto_margin_db: 9.0,
                        range_db: -54.0,
                        ..Default::default()
                    },
                    compressor: CompressorConfig {
                        enabled: true,
                        threshold_db: -24.0,
                        ratio: 4.5,
                        knee_db: 5.0,
                        attack_ms: 5.0,
                        release_ms: 95.0,
                        makeup_gain_db: 5.5,
                    },
                },
                builtin: true,
            },
            Self {
                id: "raw_bypass".into(),
                name: "Raw / Bypass".into(),
                description: "All processing bypassed for clean A/B comparison.".into(),
                config: MicDspConfig {
                    input_gain_db: 0.0,
                    muted: false,
                    noise_cancellation: NoiseCancellationConfig {
                        enabled: false,
                        intensity: 0.0,
                    },
                    background_reduction: BackgroundReductionConfig {
                        enabled: false,
                        amount: 0.0,
                    },
                    impact_reduction: ImpactReductionConfig {
                        enabled: false,
                        amount: 0.0,
                        sensitivity: 0.5,
                    },
                    noise_gate: NoiseGateConfig {
                        enabled: false,
                        ..Default::default()
                    },
                    compressor: CompressorConfig {
                        enabled: false,
                        ..Default::default()
                    },
                },
                builtin: true,
            },
        ]
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct PresetFile {
    version: u32,
    presets: Vec<MicPreset>,
}

/// Manages built-in and user-defined microphone presets with JSON persistence.
#[derive(Debug, Clone)]
pub struct MicPresetStore {
    builtins: Vec<MicPreset>,
    custom: Vec<MicPreset>,
    next_id_seq: u64,
}

impl Default for MicPresetStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MicPresetStore {
    pub fn new() -> Self {
        Self {
            builtins: MicPreset::builtins(),
            custom: Vec::new(),
            next_id_seq: 1,
        }
    }

    /// Default path on Windows: `%APPDATA%\RustMix\mic_presets.json`.
    pub fn default_path() -> PathBuf {
        std::env::var_os("APPDATA").map_or_else(
            || PathBuf::from("mic_presets.json"),
            |base| PathBuf::from(base).join("RustMix").join("mic_presets.json"),
        )
    }

    /// List all presets (built-in presets first, followed by custom presets).
    pub fn list(&self) -> Vec<&MicPreset> {
        self.builtins.iter().chain(self.custom.iter()).collect()
    }

    pub fn builtins(&self) -> &[MicPreset] {
        &self.builtins
    }

    pub fn custom(&self) -> &[MicPreset] {
        &self.custom
    }

    /// Look up any preset (built-in or custom) by ID.
    pub fn get(&self, id: &str) -> Option<&MicPreset> {
        self.builtins
            .iter()
            .chain(self.custom.iter())
            .find(|p| p.id == id)
    }

    fn name_exists(&self, name: &str, ignore_id: Option<&str>) -> bool {
        self.builtins
            .iter()
            .chain(self.custom.iter())
            .any(|p| ignore_id != Some(p.id.as_str()) && p.name.eq_ignore_ascii_case(name))
    }

    fn generate_id(&mut self, name: &str) -> String {
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        let trimmed = slug.trim_matches('_');
        let base = if trimmed.is_empty() {
            "preset"
        } else {
            trimmed
        };
        loop {
            let candidate = format!("custom_{base}_{}", self.next_id_seq);
            self.next_id_seq += 1;
            if self.get(&candidate).is_none() {
                return candidate;
            }
        }
    }

    /// Save a new custom microphone preset and return its generated ID.
    pub fn add_custom(
        &mut self,
        name: &str,
        description: &str,
        config: &MicDspConfig,
    ) -> Result<String, MicPresetError> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err(MicPresetError::EmptyName);
        }
        if self.name_exists(clean_name, None) {
            return Err(MicPresetError::DuplicateName(clean_name.to_owned()));
        }
        let id = self.generate_id(clean_name);
        self.custom
            .push(MicPreset::custom(&id, clean_name, description, config));
        Ok(id)
    }

    /// Update the DSP configuration (and optionally description) of an existing custom preset.
    pub fn update_custom(
        &mut self,
        id: &str,
        description: Option<&str>,
        config: &MicDspConfig,
    ) -> Result<(), MicPresetError> {
        if self.builtins.iter().any(|p| p.id == id) {
            return Err(MicPresetError::BuiltInProtected(id.to_owned()));
        }
        let Some(preset) = self.custom.iter_mut().find(|p| p.id == id) else {
            return Err(MicPresetError::NotFound(id.to_owned()));
        };
        preset.config = config.sanitized();
        if let Some(desc) = description {
            desc.trim().clone_into(&mut preset.description);
        }
        Ok(())
    }

    /// Rename an existing custom preset.
    pub fn rename_custom(&mut self, id: &str, new_name: &str) -> Result<(), MicPresetError> {
        if self.builtins.iter().any(|p| p.id == id) {
            return Err(MicPresetError::BuiltInProtected(id.to_owned()));
        }
        let clean_name = new_name.trim();
        if clean_name.is_empty() {
            return Err(MicPresetError::EmptyName);
        }
        if self.name_exists(clean_name, Some(id)) {
            return Err(MicPresetError::DuplicateName(clean_name.to_owned()));
        }
        let Some(preset) = self.custom.iter_mut().find(|p| p.id == id) else {
            return Err(MicPresetError::NotFound(id.to_owned()));
        };
        clean_name.clone_into(&mut preset.name);
        Ok(())
    }

    /// Delete a custom preset by ID. Built-in presets cannot be deleted.
    pub fn delete_custom(&mut self, id: &str) -> Result<(), MicPresetError> {
        if self.builtins.iter().any(|p| p.id == id) {
            return Err(MicPresetError::BuiltInProtected(id.to_owned()));
        }
        let Some(idx) = self.custom.iter().position(|p| p.id == id) else {
            return Err(MicPresetError::NotFound(id.to_owned()));
        };
        self.custom.remove(idx);
        Ok(())
    }

    /// Load custom presets from a JSON file at `path`.
    ///
    /// Built-in presets are always present even if the file is missing.
    pub fn load_from_path(&mut self, path: &Path) -> Result<(), MicPresetError> {
        if !path.exists() {
            return Ok(());
        }
        let bytes = std::fs::read(path).map_err(|source| MicPresetError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let file: PresetFile =
            serde_json::from_slice(&bytes).map_err(|source| MicPresetError::Parse {
                path: path.to_path_buf(),
                source,
            })?;
        if file.version != PRESET_FILE_VERSION {
            return Err(MicPresetError::UnsupportedVersion {
                found: file.version,
                supported: PRESET_FILE_VERSION,
            });
        }
        self.custom = file
            .presets
            .into_iter()
            .map(|mut p| {
                p.builtin = false;
                p.config = p.config.sanitized();
                p
            })
            .collect();
        Ok(())
    }

    /// Persist custom presets to a JSON file at `path`.
    pub fn save_to_path(&self, path: &Path) -> Result<(), MicPresetError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| MicPresetError::Write {
                path: path.to_path_buf(),
                source,
            })?;
        }
        let payload = PresetFile {
            version: PRESET_FILE_VERSION,
            presets: self.custom.clone(),
        };
        let mut bytes = serde_json::to_vec_pretty(&payload)?;
        bytes.push(b'\n');
        std::fs::write(path, bytes).map_err(|source| MicPresetError::Write {
            path: path.to_path_buf(),
            source,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_present_and_protected() {
        let mut store = MicPresetStore::new();
        assert_eq!(store.builtins().len(), 5);
        assert!(store.get("balanced_voice").is_some());
        assert!(matches!(
            store.delete_custom("balanced_voice"),
            Err(MicPresetError::BuiltInProtected(_))
        ));
        assert!(matches!(
            store.rename_custom("quiet_room", "My Room"),
            Err(MicPresetError::BuiltInProtected(_))
        ));
    }

    #[test]
    fn custom_crud_and_validation() {
        let mut store = MicPresetStore::new();
        let cfg = MicDspConfig {
            input_gain_db: 2.0,
            ..Default::default()
        };

        assert!(matches!(
            store.add_custom("   ", "desc", &cfg),
            Err(MicPresetError::EmptyName)
        ));
        assert!(matches!(
            store.add_custom("balanced voice", "dup", &cfg),
            Err(MicPresetError::DuplicateName(_))
        ));

        let id = store
            .add_custom("Late Night", "Soft voice for night sessions", &cfg)
            .expect("add");
        assert_eq!(store.custom().len(), 1);
        assert_eq!(store.get(&id).expect("get").name, "Late Night");

        store.rename_custom(&id, "Night Whisper").expect("rename");
        assert_eq!(store.get(&id).expect("get").name, "Night Whisper");

        let updated = MicDspConfig {
            input_gain_db: 5.0,
            ..cfg
        };
        store
            .update_custom(&id, Some("Updated description"), &updated)
            .expect("update");
        let saved = store.get(&id).expect("get");
        assert!((saved.config.input_gain_db - 5.0).abs() < f32::EPSILON);
        assert_eq!(saved.description, "Updated description");

        store.delete_custom(&id).expect("delete");
        assert!(store.custom().is_empty());
    }

    #[test]
    fn persists_and_reloads_custom_presets() {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "rustmix_mic_presets_test_{}.json",
            std::process::id()
        ));

        let mut store = MicPresetStore::new();
        let cfg = MicDspConfig {
            input_gain_db: 3.5,
            ..Default::default()
        };
        let id = store
            .add_custom("Podcast", "Warm close-mic setup", &cfg)
            .expect("add");
        store.save_to_path(&path).expect("save");

        let mut reloaded = MicPresetStore::new();
        reloaded.load_from_path(&path).expect("load");
        let _ = std::fs::remove_file(&path);

        assert_eq!(reloaded.custom().len(), 1);
        let preset = reloaded.get(&id).expect("preset");
        assert_eq!(preset.name, "Podcast");
        assert!(!preset.builtin);
        assert!((preset.config.input_gain_db - 3.5).abs() < f32::EPSILON);
    }
}
