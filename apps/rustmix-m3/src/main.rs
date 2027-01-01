//! Pure Rust **Material 3 Expressive** frontend for RustMix powered by **Iced** (zero WinUI).
//!
//! Design language:
//! - Warm orange-seeded (`#ff7a1a`) tonal surfaces — **no wireframe borders** and minimal boxes.
//! - Pill controls, `28px` rounded tonal channel columns, thick `12px` rounded vertical faders
//!   with tactile `24px` thumbs, and expressive `12px` rounded tonal level meters (red only at
//!   clip/mute — zero dot-matrix / Nothing dots, zero decorative left vertical bars).
//! - Built-in CSS-subset theme engine shared with `rustmix-winui/src/theme.rs`.

#![allow(
    clippy::assigning_clones,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::if_not_else,
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_value,
    clippy::option_if_let_else,
    clippy::suboptimal_flops,
    clippy::too_many_lines,
    clippy::unused_self
)]

#[allow(dead_code, clippy::many_single_char_names, clippy::doc_markdown)]
#[path = "../../rustmix-winui/src/theme.rs"]
mod theme;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::alignment::{Horizontal, Vertical};
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke};
use iced::widget::{
    Column, Row, Space, button, column, container, pick_list, row, scrollable, slider, text,
    text_editor, text_input, toggler,
};
use iced::{
    Background, Color, Element, Length, Padding, Point, Rectangle, Size, Subscription, Task, Theme,
    time,
};
use rustmix_audio::{
    AudioBackend, AudioDevice, AudioSession, WasapiThread, clean_display_name, is_system_session,
};
use rustmix_core::{ChannelId, EqBand, FilterKind, ParametricEq};
use rustmix_dsp::{ParametricEqProcessor, log_frequency_axis};
use serde::{Deserialize, Serialize};

const APP_CHANNELS: [ChannelId; 6] = [
    ChannelId::Master,
    ChannelId::Game,
    ChannelId::Chat,
    ChannelId::Media,
    ChannelId::Aux,
    ChannelId::Mic,
];

fn compact_device_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(start) = trimmed.find('(')
        && let Some(end) = trimmed.rfind(')')
        && end > start + 1
    {
        let inner = trimmed[start + 1..end].trim();
        return inner.chars().take(18).collect();
    }
    trimmed.chars().take(18).collect()
}

fn filter_short_label(kind: FilterKind) -> &'static str {
    match kind {
        FilterKind::LowShelf => "LS",
        FilterKind::Peaking => "PK",
        FilterKind::HighShelf => "HS",
        FilterKind::HighPass => "HP",
        FilterKind::LowPass => "LP",
    }
}

const DEFAULT_EQ_6: [(FilterKind, f64, f64); 6] = [
    (FilterKind::LowShelf, 40.0, 0.71),
    (FilterKind::Peaking, 140.0, 1.0),
    (FilterKind::Peaking, 450.0, 1.0),
    (FilterKind::Peaking, 1_400.0, 1.0),
    (FilterKind::Peaking, 4_500.0, 1.0),
    (FilterKind::HighShelf, 12_000.0, 0.71),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Mixer,
    Channel(ChannelId),
    Settings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct EqNode {
    enabled: bool,
    kind: FilterKind,
    freq_hz: f64,
    gain_db: f64,
    q: f64,
}

impl Default for EqNode {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: FilterKind::Peaking,
            freq_hz: 1_000.0,
            gain_db: 0.0,
            q: 1.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ChannelEqState {
    enabled: bool,
    preamp_db: f64,
    nodes: Vec<EqNode>,
}

impl Default for ChannelEqState {
    fn default() -> Self {
        Self {
            enabled: true,
            preamp_db: 0.0,
            nodes: DEFAULT_EQ_6
                .iter()
                .map(|&(kind, freq_hz, q)| EqNode {
                    enabled: true,
                    kind,
                    freq_hz,
                    gain_db: 0.0,
                    q,
                })
                .collect(),
        }
    }
}

/// Shared per-user config preserving unknown fields written by `rustmix-winui`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct M3Config {
    #[serde(default = "default_true")]
    dark_mode: bool,
    #[serde(default = "default_m3_id")]
    theme_id: String,
    #[serde(default = "default_accent")]
    accent_rgb: [u8; 3],
    #[serde(default)]
    channel_volumes: HashMap<ChannelId, f32>,
    #[serde(default)]
    channel_mutes: HashMap<ChannelId, bool>,
    #[serde(default)]
    selected_devices: HashMap<ChannelId, String>,
    #[serde(default)]
    m3_eq: HashMap<ChannelId, ChannelEqState>,
    #[serde(flatten)]
    extra: HashMap<String, serde_json::Value>,
}

const fn default_true() -> bool {
    true
}

fn default_m3_id() -> String {
    theme::BuiltinTheme::Material3Expressive.id().to_string()
}

const fn default_accent() -> [u8; 3] {
    [255, 122, 26]
}

impl Default for M3Config {
    fn default() -> Self {
        Self {
            dark_mode: true,
            theme_id: default_m3_id(),
            accent_rgb: default_accent(),
            channel_volumes: HashMap::new(),
            channel_mutes: HashMap::new(),
            selected_devices: HashMap::new(),
            m3_eq: HashMap::new(),
            extra: HashMap::new(),
        }
    }
}

impl M3Config {
    fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("LOCALAPPDATA"))
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map_or_else(std::env::temp_dir, PathBuf::from);
        base.join("RustMix").join("winui_config.json")
    }

    fn load() -> Self {
        let path = Self::path();
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(raw.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, &json).is_ok() {
                let _ = fs::rename(&tmp, &path);
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Message {
    Navigate(Page),
    RefreshAudio,
    Tick,
    SetVolume(ChannelId, f32),
    ToggleMute(ChannelId),
    SelectDevice(ChannelId, String),
    // EQ
    SelectEqNode(ChannelId, usize),
    ToggleEqEnabled(ChannelId, bool),
    ToggleEqNodeEnabled(ChannelId, usize, bool),
    SetEqNodeFreq(ChannelId, usize, f64),
    SetEqNodeGain(ChannelId, usize, f64),
    SetEqNodeQ(ChannelId, usize, f64),
    SetEqPreamp(ChannelId, f64),
    ResetEq(ChannelId),
    // Themes / CSS editor
    SelectTheme(String),
    ToggleDarkMode(bool),
    SetThemeName(String),
    CssEditorAction(text_editor::Action),
    PreviewCss,
    SaveCssTheme,
    DeleteCssTheme(String),
    ResetCssToM3,
    OpenThemesFolder,
}

struct RustMixM3 {
    config: M3Config,
    tokens: theme::ThemeTokens,
    theme_errors: Vec<theme::ThemeParseError>,
    theme_status: Option<String>,
    theme_name_input: String,
    css_editor: text_editor::Content,
    page: Page,
    audio: Option<WasapiThread>,
    devices: Vec<AudioDevice>,
    capture_devices: Vec<AudioDevice>,
    sessions: Vec<AudioSession>,
    selected_eq_node: HashMap<ChannelId, usize>,
    display_peaks: [f32; 6],
    peak_holds: [f32; 6],
    peak_hold_until: [Instant; 6],
    last_meter_tick: Instant,
    meter_cache: [canvas::Cache; 6],
    fader_cache: [canvas::Cache; 6],
    eq_cache: canvas::Cache,
    meter_phase: f32,
}

impl Default for RustMixM3 {
    fn default() -> Self {
        let mut config = M3Config::load();
        // rustmix-m3 defaults to Material 3 Expressive even if config had no theme set.
        if config.theme_id.trim().is_empty() || config.theme_id == "fluent" {
            config.theme_id = theme::BuiltinTheme::Material3Expressive.id().to_string();
        }
        let (tokens, theme_errors) = resolve_tokens(&config);
        let initial_css = tokens.to_css();

        let audio = WasapiThread::spawn().ok();
        let (devices, capture_devices, sessions) = audio.as_ref().map_or_else(
            || (Vec::new(), Vec::new(), Vec::new()),
            |a| {
                let d = a.list_devices().unwrap_or_default();
                let c = a.list_capture_devices().unwrap_or_default();
                let s = a
                    .list_sessions()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|sess| !is_system_session(sess.pid, &sess.app_path, &sess.display_name))
                    .collect();
                (d, c, s)
            },
        );
        let now = Instant::now();
        Self {
            config,
            tokens,
            theme_errors,
            theme_status: None,
            theme_name_input: "my-m3-theme".to_string(),
            css_editor: text_editor::Content::with_text(&initial_css),
            page: Page::Mixer,
            audio,
            devices,
            capture_devices,
            sessions,
            selected_eq_node: HashMap::new(),
            display_peaks: [0.0; 6],
            peak_holds: [0.0; 6],
            peak_hold_until: [now; 6],
            last_meter_tick: now,
            meter_cache: std::array::from_fn(|_| canvas::Cache::new()),
            fader_cache: std::array::from_fn(|_| canvas::Cache::new()),
            eq_cache: canvas::Cache::new(),
            meter_phase: 0.0,
        }
    }
}

fn resolve_tokens(config: &M3Config) -> (theme::ThemeTokens, Vec<theme::ThemeParseError>) {
    if let Some(builtin) = theme::BuiltinTheme::from_id(&config.theme_id) {
        return (
            theme::ThemeTokens::builtin(builtin, config.dark_mode, config.accent_rgb),
            Vec::new(),
        );
    }
    let fallback = theme::ThemeTokens::builtin(
        theme::BuiltinTheme::Material3Expressive,
        config.dark_mode,
        config.accent_rgb,
    );
    match theme::load_custom_theme_css(&config.theme_id) {
        Ok(css) => {
            let parsed = theme::parse_theme_css(&fallback, &css);
            (parsed.tokens, parsed.errors)
        }
        Err(err) => (
            fallback,
            vec![theme::ThemeParseError {
                line: 1,
                message: format!("Could not load '{}': {err}", config.theme_id),
            }],
        ),
    }
}

const fn ic(c: theme::ThemeColor) -> Color {
    Color {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    }
}

const fn channel_index(id: ChannelId) -> usize {
    match id {
        ChannelId::Master => 0,
        ChannelId::Game => 1,
        ChannelId::Chat => 2,
        ChannelId::Media => 3,
        ChannelId::Aux => 4,
        ChannelId::Mic => 5,
    }
}

const fn channel_label(id: ChannelId) -> &'static str {
    match id {
        ChannelId::Master => "Master",
        ChannelId::Game => "Game",
        ChannelId::Chat => "Chat",
        ChannelId::Media => "Media",
        ChannelId::Aux => "Aux",
        ChannelId::Mic => "Mic",
    }
}

fn channel_glyph(id: ChannelId) -> Color {
    match id {
        ChannelId::Master | ChannelId::Game => Color::from_rgb8(255, 122, 26),
        ChannelId::Chat => Color::from_rgb8(116, 178, 255),
        ChannelId::Media => Color::from_rgb8(92, 214, 152),
        ChannelId::Aux => Color::from_rgb8(192, 148, 255),
        ChannelId::Mic => Color::from_rgb8(94, 214, 212),
    }
}

impl RustMixM3 {
    fn channel_volume(&self, id: ChannelId) -> f32 {
        self.config
            .channel_volumes
            .get(&id)
            .copied()
            .unwrap_or(1.0)
            .clamp(0.0, 1.5)
    }

    fn channel_muted(&self, id: ChannelId) -> bool {
        self.config.channel_mutes.get(&id).copied().unwrap_or(false)
    }

    fn eq_state(&self, id: ChannelId) -> ChannelEqState {
        self.config.m3_eq.get(&id).cloned().unwrap_or_default()
    }

    fn refresh_tokens(&mut self) {
        let (tokens, errors) = resolve_tokens(&self.config);
        self.tokens = tokens;
        self.theme_errors = errors;
        for c in &self.meter_cache {
            c.clear();
        }
        for c in &self.fader_cache {
            c.clear();
        }
        self.eq_cache.clear();
    }

    fn theme(&self) -> Theme {
        let t = &self.tokens;
        Theme::custom(
            "RustMix M3 Expressive".to_string(),
            iced::theme::Palette {
                background: ic(t.bg_surface),
                text: ic(t.text_primary),
                primary: ic(t.accent),
                success: Color::from_rgb8(92, 214, 152),
                danger: ic(t.danger),
            },
        )
    }

    fn subscription(&self) -> Subscription<Message> {
        let meters_active = self
            .display_peaks
            .iter()
            .chain(self.peak_holds.iter())
            .any(|&v| v > 0.002);
        if meters_active {
            time::every(Duration::from_millis(33)).map(|_| Message::Tick)
        } else {
            Subscription::none()
        }
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Navigate(page) => {
                self.page = page;
                self.eq_cache.clear();
            }
            Message::RefreshAudio => {
                if let Some(a) = &self.audio {
                    if let Ok(d) = a.list_devices() {
                        self.devices = d;
                    }
                    if let Ok(c) = a.list_capture_devices() {
                        self.capture_devices = c;
                    }
                    if let Ok(s) = a.list_sessions() {
                        self.sessions = s
                            .into_iter()
                            .filter(|sess| {
                                !is_system_session(sess.pid, &sess.app_path, &sess.display_name)
                            })
                            .collect();
                    }
                }
            }
            Message::Tick => {
                let now = Instant::now();
                let dt = now.duration_since(self.last_meter_tick).as_secs_f32();
                self.last_meter_tick = now;
                self.meter_phase += dt;

                let raw_peaks: [f32; 6] = [0.0; 6];

                let mut changed = false;
                for i in 0..6 {
                    let muted = self.channel_muted(APP_CHANNELS[i]);
                    let vol = self.channel_volume(APP_CHANNELS[i]).min(1.0);
                    let target = if muted {
                        0.0
                    } else {
                        (raw_peaks[i] * vol).clamp(0.0, 1.0)
                    };
                    let prev = self.display_peaks[i];
                    let next = if target > prev {
                        prev + (target - prev) * 0.55
                    } else {
                        (prev - dt * 1.4).max(target)
                    };
                    if (next - prev).abs() > 0.002 {
                        self.display_peaks[i] = next;
                        self.meter_cache[i].clear();
                        changed = true;
                    }
                    if next >= self.peak_holds[i] {
                        self.peak_holds[i] = next;
                        self.peak_hold_until[i] = now + Duration::from_millis(650);
                    } else if now >= self.peak_hold_until[i] {
                        self.peak_holds[i] = (self.peak_holds[i] - dt * 0.9).max(next);
                        self.meter_cache[i].clear();
                    }
                }
                let _ = changed;
            }
            Message::SetVolume(id, vol) => {
                let clamped = vol.clamp(0.0, 1.5);
                self.config.channel_volumes.insert(id, clamped);
                self.fader_cache[channel_index(id)].clear();
                self.config.save();
            }
            Message::ToggleMute(id) => {
                let next = !self.channel_muted(id);
                self.config.channel_mutes.insert(id, next);
                let idx = channel_index(id);
                self.fader_cache[idx].clear();
                self.meter_cache[idx].clear();
                self.config.save();
            }
            Message::SelectDevice(id, name) => {
                let list = if id == ChannelId::Mic {
                    &self.capture_devices
                } else {
                    &self.devices
                };
                if let Some(dev) = list
                    .iter()
                    .find(|d| d.name == name || compact_device_name(&d.name) == name)
                {
                    self.config.selected_devices.insert(id, dev.id.clone());
                    self.config.save();
                }
            }
            Message::SelectEqNode(id, idx) => {
                self.selected_eq_node.insert(id, idx);
                self.eq_cache.clear();
            }
            Message::ToggleEqEnabled(id, on) => {
                self.config.m3_eq.entry(id).or_default().enabled = on;
                self.eq_cache.clear();
                self.config.save();
            }
            Message::ToggleEqNodeEnabled(id, idx, on) => {
                let eq = self.config.m3_eq.entry(id).or_default();
                if let Some(n) = eq.nodes.get_mut(idx) {
                    n.enabled = on;
                    self.eq_cache.clear();
                    self.config.save();
                }
            }
            Message::SetEqNodeFreq(id, idx, f) => {
                let eq = self.config.m3_eq.entry(id).or_default();
                if let Some(n) = eq.nodes.get_mut(idx) {
                    n.freq_hz = f.clamp(20.0, 20_000.0);
                    self.eq_cache.clear();
                    self.config.save();
                }
            }
            Message::SetEqNodeGain(id, idx, db) => {
                let eq = self.config.m3_eq.entry(id).or_default();
                if let Some(n) = eq.nodes.get_mut(idx) {
                    n.gain_db = db.clamp(-12.0, 12.0);
                    self.eq_cache.clear();
                    self.config.save();
                }
            }
            Message::SetEqNodeQ(id, idx, q) => {
                let eq = self.config.m3_eq.entry(id).or_default();
                if let Some(n) = eq.nodes.get_mut(idx) {
                    n.q = q.clamp(0.1, 18.0);
                    self.eq_cache.clear();
                    self.config.save();
                }
            }
            Message::SetEqPreamp(id, db) => {
                self.config.m3_eq.entry(id).or_default().preamp_db = db.clamp(-12.0, 12.0);
                self.eq_cache.clear();
                self.config.save();
            }
            Message::ResetEq(id) => {
                self.config.m3_eq.insert(id, ChannelEqState::default());
                self.eq_cache.clear();
                self.config.save();
            }
            Message::SelectTheme(id) => {
                self.config.theme_id = id;
                self.refresh_tokens();
                self.css_editor = text_editor::Content::with_text(&self.tokens.to_css());
                self.theme_status = Some(format!("Active theme: {}", self.config.theme_id));
                self.config.save();
            }
            Message::ToggleDarkMode(on) => {
                self.config.dark_mode = on;
                self.refresh_tokens();
                self.css_editor = text_editor::Content::with_text(&self.tokens.to_css());
                self.config.save();
            }
            Message::SetThemeName(name) => {
                self.theme_name_input = name;
            }
            Message::CssEditorAction(action) => {
                self.css_editor.perform(action);
            }
            Message::PreviewCss => {
                let base = theme::ThemeTokens::builtin(
                    theme::BuiltinTheme::Material3Expressive,
                    self.config.dark_mode,
                    self.config.accent_rgb,
                );
                let css = self.css_editor.text();
                let res = theme::parse_theme_css(&base, &css);
                self.theme_errors = res.errors;
                if self.theme_errors.is_empty() {
                    self.tokens = res.tokens;
                    for c in &self.meter_cache {
                        c.clear();
                    }
                    for c in &self.fader_cache {
                        c.clear();
                    }
                    self.eq_cache.clear();
                    self.theme_status =
                        Some("Preview applied (click Save to persist).".to_string());
                } else {
                    self.tokens = base;
                    self.theme_status =
                        Some("CSS errors found — fell back to Material 3 Expressive.".to_string());
                }
            }
            Message::SaveCssTheme => {
                let base = theme::ThemeTokens::builtin(
                    theme::BuiltinTheme::Material3Expressive,
                    self.config.dark_mode,
                    self.config.accent_rgb,
                );
                let css = self.css_editor.text();
                let res = theme::parse_theme_css(&base, &css);
                if !res.errors.is_empty() {
                    self.theme_errors = res.errors;
                    self.theme_status = Some("Fix CSS errors before saving.".to_string());
                } else {
                    match theme::save_custom_theme_css(&self.theme_name_input, &css) {
                        Ok(path) => {
                            let stem = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("custom")
                                .to_string();
                            self.config.theme_id = stem.clone();
                            self.tokens = res.tokens;
                            self.theme_errors.clear();
                            self.theme_status = Some(format!("Saved & applied '{stem}.css'."));
                            self.config.save();
                        }
                        Err(e) => {
                            self.theme_status = Some(format!("Save failed: {e}"));
                        }
                    }
                }
            }
            Message::DeleteCssTheme(name) => {
                if let Err(e) = theme::delete_custom_theme(&name) {
                    self.theme_status = Some(format!("Delete failed: {e}"));
                } else {
                    if self.config.theme_id == name {
                        self.config.theme_id =
                            theme::BuiltinTheme::Material3Expressive.id().to_string();
                        self.config.save();
                    }
                    self.refresh_tokens();
                    self.theme_status = Some(format!("Deleted '{name}.css'."));
                }
            }
            Message::ResetCssToM3 => {
                self.config.theme_id = theme::BuiltinTheme::Material3Expressive.id().to_string();
                self.refresh_tokens();
                self.css_editor = text_editor::Content::with_text(&self.tokens.to_css());
                self.theme_status = Some("Reset to Material 3 Expressive.".to_string());
                self.config.save();
            }
            Message::OpenThemesFolder => {
                let dir = theme::themes_dir();
                let _ = fs::create_dir_all(&dir);
                #[cfg(target_os = "windows")]
                let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let sidebar = self.view_sidebar();
        let body = match self.page {
            Page::Mixer => self.view_mixer(),
            Page::Channel(id) => self.view_channel(id),
            Page::Settings => self.view_settings(),
        };

        let bg_surface = ic(self.tokens.bg_surface);
        container(row![sidebar, body].spacing(0).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(bg_surface)),
                ..Default::default()
            })
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let is_dark = self.config.dark_mode;
        let accent = ic(t.accent);
        let text_primary = ic(t.text_primary);
        let text_muted = ic(t.text_muted);
        // MD3 spec: active navigation rail item uses secondary-container + on-secondary-container
        let sec_container = if is_dark {
            Color::from_rgb8(0x52, 0x3A, 0x2A)
        } else {
            Color::from_rgb8(0xFF, 0xDC, 0xC6)
        };
        let on_sec_container = if is_dark {
            Color::from_rgb8(0xFF, 0xDF, 0xCC)
        } else {
            Color::from_rgb8(0x2F, 0x15, 0x00)
        };

        let nav_btn =
            |label: &'static str, target: Page, glyph: NavGlyph| -> Element<'_, Message> {
                let selected = self.page == target;
                let fg = if selected {
                    on_sec_container
                } else {
                    text_muted
                };
                let icon = Canvas::new(NavIconProgram { glyph, color: fg })
                    .width(18)
                    .height(18);
                button(
                    row![icon, text(label).size(14).color(fg)]
                        .spacing(12)
                        .align_y(Vertical::Center),
                )
                .width(Length::Fill)
                .padding(Padding::from([14, 18]))
                .style(move |_, status| {
                    let bg = if selected {
                        Some(Background::Color(sec_container))
                    } else if matches!(status, button::Status::Hovered) {
                        Some(Background::Color(Color {
                            a: 0.08,
                            ..text_primary
                        }))
                    } else {
                        None
                    };
                    button::Style {
                        background: bg,
                        text_color: fg,
                        border: iced::border::rounded(999.0),
                        ..Default::default()
                    }
                })
                .on_press(Message::Navigate(target))
                .into()
            };

        let brand = row![
            container(Space::with_width(0).height(0))
                .width(12)
                .height(12)
                .style(move |_| container::Style {
                    background: Some(Background::Color(accent)),
                    border: iced::border::rounded(6.0),
                    ..Default::default()
                }),
            text("RustMix").size(22).color(text_primary),
        ]
        .spacing(12)
        .align_y(Vertical::Center);

        let top = column![
            container(brand).padding(Padding::from([10, 14])),
            Space::with_height(16),
            nav_btn("Mixer", Page::Mixer, NavGlyph::Mixer),
            nav_btn("Game", Page::Channel(ChannelId::Game), NavGlyph::Game),
            nav_btn("Chat", Page::Channel(ChannelId::Chat), NavGlyph::Chat),
            nav_btn("Media", Page::Channel(ChannelId::Media), NavGlyph::Media),
            nav_btn("Aux", Page::Channel(ChannelId::Aux), NavGlyph::Aux),
            nav_btn("Mic", Page::Channel(ChannelId::Mic), NavGlyph::Mic),
        ]
        .spacing(4);

        let bottom = column![nav_btn("Settings", Page::Settings, NavGlyph::Settings)].spacing(4);

        // MD3 Expanded Navigation Rail sits directly on `surface` (elevation 0, zero box)
        container(
            column![top, Space::with_height(Length::Fill), bottom]
                .height(Length::Fill)
                .padding(Padding {
                    top: 18.0,
                    right: 8.0,
                    bottom: 20.0,
                    left: 16.0,
                }),
        )
        .width(216)
        .height(Length::Fill)
        .into()
    }

    fn view_mixer(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let text_primary = ic(t.text_primary);
        let text_muted = ic(t.text_muted);
        let card_bg = ic(t.bg_card);
        let pill_bg = ic(t.bg_subtle);
        let high_bg = ic(t.bg_surface_high);
        let accent = ic(t.accent);
        let danger = ic(t.danger);
        let card_radius = t.radius_card as f32;

        let refresh_btn = button(text("Refresh").size(12.5).color(text_primary))
            .padding(Padding::from([9, 18]))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(match status {
                    button::Status::Hovered => high_bg,
                    _ => pill_bg,
                })),
                text_color: text_primary,
                border: iced::border::rounded(999.0),
                ..Default::default()
            })
            .on_press(Message::RefreshAudio);

        let header = row![
            text("Mixer").size(28).color(text_primary),
            Space::with_width(Length::Fill),
            refresh_btn,
        ]
        .align_y(Vertical::Center);

        let mut cols = Row::new().spacing(16).height(Length::Fill);

        for &ch_id in &APP_CHANNELS {
            let idx = channel_index(ch_id);
            let vol = self.channel_volume(ch_id);
            let muted = self.channel_muted(ch_id);
            let ch_color = channel_glyph(ch_id);

            let title_btn = button(
                row![
                    container(Space::with_width(0).height(0))
                        .width(9)
                        .height(9)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(if muted {
                                danger
                            } else {
                                ch_color
                            })),
                            border: iced::border::rounded(5.0),
                            ..Default::default()
                        }),
                    text(channel_label(ch_id)).size(15).color(text_primary),
                ]
                .spacing(8)
                .align_y(Vertical::Center),
            )
            .padding(Padding::from([4, 4]))
            .style(|_, _| button::Style {
                background: None,
                ..Default::default()
            })
            .on_press(Message::Navigate(if ch_id == ChannelId::Master {
                Page::Mixer
            } else {
                Page::Channel(ch_id)
            }));

            let dev_list = if ch_id == ChannelId::Mic {
                &self.capture_devices
            } else {
                &self.devices
            };
            let options: Vec<String> = dev_list
                .iter()
                .map(|d| compact_device_name(&d.name))
                .collect();
            let selected_name = self
                .config
                .selected_devices
                .get(&ch_id)
                .and_then(|saved_id| dev_list.iter().find(|d| &d.id == saved_id))
                .map(|d| compact_device_name(&d.name))
                .or_else(|| options.first().cloned());

            let picker = pick_list(options, selected_name, move |name| {
                Message::SelectDevice(ch_id, name)
            })
            .placeholder("Select device")
            .text_size(11.5)
            .width(Length::Fill)
            .padding(Padding {
                top: 9.0,
                right: 24.0,
                bottom: 9.0,
                left: 12.0,
            })
            .style(move |_, _| pick_list::Style {
                text_color: text_primary,
                placeholder_color: text_muted,
                handle_color: text_muted,
                background: Background::Color(pill_bg),
                border: iced::border::rounded(999.0),
            });

            let fader = Canvas::new(FaderProgram {
                id: ch_id,
                volume: vol,
                muted,
                accent,
                track_bg: high_bg,
                surface_bg: card_bg,
                text_muted,
                rail_w: t.meter_width as f32,
                cache: &self.fader_cache[idx],
            })
            .width(42)
            .height(Length::Fill);

            let meter = Canvas::new(MeterProgram {
                peak: self.display_peaks[idx],
                hold: self.peak_holds[idx],
                muted,
                active: ic(t.meter_active),
                tertiary: ic(t.meter_tertiary),
                clip: ic(t.meter_clip),
                inactive: ic(t.meter_inactive),
                hold_color: text_primary,
                width: t.meter_width as f32,
                cache: &self.meter_cache[idx],
            })
            .width(t.meter_width as f32)
            .height(Length::Fill);

            let fader_meter_row = container(
                row![fader, meter]
                    .spacing(16)
                    .height(Length::Fill)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center);

            let pct_label = text(format!("{:.0}%", vol * 100.0))
                .size(22)
                .wrapping(text::Wrapping::None)
                .color(if vol > 1.005 && !muted {
                    accent
                } else {
                    text_primary
                });

            let mute_btn = button(
                text(if muted { "Muted" } else { "Mute" })
                    .size(13.0)
                    .wrapping(text::Wrapping::None)
                    .align_x(Horizontal::Center)
                    .width(Length::Fill)
                    .color(if muted { Color::WHITE } else { text_primary }),
            )
            .width(Length::Fill)
            .padding(Padding::from([11, 14]))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if muted {
                    danger
                } else if matches!(status, button::Status::Hovered) {
                    Color { a: 0.9, ..high_bg }
                } else {
                    pill_bg
                })),
                text_color: if muted { Color::WHITE } else { text_primary },
                // M3 Expressive shape morph: full-round at rest, squarer (14px) when toggled muted
                border: iced::border::rounded(if muted { 14.0 } else { 999.0 }),
                ..Default::default()
            })
            .on_press(Message::ToggleMute(ch_id));

            let vol_row = column![
                container(pct_label)
                    .width(Length::Fill)
                    .align_x(Horizontal::Center),
                mute_btn,
            ]
            .spacing(8)
            .width(Length::Fill);

            // Open Assigned apps section — NO enclosing box, NO divider line!
            let apps_label = text("Assigned apps")
                .size(11.5)
                .wrapping(text::Wrapping::None)
                .color(text_muted);
            let apps_hint: Element<'_, Message> = if ch_id == ChannelId::Master {
                text("Master output bus").size(12).color(text_muted).into()
            } else if ch_id == ChannelId::Mic {
                text("Capture input").size(12).color(text_muted).into()
            } else {
                let matching: Vec<_> = self.sessions.iter().take(2).collect();
                if matching.is_empty() {
                    text("No active apps").size(12).color(text_muted).into()
                } else {
                    let mut col = Column::new().spacing(4);
                    for sess in matching {
                        let name = clean_display_name(&sess.display_name);
                        col = col.push(text(name).size(12).color(text_primary));
                    }
                    col.into()
                }
            };

            let card = container(
                column![
                    title_btn,
                    picker,
                    container(fader_meter_row)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .padding(Padding::from([12, 0])),
                    vol_row,
                    Space::with_height(6),
                    apps_label,
                    container(apps_hint).height(44),
                ]
                .spacing(12)
                .height(Length::Fill),
            )
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .padding(16)
            .style(move |_| container::Style {
                background: Some(Background::Color(card_bg)),
                border: iced::border::rounded(card_radius),
                ..Default::default()
            });

            cols = cols.push(card);
        }

        column![header, Space::with_height(20), cols]
            .padding(24)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_channel(&self, id: ChannelId) -> Element<'_, Message> {
        let t = &self.tokens;
        let text_primary = ic(t.text_primary);
        let text_muted = ic(t.text_muted);
        let card_bg = ic(t.bg_card);
        let pill_bg = ic(t.bg_subtle);
        let accent = ic(t.accent);
        let card_radius = t.radius_card as f32;

        let eq = self.eq_state(id);
        let sel_idx = self
            .selected_eq_node
            .get(&id)
            .copied()
            .unwrap_or(0)
            .min(eq.nodes.len().saturating_sub(1));
        let sel_node = &eq.nodes[sel_idx];

        let eq_canvas = Canvas::new(EqCurveProgram {
            eq: eq.clone(),
            selected: sel_idx,
            accent,
            text_muted,
            grid_color: Color {
                a: 0.14,
                ..text_primary
            },
            cache: &self.eq_cache,
        })
        .width(Length::Fill)
        .height(230);

        let mut pills = Row::new().spacing(8);
        for (i, node) in eq.nodes.iter().enumerate() {
            let is_sel = i == sel_idx;
            let lbl = format!("{} · {}", i + 1, filter_short_label(node.kind));
            pills = pills.push(
                button(
                    text(lbl)
                        .size(12)
                        .color(if is_sel { Color::BLACK } else { text_primary }),
                )
                .width(Length::FillPortion(1))
                .padding(Padding::from([8, 6]))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(if is_sel { accent } else { pill_bg })),
                    border: iced::border::rounded(999.0),
                    ..Default::default()
                })
                .on_press(Message::SelectEqNode(id, i)),
            );
        }

        let inspector = row![
            column![
                text(format!("Node {} · {:.0} Hz", sel_idx + 1, sel_node.freq_hz))
                    .size(13)
                    .color(accent),
                toggler(sel_node.enabled)
                    .label("Enabled")
                    .on_toggle(move |on| Message::ToggleEqNodeEnabled(id, sel_idx, on)),
            ]
            .spacing(8)
            .width(Length::FillPortion(1)),
            column![
                text(format!("Frequency · {:.0} Hz", sel_node.freq_hz))
                    .size(12)
                    .color(text_muted),
                slider(
                    20.0_f64.ln()..=20_000.0_f64.ln(),
                    sel_node.freq_hz.ln(),
                    move |v| Message::SetEqNodeFreq(id, sel_idx, v.exp()),
                )
                .step(0.01),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
            column![
                text(format!("Gain · {:+.1} dB", sel_node.gain_db))
                    .size(12)
                    .color(text_muted),
                slider(-12.0..=12.0, sel_node.gain_db, move |v| {
                    Message::SetEqNodeGain(id, sel_idx, v)
                })
                .step(0.5),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
            column![
                text(format!("Q · {:.2}", sel_node.q))
                    .size(12)
                    .color(text_muted),
                slider(0.1_f64.ln()..=18.0_f64.ln(), sel_node.q.ln(), move |v| {
                    Message::SetEqNodeQ(id, sel_idx, v.exp())
                })
                .step(0.02),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
            column![
                text(format!("Preamp · {:+.1} dB", eq.preamp_db))
                    .size(12)
                    .color(text_muted),
                slider(-12.0..=12.0, eq.preamp_db, move |v| {
                    Message::SetEqPreamp(id, v)
                })
                .step(0.5),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
        ]
        .spacing(16)
        .align_y(Vertical::Center);

        let eq_card = container(
            column![
                row![
                    text("Parametric EQ").size(18).color(text_primary),
                    Space::with_width(Length::Fill),
                    toggler(eq.enabled)
                        .label(if eq.enabled { "On" } else { "Off" })
                        .on_toggle(move |on| Message::ToggleEqEnabled(id, on)),
                    button(text("Reset").size(12.5).color(text_primary))
                        .padding(Padding::from([8, 16]))
                        .style(move |_, _| button::Style {
                            background: Some(Background::Color(pill_bg)),
                            border: iced::border::rounded(999.0),
                            ..Default::default()
                        })
                        .on_press(Message::ResetEq(id)),
                ]
                .spacing(12)
                .align_y(Vertical::Center),
                eq_canvas,
                pills,
                inspector,
            ]
            .spacing(18),
        )
        .width(Length::Fill)
        .padding(22)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: iced::border::rounded(card_radius),
            ..Default::default()
        });

        column![
            text(channel_label(id))
                .size(t.font_size_title as f32)
                .color(text_primary),
            Space::with_height(18),
            eq_card,
        ]
        .padding(24)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_settings(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let text_primary = ic(t.text_primary);
        let text_muted = ic(t.text_muted);
        let card_bg = ic(t.bg_card);
        let pill_bg = ic(t.bg_subtle);
        let accent = ic(t.accent);
        let danger = ic(t.danger);
        let card_radius = t.radius_card as f32;

        let theme_pill = |label: &'static str, id: &'static str| -> Element<'_, Message> {
            let active = self.config.theme_id == id;
            button(
                text(label)
                    .size(13)
                    .color(if active { Color::BLACK } else { text_primary }),
            )
            .padding(Padding::from([10, 20]))
            .style(move |_, _| button::Style {
                background: Some(Background::Color(if active { accent } else { pill_bg })),
                border: iced::border::rounded(999.0),
                ..Default::default()
            })
            .on_press(Message::SelectTheme(id.to_string()))
            .into()
        };

        let custom_list = {
            let names = theme::list_custom_themes();
            let mut r = Row::new().spacing(8);
            if names.is_empty() {
                r = r.push(
                    text("No saved custom .css themes yet")
                        .size(12.5)
                        .color(text_muted),
                );
            } else {
                for name in names {
                    let active = self.config.theme_id == name;
                    let apply_name = name.clone();
                    let del_name = name.clone();
                    r = r.push(
                        row![
                            button(text(format!("{name}.css")).size(12.5).color(if active {
                                Color::BLACK
                            } else {
                                text_primary
                            }))
                            .padding(Padding::from([7, 14]))
                            .style(move |_, _| button::Style {
                                background: Some(Background::Color(if active {
                                    accent
                                } else {
                                    pill_bg
                                })),
                                border: iced::border::rounded(999.0),
                                ..Default::default()
                            })
                            .on_press(Message::SelectTheme(apply_name)),
                            button(text("Delete").size(12).color(danger))
                                .padding(Padding::from([7, 10]))
                                .style(move |_, _| button::Style {
                                    background: Some(Background::Color(pill_bg)),
                                    border: iced::border::rounded(999.0),
                                    ..Default::default()
                                })
                                .on_press(Message::DeleteCssTheme(del_name)),
                        ]
                        .spacing(4),
                    );
                }
            }
            r
        };

        let errors_block: Element<'_, Message> = if self.theme_errors.is_empty() {
            Space::with_height(0).into()
        } else {
            let msg = self
                .theme_errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            container(text(msg).size(12).color(danger))
                .width(Length::Fill)
                .padding(12)
                .style(move |_| container::Style {
                    background: Some(Background::Color(Color { a: 0.16, ..danger })),
                    border: iced::border::rounded(14.0),
                    ..Default::default()
                })
                .into()
        };

        let status_block: Element<'_, Message> = match &self.theme_status {
            Some(s) => text(s.clone())
                .size(12.5)
                .color(if self.theme_errors.is_empty() {
                    accent
                } else {
                    danger
                })
                .into(),
            None => Space::with_height(0).into(),
        };

        let editor_card = container(
            column![
                row![
                    text("Themes & CSS Tokens").size(18).color(text_primary),
                    Space::with_width(Length::Fill),
                    toggler(self.config.dark_mode)
                        .label(if self.config.dark_mode {
                            "Dark"
                        } else {
                            "Light"
                        })
                        .on_toggle(Message::ToggleDarkMode),
                ]
                .align_y(Vertical::Center),
                row![
                    theme_pill("Material 3 Expressive", "material3-expressive"),
                    theme_pill("Fluent (fallback)", "fluent"),
                    Space::with_width(Length::Fill),
                    button(text("Open themes folder").size(12.5).color(text_primary))
                        .padding(Padding::from([9, 16]))
                        .style(move |_, _| button::Style {
                            background: Some(Background::Color(pill_bg)),
                            border: iced::border::rounded(999.0),
                            ..Default::default()
                        })
                        .on_press(Message::OpenThemesFolder),
                ]
                .spacing(10)
                .align_y(Vertical::Center),
                custom_list,
                row![
                    text_input("theme-name", &self.theme_name_input)
                        .on_input(Message::SetThemeName)
                        .padding(10)
                        .width(220),
                    button(text("Preview").size(12.5).color(text_primary))
                        .padding(Padding::from([9, 16]))
                        .style(move |_, _| button::Style {
                            background: Some(Background::Color(pill_bg)),
                            border: iced::border::rounded(999.0),
                            ..Default::default()
                        })
                        .on_press(Message::PreviewCss),
                    button(text("Save theme").size(12.5).color(Color::BLACK))
                        .padding(Padding::from([9, 18]))
                        .style(move |_, _| button::Style {
                            background: Some(Background::Color(accent)),
                            border: iced::border::rounded(999.0),
                            ..Default::default()
                        })
                        .on_press(Message::SaveCssTheme),
                    button(text("Reset to M3").size(12.5).color(text_primary))
                        .padding(Padding::from([9, 16]))
                        .style(move |_, _| button::Style {
                            background: Some(Background::Color(pill_bg)),
                            border: iced::border::rounded(999.0),
                            ..Default::default()
                        })
                        .on_press(Message::ResetCssToM3),
                ]
                .spacing(10)
                .align_y(Vertical::Center),
                text("CSS-subset editor (:root --rmx-* tokens + .rmx-card, .rmx-control, .rmx-slider, .rmx-meter)")
                    .size(12)
                    .color(text_muted),
                text_editor(&self.css_editor)
                    .on_action(Message::CssEditorAction)
                    .height(290),
                status_block,
                errors_block,
            ]
            .spacing(14),
        )
        .width(Length::Fill)
        .padding(22)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: iced::border::rounded(card_radius),
            ..Default::default()
        });

        scrollable(
            column![
                text("Settings")
                    .size(t.font_size_title as f32)
                    .color(text_primary),
                Space::with_height(18),
                editor_card,
            ]
            .padding(24)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

#[derive(Clone, Copy, Debug)]
enum NavGlyph {
    Mixer,
    Game,
    Chat,
    Media,
    Aux,
    Mic,
    Settings,
}

struct NavIconProgram {
    glyph: NavGlyph,
    color: Color,
}

impl canvas::Program<Message> for NavIconProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let st = Stroke::default().with_color(self.color).with_width(1.7);
        match self.glyph {
            NavGlyph::Mixer => {
                for (x, hy) in [(4.0_f32, 6.0_f32), (9.0, 12.0), (14.0, 8.0)] {
                    frame.stroke(&Path::line(Point::new(x, 2.5), Point::new(x, 15.5)), st);
                    frame.fill(&Path::circle(Point::new(x, hy), 2.1), self.color);
                }
            }
            NavGlyph::Game => {
                let body =
                    Path::rounded_rectangle(Point::new(2.0, 5.0), Size::new(14.0, 9.0), 4.0.into());
                frame.stroke(&body, st);
                frame.stroke(&Path::line(Point::new(5.5, 9.5), Point::new(8.5, 9.5)), st);
                frame.stroke(&Path::line(Point::new(7.0, 8.0), Point::new(7.0, 11.0)), st);
                frame.fill(&Path::circle(Point::new(12.5, 9.0), 1.3), self.color);
            }
            NavGlyph::Chat => {
                let bubble = Path::rounded_rectangle(
                    Point::new(2.5, 3.0),
                    Size::new(13.0, 10.0),
                    3.5.into(),
                );
                frame.stroke(&bubble, st);
                frame.stroke(
                    &Path::line(Point::new(5.5, 13.0), Point::new(4.5, 16.0)),
                    st,
                );
            }
            NavGlyph::Media => {
                let tri = Path::new(|b| {
                    b.move_to(Point::new(5.5, 3.5));
                    b.line_to(Point::new(14.5, 9.0));
                    b.line_to(Point::new(5.5, 14.5));
                    b.close();
                });
                frame.stroke(&tri, st);
            }
            NavGlyph::Aux => {
                frame.stroke(&Path::circle(Point::new(9.0, 9.0), 6.0), st);
                frame.fill(&Path::circle(Point::new(9.0, 9.0), 2.2), self.color);
            }
            NavGlyph::Mic => {
                let cap =
                    Path::rounded_rectangle(Point::new(6.2, 2.0), Size::new(5.6, 9.0), 2.8.into());
                frame.stroke(&cap, st);
                frame.stroke(
                    &Path::line(Point::new(9.0, 13.5), Point::new(9.0, 16.0)),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(6.0, 16.0), Point::new(12.0, 16.0)),
                    st,
                );
            }
            NavGlyph::Settings => {
                frame.stroke(&Path::circle(Point::new(9.0, 9.0), 4.6), st);
                frame.stroke(&Path::circle(Point::new(9.0, 9.0), 1.8), st);
                for (dx, dy) in [(0.0_f32, -7.0_f32), (0.0, 7.0), (-7.0, 0.0), (7.0, 0.0)] {
                    frame.fill(
                        &Path::circle(Point::new(9.0 + dx, 9.0 + dy), 1.3),
                        self.color,
                    );
                }
            }
        }
        vec![frame.into_geometry()]
    }
}

struct FaderProgram<'a> {
    id: ChannelId,
    volume: f32,
    muted: bool,
    accent: Color,
    track_bg: Color,
    surface_bg: Color,
    text_muted: Color,
    rail_w: f32,
    cache: &'a canvas::Cache,
}

impl canvas::Program<Message> for FaderProgram<'_> {
    type State = bool; // dragging

    fn update(
        &self,
        dragging: &mut Self::State,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        let h = bounds.height.max(1.0);
        let pad = 16.0;
        let usable = (h - pad * 2.0).max(1.0);
        let y_to_vol = |y: f32| -> f32 {
            let norm = (1.0 - (y - pad) / usable).clamp(0.0, 1.0);
            norm * 1.5
        };

        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    *dragging = true;
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::SetVolume(self.id, y_to_vol(pos.y))),
                    );
                }
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) if *dragging => {
                if let Some(pos) = cursor.position_from(bounds.position()) {
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::SetVolume(self.id, y_to_vol(pos.y))),
                    );
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if *dragging =>
            {
                *dragging = false;
                return (canvas::event::Status::Captured, None);
            }
            _ => {}
        }
        (canvas::event::Status::Ignored, None)
    }

    fn draw(
        &self,
        dragging: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let geo = self
            .cache
            .draw(renderer, bounds.size(), |frame: &mut Frame| {
                let w = bounds.width;
                let h = bounds.height.max(1.0);
                // Authentic Material 3 Expressive vertical slider:
                // 16px thick rounded tracks + 6px gap + horizontal capsule bar handle + stop dot
                let rail_w = self.rail_w.clamp(12.0, 18.0);
                let pad = 16.0;
                let usable = (h - pad * 2.0).max(1.0);
                let cx = w * 0.5;
                let norm = (self.volume / 1.5).clamp(0.0, 1.0);
                let handle_y = pad + (1.0 - norm) * usable;
                let gap = 7.0;
                let active_color = if self.muted {
                    self.text_muted
                } else {
                    self.accent
                };

                // Inactive track (top segment above handle gap)
                let top_h = (handle_y - gap - pad).max(0.0);
                if top_h > 4.0 {
                    let top_track = Path::rounded_rectangle(
                        Point::new(cx - rail_w * 0.5, pad),
                        Size::new(rail_w, top_h),
                        iced::border::Radius {
                            top_left: rail_w * 0.5,
                            top_right: rail_w * 0.5,
                            bottom_right: 4.0,
                            bottom_left: 4.0,
                        },
                    );
                    frame.fill(&top_track, self.track_bg);
                    // Signature M3 Expressive stop indicator dot at max end
                    frame.fill(
                        &Path::circle(Point::new(cx, pad + rail_w * 0.5), 2.1),
                        Color {
                            a: 0.72,
                            ..active_color
                        },
                    );
                }

                // Active track (bottom segment below handle gap)
                let bot_y = handle_y + gap;
                let bot_h = (pad + usable - bot_y).max(0.0);
                if bot_h > 4.0 {
                    let bot_track = Path::rounded_rectangle(
                        Point::new(cx - rail_w * 0.5, bot_y),
                        Size::new(rail_w, bot_h),
                        iced::border::Radius {
                            top_left: 4.0,
                            top_right: 4.0,
                            bottom_right: rail_w * 0.5,
                            bottom_left: rail_w * 0.5,
                        },
                    );
                    frame.fill(&bot_track, active_color);
                }

                // 100% subtle unity notch beside the track
                let tick_y = pad + (1.0 - 1.0 / 1.5) * usable;
                let tick = Path::line(
                    Point::new(cx - rail_w * 0.5 - 6.0, tick_y),
                    Point::new(cx - rail_w * 0.5 - 2.0, tick_y),
                );
                frame.stroke(
                    &tick,
                    Stroke::default()
                        .with_color(Color {
                            a: 0.45,
                            ..self.text_muted
                        })
                        .with_width(1.5),
                );

                // Signature M3 Expressive horizontal capsule handle (morphs wider while dragging)
                let handle_w = if *dragging { 38.0 } else { 34.0 };
                let handle_h = if *dragging { 6.0 } else { 5.0 };
                let handle = Path::rounded_rectangle(
                    Point::new(cx - handle_w * 0.5, handle_y - handle_h * 0.5),
                    Size::new(handle_w, handle_h),
                    (handle_h * 0.5).into(),
                );
                frame.fill(&handle, active_color);
                let _ = self.surface_bg;
            });
        vec![geo]
    }
}

struct MeterProgram<'a> {
    peak: f32,
    hold: f32,
    muted: bool,
    active: Color,
    tertiary: Color,
    clip: Color,
    inactive: Color,
    hold_color: Color,
    width: f32,
    cache: &'a canvas::Cache,
}

impl canvas::Program<Message> for MeterProgram<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let geo = self
            .cache
            .draw(renderer, bounds.size(), |frame: &mut Frame| {
                let h = bounds.height.max(1.0);
                let w = self.width.clamp(6.0, 20.0);
                let pad = 12.0;
                let usable = (h - pad * 2.0).max(1.0);

                // Expressive rounded tonal bar track (NO dots)
                let track = Path::rounded_rectangle(
                    Point::new(0.0, pad),
                    Size::new(w, usable),
                    (w * 0.5).into(),
                );
                frame.fill(&track, self.inactive);

                if !self.muted && self.peak > 0.01 {
                    let fill_h = (self.peak.clamp(0.0, 1.0) * usable)
                        .max(w * 0.75)
                        .min(usable);
                    let fill_color = if self.peak > 0.88 {
                        self.clip
                    } else if self.peak > 0.65 {
                        self.tertiary
                    } else {
                        self.active
                    };
                    let bar = Path::rounded_rectangle(
                        Point::new(0.0, pad + usable - fill_h),
                        Size::new(w, fill_h),
                        (w * 0.5).into(),
                    );
                    frame.fill(&bar, fill_color);
                }

                if !self.muted && self.hold > 0.03 {
                    let hy = pad + (1.0 - self.hold.clamp(0.0, 1.0)) * usable;
                    let hold_bar = Path::rounded_rectangle(
                        Point::new(0.0, hy.clamp(pad, pad + usable - 3.0)),
                        Size::new(w, 3.0),
                        1.5.into(),
                    );
                    frame.fill(&hold_bar, self.hold_color);
                }
            });
        vec![geo]
    }
}

struct EqCurveProgram<'a> {
    eq: ChannelEqState,
    selected: usize,
    accent: Color,
    text_muted: Color,
    grid_color: Color,
    cache: &'a canvas::Cache,
}

impl canvas::Program<Message> for EqCurveProgram<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let geo = self
            .cache
            .draw(renderer, bounds.size(), |frame: &mut Frame| {
                let w = bounds.width.max(1.0);
                let h = bounds.height.max(1.0);
                let pad_x = 18.0_f32;
                let pad_y = 18.0_f32;
                let plot_w = (w - pad_x * 2.0).max(1.0);
                let plot_h = (h - pad_y * 2.0).max(1.0);

                for frac in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
                    let y = pad_y + frac * plot_h;
                    let p = Path::line(Point::new(pad_x, y), Point::new(w - pad_x, y));
                    frame.stroke(
                        &p,
                        Stroke::default()
                            .with_color(self.grid_color)
                            .with_width(if (frac - 0.5).abs() < 0.01 { 1.5 } else { 1.0 }),
                    );
                }

                let min_log = 20.0_f64.ln();
                let max_log = 20_000.0_f64.ln();
                let freq_to_x = |f: f64| -> f32 {
                    let t = ((f.clamp(20.0, 20_000.0).ln() - min_log) / (max_log - min_log)) as f32;
                    pad_x + t * plot_w
                };
                let db_to_y = |db: f64| -> f32 {
                    let norm = (db / 12.0).clamp(-1.0, 1.0) as f32;
                    pad_y + (1.0 - norm) * 0.5 * plot_h
                };

                let axis = log_frequency_axis(128);
                let mut core_eq = ParametricEq::flat();
                core_eq.enabled = self.eq.enabled;
                let preamp_db = if self.eq.enabled {
                    self.eq.preamp_db
                } else {
                    0.0
                };
                core_eq.bands = self
                    .eq
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        let mut b = EqBand::new(
                            (i + 1) as u8,
                            n.kind,
                            n.freq_hz as f32,
                            n.gain_db as f32,
                            n.q as f32,
                        );
                        b.enabled = n.enabled;
                        b
                    })
                    .collect();
                let curve = ParametricEqProcessor::new(48_000, 2).map_or_else(
                    |_| vec![0.0; axis.len()],
                    |mut p| {
                        p.update_params(&core_eq);
                        p.response_curve_db(&axis)
                    },
                );

                let stroke_col = if self.eq.enabled {
                    self.accent
                } else {
                    self.text_muted
                };
                let line = Path::new(|b| {
                    for (i, (&f, &db)) in axis.iter().zip(curve.iter()).enumerate() {
                        let pt =
                            Point::new(freq_to_x(f64::from(f)), db_to_y(f64::from(db) + preamp_db));
                        if i == 0 {
                            b.move_to(pt);
                        } else {
                            b.line_to(pt);
                        }
                    }
                });
                frame.stroke(
                    &line,
                    Stroke::default().with_color(stroke_col).with_width(3.0),
                );

                for (i, n) in self.eq.nodes.iter().enumerate() {
                    let pt = Point::new(freq_to_x(n.freq_hz), db_to_y(n.gain_db));
                    let r = if i == self.selected { 9.0 } else { 6.5 };
                    let c = Path::circle(pt, r);
                    if self.eq.enabled && n.enabled {
                        frame.fill(&c, self.accent);
                    } else {
                        frame.stroke(
                            &c,
                            Stroke::default()
                                .with_color(self.text_muted)
                                .with_width(2.0),
                        );
                    }
                    if i == self.selected {
                        let halo = Path::circle(pt, 14.0);
                        frame.stroke(
                            &halo,
                            Stroke::default()
                                .with_color(Color {
                                    a: 0.45,
                                    ..self.accent
                                })
                                .with_width(2.0),
                        );
                    }
                }
            });
        vec![geo]
    }
}

fn main() -> iced::Result {
    iced::application(
        "RustMix — Material 3 Expressive",
        RustMixM3::update,
        RustMixM3::view,
    )
    .theme(RustMixM3::theme)
    .subscription(RustMixM3::subscription)
    .window_size(Size::new(1440.0, 800.0))
    .window(iced::window::Settings {
        min_size: Some(Size::new(1080.0, 640.0)),
        ..Default::default()
    })
    .run()
}
