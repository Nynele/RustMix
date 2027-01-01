//! Design-token theme engine and honest CSS-subset parser for RustMix.
//!
//! Built-in themes:
//! - [`BuiltinTheme::Fluent`] (default): keeps the existing WinUI 3 / Fluent look intact.
//! - [`BuiltinTheme::Material3Expressive`]: pure Google Material 3 Expressive — orange-seeded
//!   (`#ff7a1a`) tonal surfaces, large rounded cards (26px), pill controls, thick sliders with
//!   large thumbs, expressive type scale, emphasized motion, and thick rounded tonal level meters
//!   (primary/tertiary fill, red reserved for mute/clip only).
//!
//! Custom user themes are `.css` files stored under `%APPDATA%\RustMix\themes\` (falling back
//! to `%LOCALAPPDATA%\RustMix\themes\`). Because native WinUI 3 XAML cannot consume full browser
//! CSS, this module parses a strictly documented CSS subset:
//! - `:root { --rmx-*: value; }` custom properties
//! - Four component selectors: `.rmx-card`, `.rmx-control`, `.rmx-slider`, `.rmx-meter`
//!
//! Broken CSS never crashes the app: callers receive clear line-numbered errors and fall back
//! cleanly to the selected built-in theme.

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Built-in themes shipped with RustMix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BuiltinTheme {
    #[default]
    Fluent,
    Material3Expressive,
}

impl BuiltinTheme {
    pub const ALL: [Self; 2] = [Self::Fluent, Self::Material3Expressive];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Fluent => "fluent",
            Self::Material3Expressive => "material3-expressive",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fluent => "Fluent (Default)",
            Self::Material3Expressive => "Material 3 Expressive",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "" | "fluent" | "default" => Some(Self::Fluent),
            "material3-expressive" | "m3-expressive" | "m3" => Some(Self::Material3Expressive),
            _ => None,
        }
    }
}

/// Level-meter rendering style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MeterStyle {
    #[default]
    Fluent,
    Expressive,
}

impl MeterStyle {
    pub const fn as_css(self) -> &'static str {
        match self {
            Self::Fluent => "fluent",
            Self::Expressive => "expressive",
        }
    }
}

/// Platform-independent ARGB color token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeColor {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl ThemeColor {
    pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> Self {
        Self { a, r, g, b }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { a: 255, r, g, b }
    }

    pub fn to_css(self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            let alpha = f64::from(self.a) / 255.0;
            format!("rgba({}, {}, {}, {:.2})", self.r, self.g, self.b, alpha)
        }
    }
}

/// Complete resolved design-token set consumed by the WinUI 3 frontend.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeTokens {
    pub accent: ThemeColor,
    pub bg_card: ThemeColor,
    pub bg_surface: ThemeColor,
    pub bg_surface_container: ThemeColor,
    pub bg_surface_high: ThemeColor,
    pub bg_subtle: ThemeColor,
    pub border: ThemeColor,
    pub text_primary: ThemeColor,
    pub text_muted: ThemeColor,
    pub danger: ThemeColor,
    pub meter_active: ThemeColor,
    pub meter_tertiary: ThemeColor,
    pub meter_clip: ThemeColor,
    pub meter_inactive: ThemeColor,
    pub radius_card: f64,
    pub radius_control: f64,
    pub radius_pill: f64,
    pub card_padding: f64,
    pub slider_track_height: f64,
    pub slider_thumb_size: f64,
    pub font_scale: f64,
    pub font_size_title: f64,
    pub font_size_body: f64,
    pub motion_duration_ms: u64,
    pub reduced_motion: bool,
    pub meter_style: MeterStyle,
    pub meter_width: f64,
}

impl ThemeTokens {
    /// Resolve tokens for a built-in theme and dark/light polarity.
    pub const fn builtin(theme: BuiltinTheme, dark_mode: bool, user_accent: [u8; 3]) -> Self {
        match (theme, dark_mode) {
            (BuiltinTheme::Fluent, true) => Self {
                accent: ThemeColor::rgb(user_accent[0], user_accent[1], user_accent[2]),
                bg_card: ThemeColor::argb(26, 255, 255, 255),
                bg_surface: ThemeColor::argb(255, 32, 32, 36),
                bg_surface_container: ThemeColor::argb(252, 40, 41, 46),
                bg_surface_high: ThemeColor::argb(255, 50, 52, 58),
                bg_subtle: ThemeColor::argb(16, 255, 255, 255),
                border: ThemeColor::argb(30, 255, 255, 255),
                text_primary: ThemeColor::rgb(242, 244, 248),
                text_muted: ThemeColor::argb(185, 210, 214, 222),
                danger: ThemeColor::rgb(236, 83, 86),
                meter_active: ThemeColor::rgb(user_accent[0], user_accent[1], user_accent[2]),
                meter_tertiary: ThemeColor::rgb(245, 184, 65),
                meter_clip: ThemeColor::rgb(236, 83, 86),
                meter_inactive: ThemeColor::argb(40, 255, 255, 255),
                radius_card: 8.0,
                radius_control: 6.0,
                radius_pill: 12.0,
                card_padding: 16.0,
                slider_track_height: 4.0,
                slider_thumb_size: 18.0,
                font_scale: 1.0,
                font_size_title: 24.0,
                font_size_body: 13.0,
                motion_duration_ms: 180,
                reduced_motion: false,
                meter_style: MeterStyle::Fluent,
                meter_width: 8.0,
            },
            (BuiltinTheme::Fluent, false) => Self {
                accent: ThemeColor::rgb(user_accent[0], user_accent[1], user_accent[2]),
                bg_card: ThemeColor::argb(185, 255, 255, 255),
                bg_surface: ThemeColor::argb(255, 245, 246, 249),
                bg_surface_container: ThemeColor::argb(252, 250, 251, 253),
                bg_surface_high: ThemeColor::argb(255, 234, 237, 242),
                bg_subtle: ThemeColor::argb(14, 0, 0, 0),
                border: ThemeColor::argb(34, 0, 0, 0),
                text_primary: ThemeColor::rgb(24, 26, 32),
                text_muted: ThemeColor::argb(190, 68, 74, 84),
                danger: ThemeColor::rgb(220, 64, 68),
                meter_active: ThemeColor::rgb(user_accent[0], user_accent[1], user_accent[2]),
                meter_tertiary: ThemeColor::rgb(228, 162, 34),
                meter_clip: ThemeColor::rgb(220, 64, 68),
                meter_inactive: ThemeColor::argb(34, 0, 0, 0),
                radius_card: 8.0,
                radius_control: 6.0,
                radius_pill: 12.0,
                card_padding: 16.0,
                slider_track_height: 4.0,
                slider_thumb_size: 18.0,
                font_scale: 1.0,
                font_size_title: 24.0,
                font_size_body: 13.0,
                motion_duration_ms: 180,
                reduced_motion: false,
                meter_style: MeterStyle::Fluent,
                meter_width: 8.0,
            },
            // Pure Google Material 3 Expressive, seeded from #ff7a1a (orange) tonal palette.
            // Zero wireframe borders: hierarchy comes strictly from tonal surface steps.
            (BuiltinTheme::Material3Expressive, true) => Self {
                accent: ThemeColor::rgb(255, 122, 26),
                bg_card: ThemeColor::argb(255, 34, 26, 21),
                bg_surface: ThemeColor::argb(255, 20, 16, 13),
                bg_surface_container: ThemeColor::argb(255, 28, 22, 18),
                bg_surface_high: ThemeColor::argb(255, 62, 48, 38),
                bg_subtle: ThemeColor::argb(255, 48, 38, 30),
                border: ThemeColor::argb(0, 0, 0, 0),
                text_primary: ThemeColor::rgb(248, 238, 231),
                text_muted: ThemeColor::argb(205, 216, 195, 178),
                danger: ThemeColor::rgb(242, 72, 72),
                meter_active: ThemeColor::rgb(255, 122, 26),
                meter_tertiary: ThemeColor::rgb(255, 194, 112),
                meter_clip: ThemeColor::rgb(242, 72, 72),
                meter_inactive: ThemeColor::argb(255, 62, 48, 38),
                radius_card: 28.0,
                radius_control: 20.0,
                radius_pill: 999.0,
                card_padding: 20.0,
                slider_track_height: 12.0,
                slider_thumb_size: 24.0,
                font_scale: 1.04,
                font_size_title: 28.0,
                font_size_body: 13.5,
                motion_duration_ms: 260,
                reduced_motion: false,
                meter_style: MeterStyle::Expressive,
                meter_width: 12.0,
            },
            (BuiltinTheme::Material3Expressive, false) => Self {
                accent: ThemeColor::rgb(232, 99, 12),
                bg_card: ThemeColor::argb(255, 242, 228, 217),
                bg_surface: ThemeColor::argb(255, 255, 248, 243),
                bg_surface_container: ThemeColor::argb(255, 247, 237, 229),
                bg_surface_high: ThemeColor::argb(255, 225, 206, 191),
                bg_subtle: ThemeColor::argb(255, 234, 218, 205),
                border: ThemeColor::argb(0, 0, 0, 0),
                text_primary: ThemeColor::rgb(35, 24, 17),
                text_muted: ThemeColor::argb(215, 96, 72, 56),
                danger: ThemeColor::rgb(214, 48, 52),
                meter_active: ThemeColor::rgb(232, 99, 12),
                meter_tertiary: ThemeColor::rgb(220, 146, 36),
                meter_clip: ThemeColor::rgb(214, 48, 52),
                meter_inactive: ThemeColor::argb(255, 225, 206, 191),
                radius_card: 28.0,
                radius_control: 20.0,
                radius_pill: 999.0,
                card_padding: 20.0,
                slider_track_height: 12.0,
                slider_thumb_size: 24.0,
                font_scale: 1.04,
                font_size_title: 28.0,
                font_size_body: 13.5,
                motion_duration_ms: 260,
                reduced_motion: false,
                meter_style: MeterStyle::Expressive,
                meter_width: 12.0,
            },
        }
    }

    /// Export these tokens as a valid, documented RustMix CSS-subset stylesheet.
    pub fn to_css(&self) -> String {
        format!(
            "/* RustMix custom theme (CSS subset — documented tokens only) */\n\
:root {{\n\
  --rmx-accent: {};\n\
  --rmx-bg-card: {};\n\
  --rmx-bg-surface: {};\n\
  --rmx-bg-surface-container: {};\n\
  --rmx-bg-surface-high: {};\n\
  --rmx-bg-subtle: {};\n\
  --rmx-border: {};\n\
  --rmx-text-primary: {};\n\
  --rmx-text-muted: {};\n\
  --rmx-danger: {};\n\
  --rmx-meter-active: {};\n\
  --rmx-meter-tertiary: {};\n\
  --rmx-meter-clip: {};\n\
  --rmx-meter-inactive: {};\n\
  --rmx-radius-card: {:.0}px;\n\
  --rmx-radius-control: {:.0}px;\n\
  --rmx-radius-pill: {:.0}px;\n\
  --rmx-card-padding: {:.0}px;\n\
  --rmx-slider-track-height: {:.0}px;\n\
  --rmx-slider-thumb-size: {:.0}px;\n\
  --rmx-font-scale: {:.2};\n\
  --rmx-font-size-title: {:.1}px;\n\
  --rmx-font-size-body: {:.1}px;\n\
  --rmx-motion-duration-ms: {}ms;\n\
  --rmx-reduced-motion: {};\n\
  --rmx-meter-style: {};\n\
  --rmx-meter-width: {:.0}px;\n\
}}\n",
            self.accent.to_css(),
            self.bg_card.to_css(),
            self.bg_surface.to_css(),
            self.bg_surface_container.to_css(),
            self.bg_surface_high.to_css(),
            self.bg_subtle.to_css(),
            self.border.to_css(),
            self.text_primary.to_css(),
            self.text_muted.to_css(),
            self.danger.to_css(),
            self.meter_active.to_css(),
            self.meter_tertiary.to_css(),
            self.meter_clip.to_css(),
            self.meter_inactive.to_css(),
            self.radius_card,
            self.radius_control,
            self.radius_pill,
            self.card_padding,
            self.slider_track_height,
            self.slider_thumb_size,
            self.font_scale,
            self.font_size_title,
            self.font_size_body,
            self.motion_duration_ms,
            if self.reduced_motion { "true" } else { "false" },
            self.meter_style.as_css(),
            self.meter_width,
        )
    }
}

/// Structured validation error returned by [`parse_theme_css`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ThemeParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Line {}: {}", self.line, self.message)
    }
}

/// Result of parsing a user theme stylesheet against a base built-in theme.
#[derive(Clone, Debug)]
pub struct ThemeParseResult {
    pub tokens: ThemeTokens,
    pub errors: Vec<ThemeParseError>,
}

/// Parse a RustMix CSS-subset stylesheet on top of `base`.
///
/// If any errors are found, `tokens` falls back to `base` when no valid declarations applied
/// (or preserves the caller's fallback choice — `errors` is non-empty so UI can display them
/// and refuse to activate broken CSS).
pub fn parse_theme_css(base: &ThemeTokens, css: &str) -> ThemeParseResult {
    let cleaned = strip_css_comments(css);
    let mut tokens = base.clone();
    let mut errors = Vec::new();
    let mut pos = 0usize;
    let bytes = cleaned.as_bytes();

    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }

        let sel_start = pos;
        let Some(open_rel) = cleaned[pos..].find('{') else {
            let line = line_at(&cleaned, sel_start);
            errors.push(ThemeParseError {
                line,
                message: "Expected '{' to open a selector block".to_string(),
            });
            break;
        };
        let selector = cleaned[sel_start..pos + open_rel].trim();
        let sel_line = line_at(&cleaned, sel_start);
        pos += open_rel + 1;

        let body_start = pos;
        let Some(close_rel) = cleaned[pos..].find('}') else {
            errors.push(ThemeParseError {
                line: sel_line,
                message: format!("Unclosed block for selector '{selector}'"),
            });
            break;
        };
        let body = &cleaned[body_start..pos + close_rel];
        pos += close_rel + 1;

        if !matches!(
            selector,
            ":root" | ".rmx-card" | ".rmx-control" | ".rmx-slider" | ".rmx-meter"
        ) {
            errors.push(ThemeParseError {
                line: sel_line,
                message: format!(
                    "Unsupported selector '{selector}' (supported: :root, .rmx-card, .rmx-control, .rmx-slider, .rmx-meter)"
                ),
            });
            continue;
        }

        let mut offset = 0usize;
        for raw_decl in body.split(';') {
            let decl_line = line_at(&cleaned, body_start + offset);
            offset += raw_decl.len() + 1;
            let decl = raw_decl.trim();
            if decl.is_empty() {
                continue;
            }
            let Some((raw_prop, raw_val)) = decl.split_once(':') else {
                errors.push(ThemeParseError {
                    line: decl_line,
                    message: format!(
                        "Malformed declaration '{decl}' (expected 'property: value;')"
                    ),
                });
                continue;
            };
            let prop = raw_prop.trim().to_ascii_lowercase();
            let val = raw_val.trim();
            if let Err(msg) = apply_declaration(&mut tokens, selector, &prop, val) {
                errors.push(ThemeParseError {
                    line: decl_line,
                    message: msg,
                });
            }
        }
    }

    if !errors.is_empty() {
        tokens = base.clone();
    }
    ThemeParseResult { tokens, errors }
}

fn line_at(text: &str, byte_idx: usize) -> usize {
    let clamped = byte_idx.min(text.len());
    text[..clamped].bytes().filter(|&b| b == b'\n').count() + 1
}

/// Remove `/* ... */` comments while keeping newlines so reported line numbers stay accurate.
fn strip_css_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if i + 1 < chars.len() && chars[i] == '/' && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                if chars[i] == '\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(chars.len());
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn apply_declaration(
    tokens: &mut ThemeTokens,
    selector: &str,
    prop: &str,
    val: &str,
) -> Result<(), String> {
    match selector {
        ":root" => apply_token(tokens, prop, val),
        ".rmx-card" => match prop {
            "border-radius" => {
                tokens.radius_card = parse_px(val, 0.0, 48.0)?;
                Ok(())
            }
            "padding" => {
                tokens.card_padding = parse_px(val, 4.0, 40.0)?;
                Ok(())
            }
            "background-color" | "background" => {
                tokens.bg_card = parse_color(val)?;
                Ok(())
            }
            "border-color" => {
                tokens.border = parse_color(val)?;
                Ok(())
            }
            _ => Err(format!("Unsupported property '{prop}' on .rmx-card")),
        },
        ".rmx-control" => match prop {
            "border-radius" => {
                tokens.radius_control = parse_px(val, 0.0, 999.0)?;
                Ok(())
            }
            "background-color" | "background" => {
                tokens.bg_subtle = parse_color(val)?;
                Ok(())
            }
            "border-color" => {
                tokens.border = parse_color(val)?;
                Ok(())
            }
            "color" => {
                tokens.text_primary = parse_color(val)?;
                Ok(())
            }
            _ => Err(format!("Unsupported property '{prop}' on .rmx-control")),
        },
        ".rmx-slider" => match prop {
            "height" => {
                tokens.slider_track_height = parse_px(val, 2.0, 20.0)?;
                Ok(())
            }
            "width" => {
                tokens.slider_thumb_size = parse_px(val, 10.0, 36.0)?;
                Ok(())
            }
            "accent-color" => {
                tokens.accent = parse_color(val)?;
                Ok(())
            }
            _ => Err(format!("Unsupported property '{prop}' on .rmx-slider")),
        },
        ".rmx-meter" => match prop {
            "color" => {
                tokens.meter_active = parse_color(val)?;
                Ok(())
            }
            "background-color" | "background" => {
                tokens.meter_inactive = parse_color(val)?;
                Ok(())
            }
            _ => Err(format!("Unsupported property '{prop}' on .rmx-meter")),
        },
        _ => Err(format!("Unsupported selector '{selector}'")),
    }
}

fn apply_token(tokens: &mut ThemeTokens, prop: &str, val: &str) -> Result<(), String> {
    match prop {
        "--rmx-accent" => tokens.accent = parse_color(val)?,
        "--rmx-bg-card" => tokens.bg_card = parse_color(val)?,
        "--rmx-bg-surface" => tokens.bg_surface = parse_color(val)?,
        "--rmx-bg-surface-container" => tokens.bg_surface_container = parse_color(val)?,
        "--rmx-bg-surface-high" => tokens.bg_surface_high = parse_color(val)?,
        "--rmx-bg-subtle" => tokens.bg_subtle = parse_color(val)?,
        "--rmx-border" => tokens.border = parse_color(val)?,
        "--rmx-text-primary" => tokens.text_primary = parse_color(val)?,
        "--rmx-text-muted" => tokens.text_muted = parse_color(val)?,
        "--rmx-danger" => tokens.danger = parse_color(val)?,
        "--rmx-meter-active" => tokens.meter_active = parse_color(val)?,
        "--rmx-meter-tertiary" => tokens.meter_tertiary = parse_color(val)?,
        "--rmx-meter-clip" => tokens.meter_clip = parse_color(val)?,
        "--rmx-meter-inactive" => tokens.meter_inactive = parse_color(val)?,
        "--rmx-radius-card" => tokens.radius_card = parse_px(val, 0.0, 48.0)?,
        "--rmx-radius-control" => tokens.radius_control = parse_px(val, 0.0, 999.0)?,
        "--rmx-radius-pill" => tokens.radius_pill = parse_px(val, 0.0, 999.0)?,
        "--rmx-card-padding" => tokens.card_padding = parse_px(val, 4.0, 40.0)?,
        "--rmx-slider-track-height" => tokens.slider_track_height = parse_px(val, 2.0, 20.0)?,
        "--rmx-slider-thumb-size" => tokens.slider_thumb_size = parse_px(val, 10.0, 36.0)?,
        "--rmx-font-scale" => tokens.font_scale = parse_range(val, 0.8, 1.3)?,
        "--rmx-font-size-title" => tokens.font_size_title = parse_px(val, 16.0, 42.0)?,
        "--rmx-font-size-body" => tokens.font_size_body = parse_px(val, 10.0, 22.0)?,
        "--rmx-motion-duration-ms" => {
            let trimmed = val.trim().trim_end_matches("ms").trim();
            let ms: u64 = trimmed
                .parse()
                .map_err(|_| format!("Invalid duration '{val}' (expected e.g. 240ms)"))?;
            tokens.motion_duration_ms = ms.clamp(0, 800);
        }
        "--rmx-reduced-motion" => match val.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => tokens.reduced_motion = true,
            "false" | "0" | "no" => tokens.reduced_motion = false,
            _ => return Err(format!("Invalid boolean '{val}' (expected true/false)")),
        },
        "--rmx-meter-style" => match val.to_ascii_lowercase().as_str() {
            "fluent" | "bars" => tokens.meter_style = MeterStyle::Fluent,
            "expressive" => tokens.meter_style = MeterStyle::Expressive,
            _ => {
                return Err(format!(
                    "Invalid meter style '{val}' (expected fluent or expressive)"
                ));
            }
        },
        "--rmx-meter-width" => tokens.meter_width = parse_px(val, 4.0, 24.0)?,
        _ => return Err(format!("Unknown token '{prop}'")),
    }
    Ok(())
}

fn parse_px(val: &str, min: f64, max: f64) -> Result<f64, String> {
    let trimmed = val.trim().trim_end_matches("px").trim();
    parse_range(trimmed, min, max)
}

fn parse_range(val: &str, min: f64, max: f64) -> Result<f64, String> {
    let n: f64 = val
        .trim()
        .parse()
        .map_err(|_| format!("Invalid number '{val}'"))?;
    if !n.is_finite() {
        return Err(format!("Non-finite number '{val}'"));
    }
    Ok(n.clamp(min, max))
}

fn parse_color(val: &str) -> Result<ThemeColor, String> {
    let s = val.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return match hex.len() {
            3 => {
                let r = parse_hex_nibble(&hex[0..1])? * 17;
                let g = parse_hex_nibble(&hex[1..2])? * 17;
                let b = parse_hex_nibble(&hex[2..3])? * 17;
                Ok(ThemeColor::rgb(r, g, b))
            }
            6 => {
                let r = parse_hex_byte(&hex[0..2])?;
                let g = parse_hex_byte(&hex[2..4])?;
                let b = parse_hex_byte(&hex[4..6])?;
                Ok(ThemeColor::rgb(r, g, b))
            }
            8 => {
                let r = parse_hex_byte(&hex[0..2])?;
                let g = parse_hex_byte(&hex[2..4])?;
                let b = parse_hex_byte(&hex[4..6])?;
                let a = parse_hex_byte(&hex[6..8])?;
                Ok(ThemeColor::argb(a, r, g, b))
            }
            _ => Err(format!("Invalid hex color '{s}'")),
        };
    }
    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .and_then(|x| x.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 4 {
            return Err(format!("Invalid rgba() color '{s}'"));
        }
        let r = parse_u8(parts[0])?;
        let g = parse_u8(parts[1])?;
        let b = parse_u8(parts[2])?;
        let a_f: f64 = parts[3]
            .parse()
            .map_err(|_| format!("Invalid alpha in '{s}'"))?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let a = (a_f.clamp(0.0, 1.0) * 255.0).round() as u8;
        return Ok(ThemeColor::argb(a, r, g, b));
    }
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|x| x.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 3 {
            return Err(format!("Invalid rgb() color '{s}'"));
        }
        return Ok(ThemeColor::rgb(
            parse_u8(parts[0])?,
            parse_u8(parts[1])?,
            parse_u8(parts[2])?,
        ));
    }
    Err(format!(
        "Unsupported color '{s}' (use #rgb, #rrggbb, #rrggbbaa, rgb(), or rgba())"
    ))
}

fn parse_hex_nibble(s: &str) -> Result<u8, String> {
    u8::from_str_radix(s, 16).map_err(|_| format!("Invalid hex digit '{s}'"))
}

fn parse_hex_byte(s: &str) -> Result<u8, String> {
    u8::from_str_radix(s, 16).map_err(|_| format!("Invalid hex byte '{s}'"))
}

fn parse_u8(s: &str) -> Result<u8, String> {
    let n: i32 = s.parse().map_err(|_| format!("Invalid channel '{s}'"))?;
    u8::try_from(n.clamp(0, 255)).map_err(|_| format!("Channel out of range '{s}'"))
}

/// Stable per-user custom themes directory outside the installation folder.
pub fn themes_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map_or_else(std::env::temp_dir, PathBuf::from);
    base.join("RustMix").join("themes")
}

/// Sanitize a custom theme name into a safe filename stem (no path separators or reserved chars).
pub fn sanitize_theme_name(name: &str) -> Result<String, String> {
    let stem: String = name
        .trim()
        .trim_end_matches(".css")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .collect::<String>()
        .trim()
        .replace(' ', "-");
    if stem.is_empty() {
        return Err("Theme name must contain letters or numbers".to_string());
    }
    if BuiltinTheme::from_id(&stem).is_some() {
        return Err(format!("'{stem}' is reserved for a built-in theme"));
    }
    Ok(stem)
}

/// List sorted custom `.css` theme names stored in [`themes_dir`].
pub fn list_custom_themes() -> Vec<String> {
    let dir = themes_dir();
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("css") {
                p.file_stem().and_then(|s| s.to_str()).map(str::to_owned)
            } else {
                None
            }
        })
        .collect();
    names.sort();
    names
}

pub fn load_custom_theme_css(name: &str) -> std::io::Result<String> {
    let safe = sanitize_theme_name(name)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    fs::read_to_string(themes_dir().join(format!("{safe}.css")))
}

/// Atomically save a custom `.css` theme to the per-user themes folder.
pub fn save_custom_theme_css(name: &str, css: &str) -> std::io::Result<PathBuf> {
    let safe = sanitize_theme_name(name)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let dir = themes_dir();
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{safe}.css"));
    let tmp = path.with_extension("css.tmp");
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(css.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &path)?;
        Ok(())
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(path)
}

pub fn delete_custom_theme(name: &str) -> std::io::Result<()> {
    let safe = sanitize_theme_name(name)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let path = themes_dir().join(format!("{safe}.css"));
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub fn export_theme_to_path(css: &str, dest: &Path) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest, css)
}

pub fn import_theme_from_path(src: &Path) -> std::io::Result<(String, String)> {
    let css = fs::read_to_string(src)?;
    let raw_name = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("imported-theme");
    let safe = sanitize_theme_name(raw_name).unwrap_or_else(|_| "imported-theme".to_string());
    Ok((safe, css))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_differ_and_keep_fluent_default() {
        assert_eq!(BuiltinTheme::default(), BuiltinTheme::Fluent);
        let fluent = ThemeTokens::builtin(BuiltinTheme::Fluent, true, [245, 148, 66]);
        let m3 = ThemeTokens::builtin(BuiltinTheme::Material3Expressive, true, [245, 148, 66]);
        assert_eq!(fluent.meter_style, MeterStyle::Fluent);
        assert_eq!(m3.meter_style, MeterStyle::Expressive);
        assert!(m3.radius_card >= 24.0);
        assert!(m3.slider_track_height > fluent.slider_track_height);
        assert!(m3.meter_width > fluent.meter_width);
        assert_eq!(m3.accent, ThemeColor::rgb(255, 122, 26));
    }

    #[test]
    fn css_roundtrip_and_component_selectors_parse_cleanly() {
        let base = ThemeTokens::builtin(BuiltinTheme::Material3Expressive, true, [255, 122, 26]);
        let css = base.to_css();
        let parsed = parse_theme_css(&base, &css);
        assert!(parsed.errors.is_empty(), "errors: {:?}", parsed.errors);
        assert_eq!(parsed.tokens.accent, base.accent);
        assert_eq!(parsed.tokens.meter_style, MeterStyle::Expressive);

        let override_css = r"
            /* Custom overrides */
            :root {
                --rmx-accent: #ff7a1a;
                --rmx-meter-style: expressive;
                --rmx-meter-width: 14px;
                --rmx-bg-card: rgba(34, 26, 21, 0.90);
            }
            .rmx-card { border-radius: 28px; padding: 20px; }
            .rmx-slider { height: 12px; width: 26px; }
        ";
        let res = parse_theme_css(&base, override_css);
        assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
        assert!((res.tokens.radius_card - 28.0).abs() < f64::EPSILON);
        assert!((res.tokens.card_padding - 20.0).abs() < f64::EPSILON);
        assert!((res.tokens.slider_track_height - 12.0).abs() < f64::EPSILON);
        assert!((res.tokens.slider_thumb_size - 26.0).abs() < f64::EPSILON);
    }

    #[test]
    fn broken_css_reports_errors_and_falls_back_to_base() {
        let base = ThemeTokens::builtin(BuiltinTheme::Fluent, true, [245, 148, 66]);
        let broken = r"
            :root {
                --rmx-accent: not-a-color;
                --rmx-unknown: 42px;
            }
            div { color: red; }
        ";
        let res = parse_theme_css(&base, broken);
        assert!(res.errors.len() >= 3);
        assert_eq!(res.tokens, base);
    }

    #[test]
    fn sanitize_theme_name_blocks_traversal_and_reserved() {
        assert_eq!(sanitize_theme_name("My Neon.css").unwrap(), "My-Neon");
        assert!(sanitize_theme_name("fluent").is_err());
        assert!(sanitize_theme_name("///").is_err());
        assert_eq!(sanitize_theme_name("../evil").unwrap(), "evil");
    }
}
