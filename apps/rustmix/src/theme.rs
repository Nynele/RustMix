use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use eframe::egui;
use rustmix_core::ChannelId;
use serde::{Deserialize, Serialize};

use crate::channel_pages::ChannelPagesState;

const LOGO_PNG: &[u8] = include_bytes!("../../../assets/logo.png");

// Fluent 2 4px grid spacing scale.
pub const SP_4: f32 = 4.0;
pub const SP_8: f32 = 8.0;
pub const SP_12: f32 = 12.0;
pub const SP_16: f32 = 16.0;
pub const SP_24: f32 = 24.0;

// Fluent 2 corner radii.
pub const RADIUS_CONTROL: f32 = 4.0;
pub const RADIUS_CARD: f32 = 8.0;

// Fluent 2 / Segoe UI Variable type ramp (sentence case).
pub const TYPE_CAPTION: f32 = 12.0;
pub const TYPE_BODY: f32 = 14.0;
pub const TYPE_SUBTITLE: f32 = 20.0;
pub const TYPE_TITLE: f32 = 28.0;

/// Light or Dark Fluent 2 appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

/// Resolved Fluent 2 surface/text tokens for the active theme mode.
#[derive(Debug, Clone, Copy)]
pub struct FluentTokens {
    pub is_dark: bool,
    /// Mica-like tinted window base behind the `NavigationView` pane.
    pub mica_base: egui::Color32,
    /// Slightly elevated content canvas surface.
    pub layer_content: egui::Color32,
    /// `SettingsCard` / elevated card surface.
    pub card_fill: egui::Color32,
    /// Subtle hover fill for buttons/list rows/nav items.
    pub subtle_hover: egui::Color32,
    /// Control input surface (`ComboBox`, `TextEdit`, switches).
    pub control_fill: egui::Color32,
    /// Hairline stroke between layers and cards.
    pub stroke_subtle: egui::Color32,
    /// Stronger stroke for controls and tracks.
    pub stroke_control: egui::Color32,
    /// Acrylic-like flyout/menu surface.
    pub flyout_fill: egui::Color32,
    pub text_primary: egui::Color32,
    pub text_secondary: egui::Color32,
    pub text_tertiary: egui::Color32,
    pub track_bg: egui::Color32,
    pub danger: egui::Color32,
    pub info_bg: egui::Color32,
}

impl FluentTokens {
    pub const fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                is_dark: true,
                mica_base: egui::Color32::from_rgb(28, 28, 30),
                layer_content: egui::Color32::from_rgb(32, 32, 35),
                card_fill: egui::Color32::from_rgb(43, 43, 47),
                subtle_hover: egui::Color32::from_rgb(52, 52, 57),
                control_fill: egui::Color32::from_rgb(48, 48, 52),
                stroke_subtle: egui::Color32::from_rgb(62, 62, 68),
                stroke_control: egui::Color32::from_rgb(76, 76, 84),
                flyout_fill: egui::Color32::from_rgb(44, 44, 49),
                text_primary: egui::Color32::from_rgb(245, 245, 247),
                text_secondary: egui::Color32::from_rgb(190, 190, 198),
                text_tertiary: egui::Color32::from_rgb(142, 142, 152),
                track_bg: egui::Color32::from_rgb(20, 20, 22),
                danger: egui::Color32::from_rgb(236, 83, 86),
                info_bg: egui::Color32::from_rgb(42, 42, 46),
            },
            ThemeMode::Light => Self {
                is_dark: false,
                mica_base: egui::Color32::from_rgb(243, 243, 246),
                layer_content: egui::Color32::from_rgb(249, 249, 251),
                card_fill: egui::Color32::from_rgb(255, 255, 255),
                subtle_hover: egui::Color32::from_rgb(234, 234, 239),
                control_fill: egui::Color32::from_rgb(251, 251, 253),
                stroke_subtle: egui::Color32::from_rgb(225, 225, 230),
                stroke_control: egui::Color32::from_rgb(204, 204, 212),
                flyout_fill: egui::Color32::from_rgb(252, 252, 254),
                text_primary: egui::Color32::from_rgb(26, 26, 28),
                text_secondary: egui::Color32::from_rgb(92, 92, 102),
                text_tertiary: egui::Color32::from_rgb(132, 132, 142),
                track_bg: egui::Color32::from_rgb(224, 224, 230),
                danger: egui::Color32::from_rgb(196, 43, 46),
                info_bg: egui::Color32::from_rgb(255, 255, 255),
            },
        }
    }
}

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
        rgb: [0, 120, 212],
    },
    AccentPreset {
        name: "Green",
        rgb: [56, 178, 104],
    },
    AccentPreset {
        name: "Purple",
        rgb: [152, 102, 238],
    },
    AccentPreset {
        name: "Pink",
        rgb: [224, 82, 154],
    },
    AccentPreset {
        name: "Teal",
        rgb: [0, 168, 162],
    },
];

/// Persistent UI preferences stored in the user's config directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiConfig {
    pub accent_rgb: [u8; 3],
    #[serde(default)]
    pub theme_mode: ThemeMode,
    /// Saved per-app channel assignments keyed by normalized app name.
    #[serde(default)]
    pub assignments: HashMap<String, ChannelId>,
    /// Saved physical device IDs per channel.
    #[serde(default)]
    pub selected_devices: HashMap<ChannelId, String>,
    /// Per-channel EQ, Spatial, Mic, and preset state.
    #[serde(default)]
    pub pages: ChannelPagesState,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            accent_rgb: DEFAULT_ACCENT,
            theme_mode: ThemeMode::Dark,
            assignments: HashMap::new(),
            selected_devices: HashMap::new(),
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

pub const fn accent_color(rgb: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

/// Dimmed shade of the active accent for borders, active backgrounds, and subtle highlights.
#[allow(clippy::cast_possible_truncation)]
pub const fn accent_dim(rgb: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(
        (rgb[0] as u16 * 35 / 100) as u8,
        (rgb[1] as u16 * 35 / 100) as u8,
        (rgb[2] as u16 * 35 / 100) as u8,
    )
}

pub const fn channel_accent(id: ChannelId) -> egui::Color32 {
    match id {
        ChannelId::Game => egui::Color32::from_rgb(245, 134, 86),
        ChannelId::Chat => egui::Color32::from_rgb(76, 166, 255),
        ChannelId::Media => egui::Color32::from_rgb(72, 198, 120),
        ChannelId::Aux => egui::Color32::from_rgb(172, 118, 248),
        ChannelId::Master => egui::Color32::from_rgb(245, 148, 66),
        ChannelId::Mic => egui::Color32::from_rgb(64, 198, 184),
    }
}

/// Deterministic chip color derived from a session identifier so apps stay visually distinct.
pub fn session_chip_color(session_id: &str) -> egui::Color32 {
    const CHIPS: [egui::Color32; 8] = [
        egui::Color32::from_rgb(245, 134, 86),
        egui::Color32::from_rgb(76, 166, 255),
        egui::Color32::from_rgb(72, 198, 120),
        egui::Color32::from_rgb(172, 118, 248),
        egui::Color32::from_rgb(64, 198, 184),
        egui::Color32::from_rgb(232, 178, 64),
        egui::Color32::from_rgb(228, 102, 160),
        egui::Color32::from_rgb(122, 184, 96),
    ];
    let mut hash: u32 = 2_166_136_261;
    for byte in session_id.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    CHIPS[(hash as usize) % CHIPS.len()]
}

/// Draws the vectorial three-fader `RustMix` logo mark tinted with the active accent color.
pub fn draw_logo_mark(ui: &mut egui::Ui, accent: egui::Color32, tokens: FluentTokens, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);

    let track_w = (size * 0.085).clamp(1.5, 3.5);
    let cap_w = (size * 0.22).max(4.0);
    let cap_h = (size * 0.12).max(2.5);
    let top = size.mul_add(0.12, rect.top());
    let bottom = size.mul_add(-0.12, rect.bottom());
    let track_h = (bottom - top).max(1.0);

    let columns: [(f32, f32); 3] = [(0.20, 0.32), (0.50, 0.66), (0.80, 0.24)];

    for (x_frac, knob_frac) in columns {
        let cx = size.mul_add(x_frac, rect.left());
        let track_rect = egui::Rect::from_center_size(
            egui::pos2(cx, rect.center().y),
            egui::vec2(track_w, track_h),
        );
        painter.rect_filled(track_rect, track_w * 0.5, tokens.track_bg);

        let cap_y = track_h.mul_add(knob_frac, top);
        let fill_rect = egui::Rect::from_min_max(
            egui::pos2(track_rect.left(), cap_y),
            egui::pos2(track_rect.right(), bottom),
        );
        painter.rect_filled(fill_rect, track_w * 0.5, accent);

        let cap_rect =
            egui::Rect::from_center_size(egui::pos2(cx, cap_y), egui::vec2(cap_w, cap_h));
        painter.rect_filled(cap_rect, cap_h * 0.45, tokens.card_fill);
        painter.rect_stroke(cap_rect, cap_h * 0.45, egui::Stroke::new(1.2_f32, accent));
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

/// Loads native Windows `Segoe UI Variable` / `Segoe UI` font when installed.
pub fn install_fluent_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\SegUIVar.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("segoe_ui".to_owned(), egui::FontData::from_owned(bytes));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "segoe_ui".to_owned());
            ctx.set_fonts(fonts);
            return;
        }
    }
}

/// Applies the full Fluent 2 / `WinUI` 3 visual theme (Dark or Light + user accent).
pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode, accent_rgb: [u8; 3]) {
    let tokens = FluentTokens::for_mode(mode);
    let accent = accent_color(accent_rgb);

    let mut style = (*ctx.style()).clone();
    style.visuals = if tokens.is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    style.visuals.override_text_color = Some(tokens.text_primary);
    style.visuals.panel_fill = tokens.layer_content;
    style.visuals.window_fill = tokens.flyout_fill;
    style.visuals.extreme_bg_color = tokens.track_bg;
    style.visuals.faint_bg_color = tokens.subtle_hover;

    style.visuals.widgets.noninteractive.bg_fill = tokens.card_fill;
    style.visuals.widgets.noninteractive.bg_stroke =
        egui::Stroke::new(1.0_f32, tokens.stroke_subtle);
    style.visuals.widgets.noninteractive.rounding = egui::Rounding::same(RADIUS_CONTROL);

    style.visuals.widgets.inactive.bg_fill = tokens.control_fill;
    style.visuals.widgets.inactive.weak_bg_fill = tokens.control_fill;
    style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, tokens.stroke_control);
    style.visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, tokens.text_primary);
    style.visuals.widgets.inactive.rounding = egui::Rounding::same(RADIUS_CONTROL);

    style.visuals.widgets.hovered.bg_fill = tokens.subtle_hover;
    style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, tokens.stroke_control);
    style.visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, tokens.text_primary);
    style.visuals.widgets.hovered.rounding = egui::Rounding::same(RADIUS_CONTROL);

    style.visuals.widgets.active.bg_fill = accent_dim(accent_rgb);
    style.visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, accent);
    style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, tokens.text_primary);
    style.visuals.widgets.active.rounding = egui::Rounding::same(RADIUS_CONTROL);

    style.visuals.selection.bg_fill = accent;
    // Visible keyboard focus ring.
    style.visuals.selection.stroke = egui::Stroke::new(1.5_f32, tokens.text_primary);

    style.visuals.popup_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 6.0),
        blur: 16.0,
        spread: 0.0,
        color: egui::Color32::from_black_alpha(if tokens.is_dark { 110 } else { 40 }),
    };

    style.spacing.item_spacing = egui::vec2(SP_8, SP_8);
    style.spacing.button_padding = egui::vec2(SP_12, 6.0);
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
            accent_rgb: [0, 120, 212],
            theme_mode: ThemeMode::Light,
            assignments,
            selected_devices: HashMap::new(),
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
