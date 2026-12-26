use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use rustmix_core::ChannelId;
use rustmix_updater::UpdateChannel;
use serde::{Deserialize, Serialize};

pub const DEFAULT_ACCENT: [u8; 3] = [245, 148, 66];
pub const MAX_VOLUME: f32 = 1.5;

pub const ACCENT_PRESETS: [(&str, [u8; 3]); 7] = [
    ("Amber", [245, 148, 66]),
    ("Blue", [0, 120, 212]),
    ("Teal", [0, 168, 162]),
    ("Green", [56, 178, 104]),
    ("Purple", [152, 102, 238]),
    ("Pink", [224, 82, 154]),
    ("Red", [220, 76, 76]),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

impl ThemeMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MaterialKind {
    #[default]
    Mica,
    Acrylic,
    Opaque,
}

impl MaterialKind {
    pub const ALL: [Self; 3] = [Self::Mica, Self::Acrylic, Self::Opaque];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mica => "Mica",
            Self::Acrylic => "Acrylic",
            Self::Opaque => "Opaque",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EqBandConfig {
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

pub const fn default_eq_bands() -> [EqBandConfig; 5] {
    [
        EqBandConfig {
            freq_hz: 80.0,
            gain_db: 0.0,
            q: 0.85,
        },
        EqBandConfig {
            freq_hz: 260.0,
            gain_db: 0.0,
            q: 1.0,
        },
        EqBandConfig {
            freq_hz: 1_000.0,
            gain_db: 0.0,
            q: 1.1,
        },
        EqBandConfig {
            freq_hz: 4_000.0,
            gain_db: 0.0,
            q: 1.0,
        },
        EqBandConfig {
            freq_hz: 12_000.0,
            gain_db: 0.0,
            q: 0.85,
        },
    ]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpatialTarget {
    #[default]
    Headphones,
    Speakers,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelPageConfig {
    pub active_preset: String,
    pub eq_enabled: bool,
    pub bands: [EqBandConfig; 5],
    pub spatial_enabled: bool,
    pub spatial_target: SpatialTarget,
    /// `0.0` = Performance, `1.0` = Immersion
    pub spatial_immersion: f32,
    /// `0.0..=100.0`
    pub spatial_distance: f32,
    pub boost_enabled: bool,
    /// `0.0..=12.0` dB
    pub boost_db: f32,
    pub smart_vol_enabled: bool,
    /// `0.0..=1.0`
    pub smart_vol_level: f32,
}

impl Default for ChannelPageConfig {
    fn default() -> Self {
        Self {
            active_preset: "Flat".to_owned(),
            eq_enabled: true,
            bands: default_eq_bands(),
            spatial_enabled: false,
            spatial_target: SpatialTarget::Headphones,
            spatial_immersion: 0.5,
            spatial_distance: 75.0,
            boost_enabled: false,
            boost_db: 0.0,
            smart_vol_enabled: false,
            smart_vol_level: 0.35,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MicPageConfig {
    pub active_preset: String,
    pub nc_enabled: bool,
    pub nc_strength: f32,
    pub gate_enabled: bool,
    pub gate_threshold_db: f32,
    pub compressor_enabled: bool,
    pub compressor_level: f32,
}

impl Default for MicPageConfig {
    fn default() -> Self {
        Self {
            active_preset: "Natural".to_owned(),
            nc_enabled: false,
            nc_strength: 0.65,
            gate_enabled: false,
            gate_threshold_db: -48.0,
            compressor_enabled: false,
            compressor_level: 0.35,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PresetItem {
    pub name: String,
    pub channel: ChannelId,
    pub built_in: bool,
    pub playback: Option<ChannelPageConfig>,
    pub mic: Option<MicPageConfig>,
}

pub fn built_in_presets() -> Vec<PresetItem> {
    let pb = |channel, name: &str, gains: [f32; 5], spatial: bool, boost_db: f32| {
        let mut bands = default_eq_bands();
        for (band, gain) in bands.iter_mut().zip(gains) {
            band.gain_db = gain;
        }
        PresetItem {
            name: name.to_owned(),
            channel,
            built_in: true,
            playback: Some(ChannelPageConfig {
                active_preset: name.to_owned(),
                eq_enabled: true,
                bands,
                spatial_enabled: spatial,
                boost_enabled: boost_db > 0.0,
                boost_db,
                ..ChannelPageConfig::default()
            }),
            mic: None,
        }
    };

    vec![
        pb(ChannelId::Game, "Flat", [0.0; 5], false, 0.0),
        pb(
            ChannelId::Game,
            "Tactical clarity",
            [-2.0, -1.0, 1.5, 4.0, 2.5],
            true,
            0.0,
        ),
        pb(
            ChannelId::Game,
            "Story depth",
            [3.5, 1.5, 0.0, 1.5, 2.0],
            true,
            1.0,
        ),
        pb(ChannelId::Chat, "Flat", [0.0; 5], false, 0.0),
        pb(
            ChannelId::Chat,
            "Clear speech",
            [-4.0, -1.0, 3.0, 2.5, 1.0],
            false,
            1.5,
        ),
        pb(
            ChannelId::Chat,
            "Warm voice",
            [-1.5, 2.0, 1.5, 0.5, -0.5],
            false,
            0.0,
        ),
        pb(ChannelId::Media, "Flat", [0.0; 5], false, 0.0),
        pb(
            ChannelId::Media,
            "Warm studio",
            [3.0, 1.0, 0.0, 1.5, 2.5],
            false,
            0.0,
        ),
        pb(
            ChannelId::Media,
            "Crisp detail",
            [1.0, -0.5, 1.0, 3.0, 4.0],
            false,
            0.0,
        ),
        pb(ChannelId::Aux, "Flat", [0.0; 5], false, 0.0),
        pb(
            ChannelId::Aux,
            "Balanced aux",
            [0.5, 0.5, 0.0, 0.5, 0.5],
            false,
            0.0,
        ),
        pb(
            ChannelId::Aux,
            "Soft background",
            [-2.0, -1.0, -2.5, -1.5, -1.0],
            false,
            0.0,
        ),
        PresetItem {
            name: "Natural".to_owned(),
            channel: ChannelId::Mic,
            built_in: true,
            playback: None,
            mic: Some(MicPageConfig::default()),
        },
        PresetItem {
            name: "Broadcast voice".to_owned(),
            channel: ChannelId::Mic,
            built_in: true,
            playback: None,
            mic: Some(MicPageConfig {
                active_preset: "Broadcast voice".to_owned(),
                nc_enabled: true,
                nc_strength: 0.75,
                gate_enabled: true,
                gate_threshold_db: -44.0,
                compressor_enabled: true,
                compressor_level: 0.55,
            }),
        },
        PresetItem {
            name: "Quiet room".to_owned(),
            channel: ChannelId::Mic,
            built_in: true,
            playback: None,
            mic: Some(MicPageConfig {
                active_preset: "Quiet room".to_owned(),
                nc_enabled: true,
                nc_strength: 0.5,
                gate_enabled: true,
                gate_threshold_db: -52.0,
                compressor_enabled: true,
                compressor_level: 0.3,
            }),
        },
    ]
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuiConfig {
    pub theme_mode: ThemeMode,
    pub accent_rgb: [u8; 3],
    pub use_system_accent: bool,
    pub material: MaterialKind,
    pub start_with_windows: bool,
    pub start_in_background: bool,
    pub minimize_to_tray: bool,
    pub update_channel: UpdateChannel,
    pub auto_check_updates: bool,
    pub volumes: HashMap<ChannelId, f32>,
    pub mutes: HashMap<ChannelId, bool>,
    pub selected_devices: HashMap<ChannelId, String>,
    /// Keyed by normalized lowercase app key (`app_path` or clean display name).
    pub assignments: HashMap<String, ChannelId>,
    pub chat_mix: f32,
    pub playback_pages: HashMap<ChannelId, ChannelPageConfig>,
    pub mic_page: MicPageConfig,
    pub custom_presets: Vec<PresetItem>,
}

impl Default for GpuiConfig {
    fn default() -> Self {
        let mut volumes = HashMap::new();
        let mut mutes = HashMap::new();
        let mut playback_pages = HashMap::new();
        for id in [
            ChannelId::Master,
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
            ChannelId::Mic,
        ] {
            volumes.insert(id, 1.0);
            mutes.insert(id, false);
        }
        for id in [
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
        ] {
            playback_pages.insert(id, ChannelPageConfig::default());
        }
        Self {
            theme_mode: ThemeMode::Dark,
            accent_rgb: DEFAULT_ACCENT,
            use_system_accent: false,
            material: MaterialKind::Mica,
            start_with_windows: false,
            start_in_background: false,
            minimize_to_tray: true,
            update_channel: UpdateChannel::Development,
            auto_check_updates: true,
            volumes,
            mutes,
            selected_devices: HashMap::new(),
            assignments: HashMap::new(),
            chat_mix: 0.0,
            playback_pages,
            mic_page: MicPageConfig::default(),
            custom_presets: Vec::new(),
        }
    }
}

impl GpuiConfig {
    pub fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        base.join("RustMix").join("gpui_config.json")
    }

    pub fn load() -> Self {
        let mut cfg = fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default();
        cfg.sanitize();
        cfg
    }

    fn sanitize(&mut self) {
        for v in self.volumes.values_mut() {
            *v = if v.is_finite() {
                v.clamp(0.0, MAX_VOLUME)
            } else {
                1.0
            };
        }
        for id in [
            ChannelId::Master,
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
            ChannelId::Mic,
        ] {
            self.volumes.entry(id).or_insert(1.0);
            self.mutes.entry(id).or_insert(false);
        }
        for id in [
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
        ] {
            self.playback_pages.entry(id).or_default();
        }
        self.chat_mix = if self.chat_mix.is_finite() {
            self.chat_mix.clamp(-1.0, 1.0)
        } else {
            0.0
        };
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, &json).is_ok() {
                let _ = fs::rename(&tmp, &path);
            } else {
                let _ = fs::write(path, json);
            }
        }
    }

    pub fn volume(&self, id: ChannelId) -> f32 {
        self.volumes
            .get(&id)
            .copied()
            .unwrap_or(1.0)
            .clamp(0.0, MAX_VOLUME)
    }

    pub fn muted(&self, id: ChannelId) -> bool {
        self.mutes.get(&id).copied().unwrap_or(false)
    }

    pub fn all_presets_for(&self, channel: ChannelId) -> Vec<PresetItem> {
        let mut out: Vec<PresetItem> = built_in_presets()
            .into_iter()
            .filter(|p| p.channel == channel)
            .collect();
        out.extend(
            self.custom_presets
                .iter()
                .filter(|p| p.channel == channel)
                .cloned(),
        );
        out
    }
}

pub fn format_hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

pub fn parse_hex_color(raw: &str) -> Option<[u8; 3]> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&trimmed[0..2], 16).ok()?;
    let g = u8::from_str_radix(&trimmed[2..4], 16).ok()?;
    let b = u8::from_str_radix(&trimmed[4..6], 16).ok()?;
    Some([r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_roundtrip() {
        assert_eq!(parse_hex_color("#F59442"), Some([245, 148, 66]));
        assert_eq!(parse_hex_color("0078d4"), Some([0, 120, 212]));
        assert_eq!(parse_hex_color("#12345"), None);
        assert_eq!(parse_hex_color("zzzzzz"), None);
        assert_eq!(format_hex([245, 148, 66]), "#F59442");
    }

    #[test]
    fn config_roundtrips_and_sanitizes() {
        let mut cfg = GpuiConfig::default();
        cfg.volumes.insert(ChannelId::Game, 1.35);
        cfg.volumes.insert(ChannelId::Aux, 9.0);
        cfg.sanitize();
        assert!((cfg.volume(ChannelId::Game) - 1.35).abs() < 1e-6);
        assert!((cfg.volume(ChannelId::Aux) - MAX_VOLUME).abs() < 1e-6);
        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: GpuiConfig = serde_json::from_str(&json).expect("deserialize");
        assert!((parsed.volume(ChannelId::Game) - 1.35).abs() < 1e-6);
    }
}
