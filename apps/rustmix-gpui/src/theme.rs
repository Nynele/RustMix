use gpui_kit::{Hsla, Rgba};

use crate::config::{MaterialKind, ThemeMode};

/// Consistent layout metrics shared across all pages so navigation never shifts margins.
pub const NAV_WIDTH: f32 = 188.0;
pub const PAGE_PAD_X: f32 = 16.0;
pub const PAGE_PAD_Y: f32 = 16.0;
pub const CARD_RADIUS: f32 = 10.0;
pub const CONTROL_RADIUS: f32 = 6.0;
pub const PCT_FIELD_WIDTH: f32 = 50.0;

/// Fluent 2-inspired design tokens computed from theme mode + active accent + material.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub window_bg: Hsla,
    pub nav_bg: Hsla,
    pub card_bg: Hsla,
    pub card_bg_alt: Hsla,
    pub control_bg: Hsla,
    pub control_hover: Hsla,
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub accent_hover: Hsla,
    pub meter_track: Hsla,
    pub boost_zone: Hsla,
    pub warning_bg: Hsla,
    pub warning_border: Hsla,
    pub warning_text: Hsla,
    pub flyout_bg: Hsla,
}

pub fn rgb_to_hsla(rgb: [u8; 3]) -> Hsla {
    Rgba {
        r: f32::from(rgb[0]) / 255.0,
        g: f32::from(rgb[1]) / 255.0,
        b: f32::from(rgb[2]) / 255.0,
        a: 1.0,
    }
    .into()
}

pub fn rgba_u8(r: u8, g: u8, b: u8, a: u8) -> Hsla {
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    }
    .into()
}

pub const fn with_alpha(color: Hsla, alpha: f32) -> Hsla {
    Hsla {
        a: alpha.clamp(0.0, 1.0),
        ..color
    }
}

pub const fn resolve_is_dark(mode: ThemeMode, system_dark: bool) -> bool {
    match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => system_dark,
    }
}

impl Palette {
    pub fn new(dark: bool, accent_rgb: [u8; 3], material: MaterialKind) -> Self {
        let accent = rgb_to_hsla(accent_rgb);
        let bg_alpha = match material {
            MaterialKind::Mica => {
                if dark {
                    155
                } else {
                    175
                }
            }
            MaterialKind::Acrylic => {
                if dark {
                    125
                } else {
                    145
                }
            }
            MaterialKind::Opaque => 255,
        };

        if dark {
            Self {
                dark: true,
                window_bg: rgba_u8(16, 18, 22, bg_alpha),
                nav_bg: rgba_u8(12, 14, 18, bg_alpha.saturating_add(15)),
                card_bg: rgba_u8(
                    28,
                    30,
                    36,
                    if material == MaterialKind::Opaque {
                        242
                    } else {
                        188
                    },
                ),
                card_bg_alt: rgba_u8(
                    36,
                    39,
                    46,
                    if material == MaterialKind::Opaque {
                        248
                    } else {
                        205
                    },
                ),
                control_bg: rgba_u8(46, 49, 56, 240),
                control_hover: rgba_u8(58, 62, 71, 245),
                border: rgba_u8(255, 255, 255, 28),
                border_subtle: rgba_u8(255, 255, 255, 16),
                text_primary: rgba_u8(245, 246, 248, 255),
                text_secondary: rgba_u8(186, 191, 200, 255),
                text_muted: rgba_u8(130, 136, 148, 255),
                accent,
                accent_soft: with_alpha(accent, 0.18),
                accent_hover: Hsla {
                    l: (accent.l + 0.06).min(0.92),
                    ..accent
                },
                meter_track: rgba_u8(255, 255, 255, 22),
                boost_zone: rgba_u8(135, 140, 152, 72),
                warning_bg: rgba_u8(66, 48, 18, 225),
                warning_border: rgba_u8(210, 154, 52, 165),
                warning_text: rgba_u8(250, 220, 150, 255),
                flyout_bg: rgba_u8(24, 26, 31, 228),
            }
        } else {
            Self {
                dark: false,
                window_bg: rgba_u8(243, 244, 246, bg_alpha),
                nav_bg: rgba_u8(235, 237, 240, bg_alpha.saturating_add(10)),
                card_bg: rgba_u8(255, 255, 255, 240),
                card_bg_alt: rgba_u8(248, 249, 251, 245),
                control_bg: rgba_u8(238, 240, 244, 250),
                control_hover: rgba_u8(226, 229, 236, 255),
                border: rgba_u8(0, 0, 0, 26),
                border_subtle: rgba_u8(0, 0, 0, 14),
                text_primary: rgba_u8(22, 24, 28, 255),
                text_secondary: rgba_u8(74, 80, 92, 255),
                text_muted: rgba_u8(120, 127, 140, 255),
                accent,
                accent_soft: with_alpha(accent, 0.14),
                accent_hover: Hsla {
                    l: (accent.l - 0.06).max(0.12),
                    ..accent
                },
                meter_track: rgba_u8(0, 0, 0, 22),
                boost_zone: rgba_u8(120, 126, 138, 56),
                warning_bg: rgba_u8(255, 244, 214, 245),
                warning_border: rgba_u8(212, 152, 34, 180),
                warning_text: rgba_u8(110, 72, 8, 255),
                flyout_bg: rgba_u8(248, 249, 252, 236),
            }
        }
    }
}
