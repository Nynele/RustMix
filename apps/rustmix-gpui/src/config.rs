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

    fn winui_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        base.join("RustMix").join("winui_config.json")
    }

    pub fn load() -> Self {
        let gpui_path = Self::path();
        if let Ok(raw) = fs::read_to_string(&gpui_path)
            && let Ok(mut cfg) = serde_json::from_str::<Self>(&raw)
        {
            // If gpui_config.json looks untouched and winui_config.json exists, migrate once.
            let is_all_default_vols = cfg.volumes.values().all(|&v| (v - 1.0).abs() < 0.01);
            if is_all_default_vols
                && cfg.selected_devices.is_empty()
                && let Some(migrated) = Self::migrate_from_winui()
            {
                return migrated;
            }
            cfg.sanitize();
            return cfg;
        }
        if let Some(migrated) = Self::migrate_from_winui() {
            return migrated;
        }
        let mut cfg = Self::default();
        cfg.sanitize();
        cfg
    }

    /// Migrates real user settings from `%APPDATA%\RustMix\winui_config.json`.
    pub fn migrate_from_winui() -> Option<Self> {
        let raw = fs::read_to_string(Self::winui_path()).ok()?;
        let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
        let mut cfg = Self::default();

        if let Some(mode) = val.get("theme_mode").and_then(serde_json::Value::as_str) {
            cfg.theme_mode = match mode.to_ascii_lowercase().as_str() {
                "light" => ThemeMode::Light,
                "system" => ThemeMode::System,
                _ => ThemeMode::Dark,
            };
        } else if let Some(dark) = val.get("dark_mode").and_then(serde_json::Value::as_bool) {
            cfg.theme_mode = if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
        }
        if let Some(arr) = val.get("accent_rgb").and_then(serde_json::Value::as_array)
            && arr.len() == 3
        {
            let r = arr[0].as_u64().unwrap_or(245) as u8;
            let g = arr[1].as_u64().unwrap_or(148) as u8;
            let b = arr[2].as_u64().unwrap_or(66) as u8;
            cfg.accent_rgb = [r, g, b];
        }
        if let Some(obj) = val
            .get("selected_devices")
            .and_then(serde_json::Value::as_object)
        {
            for (k, v) in obj {
                if let (Some(ch), Some(id)) = (parse_channel_id(k), v.as_str()) {
                    cfg.selected_devices.insert(ch, id.to_owned());
                }
            }
        }
        if let Some(obj) = val
            .get("assignments")
            .and_then(serde_json::Value::as_object)
        {
            for (k, v) in obj {
                if let Some(ch_str) = v.as_str()
                    && let Some(ch) = parse_channel_id(ch_str)
                {
                    let norm = normalize_app_key(k);
                    if !norm.is_empty() {
                        cfg.assignments.insert(norm, ch);
                    }
                }
            }
        }
        if let Some(obj) = val
            .get("channel_volumes")
            .and_then(serde_json::Value::as_object)
        {
            for (k, v) in obj {
                if let (Some(ch), Some(vol)) = (parse_channel_id(k), v.as_f64()) {
                    cfg.volumes.insert(ch, (vol as f32).clamp(0.0, MAX_VOLUME));
                }
            }
        }
        if let Some(obj) = val
            .get("channel_mutes")
            .and_then(serde_json::Value::as_object)
        {
            for (k, v) in obj {
                if let (Some(ch), Some(m)) = (parse_channel_id(k), v.as_bool()) {
                    cfg.mutes.insert(ch, m);
                }
            }
        }
        if let Some(bal) = val
            .get("chat_mix_balance")
            .and_then(serde_json::Value::as_f64)
        {
            cfg.chat_mix = (bal as f32).clamp(-1.0, 1.0);
        }
        if let Some(obj) = val
            .get("playback_pages")
            .and_then(serde_json::Value::as_object)
        {
            for (k, p) in obj {
                let Some(ch) = parse_channel_id(k) else {
                    continue;
                };
                let mut page = ChannelPageConfig::default();
                if let Some(b) = p.get("eq_enabled").and_then(serde_json::Value::as_bool) {
                    page.eq_enabled = b;
                }
                if let Some(gains) = p.get("eq_gains_db").and_then(serde_json::Value::as_array) {
                    for (band, g) in page.bands.iter_mut().zip(gains.iter()) {
                        if let Some(db) = g.as_f64() {
                            band.gain_db = (db as f32).clamp(-12.0, 12.0);
                        }
                    }
                }
                if let Some(b) = p
                    .get("spatial_enabled")
                    .and_then(serde_json::Value::as_bool)
                {
                    page.spatial_enabled = b;
                }
                if let Some(b) = p
                    .get("spatial_headphones")
                    .and_then(serde_json::Value::as_bool)
                {
                    page.spatial_target = if b {
                        SpatialTarget::Headphones
                    } else {
                        SpatialTarget::Speakers
                    };
                }
                if let Some(x) = p
                    .get("spatial_immersion")
                    .and_then(serde_json::Value::as_f64)
                {
                    page.spatial_immersion = (x as f32).clamp(0.0, 1.0);
                }
                if let Some(x) = p
                    .get("spatial_distance")
                    .and_then(serde_json::Value::as_f64)
                {
                    page.spatial_distance = (x as f32).clamp(0.0, 100.0);
                }
                if let Some(b) = p.get("boost_enabled").and_then(serde_json::Value::as_bool) {
                    page.boost_enabled = b;
                }
                if let Some(x) = p.get("boost_db").and_then(serde_json::Value::as_f64) {
                    page.boost_db = (x as f32).clamp(0.0, 12.0);
                }
                if let Some(b) = p
                    .get("smart_vol_enabled")
                    .and_then(serde_json::Value::as_bool)
                {
                    page.smart_vol_enabled = b;
                }
                if let Some(x) = p.get("smart_vol_level").and_then(serde_json::Value::as_f64) {
                    page.smart_vol_level = (x as f32).clamp(0.0, 1.0);
                }
                cfg.playback_pages.insert(ch, page);
            }
        }
        if let Some(m) = val.get("mic_page") {
            if let Some(b) = m.get("ai_nc_enabled").and_then(serde_json::Value::as_bool) {
                cfg.mic_page.nc_enabled = b;
            }
            if let Some(x) = m.get("ai_nc_strength").and_then(serde_json::Value::as_f64) {
                cfg.mic_page.nc_strength = (x as f32).clamp(0.0, 1.0);
            }
            if let Some(b) = m.get("gate_enabled").and_then(serde_json::Value::as_bool) {
                cfg.mic_page.gate_enabled = b;
            }
            if let Some(x) = m
                .get("gate_threshold_db")
                .and_then(serde_json::Value::as_f64)
            {
                cfg.mic_page.gate_threshold_db = (x as f32).clamp(-80.0, -10.0);
            }
            if let Some(b) = m
                .get("compressor_enabled")
                .and_then(serde_json::Value::as_bool)
            {
                cfg.mic_page.compressor_enabled = b;
            }
            if let Some(x) = m
                .get("compressor_level")
                .and_then(serde_json::Value::as_f64)
            {
                cfg.mic_page.compressor_level = (x as f32).clamp(0.0, 1.0);
            }
        }
        if let Some(b) = val
            .get("start_with_windows")
            .and_then(serde_json::Value::as_bool)
        {
            cfg.start_with_windows = b;
        }
        if let Some(b) = val
            .get("start_in_background")
            .and_then(serde_json::Value::as_bool)
        {
            cfg.start_in_background = b;
        }
        if let Some(b) = val
            .get("minimize_to_tray")
            .and_then(serde_json::Value::as_bool)
        {
            cfg.minimize_to_tray = b;
        }

        cfg.sanitize();
        cfg.save();
        Some(cfg)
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

pub fn normalize_app_key(raw: &str) -> String {
    let base = raw.rsplit(['\\', '/']).next().unwrap_or(raw).trim();
    let lower = base.to_ascii_lowercase();
    lower
        .strip_suffix(".exe")
        .unwrap_or(&lower)
        .trim()
        .to_owned()
}

fn parse_channel_id(raw: &str) -> Option<ChannelId> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "master" => Some(ChannelId::Master),
        "game" => Some(ChannelId::Game),
        "chat" => Some(ChannelId::Chat),
        "media" => Some(ChannelId::Media),
        "aux" => Some(ChannelId::Aux),
        "mic" => Some(ChannelId::Mic),
        _ => None,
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
