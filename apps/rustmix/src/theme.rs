use eframe::egui;
use rustmix_core::ChannelId;

const LOGO_PNG: &[u8] = include_bytes!("../../../assets/logo.png");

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
    pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(245, 148, 66);
    pub const ACCENT_DIM: egui::Color32 = egui::Color32::from_rgb(112, 68, 30);
    pub const GAME: egui::Color32 = egui::Color32::from_rgb(245, 134, 86);
    pub const CHAT: egui::Color32 = egui::Color32::from_rgb(98, 184, 255);
    pub const MEDIA: egui::Color32 = egui::Color32::from_rgb(104, 214, 138);
    pub const AUX: egui::Color32 = egui::Color32::from_rgb(184, 132, 255);
    pub const MIC: egui::Color32 = egui::Color32::from_rgb(96, 214, 194);
    pub const METER_BG: egui::Color32 = egui::Color32::from_rgb(18, 20, 25);
    pub const MUTED: egui::Color32 = egui::Color32::from_rgb(112, 118, 128);
    pub const DANGER: egui::Color32 = egui::Color32::from_rgb(248, 102, 102);
}

pub const fn accent_for(id: ChannelId) -> egui::Color32 {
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

pub fn apply_theme(ctx: &egui::Context) {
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
    style.visuals.widgets.active.bg_fill = Palette::ACCENT_DIM;
    style.visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, Palette::TEXT);
    style.visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, Palette::TEXT);
    style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, Palette::TEXT);
    style.visuals.selection.bg_fill = Palette::ACCENT_DIM;
    style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, Palette::ACCENT);
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    ctx.set_style(style);
}
