//! Pure Rust **Material 3 Expressive** frontend for RustMix powered by **Iced** (zero WinUI).
//!
//! Design language:
//! - Warm orange-seeded (`#ff7a1a`) tonal surfaces — **no wireframe borders** and minimal boxes.
//! - Pill controls, `28px` rounded tonal channel columns, thick `12px` rounded vertical faders
//!   with tactile `24px` thumbs, and expressive `12px` rounded tonal level meters (red only at
//!   clip/mute — zero dot-matrix / Nothing dots, zero decorative left vertical bars).
//! - Built-in CSS-subset theme engine shared with `rustmix-winui/src/theme.rs`.

#![cfg_attr(windows, windows_subsystem = "windows")]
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

mod app_icons;
mod i18n;
mod mic_reactor;
mod motion;
mod output_meter;
mod system;
#[allow(dead_code, clippy::many_single_char_names, clippy::doc_markdown)]
#[path = "../../rustmix-winui/src/theme.rs"]
mod theme;
mod views;
#[allow(dead_code, clippy::while_float, clippy::chunks_exact_to_as_chunks)]
#[path = "../../rustmix/src/virtual_bridge.rs"]
mod virtual_bridge;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use i18n::AppLanguage;
use iced::alignment::{Horizontal, Vertical};
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke};
use iced::widget::{
    Column, Row, Space, button, column, container, image, mouse_area, row, scrollable, stack, text,
    text_editor,
};
use iced::{
    Background, Color, Element, Event, Length, Padding, Point, Rectangle, Size, Subscription, Task,
    Theme, event, keyboard, time,
};
use mic_reactor::{MicReactorHandle, MicReactorSnapshot};
use motion::{Spring, lerp, lerp_color};
use output_meter::OutputMeterHandle;
use rustmix_audio::{
    AudioBackend, AudioDevice, AudioSession, WasapiThread, clean_display_name, is_system_session,
};
use rustmix_core::{ChannelEffects, ChannelId, EqBand, FilterKind, ParametricEq, SpatialMode};
use rustmix_dsp::{MicDspConfig, MicPreset, ParametricEqProcessor, log_frequency_axis};
use rustmix_virtual::{BridgeControlsState, VirtualAudioHost};
use serde::{Deserialize, Serialize};
use virtual_bridge::{DspHookControls, start_virtual_host_deferred_with_controls};

const APP_CHANNELS: [ChannelId; 6] = [
    ChannelId::Master,
    ChannelId::Game,
    ChannelId::Chat,
    ChannelId::Media,
    ChannelId::Aux,
    ChannelId::Mic,
];

const CONFIGURE_DEVICES_LABEL: &str = "Configure devices…";

fn is_rustmix_virtual_device(name: &str) -> bool {
    name.to_ascii_lowercase().contains("rustmix")
}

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

fn compact_trigger_name(raw: &str) -> String {
    let short = compact_device_name(raw);
    let word = short.split_whitespace().next().unwrap_or(short.as_str());
    let chars: Vec<char> = word.chars().collect();
    if chars.len() > 8 {
        let mut s: String = chars[..7].iter().collect();
        s.push('…');
        s
    } else {
        word.to_string()
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum SettingsCategory {
    #[default]
    Home,
    Appearance,
    Audio,
    System,
    About,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum UpdateChannel {
    Stable,
    #[default]
    Beta,
    Development,
}

impl UpdateChannel {
    const ALL: [Self; 3] = [Self::Stable, Self::Beta, Self::Development];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Mixer,
    Channel(ChannelId),
    Settings,
}

const fn nav_slot_index(page: Page) -> usize {
    match page {
        Page::Mixer => 0,
        Page::Channel(ChannelId::Game) => 1,
        Page::Channel(ChannelId::Chat) => 2,
        Page::Channel(ChannelId::Media) => 3,
        Page::Channel(ChannelId::Aux) => 4,
        Page::Channel(ChannelId::Mic) => 5,
        Page::Settings | Page::Channel(ChannelId::Master) => 6,
    }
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
    #[serde(default)]
    channel_effects: HashMap<ChannelId, ChannelEffects>,
    #[serde(default)]
    mic_dsp: MicDspConfig,
    #[serde(default)]
    launch_at_startup: bool,
    #[serde(default = "default_true")]
    minimize_to_tray: bool,
    #[serde(default)]
    update_channel: UpdateChannel,
    #[serde(default)]
    language: AppLanguage,
    #[serde(default)]
    playback_priority: Vec<String>,
    #[serde(default)]
    capture_priority: Vec<String>,
    #[serde(default)]
    excluded_playback_devices: Vec<String>,
    #[serde(default)]
    excluded_capture_devices: Vec<String>,
    #[serde(default)]
    channel_device_priority: HashMap<ChannelId, Vec<String>>,
    #[serde(default)]
    channel_excluded_devices: HashMap<ChannelId, Vec<String>>,
    #[serde(default)]
    app_assignments: HashMap<String, ChannelId>,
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
            channel_effects: HashMap::new(),
            mic_dsp: MicDspConfig::default(),
            launch_at_startup: false,
            minimize_to_tray: true,
            update_channel: UpdateChannel::Beta,
            language: AppLanguage::System,
            playback_priority: Vec::new(),
            capture_priority: Vec::new(),
            excluded_playback_devices: Vec::new(),
            excluded_capture_devices: Vec::new(),
            channel_device_priority: HashMap::new(),
            channel_excluded_devices: HashMap::new(),
            app_assignments: HashMap::new(),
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
struct AppDragState {
    app_key: String,
    display_name: String,
    source_ch: ChannelId,
    icon: Option<image::Handle>,
    cursor: Point,
    grab_offset: Point,
    ghost_w: f32,
    ghost_h: f32,
    hovered_ch: Option<ChannelId>,
}

fn estimate_drag_ghost_width(display_name: &str, has_icon: bool) -> f32 {
    let icon_w = if has_icon { 18.0 + 8.0 } else { 0.0 };
    let text_w = display_name.chars().count() as f32 * 7.6 + 8.0;
    (28.0 + icon_w + text_w).clamp(88.0, 220.0)
}

fn app_key_for_session(sess: &AudioSession) -> String {
    if !sess.app_path.trim().is_empty() {
        sess.app_path.trim().to_ascii_lowercase()
    } else {
        sess.display_name.trim().to_ascii_lowercase()
    }
}

#[derive(Clone, Debug)]
enum Message {
    Noop,
    Navigate(Page),
    RefreshAudio,
    Tick,
    SetVolume(ChannelId, f32),
    ToggleMute(ChannelId),
    SelectDevice(ChannelId, String),
    ToggleDeviceMenu(ChannelId),
    CloseDeviceMenu,
    // Assigned apps drag-and-drop between channels
    StartAppDrag(String, String, ChannelId),
    DragEvent(Event),
    PointerMoved(Point),
    WindowResized(Size),
    // Custom M3 titlebar window actions
    DragWindow,
    MinimizeWindow,
    ToggleMaximizeWindow,
    CloseWindow,
    // EQ
    SelectEqNode(ChannelId, usize),
    ToggleEqEnabled(ChannelId, bool),
    ToggleEqNodeEnabled(ChannelId, usize, bool),
    SetEqNodeFreq(ChannelId, usize, f64),
    SetEqNodeGain(ChannelId, usize, f64),
    SetEqNodeQ(ChannelId, usize, f64),
    SetEqNodePos(ChannelId, usize, f64, f64),
    SetEqPreamp(ChannelId, f64),
    SetEqNodeKind(ChannelId, usize, FilterKind),
    AddEqNode(ChannelId),
    DeleteEqNode(ChannelId, usize),
    ResetEq(ChannelId),
    // Spatial Audio & Effects (playback channels)
    ToggleSpatialEnabled(ChannelId, bool),
    SetSpatialMode(ChannelId, SpatialMode),
    SetSpatialTuning(ChannelId, f32),
    SetSpatialDistance(ChannelId, f32),
    ToggleVolumeBoost(ChannelId, bool),
    SetVolumeBoostDb(ChannelId, f32),
    ToggleSmartVolume(ChannelId, bool),
    SetSmartVolumeAmount(ChannelId, f32),
    SetSmartVolumeTarget(ChannelId, f32),
    // Mic Voice & Noise Control (NO equalizer on Mic)
    ApplyMicPreset(String),
    SetMicInputGain(f32),
    ToggleMicNoiseCancel(bool),
    SetMicNoiseCancelIntensity(f32),
    ToggleMicBgReduction(bool),
    SetMicBgReductionAmount(f32),
    ToggleMicImpactReduction(bool),
    SetMicImpactReductionAmount(f32),
    SetMicImpactSensitivity(f32),
    ToggleMicGate(bool),
    ToggleMicGateAuto(bool),
    SetMicGateThreshold(f32),
    SetMicGateRange(f32),
    ToggleMicCompressor(bool),
    SetMicCompThreshold(f32),
    SetMicCompRatio(f32),
    SetMicCompMakeup(f32),
    // Progressive disclosure toggles
    ToggleEqAdvanced,
    ToggleFxAdvanced,
    ToggleMicAdvanced,
    // Settings categories & system
    OpenSettingsCategory(SettingsCategory),
    ToggleLaunchAtStartup(bool),
    ToggleMinimizeToTray(bool),
    SetUpdateChannel(UpdateChannel),
    SetLanguage(AppLanguage),
    SetAccent([u8; 3]),
    SetRustMixDefaults,
    DismissToast,
    CheckForUpdates,
    ToggleWhatsNew,
    // Device Manager (per-channel priority + exclusions)
    SelectDeviceManagerChannel(ChannelId),
    MoveDevicePriority(ChannelId, String, i32),
    ToggleDeviceExcluded(ChannelId, String),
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

#[allow(clippy::struct_excessive_bools)]
struct RustMixM3 {
    config: M3Config,
    tokens: theme::ThemeTokens,
    theme_errors: Vec<theme::ThemeParseError>,
    theme_status: Option<String>,
    theme_name_input: String,
    css_editor: text_editor::Content,
    page: Page,
    settings_category: SettingsCategory,
    device_manager_channel: ChannelId,
    nav_pill_slot: Spring,
    mute_morph: [Spring; 6],
    mute_color: [Spring; 6],
    show_eq_advanced: bool,
    show_fx_advanced: bool,
    show_mic_advanced: bool,
    show_whats_new: bool,
    eq_adv_anim: Spring,
    fx_adv_anim: Spring,
    mic_adv_anim: Spring,
    whats_new_anim: Spring,
    dwm_applied: bool,
    defaults_status: Option<String>,
    update_status: Option<String>,
    toast: Option<(String, Instant)>,
    open_device_menu: Option<ChannelId>,
    dragging_app: Option<AppDragState>,
    app_icon_cache: HashMap<String, Option<image::Handle>>,
    window_size: Size,
    last_cursor: Point,
    mic_reactor: Option<MicReactorHandle>,
    mic_snapshot: MicReactorSnapshot,
    output_meter: OutputMeterHandle,
    virtual_host: Option<VirtualAudioHost>,
    dsp_controls: Option<DspHookControls>,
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
        let mute_morph = std::array::from_fn(|i| {
            let muted = config
                .channel_mutes
                .get(&APP_CHANNELS[i])
                .copied()
                .unwrap_or(false);
            Spring::spatial(if muted { 1.0 } else { 0.0 })
        });
        let mute_color = std::array::from_fn(|i| {
            let muted = config
                .channel_mutes
                .get(&APP_CHANNELS[i])
                .copied()
                .unwrap_or(false);
            Spring::effects(if muted { 1.0 } else { 0.0 })
        });
        let mut app_icon_cache = HashMap::new();
        for sess in &sessions {
            let _ = app_icons::extract_exe_icon(&mut app_icon_cache, &sess.app_path);
        }

        // Start the real virtual audio bridge (RustMix - Game/Chat/Media/Aux/Mic -> physical)
        // with persisted gains/mutes/EQ/effects applied BEFORE the first sample mixes.
        let pref_out = config
            .selected_devices
            .get(&ChannelId::Master)
            .or_else(|| config.selected_devices.get(&ChannelId::Game))
            .map(String::as_str);
        let pref_mic = config
            .selected_devices
            .get(&ChannelId::Mic)
            .map(String::as_str);
        let bridge_ch_order = [
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
            ChannelId::Mic,
        ];
        let initial_controls = BridgeControlsState {
            channel_gains: std::array::from_fn(|i| {
                config
                    .channel_volumes
                    .get(&bridge_ch_order[i])
                    .copied()
                    .unwrap_or(1.0)
                    .clamp(0.0, 2.0)
            }),
            channel_mutes: std::array::from_fn(|i| {
                config
                    .channel_mutes
                    .get(&bridge_ch_order[i])
                    .copied()
                    .unwrap_or(false)
            }),
            master_gain: config
                .channel_volumes
                .get(&ChannelId::Master)
                .copied()
                .unwrap_or(1.0)
                .clamp(0.0, 2.0),
            master_muted: config
                .channel_mutes
                .get(&ChannelId::Master)
                .copied()
                .unwrap_or(false),
            chatmix_balance: 0.0,
            output_device_id: pref_out.map(str::to_string),
            mic_device_id: pref_mic.map(str::to_string),
        };
        let init_mic_dsp = config.mic_dsp.clone();
        let init_mic_muted = initial_controls.channel_mutes[4];
        let init_fx: [ChannelEffects; 4] = std::array::from_fn(|i| {
            config
                .channel_effects
                .get(&bridge_ch_order[i])
                .copied()
                .unwrap_or_default()
        });
        let (virtual_host, dsp_controls) = match start_virtual_host_deferred_with_controls(
            &devices,
            &capture_devices,
            pref_out,
            pref_mic,
            initial_controls,
            move |controls| {
                if let Ok(mut fx) = controls.channel_effects.lock() {
                    *fx = init_fx;
                }
                controls.mark_effects_dirty();
                if let Ok(mut mcfg) = controls.mic_config.lock() {
                    *mcfg = init_mic_dsp;
                    mcfg.muted = init_mic_muted;
                }
                controls.mark_mic_dirty();
            },
        ) {
            Ok((mut host, controls)) => {
                host.attach_all_in_background(|_done, _total, _name| {});
                (Some(host), Some(controls))
            }
            Err(_) => (None, None),
        };

        Self {
            config,
            tokens,
            theme_errors,
            theme_status: None,
            theme_name_input: "my-m3-theme".to_string(),
            css_editor: text_editor::Content::with_text(&initial_css),
            page: Page::Mixer,
            settings_category: SettingsCategory::Home,
            device_manager_channel: ChannelId::Game,
            nav_pill_slot: Spring::spatial(0.0),
            mute_morph,
            mute_color,
            show_eq_advanced: false,
            show_fx_advanced: false,
            show_mic_advanced: false,
            show_whats_new: false,
            eq_adv_anim: Spring::spatial(0.0),
            fx_adv_anim: Spring::spatial(0.0),
            mic_adv_anim: Spring::spatial(0.0),
            whats_new_anim: Spring::spatial(0.0),
            dwm_applied: false,
            defaults_status: None,
            update_status: None,
            toast: None,
            open_device_menu: None,
            dragging_app: None,
            app_icon_cache,
            window_size: Size::new(1080.0, 768.0),
            last_cursor: Point::new(0.0, 0.0),
            mic_reactor: None,
            mic_snapshot: MicReactorSnapshot::default(),
            output_meter: OutputMeterHandle::spawn(),
            virtual_host,
            dsp_controls,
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

    fn ordered_devices_for(&self, ch: ChannelId) -> Vec<&AudioDevice> {
        let is_capture = ch == ChannelId::Mic;
        let source = if is_capture {
            &self.capture_devices
        } else {
            &self.devices
        };
        let priority = self.config.channel_device_priority.get(&ch).map_or_else(
            || {
                if is_capture {
                    &self.config.capture_priority
                } else {
                    &self.config.playback_priority
                }
            },
            Vec::as_slice,
        );
        let mut list: Vec<&AudioDevice> = source
            .iter()
            .filter(|d| !is_rustmix_virtual_device(&d.name))
            .collect();
        list.sort_by_key(|d| {
            priority
                .iter()
                .position(|id| id == &d.id)
                .unwrap_or(usize::MAX)
        });
        list
    }

    fn is_device_excluded_for(&self, ch: ChannelId, id: &str) -> bool {
        let is_capture = ch == ChannelId::Mic;
        let excluded = self.config.channel_excluded_devices.get(&ch).map_or_else(
            || {
                if is_capture {
                    &self.config.excluded_capture_devices
                } else {
                    &self.config.excluded_playback_devices
                }
            },
            Vec::as_slice,
        );
        excluded.iter().any(|x| x == id)
    }

    fn effects_state(&self, id: ChannelId) -> ChannelEffects {
        self.config
            .channel_effects
            .get(&id)
            .copied()
            .unwrap_or_default()
    }

    fn reconcile_backup_devices(&mut self) {
        let lang = self.config.language;
        let mut changed_ch: Vec<ChannelId> = Vec::new();
        for &ch in &APP_CHANNELS {
            let ordered = self.ordered_devices_for(ch);
            let available: Vec<&AudioDevice> = ordered
                .into_iter()
                .filter(|d| !self.is_device_excluded_for(ch, &d.id))
                .collect();
            let Some(best) = available.first() else {
                continue;
            };
            let current_id = self.config.selected_devices.get(&ch).cloned();
            let current_ok = current_id
                .as_deref()
                .is_some_and(|cid| available.iter().any(|d| d.id == cid));
            if !current_ok {
                let best_id = best.id.clone();
                let best_name = compact_device_name(&best.name);
                self.config.selected_devices.insert(ch, best_id);
                self.config.save();
                changed_ch.push(ch);
                let msg = format!(
                    "{} {} {best_name}",
                    channel_label(ch),
                    lang.tr("switched to backup:", "cambió a respaldo:")
                );
                self.toast = Some((msg, Instant::now() + Duration::from_secs(5)));
            }
        }
        for ch in changed_ch {
            self.sync_bridge_device(ch);
        }
    }

    fn sync_bridge_controls(&self) {
        let Some(host) = &self.virtual_host else {
            return;
        };
        let bridge_ch_order = [
            (ChannelId::Game, rustmix_virtual::RustMixChannel::Game),
            (ChannelId::Chat, rustmix_virtual::RustMixChannel::Chat),
            (ChannelId::Media, rustmix_virtual::RustMixChannel::Media),
            (ChannelId::Aux, rustmix_virtual::RustMixChannel::Aux),
            (ChannelId::Mic, rustmix_virtual::RustMixChannel::Mic),
        ];
        let controls = host.controls();
        controls.set_master_gain(self.channel_volume(ChannelId::Master).clamp(0.0, 2.0));
        controls.set_master_mute(self.channel_muted(ChannelId::Master));
        for (cid, rch) in bridge_ch_order {
            controls.set_channel_gain(rch, self.channel_volume(cid).clamp(0.0, 2.0));
            controls.set_channel_mute(rch, self.channel_muted(cid));
        }
    }

    fn sync_bridge_device(&self, ch: ChannelId) {
        let Some(dsp) = &self.dsp_controls else {
            return;
        };
        let Some(saved_id) = self.config.selected_devices.get(&ch) else {
            return;
        };
        if ch == ChannelId::Mic {
            if let Some(dev) = self.capture_devices.iter().find(|d| &d.id == saved_id) {
                dsp.set_physical_mic(dev.id.clone(), dev.name.clone());
                if let Some(host) = &self.virtual_host {
                    host.controls().set_mic_device(Some(dev.id.clone()));
                }
            }
        } else if (ch == ChannelId::Master || ch == ChannelId::Game)
            && let Some(dev) = self.devices.iter().find(|d| &d.id == saved_id)
        {
            dsp.set_physical_output(dev.id.clone(), dev.name.clone());
            if let Some(host) = &self.virtual_host {
                host.controls().set_output_device(Some(dev.id.clone()));
            }
        }
    }

    fn sync_mic_dsp(&self) {
        if let Some(handle) = &self.mic_reactor {
            handle.update_config(self.config.mic_dsp.clone());
        }
        if let Some(dsp) = &self.dsp_controls {
            if let Ok(mut mcfg) = dsp.mic_config.lock() {
                *mcfg = self.config.mic_dsp.clone();
                mcfg.muted = self.channel_muted(ChannelId::Mic);
            }
            dsp.mark_mic_dirty();
        }
        self.config.save();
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
        let springs_active = self.nav_pill_slot.is_active()
            || self.mute_morph.iter().any(Spring::is_active)
            || self.mute_color.iter().any(Spring::is_active)
            || self.eq_adv_anim.is_active()
            || self.fx_adv_anim.is_active()
            || self.mic_adv_anim.is_active()
            || self.whats_new_anim.is_active();
        let mic_active = self.page == Page::Channel(ChannelId::Mic);
        let mixer_active = self.page == Page::Mixer;
        let drag_active = self.dragging_app.is_some();
        let base_tick = if springs_active {
            time::every(Duration::from_millis(16)).map(|_| Message::Tick)
        } else if meters_active || mic_active || mixer_active {
            time::every(Duration::from_millis(33)).map(|_| Message::Tick)
        } else {
            Subscription::none()
        };
        let pointer_sub = if drag_active {
            event::listen().map(Message::DragEvent)
        } else {
            event::listen_with(|ev, _status, _id| match ev {
                Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::PointerMoved(position))
                }
                Event::Window(iced::window::Event::Resized(sz)) => Some(Message::WindowResized(sz)),
                _ => None,
            })
        };
        let refresh_sub = if drag_active {
            Subscription::none()
        } else {
            time::every(Duration::from_millis(1500)).map(|_| Message::RefreshAudio)
        };
        Subscription::batch([base_tick, pointer_sub, refresh_sub])
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Noop => {}
            Message::Navigate(page) => {
                self.page = page;
                self.open_device_menu = None;
                self.nav_pill_slot.set_target(nav_slot_index(page) as f32);
                self.last_meter_tick = Instant::now();
                if page == Page::Settings {
                    self.settings_category = SettingsCategory::Home;
                }
                if page == Page::Channel(ChannelId::Mic) {
                    if self.mic_reactor.is_none() {
                        let dev_id = self.config.selected_devices.get(&ChannelId::Mic).cloned();
                        self.mic_reactor =
                            Some(MicReactorHandle::spawn(dev_id, self.config.mic_dsp.clone()));
                    }
                } else {
                    // Stop background mic capture immediately when leaving the Mic page.
                    self.mic_reactor = None;
                }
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
                        for sess in &self.sessions {
                            let _ = app_icons::extract_exe_icon(
                                &mut self.app_icon_cache,
                                &sess.app_path,
                            );
                        }
                    }
                    self.reconcile_backup_devices();
                }
            }
            Message::Tick => {
                let now = Instant::now();
                let dt = now.duration_since(self.last_meter_tick).as_secs_f32();
                self.last_meter_tick = now;
                self.meter_phase += dt;

                // Apply native Windows 11 DWM rounded corners once the window is visible.
                if !self.dwm_applied {
                    system::apply_native_rounded_corners(self.config.dark_mode);
                    self.dwm_applied = true;
                }

                // Step M3 Expressive spring animations (spatial + effects)
                self.nav_pill_slot.step(dt);
                self.eq_adv_anim.step(dt);
                self.fx_adv_anim.step(dt);
                self.mic_adv_anim.step(dt);
                self.whats_new_anim.step(dt);
                for i in 0..6 {
                    self.mute_morph[i].step(dt);
                    self.mute_color[i].step(dt);
                }

                // Refresh live Mic Audio Reactor telemetry while viewing Mic
                if let Some(handle) = &self.mic_reactor {
                    self.mic_snapshot = handle.snapshot();
                }

                // Read real live per-bus peaks directly from the virtual audio bridge when running.
                let raw_peaks: [f32; 6] = if let Some(host) = &self.virtual_host {
                    let bs = host.bridge_stats();
                    [
                        bs.master_peak,
                        bs.channel_peaks[0],
                        bs.channel_peaks[1],
                        bs.channel_peaks[2],
                        bs.channel_peaks[3],
                        bs.channel_peaks[4],
                    ]
                } else {
                    self.output_meter.read_peaks()
                };

                // Bidirectional sync: external Windows volume changes (keyboard / tray) move Master.
                if let Some((win_vol, win_muted)) = self.output_meter.read_windows_master() {
                    let cur_vol = self.channel_volume(ChannelId::Master);
                    if (cur_vol - win_vol).abs() > 0.006 {
                        self.config
                            .channel_volumes
                            .insert(ChannelId::Master, win_vol);
                        self.fader_cache[0].clear();
                    }
                    let cur_muted = self.channel_muted(ChannelId::Master);
                    if cur_muted != win_muted {
                        self.config
                            .channel_mutes
                            .insert(ChannelId::Master, win_muted);
                        let target = if win_muted { 1.0 } else { 0.0 };
                        self.mute_morph[0].set_target(target);
                        self.mute_color[0].set_target(target);
                        self.fader_cache[0].clear();
                        self.meter_cache[0].clear();
                    }
                }

                let master_muted = self.channel_muted(ChannelId::Master);
                let master_vol = self.channel_volume(ChannelId::Master).min(1.0);

                // Clear expired toast notification automatically.
                if let Some((_, until)) = &self.toast
                    && now >= *until
                {
                    self.toast = None;
                }

                let mut changed = false;
                for i in 0..6 {
                    let ch = APP_CHANNELS[i];
                    let muted = self.channel_muted(ch) || (ch != ChannelId::Mic && master_muted);
                    let vol = self.channel_volume(ch).min(1.0);
                    let master_scale = if ch == ChannelId::Master || ch == ChannelId::Mic {
                        1.0
                    } else {
                        master_vol
                    };
                    let target = if muted {
                        0.0
                    } else {
                        (raw_peaks[i] * vol * master_scale).clamp(0.0, 1.0)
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
                // While muted, slider value cannot be modified.
                if self.channel_muted(id) {
                    return Task::none();
                }
                let max_vol = if id == ChannelId::Master { 1.0 } else { 1.5 };
                let clamped = vol.clamp(0.0, max_vol);
                self.config.channel_volumes.insert(id, clamped);
                if id == ChannelId::Master {
                    self.output_meter.set_windows_master_volume(clamped);
                }
                self.sync_bridge_controls();
                self.fader_cache[channel_index(id)].clear();
                self.config.save();
            }
            Message::ToggleMute(id) => {
                let next = !self.channel_muted(id);
                self.config.channel_mutes.insert(id, next);
                if id == ChannelId::Master {
                    self.output_meter.set_windows_master_muted(next);
                }
                self.sync_bridge_controls();
                let idx = channel_index(id);
                let target = if next { 1.0 } else { 0.0 };
                self.mute_morph[idx].set_target(target);
                self.mute_color[idx].set_target(target);
                self.last_meter_tick = Instant::now();
                self.fader_cache[idx].clear();
                self.meter_cache[idx].clear();
                self.config.save();
            }
            Message::SelectDevice(id, name) => {
                self.open_device_menu = None;
                if name == CONFIGURE_DEVICES_LABEL {
                    self.page = Page::Settings;
                    self.settings_category = SettingsCategory::Audio;
                    self.device_manager_channel = id;
                    self.nav_pill_slot
                        .set_target(nav_slot_index(Page::Settings) as f32);
                    self.last_meter_tick = Instant::now();
                    self.mic_reactor = None;
                    return Task::none();
                }
                let list = self.ordered_devices_for(id);
                if let Some(dev) = list
                    .into_iter()
                    .find(|d| d.name == name || compact_device_name(&d.name) == name)
                {
                    let dev_id = dev.id.clone();
                    self.config.selected_devices.insert(id, dev_id);
                    self.sync_bridge_device(id);
                    self.config.save();
                }
            }
            Message::ToggleDeviceMenu(id) => {
                self.open_device_menu = if self.open_device_menu == Some(id) {
                    None
                } else {
                    Some(id)
                };
            }
            Message::CloseDeviceMenu => {
                self.open_device_menu = None;
            }
            Message::PointerMoved(position) => {
                self.last_cursor = position;
            }
            Message::WindowResized(sz) => {
                self.window_size = sz;
            }
            Message::StartAppDrag(app_key, display_name, source_ch) => {
                let icon = self
                    .sessions
                    .iter()
                    .find(|s| app_key_for_session(s) == app_key)
                    .and_then(|s| {
                        app_icons::extract_exe_icon(&mut self.app_icon_cache, &s.app_path)
                    });
                let ghost_w = estimate_drag_ghost_width(&display_name, icon.is_some());
                let ghost_h = 36.0;
                // Compute grab offset inside the source column chip so the pill never jumps.
                let col_idx = channel_index(source_ch) as f32;
                let content_left = 216.0 + 24.0;
                let content_w = (self.window_size.width - content_left - 24.0).max(1.0);
                let col_w = content_w / 6.0;
                let chip_left = content_left + col_idx * col_w + 16.0;
                let ox = (self.last_cursor.x - chip_left).clamp(10.0, (ghost_w - 10.0).max(10.0));
                let oy = ghost_h * 0.5;
                self.dragging_app = Some(AppDragState {
                    app_key,
                    display_name,
                    source_ch,
                    icon,
                    cursor: self.last_cursor,
                    grab_offset: Point::new(ox, oy),
                    ghost_w,
                    ghost_h,
                    hovered_ch: Some(source_ch),
                });
            }
            Message::DragEvent(ev) => {
                let Some(mut drag) = self.dragging_app.take() else {
                    return Task::none();
                };
                match ev {
                    Event::Mouse(mouse::Event::CursorMoved { position }) => {
                        self.last_cursor = position;
                        drag.cursor = position;
                        // Map cursor X across the 6 equal Mixer columns inside the content area.
                        let content_left = 216.0 + 24.0;
                        let content_w = (self.window_size.width - content_left - 24.0).max(1.0);
                        if position.x >= content_left
                            && position.x <= self.window_size.width - 24.0
                            && position.y >= 70.0
                            && position.y <= self.window_size.height - 16.0
                        {
                            let idx = (((position.x - content_left) / content_w) * 6.0)
                                .floor()
                                .clamp(0.0, 5.0) as usize;
                            let ch = APP_CHANNELS[idx];
                            // Playback apps drop only onto Game/Chat/Media/Aux.
                            drag.hovered_ch = match ch {
                                ChannelId::Game
                                | ChannelId::Chat
                                | ChannelId::Media
                                | ChannelId::Aux => Some(ch),
                                _ => None,
                            };
                        } else {
                            drag.hovered_ch = None;
                        }
                        self.dragging_app = Some(drag);
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                        if let Some(target_ch) = drag.hovered_ch
                            && target_ch != drag.source_ch
                        {
                            self.config
                                .app_assignments
                                .insert(drag.app_key.clone(), target_ch);
                            self.config.save();
                            // Attempt live endpoint routing if a virtual RustMix target exists.
                            let target_kw = channel_label(target_ch).to_ascii_lowercase();
                            if let Some(ep) = self.devices.iter().find(|d| {
                                let lower = d.name.to_ascii_lowercase();
                                lower.contains("rustmix") && lower.contains(&target_kw)
                            }) {
                                for sess in self
                                    .sessions
                                    .iter()
                                    .filter(|s| app_key_for_session(s) == drag.app_key)
                                {
                                    let _ =
                                        rustmix_audio::set_app_render_endpoint(sess.pid, &ep.id);
                                }
                            }
                            let msg = format!(
                                "{} {} {}",
                                drag.display_name,
                                self.config.language.tr("moved to", "movido a"),
                                channel_label(target_ch)
                            );
                            self.toast = Some((msg, Instant::now() + Duration::from_secs(3)));
                        }
                    }
                    Event::Keyboard(keyboard::Event::KeyPressed {
                        key: keyboard::Key::Named(keyboard::key::Named::Escape),
                        ..
                    }) => {
                        // Cancel drag cleanly without changing assignments.
                    }
                    Event::Window(iced::window::Event::Resized(sz)) => {
                        self.window_size = sz;
                        self.dragging_app = Some(drag);
                    }
                    _ => {
                        self.dragging_app = Some(drag);
                    }
                }
            }
            Message::DragWindow => {
                return iced::window::get_latest().and_then(iced::window::drag);
            }
            Message::MinimizeWindow => {
                return iced::window::get_latest().and_then(|id| iced::window::minimize(id, true));
            }
            Message::ToggleMaximizeWindow => {
                return iced::window::get_latest().and_then(iced::window::toggle_maximize);
            }
            Message::CloseWindow => {
                // Gracefully detach virtual USB/IP ports before exit so usbaudio.sys never wedges.
                if let Some(mut host) = self.virtual_host.take() {
                    host.shutdown();
                }
                return iced::window::get_latest().and_then(iced::window::close);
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
            Message::SetEqNodePos(id, idx, f, db) => {
                let eq = self.config.m3_eq.entry(id).or_default();
                if let Some(n) = eq.nodes.get_mut(idx) {
                    n.freq_hz = f.clamp(20.0, 20_000.0);
                    n.gain_db = db.clamp(-12.0, 12.0);
                    self.eq_cache.clear();
                    self.config.save();
                }
            }
            Message::SetEqPreamp(id, db) => {
                self.config.m3_eq.entry(id).or_default().preamp_db = db.clamp(-12.0, 12.0);
                self.eq_cache.clear();
                self.config.save();
            }
            Message::SetEqNodeKind(id, idx, kind) => {
                let eq = self.config.m3_eq.entry(id).or_default();
                if let Some(n) = eq.nodes.get_mut(idx) {
                    n.kind = kind;
                    self.eq_cache.clear();
                    self.config.save();
                }
            }
            Message::AddEqNode(id) => {
                let eq = self.config.m3_eq.entry(id).or_default();
                if eq.nodes.len() < 12 {
                    eq.nodes.push(EqNode {
                        enabled: true,
                        kind: FilterKind::Peaking,
                        freq_hz: 1_000.0,
                        gain_db: 0.0,
                        q: 1.0,
                    });
                    let new_idx = eq.nodes.len() - 1;
                    self.selected_eq_node.insert(id, new_idx);
                    self.eq_cache.clear();
                    self.config.save();
                }
            }
            Message::DeleteEqNode(id, idx) => {
                let eq = self.config.m3_eq.entry(id).or_default();
                if eq.nodes.len() > 1 && idx < eq.nodes.len() {
                    eq.nodes.remove(idx);
                    let sel = idx.min(eq.nodes.len() - 1);
                    self.selected_eq_node.insert(id, sel);
                    self.eq_cache.clear();
                    self.config.save();
                }
            }
            Message::ResetEq(id) => {
                self.config.m3_eq.insert(id, ChannelEqState::default());
                self.selected_eq_node.insert(id, 0);
                self.eq_cache.clear();
                self.config.save();
            }
            // Spatial Audio & Playback Effects
            Message::ToggleSpatialEnabled(id, on) => {
                self.config
                    .channel_effects
                    .entry(id)
                    .or_default()
                    .spatial
                    .enabled = on;
                self.config.save();
            }
            Message::SetSpatialMode(id, mode) => {
                self.config
                    .channel_effects
                    .entry(id)
                    .or_default()
                    .spatial
                    .mode = mode;
                self.config.save();
            }
            Message::SetSpatialTuning(id, v) => {
                self.config
                    .channel_effects
                    .entry(id)
                    .or_default()
                    .spatial
                    .set_tuning(v);
                self.config.save();
            }
            Message::SetSpatialDistance(id, v) => {
                self.config
                    .channel_effects
                    .entry(id)
                    .or_default()
                    .spatial
                    .set_distance(v);
                self.config.save();
            }
            Message::ToggleVolumeBoost(id, on) => {
                self.config
                    .channel_effects
                    .entry(id)
                    .or_default()
                    .volume_boost
                    .enabled = on;
                self.config.save();
            }
            Message::SetVolumeBoostDb(id, db) => {
                self.config
                    .channel_effects
                    .entry(id)
                    .or_default()
                    .volume_boost
                    .set_gain_db(db);
                self.config.save();
            }
            Message::ToggleSmartVolume(id, on) => {
                self.config
                    .channel_effects
                    .entry(id)
                    .or_default()
                    .smart_volume
                    .enabled = on;
                self.config.save();
            }
            Message::SetSmartVolumeAmount(id, v) => {
                self.config
                    .channel_effects
                    .entry(id)
                    .or_default()
                    .smart_volume
                    .set_amount(v);
                self.config.save();
            }
            Message::SetSmartVolumeTarget(id, db) => {
                self.config
                    .channel_effects
                    .entry(id)
                    .or_default()
                    .smart_volume
                    .set_normalize_db(db);
                self.config.save();
            }
            // Mic Voice & Noise Control
            Message::ApplyMicPreset(preset_id) => {
                if let Some(p) = MicPreset::builtins()
                    .into_iter()
                    .find(|p| p.id == preset_id)
                {
                    self.config.mic_dsp = p.config;
                    self.sync_mic_dsp();
                }
            }
            Message::SetMicInputGain(db) => {
                self.config.mic_dsp.input_gain_db = db.clamp(-24.0, 24.0);
                self.sync_mic_dsp();
            }
            Message::ToggleMicNoiseCancel(on) => {
                self.config.mic_dsp.noise_cancellation.enabled = on;
                self.sync_mic_dsp();
            }
            Message::SetMicNoiseCancelIntensity(v) => {
                self.config.mic_dsp.noise_cancellation.intensity = v.clamp(0.0, 1.0);
                self.sync_mic_dsp();
            }
            Message::ToggleMicBgReduction(on) => {
                self.config.mic_dsp.background_reduction.enabled = on;
                self.sync_mic_dsp();
            }
            Message::SetMicBgReductionAmount(v) => {
                self.config.mic_dsp.background_reduction.amount = v.clamp(0.0, 1.0);
                self.sync_mic_dsp();
            }
            Message::ToggleMicImpactReduction(on) => {
                self.config.mic_dsp.impact_reduction.enabled = on;
                self.sync_mic_dsp();
            }
            Message::SetMicImpactReductionAmount(v) => {
                self.config.mic_dsp.impact_reduction.amount = v.clamp(0.0, 1.0);
                self.sync_mic_dsp();
            }
            Message::SetMicImpactSensitivity(v) => {
                self.config.mic_dsp.impact_reduction.sensitivity = v.clamp(0.0, 1.0);
                self.sync_mic_dsp();
            }
            Message::ToggleMicGate(on) => {
                self.config.mic_dsp.noise_gate.enabled = on;
                self.sync_mic_dsp();
            }
            Message::ToggleMicGateAuto(on) => {
                self.config.mic_dsp.noise_gate.auto_threshold = on;
                self.sync_mic_dsp();
            }
            Message::SetMicGateThreshold(db) => {
                self.config.mic_dsp.noise_gate.threshold_db = db.clamp(-80.0, 0.0);
                self.sync_mic_dsp();
            }
            Message::SetMicGateRange(db) => {
                self.config.mic_dsp.noise_gate.range_db = db.clamp(-96.0, 0.0);
                self.sync_mic_dsp();
            }
            Message::ToggleMicCompressor(on) => {
                self.config.mic_dsp.compressor.enabled = on;
                self.sync_mic_dsp();
            }
            Message::SetMicCompThreshold(db) => {
                self.config.mic_dsp.compressor.threshold_db = db.clamp(-60.0, 0.0);
                self.sync_mic_dsp();
            }
            Message::SetMicCompRatio(r) => {
                self.config.mic_dsp.compressor.ratio = r.clamp(1.0, 20.0);
                self.sync_mic_dsp();
            }
            Message::SetMicCompMakeup(db) => {
                self.config.mic_dsp.compressor.makeup_gain_db = db.clamp(-12.0, 24.0);
                self.sync_mic_dsp();
            }
            Message::ToggleEqAdvanced => {
                self.show_eq_advanced = !self.show_eq_advanced;
                self.eq_adv_anim
                    .set_target(if self.show_eq_advanced { 1.0 } else { 0.0 });
                self.last_meter_tick = Instant::now();
            }
            Message::ToggleFxAdvanced => {
                self.show_fx_advanced = !self.show_fx_advanced;
                self.fx_adv_anim
                    .set_target(if self.show_fx_advanced { 1.0 } else { 0.0 });
                self.last_meter_tick = Instant::now();
            }
            Message::ToggleMicAdvanced => {
                self.show_mic_advanced = !self.show_mic_advanced;
                self.mic_adv_anim
                    .set_target(if self.show_mic_advanced { 1.0 } else { 0.0 });
                self.last_meter_tick = Instant::now();
            }
            // Settings Categories & System
            Message::OpenSettingsCategory(cat) => {
                self.settings_category = cat;
            }
            Message::ToggleLaunchAtStartup(on) => {
                self.config.launch_at_startup = on;
                if let Err(err) = system::set_autostart_enabled(on) {
                    self.toast = Some((err, Instant::now() + Duration::from_secs(4)));
                }
                self.config.save();
            }
            Message::ToggleMinimizeToTray(on) => {
                self.config.minimize_to_tray = on;
                self.config.save();
            }
            Message::SetUpdateChannel(ch) => {
                self.config.update_channel = ch;
                self.config.save();
            }
            Message::SetLanguage(lang) => {
                self.config.language = lang;
                self.config.save();
            }
            Message::SetAccent(rgb) => {
                self.config.accent_rgb = rgb;
                self.refresh_tokens();
                self.css_editor = text_editor::Content::with_text(&self.tokens.to_css());
                self.config.save();
            }
            Message::SetRustMixDefaults => {
                let lang = self.config.language;
                if let Some(a) = &self.audio {
                    if let Ok(d) = a.list_devices() {
                        self.devices = d;
                    }
                    if let Ok(c) = a.list_capture_devices() {
                        self.capture_devices = c;
                    }
                }
                let (game_id, mic_id) =
                    system::find_rustmix_default_targets(&self.devices, &self.capture_devices);
                let game_id = game_id.map(str::to_string);
                let mic_id = mic_id.map(str::to_string);
                if game_id.is_some() || mic_id.is_some() {
                    let mut ok_count = 0usize;
                    let mut last_err: Option<String> = None;
                    if let Some(id) = game_id.as_deref() {
                        match rustmix_audio::set_default_endpoint_all_roles(id) {
                            Ok(()) => ok_count += 1,
                            Err(e) => last_err = Some(e.to_string()),
                        }
                    }
                    if let Some(id) = mic_id.as_deref() {
                        match rustmix_audio::set_default_endpoint_all_roles(id) {
                            Ok(()) => ok_count += 1,
                            Err(e) => last_err = Some(e.to_string()),
                        }
                    }
                    if let Some(a) = &self.audio {
                        if let Ok(d) = a.list_devices() {
                            self.devices = d;
                        }
                        if let Ok(c) = a.list_capture_devices() {
                            self.capture_devices = c;
                        }
                    }
                    let msg = if ok_count > 0 && last_err.is_none() {
                        lang.tr(
                            "RustMix virtual devices set as Windows defaults (all roles).",
                            "Dispositivos virtuales de RustMix fijados como predeterminados (todos los roles).",
                        )
                        .to_string()
                    } else if let Some(err) = last_err {
                        format!(
                            "{}: {err}",
                            lang.tr(
                                "Could not set all default roles",
                                "No se pudieron fijar todos los roles predeterminados"
                            )
                        )
                    } else {
                        lang.tr(
                            "Could not set Windows default devices.",
                            "No se pudieron fijar los dispositivos predeterminados de Windows.",
                        )
                        .to_string()
                    };
                    self.defaults_status = Some(msg.clone());
                    self.toast = Some((msg, Instant::now() + Duration::from_secs(5)));
                } else {
                    let msg = lang.tr(
                        "RustMix virtual endpoints are still attaching — click Refresh in a moment.",
                        "Los endpoints virtuales de RustMix aún se están acoplando — pulsa Actualizar en un momento.",
                    );
                    self.defaults_status = Some(msg.to_string());
                    self.toast = Some((msg.to_string(), Instant::now() + Duration::from_secs(5)));
                }
            }
            Message::DismissToast => {
                self.toast = None;
            }
            Message::CheckForUpdates => {
                let lang = self.config.language;
                let current = env!("CARGO_PKG_VERSION");
                let ch = match self.config.update_channel {
                    UpdateChannel::Stable => rustmix_updater::UpdateChannel::Stable,
                    UpdateChannel::Beta => rustmix_updater::UpdateChannel::Beta,
                    UpdateChannel::Development => rustmix_updater::UpdateChannel::Development,
                };
                let msg = match rustmix_updater::check_for_update(current, ch) {
                    Ok(Some(info)) => format!(
                        "{}: {}",
                        lang.tr("Update available", "Actualización disponible"),
                        info.version
                    ),
                    Ok(None) => lang
                        .tr(
                            "You are on the latest version.",
                            "Ya tienes la última versión.",
                        )
                        .to_string(),
                    Err(err) => format!(
                        "{}: {err}",
                        lang.tr("Update check failed", "Error al buscar actualizaciones")
                    ),
                };
                self.update_status = Some(msg.clone());
                self.toast = Some((msg, Instant::now() + Duration::from_secs(5)));
            }
            Message::ToggleWhatsNew => {
                self.show_whats_new = !self.show_whats_new;
                self.whats_new_anim
                    .set_target(if self.show_whats_new { 1.0 } else { 0.0 });
                self.last_meter_tick = Instant::now();
            }
            Message::SelectDeviceManagerChannel(ch) => {
                self.device_manager_channel = ch;
            }
            Message::MoveDevicePriority(ch, dev_id, delta) => {
                let mut ids: Vec<String> = self
                    .ordered_devices_for(ch)
                    .into_iter()
                    .map(|d| d.id.clone())
                    .collect();
                if let Some(pos) = ids.iter().position(|x| x == &dev_id) {
                    let target = pos
                        .saturating_add_signed(delta as isize)
                        .min(ids.len().saturating_sub(1));
                    if target != pos {
                        ids.swap(pos, target);
                        self.config.channel_device_priority.insert(ch, ids);
                        self.config.save();
                    }
                }
            }
            Message::ToggleDeviceExcluded(ch, dev_id) => {
                let is_capture = ch == ChannelId::Mic;
                let entry = self
                    .config
                    .channel_excluded_devices
                    .entry(ch)
                    .or_insert_with(|| {
                        if is_capture {
                            self.config.excluded_capture_devices.clone()
                        } else {
                            self.config.excluded_playback_devices.clone()
                        }
                    });
                if let Some(pos) = entry.iter().position(|x| x == &dev_id) {
                    entry.remove(pos);
                } else {
                    entry.push(dev_id.clone());
                    if self.config.selected_devices.get(&ch) == Some(&dev_id) {
                        self.config.selected_devices.remove(&ch);
                    }
                }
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
                system::apply_native_rounded_corners(on);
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

    fn view_titlebar(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let text_primary = ic(t.text_primary);
        let text_muted = ic(t.text_muted);
        let hover_bg = Color {
            a: 0.10,
            ..text_primary
        };

        let win_btn = |glyph: NavGlyph, is_close: bool, msg: Message| -> Element<'_, Message> {
            let icon = Canvas::new(NavIconProgram {
                glyph,
                color: text_primary,
            })
            .width(12)
            .height(12);
            button(
                container(icon)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(40)
            .height(28)
            .style(move |_, status| button::Style {
                background: if matches!(status, button::Status::Hovered) {
                    Some(Background::Color(if is_close {
                        Color::from_rgba8(0xC4, 0x2B, 0x1C, 0.90)
                    } else {
                        hover_bg
                    }))
                } else {
                    None
                },
                border: iced::border::rounded(8.0),
                ..Default::default()
            })
            .on_press(msg)
            .into()
        };

        let build_info = format!(
            "{} · v{}-dev",
            env!("RUSTMIX_GIT_BRANCH"),
            env!("CARGO_PKG_VERSION")
        );
        let drag_area = mouse_area(
            row![
                text(build_info).size(11.5).color(text_muted),
                Space::with_width(Length::Fill),
            ]
            .spacing(8)
            .padding(Padding::from([0, 16]))
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .on_press(Message::DragWindow);

        container(
            row![
                drag_area,
                win_btn(NavGlyph::WinMin, false, Message::MinimizeWindow),
                win_btn(NavGlyph::WinMax, false, Message::ToggleMaximizeWindow),
                win_btn(NavGlyph::WinClose, true, Message::CloseWindow),
            ]
            .spacing(4)
            .padding(Padding::from([4, 8]))
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .height(38)
        .into()
    }

    fn view(&self) -> Element<'_, Message> {
        let titlebar = self.view_titlebar();
        let sidebar = self.view_sidebar();
        let body = match self.page {
            Page::Mixer => self.view_mixer(),
            Page::Channel(id) => self.view_channel(id),
            Page::Settings => self.view_settings(),
        };

        let bg_surface = ic(self.tokens.bg_surface);
        // Real native Windows 11 DWM rounded corners & shadow — zero fake inner arc stroke!
        let app_shell: Element<'_, Message> = container(
            column![
                titlebar,
                row![sidebar, body].spacing(0).height(Length::Fill)
            ]
            .spacing(0)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(bg_surface)),
            ..Default::default()
        })
        .into();

        if let Some((msg, _)) = &self.toast {
            let snack_bg = if self.config.dark_mode {
                Color::from_rgb8(0x36, 0x2B, 0x24)
            } else {
                Color::from_rgb8(0x2F, 0x24, 0x1E)
            };
            let snack_text = Color::from_rgb8(0xFF, 0xE8, 0xDA);
            let snack = container(
                row![
                    text(msg.clone()).size(12.5).color(snack_text),
                    button(text("OK").size(12).color(ic(self.tokens.accent)))
                        .padding(Padding::from([4, 10]))
                        .style(|_, _| button::Style {
                            background: None,
                            ..Default::default()
                        })
                        .on_press(Message::DismissToast),
                ]
                .spacing(12)
                .align_y(Vertical::Center),
            )
            .padding(Padding::from([10, 18]))
            .style(move |_| container::Style {
                background: Some(Background::Color(snack_bg)),
                border: iced::border::rounded(999.0),
                shadow: iced::Shadow {
                    color: Color::from_rgba8(0, 0, 0, 0.35),
                    offset: iced::Vector::new(0.0, 6.0),
                    blur_radius: 16.0,
                },
                ..Default::default()
            });
            let overlay = container(snack)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Right)
                .align_y(Vertical::Bottom)
                .padding(24);
            stack![app_shell, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            app_shell
        }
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

        let nav_row_h = 46.0_f32;
        let nav_gap = 4.0_f32;
        let show_sliding_pill = self.nav_pill_slot.value < 5.5;
        let pill_slot = self.nav_pill_slot.value.clamp(0.0, 5.0);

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
                        .height(Length::Fill)
                        .align_y(Vertical::Center),
                )
                .width(Length::Fill)
                .height(nav_row_h)
                .padding(Padding::from([0, 18]))
                .style(move |_, status| {
                    let is_settings = target == Page::Settings;
                    let bg = if is_settings && selected {
                        Some(Background::Color(sec_container))
                    } else if !selected && matches!(status, button::Status::Hovered) {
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
            Canvas::new(BrandMarkProgram { accent })
                .width(34)
                .height(34),
            text("RustMix").size(22).color(text_primary),
        ]
        .spacing(12)
        .align_y(Vertical::Center);

        let lang = self.config.language;
        let nav_items = column![
            nav_btn(lang.tr("Mixer", "Mezclador"), Page::Mixer, NavGlyph::Mixer),
            nav_btn(
                lang.tr("Game", "Juego"),
                Page::Channel(ChannelId::Game),
                NavGlyph::Game
            ),
            nav_btn("Chat", Page::Channel(ChannelId::Chat), NavGlyph::Chat),
            nav_btn(
                lang.tr("Media", "Multimedia"),
                Page::Channel(ChannelId::Media),
                NavGlyph::Media
            ),
            nav_btn("Aux", Page::Channel(ChannelId::Aux), NavGlyph::Aux),
            nav_btn(
                lang.tr("Mic", "Micrófono"),
                Page::Channel(ChannelId::Mic),
                NavGlyph::Mic
            ),
        ]
        .spacing(nav_gap);

        let nav_stack_h = nav_row_h * 6.0 + nav_gap * 5.0;
        let nav_backdrop = Canvas::new(NavPillBackdrop {
            visible: show_sliding_pill,
            slot_y: pill_slot * (nav_row_h + nav_gap),
            pill_h: nav_row_h,
            color: sec_container,
        })
        .width(Length::Fill)
        .height(nav_stack_h);

        let top = column![
            container(brand).padding(Padding::from([10, 14])),
            Space::with_height(16),
            stack![nav_backdrop, nav_items]
                .width(Length::Fill)
                .height(nav_stack_h),
        ]
        .spacing(4);

        let bottom = column![nav_btn(
            lang.tr("Settings", "Ajustes"),
            Page::Settings,
            NavGlyph::Settings
        )]
        .spacing(4);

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

        let lang = self.config.language;
        let refresh_btn = button(
            text(lang.tr("Refresh", "Actualizar"))
                .size(12.5)
                .color(text_primary),
        )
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
            text(lang.tr("Mixer", "Mezclador"))
                .size(28)
                .color(text_primary),
            Space::with_width(Length::Fill),
            refresh_btn,
        ]
        .align_y(Vertical::Center);

        let defaults_banner: Element<'_, Message> =
            if system::has_rustmix_default_endpoint(&self.devices, &self.capture_devices) {
                Space::with_height(0).into()
            } else {
                let banner_bg = if self.config.dark_mode {
                    Color::from_rgb8(0x2B, 0x22, 0x1B)
                } else {
                    Color::from_rgb8(0xF8, 0xEC, 0xE2)
                };
                container(
                    row![
                    text(lang.tr(
                        "RustMix is not set as your Windows default audio device.",
                        "RustMix no está establecido como dispositivo predeterminado de Windows.",
                    ))
                    .size(12.5)
                    .color(text_primary),
                    Space::with_width(Length::Fill),
                    button(
                        text(lang.tr("Set defaults", "Establecer predeterminados"))
                            .size(12)
                            .color(if self.config.dark_mode {
                                Color::from_rgb8(0xFF, 0xDF, 0xCC)
                            } else {
                                Color::from_rgb8(0x2F, 0x15, 0x00)
                            }),
                    )
                    .padding(Padding::from([7, 14]))
                    .style(move |_, _| button::Style {
                        background: Some(Background::Color(if self.config.dark_mode {
                            Color::from_rgb8(0x52, 0x3A, 0x2A)
                        } else {
                            Color::from_rgb8(0xFF, 0xDC, 0xC6)
                        })),
                        border: iced::border::rounded(999.0),
                        ..Default::default()
                    })
                    .on_press(Message::SetRustMixDefaults),
                ]
                    .spacing(12)
                    .align_y(Vertical::Center),
                )
                .width(Length::Fill)
                .padding(Padding::from([10, 16]))
                .style(move |_| container::Style {
                    background: Some(Background::Color(banner_bg)),
                    border: iced::border::rounded(16.0),
                    ..Default::default()
                })
                .into()
            };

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

            let ordered = self.ordered_devices_for(ch_id);
            let visible: Vec<&AudioDevice> = ordered
                .into_iter()
                .filter(|d| !self.is_device_excluded_for(ch_id, &d.id))
                .collect();
            let selected_name = self
                .config
                .selected_devices
                .get(&ch_id)
                .and_then(|saved_id| visible.iter().find(|d| &d.id == saved_id))
                .map(|d| compact_trigger_name(&d.name))
                .or_else(|| visible.first().map(|d| compact_trigger_name(&d.name)))
                .unwrap_or_else(|| "Select".to_string());
            let menu_open = self.open_device_menu == Some(ch_id);

            let sec_container = if self.config.dark_mode {
                Color::from_rgb8(0x52, 0x3A, 0x2A)
            } else {
                Color::from_rgb8(0xFF, 0xDC, 0xC6)
            };
            let on_sec_container = if self.config.dark_mode {
                Color::from_rgb8(0xFF, 0xDF, 0xCC)
            } else {
                Color::from_rgb8(0x2F, 0x15, 0x00)
            };

            let chevron = Canvas::new(NavIconProgram {
                glyph: if menu_open {
                    NavGlyph::ChevronUp
                } else {
                    NavGlyph::ChevronDown
                },
                color: if menu_open {
                    on_sec_container
                } else {
                    text_muted
                },
            })
            .width(12)
            .height(12);

            let picker = button(
                row![
                    text(selected_name)
                        .size(11.5)
                        .wrapping(text::Wrapping::None)
                        .color(if menu_open {
                            on_sec_container
                        } else {
                            text_primary
                        }),
                    Space::with_width(Length::Fill),
                    chevron,
                ]
                .height(Length::Fill)
                .align_y(Vertical::Center),
            )
            .width(Length::Fill)
            .height(34)
            .padding(Padding::from([0, 12]))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if menu_open {
                    sec_container
                } else if matches!(status, button::Status::Hovered) {
                    high_bg
                } else {
                    pill_bg
                })),
                text_color: text_primary,
                border: iced::border::rounded(999.0),
                ..Default::default()
            })
            .on_press(Message::ToggleDeviceMenu(ch_id));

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
                .color(if muted {
                    Color {
                        a: 0.42,
                        ..text_muted
                    }
                } else if vol > 1.005 {
                    accent
                } else {
                    text_primary
                });

            let morph_t = self.mute_morph[idx].value;
            let color_t = self.mute_color[idx].value;
            let color_animating = self.mute_color[idx].is_active();
            // Real visible pill height is ~40px (max radius 20px), so morph 20 -> 10 with zero dead zone.
            let mute_radius = lerp(20.0, 10.0, morph_t);
            let mute_bg = lerp_color(pill_bg, danger, color_t);
            let mute_text = lerp_color(text_primary, Color::WHITE, color_t);
            let mute_btn = button(
                text(if muted {
                    lang.tr("Muted", "Silenciado")
                } else {
                    lang.tr("Mute", "Silenciar")
                })
                .size(13.0)
                .wrapping(text::Wrapping::None)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .width(Length::Fill)
                .height(Length::Fill)
                .color(mute_text),
            )
            .width(Length::Fill)
            .height(40)
            .padding(Padding::from([0, 14]))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if !muted && !color_animating && matches!(status, button::Status::Hovered) {
                        high_bg
                    } else {
                        mute_bg
                    },
                )),
                text_color: mute_text,
                border: iced::border::rounded(mute_radius),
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
            let apps_label = text(lang.tr("Assigned apps", "Apps asignadas"))
                .size(11.5)
                .wrapping(text::Wrapping::None)
                .color(text_muted);
            let apps_hint: Element<'_, Message> = if ch_id == ChannelId::Master {
                text(lang.tr("Master output bus", "Bus de salida principal"))
                    .size(12)
                    .color(text_muted)
                    .into()
            } else if ch_id == ChannelId::Mic {
                text(lang.tr("Capture input", "Entrada de captura"))
                    .size(12)
                    .color(text_muted)
                    .into()
            } else {
                // Deduplicate active sessions by app key and assign each to ONE channel.
                let mut seen: Vec<String> = Vec::new();
                let mut matching: Vec<&AudioSession> = Vec::new();
                for sess in &self.sessions {
                    let key = app_key_for_session(sess);
                    if seen.contains(&key) {
                        continue;
                    }
                    let assigned = self
                        .config
                        .app_assignments
                        .get(&key)
                        .copied()
                        .unwrap_or(ChannelId::Game);
                    if assigned == ch_id {
                        seen.push(key);
                        matching.push(sess);
                    }
                }
                if matching.is_empty() {
                    text(lang.tr("No active apps", "Sin apps activas"))
                        .size(12)
                        .color(text_muted)
                        .into()
                } else {
                    let mut col = Column::new().spacing(6);
                    for sess in matching.into_iter().take(4) {
                        let key = app_key_for_session(sess);
                        let name = clean_display_name(&sess.display_name);
                        let icon_handle = self
                            .app_icon_cache
                            .get(&sess.app_path.trim().to_ascii_lowercase())
                            .and_then(Clone::clone);
                        let icon_el: Element<'_, Message> = if let Some(h) = icon_handle {
                            image(h).width(18).height(18).into()
                        } else {
                            let initial = name.chars().next().unwrap_or('•').to_ascii_uppercase();
                            container(text(initial.to_string()).size(10).color(text_primary))
                                .width(18)
                                .height(18)
                                .align_x(Horizontal::Center)
                                .align_y(Vertical::Center)
                                .style(move |_| container::Style {
                                    background: Some(Background::Color(pill_bg)),
                                    border: iced::border::rounded(5.0),
                                    ..Default::default()
                                })
                                .into()
                        };
                        let chip = mouse_area(
                            row![
                                icon_el,
                                text(name.clone())
                                    .size(12)
                                    .wrapping(text::Wrapping::None)
                                    .color(text_primary),
                            ]
                            .spacing(7)
                            .align_y(Vertical::Center),
                        )
                        .on_press(Message::StartAppDrag(key, name, ch_id));
                        col = col.push(chip);
                    }
                    col.into()
                }
            };

            let is_drop_target = self
                .dragging_app
                .as_ref()
                .is_some_and(|d| d.hovered_ch == Some(ch_id) && d.source_ch != ch_id);

            let card = container(
                column![
                    container(title_btn).height(28).width(Length::Fill),
                    container(picker).height(34).width(Length::Fill),
                    container(fader_meter_row)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .padding(Padding::from([12, 0])),
                    container(vol_row).height(80).width(Length::Fill),
                    Space::with_height(4),
                    container(apps_label).height(16).width(Length::Fill),
                    container(apps_hint).height(64).width(Length::Fill),
                ]
                .spacing(12)
                .height(Length::Fill),
            )
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .padding(16)
            .style(move |_| container::Style {
                background: Some(Background::Color(card_bg)),
                border: iced::Border {
                    radius: card_radius.into(),
                    width: if is_drop_target { 2.0 } else { 0.0 },
                    color: if is_drop_target {
                        accent
                    } else {
                        Color::TRANSPARENT
                    },
                },
                ..Default::default()
            });

            cols = cols.push(card);
        }

        let base = column![
            header,
            Space::with_height(10),
            defaults_banner,
            Space::with_height(12),
            cols,
        ]
        .padding(Padding {
            top: 12.0,
            right: 24.0,
            bottom: 24.0,
            left: 24.0,
        })
        .width(Length::Fill)
        .height(Length::Fill);

        if let Some(open_ch) = self.open_device_menu {
            let ordered = self.ordered_devices_for(open_ch);
            let visible: Vec<&AudioDevice> = ordered
                .into_iter()
                .filter(|d| !self.is_device_excluded_for(open_ch, &d.id))
                .collect();
            let active_id = self
                .config
                .selected_devices
                .get(&open_ch)
                .map(String::as_str)
                .or_else(|| visible.first().map(|d| d.id.as_str()));
            let sec_container = if self.config.dark_mode {
                Color::from_rgb8(0x52, 0x3A, 0x2A)
            } else {
                Color::from_rgb8(0xFF, 0xDC, 0xC6)
            };
            let on_sec_container = if self.config.dark_mode {
                Color::from_rgb8(0xFF, 0xDF, 0xCC)
            } else {
                Color::from_rgb8(0x2F, 0x15, 0x00)
            };
            let menu_bg = if self.config.dark_mode {
                Color::from_rgb8(0x2B, 0x23, 0x1D)
            } else {
                Color::from_rgb8(0xF6, 0xEE, 0xE7)
            };

            let mut menu_col = Column::new().spacing(4);
            for dev in visible {
                let is_sel = active_id == Some(dev.id.as_str());
                let full_name = dev.name.clone();
                let fg = if is_sel {
                    on_sec_container
                } else {
                    text_primary
                };
                let check_mark: Element<'_, Message> = if is_sel {
                    Canvas::new(NavIconProgram {
                        glyph: NavGlyph::Check,
                        color: accent,
                    })
                    .width(14)
                    .height(14)
                    .into()
                } else {
                    Space::with_width(14).into()
                };
                menu_col = menu_col.push(
                    button(
                        row![
                            text(dev.name.clone()).size(12.5).color(fg),
                            Space::with_width(Length::Fill),
                            check_mark,
                        ]
                        .spacing(8)
                        .align_y(Vertical::Center),
                    )
                    .width(Length::Fill)
                    .padding(Padding::from([10, 14]))
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(if is_sel {
                            sec_container
                        } else if matches!(status, button::Status::Hovered) {
                            Color {
                                a: 0.08,
                                ..text_primary
                            }
                        } else {
                            Color::TRANSPARENT
                        })),
                        border: iced::border::rounded(12.0),
                        ..Default::default()
                    })
                    .on_press(Message::SelectDevice(open_ch, full_name)),
                );
            }

            // Subtle spacing + Configure devices… row with vector icon
            menu_col = menu_col.push(Space::with_height(6));
            let gear = Canvas::new(NavIconProgram {
                glyph: NavGlyph::Settings,
                color: accent,
            })
            .width(16)
            .height(16);
            menu_col = menu_col.push(
                button(
                    row![
                        gear,
                        text(lang.tr("Configure devices…", "Configurar dispositivos…"))
                            .size(12.5)
                            .color(text_primary),
                    ]
                    .spacing(10)
                    .align_y(Vertical::Center),
                )
                .width(Length::Fill)
                .padding(Padding::from([10, 14]))
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            sec_container
                        } else {
                            pill_bg
                        },
                    )),
                    border: iced::border::rounded(12.0),
                    ..Default::default()
                })
                .on_press(Message::SelectDevice(
                    open_ch,
                    CONFIGURE_DEVICES_LABEL.to_string(),
                )),
            );

            let popup = container(
                scrollable(menu_col).height(Length::Shrink).direction(
                    scrollable::Direction::Vertical(
                        scrollable::Scrollbar::new()
                            .width(0)
                            .scroller_width(0)
                            .margin(0),
                    ),
                ),
            )
            .width(310)
            .padding(10)
            .style(move |_| container::Style {
                background: Some(Background::Color(menu_bg)),
                border: iced::border::rounded(18.0),
                shadow: iced::Shadow {
                    color: Color::from_rgba8(0, 0, 0, 0.45),
                    offset: iced::Vector::new(0.0, 10.0),
                    blur_radius: 26.0,
                },
                ..Default::default()
            });

            // Position popup cleanly below the active column trigger without clipping
            let ch_idx = channel_index(open_ch);
            let col_right = ch_idx >= 3;
            let align_x = if col_right {
                Horizontal::Right
            } else {
                Horizontal::Left
            };
            let left_pad = match ch_idx {
                1 => 160.0,
                2 => 300.0,
                _ => 24.0,
            };
            let right_pad = match ch_idx {
                3 => 300.0,
                4 => 160.0,
                _ => 24.0,
            };

            let backdrop = mouse_area(container(
                Space::with_width(Length::Fill).height(Length::Fill),
            ))
            .on_press(Message::CloseDeviceMenu);
            let positioned = container(popup)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(align_x)
                .padding(Padding {
                    top: 170.0,
                    right: right_pad,
                    bottom: 24.0,
                    left: left_pad,
                });

            stack![base, backdrop, positioned]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if let Some(drag) = &self.dragging_app {
            let ghost_icon: Element<'_, Message> = if let Some(h) = &drag.icon {
                image(h.clone()).width(18).height(18).into()
            } else {
                Space::with_width(0).into()
            };
            let ghost_bg = if self.config.dark_mode {
                Color::from_rgb8(0x36, 0x29, 0x20)
            } else {
                Color::from_rgb8(0xFF, 0xEB, 0xDD)
            };
            let ghost = container(
                row![
                    ghost_icon,
                    text(drag.display_name.clone())
                        .size(12.5)
                        .wrapping(text::Wrapping::None)
                        .color(text_primary),
                ]
                .spacing(8)
                .align_y(Vertical::Center),
            )
            .width(Length::Fixed(drag.ghost_w))
            .height(Length::Fixed(drag.ghost_h))
            .align_y(Vertical::Center)
            .padding(Padding::from([0, 14]))
            .clip(true)
            .style(move |_| container::Style {
                background: Some(Background::Color(ghost_bg)),
                border: iced::Border {
                    radius: 999.0.into(),
                    width: 1.5,
                    color: accent,
                },
                shadow: iced::Shadow {
                    color: Color::from_rgba8(0, 0, 0, 0.45),
                    offset: iced::Vector::new(0.0, 8.0),
                    blur_radius: 20.0,
                },
                ..Default::default()
            });
            // Subtract sidebar (216) and titlebar (38), preserve grab offset, and clamp inside Mixer bounds
            // so the pill never deforms, wraps vertically, or clips at the window edges.
            let area_w = (self.window_size.width - 216.0).max(drag.ghost_w + 16.0);
            let area_h = (self.window_size.height - 38.0).max(drag.ghost_h + 16.0);
            let max_x = (area_w - drag.ghost_w - 8.0).max(8.0);
            let max_y = (area_h - drag.ghost_h - 8.0).max(8.0);
            let gx = (drag.cursor.x - 216.0 - drag.grab_offset.x).clamp(8.0, max_x);
            let gy = (drag.cursor.y - 38.0 - drag.grab_offset.y).clamp(8.0, max_y);
            let floating = container(ghost)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Left)
                .align_y(Vertical::Top)
                .padding(Padding {
                    top: gy,
                    left: gx,
                    right: 0.0,
                    bottom: 0.0,
                });
            stack![base, floating]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            base.into()
        }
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
    ChevronDown,
    ChevronUp,
    Check,
    WinMin,
    WinMax,
    WinClose,
}

struct NavPillBackdrop {
    visible: bool,
    slot_y: f32,
    pill_h: f32,
    color: Color,
}

impl canvas::Program<Message> for NavPillBackdrop {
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
        if self.visible {
            let pill = Path::rounded_rectangle(
                Point::new(
                    0.0,
                    self.slot_y
                        .clamp(0.0, (bounds.height - self.pill_h).max(0.0)),
                ),
                Size::new(bounds.width.max(1.0), self.pill_h),
                (self.pill_h * 0.5).into(),
            );
            frame.fill(&pill, self.color);
        }
        vec![frame.into_geometry()]
    }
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
                // Real 8-tooth Material gear/cog wheel outline + inner bore
                let cx = 9.0_f32;
                let cy = 9.0_f32;
                let r_outer = 7.4_f32;
                let r_inner = 5.4_f32;
                let teeth = 8usize;
                let gear = Path::new(|b| {
                    for i in 0..teeth {
                        let base = (i as f32 / teeth as f32) * std::f32::consts::TAU;
                        let step = std::f32::consts::TAU / (teeth as f32 * 4.0);
                        let p0 = base - step * 1.1;
                        let p1 = base - step * 0.55;
                        let p2 = base + step * 0.55;
                        let p3 = base + step * 1.1;
                        let pt = |ang: f32, rad: f32| {
                            Point::new(cx + ang.cos() * rad, cy + ang.sin() * rad)
                        };
                        if i == 0 {
                            b.move_to(pt(p0, r_inner));
                        } else {
                            b.line_to(pt(p0, r_inner));
                        }
                        b.line_to(pt(p1, r_outer));
                        b.line_to(pt(p2, r_outer));
                        b.line_to(pt(p3, r_inner));
                    }
                    b.close();
                });
                frame.stroke(&gear, st);
                frame.stroke(&Path::circle(Point::new(cx, cy), 2.3), st);
            }
            NavGlyph::WinMin => {
                let win_st = Stroke::default()
                    .with_color(self.color)
                    .with_width(1.25)
                    .with_line_cap(canvas::LineCap::Round);
                frame.stroke(
                    &Path::line(Point::new(2.0, 6.0), Point::new(10.0, 6.0)),
                    win_st,
                );
            }
            NavGlyph::WinMax => {
                let win_st = Stroke::default()
                    .with_color(self.color)
                    .with_width(1.2)
                    .with_line_cap(canvas::LineCap::Round);
                let box_p =
                    Path::rounded_rectangle(Point::new(2.0, 2.0), Size::new(8.0, 8.0), 1.2.into());
                frame.stroke(&box_p, win_st);
            }
            NavGlyph::WinClose => {
                let win_st = Stroke::default()
                    .with_color(self.color)
                    .with_width(1.3)
                    .with_line_cap(canvas::LineCap::Round);
                frame.stroke(
                    &Path::line(Point::new(2.5, 2.5), Point::new(9.5, 9.5)),
                    win_st,
                );
                frame.stroke(
                    &Path::line(Point::new(9.5, 2.5), Point::new(2.5, 9.5)),
                    win_st,
                );
            }
            NavGlyph::ChevronDown => {
                let p = Path::new(|b| {
                    b.move_to(Point::new(2.5, 4.5));
                    b.line_to(Point::new(6.0, 8.0));
                    b.line_to(Point::new(9.5, 4.5));
                });
                frame.stroke(&p, st);
            }
            NavGlyph::ChevronUp => {
                let p = Path::new(|b| {
                    b.move_to(Point::new(2.5, 8.0));
                    b.line_to(Point::new(6.0, 4.5));
                    b.line_to(Point::new(9.5, 8.0));
                });
                frame.stroke(&p, st);
            }
            NavGlyph::Check => {
                let p = Path::new(|b| {
                    b.move_to(Point::new(2.5, 7.5));
                    b.line_to(Point::new(5.5, 10.5));
                    b.line_to(Point::new(11.5, 3.5));
                });
                frame.stroke(&p, st);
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
        // M3 disabled rule: muted channel fader blocks all hover/drag interaction.
        if self.muted {
            *dragging = false;
            return (canvas::event::Status::Ignored, None);
        }
        let max_vol = if self.id == ChannelId::Master {
            1.0
        } else {
            1.5
        };
        let h = bounds.height.max(1.0);
        let pad = 16.0;
        let usable = (h - pad * 2.0).max(1.0);
        let y_to_vol = |y: f32| -> f32 {
            let norm = (1.0 - (y - pad) / usable).clamp(0.0, 1.0);
            norm * max_vol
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
                let max_vol = if self.id == ChannelId::Master {
                    1.0
                } else {
                    1.5
                };
                let norm = (self.volume / max_vol).clamp(0.0, 1.0);
                let handle_y = pad + (1.0 - norm) * usable;
                let gap = 7.0;
                // Authentic M3 dark/light disabled palette when muted (recessed, never bright)
                let active_color = if self.muted {
                    Color::from_rgba8(255, 255, 255, 0.20)
                } else {
                    self.accent
                };
                let inactive_color = if self.muted {
                    Color::from_rgba8(255, 255, 255, 0.07)
                } else {
                    self.track_bg
                };

                // Inactive track (top segment above handle gap)
                let top_h = (handle_y - gap - pad).max(0.0);
                if top_h > 3.0 {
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
                    frame.fill(&top_track, inactive_color);
                    // Signature M3 Expressive stop indicator dot at max end
                    frame.fill(
                        &Path::circle(Point::new(cx, pad + rail_w * 0.5), 2.1),
                        Color {
                            a: if self.muted { 0.28 } else { 0.78 },
                            ..active_color
                        },
                    );
                }

                // Active track (bottom segment below handle gap — tracks thumb exactly from 0% to max)
                let bot_y = handle_y + gap;
                let bot_h = (pad + usable - bot_y).max(0.0);
                if bot_h > 3.0 {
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

                // 100% subtle unity notch beside the track for boost-capable channels (0..150%)
                if self.id != ChannelId::Master {
                    let tick_y = pad + (1.0 - 1.0 / 1.5) * usable;
                    let tick = Path::line(
                        Point::new(cx - rail_w * 0.5 - 6.0, tick_y),
                        Point::new(cx - rail_w * 0.5 - 2.0, tick_y),
                    );
                    frame.stroke(
                        &tick,
                        Stroke::default()
                            .with_color(Color {
                                a: if self.muted { 0.18 } else { 0.50 },
                                ..self.text_muted
                            })
                            .with_width(1.5),
                    );
                }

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
    channel_id: ChannelId,
    eq: ChannelEqState,
    selected: usize,
    accent: Color,
    text_muted: Color,
    grid_color: Color,
    cache: &'a canvas::Cache,
}

impl canvas::Program<Message> for EqCurveProgram<'_> {
    type State = Option<usize>;

    fn update(
        &self,
        dragging: &mut Self::State,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        // M3 disabled rule: when EQ is switched off, curve cannot be dragged.
        if !self.eq.enabled {
            *dragging = None;
            return (canvas::event::Status::Ignored, None);
        }
        let w = bounds.width.max(1.0);
        let h = bounds.height.max(1.0);
        let pad_x = 18.0_f32;
        let pad_y = 18.0_f32;
        let plot_w = (w - pad_x * 2.0).max(1.0);
        let plot_h = (h - pad_y * 2.0).max(1.0);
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
        let x_to_freq = |x: f32| -> f64 {
            let t = f64::from(((x - pad_x) / plot_w).clamp(0.0, 1.0));
            (min_log + t * (max_log - min_log)).exp()
        };
        let y_to_db = |y: f32| -> f64 {
            let norm = 1.0 - ((y - pad_y) / plot_h).clamp(0.0, 1.0) * 2.0;
            f64::from(norm * 12.0)
        };

        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    let mut best: Option<(usize, f32)> = None;
                    for (i, n) in self.eq.nodes.iter().enumerate() {
                        let nx = freq_to_x(n.freq_hz);
                        let ny = db_to_y(n.gain_db);
                        let dist = (pos.x - nx).hypot(pos.y - ny);
                        if dist <= 18.0 && best.is_none_or(|(_, bd)| dist < bd) {
                            best = Some((i, dist));
                        }
                    }
                    if let Some((idx, _)) = best {
                        *dragging = Some(idx);
                        return (
                            canvas::event::Status::Captured,
                            Some(Message::SelectEqNode(self.channel_id, idx)),
                        );
                    }
                }
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(idx) = *dragging
                    && let Some(pos) = cursor.position_from(bounds.position())
                {
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::SetEqNodePos(
                            self.channel_id,
                            idx,
                            x_to_freq(pos.x),
                            y_to_db(pos.y),
                        )),
                    );
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if dragging.is_some() =>
            {
                *dragging = None;
                return (canvas::event::Status::Captured, None);
            }
            _ => {}
        }
        (canvas::event::Status::Ignored, None)
    }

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

struct BrandMarkProgram {
    accent: Color,
}

impl canvas::Program<Message> for BrandMarkProgram {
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
        let s = bounds.width.min(bounds.height).max(1.0);
        let u = s / 512.0;

        // Soft Material 3 Expressive squircle badge
        let bg = Path::rounded_rectangle(Point::new(0.0, 0.0), Size::new(s, s), (s * 0.34).into());
        frame.fill(&bg, self.accent);

        let ink = Color::from_rgb8(0x3B, 0x18, 0x00);
        let ink_soft = Color::from_rgba8(0x3B, 0x18, 0x00, 0.24);

        // Three symmetrical M3 Expressive split-track faders with capsule handles
        let channels: [(f32, f32, f32, f32); 3] = [
            // (x, track_top, track_h, handle_y)
            (142.0, 128.0, 256.0, 224.0),
            (234.0, 102.0, 308.0, 160.0),
            (326.0, 128.0, 256.0, 266.0),
        ];
        for (x, top, track_h, hy) in channels {
            let tw = 44.0 * u;
            let track = Path::rounded_rectangle(
                Point::new(x * u, top * u),
                Size::new(tw, track_h * u),
                (tw * 0.5).into(),
            );
            frame.fill(&track, ink_soft);

            let active_top = hy + 34.0;
            let active_h = (top + track_h - active_top).max(16.0);
            let active = Path::rounded_rectangle(
                Point::new(x * u, active_top * u),
                Size::new(tw, active_h * u),
                (tw * 0.5).into(),
            );
            frame.fill(&active, ink);

            let hw = 84.0 * u;
            let hh = 26.0 * u;
            let cx = (x + 22.0) * u;
            let handle = Path::rounded_rectangle(
                Point::new(cx - hw * 0.5, hy * u),
                Size::new(hw, hh),
                (hh * 0.5).into(),
            );
            frame.fill(&handle, ink);
        }

        vec![frame.into_geometry()]
    }
}

/// Generate a crisp 64x64 RGBA window/taskbar icon matching `BrandMarkProgram`.
#[allow(clippy::many_single_char_names)]
fn build_m3_window_icon() -> Option<iced::window::Icon> {
    const N: usize = 64;
    let mut rgba = vec![0u8; N * N * 4];
    let n = N as f32;

    let in_round_rect = |px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32| -> bool {
        let cx = (px - (x + w * 0.5)).abs() - (w * 0.5 - r);
        let cy = (py - (y + h * 0.5)).abs() - (h * 0.5 - r);
        let dx = cx.max(0.0);
        let dy = cy.max(0.0);
        dx.hypot(dy) <= r
    };

    let channels: [(f32, f32, f32, f32); 3] = [
        (17.5, 16.0, 32.0, 28.0),
        (29.0, 12.8, 38.4, 20.0),
        (40.5, 16.0, 32.0, 33.2),
    ];

    for py in 0..N {
        for px in 0..N {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            if !in_round_rect(x, y, 2.0, 2.0, n - 4.0, n - 4.0, 20.5) {
                continue;
            }
            let t = ((x + y) / (2.0 * n)).clamp(0.0, 1.0);
            let mut r = lerp(255.0, 232.0, t);
            let mut g = lerp(164.0, 102.0, t);
            let mut b = lerp(102.0, 8.0, t);

            let mut on_ink = false;
            let mut on_soft = false;
            for (cx, top, th, hy) in channels {
                if in_round_rect(x, y, cx, top, 5.5, th, 2.75) {
                    on_soft = true;
                }
                let active_top = hy + 4.3;
                let active_h = (top + th - active_top).max(2.0);
                if in_round_rect(x, y, cx, active_top, 5.5, active_h, 2.75)
                    || in_round_rect(x, y, cx - 2.5, hy, 10.5, 3.2, 1.6)
                {
                    on_ink = true;
                }
            }
            if on_ink {
                r = 59.0;
                g = 24.0;
                b = 0.0;
            } else if on_soft {
                r = lerp(r, 59.0, 0.24);
                g = lerp(g, 24.0, 0.24);
                b = lerp(b, 0.0, 0.24);
            }

            let idx = (py * N + px) * 4;
            rgba[idx] = r as u8;
            rgba[idx + 1] = g as u8;
            rgba[idx + 2] = b as u8;
            rgba[idx + 3] = 255;
        }
    }

    iced::window::icon::from_rgba(rgba, N as u32, N as u32).ok()
}

fn main() -> iced::Result {
    let Some(_single_instance) = system::acquire_single_instance() else {
        return Ok(());
    };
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
        decorations: false,
        transparent: false,
        icon: build_m3_window_icon(),
        ..Default::default()
    })
    .run()
}
