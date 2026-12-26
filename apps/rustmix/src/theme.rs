use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use eframe::egui;
use rustmix_core::ChannelId;
use serde::{Deserialize, Serialize};

use crate::channel_pages::ChannelPagesState;

const LOGO_PNG: &[u8] = include_bytes!("../../../assets/logo.png");

/// Preset theme accent color option.
pub struct AccentPreset {
    pub name: &'static str,
    pub rgb: [u8; 3],
}

/// Default `RustMix` accent color (rust orange).
pub const DEFAULT_ACCENT: [u8; 3] = [245, 148, 66];

pub const ACCENT_PRESETS: &[AccentPreset] = &[
    AccentPreset {
        name: "Rust",
        rgb: [245, 148, 66],
    },
    AccentPreset {
        name: "Blue",
        rgb: [86, 176, 255],
    },
    AccentPreset {
        name: "Green",
        rgb: [88, 214, 138],
    },
    AccentPreset {
        name: "Purple",
        rgb: [182, 128, 255],
    },
    AccentPreset {
        name: "Pink",
        rgb: [244, 114, 182],
    },
    AccentPreset {
        name: "Teal",
        rgb: [72, 214, 196],
    },
];

/// Persistent UI preferences stored in the user's config directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiConfig {
    pub accent_rgb: [u8; 3],
    /// Saved per-app channel assignments keyed by normalized app name.
    #[serde(default)]
    pub assignments: HashMap<String, ChannelId>,
    /// Per-channel EQ, Spatial, Mic, and preset state.
    #[serde(default)]
    pub pages: ChannelPagesState,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            accent_rgb: DEFAULT_ACCENT,
            assignments: HashMap::new(),
            pages: ChannelPagesState::default(),
        }
    }
}

impl UiConfig {
    fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        base.join("RustMix").join("ui_config.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create config dir failed: {e}"))?;
        }
        let json =
            serde_json::to_string_pretty(self).map_err(|e| format!("serialize config: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("write config failed: {e}"))
    }
}

/// Dense dark palette for `RustMix`. Original values; no third-party assets or colors copied.
pub struct Palette;

impl Palette {
    pub const BG: egui::Color32 = egui::Color32::from_rgb(16, 18, 22);
    pub const BG_BAR: egui::Color32 = egui::Color32::from_rgb(22, 25, 31);
    pub const PANEL: egui::Color32 = egui::Color32::from_rgb(29, 33, 40);
    pub const PANEL_ALT: egui::Color32 = egui::Color32::from_rgb(40, 45, 54);
    pub const INPUT_BG: egui::Color32 = egui::Color32::from_rgb(24, 27, 34);
    pub const BORDER: egui::Color32 = egui::Color32::from_rgb(54, 60, 72);
    pub const TEXT: egui::Color32 = egui::Color32::from_rgb(232, 236, 242);
    pub const TEXT_DIM: egui::Color32 = egui::Color32::from_rgb(148, 156, 168);
    pub const GAME: egui::Color32 = egui::Color32::from_rgb(245, 134, 86);
    pub const CHAT: egui::Color32 = egui::Color32::from_rgb(98, 184, 255);
    pub const MEDIA: egui::Color32 = egui::Color32::from_rgb(104, 214, 138);
    pub const AUX: egui::Color32 = egui::Color32::from_rgb(184, 132, 255);
    pub const MIC: egui::Color32 = egui::Color32::from_rgb(96, 214, 194);
    pub const METER_BG: egui::Color32 = egui::Color32::from_rgb(18, 20, 25);
    pub const MUTED: egui::Color32 = egui::Color32::from_rgb(112, 118, 128);
    pub const DANGER: egui::Color32 = egui::Color32::from_rgb(248, 102, 102);
}

pub const fn accent_color(rgb: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

/// Dimmed shade of the active accent for borders, active backgrounds, and subtle highlights.
#[allow(clippy::cast_possible_truncation)]
pub const fn accent_dim(rgb: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(
        (rgb[0] as u16 * 45 / 100) as u8,
        (rgb[1] as u16 * 45 / 100) as u8,
        (rgb[2] as u16 * 45 / 100) as u8,
    )
}

pub const fn channel_accent(id: ChannelId) -> egui::Color32 {
    match id {
        ChannelId::Game => Palette::GAME,
        ChannelId::Chat => Palette::CHAT,
        ChannelId::Media => Palette::MEDIA,
        ChannelId::Aux => Palette::AUX,
        ChannelId::Mic => Palette::MIC,
    }
}

/// Deterministic chip color derived from a session identifier so apps stay visually distinct.
pub fn session_chip_color(session_id: &str) -> egui::Color32 {
    const CHIPS: [egui::Color32; 8] = [
        egui::Color32::from_rgb(245, 134, 86),
        egui::Color32::from_rgb(98, 184, 255),
        egui::Color32::from_rgb(104, 214, 138),
        egui::Color32::from_rgb(184, 132, 255),
        egui::Color32::from_rgb(96, 214, 194),
        egui::Color32::from_rgb(240, 192, 92),
        egui::Color32::from_rgb(236, 120, 168),
        egui::Color32::from_rgb(142, 196, 118),
    ];
    let mut hash: u32 = 2_166_136_261;
    for byte in session_id.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    CHIPS[(hash as usize) % CHIPS.len()]
}

/// Draws the vectorial three-fader `RustMix` logo mark tinted with the active accent color.
///
/// Uses slim vertical tracks and horizontal pill fader caps so it stays crisp at 24px and up.
pub fn draw_logo_mark(ui: &mut egui::Ui, accent: egui::Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);

    let track_w = (size * 0.085).clamp(1.5, 3.5);
    let cap_w = (size * 0.22).max(4.0);
    let cap_h = (size * 0.12).max(2.5);
    let top = size.mul_add(0.12, rect.top());
    let bottom = size.mul_add(-0.12, rect.bottom());
    let track_h = (bottom - top).max(1.0);

    let columns: [(f32, f32); 3] = [
        (0.20, 0.32), // left fader cap position (0 = top, 1 = bottom)
        (0.50, 0.66), // middle fader cap position
        (0.80, 0.24), // right fader cap position
    ];

    for (x_frac, knob_frac) in columns {
        let cx = size.mul_add(x_frac, rect.left());
        let track_rect = egui::Rect::from_center_size(
            egui::pos2(cx, rect.center().y),
            egui::vec2(track_w, track_h),
        );
        painter.rect_filled(track_rect, track_w * 0.5, Palette::PANEL_ALT);

        let cap_y = track_h.mul_add(knob_frac, top);
        let fill_rect = egui::Rect::from_min_max(
            egui::pos2(track_rect.left(), cap_y),
            egui::pos2(track_rect.right(), bottom),
        );
        painter.rect_filled(fill_rect, track_w * 0.5, accent);

        let cap_rect =
            egui::Rect::from_center_size(egui::pos2(cx, cap_y), egui::vec2(cap_w, cap_h));
        painter.rect_filled(cap_rect, cap_h * 0.45, Palette::TEXT);
        painter.rect_stroke(cap_rect, cap_h * 0.45, egui::Stroke::new(1.0_f32, accent));
    }
}

/// Decodes the embedded `assets/logo.png` into an `egui::IconData` for the native window icon.
pub fn load_app_icon() -> Option<egui::IconData> {
    let decoded = image::load_from_memory_with_format(LOGO_PNG, image::ImageFormat::Png).ok()?;
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    Some(egui::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}

pub fn apply_theme(ctx: &egui::Context, accent_rgb: [u8; 3]) {
    let accent = accent_color(accent_rgb);
    let dim = accent_dim(accent_rgb);

    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.override_text_color = Some(Palette::TEXT);
    style.visuals.panel_fill = Palette::BG;
    style.visuals.window_fill = Palette::PANEL;
    style.visuals.extreme_bg_color = Palette::INPUT_BG;
    style.visuals.faint_bg_color = Palette::PANEL_ALT;
    style.visuals.widgets.noninteractive.bg_fill = Palette::PANEL;
    style.visuals.widgets.inactive.bg_fill = Palette::INPUT_BG;
    style.visuals.widgets.inactive.weak_bg_fill = Palette::INPUT_BG;
    style.visuals.widgets.hovered.bg_fill = Palette::PANEL_ALT;
    style.visuals.widgets.active.bg_fill = dim;
    style.visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, Palette::TEXT);
    style.visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, Palette::TEXT);
    style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, Palette::TEXT);
    style.visuals.selection.bg_fill = accent;
    style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, accent);
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    ctx.set_style(style);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_config_roundtrips_json() {
        let mut assignments = HashMap::new();
        assignments.insert("discord".to_string(), ChannelId::Chat);
        let cfg = UiConfig {
            accent_rgb: [86, 176, 255],
            assignments,
            pages: ChannelPagesState::default(),
        };
        let raw = serde_json::to_string(&cfg).expect("serialize");
        let parsed: UiConfig = serde_json::from_str(&raw).expect("deserialize");
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn default_accent_matches_rust_preset() {
        assert_eq!(UiConfig::default().accent_rgb, ACCENT_PRESETS[0].rgb);
    }
}
