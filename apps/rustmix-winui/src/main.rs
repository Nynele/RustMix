#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
#![allow(
    dead_code,
    unsafe_code,
    unused_imports,
    unused_variables,
    clippy::assigning_clones,
    clippy::borrow_as_ptr,
    clippy::branches_sharing_code,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::chunks_exact_to_as_chunks,
    clippy::collapsible_if,
    clippy::doc_markdown,
    clippy::drain_collect,
    clippy::if_not_else,
    clippy::imprecise_flops,
    clippy::items_after_statements,
    clippy::manual_is_variant_and,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_const_for_fn,
    clippy::option_if_let_else,
    clippy::or_fun_call,
    clippy::redundant_clone,
    clippy::similar_names,
    clippy::single_match_else,
    clippy::struct_excessive_bools,
    clippy::struct_field_names,
    clippy::suboptimal_flops,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::trivially_copy_pass_by_ref,
    clippy::unsafe_derive_deserialize,
    clippy::useless_let_if_seq,
    clippy::while_float
)]

mod device_manager;
mod updater;
#[path = "../../rustmix/src/virtual_bridge.rs"]
mod virtual_bridge;

use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustmix_audio::{
    AudioBackend, AudioDevice, AudioSession, DefaultEndpointStatus, WasapiThread,
    clean_display_name, is_system_session,
};
use rustmix_core::{
    Channel, ChannelEffects, ChannelId, ChannelKind, ChannelState, ChatMix, EqBand, FilterKind,
    ParametricEq, SpatialMode,
};
use rustmix_dsp::{MicMeters, ParametricEqProcessor, log_frequency_axis};
use rustmix_virtual::{BridgeControlsState, RustMixChannel, VirtualAudioHost};
use serde::{Deserialize, Serialize};
use virtual_bridge::{
    DspHookControls, is_virtual_device, start_virtual_host_deferred_with_controls,
};
use windows_reactor::{
    App, Application, ApplicationContext, ApplicationView, ApplicationViewContext, Border, Button,
    Canvas, Color, Component, ComponentContext, CornerRadius, Ellipse, FontIcon, Grid, GridLength,
    HorizontalAlignment, Image, InputSystemCursorShape, Key, KeyEventInfo, Line, LocalSender, Menu,
    MenuItem, NotifyIcon, Orientation, PointerEventInfo, Rectangle, RoutedCallback, ScreenPoint,
    ScrollBarVisibility, ScrollViewer, Slider, StackPanel, SystemBackdrop, TextAlignment,
    TextBlock, TextBox, TextWrapping, TitleBar, VerticalAlignment, View, ViewContext, VirtualKey,
    WindowTheme, WindowTitleBarHeight, WindowVisuals,
};

const DEFAULT_ACCENT: [u8; 3] = [245, 148, 66];
const ACCENT_PRESETS: [(&str, [u8; 3]); 6] = [
    ("Rust", [245, 148, 66]),
    ("Blue", [0, 120, 212]),
    ("Green", [56, 178, 104]),
    ("Purple", [152, 102, 238]),
    ("Pink", [224, 82, 154]),
    ("Teal", [0, 168, 162]),
];
const EQ_MIN_NODES: usize = 1;
const EQ_MAX_NODES: usize = 12;
const DEFAULT_EQ_6: [(FilterKind, f64, f64); 6] = [
    (FilterKind::LowShelf, 40.0, 0.71),
    (FilterKind::Peaking, 140.0, 1.0),
    (FilterKind::Peaking, 450.0, 1.0),
    (FilterKind::Peaking, 1_400.0, 1.0),
    (FilterKind::Peaking, 4_500.0, 1.0),
    (FilterKind::HighShelf, 12_000.0, 0.71),
];
const EQ_PRESETS: [(&str, [f64; 5]); 6] = [
    ("Flat", [0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Bass Boost", [7.0, 4.5, 0.5, -0.5, 0.0]),
    ("Vocal Clarity", [-2.0, 1.5, 4.5, 3.0, 1.0]),
    ("FPS Footsteps", [-3.0, 0.0, 3.5, 5.5, 2.5]),
    ("Warm", [3.5, 2.5, 0.5, -1.5, -2.5]),
    ("Bright", [-1.0, -0.5, 1.0, 3.5, 5.5]),
];
const LEGACY_EQ_5: [(FilterKind, f64, f64); 5] = [
    (FilterKind::LowShelf, 80.0, 0.7),
    (FilterKind::Peaking, 260.0, 1.0),
    (FilterKind::Peaking, 1_000.0, 1.0),
    (FilterKind::Peaking, 4_000.0, 1.0),
    (FilterKind::HighShelf, 12_000.0, 0.7),
];

fn normalize_preamp_db(preamp_db: f64) -> f64 {
    if preamp_db.is_finite() {
        preamp_db.clamp(-12.0, 12.0)
    } else {
        0.0
    }
}

fn default_eq_nodes() -> Vec<EqNodeState> {
    DEFAULT_EQ_6
        .iter()
        .map(|&(kind, freq_hz, q)| EqNodeState {
            enabled: true,
            kind,
            freq_hz,
            gain_db: 0.0,
            q,
        })
        .collect()
}

fn legacy_eq_nodes(gains: [f64; 5]) -> Vec<EqNodeState> {
    LEGACY_EQ_5
        .iter()
        .enumerate()
        .map(|(i, &(kind, freq_hz, q))| EqNodeState {
            enabled: true,
            kind,
            freq_hz,
            gain_db: if gains[i].is_finite() {
                gains[i].clamp(-12.0, 12.0)
            } else {
                0.0
            },
            q,
        })
        .collect()
}

fn interpolate_legacy_gain(gains: [f64; 5], freq_hz: f64) -> f64 {
    let f_log = freq_hz.ln();
    if f_log <= LEGACY_EQ_5[0].1.ln() {
        return gains[0];
    }
    if f_log >= LEGACY_EQ_5[4].1.ln() {
        return gains[4];
    }
    for s in 0..4 {
        let a = LEGACY_EQ_5[s].1.ln();
        let b = LEGACY_EQ_5[s + 1].1.ln();
        if f_log <= b {
            let t = (f_log - a) / (b - a);
            return (((gains[s + 1] - gains[s]).mul_add(t, gains[s])) * 2.0).round() / 2.0;
        }
    }
    0.0
}

fn preset_5_to_6_gains(gains: [f64; 5]) -> [f64; 6] {
    std::array::from_fn(|i| interpolate_legacy_gain(gains, DEFAULT_EQ_6[i].1))
}

fn match_eq_preset(nodes: &[EqNodeState]) -> Option<usize> {
    if nodes.len() != DEFAULT_EQ_6.len() {
        return None;
    }
    EQ_PRESETS.iter().position(|(_, vals)| {
        let expected = preset_5_to_6_gains(*vals);
        nodes
            .iter()
            .zip(DEFAULT_EQ_6.iter())
            .zip(expected.iter())
            .all(|((n, &(kind, freq_hz, q)), &gain_db)| {
                n.enabled
                    && n.kind == kind
                    && (n.freq_hz - freq_hz).abs() < 0.5
                    && (n.q - q).abs() < 0.01
                    && (n.gain_db - gain_db).abs() < 0.08
            })
    })
}

fn eq_response_frequency_axis(base_points: usize, nodes: &[EqNodeState]) -> Vec<f32> {
    const OFFSETS_BW: [f64; 17] = [
        -3.0, -2.0, -1.5, -1.0, -0.75, -0.5, -0.25, -0.1, 0.0, 0.1, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0,
        3.0,
    ];
    let mut freqs = log_frequency_axis(base_points);
    for node in nodes {
        if !node.enabled {
            continue;
        }
        let fc = node.freq_hz.clamp(20.0, 20_000.0);
        let q = node.q.clamp(0.1, 18.0);
        let fc_ln = fc.ln();
        // Half -3 dB bandwidth in natural-log frequency units for an RBJ biquad.
        let half_bw_ln = (1.0 / (2.0 * q)).asinh();
        for &mult in &OFFSETS_BW {
            let f = (fc_ln + mult * half_bw_ln).exp().clamp(20.0, 20_000.0);
            freqs.push(f as f32);
        }
    }
    freqs.sort_by(f32::total_cmp);
    freqs.dedup_by(|b, a| *a > 0.0 && (*b / *a) <= 1.0001);
    freqs
}

fn format_eq_freq(freq_hz: f64) -> String {
    if freq_hz >= 1_000.0 {
        format!("{:.1} kHz", freq_hz / 1_000.0)
    } else {
        format!("{freq_hz:.0} Hz")
    }
}

fn log_line(msg: &str) {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let dir = base.join("RustMix").join("logs");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("rustmix-winui.log");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{msg}");
    }
}

const CHANNEL_PAGE_PADDING: f64 = 24.0;
const CHANNEL_PAGE_SPACING: f64 = 16.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum ThemeMode {
    System,
    Light,
    #[default]
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum BackdropKind {
    #[default]
    Mica,
    MicaAlt,
    Acrylic,
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct EqV2ChannelState {
    eq_nodes: Vec<EqNodeState>,
    #[serde(default)]
    eq_preamp_db: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct EqV2Sidecar {
    version: u32,
    channels: HashMap<ChannelId, EqV2ChannelState>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct EqNodeState {
    #[serde(default = "default_true_bool")]
    enabled: bool,
    kind: FilterKind,
    freq_hz: f64,
    gain_db: f64,
    q: f64,
}

const fn default_true_bool() -> bool {
    true
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ChannelPageState {
    eq_enabled: bool,
    #[serde(default)]
    eq_gains_db: [f64; 5],
    #[serde(default)]
    eq_nodes: Vec<EqNodeState>,
    #[serde(default)]
    eq_preamp_db: f64,
    spatial_enabled: bool,
    spatial_headphones: bool,
    spatial_immersion: f64,
    spatial_distance: f64,
    #[serde(default)]
    boost_enabled: bool,
    boost_db: f64,
    smart_vol_enabled: bool,
    smart_vol_level: f64,
}

impl ChannelPageState {
    fn normalized_eq_nodes(&self) -> Vec<EqNodeState> {
        // Preserve any saved dynamic node list (1..=12 nodes, including previously saved 12-node configs).
        if !self.eq_nodes.is_empty() {
            let mut nodes = self.eq_nodes.clone();
            nodes.truncate(EQ_MAX_NODES);
            for node in &mut nodes {
                node.freq_hz = node.freq_hz.clamp(20.0, 20_000.0);
                node.gain_db = node.gain_db.clamp(-12.0, 12.0);
                node.q = node.q.clamp(0.1, 18.0);
            }
            return nodes;
        }
        // Migrate legacy 5-band configs retaining their exact filter kind, frequency, and Q.
        legacy_eq_nodes(self.eq_gains_db)
    }

    fn ensure_eq_nodes_mut(&mut self) -> &mut Vec<EqNodeState> {
        if self.eq_nodes.is_empty() || self.eq_nodes.len() > EQ_MAX_NODES {
            self.eq_nodes = self.normalized_eq_nodes();
        }
        &mut self.eq_nodes
    }
}

impl Default for ChannelPageState {
    fn default() -> Self {
        Self {
            eq_enabled: true,
            eq_gains_db: [0.0; 5],
            eq_nodes: default_eq_nodes(),
            eq_preamp_db: 0.0,
            spatial_enabled: false,
            spatial_headphones: true,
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
struct MicPageState {
    ai_nc_enabled: bool,
    ai_nc_strength: f64,
    gate_enabled: bool,
    gate_threshold_db: f64,
    compressor_enabled: bool,
    compressor_level: f64,
}

impl Default for MicPageState {
    fn default() -> Self {
        Self {
            ai_nc_enabled: false,
            ai_nc_strength: 0.65,
            gate_enabled: false,
            gate_threshold_db: -42.0,
            compressor_enabled: false,
            compressor_level: 0.35,
        }
    }
}

const fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct CachedDevice {
    id: String,
    name: String,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Serialize, Deserialize)]
struct WinUiConfig {
    dark_mode: bool,
    #[serde(default)]
    theme_mode: Option<ThemeMode>,
    #[serde(default)]
    backdrop: BackdropKind,
    accent_rgb: [u8; 3],
    #[serde(default)]
    selected_devices: HashMap<ChannelId, String>,
    #[serde(default)]
    cached_playback_devices: Vec<CachedDevice>,
    #[serde(default)]
    cached_capture_devices: Vec<CachedDevice>,
    #[serde(default)]
    assignments: HashMap<String, ChannelId>,
    #[serde(default)]
    channel_volumes: HashMap<ChannelId, f32>,
    #[serde(default)]
    channel_mutes: HashMap<ChannelId, bool>,
    #[serde(default)]
    chat_mix_balance: f32,
    #[serde(default)]
    playback_pages: HashMap<ChannelId, ChannelPageState>,
    #[serde(default)]
    mic_page: MicPageState,
    #[serde(default)]
    start_with_windows: bool,
    #[serde(default)]
    start_in_background: bool,
    #[serde(default = "default_true")]
    minimize_to_tray: bool,
    #[serde(default)]
    cached_playback_names: Vec<String>,
    #[serde(default)]
    cached_capture_names: Vec<String>,
    #[serde(default)]
    update_channel: updater::UpdateChannel,
    #[serde(default = "default_true")]
    check_updates_on_startup: bool,
    #[serde(default)]
    language: AppLanguage,
    #[serde(default)]
    show_debug_status: bool,
    #[serde(default)]
    device_manager: device_manager::DeviceManagerState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum AppLanguage {
    #[default]
    System,
    English,
    Spanish,
}

impl AppLanguage {
    fn resolve(self) -> Self {
        match self {
            Self::System => {
                #[cfg(target_os = "windows")]
                {
                    #[link(name = "kernel32")]
                    unsafe extern "system" {
                        fn GetUserDefaultUILanguage() -> u16;
                    }
                    // Primary LANGID for Spanish is 0x0A.
                    let lang_id = unsafe { GetUserDefaultUILanguage() } & 0x03FF;
                    if lang_id == 0x0A {
                        return Self::Spanish;
                    }
                }
                Self::English
            }
            other => other,
        }
    }

    fn tr(self, en: &'static str, es: &'static str) -> &'static str {
        if self.resolve() == Self::Spanish {
            es
        } else {
            en
        }
    }
}

impl Default for WinUiConfig {
    fn default() -> Self {
        let mut playback_pages = HashMap::new();
        for id in [
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
        ] {
            playback_pages.insert(id, ChannelPageState::default());
        }
        Self {
            dark_mode: true,
            theme_mode: Some(ThemeMode::Dark),
            backdrop: BackdropKind::Mica,
            accent_rgb: DEFAULT_ACCENT,
            selected_devices: HashMap::new(),
            cached_playback_devices: Vec::new(),
            cached_capture_devices: Vec::new(),
            assignments: HashMap::new(),
            channel_volumes: HashMap::new(),
            channel_mutes: HashMap::new(),
            chat_mix_balance: 0.0,
            playback_pages,
            mic_page: MicPageState::default(),
            start_with_windows: false,
            start_in_background: false,
            minimize_to_tray: true,
            cached_playback_names: Vec::new(),
            cached_capture_names: Vec::new(),
            update_channel: updater::UpdateChannel::Stable,
            check_updates_on_startup: true,
            language: AppLanguage::System,
            show_debug_status: false,
            device_manager: device_manager::DeviceManagerState::default(),
        }
    }
}

impl WinUiConfig {
    const fn effective_theme(&self) -> ThemeMode {
        match self.theme_mode {
            Some(mode) => mode,
            None => {
                if self.dark_mode {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                }
            }
        }
    }

    fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        base.join("RustMix").join("winui_config.json")
    }

    fn eq_sidecar_path(config_path: &Path) -> PathBuf {
        config_path.with_file_name("winui_config.eq_v2.json")
    }

    fn write_json_atomic(path: &Path, json: &str) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            if fs::rename(&tmp, path).is_err() {
                let _ = fs::write(path, json);
                let _ = fs::remove_file(&tmp);
            }
        } else {
            let _ = fs::write(path, json);
        }
    }

    fn load() -> Self {
        let path = Self::path();
        let sidecar_path = Self::eq_sidecar_path(&path);
        Self::load_from_paths(&path, &sidecar_path)
    }

    fn load_from_paths(path: &Path, eq_sidecar_path: &Path) -> Self {
        let (mut cfg, restore_eq_v2) = match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<Self>(&raw) {
                Ok(parsed) => (parsed, true),
                Err(err) => {
                    log_line(&format!(
                        "Config parse failed ({err}); preserving backup and using defaults"
                    ));
                    let _ = fs::copy(path, path.with_extension("json.bak"));
                    (Self::default(), false)
                }
            },
            Err(_) => (Self::default(), false),
        };
        // Restore parametric EQ v2 nodes & preamp from sidecar only when
        // winui_config.json existed and parsed cleanly (e.g. an older build
        // rewrote it without those fields during rollback), never resurrecting
        // stale custom nodes after a config delete/reset.
        if restore_eq_v2 && let Ok(raw_sidecar) = fs::read_to_string(eq_sidecar_path) {
            match serde_json::from_str::<EqV2Sidecar>(&raw_sidecar) {
                Ok(sidecar) if sidecar.version == 2 => {
                    for (id, eq_v2) in sidecar.channels {
                        if eq_v2.eq_nodes.is_empty() {
                            continue;
                        }
                        match cfg.playback_pages.entry(id) {
                            std::collections::hash_map::Entry::Occupied(mut occ) => {
                                let page = occ.get_mut();
                                if page.eq_nodes.is_empty() {
                                    page.eq_nodes = eq_v2.eq_nodes;
                                    page.eq_preamp_db = eq_v2.eq_preamp_db;
                                }
                            }
                            std::collections::hash_map::Entry::Vacant(vac) => {
                                vac.insert(ChannelPageState {
                                    eq_nodes: eq_v2.eq_nodes,
                                    eq_preamp_db: eq_v2.eq_preamp_db,
                                    ..ChannelPageState::default()
                                });
                            }
                        }
                    }
                }
                Ok(sidecar) => {
                    log_line(&format!(
                        "Ignoring EQ v2 sidecar with unexpected version {}",
                        sidecar.version
                    ));
                }
                Err(err) => {
                    log_line(&format!("EQ v2 sidecar parse failed ({err}); ignoring"));
                }
            }
        }
        // Clamp legacy high thresholds (e.g. -10 dB) that muted normal speech.
        cfg.mic_page.gate_threshold_db = cfg.mic_page.gate_threshold_db.clamp(-80.0, -20.0);
        cfg.chat_mix_balance = if cfg.chat_mix_balance.is_finite() {
            cfg.chat_mix_balance.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        for vol in cfg.channel_volumes.values_mut() {
            *vol = if vol.is_finite() {
                vol.clamp(0.0, 1.5)
            } else {
                1.0
            };
        }
        for page in cfg.playback_pages.values_mut() {
            page.eq_preamp_db = normalize_preamp_db(page.eq_preamp_db);
        }
        cfg
    }

    fn save(&self) {
        let path = Self::path();
        let sidecar_path = Self::eq_sidecar_path(&path);
        self.save_to_paths(&path, &sidecar_path);
    }

    fn save_to_paths(&self, path: &Path, eq_sidecar_path: &Path) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            Self::write_json_atomic(path, &json);
        }
        let channels: HashMap<ChannelId, EqV2ChannelState> = self
            .playback_pages
            .iter()
            .filter(|(_, page)| !page.eq_nodes.is_empty())
            .map(|(&id, page)| {
                (
                    id,
                    EqV2ChannelState {
                        eq_nodes: page.normalized_eq_nodes(),
                        eq_preamp_db: normalize_preamp_db(page.eq_preamp_db),
                    },
                )
            })
            .collect();
        if !channels.is_empty() {
            let sidecar = EqV2Sidecar {
                version: 2,
                channels,
            };
            if let Ok(json) = serde_json::to_string_pretty(&sidecar) {
                Self::write_json_atomic(eq_sidecar_path, &json);
            }
        } else {
            // Remove stale sidecar when no channels retain v2 EQ nodes so cleared
            // or reset configs cannot resurrect old custom curves on reload.
            let _ = fs::remove_file(eq_sidecar_path);
        }
    }

    fn capture_states(&mut self, states: &[ChannelState]) {
        for st in states {
            self.channel_volumes.entry(st.id).or_insert(st.volume());
            self.channel_mutes.insert(st.id, st.muted);
        }
    }

    fn apply_states(&self, states: &mut [ChannelState]) {
        for st in states {
            if let Some(&vol) = self.channel_volumes.get(&st.id) {
                st.set_volume(vol);
            }
            if let Some(&muted) = self.channel_mutes.get(&st.id) {
                st.muted = muted;
            }
        }
    }
}

const SESSION_HOLD_SECS: u64 = 3;
/// Adaptive UI tick intervals so WinUI 3 animates meters at ~60 fps during
/// audio playback and drops to low overhead while idle or on static pages.
const TICK_ACTIVE_MS: u64 = 33; // ~30 fps smooth dt-interpolated meters (low UI thread load)
const TICK_IDLE_MS: u64 = 450; // ~2.2 Hz when Mixer is silent
const TICK_STATIC_PAGE_MS: u64 = 1500; // 0.67 Hz on Game/Chat/Media/Aux/Settings
const SESSION_POLL_INTERVAL_MS: u64 = 4000;
const METER_ATTACK_TAU_S: f32 = 0.018;
const METER_DECAY_TAU_S: f32 = 0.22;
const PEAK_HOLD_SECS: f32 = 0.65;
const PEAK_DECAY_TAU_S: f32 = 0.45;

#[derive(Clone, Debug)]
struct DragState {
    app_key: String,
    label: String,
    icon_path: Option<String>,
    source: ChannelId,
    target: ChannelId,
    x: f64,
    y: f64,
}

#[derive(Clone, Debug)]
struct DmDragState {
    name: String,
    source_idx: usize,
    target_idx: Option<usize>,
    target_name: Option<String>,
    connector: device_manager::DeviceConnector,
    connected: bool,
    x: f64,
    y: f64,
    start_y: f64,
}

#[derive(Clone, Debug)]
enum Msg {
    Noop,
    Tick,
    Navigate(Option<String>),
    OpenChannel(ChannelId),
    StartDrag {
        app_key: String,
        label: String,
        icon_path: Option<String>,
        source: ChannelId,
        x: f64,
        y: f64,
    },
    MoveDrag {
        x: f64,
        y: f64,
    },
    HoverDragColumn(ChannelId),
    EndDrag(Option<ChannelId>),
    RefreshAudio,
    AutoSetDefaults,
    ChannelVolume {
        id: ChannelId,
        value: f64,
    },
    StartEditVolume(ChannelId),
    VolumeTextChanged {
        id: ChannelId,
        text: String,
    },
    CommitVolumeEdit(ChannelId),
    FaderPointerDown {
        id: ChannelId,
        y: f64,
    },
    FaderPointerMove {
        id: ChannelId,
        y: f64,
        pressed: bool,
    },
    FaderPointerUp,
    EqGraphPointerDown {
        id: ChannelId,
        x: f64,
        y: f64,
        wx: f64,
        wy: f64,
        right_click: bool,
        graph_w: f64,
    },
    EqGraphPointerMove {
        id: ChannelId,
        x: f64,
        y: f64,
        pressed: bool,
        graph_w: f64,
    },
    EqGraphPointerUp,
    AddEqNode {
        id: ChannelId,
        freq_hz: f64,
        gain_db: f64,
    },
    DeleteEqNode {
        id: ChannelId,
        band: usize,
    },
    CloseEqContextMenu,
    DismissEqLimitNotice,
    HoverEqMenuItem(Option<usize>),
    HoverEqPill(Option<usize>),
    ToggleMute(ChannelId),
    SetChatMix(f64),
    ToggleDarkMode(bool),
    SetThemeMode(ThemeMode),
    SetBackdrop(BackdropKind),
    SetAccent([u8; 3]),
    SetAccentChannel {
        channel: usize,
        value: f64,
    },
    SelectDevice {
        id: ChannelId,
        index: usize,
    },
    ToggleEq(ChannelId, bool),
    SelectEqBand(ChannelId, usize),
    ToggleEqBand {
        id: ChannelId,
        band: usize,
        enabled: bool,
    },
    SetEqBand {
        id: ChannelId,
        band: usize,
        db: f64,
    },
    SetEqBandFreq {
        id: ChannelId,
        band: usize,
        freq_hz: f64,
    },
    SetEqBandQ {
        id: ChannelId,
        band: usize,
        q: f64,
    },
    SetEqBandKind {
        id: ChannelId,
        band: usize,
        kind: FilterKind,
    },
    SetEqPreamp(ChannelId, f64),
    ApplyEqPreset(ChannelId, usize),
    ResetEq(ChannelId),
    ToggleSpatial(ChannelId, bool),
    SetSpatialHeadphones(ChannelId, bool),
    SetSpatialImmersion(ChannelId, f64),
    SetSpatialDistance(ChannelId, f64),
    ToggleBoost(ChannelId, bool),
    SetBoostDb(ChannelId, f64),
    ToggleSmartVol(ChannelId, bool),
    SetSmartVolLevel(ChannelId, f64),
    ToggleAiNc(bool),
    SetAiNcStrength(f64),
    ToggleGate(bool),
    SetGateThreshold(f64),
    ToggleCompressor(bool),
    SetCompressorLevel(f64),
    ToggleStartWithWindows(bool),
    ToggleStartInBackground(bool),
    ToggleMinimizeToTray(bool),
    CheckForUpdates,
    SetUpdateChannel(updater::UpdateChannel),
    SetLanguage(AppLanguage),
    ToggleCheckUpdatesOnStartup(bool),
    InstallUpdate,
    DismissUpdate,
    OpenChangelog,
    StartTour,
    TourNext,
    TourBack,
    TourSkip,
    ToggleSidebar,
    ToggleColorWheel,
    ResetAccent,
    ToggleSettingsSection(usize),
    OpenSettingsCategory(Option<SettingsCategory>),
    OpenDeviceManagerForChannel(ChannelId),
    HoverSettingsCategory(Option<SettingsCategory>),
    HoverNav(Option<&'static str>),
    HoverLogo(bool),
    HoverUpdate(bool),
    HoverUpdateDismiss(bool),
    ToggleDebugStatus(bool),
    ToggleAutoSwitchFallback(bool),
    ToggleOnlyConnectedDevices(bool),
    SelectDmChannel(ChannelId),
    ExcludeDevice(String),
    RestoreDevice(String),
    MoveDevicePriority {
        channel: ChannelId,
        name: String,
        delta: isize,
    },
    StartDeviceDrag {
        name: String,
        source_idx: usize,
        connector: device_manager::DeviceConnector,
        connected: bool,
        x: f64,
        y: f64,
    },
    MoveDeviceDrag {
        x: f64,
        y: f64,
    },
    HoverDeviceRow(Option<usize>),
    DropDevicePriority {
        channel: ChannelId,
        target_name: Option<String>,
    },
    EndDeviceDrag,
    ToggleDropdown(DropdownId),
    CloseDropdown,
    HoverDropdownItem(Option<usize>),
    PickDropdownItem {
        id: DropdownId,
        index: usize,
    },
}

#[derive(Clone, Copy, Debug)]
enum EqContextMenu {
    Node {
        id: ChannelId,
        band: usize,
        wx: f64,
        wy: f64,
    },
    Empty {
        id: ChannelId,
        freq_hz: f64,
        gain_db: f64,
        wx: f64,
        wy: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropdownId {
    Device(ChannelId),
    EqPreset(ChannelId),
    EqFilterType(ChannelId),
    Language,
    Theme,
    Backdrop,
    UpdateChannel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsCategory {
    Application,
    System,
    Devices,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Mixer,
    Channel(ChannelId),
    Tutorial,
    Changelog,
    Settings,
}

struct RustMixWinUi {
    shared: Rc<RefCell<SharedAudio>>,
    app_sender: LocalSender<AppMsg>,
    audio: Option<WasapiThread>,
    virtual_host: Option<VirtualAudioHost>,
    dsp: Option<DspHookControls>,
    virtual_status: String,
    status: String,
    channels: Vec<Channel>,
    states: Vec<ChannelState>,
    devices: Vec<AudioDevice>,
    capture_devices: Vec<AudioDevice>,
    cached_playback_names: Vec<String>,
    cached_capture_names: Vec<String>,
    selected_device_idx: HashMap<ChannelId, usize>,
    sessions: Vec<AudioSession>,
    session_hold: HashMap<String, (AudioSession, Instant)>,
    assignments: HashMap<String, ChannelId>,
    routed_pids: HashMap<u32, ChannelId>,
    ring_origin: HashMap<String, ChannelId>,
    mic_waveform: Vec<f32>,
    mic_meters: MicMeters,
    display_peaks: [f32; 6],
    peak_holds: [f32; 6],
    peak_hold_until: [Instant; 6],
    last_meter_tick: Instant,
    frame_time_sum_ms: f64,
    frame_time_samples: u32,
    last_session_poll: Instant,
    drag: Option<DragState>,
    editing_vol: Option<ChannelId>,
    editing_vol_text: String,
    dragging_fader: Option<ChannelId>,
    dragging_eq: Option<(ChannelId, usize)>,
    drag_eq_offset: (f64, f64),
    drag_eq_graph_w: f64,
    selected_eq_band: HashMap<ChannelId, usize>,
    eq_context_menu: Option<EqContextMenu>,
    hovered_eq_menu_item: Option<usize>,
    hovered_eq_pill: Option<usize>,
    eq_limit_notice: Option<ChannelId>,
    chat_mix: ChatMix,
    defaults: DefaultEndpointStatus,
    banner_note: Option<String>,
    pending_auto_defaults_until: Option<Instant>,
    pending_defaults_rx:
        Option<std::sync::mpsc::Receiver<Result<DefaultEndpointStatus, rustmix_audio::AudioError>>>,
    last_defaults_retry: Option<Instant>,
    last_device_auto_check: Instant,
    page: Page,
    pane_open: bool,
    pane_w_anim: f64,
    page_opacity: f64,
    tour_step: Option<usize>,
    show_color_wheel: bool,
    settings_open: [bool; 5],
    settings_category: Option<SettingsCategory>,
    hovered_settings_cat: Option<SettingsCategory>,
    dm_channel: ChannelId,
    dm_drag: Option<DmDragState>,
    dm_hover_row: Option<usize>,
    hovered_nav: Option<&'static str>,
    nav_hover_y: f64,
    nav_hover_target_y: f64,
    nav_hover_alpha: f64,
    hovered_logo: bool,
    hovered_update: bool,
    hovered_update_dismiss: bool,
    open_dropdown: Option<(DropdownId, f64, f64, f64, f64)>,
    hovered_dropdown_item: Option<usize>,
    config: WinUiConfig,
    updater_state: std::sync::Arc<std::sync::Mutex<UpdaterUiState>>,
}

#[derive(Clone, Debug)]
struct UpdaterUiState {
    busy: bool,
    status: String,
    last_checked: String,
    progress_pct: Option<f64>,
    available: Option<updater::AvailableUpdate>,
    dismissed: bool,
}

impl Default for UpdaterUiState {
    fn default() -> Self {
        Self {
            busy: false,
            status: "Ready to check for updates.".to_owned(),
            last_checked: "Never".to_owned(),
            progress_pct: None,
            available: None,
            dismissed: false,
        }
    }
}

fn current_time_label() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let hh = (secs / 3600) % 24;
    let mm = (secs / 60) % 60;
    format!("{hh:02}:{mm:02} UTC")
}

impl RustMixWinUi {
    const fn accent_color(&self) -> Color {
        let [r, g, b] = self.config.accent_rgb;
        Color { a: 255, r, g, b }
    }

    fn spawn_update_check(&self) {
        let channel = self.config.update_channel;
        let st_arc = std::sync::Arc::clone(&self.updater_state);
        if let Ok(mut st) = st_arc.lock() {
            if st.busy {
                return;
            }
            st.busy = true;
            st.progress_pct = Some(15.0);
            st.status = format!("Checking GitHub Releases ({} channel)…", channel.label());
        }
        let _ = std::thread::Builder::new()
            .name("rustmix-update-check".to_owned())
            .spawn(move || {
                let current = env!("CARGO_PKG_VERSION");
                let res = updater::check_for_update(current, channel);
                let checked_at = current_time_label();
                if let Ok(mut st) = st_arc.lock() {
                    st.busy = false;
                    st.progress_pct = None;
                    st.last_checked = checked_at;
                    match res {
                        Ok(Some(info)) => {
                            st.status = format!(
                                "Update available: {} ({} channel, current v{}). Click Download & Install to update.",
                                info.tag,
                                channel.label(),
                                current
                            );
                            st.dismissed = false;
                            st.available = Some(info);
                        }
                        Ok(None) => {
                            st.available = None;
                            st.status = format!(
                                "Up to date (v{}, {} channel).",
                                current,
                                channel.label()
                            );
                        }
                        Err(err) => {
                            st.status = format!("Update check skipped: {err}");
                        }
                    }
                }
            });
    }

    /// Apply Device Manager priority across all channels and rebind the physical WASAPI bridge.
    ///
    /// Runs whenever a device disconnects, reconnects, is excluded/restored, or priority changes.
    fn apply_device_manager_priority_all_channels(&mut self) {
        if !self.config.device_manager.auto_switch_fallback {
            return;
        }
        let live_pb_names: Vec<String> = self.devices.iter().map(|d| d.name.clone()).collect();
        let live_cap_names: Vec<String> = self
            .capture_devices
            .iter()
            .map(|d| d.name.clone())
            .collect();

        for ch in [
            ChannelId::Master,
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
        ] {
            if let Some(best) = self
                .config
                .device_manager
                .resolve_best_device(ch, &live_pb_names)
                && let Some(pos) = self.devices.iter().position(|d| d.name == best)
            {
                let changed = self.selected_device_idx.get(&ch).copied() != Some(pos);
                if changed {
                    self.selected_device_idx.insert(ch, pos);
                    if ch == ChannelId::Master
                        && let Some(dsp) = self.dsp.as_ref()
                    {
                        let dev = &self.devices[pos];
                        let cur_bridge_id = dsp
                            .target_output
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .as_ref()
                            .map(|(id, _)| id.clone());
                        if cur_bridge_id.as_deref() != Some(dev.id.as_str()) {
                            dsp.set_physical_output(dev.id.clone(), dev.name.clone());
                            log_line(&format!(
                                "[device-manager] auto-switched bridge output -> \"{}\"",
                                dev.name
                            ));
                        }
                    } else {
                        log_line(&format!(
                            "[device-manager] auto-switched {ch:?} -> \"{}\"",
                            self.devices[pos].name
                        ));
                    }
                } else if ch == ChannelId::Master
                    && let Some(dsp) = self.dsp.as_ref()
                {
                    let dev = &self.devices[pos];
                    let cur_bridge_id = dsp
                        .target_output
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .as_ref()
                        .map(|(id, _)| id.clone());
                    if cur_bridge_id.as_deref() != Some(dev.id.as_str()) {
                        dsp.set_physical_output(dev.id.clone(), dev.name.clone());
                        log_line(&format!(
                            "[device-manager] rebound bridge output -> \"{}\"",
                            dev.name
                        ));
                    }
                }
            }
        }

        if let Some(best) = self
            .config
            .device_manager
            .resolve_best_device(ChannelId::Mic, &live_cap_names)
            && let Some(pos) = self.capture_devices.iter().position(|d| d.name == best)
        {
            let changed = self.selected_device_idx.get(&ChannelId::Mic).copied() != Some(pos);
            if changed {
                self.selected_device_idx.insert(ChannelId::Mic, pos);
                if let Some(dsp) = self.dsp.as_ref() {
                    let dev = &self.capture_devices[pos];
                    dsp.set_physical_mic(dev.id.clone(), dev.name.clone());
                    log_line(&format!(
                        "[device-manager] auto-switched Mic -> \"{}\"",
                        dev.name
                    ));
                }
            }
        }
    }

    fn refresh_audio(&mut self) {
        let Some(audio) = self.audio.as_ref() else {
            return;
        };

        if let Ok(all_devices) = audio.list_devices() {
            // Keep only real physical outputs in ComboBoxes so virtual RustMix devices
            // never cause routing loops or bloated/glitchy flyout widths.
            let devices: Vec<AudioDevice> = all_devices
                .into_iter()
                .filter(|d| !is_virtual_device(&d.name))
                .collect();
            let preferred_idx = select_preferred_physical_index(&devices);
            for ch in &self.channels {
                if ch.id == ChannelId::Mic {
                    continue;
                }
                if let Some(saved_id) = self.config.selected_devices.get(&ch.id)
                    && let Some(pos) = devices.iter().position(|d| &d.id == saved_id)
                {
                    self.selected_device_idx.insert(ch.id, pos);
                } else if let Some(idx) = preferred_idx {
                    self.selected_device_idx.entry(ch.id).or_insert(idx);
                }
            }
            self.cached_playback_names = devices
                .iter()
                .map(|d| compact_device_name(&d.name).to_string())
                .collect();
            self.config.cached_playback_devices = devices
                .iter()
                .map(|d| CachedDevice {
                    id: d.id.clone(),
                    name: d.name.clone(),
                })
                .collect();
            // Permanently recover from cold-boot fallback: if the user's persisted
            // physical output (e.g. Bluetooth Nothing Headphone (a)) is now present
            // and the bridge fell back to a different device, rebind automatically.
            if let Some(pref_id) = self
                .config
                .selected_devices
                .get(&ChannelId::Master)
                .or_else(|| self.config.selected_devices.get(&ChannelId::Game))
                && let Some(pref_dev) = devices
                    .iter()
                    .find(|d| &d.id == pref_id && !is_virtual_device(&d.name))
                && let Some(dsp) = self.dsp.as_ref()
            {
                let cur_id = dsp
                    .target_output
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .map(|(id, _)| id.clone());
                if cur_id.as_deref() != Some(pref_dev.id.as_str()) {
                    dsp.set_physical_output(pref_dev.id.clone(), pref_dev.name.clone());
                    log_line(&format!(
                        "[bridge] rebound to persisted output \"{}\" (was {:?})",
                        pref_dev.name, cur_id
                    ));
                }
            }
            self.devices = devices;
            let live_playback_names: Vec<String> =
                self.devices.iter().map(|d| d.name.clone()).collect();
            let live_capture_names: Vec<String> = self
                .capture_devices
                .iter()
                .map(|d| d.name.clone())
                .collect();
            self.config
                .device_manager
                .sync_connected_devices(&live_playback_names, &live_capture_names);
            // Also merge ALL Windows endpoint states (incl. disconnected/non-present Bluetooth devices)
            // with bus/interface metadata for accurate Windows-style connector icons.
            let all_pb = rustmix_audio::enumerate_all_endpoints_with_bus(false).unwrap_or_default();
            let all_cap = rustmix_audio::enumerate_all_endpoints_with_bus(true).unwrap_or_default();
            self.config
                .device_manager
                .merge_all_endpoints_with_bus(&all_pb, &all_cap);
            // Auto-switch fallback runs once at the end of refresh_audio() after both
            // playback and capture lists are synced.
        }

        if let Ok(all_capture) = audio.list_capture_devices() {
            let capture: Vec<AudioDevice> = all_capture
                .into_iter()
                .filter(|d| !is_virtual_device(&d.name))
                .collect();
            let preferred_mic = select_preferred_physical_mic_index(&capture);
            if let Some(saved_id) = self.config.selected_devices.get(&ChannelId::Mic)
                && let Some(pos) = capture.iter().position(|d| &d.id == saved_id)
            {
                self.selected_device_idx.insert(ChannelId::Mic, pos);
            } else if let Some(idx) = preferred_mic {
                self.selected_device_idx
                    .entry(ChannelId::Mic)
                    .or_insert(idx);
            }
            self.cached_capture_names = capture
                .iter()
                .map(|d| compact_device_name(&d.name).to_string())
                .collect();
            self.config.cached_capture_devices = capture
                .iter()
                .map(|d| CachedDevice {
                    id: d.id.clone(),
                    name: d.name.clone(),
                })
                .collect();
            if let Some(pref_mic) = self.config.selected_devices.get(&ChannelId::Mic)
                && let Some(mic_dev) = capture
                    .iter()
                    .find(|d| &d.id == pref_mic && !is_virtual_device(&d.name))
                && let Some(dsp) = self.dsp.as_ref()
            {
                let cur_id = dsp
                    .target_mic
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .map(|(id, _)| id.clone());
                if cur_id.as_deref() != Some(mic_dev.id.as_str()) {
                    dsp.set_physical_mic(mic_dev.id.clone(), mic_dev.name.clone());
                    log_line(&format!(
                        "[bridge] rebound to persisted mic \"{}\" (was {:?})",
                        mic_dev.name, cur_id
                    ));
                }
            }
            self.capture_devices = capture;
            let live_playback_names: Vec<String> =
                self.devices.iter().map(|d| d.name.clone()).collect();
            let live_capture_names: Vec<String> = self
                .capture_devices
                .iter()
                .map(|d| d.name.clone())
                .collect();
            self.config
                .device_manager
                .sync_connected_devices(&live_playback_names, &live_capture_names);
            // Also merge ALL Windows endpoint states (incl. disconnected/non-present Bluetooth devices)
            // with bus/interface metadata for accurate Windows-style connector icons.
            let all_pb = rustmix_audio::enumerate_all_endpoints_with_bus(false).unwrap_or_default();
            let all_cap = rustmix_audio::enumerate_all_endpoints_with_bus(true).unwrap_or_default();
            self.config
                .device_manager
                .merge_all_endpoints_with_bus(&all_pb, &all_cap);
        }

        if let Ok(status) = audio.check_rustmix_defaults() {
            self.defaults = status;
            if self.defaults.all_configured() {
                self.banner_note = None;
            }
        }

        self.apply_device_manager_priority_all_channels();
        self.refresh_sessions_only();
    }

    fn refresh_sessions_only(&mut self) {
        let Some(audio) = self.audio.as_ref() else {
            return;
        };
        let Ok(sessions) = audio.list_sessions() else {
            return;
        };
        let now = Instant::now();
        let hold = Duration::from_secs(SESSION_HOLD_SECS);
        let my_pid = std::process::id();
        let mut newly_added_channels: Vec<ChannelId> = Vec::new();

        for s in sessions {
            if s.pid == my_pid || is_system_session(s.pid, &s.app_path, &s.display_name) {
                continue;
            }
            let app_key = clean_display_name(&s.display_name).to_ascii_lowercase();
            let assigned = self
                .config
                .assignments
                .get(&app_key)
                .copied()
                .unwrap_or_else(|| classify_session(&s));
            let is_new = !self.session_hold.contains_key(&s.id);
            let pid = s.pid;
            self.assignments.entry(s.id.clone()).or_insert(assigned);
            self.session_hold.insert(s.id.clone(), (s, now));
            let devices_ready = self
                .virtual_host
                .as_ref()
                .is_some_and(|h| h.attached_count() >= 5);
            if devices_ready
                && self.routed_pids.get(&pid).copied() != Some(assigned)
                && let Some(ep) = virtual_endpoint_name(assigned)
            {
                match audio.route_app_to_channel(pid, ep) {
                    Ok(()) => {
                        self.routed_pids.insert(pid, assigned);
                        log_line(&format!(
                            "Routed app=\"{app_key}\" pid={pid} -> \"{ep}\" ok"
                        ));
                    }
                    Err(err) => {
                        log_line(&format!(
                            "Failed routing app=\"{app_key}\" pid={pid} -> \"{ep}\": {err}"
                        ));
                    }
                }
            }
            if is_new && !newly_added_channels.contains(&assigned) {
                newly_added_channels.push(assigned);
            }
        }

        self.session_hold
            .retain(|_, (_, last_seen)| now.duration_since(*last_seen) <= hold);

        // Deduplicate by cleaned app name so e.g. Discord x3 renders as a single chip.
        let mut by_app: HashMap<String, AudioSession> = HashMap::new();
        for (s, _) in self.session_hold.values() {
            let key = clean_display_name(&s.display_name).to_ascii_lowercase();
            by_app.entry(key).or_insert_with(|| s.clone());
        }
        let mut active: Vec<AudioSession> = by_app.into_values().collect();
        active.sort_by(|a, b| {
            clean_display_name(&a.display_name)
                .to_ascii_lowercase()
                .cmp(&clean_display_name(&b.display_name).to_ascii_lowercase())
        });
        let count = active.len();
        self.sessions = active;
        self.status = format!(
            "WASAPI live · {count} active app{}",
            if count == 1 { "" } else { "s" }
        );
        // Immediately enforce channel volume/mute on newly detected WASAPI sessions.
        for ch_id in newly_added_channels {
            self.apply_channel_audio(ch_id);
        }
    }

    fn apply_channel_audio(&mut self, id: ChannelId) {
        let master_vol = self
            .config
            .channel_volumes
            .get(&ChannelId::Master)
            .copied()
            .or_else(|| {
                self.states
                    .iter()
                    .find(|s| s.id == ChannelId::Master)
                    .map(ChannelState::volume)
            })
            .unwrap_or(1.0_f32)
            .clamp(0.0, 1.5);
        let master_muted = self
            .states
            .iter()
            .find(|s| s.id == ChannelId::Master)
            .is_some_and(|s| s.muted);

        let Some(state) = self.states.iter().find(|s| s.id == id) else {
            return;
        };
        let ch_vol = self
            .config
            .channel_volumes
            .get(&id)
            .copied()
            .unwrap_or_else(|| state.volume())
            .clamp(0.0, 1.5);
        let ch_muted = state.muted;

        if let Some(host) = self.virtual_host.as_ref() {
            let ctrl = host.controls();
            match id {
                ChannelId::Master => {
                    ctrl.set_master_gain(master_vol);
                    ctrl.set_master_mute(master_muted);
                }
                _ => {
                    if let Some(rv) = to_virtual_channel(id) {
                        ctrl.set_channel_gain(rv, ch_vol);
                        ctrl.set_channel_mute(rv, ch_muted);
                    }
                }
            }
        }
        if id == ChannelId::Mic
            && let Some(dsp) = self.dsp.as_ref()
            && let Ok(mut cfg) = dsp.mic_config.lock()
        {
            cfg.muted = ch_muted;
        }

        let Some(audio) = self.audio.as_ref() else {
            return;
        };

        // Apply per-channel volume/mute to EVERY matching WASAPI session in
        // `session_hold` (not just the deduplicated UI chip list) so multi-session
        // apps like Spotify/Discord go truly silent at 0% or Mute.
        let targets: Vec<ChannelId> = if id == ChannelId::Master {
            vec![
                ChannelId::Game,
                ChannelId::Chat,
                ChannelId::Media,
                ChannelId::Aux,
            ]
        } else if matches!(
            id,
            ChannelId::Game | ChannelId::Chat | ChannelId::Media | ChannelId::Aux
        ) {
            vec![id]
        } else {
            return;
        };

        let (game_gain, chat_gain) = self.chat_mix.gains();
        for target_id in targets {
            let Some(st) = self.states.iter().find(|s| s.id == target_id) else {
                continue;
            };
            let mix_gain = match target_id {
                ChannelId::Game => game_gain,
                ChannelId::Chat => chat_gain,
                _ => 1.0,
            };
            let effective_vol = (st.volume() * master_vol * mix_gain).clamp(0.0, 1.0);
            let effective_muted = master_muted || st.muted || effective_vol <= f32::EPSILON;

            for (s, _) in self.session_hold.values_mut() {
                let app_key = clean_display_name(&s.display_name).to_ascii_lowercase();
                let assigned = self
                    .config
                    .assignments
                    .get(&app_key)
                    .copied()
                    .or_else(|| self.assignments.get(&s.id).copied())
                    .unwrap_or_else(|| classify_session(s));
                if assigned != target_id {
                    continue;
                }
                if audio.set_session_volume(&s.id, effective_vol).is_ok() {
                    s.volume = effective_vol;
                }
                if audio.set_session_mute(&s.id, effective_muted).is_ok() {
                    s.muted = effective_muted;
                }
            }
        }
    }
}

fn build_parametric_eq(page: &ChannelPageState) -> ParametricEq {
    let nodes = page.normalized_eq_nodes();
    let mut eq = ParametricEq::flat_12();
    eq.enabled = page.eq_enabled;
    #[allow(clippy::cast_possible_truncation)]
    eq.set_preamp_db(page.eq_preamp_db as f32);
    eq.bands = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            #[allow(clippy::cast_possible_truncation)]
            let mut band = EqBand::new(
                u8::try_from(i + 1).unwrap_or(1),
                n.kind,
                n.freq_hz as f32,
                n.gain_db as f32,
                n.q as f32,
            );
            band.enabled = n.enabled;
            band
        })
        .collect();
    eq
}

fn apply_channel_dsp(dsp: &DspHookControls, config: &WinUiConfig, id: ChannelId) {
    let Some(idx) = channel_dsp_index(id) else {
        return;
    };
    let page = config.playback_pages.get(&id).cloned().unwrap_or_default();

    if let Ok(mut eqs) = dsp.channel_eqs.lock() {
        eqs[idx] = build_parametric_eq(&page);
    }

    if let Ok(mut effects) = dsp.channel_effects.lock() {
        let mut fx = ChannelEffects::default();
        fx.spatial.enabled = page.spatial_enabled;
        fx.spatial.mode = if page.spatial_headphones {
            SpatialMode::Headphone
        } else {
            SpatialMode::Speaker
        };
        #[allow(clippy::cast_possible_truncation)]
        {
            fx.spatial
                .set_tuning(page.spatial_immersion.mul_add(2.0, -1.0) as f32);
            fx.spatial
                .set_distance((page.spatial_distance / 100.0) as f32);
            fx.volume_boost.enabled = page.boost_enabled && page.boost_db > 0.05;
            fx.volume_boost.set_gain_db(page.boost_db as f32);
            fx.smart_volume.enabled = page.smart_vol_enabled;
            fx.smart_volume.set_amount(page.smart_vol_level as f32);
        }
        effects[idx] = fx;
    }
}

impl RustMixWinUi {
    fn sync_channel_dsp(&self, id: ChannelId) {
        if let Some(dsp) = self.dsp.as_ref() {
            apply_channel_dsp(dsp, &self.config, id);
        }
    }

    fn sync_mic_dsp(&self) {
        let Some(dsp) = self.dsp.as_ref() else {
            return;
        };
        if let Ok(mut cfg) = dsp.mic_config.lock() {
            let nc_on = self.config.mic_page.ai_nc_enabled;
            #[allow(clippy::cast_possible_truncation)]
            let nc_strength = self.config.mic_page.ai_nc_strength.clamp(0.0, 1.0) as f32;
            cfg.noise_cancellation.enabled = nc_on;
            cfg.noise_cancellation.intensity = nc_strength;
            // Drive broadband + transient suppression together so the single slider
            // produces an unmistakable real-time reduction in background/keyboard noise.
            cfg.background_reduction.enabled = nc_on;
            cfg.background_reduction.amount = nc_strength;
            cfg.impact_reduction.enabled = nc_on;
            cfg.impact_reduction.amount = nc_strength;

            cfg.noise_gate.enabled = self.config.mic_page.gate_enabled;
            // CRITICAL: disable auto_threshold so the manual Threshold slider actually
            // controls where the gate closes!
            cfg.noise_gate.auto_threshold = false;
            #[allow(clippy::cast_possible_truncation)]
            {
                cfg.noise_gate.threshold_db = self.config.mic_page.gate_threshold_db as f32;
            }
            cfg.noise_gate.range_db = -80.0;
            cfg.noise_gate.hold_ms = 80.0;
            cfg.noise_gate.release_ms = 90.0;

            cfg.compressor.enabled = self.config.mic_page.compressor_enabled;
            #[allow(clippy::cast_possible_truncation)]
            let comp_lvl = self.config.mic_page.compressor_level.clamp(0.0, 1.0) as f32;
            cfg.compressor.ratio = comp_lvl.mul_add(11.0, 1.0); // 1:1 .. 12:1
            cfg.compressor.threshold_db = comp_lvl.mul_add(-32.0, -6.0); // -6 dB .. -38 dB
            // Zero makeup gain so raising compression audibly tames loud peaks instead
            // of boosting them back up.
            cfg.compressor.makeup_gain_db = 0.0;

            if let Some(mic_state) = self.states.iter().find(|s| s.id == ChannelId::Mic) {
                cfg.muted = mic_state.muted;
            }
            log_line(&format!(
                "MicDSP synced: nc={} ({:.0}%), gate={} ({:.0} dB, auto={}), comp={} (ratio {:.1}:1, thr {:.0} dB)",
                cfg.noise_cancellation.enabled,
                cfg.noise_cancellation.intensity * 100.0,
                cfg.noise_gate.enabled,
                cfg.noise_gate.threshold_db,
                cfg.noise_gate.auto_threshold,
                cfg.compressor.enabled,
                cfg.compressor.ratio,
                cfg.compressor.threshold_db
            ));
        }
    }

    fn sync_all_dsp(&self) {
        for id in [
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
        ] {
            self.sync_channel_dsp(id);
        }
        self.sync_mic_dsp();
    }

    fn card_bg(&self) -> Color {
        if self.config.dark_mode {
            Color {
                a: 26,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 185,
                r: 255,
                g: 255,
                b: 255,
            }
        }
    }

    fn card_border(&self) -> Color {
        if self.config.dark_mode {
            Color {
                a: 30,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 34,
                r: 0,
                g: 0,
                b: 0,
            }
        }
    }

    fn subtle_surface(&self) -> Color {
        if self.config.dark_mode {
            Color {
                a: 16,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 14,
                r: 0,
                g: 0,
                b: 0,
            }
        }
    }

    fn muted_text(&self) -> Color {
        if self.config.dark_mode {
            Color {
                a: 185,
                r: 210,
                g: 214,
                b: 222,
            }
        } else {
            Color {
                a: 190,
                r: 68,
                g: 74,
                b: 84,
            }
        }
    }

    fn settings_card(&self, content: View) -> Border {
        Border::new()
            .background(self.card_bg())
            .border_brush(self.card_border())
            .border_thickness(1.0)
            .corner_radius(8.0)
            .padding(16.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(content)
    }

    fn build_infobar(&self, ctx: &ViewContext<Self>) -> View {
        // Show non-blocking startup progress while WASAPI + parallel USB/IP attach run
        let startup_info = self
            .shared
            .borrow()
            .startup
            .lock()
            .ok()
            .filter(|st| st.in_progress)
            .map(|st| (st.stage.clone(), st.started_at.elapsed().as_millis()));
        if let Some((stage, elapsed_ms)) = startup_info {
            let accent = self.accent_color();
            let bar_bg = Color {
                a: if self.config.dark_mode { 40 } else { 26 },
                r: accent.r,
                g: accent.g,
                b: accent.b,
            };
            return Border::new()
                .background(bar_bg)
                .border_brush(accent)
                .border_thickness(1.0)
                .corner_radius(6.0)
                .padding(12.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .content(
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto])
                        .column_spacing(12.0)
                        .children((
                            StackPanel::new()
                                .spacing(2.0)
                                .vertical_alignment(VerticalAlignment::Center)
                                .children((
                                    TextBlock::new()
                                        .text(stage)
                                        .text_wrapping(TextWrapping::Wrap)
                                        .font_size(13.0),
                                    TextBlock::new().text("Window ready — virtual devices attach in parallel without blocking the UI.")
                                        .font_size(11.5)
                                        .opacity(0.78),
                                ))
                                .grid_column(0),
                            TextBlock::new().text(format!("{elapsed_ms} ms"))
                                .font_size(11.5)
                                .opacity(0.75)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(1),
                        )),
                )
                .into();
        }
        let any_rustmix_default = self.defaults.playback_is_rustmix_game
            || self.defaults.capture_is_rustmix_mic
            || self
                .defaults
                .playback_default_name
                .as_deref()
                .is_some_and(|n| n.to_ascii_lowercase().contains("rustmix"))
            || self
                .defaults
                .capture_default_name
                .as_deref()
                .is_some_and(|n| n.to_ascii_lowercase().contains("rustmix"));
        if any_rustmix_default {
            return StackPanel::new().into();
        }
        let mut msg =
            "Set RustMix devices as your default audio devices in Windows sound settings."
                .to_string();
        if let Some(note) = &self.banner_note {
            msg.push(' ');
            msg.push_str(note);
        }
        let bar_bg = if self.config.dark_mode {
            Color {
                a: 42,
                r: 236,
                g: 83,
                b: 86,
            }
        } else {
            Color {
                a: 28,
                r: 236,
                g: 83,
                b: 86,
            }
        };
        let badge = Color {
            a: 255,
            r: 236,
            g: 83,
            b: 86,
        };
        Border::new()
            .background(bar_bg)
            .border_brush(badge)
            .border_thickness(1.0)
            .corner_radius(6.0)
            .padding(12.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(
                Grid::new()
                    .columns([GridLength::Star(1.0), GridLength::Auto])
                    .column_spacing(12.0)
                    .children((
                        TextBlock::new()
                            .text(msg)
                            .text_wrapping(TextWrapping::Wrap)
                            .font_size(13.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(0),
                        Button::new()
                            .content("Click to auto set defaults")
                            .vertical_alignment(VerticalAlignment::Center)
                            .on_click(ctx.message(Msg::AutoSetDefaults))
                            .grid_column(1),
                    )),
            )
            .into()
    }

    #[allow(clippy::too_many_lines)]
    fn build_mixer_page(&self, ctx: &ViewContext<Self>) -> View {
        let playback_names = &self.cached_playback_names;
        let capture_names = &self.cached_capture_names;

        let accent = self.accent_color();
        let col_count = self.channels.len().max(1);

        let columns: Vec<View> = self
            .channels
            .iter()
            .enumerate()
            .map(|(idx, ch)| {
                let state = &self.states[idx];
                let ch_id = ch.id;
                let selected = self.selected_device_idx.get(&ch_id).copied();
                let names = if ch.kind == ChannelKind::Capture {
                    capture_names.clone()
                } else {
                    playback_names.clone()
                };
                let ch_dot_color = match ch_id {
                    ChannelId::Master => accent,
                    ChannelId::Game => Color {
                        a: 255,
                        r: 245,
                        g: 148,
                        b: 66,
                    },
                    ChannelId::Chat => Color {
                        a: 255,
                        r: 88,
                        g: 166,
                        b: 255,
                    },
                    ChannelId::Media => Color {
                        a: 255,
                        r: 72,
                        g: 199,
                        b: 142,
                    },
                    ChannelId::Aux => Color {
                        a: 255,
                        r: 171,
                        g: 125,
                        b: 248,
                    },
                    ChannelId::Mic => Color {
                        a: 255,
                        r: 64,
                        g: 201,
                        b: 198,
                    },
                };

                let apps: Vec<View> = self
                    .sessions
                    .iter()
                    .filter(|s| {
                        let app_key = clean_display_name(&s.display_name).to_ascii_lowercase();
                        let assigned = self
                            .config
                            .assignments
                            .get(&app_key)
                            .copied()
                            .or_else(|| self.assignments.get(&s.id).copied());
                        assigned == Some(ch_id)
                    })
                    .map(|s| {
                        let name = clean_display_name(&s.display_name);
                        let display = if name.is_empty() {
                            format!("PID {}", s.pid)
                        } else {
                            name
                        };
                        let app_key = display.to_ascii_lowercase();
                        let is_dragged_source =
                            self.drag.as_ref().is_some_and(|d| d.app_key == app_key);
                        let label_clone = display.clone();
                        let icon_path = extract_app_icon_ico(&s.app_path);
                        let icon_img = icon_path
                            .as_deref()
                            .and_then(|path| Image::new().source_file(path).ok());
                        let chip_content: View = if let Some(img) = icon_img {
                            StackPanel::new()
                                .orientation(Orientation::Horizontal)
                                .spacing(7.0)
                                .horizontal_alignment(HorizontalAlignment::Left)
                                .vertical_alignment(VerticalAlignment::Center)
                                .children((
                                    img.width(16.0)
                                        .height(16.0)
                                        .vertical_alignment(VerticalAlignment::Center),
                                    TextBlock::new()
                                        .text(display)
                                        .font_size(12.0)
                                        .vertical_alignment(VerticalAlignment::Center),
                                ))
                                .into()
                        } else {
                            TextBlock::new()
                                .text(display)
                                .font_size(12.0)
                                .horizontal_alignment(HorizontalAlignment::Center)
                                .into()
                        };
                        Border::new()
                            .background(if is_dragged_source {
                                self.subtle_surface()
                            } else {
                                self.card_bg()
                            })
                            .border_brush(if is_dragged_source {
                                accent
                            } else {
                                self.card_border()
                            })
                            .border_thickness(1.0)
                            .corner_radius(6.0)
                            .padding(7.0)
                            .opacity(if is_dragged_source { 0.45 } else { 1.0 })
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .on_pointer_pressed(ctx.callback(move |ev: PointerEventInfo| {
                                Msg::StartDrag {
                                    app_key: app_key.clone(),
                                    label: label_clone.clone(),
                                    icon_path: icon_path.clone(),
                                    source: ch_id,
                                    x: ev.window_x,
                                    y: ev.window_y,
                                }
                            }))
                            .content(chip_content)
                            .into()
                    })
                    .collect();

                let apps_content: View = if apps.is_empty() {
                    let lang = self.config.language;
                    let empty = match ch.kind {
                        ChannelKind::Master => lang.tr("Master output bus", "Bus de salida Master"),
                        ChannelKind::Playback => lang.tr("No active apps", "Sin apps activas"),
                        ChannelKind::Capture => lang.tr("No capture input", "Sin entrada"),
                    };
                    TextBlock::new()
                        .text(empty)
                        .font_size(12.0)
                        .foreground(self.muted_text())
                        .horizontal_alignment(HorizontalAlignment::Center)
                        .vertical_alignment(VerticalAlignment::Center)
                        .into()
                } else {
                    StackPanel::new().spacing(4.0).children(apps).into()
                };

                let vol_f32 = self
                    .config
                    .channel_volumes
                    .get(&ch_id)
                    .copied()
                    .unwrap_or_else(|| state.volume())
                    .clamp(0.0, 1.5);
                #[allow(clippy::cast_possible_truncation)]
                let pct = (vol_f32 * 100.0).round() as i32;

                let is_drop_target = self.drag.as_ref().is_some_and(|d| {
                    d.target == ch_id
                        && matches!(
                            ch_id,
                            ChannelId::Game | ChannelId::Chat | ChannelId::Media | ChannelId::Aux
                        )
                });
                let drop_zone_enabled = matches!(
                    ch_id,
                    ChannelId::Game | ChannelId::Chat | ChannelId::Media | ChannelId::Aux
                );

                let meter_slot = match ch_id {
                    ChannelId::Master => 0,
                    ChannelId::Game => 1,
                    ChannelId::Chat => 2,
                    ChannelId::Media => 3,
                    ChannelId::Aux => 4,
                    ChannelId::Mic => 5,
                };
                let meter_peak = if state.muted {
                    0.0
                } else {
                    self.display_peaks
                        .get(meter_slot)
                        .copied()
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0)
                };
                let hold_peak = if state.muted {
                    0.0
                } else {
                    self.peak_holds
                        .get(meter_slot)
                        .copied()
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0)
                };
                let meter_h = current_fader_height();
                let meter_fill_h = (f64::from(meter_peak) * meter_h).clamp(0.0, meter_h);
                let hold_top =
                    ((1.0 - f64::from(hold_peak)) * meter_h - 1.0).clamp(0.0, meter_h - 2.0);
                let meter_color = if meter_peak > 0.88 {
                    Color {
                        a: 255,
                        r: 236,
                        g: 83,
                        b: 86,
                    }
                } else if meter_peak > 0.65 {
                    Color {
                        a: 255,
                        r: 245,
                        g: 184,
                        b: 65,
                    }
                } else {
                    ch_dot_color
                };
                // 100% nominal mark + subtle grey extension zone (100%–150%) on meter rail
                let mut meter_children: Vec<View> = vec![
                    Rectangle::new()
                        .width(8.0)
                        .height(meter_h)
                        .radius_x(4.0)
                        .radius_y(4.0)
                        .fill(self.subtle_surface())
                        .canvas_left(0.0)
                        .canvas_top(0.0)
                        .into(),
                    Rectangle::new()
                        .width(8.0)
                        .height(meter_h * (50.0 / 150.0))
                        .radius_x(4.0)
                        .radius_y(0.0)
                        .fill(Color {
                            a: 48,
                            r: 160,
                            g: 166,
                            b: 178,
                        })
                        .canvas_left(0.0)
                        .canvas_top(0.0)
                        .into(),
                    Rectangle::new()
                        .width(10.0)
                        .height(1.5)
                        .fill(Color {
                            a: 185,
                            r: 220,
                            g: 224,
                            b: 232,
                        })
                        .canvas_left(-1.0)
                        .canvas_top(meter_h * (50.0 / 150.0))
                        .into(),
                ];
                if meter_fill_h > 0.5 {
                    meter_children.push(
                        Rectangle::new()
                            .width(8.0)
                            .height(meter_fill_h.max(2.0))
                            .radius_x(4.0)
                            .radius_y(4.0)
                            .fill(meter_color)
                            .canvas_left(0.0)
                            .canvas_top(meter_h - meter_fill_h.max(2.0))
                            .into(),
                    );
                }
                if hold_peak > 0.02 {
                    meter_children.push(
                        Rectangle::new()
                            .width(8.0)
                            .height(2.0)
                            .radius_x(1.0)
                            .radius_y(1.0)
                            .fill(Color {
                                a: 235,
                                r: 245,
                                g: 247,
                                b: 252,
                            })
                            .canvas_left(0.0)
                            .canvas_top(hold_top)
                            .into(),
                    );
                }
                let meter_bar = Canvas::new()
                    .width(8.0)
                    .height(meter_h)
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_column(1)
                    .children(meter_children);
                let fader_w = 34.0_f64;
                let track_w = 6.0_f64;
                let track_x = (fader_w - track_w) * 0.5;
                let tick_y = fader_y_from_pct(100.0);
                let thumb_y = fader_y_from_pct(f64::from(vol_f32) * 100.0);
                let fill_top = thumb_y.max(tick_y);
                let fill_h = (meter_h - fill_top).max(0.0);
                // Follow the single user-selected accent color everywhere (logo, faders, EQ, tray).
                let blue_fill = accent;
                let boost_zone_bg = Color {
                    a: 95,
                    r: 138,
                    g: 144,
                    b: 158,
                };
                let base_track_bg = Color {
                    a: 55,
                    r: 160,
                    g: 166,
                    b: 178,
                };
                let tick_color = Color {
                    a: 215,
                    r: 225,
                    g: 230,
                    b: 238,
                };
                let mut fader_children: Vec<View> = vec![
                    // Lower 0-100% track
                    Rectangle::new()
                        .width(track_w)
                        .height(meter_h - tick_y)
                        .radius_x(3.0)
                        .radius_y(3.0)
                        .fill(base_track_bg)
                        .canvas_left(track_x)
                        .canvas_top(tick_y)
                        .into(),
                    // Upper 100-150% grey extension zone
                    Rectangle::new()
                        .width(track_w)
                        .height(tick_y)
                        .radius_x(3.0)
                        .radius_y(3.0)
                        .fill(boost_zone_bg)
                        .canvas_left(track_x)
                        .canvas_top(0.0)
                        .into(),
                ];
                if fill_h > 0.5 {
                    fader_children.push(
                        Rectangle::new()
                            .width(track_w)
                            .height(fill_h)
                            .radius_x(3.0)
                            .radius_y(3.0)
                            .fill(blue_fill)
                            .canvas_left(track_x)
                            .canvas_top(fill_top)
                            .into(),
                    );
                }
                // Crisp tick mark at 100%
                fader_children.push(
                    Rectangle::new()
                        .width(18.0)
                        .height(1.5)
                        .fill(tick_color)
                        .canvas_left((fader_w - 18.0) * 0.5)
                        .canvas_top(tick_y - 0.75)
                        .into(),
                );
                // Draggable thumb knob
                let thumb_size = 18.0_f64;
                let thumb_stroke = if f64::from(vol_f32) > 1.005 {
                    Color {
                        a: 255,
                        r: 185,
                        g: 192,
                        b: 205,
                    }
                } else {
                    blue_fill
                };
                fader_children.push(
                    Ellipse::new()
                        .width(thumb_size)
                        .height(thumb_size)
                        .fill(Color {
                            a: 255,
                            r: 245,
                            g: 247,
                            b: 250,
                        })
                        .stroke(thumb_stroke)
                        .stroke_thickness(2.5)
                        .canvas_left((fader_w - thumb_size) * 0.5)
                        .canvas_top((thumb_y - thumb_size * 0.5).clamp(0.0, meter_h - thumb_size))
                        .into(),
                );
                let fader_canvas = Border::new()
                    .background(Color {
                        a: 1,
                        r: 0,
                        g: 0,
                        b: 0,
                    })
                    .width(fader_w)
                    .height(meter_h)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .on_pointer_pressed(ctx.callback(move |ev: PointerEventInfo| {
                        Msg::FaderPointerDown { id: ch_id, y: ev.y }
                    }))
                    .on_pointer_moved(ctx.callback(move |ev: PointerEventInfo| {
                        Msg::FaderPointerMove {
                            id: ch_id,
                            y: ev.y,
                            pressed: ev.is_left_button_pressed,
                        }
                    }))
                    .on_pointer_released(ctx.callback(|_: PointerEventInfo| Msg::FaderPointerUp))
                    .grid_column(0)
                    .content(
                        Canvas::new()
                            .width(fader_w)
                            .height(meter_h)
                            .children(fader_children),
                    );
                let fader_row = Grid::new()
                    .columns([GridLength::Auto, GridLength::Auto])
                    .column_spacing(10.0)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_row(2)
                    .children((fader_canvas, meter_bar));

                Border::new()
                    .background(self.card_bg())
                    .border_brush(if is_drop_target {
                        accent
                    } else {
                        self.card_border()
                    })
                    .border_thickness(if is_drop_target { 2.0 } else { 1.0 })
                    .corner_radius(8.0)
                    .padding(10.0)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .vertical_alignment(VerticalAlignment::Stretch)
                    .grid_column(i32::try_from(idx).unwrap_or(0))
                    .on_pointer_entered(ctx.callback(move |_ev: PointerEventInfo| {
                        if drop_zone_enabled {
                            Msg::HoverDragColumn(ch_id)
                        } else {
                            Msg::Noop
                        }
                    }))
                    .on_pointer_released(ctx.callback(move |_ev: PointerEventInfo| {
                        Msg::EndDrag(drop_zone_enabled.then_some(ch_id))
                    }))
                    .content(
                        Grid::new()
                            .rows([
                                GridLength::Auto,
                                GridLength::Auto,
                                GridLength::Star(1.0),
                                GridLength::Auto,
                                GridLength::Auto,
                                GridLength::Auto,
                                GridLength::Pixel(86.0),
                            ])
                            .row_spacing(6.0)
                            .children((
                                Grid::new()
                                    .columns([GridLength::Star(1.0), GridLength::Auto])
                                    .grid_row(0)
                                    .children((
                                        Border::new()
                                            .corner_radius(5.0)
                                            .padding(4.0)
                                            .background(Color {
                                                a: 1,
                                                r: 0,
                                                g: 0,
                                                b: 0,
                                            })
                                            .horizontal_alignment(HorizontalAlignment::Left)
                                            .vertical_alignment(VerticalAlignment::Center)
                                            .on_pointer_pressed(ctx.callback(
                                                move |_: PointerEventInfo| Msg::OpenChannel(ch_id),
                                            ))
                                            .content(
                                                StackPanel::new()
                                                    .orientation(Orientation::Horizontal)
                                                    .spacing(7.0)
                                                    .vertical_alignment(VerticalAlignment::Center)
                                                    .children((
                                                        FontIcon::new()
                                                            .glyph(match ch_id {
                                                                ChannelId::Master => "\u{E9E9}",
                                                                ChannelId::Game => "\u{E767}",
                                                                ChannelId::Chat => "\u{E8BD}",
                                                                ChannelId::Media => "\u{E768}",
                                                                ChannelId::Aux => "\u{E71C}",
                                                                ChannelId::Mic => "\u{E720}",
                                                            })
                                                            .font_size(14.0)
                                                            .foreground(if state.muted {
                                                                Color {
                                                                    a: 255,
                                                                    r: 236,
                                                                    g: 83,
                                                                    b: 86,
                                                                }
                                                            } else {
                                                                ch_dot_color
                                                            })
                                                            .vertical_alignment(
                                                                VerticalAlignment::Center,
                                                            ),
                                                        TextBlock::new()
                                                            .text(match ch_id {
                                                                ChannelId::Master => "Master",
                                                                ChannelId::Game => self
                                                                    .config
                                                                    .language
                                                                    .tr("Game", "Juego"),
                                                                ChannelId::Chat => "Chat",
                                                                ChannelId::Media => self
                                                                    .config
                                                                    .language
                                                                    .tr("Media", "Multimedia"),
                                                                ChannelId::Aux => "Aux",
                                                                ChannelId::Mic => self
                                                                    .config
                                                                    .language
                                                                    .tr("Mic", "Micrófono"),
                                                            })
                                                            .font_size(14.0)
                                                            .vertical_alignment(
                                                                VerticalAlignment::Center,
                                                            ),
                                                    )),
                                            )
                                            .grid_column(0),
                                        Ellipse::new()
                                            .width(8.0)
                                            .height(8.0)
                                            .fill(if state.muted {
                                                Color {
                                                    a: 255,
                                                    r: 236,
                                                    g: 83,
                                                    b: 86,
                                                }
                                            } else {
                                                ch_dot_color
                                            })
                                            .vertical_alignment(VerticalAlignment::Center)
                                            .grid_column(1),
                                    )),
                                self.build_accent_dropdown(
                                    DropdownId::Device(ch_id),
                                    Some(self.config.language.tr("Device", "Dispositivo")),
                                    selected
                                        .and_then(|i| names.get(i).map(String::as_str))
                                        .unwrap_or(""),
                                    self.config
                                        .language
                                        .tr("Select device", "Elegir dispositivo"),
                                    true,
                                    ctx,
                                )
                                .grid_row(1),
                                fader_row,
                                Grid::new()
                                    .columns([
                                        GridLength::Pixel(64.0),
                                        GridLength::Star(1.0),
                                        GridLength::Auto,
                                    ])
                                    .column_spacing(6.0)
                                    .height(32.0)
                                    .grid_row(3)
                                    .children((
                                        if self.editing_vol == Some(ch_id) {
                                            View::from(
                                                TextBox::new()
                                                    .text(self.editing_vol_text.as_str())
                                                    .placeholder_text("0-150")
                                                    .width(64.0)
                                                    .max_width(64.0)
                                                    .height(30.0)
                                                    .text_alignment(TextAlignment::Center)
                                                    .vertical_alignment(VerticalAlignment::Center)
                                                    .grid_column(0)
                                                    .on_text_changed(ctx.callback(
                                                        move |text: Rc<str>| {
                                                            Msg::VolumeTextChanged {
                                                                id: ch_id,
                                                                text: text.to_string(),
                                                            }
                                                        },
                                                    )),
                                            )
                                        } else {
                                            Border::new()
                                                .background(Color {
                                                    a: 1,
                                                    r: 0,
                                                    g: 0,
                                                    b: 0,
                                                })
                                                .corner_radius(4.0)
                                                .padding(2.0)
                                                .horizontal_alignment(HorizontalAlignment::Left)
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .on_pointer_pressed(ctx.callback(
                                                    move |_: PointerEventInfo| {
                                                        Msg::StartEditVolume(ch_id)
                                                    },
                                                ))
                                                .content(
                                                    TextBlock::new()
                                                        .text(format!("{pct}%"))
                                                        .font_size(15.0)
                                                        .foreground(if pct > 100 {
                                                            accent
                                                        } else if self.config.dark_mode {
                                                            Color {
                                                                a: 255,
                                                                r: 242,
                                                                g: 244,
                                                                b: 248,
                                                            }
                                                        } else {
                                                            Color {
                                                                a: 255,
                                                                r: 24,
                                                                g: 26,
                                                                b: 32,
                                                            }
                                                        }),
                                                )
                                                .grid_column(0)
                                                .into()
                                        },
                                        Button::new()
                                            .content(if state.muted {
                                                self.config.language.tr("Muted", "Silenciado")
                                            } else {
                                                self.config.language.tr("Mute", "Silenciar")
                                            })
                                            .vertical_alignment(VerticalAlignment::Center)
                                            .on_click(ctx.message(Msg::ToggleMute(ch_id)))
                                            .grid_column(2),
                                    )),
                                Rectangle::new()
                                    .height(1.0)
                                    .fill(self.card_border())
                                    .horizontal_alignment(HorizontalAlignment::Stretch)
                                    .grid_row(4),
                                TextBlock::new()
                                    .text(
                                        self.config.language.tr("Assigned apps", "Apps asignadas"),
                                    )
                                    .font_size(11.0)
                                    .foreground(self.muted_text())
                                    .grid_row(5),
                                Border::new()
                                    .background(self.subtle_surface())
                                    .corner_radius(6.0)
                                    .padding(6.0)
                                    .horizontal_alignment(HorizontalAlignment::Stretch)
                                    .vertical_alignment(VerticalAlignment::Stretch)
                                    .grid_row(6)
                                    .content(apps_content),
                            )),
                    )
                    .into()
            })
            .collect();

        let status_summary = format!("{} · {}", self.status, self.virtual_status);

        let mixer_root = Border::new()
            .padding(20.0)
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .on_pointer_moved(ctx.callback(|ev: PointerEventInfo| Msg::MoveDrag {
                x: ev.window_x,
                y: ev.window_y,
            }))
            .on_pointer_released(ctx.callback(|_ev: PointerEventInfo| Msg::EndDrag(None)))
            .content(
                Grid::new()
                    .rows([GridLength::Auto, GridLength::Auto, GridLength::Star(1.0)])
                    .row_spacing(12.0)
                    .children((
                        {
                            let debug_text: View = if self.config.show_debug_status {
                                TextBlock::new()
                                    .text(status_summary)
                                    .font_size(12.0)
                                    .foreground(self.muted_text())
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .into()
                            } else {
                                Rectangle::new().width(0.0).height(0.0).into()
                            };
                            let refresh_btn = Border::new()
                                .width(32.0)
                                .height(32.0)
                                .corner_radius(6.0)
                                .background(if self.config.effective_theme() != ThemeMode::Light {
                                    Color {
                                        a: 26,
                                        r: 255,
                                        g: 255,
                                        b: 255,
                                    }
                                } else {
                                    Color {
                                        a: 20,
                                        r: 0,
                                        g: 0,
                                        b: 0,
                                    }
                                })
                                .border_brush(self.card_border())
                                .border_thickness(1.0)
                                .vertical_alignment(VerticalAlignment::Center)
                                .pointer_cursor(InputSystemCursorShape::Arrow)
                                .on_pointer_pressed(
                                    ctx.callback(|_: PointerEventInfo| Msg::RefreshAudio),
                                )
                                .content(
                                    FontIcon::new()
                                        .glyph("\u{E72C}")
                                        .font_size(14.0)
                                        .foreground(
                                            if self.config.effective_theme() != ThemeMode::Light {
                                                Color {
                                                    a: 255,
                                                    r: 235,
                                                    g: 238,
                                                    b: 245,
                                                }
                                            } else {
                                                Color {
                                                    a: 255,
                                                    r: 30,
                                                    g: 34,
                                                    b: 42,
                                                }
                                            },
                                        )
                                        .horizontal_alignment(HorizontalAlignment::Center)
                                        .vertical_alignment(VerticalAlignment::Center),
                                );
                            Grid::new()
                                .columns([
                                    GridLength::Auto,
                                    GridLength::Star(1.0),
                                    GridLength::Auto,
                                ])
                                .column_spacing(12.0)
                                .grid_row(0)
                                .children((
                                    StackPanel::new()
                                        .orientation(Orientation::Horizontal)
                                        .spacing(12.0)
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .grid_column(0)
                                        .children(
                                            (TextBlock::new().text("Mixer").font_size(26.0),),
                                        ),
                                    StackPanel::new()
                                        .orientation(Orientation::Horizontal)
                                        .spacing(10.0)
                                        .horizontal_alignment(HorizontalAlignment::Right)
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .grid_column(1)
                                        .children((debug_text,)),
                                    refresh_btn.grid_column(2),
                                ))
                        },
                        StackPanel::new()
                            .grid_row(1)
                            .children((self.build_infobar(ctx),)),
                        Grid::new()
                            .columns(vec![GridLength::Star(1.0); col_count])
                            .column_spacing(10.0)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .vertical_alignment(VerticalAlignment::Stretch)
                            .grid_row(2)
                            .children(columns),
                    )),
            );

        if let Some(drag) = &self.drag {
            let offset_x = if self.pane_open { 270.0 } else { 122.0 };
            let ghost_left = (drag.x - offset_x).max(0.0);
            let ghost_top = (drag.y - 20.0).max(0.0);
            let ghost_inner: View = if let Some(img) = drag
                .icon_path
                .as_deref()
                .and_then(|p| Image::new().source_file(p).ok())
            {
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(8.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        img.width(16.0)
                            .height(16.0)
                            .vertical_alignment(VerticalAlignment::Center),
                        TextBlock::new()
                            .text(&drag.label)
                            .font_size(12.5)
                            .foreground(Color {
                                a: 255,
                                r: 244,
                                g: 246,
                                b: 250,
                            })
                            .vertical_alignment(VerticalAlignment::Center),
                    ))
                    .into()
            } else {
                TextBlock::new()
                    .text(&drag.label)
                    .font_size(12.5)
                    .foreground(Color {
                        a: 255,
                        r: 244,
                        g: 246,
                        b: 250,
                    })
                    .into()
            };
            let ghost = Border::new()
                .background(Color {
                    a: 240,
                    r: 30,
                    g: 32,
                    b: 40,
                })
                .border_brush(accent)
                .border_thickness(1.5)
                .corner_radius(8.0)
                .padding(9.0)
                .opacity(0.96)
                .is_hit_test_visible(false)
                .canvas_left(ghost_left)
                .canvas_top(ghost_top)
                .content(ghost_inner);
            let overlay = Canvas::new()
                .is_hit_test_visible(false)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .vertical_alignment(VerticalAlignment::Stretch)
                .children((ghost,));
            Grid::new().children((mixer_root, overlay)).into()
        } else {
            mixer_root.into()
        }
    }

    #[allow(clippy::too_many_lines)]
    fn build_playback_page(&self, id: ChannelId, ctx: &ViewContext<Self>) -> View {
        let title = match id {
            ChannelId::Master => "Master",
            ChannelId::Game => "Game",
            ChannelId::Chat => "Chat",
            ChannelId::Media => "Media",
            ChannelId::Aux => "Aux",
            ChannelId::Mic => "Mic",
        };
        let page = self
            .config
            .playback_pages
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let accent = self.accent_color();

        let graph_w = current_eq_graph_width(self.pane_open);
        let nodes = page.normalized_eq_nodes();
        let node_count = nodes.len();
        let selected_band = self
            .selected_eq_band
            .get(&id)
            .copied()
            .unwrap_or(0)
            .min(node_count.saturating_sub(1));
        let sel_node = &nodes[selected_band];
        let sel_uses_gain = sel_node.kind.uses_gain();
        let sel_kind_idx = FilterKind::ALL.iter().position(|&k| k == sel_node.kind);
        let at_max_nodes = node_count >= EQ_MAX_NODES;
        let show_limit_notice = self.eq_limit_notice == Some(id) && at_max_nodes;

        let eq_band_pills: Vec<View> = nodes
            .iter()
            .enumerate()
            .map(|(idx, node)| {
                let is_sel = idx == selected_band;
                let is_hov = self.hovered_eq_pill == Some(idx);
                let pill_bg = if is_sel {
                    accent
                } else if is_hov {
                    Color {
                        a: if self.config.dark_mode { 46 } else { 32 },
                        r: accent.r,
                        g: accent.g,
                        b: accent.b,
                    }
                } else if !node.enabled {
                    Color {
                        a: if self.config.dark_mode { 8 } else { 10 },
                        r: 128,
                        g: 132,
                        b: 144,
                    }
                } else {
                    Color {
                        a: if self.config.dark_mode { 22 } else { 16 },
                        r: 165,
                        g: 172,
                        b: 188,
                    }
                };
                let pill_border = if is_sel || is_hov {
                    accent
                } else if !node.enabled {
                    Color {
                        a: 26,
                        r: 140,
                        g: 145,
                        b: 160,
                    }
                } else {
                    Color {
                        a: 42,
                        r: 180,
                        g: 186,
                        b: 200,
                    }
                };
                let pill_fg = if is_sel {
                    Color {
                        a: 255,
                        r: 18,
                        g: 18,
                        b: 20,
                    }
                } else if node.enabled {
                    if self.config.dark_mode {
                        Color {
                            a: 255,
                            r: 238,
                            g: 240,
                            b: 245,
                        }
                    } else {
                        Color {
                            a: 255,
                            r: 24,
                            g: 26,
                            b: 32,
                        }
                    }
                } else {
                    self.muted_text()
                };
                Border::new()
                    .background(pill_bg)
                    .border_brush(pill_border)
                    .border_thickness(1.0)
                    .corner_radius(6.0)
                    .padding(6.0)
                    .pointer_cursor(InputSystemCursorShape::Arrow)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .on_pointer_entered(
                        ctx.callback(move |_: PointerEventInfo| Msg::HoverEqPill(Some(idx))),
                    )
                    .on_pointer_exited(ctx.callback(|_: PointerEventInfo| Msg::HoverEqPill(None)))
                    .on_pointer_pressed(
                        ctx.callback(move |_: PointerEventInfo| Msg::SelectEqBand(id, idx)),
                    )
                    .content(
                        StackPanel::new()
                            .spacing(1.0)
                            .horizontal_alignment(HorizontalAlignment::Center)
                            .children((
                                TextBlock::new()
                                    .text(format!("{} · {}", idx + 1, node.kind.short_label()))
                                    .font_size(11.0)
                                    .foreground(pill_fg)
                                    .horizontal_alignment(HorizontalAlignment::Center),
                                TextBlock::new()
                                    .text(format_eq_freq(node.freq_hz))
                                    .font_size(9.5)
                                    .foreground(if is_sel {
                                        Color {
                                            a: 215,
                                            r: 20,
                                            g: 20,
                                            b: 24,
                                        }
                                    } else {
                                        self.muted_text()
                                    })
                                    .horizontal_alignment(HorizontalAlignment::Center),
                            )),
                    )
                    .grid_column(i32::try_from(idx).unwrap_or(0))
                    .into()
            })
            .collect();
        let slider_track_w = ((graph_w - 64.0) / 4.0 - 16.0).clamp(96.0, 260.0);

        let eq_card = self.settings_card(
            StackPanel::new()
                .spacing(12.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    Grid::new()
                        .columns([
                            GridLength::Star(1.0),
                            GridLength::Auto,
                            GridLength::Auto,
                            GridLength::Auto,
                        ])
                        .column_spacing(12.0)
                        .children((
                            StackPanel::new().spacing(2.0).grid_column(0).children((
                                TextBlock::new()
                                    .text(format!("Parametric EQ ({node_count}/{EQ_MAX_NODES})"))
                                    .font_size(16.0),
                                TextBlock::new()
                                    .text(if at_max_nodes {
                                        "Max 12 nodes reached · Right-click a node to disable or delete"
                                    } else {
                                        "Left-drag to move · Right-click empty area to add · Right-click node to edit"
                                    })
                                    .font_size(12.0)
                                    .foreground(if show_limit_notice {
                                        accent
                                    } else {
                                        self.muted_text()
                                    }),
                            )),
                            {
                                let eq_sel = match_eq_preset(&nodes);
                                let eq_label = eq_sel.map_or("", |idx| EQ_PRESETS[idx].0);
                                self.build_accent_dropdown(
                                    DropdownId::EqPreset(id),
                                    None,
                                    eq_label,
                                    "Preset",
                                    page.eq_enabled,
                                    ctx,
                                )
                                .width(148.0)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(1)
                            },
                            self.build_accent_toggle(
                                None,
                                page.eq_enabled,
                                true,
                                "On",
                                "Off",
                                Msg::ToggleEq(id, !page.eq_enabled),
                                ctx,
                            )
                            .grid_column(2),
                            Button::new()
                                .content("Reset")
                                .is_enabled(page.eq_enabled)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_click(ctx.message(Msg::ResetEq(id)))
                                .grid_column(3),
                        )),
                    Border::new()
                        .background(self.subtle_surface())
                        .corner_radius(8.0)
                        .padding(14.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .content(
                            StackPanel::new()
                                .spacing(10.0)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .children((
                                    draw_eq_bars(
                                        id,
                                        &nodes,
                                        selected_band,
                                        page.eq_preamp_db,
                                        page.eq_enabled,
                                        graph_w,
                                        accent,
                                        ctx,
                                    ),
                                    Grid::new()
                                        .columns([GridLength::Star(1.0), GridLength::Auto])
                                        .width(graph_w)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .children((
                                            TextBlock::new()
                                                .text("NODES")
                                                .font_size(10.5)
                                                .foreground(self.muted_text())
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .grid_column(0),
                                            Border::new()
                                                .background(Color {
                                                    a: if at_max_nodes { 42 } else { 20 },
                                                    r: if at_max_nodes { accent.r } else { 160 },
                                                    g: if at_max_nodes { accent.g } else { 168 },
                                                    b: if at_max_nodes { accent.b } else { 184 },
                                                })
                                                .corner_radius(11.0)
                                                .min_width(56.0)
                                                .height(22.0)
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .grid_column(1)
                                                .content(
                                                    TextBlock::new()
                                                        .text(format!(
                                                            "{node_count} / {EQ_MAX_NODES}"
                                                        ))
                                                        .font_size(10.5)
                                                        .text_alignment(TextAlignment::Center)
                                                        .horizontal_alignment(
                                                            HorizontalAlignment::Center,
                                                        )
                                                        .vertical_alignment(
                                                            VerticalAlignment::Center,
                                                        )
                                                        .foreground(if at_max_nodes {
                                                            accent
                                                        } else {
                                                            self.muted_text()
                                                        }),
                                                ),
                                        )),
                                    Grid::new()
                                        .columns(vec![GridLength::Star(1.0); node_count])
                                        .column_spacing(6.0)
                                        .width(graph_w)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .children(eq_band_pills),
                                    if show_limit_notice {
                                        View::from(
                                            Border::new()
                                                .background(Color {
                                                    a: 36,
                                                    r: accent.r,
                                                    g: accent.g,
                                                    b: accent.b,
                                                })
                                                .border_brush(accent)
                                                .border_thickness(1.0)
                                                .corner_radius(6.0)
                                                .padding(8.0)
                                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                                .content(
                                                    Grid::new()
                                                        .columns([
                                                            GridLength::Star(1.0),
                                                            GridLength::Auto,
                                                        ])
                                                        .children((
                                                            TextBlock::new()
                                                                .text("Maximum of 12 EQ nodes reached. Right-click an existing node to delete one before adding another.")
                                                                .font_size(12.0)
                                                                .vertical_alignment(VerticalAlignment::Center)
                                                                .grid_column(0),
                                                            Button::new()
                                                                .content("Dismiss")
                                                                .on_click(ctx.message(Msg::DismissEqLimitNotice))
                                                                .grid_column(1),
                                                        )),
                                                ),
                                        )
                                    } else {
                                        View::from(Rectangle::new().height(0.0).width(0.0))
                                    },
                                )),
                        ),
                    Border::new()
                        .background(self.subtle_surface())
                        .corner_radius(8.0)
                        .padding(14.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .content(
                            StackPanel::new()
                                .spacing(14.0)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .children((
                                    // Row 1: Node identity + enable toggle + filter type + delete action
                                    Grid::new()
                                        .columns([
                                            GridLength::Auto,
                                            GridLength::Auto,
                                            GridLength::Auto,
                                            GridLength::Star(1.0),
                                            GridLength::Auto,
                                        ])
                                        .column_spacing(14.0)
                                        .children((
                                            StackPanel::new()
                                                .orientation(Orientation::Horizontal)
                                                .spacing(8.0)
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .grid_column(0)
                                                .children((
                                                    Border::new()
                                                        .background(Color {
                                                            a: if sel_node.enabled { 46 } else { 20 },
                                                            r: accent.r,
                                                            g: accent.g,
                                                            b: accent.b,
                                                        })
                                                        .corner_radius(6.0)
                                                        .padding(6.0)
                                                        .content(
                                                            TextBlock::new()
                                                                .text(format!(
                                                                    "Node {}",
                                                                    selected_band + 1
                                                                ))
                                                                .font_size(12.5)
                                                                .foreground(if sel_node.enabled {
                                                                    accent
                                                                } else {
                                                                    self.muted_text()
                                                                }),
                                                        ),
                                                    TextBlock::new()
                                                        .text(if sel_node.enabled {
                                                            format!(
                                                                "{} · Q {:.2}",
                                                                format_eq_freq(sel_node.freq_hz),
                                                                sel_node.q
                                                            )
                                                        } else {
                                                            "Bypassed".to_string()
                                                        })
                                                        .font_size(12.0)
                                                        .foreground(self.muted_text())
                                                        .vertical_alignment(
                                                            VerticalAlignment::Center,
                                                        ),
                                                )),
                                            StackPanel::new()
                                                .orientation(Orientation::Horizontal)
                                                .spacing(8.0)
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .grid_column(1)
                                                .children((
                                                    self.build_accent_toggle(
                                                        None,
                                                        sel_node.enabled,
                                                        page.eq_enabled,
                                                        "On",
                                                        "Off",
                                                        Msg::ToggleEqBand {
                                                            id,
                                                            band: selected_band,
                                                            enabled: !sel_node.enabled,
                                                        },
                                                        ctx,
                                                    ),
                                                )),
                                            StackPanel::new()
                                                .orientation(Orientation::Horizontal)
                                                .spacing(8.0)
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .grid_column(2)
                                                .children((
                                                    TextBlock::new()
                                                        .text("Filter")
                                                        .font_size(11.5)
                                                        .foreground(self.muted_text())
                                                        .vertical_alignment(
                                                            VerticalAlignment::Center,
                                                        ),
                                                    self.build_accent_dropdown(
                                                        DropdownId::EqFilterType(id),
                                                        None,
                                                        sel_kind_idx.map_or("Peaking", |i| {
                                                            FilterKind::ALL[i].label()
                                                        }),
                                                        "Filter",
                                                        page.eq_enabled,
                                                        ctx,
                                                    )
                                                    .width(136.0),
                                                )),
                                            Rectangle::new()
                                                .width(0.0)
                                                .height(0.0)
                                                .grid_column(3),
                                            Button::new()
                                                .content("Delete node")
                                                .is_enabled(
                                                    page.eq_enabled && node_count > EQ_MIN_NODES,
                                                )
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .on_click(ctx.message(Msg::DeleteEqNode {
                                                    id,
                                                    band: selected_band,
                                                }))
                                                .grid_column(4),
                                        )),
                                    // Row 2: Full-width responsive parameter sliders (node Freq/Gain/Q | global Preamp)
                                    Grid::new()
                                        .columns([
                                            GridLength::Star(1.0),
                                            GridLength::Star(1.0),
                                            GridLength::Star(1.0),
                                            GridLength::Pixel(1.0),
                                            GridLength::Star(1.0),
                                        ])
                                        .column_spacing(16.0)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .children((
                                            StackPanel::new().grid_column(0).children((
                                                self.build_accent_slider(
                                                    format!(
                                                        "Frequency  ·  {}",
                                                        format_eq_freq(sel_node.freq_hz)
                                                    ),
                                                    sel_node.freq_hz.ln(),
                                                    20.0_f64.ln(),
                                                    20_000.0_f64.ln(),
                                                    slider_track_w,
                                                    page.eq_enabled,
                                                    move |v| Msg::SetEqBandFreq {
                                                        id,
                                                        band: selected_band,
                                                        freq_hz: v.exp(),
                                                    },
                                                    ctx,
                                                ),
                                            )),
                                            StackPanel::new().grid_column(1).children((
                                                self.build_accent_slider(
                                                    if sel_uses_gain {
                                                        format!(
                                                            "Gain  ·  {:+.1} dB",
                                                            sel_node.gain_db
                                                        )
                                                    } else {
                                                        "Gain  ·  N/A (pass filter)".to_string()
                                                    },
                                                    sel_node.gain_db,
                                                    -12.0,
                                                    12.0,
                                                    slider_track_w,
                                                    page.eq_enabled && sel_uses_gain,
                                                    move |v| Msg::SetEqBand {
                                                        id,
                                                        band: selected_band,
                                                        db: (v * 2.0).round() / 2.0,
                                                    },
                                                    ctx,
                                                ),
                                            )),
                                            StackPanel::new().grid_column(2).children((
                                                self.build_accent_slider(
                                                    format!("Q  ·  {:.2}", sel_node.q),
                                                    sel_node.q.ln(),
                                                    0.1_f64.ln(),
                                                    18.0_f64.ln(),
                                                    slider_track_w,
                                                    page.eq_enabled,
                                                    move |v| Msg::SetEqBandQ {
                                                        id,
                                                        band: selected_band,
                                                        q: v.exp(),
                                                    },
                                                    ctx,
                                                ),
                                            )),
                                            Rectangle::new()
                                                .width(1.0)
                                                .height(40.0)
                                                .fill(Color {
                                                    a: 38,
                                                    r: 180,
                                                    g: 186,
                                                    b: 200,
                                                })
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .grid_column(3),
                                            StackPanel::new().grid_column(4).children((
                                                self.build_accent_slider(
                                                    format!(
                                                        "Global Preamp  ·  {:+.1} dB",
                                                        page.eq_preamp_db
                                                    ),
                                                    page.eq_preamp_db,
                                                    -12.0,
                                                    12.0,
                                                    slider_track_w,
                                                    page.eq_enabled,
                                                    move |v| {
                                                        Msg::SetEqPreamp(
                                                            id,
                                                            (v * 2.0).round() / 2.0,
                                                        )
                                                    },
                                                    ctx,
                                                ),
                                            )),
                                        )),
                                )),
                        ),
                ))
                .into(),
        );

        let spatial_card = self.settings_card(
            StackPanel::new()
                .spacing(12.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto])
                        .children((
                            StackPanel::new().spacing(2.0).grid_column(0).children((
                                TextBlock::new().text("Spatial audio").font_size(16.0),
                                TextBlock::new()
                                    .text("Tune directionality and perceived soundstage")
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                page.spatial_enabled,
                                true,
                                "On",
                                "Off",
                                Msg::ToggleSpatial(id, !page.spatial_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    Grid::new()
                        .columns([GridLength::Pixel(164.0), GridLength::Star(1.0)])
                        .column_spacing(20.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .children((
                            Border::new()
                                .background(self.subtle_surface())
                                .corner_radius(8.0)
                                .padding(12.0)
                                .width(164.0)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(0)
                                .content(draw_spatial_ring(
                                    page.spatial_enabled,
                                    page.spatial_distance,
                                    accent,
                                )),
                            StackPanel::new()
                                .spacing(12.0)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(1)
                                .children((
                                    self.build_accent_toggle(
                                        Some("Output mode"),
                                        page.spatial_headphones,
                                        page.spatial_enabled,
                                        "Headphones",
                                        "Speakers",
                                        Msg::SetSpatialHeadphones(id, !page.spatial_headphones),
                                        ctx,
                                    ),
                                    self.build_accent_slider(
                                        "Performance ↔ Immersion",
                                        page.spatial_immersion,
                                        0.0,
                                        1.0,
                                        340.0,
                                        page.spatial_enabled,
                                        move |v| Msg::SetSpatialImmersion(id, v),
                                        ctx,
                                    ),
                                    self.build_accent_slider(
                                        format!("Distance: {:>3.0}", page.spatial_distance),
                                        page.spatial_distance,
                                        0.0,
                                        100.0,
                                        340.0,
                                        page.spatial_enabled,
                                        move |v| Msg::SetSpatialDistance(id, v),
                                        ctx,
                                    ),
                                )),
                        )),
                ))
                .into(),
        );

        let boost_card = self.settings_card(
            StackPanel::new()
                .spacing(10.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto])
                        .column_spacing(12.0)
                        .children((
                            StackPanel::new().spacing(2.0).grid_column(0).children((
                                TextBlock::new().text("Volume boost").font_size(16.0),
                                TextBlock::new()
                                    .text("Clean extra gain above 0 dB")
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                page.boost_enabled,
                                true,
                                "On",
                                "Off",
                                Msg::ToggleBoost(id, !page.boost_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    self.build_accent_slider(
                        format!("Gain: {:>4.1} dB", page.boost_db),
                        page.boost_db,
                        0.0,
                        12.0,
                        420.0,
                        page.boost_enabled,
                        move |v| Msg::SetBoostDb(id, v),
                        ctx,
                    ),
                ))
                .into(),
        );

        let smart_vol_card = self.settings_card(
            StackPanel::new()
                .spacing(10.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto])
                        .column_spacing(12.0)
                        .children((
                            StackPanel::new().spacing(2.0).grid_column(0).children((
                                TextBlock::new().text("Smart volume").font_size(16.0),
                                TextBlock::new()
                                    .text("Smooth sudden loudness spikes")
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                page.smart_vol_enabled,
                                true,
                                "On",
                                "Off",
                                Msg::ToggleSmartVol(id, !page.smart_vol_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    self.build_accent_slider(
                        format!("Level: {:.2}", page.smart_vol_level),
                        page.smart_vol_level,
                        0.0,
                        1.0,
                        420.0,
                        page.smart_vol_enabled,
                        move |v| Msg::SetSmartVolLevel(id, v),
                        ctx,
                    ),
                ))
                .into(),
        );

        ScrollViewer::new()
            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
            .vertical_scroll_bar_visibility(ScrollBarVisibility::Visible)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(
                Border::new()
                    .padding(CHANNEL_PAGE_PADDING)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .content(
                        StackPanel::new()
                            .spacing(CHANNEL_PAGE_SPACING)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .children((
                                TextBlock::new().text(title).font_size(28.0),
                                eq_card,
                                Grid::new()
                                    .columns([GridLength::Star(1.2), GridLength::Star(1.0)])
                                    .column_spacing(16.0)
                                    .horizontal_alignment(HorizontalAlignment::Stretch)
                                    .children((
                                        spatial_card.grid_column(0),
                                        StackPanel::new()
                                            .spacing(16.0)
                                            .horizontal_alignment(HorizontalAlignment::Stretch)
                                            .grid_column(1)
                                            .children((boost_card, smart_vol_card)),
                                    )),
                            )),
                    ),
            )
            .into()
    }

    fn build_mic_page(&self, ctx: &ViewContext<Self>) -> View {
        let mic = &self.config.mic_page;
        let accent = self.accent_color();

        let nc_card = self.settings_card(
            StackPanel::new()
                .spacing(12.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto])
                        .children((
                            StackPanel::new()
                                .spacing(2.0)
                                .grid_column(0)
                                .children((
                                    TextBlock::new()
                                        .text("Voice noise cancellation")
                                        .font_size(16.0),
                                    TextBlock::new()
                                        .text("Adaptive broadband suppression for the virtual microphone path")
                                        .font_size(12.0)
                                        .foreground(self.muted_text()),
                                )),
                            self.build_accent_toggle(
                                None,
                                mic.ai_nc_enabled,
                                true,
                                "On",
                                "Off",
                                Msg::ToggleAiNc(!mic.ai_nc_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    Border::new()
                        .background(self.subtle_surface())
                        .corner_radius(6.0)
                        .padding(12.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .content(draw_mic_waveform(
                            &self.mic_waveform,
                            self.mic_meters.output_peak_db,
                            mic.ai_nc_enabled,
                            accent,
                        )),
                    TextBlock::new()
                        .text(format!(
                            "Live input: {:+.1} dB RMS · Output peak: {:+.1} dB",
                            self.mic_meters.input_rms_db, self.mic_meters.output_peak_db
                        ))
                        .font_size(12.0)
                        .foreground(self.muted_text()),
                    self.build_accent_slider(
                        format!("Strength: {:>3.0}%", mic.ai_nc_strength * 100.0),
                        mic.ai_nc_strength,
                        0.0,
                        1.0,
                        980.0,
                        mic.ai_nc_enabled,
                        Msg::SetAiNcStrength,
                        ctx,
                    ),
                ))
                .into(),
        );

        let gate_card = self.settings_card(
            StackPanel::new()
                .spacing(10.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto])
                        .children((
                            StackPanel::new().spacing(2.0).grid_column(0).children((
                                TextBlock::new().text("Noise gate").font_size(16.0),
                                TextBlock::new()
                                    .text("Mute microphone below threshold between phrases")
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                mic.gate_enabled,
                                true,
                                "On",
                                "Off",
                                Msg::ToggleGate(!mic.gate_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    self.build_accent_slider(
                        format!(
                            "Threshold: {:>4.0} dB  ({})",
                            mic.gate_threshold_db,
                            if self.mic_meters.gate_open {
                                "OPEN"
                            } else {
                                "CLOSED"
                            }
                        ),
                        mic.gate_threshold_db.clamp(-80.0, -20.0),
                        -80.0,
                        -20.0,
                        490.0,
                        mic.gate_enabled,
                        Msg::SetGateThreshold,
                        ctx,
                    ),
                ))
                .into(),
        );

        let comp_card = self.settings_card(
            StackPanel::new()
                .spacing(10.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto])
                        .children((
                            StackPanel::new().spacing(2.0).grid_column(0).children((
                                TextBlock::new().text("Compressor").font_size(16.0),
                                TextBlock::new()
                                    .text("Keep vocal loudness consistent during loud peaks")
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                mic.compressor_enabled,
                                true,
                                "On",
                                "Off",
                                Msg::ToggleCompressor(!mic.compressor_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    self.build_accent_slider(
                        format!(
                            "Level: {:>3.0}%  (GR {:+.1} dB)",
                            mic.compressor_level * 100.0,
                            self.mic_meters.compressor_gain_reduction_db
                        ),
                        mic.compressor_level,
                        0.0,
                        1.0,
                        490.0,
                        mic.compressor_enabled,
                        Msg::SetCompressorLevel,
                        ctx,
                    ),
                ))
                .into(),
        );

        ScrollViewer::new()
            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
            .vertical_scroll_bar_visibility(ScrollBarVisibility::Visible)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(
                Border::new()
                    .padding(CHANNEL_PAGE_PADDING)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .content(
                        StackPanel::new()
                            .spacing(CHANNEL_PAGE_SPACING)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .children((
                                TextBlock::new().text("Mic").font_size(28.0),
                                nc_card,
                                Grid::new()
                                    .columns([GridLength::Star(1.0), GridLength::Star(1.0)])
                                    .column_spacing(16.0)
                                    .horizontal_alignment(HorizontalAlignment::Stretch)
                                    .children((gate_card.grid_column(0), comp_card.grid_column(1))),
                            )),
                    ),
            )
            .into()
    }

    fn spotlight_wrap(&self, active: bool, content: impl Into<View>) -> View {
        if !active {
            return content.into();
        }
        let accent = self.accent_color();
        Border::new()
            .corner_radius(10.0)
            .padding(3.0)
            .border_brush(accent)
            .border_thickness(2.0)
            .background(Color {
                a: 26,
                r: accent.r,
                g: accent.g,
                b: accent.b,
            })
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(content)
            .into()
    }

    fn dropdown_options(&self, id: DropdownId) -> (Vec<String>, Option<usize>) {
        let lang = self.config.language;
        match id {
            DropdownId::Device(ch_id) => {
                let live_devs = if ch_id == ChannelId::Mic {
                    &self.capture_devices
                } else {
                    &self.devices
                };
                let sel_raw = self.selected_device_idx.get(&ch_id).copied();
                let mut names = Vec::new();
                let mut sel_filtered = None;
                for (raw_idx, dev) in live_devs.iter().enumerate() {
                    if self.config.device_manager.is_excluded(&dev.name) {
                        continue;
                    }
                    if sel_raw == Some(raw_idx) {
                        sel_filtered = Some(names.len());
                    }
                    names.push(compact_device_name(&dev.name).to_string());
                }
                (names, sel_filtered)
            }
            DropdownId::EqPreset(ch_id) => {
                let names = EQ_PRESETS
                    .iter()
                    .map(|(n, _)| (*n).to_string())
                    .collect::<Vec<_>>();
                let sel = self
                    .config
                    .playback_pages
                    .get(&ch_id)
                    .and_then(|page| match_eq_preset(&page.normalized_eq_nodes()));
                (names, sel)
            }
            DropdownId::EqFilterType(ch_id) => {
                let names = FilterKind::ALL
                    .iter()
                    .map(|k| k.label().to_string())
                    .collect::<Vec<_>>();
                let sel = self.config.playback_pages.get(&ch_id).and_then(|page| {
                    let nodes = page.normalized_eq_nodes();
                    let sel_band = self
                        .selected_eq_band
                        .get(&ch_id)
                        .copied()
                        .unwrap_or(0)
                        .min(nodes.len().saturating_sub(1));
                    FilterKind::ALL
                        .iter()
                        .position(|&k| k == nodes[sel_band].kind)
                });
                (names, sel)
            }
            DropdownId::Language => {
                let sel = match self.config.language {
                    AppLanguage::System => Some(0),
                    AppLanguage::English => Some(1),
                    AppLanguage::Spanish => Some(2),
                };
                (
                    vec![
                        lang.tr("System (auto)", "Sistema (auto)").to_owned(),
                        "English".to_owned(),
                        "Español".to_owned(),
                    ],
                    sel,
                )
            }
            DropdownId::Theme => {
                let sel = match self.config.theme_mode.unwrap_or(ThemeMode::System) {
                    ThemeMode::System => Some(0),
                    ThemeMode::Light => Some(1),
                    ThemeMode::Dark => Some(2),
                };
                (
                    vec![
                        lang.tr("System", "Sistema").to_owned(),
                        lang.tr("Light", "Claro").to_owned(),
                        lang.tr("Dark", "Oscuro").to_owned(),
                    ],
                    sel,
                )
            }
            DropdownId::Backdrop => {
                let sel = match self.config.backdrop {
                    BackdropKind::Mica => Some(0),
                    BackdropKind::MicaAlt => Some(1),
                    BackdropKind::Acrylic => Some(2),
                    BackdropKind::None => Some(3),
                };
                (
                    vec![
                        "Mica".to_owned(),
                        "Mica Alt".to_owned(),
                        "Acrylic".to_owned(),
                        lang.tr("Solid", "Sólido").to_owned(),
                    ],
                    sel,
                )
            }
            DropdownId::UpdateChannel => {
                let sel = match self.config.update_channel {
                    updater::UpdateChannel::Stable => Some(0),
                    updater::UpdateChannel::Beta => Some(1),
                    updater::UpdateChannel::Development => Some(2),
                };
                (
                    vec![
                        lang.tr("Stable (main)", "Estable (main)").to_owned(),
                        "Beta (beta)".to_owned(),
                        lang.tr("Development (development)", "Desarrollo (development)")
                            .to_owned(),
                    ],
                    sel,
                )
            }
        }
    }

    fn build_accent_dropdown(
        &self,
        id: DropdownId,
        header: Option<&str>,
        selected_label: &str,
        placeholder: &str,
        enabled: bool,
        ctx: &ViewContext<Self>,
    ) -> Border {
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let is_open = self.open_dropdown.is_some_and(|(cur, ..)| cur == id);
        let accent = self.accent_color();
        let bg = if !enabled {
            if is_dark {
                Color {
                    a: 18,
                    r: 255,
                    g: 255,
                    b: 255,
                }
            } else {
                Color {
                    a: 10,
                    r: 0,
                    g: 0,
                    b: 0,
                }
            }
        } else if is_open {
            if is_dark {
                Color {
                    a: 36,
                    r: 255,
                    g: 255,
                    b: 255,
                }
            } else {
                Color {
                    a: 255,
                    r: 255,
                    g: 255,
                    b: 255,
                }
            }
        } else if is_dark {
            Color {
                a: 24,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 220,
                r: 255,
                g: 255,
                b: 255,
            }
        };
        let border_col = if is_open {
            accent
        } else if is_dark {
            Color {
                a: 48,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 38,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let display_text = if selected_label.is_empty() {
            placeholder
        } else {
            selected_label
        };
        let fg = if !enabled || selected_label.is_empty() {
            self.muted_text()
        } else if is_dark {
            Color {
                a: 255,
                r: 242,
                g: 244,
                b: 248,
            }
        } else {
            Color {
                a: 255,
                r: 22,
                g: 24,
                b: 30,
            }
        };
        let trigger = Border::new()
            .height(32.0)
            .corner_radius(6.0)
            .border_thickness(if is_open { 1.5 } else { 1.0 })
            .border_brush(border_col)
            .background(bg)
            .padding(windows_reactor::Thickness::new(10.0, 0.0, 9.0, 0.0))
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .on_pointer_pressed(ctx.callback(move |_: PointerEventInfo| {
                if enabled {
                    Msg::ToggleDropdown(id)
                } else {
                    Msg::Noop
                }
            }))
            .content(
                Grid::new()
                    .columns([GridLength::Star(1.0), GridLength::Auto])
                    .column_spacing(6.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        TextBlock::new()
                            .text(display_text)
                            .font_size(12.5)
                            .foreground(fg)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(0),
                        FontIcon::new()
                            .glyph("\u{E70D}")
                            .font_size(10.0)
                            .foreground(if is_open { accent } else { self.muted_text() })
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(1),
                    )),
            );

        if let Some(hdr) = header {
            Border::new()
                .pointer_cursor(InputSystemCursorShape::Arrow)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .content(
                    StackPanel::new()
                        .spacing(5.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .children((
                            TextBlock::new()
                                .text(hdr)
                                .font_size(12.0)
                                .foreground(self.muted_text()),
                            trigger,
                        )),
                )
        } else {
            trigger
        }
    }

    fn build_accent_toggle(
        &self,
        header: Option<&str>,
        is_on: bool,
        enabled: bool,
        on_label: &'static str,
        off_label: &'static str,
        msg: Msg,
        ctx: &ViewContext<Self>,
    ) -> Border {
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let accent = self.accent_color();
        let pill_bg = if is_on {
            accent
        } else {
            Color {
                a: 0,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let pill_border = if is_on {
            accent
        } else if is_dark {
            Color {
                a: 130,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 120,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let thumb_fill = if is_on {
            Color {
                a: 255,
                r: 18,
                g: 18,
                b: 22,
            }
        } else if is_dark {
            Color {
                a: 220,
                r: 230,
                g: 234,
                b: 240,
            }
        } else {
            Color {
                a: 220,
                r: 60,
                g: 64,
                b: 72,
            }
        };
        let text_fg = if is_dark {
            Color {
                a: 255,
                r: 238,
                g: 240,
                b: 245,
            }
        } else {
            Color {
                a: 255,
                r: 24,
                g: 26,
                b: 32,
            }
        };

        let thumb = Rectangle::new()
            .width(12.0)
            .height(12.0)
            .radius_x(6.0)
            .radius_y(6.0)
            .fill(thumb_fill)
            .horizontal_alignment(if is_on {
                HorizontalAlignment::Right
            } else {
                HorizontalAlignment::Left
            })
            .vertical_alignment(VerticalAlignment::Center);

        let track = Border::new()
            .width(40.0)
            .height(20.0)
            .corner_radius(10.0)
            .background(pill_bg)
            .border_brush(pill_border)
            .border_thickness(1.5)
            .padding(windows_reactor::Thickness::new(3.0, 0.0, 3.0, 0.0))
            .content(thumb);

        let row = Border::new()
            .opacity(if enabled { 1.0 } else { 0.45 })
            .background(Color {
                a: 1,
                r: 0,
                g: 0,
                b: 0,
            })
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .vertical_alignment(VerticalAlignment::Center)
            .on_pointer_pressed(ctx.callback(
                move |_: PointerEventInfo| {
                    if enabled { msg.clone() } else { Msg::Noop }
                },
            ))
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(8.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        track,
                        TextBlock::new()
                            .text(if is_on { on_label } else { off_label })
                            .font_size(12.5)
                            .foreground(if enabled { text_fg } else { self.muted_text() })
                            .vertical_alignment(VerticalAlignment::Center),
                    )),
            );

        if let Some(hdr) = header {
            Border::new()
                .pointer_cursor(InputSystemCursorShape::Arrow)
                .vertical_alignment(VerticalAlignment::Center)
                .content(
                    StackPanel::new().spacing(6.0).children((
                        TextBlock::new()
                            .text(hdr)
                            .font_size(12.0)
                            .foreground(self.muted_text()),
                        row,
                    )),
                )
        } else {
            row
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_accent_slider<F>(
        &self,
        header: impl Into<String>,
        value: f64,
        min: f64,
        max: f64,
        track_w: f64,
        enabled: bool,
        on_change: F,
        ctx: &ViewContext<Self>,
    ) -> View
    where
        F: Fn(f64) -> Msg + Copy + 'static,
    {
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let accent = self.accent_color();
        let range = (max - min).max(1e-6);
        let t = ((value - min) / range).clamp(0.0, 1.0);
        let fill_col = if enabled {
            accent
        } else if is_dark {
            Color {
                a: 72,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 60,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let track_col = if is_dark {
            Color {
                a: 48,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 36,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let thumb_bg = if enabled {
            accent
        } else if is_dark {
            Color {
                a: 120,
                r: 160,
                g: 164,
                b: 172,
            }
        } else {
            Color {
                a: 120,
                r: 120,
                g: 124,
                b: 132,
            }
        };
        let thumb_border = if is_dark {
            Color {
                a: 255,
                r: 235,
                g: 238,
                b: 245,
            }
        } else {
            Color {
                a: 255,
                r: 255,
                g: 255,
                b: 255,
            }
        };

        let left_w = (t * track_w).clamp(0.0, track_w);
        let right_w = (track_w - left_w).max(0.0);
        let thumb_x = (left_w - 8.0).clamp(0.0, (track_w - 16.0).max(0.0));

        let pick = move |x: f64| -> Msg {
            if !enabled {
                return Msg::Noop;
            }
            let frac = (x / track_w.max(1.0)).clamp(0.0, 1.0);
            on_change(min + frac * range)
        };

        let bar = Border::new()
            .width(track_w)
            .height(22.0)
            .background(Color {
                a: 1,
                r: 0,
                g: 0,
                b: 0,
            })
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .on_pointer_pressed(ctx.callback(move |ev: PointerEventInfo| pick(ev.x)))
            .content(
                Canvas::new()
                    .width(track_w)
                    .height(22.0)
                    .is_hit_test_visible(false)
                    .children((
                        Rectangle::new()
                            .width(left_w)
                            .height(4.0)
                            .radius_x(2.0)
                            .radius_y(2.0)
                            .fill(fill_col)
                            .canvas_left(0.0)
                            .canvas_top(9.0),
                        Rectangle::new()
                            .width(right_w)
                            .height(4.0)
                            .radius_x(2.0)
                            .radius_y(2.0)
                            .fill(track_col)
                            .canvas_left(left_w)
                            .canvas_top(9.0),
                        Border::new()
                            .width(16.0)
                            .height(16.0)
                            .corner_radius(8.0)
                            .background(thumb_bg)
                            .border_brush(thumb_border)
                            .border_thickness(2.0)
                            .canvas_left(thumb_x)
                            .canvas_top(3.0),
                    )),
            );

        StackPanel::new()
            .spacing(4.0)
            .opacity(if enabled { 1.0 } else { 0.55 })
            .children((
                TextBlock::new()
                    .text(header.into())
                    .font_size(12.0)
                    .foreground(self.muted_text()),
                bar,
            ))
            .into()
    }

    fn build_eq_context_menu_overlay(&self, ctx: &ViewContext<Self>) -> Option<View> {
        let menu_state = self.eq_context_menu?;
        let (id, wx, wy) = match menu_state {
            EqContextMenu::Node { id, wx, wy, .. } | EqContextMenu::Empty { id, wx, wy, .. } => {
                (id, wx, wy)
            }
        };
        let page = self.config.playback_pages.get(&id)?;
        let nodes = page.normalized_eq_nodes();
        let is_dark = self.config.dark_mode;
        let accent = self.accent_color();
        #[cfg(target_os = "windows")]
        let (win_w, win_h) = flyout_win32::main_client_size_dip().unwrap_or((1424.0, 757.0));
        #[cfg(not(target_os = "windows"))]
        let (win_w, win_h) = (1424.0_f64, 757.0_f64);

        let row_h = 34.0_f64;
        let row_gap = 2.0_f64;
        let row_step = row_h + row_gap;
        let menu_w = 224.0;
        let inner_w = menu_w - 8.0;
        let item_count = match menu_state {
            EqContextMenu::Node { .. } => 2usize,
            EqContextMenu::Empty { .. } => 1usize,
        };
        let menu_h = (item_count as f64).mul_add(
            row_h,
            (item_count.saturating_sub(1) as f64) * row_gap + 10.0,
        );
        let left = wx.clamp(12.0, (win_w - menu_w - 12.0).max(12.0));
        let top = (wy - 26.0).clamp(12.0, (win_h - menu_h - 12.0).max(12.0));
        let menu_bg = if is_dark {
            Color {
                a: 252,
                r: 40,
                g: 41,
                b: 46,
            }
        } else {
            Color {
                a: 252,
                r: 250,
                g: 251,
                b: 253,
            }
        };
        let menu_border = if is_dark {
            Color {
                a: 72,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 48,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let fg = if is_dark {
            Color {
                a: 255,
                r: 240,
                g: 242,
                b: 246,
            }
        } else {
            Color {
                a: 255,
                r: 24,
                g: 26,
                b: 32,
            }
        };
        let hover_bg = Color {
            a: if is_dark { 52 } else { 36 },
            r: accent.r,
            g: accent.g,
            b: accent.b,
        };

        let mut hover_valid = false;
        let items: Vec<View> = match menu_state {
            EqContextMenu::Node { id, band, .. } => {
                let node_enabled = nodes.get(band)?.enabled;
                let can_delete = nodes.len() > EQ_MIN_NODES;
                if matches!(self.hovered_eq_menu_item, Some(0))
                    || (matches!(self.hovered_eq_menu_item, Some(1)) && can_delete)
                {
                    hover_valid = true;
                }
                let toggle_label = if node_enabled {
                    format!("Disable node {}", band + 1)
                } else {
                    format!("Enable node {}", band + 1)
                };
                let delete_label = if can_delete {
                    format!("Delete node {}", band + 1)
                } else {
                    "Delete (min 1 node)".to_string()
                };
                vec![
                    Border::new()
                        .height(row_h)
                        .background(Color {
                            a: 1,
                            r: 0,
                            g: 0,
                            b: 0,
                        })
                        .corner_radius(6.0)
                        .padding(8.0)
                        .pointer_cursor(InputSystemCursorShape::Arrow)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .on_pointer_entered(
                            ctx.callback(|_: PointerEventInfo| Msg::HoverEqMenuItem(Some(0))),
                        )
                        .on_pointer_exited(
                            ctx.callback(|_: PointerEventInfo| Msg::HoverEqMenuItem(None)),
                        )
                        .on_pointer_pressed(ctx.callback(move |_: PointerEventInfo| {
                            Msg::ToggleEqBand {
                                id,
                                band,
                                enabled: !node_enabled,
                            }
                        }))
                        .content(
                            TextBlock::new()
                                .text(toggle_label)
                                .font_size(12.5)
                                .vertical_alignment(VerticalAlignment::Center)
                                .foreground(if self.hovered_eq_menu_item == Some(0) {
                                    accent
                                } else {
                                    fg
                                }),
                        )
                        .into(),
                    Border::new()
                        .height(row_h)
                        .background(Color {
                            a: 1,
                            r: 0,
                            g: 0,
                            b: 0,
                        })
                        .corner_radius(6.0)
                        .padding(8.0)
                        .pointer_cursor(InputSystemCursorShape::Arrow)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .on_pointer_entered(ctx.callback(move |_: PointerEventInfo| {
                            Msg::HoverEqMenuItem(if can_delete { Some(1) } else { None })
                        }))
                        .on_pointer_exited(
                            ctx.callback(|_: PointerEventInfo| Msg::HoverEqMenuItem(None)),
                        )
                        .on_pointer_pressed(ctx.callback(move |_: PointerEventInfo| {
                            if can_delete {
                                Msg::DeleteEqNode { id, band }
                            } else {
                                Msg::CloseEqContextMenu
                            }
                        }))
                        .content(
                            TextBlock::new()
                                .text(delete_label)
                                .font_size(12.5)
                                .vertical_alignment(VerticalAlignment::Center)
                                .foreground(if can_delete {
                                    Color {
                                        a: 255,
                                        r: 235,
                                        g: 105,
                                        b: 98,
                                    }
                                } else {
                                    self.muted_text()
                                }),
                        )
                        .into(),
                ]
            }
            EqContextMenu::Empty {
                id,
                freq_hz,
                gain_db,
                ..
            } => {
                let can_add = nodes.len() < EQ_MAX_NODES;
                if matches!(self.hovered_eq_menu_item, Some(0)) && can_add {
                    hover_valid = true;
                }
                let label = if can_add {
                    "Create node here".to_string()
                } else {
                    "Create node here (max 12)".to_string()
                };
                vec![
                    Border::new()
                        .height(row_h)
                        .background(Color {
                            a: 1,
                            r: 0,
                            g: 0,
                            b: 0,
                        })
                        .corner_radius(6.0)
                        .padding(8.0)
                        .pointer_cursor(InputSystemCursorShape::Arrow)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .on_pointer_entered(ctx.callback(move |_: PointerEventInfo| {
                            Msg::HoverEqMenuItem(if can_add { Some(0) } else { None })
                        }))
                        .on_pointer_exited(
                            ctx.callback(|_: PointerEventInfo| Msg::HoverEqMenuItem(None)),
                        )
                        .on_pointer_pressed(ctx.callback(move |_: PointerEventInfo| {
                            if can_add {
                                Msg::AddEqNode {
                                    id,
                                    freq_hz,
                                    gain_db,
                                }
                            } else {
                                Msg::CloseEqContextMenu
                            }
                        }))
                        .content(
                            TextBlock::new()
                                .text(label)
                                .font_size(12.5)
                                .vertical_alignment(VerticalAlignment::Center)
                                .foreground(if !can_add {
                                    self.muted_text()
                                } else if self.hovered_eq_menu_item == Some(0) {
                                    accent
                                } else {
                                    fg
                                }),
                        )
                        .into(),
                ]
            }
        };

        // Exact same GPU Composition sliding orange hover pill as sidebar nav (180ms / 130ms).
        #[allow(clippy::cast_precision_loss)]
        let hover_y = self
            .hovered_eq_menu_item
            .filter(|_| hover_valid)
            .map_or(0.0, |i| (i as f64) * row_step);
        let hover_pill = Canvas::new()
            .is_hit_test_visible(false)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .children((Border::new()
                .width(inner_w)
                .height(row_h)
                .corner_radius(6.0)
                .background(hover_bg)
                .is_hit_test_visible(false)
                .translation(0.0, hover_y)
                .translation_transition(Duration::from_millis(180))
                .opacity(if hover_valid { 1.0 } else { 0.0 })
                .opacity_transition(Duration::from_millis(130)),));

        let menu_card = Border::new()
            .width(menu_w)
            .background(menu_bg)
            .border_brush(menu_border)
            .border_thickness(1.0)
            .corner_radius(8.0)
            .padding(4.0)
            .canvas_left(left)
            .canvas_top(top)
            .content(Grid::new().children((
                hover_pill,
                StackPanel::new().spacing(row_gap).children(items),
            )));

        Some(
            Grid::new()
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .vertical_alignment(VerticalAlignment::Stretch)
                .children((
                    Border::new()
                        .background(Color {
                            a: 1,
                            r: 0,
                            g: 0,
                            b: 0,
                        })
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .vertical_alignment(VerticalAlignment::Stretch)
                        .on_pointer_pressed(
                            ctx.callback(|_: PointerEventInfo| Msg::CloseEqContextMenu),
                        ),
                    Canvas::new().children((menu_card,)),
                ))
                .into(),
        )
    }

    fn build_dropdown_overlay(&self, ctx: &ViewContext<Self>) -> Option<View> {
        let (id, _, ay, _, _) = self.open_dropdown?;
        #[cfg(target_os = "windows")]
        let (win_w, win_h) = flyout_win32::main_client_size_dip().unwrap_or((1424.0, 757.0));
        #[cfg(not(target_os = "windows"))]
        let (win_w, win_h) = (1424.0, 757.0);
        let (items, selected) = self.dropdown_options(id);
        if items.is_empty() {
            return None;
        }
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let accent = self.accent_color();
        let menu_bg = if is_dark {
            Color {
                a: 252,
                r: 40,
                g: 41,
                b: 46,
            }
        } else {
            Color {
                a: 252,
                r: 250,
                g: 251,
                b: 253,
            }
        };
        let menu_border = if is_dark {
            Color {
                a: 70,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 45,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let text_fg = if is_dark {
            Color {
                a: 255,
                r: 242,
                g: 244,
                b: 248,
            }
        } else {
            Color {
                a: 255,
                r: 22,
                g: 24,
                b: 30,
            }
        };

        let sidebar_w: f64 = if self.pane_open { 200.0 } else { 52.0 };
        let content_w: f64 = (win_w - sidebar_w).max(400.0);
        let row_h: f64 = 24.0;
        let max_label_chars = items.iter().map(|s| s.chars().count()).max().unwrap_or(16) as f64;

        // Anchor each popup strictly to its own trigger column/rect (immune to click X inside trigger).
        let (raw_left, menu_w): (f64, f64) = match id {
            DropdownId::Device(ch_id) => {
                let col_idx = match ch_id {
                    ChannelId::Master => 0.0,
                    ChannelId::Game => 1.0,
                    ChannelId::Chat => 2.0,
                    ChannelId::Media => 3.0,
                    ChannelId::Aux => 4.0,
                    ChannelId::Mic => 5.0,
                };
                let pad_x = 20.0;
                let col_gap = 10.0;
                let col_w = (content_w - pad_x * 2.0 - col_gap * 5.0) / 6.0;
                let col_left = sidebar_w + pad_x + col_idx * (col_w + col_gap) + 10.0;
                let trigger_w = (col_w - 20.0).max(140.0);
                // Auto-fit width tightly to longest device name so full names display with no waste.
                let fit_w = (max_label_chars * 7.2 + 44.0).clamp(trigger_w.max(180.0), 420.0);
                (col_left, fit_w)
            }
            DropdownId::EqPreset(_) => {
                // EQ Preset sits immediately left of the On/Off toggle + Reset button in the card header.
                let w = 148.0;
                let reset_w = 60.0;
                let toggle_w = 72.0;
                let right = win_w - CHANNEL_PAGE_PADDING - 16.0 - reset_w - 12.0 - toggle_w - 12.0;
                (right - w, w)
            }
            DropdownId::EqFilterType(_) => {
                // Filter type dropdown sits in row 1 of the reworked EQ node inspector.
                let left = sidebar_w
                    + CHANNEL_PAGE_PADDING
                    + 16.0
                    + 14.0
                    + 164.0
                    + 14.0
                    + 82.0
                    + 14.0
                    + 38.0;
                (left, 136.0)
            }
            DropdownId::Language | DropdownId::Theme | DropdownId::Backdrop => {
                let col_idx = match id {
                    DropdownId::Language => 0.0,
                    DropdownId::Theme => 1.0,
                    DropdownId::Backdrop => 2.0,
                    _ => 0.0,
                };
                let card_inner_w = (content_w - CHANNEL_PAGE_PADDING * 2.0 - 32.0).max(300.0);
                let col_gap = 14.0;
                let col_w = (card_inner_w - col_gap * 2.0) / 3.0;
                let col_left =
                    sidebar_w + CHANNEL_PAGE_PADDING + 16.0 + col_idx * (col_w + col_gap);
                (col_left, col_w)
            }
            DropdownId::UpdateChannel => {
                let card_inner_w = (content_w - CHANNEL_PAGE_PADDING * 2.0 - 32.0).max(300.0);
                let col_gap = 14.0;
                let col_w = (card_inner_w - col_gap) / 2.0;
                (sidebar_w + CHANNEL_PAGE_PADDING + 16.0, col_w)
            }
        };
        let extra_footer_h = if matches!(id, DropdownId::Device(_)) {
            row_h + 3.0
        } else {
            0.0
        };
        let actual_h: f64 = (items.len() as f64) * row_h + extra_footer_h + 6.0;
        let left = raw_left.clamp(12.0, (win_w - menu_w - 12.0).max(12.0));
        // Native WinUI style: subtract the WinUI frame titlebar offset so every popup hugs its trigger (4px gap).
        const FRAME_TOP_OFFSET: f64 = 26.0;
        let ay_local = (ay - FRAME_TOP_OFFSET).max(0.0);
        let (trigger_top, trigger_bottom): (f64, f64) = match id {
            // Mixer Device dropdown triggers sit at a fixed Y below the header + channel label.
            DropdownId::Device(_) => (134.0, 166.0),
            DropdownId::EqPreset(_) => (92.0, 124.0),
            _ => (ay_local - 14.0, ay_local + 14.0),
        };
        let top = if trigger_bottom + 4.0 + actual_h <= win_h - 12.0 {
            trigger_bottom + 4.0
        } else {
            (trigger_top - actual_h - 4.0).max(12.0)
        };

        let mut rows: Vec<View> = Vec::with_capacity(items.len());
        for (idx, label) in items.into_iter().enumerate() {
            let is_sel = selected == Some(idx);
            let is_hov = self.hovered_dropdown_item == Some(idx);
            let row_bg = if is_sel {
                Color {
                    a: if is_dark { 46 } else { 32 },
                    r: accent.r,
                    g: accent.g,
                    b: accent.b,
                }
            } else if is_hov {
                if is_dark {
                    Color {
                        a: 26,
                        r: 255,
                        g: 255,
                        b: 255,
                    }
                } else {
                    Color {
                        a: 16,
                        r: 0,
                        g: 0,
                        b: 0,
                    }
                }
            } else {
                Color {
                    a: 0,
                    r: 0,
                    g: 0,
                    b: 0,
                }
            };
            let row = Border::new()
                .height(row_h)
                .corner_radius(5.0)
                .background(row_bg)
                .padding(windows_reactor::Thickness::new(10.0, 0.0, 10.0, 0.0))
                .pointer_cursor(InputSystemCursorShape::Arrow)
                .on_pointer_entered(
                    ctx.callback(move |_: PointerEventInfo| Msg::HoverDropdownItem(Some(idx))),
                )
                .on_pointer_exited(ctx.callback(|_: PointerEventInfo| Msg::HoverDropdownItem(None)))
                .on_pointer_pressed(
                    ctx.callback(move |_: PointerEventInfo| Msg::PickDropdownItem {
                        id,
                        index: idx,
                    }),
                )
                .content(
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto])
                        .column_spacing(8.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((
                            TextBlock::new()
                                .text(label)
                                .font_size(12.5)
                                .foreground(text_fg)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(0),
                            FontIcon::new()
                                .glyph(if is_sel { "\u{E73E}" } else { "" })
                                .font_size(11.0)
                                .foreground(accent)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(1),
                        )),
                );
            rows.push(row.into());
        }
        if let DropdownId::Device(ch_id) = id {
            rows.push(
                Rectangle::new()
                    .height(1.0)
                    .fill(menu_border)
                    .margin(windows_reactor::Thickness::new(6.0, 1.0, 6.0, 1.0))
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .into(),
            );
            rows.push(
                Border::new()
                    .height(row_h)
                    .corner_radius(5.0)
                    .padding(windows_reactor::Thickness::new(10.0, 0.0, 10.0, 0.0))
                    .background(Color {
                        a: 0,
                        r: 0,
                        g: 0,
                        b: 0,
                    })
                    .pointer_cursor(InputSystemCursorShape::Arrow)
                    .on_pointer_pressed(ctx.callback(move |_: PointerEventInfo| {
                        Msg::OpenDeviceManagerForChannel(ch_id)
                    }))
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(7.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .children((
                                FontIcon::new()
                                    .glyph("\u{E713}")
                                    .font_size(12.0)
                                    .foreground(accent)
                                    .vertical_alignment(VerticalAlignment::Center),
                                TextBlock::new()
                                    .text(self.config.language.tr("Configure…", "Configurar…"))
                                    .font_size(12.0)
                                    .foreground(accent)
                                    .vertical_alignment(VerticalAlignment::Center),
                            )),
                    )
                    .into(),
            );
        }
        let list = StackPanel::new().spacing(0.0).children(rows);

        let menu = Border::new()
            .width(menu_w)
            .corner_radius(8.0)
            .border_thickness(1.0)
            .border_brush(menu_border)
            .background(menu_bg)
            .padding(3.0)
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .content(list)
            .margin(windows_reactor::Thickness::new(left, top, 0.0, 0.0))
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Top);

        let backdrop = Border::new()
            .background(Color {
                a: 1,
                r: 0,
                g: 0,
                b: 0,
            })
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .on_pointer_pressed(ctx.callback(|_: PointerEventInfo| Msg::CloseDropdown));

        Some(
            Grid::new()
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .vertical_alignment(VerticalAlignment::Stretch)
                .children((backdrop, menu))
                .into(),
        )
    }

    fn build_tour_overlay(&self, step: usize, ctx: &ViewContext<Self>) -> View {
        const TOTAL: usize = 6;
        let accent = self.accent_color();
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let card_bg = if is_dark {
            Color {
                a: 244,
                r: 28,
                g: 30,
                b: 36,
            }
        } else {
            Color {
                a: 248,
                r: 250,
                g: 251,
                b: 253,
            }
        };
        let text_fg = if is_dark {
            Color {
                a: 255,
                r: 242,
                g: 244,
                b: 248,
            }
        } else {
            Color {
                a: 255,
                r: 22,
                g: 24,
                b: 30,
            }
        };
        let muted_fg = self.muted_text();
        let defaults_ok = self.defaults.all_configured();

        let sidebar_w: f64 = if self.pane_open { 200.0 } else { 52.0 };
        let content_w: f64 = 1424.0 - sidebar_w;
        let win_w: f64 = 1424.0;
        let win_h: f64 = 756.0;
        let col_gap: f64 = 10.0;
        let pad_x: f64 = 20.0;
        let col_w: f64 = (content_w - pad_x * 2.0 - col_gap * 5.0) / 6.0;
        let lang = self.config.language;

        // Spotlight coordinates are in FULL WINDOW space (offset by sidebar_w).
        // (title, body, sx, sy, sw, sh)
        let (title, body, sx, sy, sw, sh): (&str, &str, f64, f64, f64, f64) = match step {
            0 => {
                // Dynamically size Step 1 spotlight to fit full status string (including "Attaching virtual devices (x/5)...").
                let status_chars = self.virtual_status.chars().count() as f64;
                let sw = (status_chars * 6.9 + 195.0).clamp(320.0, (content_w - 280.0).max(380.0));
                let sx = (sidebar_w + content_w - 112.0 - sw).max(sidebar_w + 180.0);
                (
                    lang.tr("Virtual devices ready", "Dispositivos virtuales listos"),
                    lang.tr(
                        "RustMix attaches 5 virtual endpoints (Game, Chat, Media, Aux, Mic) while running. This status bar confirms they are live — no reboot needed.",
                        "RustMix conecta 5 dispositivos virtuales (Game, Chat, Media, Aux, Mic) mientras está abierto. Esta barra confirma que están activos.",
                    ),
                    sx,
                    18.0,
                    sw,
                    36.0,
                )
            }
            1 => (
                lang.tr("Pick your default & real devices", "Elige tus dispositivos reales"),
                lang.tr(
                    "Select your physical headphones in Master and microphone in Mic using the Device dropdowns. Click Auto-set defaults if Windows hasn't switched yet.",
                    "Elige tus auriculares en Master y tu micrófono en Mic. Usa Auto-configurar si Windows aún no cambió los predeterminados.",
                ),
                sidebar_w + pad_x,
                138.0,
                col_w,
                56.0,
            ),
            2 => (
                lang.tr("Route apps by dragging", "Arrastra apps entre canales"),
                lang.tr(
                    "Grab any active app chip (Spotify, Discord, games) and drag it onto Game, Chat, Media, or Aux right now. Each channel applies its own volume, mute & EQ.",
                    "Arrastra cualquier app activa (Spotify, Discord, juegos) hacia Game, Chat, Media o Aux. Cada canal aplica su propio volumen, mute y EQ.",
                ),
                sidebar_w + pad_x + col_w + col_gap,
                576.0,
                col_w * 4.0 + col_gap * 3.0,
                124.0,
            ),
            3 => (
                lang.tr("Shape sound with live EQ", "Ajusta el sonido con EQ en vivo"),
                lang.tr(
                    "Drag the 5 curve points directly or pick a preset while listening. Below the EQ, toggle Spatial audio, Volume boost, and Smart volume live.",
                    "Arrastra los 5 puntos de la curva o elige un preset mientras escuchas. Debajo puedes activar Audio espacial, Boost y Smart volume.",
                ),
                sidebar_w + 24.0,
                80.0,
                content_w - 48.0,
                312.0,
            ),
            4 => (
                lang.tr("Tune your Microphone DSP", "Ajusta el DSP de tu micrófono"),
                lang.tr(
                    "Adjust AI Noise cancellation, Noise gate, and Compressor thresholds live while the tour stays open.",
                    "Ajusta la cancelación de ruido IA, la puerta de ruido y el compresor en vivo mientras el tutorial sigue abierto.",
                ),
                sidebar_w + 24.0,
                80.0,
                content_w - 48.0,
                220.0,
            ),
            _ => (
                lang.tr("Appearance, Tray & Updates", "Apariencia, bandeja e idioma"),
                lang.tr(
                    "Switch language, Light/Dark theme, accent color, Mica/Acrylic, autostart, and tray behavior. A red \"1\" badge on Settings signals new updates.",
                    "Cambia el idioma, tema claro/oscuro, color de acento, Mica/Acrylic, inicio automático y bandeja. Un \"1\" rojo en Ajustes avisa de actualizaciones.",
                ),
                sidebar_w + 24.0,
                80.0,
                content_w - 48.0,
                148.0,
            ),
        };

        let dim_color = Color {
            a: if is_dark { 132 } else { 96 },
            r: 8,
            g: 10,
            b: 14,
        };
        let sx_c = sx.max(0.0);
        let sy_c = sy.max(0.0);
        let sr = (sx_c + sw).min(win_w);
        let sb = (sy_c + sh).min(win_h);

        // True 4-panel dim cutout rendered ABOVE the entire app shell (strictly click-through).
        let spot_ring = Canvas::new()
            .is_hit_test_visible(false)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .children((
                Rectangle::new()
                    .width(win_w + 600.0)
                    .height(sy_c)
                    .fill(dim_color)
                    .is_hit_test_visible(false)
                    .canvas_left(0.0)
                    .canvas_top(0.0),
                Rectangle::new()
                    .width(win_w + 600.0)
                    .height((win_h + 600.0 - sb).max(0.0))
                    .fill(dim_color)
                    .is_hit_test_visible(false)
                    .canvas_left(0.0)
                    .canvas_top(sb),
                Rectangle::new()
                    .width(sx_c)
                    .height((sb - sy_c).max(0.0))
                    .fill(dim_color)
                    .is_hit_test_visible(false)
                    .canvas_left(0.0)
                    .canvas_top(sy_c),
                Rectangle::new()
                    .width((win_w + 600.0 - sr).max(0.0))
                    .height((sb - sy_c).max(0.0))
                    .fill(dim_color)
                    .is_hit_test_visible(false)
                    .canvas_left(sr)
                    .canvas_top(sy_c),
                Border::new()
                    .width((sr - sx_c).max(16.0))
                    .height((sb - sy_c).max(16.0))
                    .corner_radius(8.0)
                    .border_brush(accent)
                    .border_thickness(2.0)
                    .is_hit_test_visible(false)
                    .canvas_left(sx_c)
                    .canvas_top(sy_c),
            ));

        let dots: Vec<View> = (0..TOTAL)
            .map(|i| {
                let active = i == step;
                Rectangle::new()
                    .width(if active { 18.0 } else { 6.0 })
                    .height(6.0)
                    .radius_x(3.0)
                    .radius_y(3.0)
                    .fill(if active {
                        accent
                    } else if i < step {
                        Color {
                            a: 150,
                            r: accent.r,
                            g: accent.g,
                            b: accent.b,
                        }
                    } else {
                        Color {
                            a: 70,
                            r: 180,
                            g: 185,
                            b: 196,
                        }
                    })
                    .into()
            })
            .collect();

        let mut left_actions: Vec<View> = vec![
            Button::new()
                .content(lang.tr("Skip", "Saltar"))
                .on_click(ctx.message(Msg::TourSkip))
                .into(),
        ];
        if step == 1 && !defaults_ok {
            left_actions.push(
                Button::new()
                    .content(lang.tr("Auto-set defaults", "Auto-configurar"))
                    .on_click(ctx.message(Msg::AutoSetDefaults))
                    .into(),
            );
        }

        // Anchor the step card directly NEXT to the spotlight target (right -> left -> below -> above).
        let card_w: f64 = 360.0;
        let est_card_h: f64 = 186.0;
        let gap: f64 = 16.0;
        let (card_left, card_top): (f64, f64) = if sr + gap + card_w <= win_w - 16.0 {
            // Place to the right of the spotlight, vertically aligned with its top/center.
            let cy = (sy_c + (sb - sy_c - est_card_h) * 0.5)
                .clamp(16.0, (win_h - est_card_h - 16.0).max(16.0));
            (sr + gap, cy)
        } else if sx_c - gap - card_w >= 16.0 {
            // Place to the left of the spotlight.
            let cy = (sy_c + (sb - sy_c - est_card_h) * 0.5)
                .clamp(16.0, (win_h - est_card_h - 16.0).max(16.0));
            (sx_c - gap - card_w, cy)
        } else if sb + gap + est_card_h <= win_h - 16.0 {
            // Spotlight is wide: anchor directly below its left edge.
            let cx = sx_c.clamp(16.0, (win_w - card_w - 16.0).max(16.0));
            (cx, sb + gap)
        } else {
            // Anchor directly above the spotlight's left edge.
            let cx = sx_c.clamp(16.0, (win_w - card_w - 16.0).max(16.0));
            (cx, (sy_c - gap - est_card_h).max(16.0))
        };

        let step_label = match lang {
            AppLanguage::Spanish => format!("Paso {} de {TOTAL}", step + 1),
            _ => format!("Step {} of {TOTAL}", step + 1),
        };

        let card = Border::new()
            .width(card_w)
            .background(card_bg)
            .border_brush(Color {
                a: 180,
                r: accent.r,
                g: accent.g,
                b: accent.b,
            })
            .border_thickness(1.0)
            .corner_radius(10.0)
            .padding(14.0)
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .margin(windows_reactor::Thickness::new(
                card_left, card_top, 0.0, 0.0,
            ))
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Top)
            .content(
                StackPanel::new().spacing(10.0).children((
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto])
                        .children((
                            TextBlock::new()
                                .text(step_label)
                                .font_size(11.5)
                                .foreground(accent)
                                .grid_column(0),
                            StackPanel::new()
                                .orientation(Orientation::Horizontal)
                                .spacing(5.0)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(1)
                                .children(dots),
                        )),
                    TextBlock::new()
                        .text(title)
                        .font_size(15.5)
                        .foreground(text_fg),
                    TextBlock::new()
                        .text(body)
                        .font_size(12.5)
                        .foreground(muted_fg)
                        .text_wrapping(TextWrapping::Wrap),
                    Grid::new()
                        .columns([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
                        .column_spacing(8.0)
                        .children((
                            StackPanel::new()
                                .orientation(Orientation::Horizontal)
                                .spacing(8.0)
                                .grid_column(0)
                                .children(left_actions),
                            StackPanel::new()
                                .orientation(Orientation::Horizontal)
                                .spacing(8.0)
                                .grid_column(2)
                                .children((
                                    Button::new()
                                        .content(lang.tr("Back", "Atrás"))
                                        .is_enabled(step > 0)
                                        .on_click(ctx.message(Msg::TourBack)),
                                    Border::new()
                                        .background(accent)
                                        .corner_radius(6.0)
                                        .padding(8.0)
                                        .on_pointer_pressed(
                                            ctx.callback(|_: PointerEventInfo| Msg::TourNext),
                                        )
                                        .content(
                                            TextBlock::new()
                                                .text(if step + 1 == TOTAL {
                                                    lang.tr("Finish", "Finalizar")
                                                } else {
                                                    lang.tr("Next", "Siguiente")
                                                })
                                                .font_size(12.5)
                                                .foreground(Color {
                                                    a: 255,
                                                    r: 18,
                                                    g: 18,
                                                    b: 22,
                                                })
                                                .horizontal_alignment(HorizontalAlignment::Center)
                                                .vertical_alignment(VerticalAlignment::Center),
                                        ),
                                )),
                        )),
                )),
            );

        Grid::new()
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .children((spot_ring, card))
            .into()
    }

    fn build_tutorial_page(&self, ctx: &ViewContext<Self>) -> View {
        let accent = self.accent_color();
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let text_fg = if is_dark {
            Color {
                a: 255,
                r: 238,
                g: 240,
                b: 245,
            }
        } else {
            Color {
                a: 255,
                r: 24,
                g: 26,
                b: 32,
            }
        };
        let ok_green = Color {
            a: 255,
            r: 72,
            g: 199,
            b: 142,
        };
        let devices_ok = self.virtual_status.contains("5/5");
        let defaults_ok = self.defaults.all_configured();
        let master_dev = self
            .config
            .selected_devices
            .get(&ChannelId::Master)
            .cloned()
            .unwrap_or_else(|| "Select in Mixer → Master".to_owned());
        let mic_dev = self
            .config
            .selected_devices
            .get(&ChannelId::Mic)
            .cloned()
            .unwrap_or_else(|| "Select in Mixer → Mic".to_owned());

        let step_card =
            |num: &str, title: &str, desc: &str, done: bool, extra: Option<View>| -> View {
                let dot_color = if done { ok_green } else { accent };
                let badge_bg = Color {
                    a: if is_dark { 36 } else { 24 },
                    r: dot_color.r,
                    g: dot_color.g,
                    b: dot_color.b,
                };
                let mut body: Vec<View> = vec![
                    TextBlock::new()
                        .text(title)
                        .font_size(14.5)
                        .foreground(text_fg)
                        .into(),
                    TextBlock::new()
                        .text(desc)
                        .font_size(12.5)
                        .foreground(self.muted_text())
                        .text_wrapping(TextWrapping::Wrap)
                        .into(),
                ];
                if let Some(ex) = extra {
                    body.push(ex);
                }
                Border::new()
                    .background(self.card_bg())
                    .border_brush(self.card_border())
                    .border_thickness(1.0)
                    .corner_radius(8.0)
                    .padding(14.0)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .content(
                        Grid::new()
                            .columns([GridLength::Auto, GridLength::Star(1.0)])
                            .column_spacing(14.0)
                            .children((
                                Border::new()
                                    .width(28.0)
                                    .height(28.0)
                                    .corner_radius(14.0)
                                    .background(badge_bg)
                                    .border_brush(dot_color)
                                    .border_thickness(1.0)
                                    .vertical_alignment(VerticalAlignment::Top)
                                    .grid_column(0)
                                    .content(
                                        TextBlock::new()
                                            .text(if done { "✓" } else { num })
                                            .font_size(12.5)
                                            .foreground(dot_color)
                                            .horizontal_alignment(HorizontalAlignment::Center)
                                            .vertical_alignment(VerticalAlignment::Center),
                                    ),
                                StackPanel::new().spacing(6.0).grid_column(1).children(body),
                            )),
                    )
                    .into()
            };

        let s1 = step_card(
            "1",
            "Virtual audio devices",
            &format!(
                "RustMix attaches 5 virtual endpoints (Game, Chat, Media, Aux, Mic) while running. Current status: {}",
                self.virtual_status
            ),
            devices_ok,
            None,
        );
        let s2 = step_card(
            "2",
            "Set Windows default audio devices",
            "Set Speakers (RustMix - Game) as default output and Microphone (RustMix - Mic) as default input so apps flow through RustMix automatically.",
            defaults_ok,
            Some(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(8.0)
                    .children((Button::new()
                        .content(if defaults_ok {
                            "Defaults configured"
                        } else {
                            "Auto-set defaults"
                        })
                        .is_enabled(!defaults_ok)
                        .on_click(ctx.message(Msg::AutoSetDefaults)),))
                    .into(),
            ),
        );
        let s3 = step_card(
            "3",
            "Choose your physical headphones & microphone",
            &format!(
                "Output (Master): {master_dev}\nMicrophone input: {mic_dev}\nChange these anytime in the Mixer's Device dropdowns."
            ),
            true,
            None,
        );
        let s4 = step_card(
            "4",
            "Route apps between channels",
            "Open Mixer and drag any active app chip (like Spotify, Discord, or a game) between Game, Chat, Media, and Aux. Each channel applies its own volume, mute, and EQ.",
            false,
            Some(
                Button::new()
                    .content("Open Mixer")
                    .on_click(ctx.message(Msg::Navigate(Some("mixer".to_owned()))))
                    .into(),
            ),
        );
        let s5 = step_card(
            "5",
            "Tune EQ, Mic DSP & Updates",
            "Click any channel title or sidebar entry to customize its 5-band Parametric EQ, Spatial Audio, Volume Boost, Smart Volume, or Mic Noise Gate & Compressor. When an update is available, a red \"1\" badge appears on Settings.",
            false,
            Some(
                Button::new()
                    .content("Open Settings")
                    .on_click(ctx.message(Msg::Navigate(Some("settings".to_owned()))))
                    .into(),
            ),
        );

        Border::new()
            .padding(24.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .content(
                Grid::new()
                    .rows([GridLength::Auto, GridLength::Star(1.0)])
                    .row_spacing(16.0)
                    .children((
                        Grid::new()
                            .columns([GridLength::Star(1.0), GridLength::Auto])
                            .grid_row(0)
                            .children((
                                StackPanel::new()
                                    .spacing(4.0)
                                    .grid_column(0)
                                    .children((
                                        TextBlock::new().text("Setup guide").font_size(26.0),
                                        TextBlock::new()
                                            .text("Quick walkthrough to get RustMix routing audio in under a minute.")
                                            .font_size(12.5)
                                            .foreground(self.muted_text()),
                                    )),
                                Button::new()
                                    .content("Back to Mixer")
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .on_click(ctx.message(Msg::Navigate(Some("mixer".to_owned()))))
                                    .grid_column(1),
                            )),
                        ScrollViewer::new()
                            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                            .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                            .grid_row(1)
                            .content(
                                StackPanel::new()
                                    .spacing(10.0)
                                    .children((s1, s2, s3, s4, s5)),
                            ),
                    )),
            )
            .into()
    }

    fn build_changelog_page(&self, ctx: &ViewContext<Self>) -> View {
        let accent = self.accent_color();
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let text_fg = if is_dark {
            Color {
                a: 255,
                r: 238,
                g: 240,
                b: 245,
            }
        } else {
            Color {
                a: 255,
                r: 24,
                g: 26,
                b: 32,
            }
        };
        let up = self
            .updater_state
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();

        let (tag_label, channel_label, size_label, body_text, has_update) =
            if let Some(info) = &up.available {
                let mb = info.setup_size as f64 / (1024.0 * 1024.0);
                let notes = if info.notes_full.trim().is_empty() {
                    info.notes_summary.clone()
                } else {
                    info.notes_full.clone()
                };
                (
                    info.tag.clone(),
                    self.config.update_channel.label().to_owned(),
                    if info.setup_size > 0 {
                        format!("{mb:.1} MB")
                    } else {
                        "Installer".to_owned()
                    },
                    notes,
                    true,
                )
            } else {
                (
                    format!("v{}", env!("CARGO_PKG_VERSION")),
                    self.config.update_channel.label().to_owned(),
                    "Up to date".to_owned(),
                    "No newer release is currently available on your selected channel.".to_owned(),
                    false,
                )
            };

        let mut note_views: Vec<View> = Vec::new();
        for raw_line in body_text.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                note_views.push(Rectangle::new().height(4.0).into());
                continue;
            }
            if let Some(h) = line
                .strip_prefix("### ")
                .or_else(|| line.strip_prefix("## "))
                .or_else(|| line.strip_prefix("# "))
            {
                note_views.push(
                    TextBlock::new()
                        .text(h.trim())
                        .font_size(15.0)
                        .foreground(accent)
                        .text_wrapping(TextWrapping::Wrap)
                        .into(),
                );
            } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
                let clean = item.replace("**", "").replace('`', "");
                note_views.push(
                    Grid::new()
                        .columns([GridLength::Pixel(18.0), GridLength::Star(1.0)])
                        .column_spacing(8.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .children((
                            StackPanel::new()
                                .spacing(0.0)
                                .vertical_alignment(VerticalAlignment::Top)
                                .grid_column(0)
                                .children((
                                    Rectangle::new().height(7.0),
                                    Ellipse::new()
                                        .width(5.0)
                                        .height(5.0)
                                        .fill(accent)
                                        .horizontal_alignment(HorizontalAlignment::Center),
                                )),
                            Border::new()
                                .padding(0.0)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .grid_column(1)
                                .content(
                                    TextBlock::new()
                                        .text(clean)
                                        .font_size(13.0)
                                        .foreground(text_fg)
                                        .text_wrapping(TextWrapping::Wrap)
                                        .horizontal_alignment(HorizontalAlignment::Stretch),
                                ),
                        ))
                        .into(),
                );
            } else {
                let clean = line.replace("**", "").replace('`', "");
                note_views.push(
                    TextBlock::new()
                        .text(clean)
                        .font_size(13.0)
                        .foreground(text_fg)
                        .opacity(0.9)
                        .text_wrapping(TextWrapping::Wrap)
                        .into(),
                );
            }
        }

        let badge_bg = Color {
            a: if is_dark { 42 } else { 26 },
            r: accent.r,
            g: accent.g,
            b: accent.b,
        };

        let mut action_children: Vec<View> = Vec::new();
        if has_update {
            action_children.push(
                Border::new()
                    .background(accent)
                    .corner_radius(6.0)
                    .padding(10.0)
                    .on_pointer_pressed(ctx.callback(|_: PointerEventInfo| Msg::InstallUpdate))
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(8.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .children((
                                FontIcon::new()
                                    .glyph("\u{E896}")
                                    .font_size(13.0)
                                    .foreground(Color {
                                        a: 255,
                                        r: 18,
                                        g: 18,
                                        b: 22,
                                    }),
                                TextBlock::new()
                                    .text(if up.busy {
                                        "Downloading & verifying…"
                                    } else {
                                        "Install update"
                                    })
                                    .font_size(13.0)
                                    .foreground(Color {
                                        a: 255,
                                        r: 18,
                                        g: 18,
                                        b: 22,
                                    }),
                            )),
                    )
                    .into(),
            );
            action_children.push(
                Button::new()
                    .content("Later")
                    .vertical_alignment(VerticalAlignment::Center)
                    .on_click(ctx.message(Msg::Navigate(Some("mixer".to_owned()))))
                    .into(),
            );
        } else {
            action_children.push(
                Button::new()
                    .content("Check for updates")
                    .vertical_alignment(VerticalAlignment::Center)
                    .on_click(ctx.message(Msg::CheckForUpdates))
                    .into(),
            );
        }

        let mut progress_views: Vec<View> = Vec::new();
        if let Some(pct) = up.progress_pct {
            let frac = (pct / 100.0).clamp(0.0, 1.0);
            progress_views.push(
                StackPanel::new()
                    .spacing(6.0)
                    .children((
                        Grid::new()
                            .columns([GridLength::Star(1.0), GridLength::Auto])
                            .children((
                                TextBlock::new()
                                    .text(up.status.as_str())
                                    .font_size(12.0)
                                    .foreground(self.muted_text())
                                    .text_wrapping(TextWrapping::Wrap)
                                    .grid_column(0),
                                TextBlock::new()
                                    .text(format!("{pct:.0}%"))
                                    .font_size(12.0)
                                    .foreground(accent)
                                    .grid_column(1),
                            )),
                        Border::new()
                            .height(6.0)
                            .corner_radius(3.0)
                            .background(self.subtle_surface())
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .content(
                                Rectangle::new()
                                    .height(6.0)
                                    .width((frac * 620.0).max(6.0))
                                    .radius_x(3.0)
                                    .radius_y(3.0)
                                    .fill(accent)
                                    .horizontal_alignment(HorizontalAlignment::Left),
                            ),
                    ))
                    .into(),
            );
        }

        Border::new()
            .padding(24.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .content(
                Grid::new()
                    .rows([
                        GridLength::Auto,
                        GridLength::Star(1.0),
                        GridLength::Auto,
                    ])
                    .row_spacing(16.0)
                    .children((
                        Grid::new()
                            .columns([GridLength::Star(1.0), GridLength::Auto])
                            .grid_row(0)
                            .children((
                                StackPanel::new()
                                    .spacing(6.0)
                                    .grid_column(0)
                                    .children((
                                        StackPanel::new()
                                            .orientation(Orientation::Horizontal)
                                            .spacing(12.0)
                                            .vertical_alignment(VerticalAlignment::Center)
                                            .children((
                                                TextBlock::new()
                                                    .text("What's new")
                                                    .font_size(26.0),
                                                Border::new()
                                                    .background(badge_bg)
                                                    .border_brush(accent)
                                                    .border_thickness(1.0)
                                                    .corner_radius(12.0)
                                                    .padding(4.0)
                                                    .vertical_alignment(
                                                        VerticalAlignment::Center,
                                                    )
                                                    .content(
                                                        TextBlock::new()
                                                            .text(&tag_label)
                                                            .font_size(12.0)
                                                            .foreground(accent),
                                                    ),
                                            )),
                                        TextBlock::new()
                                            .text(if has_update {
                                                format!(
                                                    "Current: v{}  →  New: {} · {channel_label} channel · {size_label} · SHA-256 verified",
                                                    env!("CARGO_PKG_VERSION"),
                                                    tag_label
                                                )
                                            } else {
                                                format!(
                                                    "Installed: v{} · {channel_label} channel · {size_label}",
                                                    env!("CARGO_PKG_VERSION")
                                                )
                                            })
                                            .font_size(12.0)
                                            .foreground(self.muted_text()),
                                    )),
                                Button::new()
                                    .content("Back to Mixer")
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .on_click(ctx.message(Msg::Navigate(Some("mixer".to_owned()))))
                                    .grid_column(1),
                            )),
                        Border::new()
                            .background(self.card_bg())
                            .border_brush(self.card_border())
                            .border_thickness(1.0)
                            .corner_radius(10.0)
                            .padding(20.0)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .vertical_alignment(VerticalAlignment::Stretch)
                            .grid_row(1)
                            .content(
                                ScrollViewer::new()
                                    .horizontal_scroll_bar_visibility(
                                        ScrollBarVisibility::Disabled,
                                    )
                                    .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                                    .content(
                                        StackPanel::new()
                                            .spacing(8.0)
                                            .children(note_views),
                                    ),
                            ),
                        StackPanel::new()
                            .spacing(12.0)
                            .grid_row(2)
                            .children((
                                StackPanel::new().children(progress_views),
                                StackPanel::new()
                                    .orientation(Orientation::Horizontal)
                                    .spacing(10.0)
                                    .children(action_children),
                            )),
                    )),
            )
            .into()
    }

    fn collapsible_settings_section(
        &self,
        idx: usize,
        glyph: &'static str,
        title: &str,
        subtitle: &str,
        body: View,
        ctx: &ViewContext<Self>,
    ) -> View {
        let open = self.settings_open.get(idx).copied().unwrap_or(true);
        let accent = self.accent_color();
        let chevron = if open { "\u{E70D}" } else { "\u{E76C}" };
        let header = Border::new()
            .padding(2.0)
            .background(Color {
                a: 1,
                r: 0,
                g: 0,
                b: 0,
            })
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .on_pointer_pressed(
                ctx.callback(move |_: PointerEventInfo| Msg::ToggleSettingsSection(idx)),
            )
            .content(
                Grid::new()
                    .columns([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
                    .column_spacing(12.0)
                    .children((
                        FontIcon::new()
                            .glyph(glyph)
                            .font_size(16.0)
                            .foreground(accent)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(0),
                        StackPanel::new().spacing(1.0).grid_column(1).children((
                            TextBlock::new().text(title).font_size(15.5),
                            TextBlock::new()
                                .text(subtitle)
                                .font_size(11.5)
                                .foreground(self.muted_text()),
                        )),
                        FontIcon::new()
                            .glyph(chevron)
                            .font_size(11.0)
                            .foreground(self.muted_text())
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(2),
                    )),
            );

        let mut rows: Vec<View> = vec![header.into()];
        if open {
            rows.push(
                Rectangle::new()
                    .height(1.0)
                    .fill(self.card_border())
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .into(),
            );
            rows.push(body);
        }
        self.settings_card(
            StackPanel::new()
                .spacing(12.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children(rows)
                .into(),
        )
        .into()
    }

    fn build_device_manager_body(&self, ctx: &ViewContext<Self>) -> View {
        let lang = self.config.language;
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let accent = self.accent_color();
        let text_fg = if is_dark {
            Color {
                a: 255,
                r: 242,
                g: 244,
                b: 248,
            }
        } else {
            Color {
                a: 255,
                r: 22,
                g: 24,
                b: 30,
            }
        };
        let row_bg = if is_dark {
            Color {
                a: 24,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 14,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let subtle_border = self.card_border();

        let tabs: [(ChannelId, &str); 6] = [
            (ChannelId::Master, "Master"),
            (ChannelId::Game, lang.tr("Game", "Juego")),
            (ChannelId::Chat, "Chat"),
            (ChannelId::Media, lang.tr("Media", "Multimedia")),
            (ChannelId::Aux, "Aux"),
            (ChannelId::Mic, lang.tr("Mic", "Micrófono")),
        ];
        let tab_views: Vec<View> = tabs
            .into_iter()
            .map(|(ch_id, label)| {
                let active = self.dm_channel == ch_id;
                Border::new()
                    .corner_radius(6.0)
                    .padding(windows_reactor::Thickness::new(10.0, 5.0, 10.0, 5.0))
                    .background(if active {
                        Color {
                            a: if is_dark { 46 } else { 32 },
                            r: accent.r,
                            g: accent.g,
                            b: accent.b,
                        }
                    } else {
                        Color {
                            a: 0,
                            r: 0,
                            g: 0,
                            b: 0,
                        }
                    })
                    .border_brush(if active { accent } else { subtle_border })
                    .border_thickness(1.0)
                    .pointer_cursor(InputSystemCursorShape::Arrow)
                    .on_pointer_pressed(
                        ctx.callback(move |_: PointerEventInfo| Msg::SelectDmChannel(ch_id)),
                    )
                    .content(
                        TextBlock::new()
                            .text(label)
                            .font_size(12.0)
                            .foreground(if active { accent } else { text_fg })
                            .vertical_alignment(VerticalAlignment::Center),
                    )
                    .into()
            })
            .collect();

        let dm = &self.config.device_manager;
        let entries = dm.priority_entries_for(self.dm_channel);
        let total = entries.len();
        let active_ch = self.dm_channel;
        let mut connected_seen = 0usize;

        let mut priority_rows: Vec<View> = Vec::with_capacity(entries.len().max(1));
        if entries.is_empty() {
            priority_rows.push(
                TextBlock::new()
                    .text(lang.tr(
                        "No devices recorded for this channel yet.",
                        "Aún no hay dispositivos registrados para este canal.",
                    ))
                    .font_size(12.0)
                    .foreground(self.muted_text())
                    .into(),
            );
        } else {
            for (idx, entry) in entries.into_iter().enumerate() {
                let drag_ref = self.dm_drag.as_ref();
                let is_dragging =
                    drag_ref.is_some_and(|d| d.name.eq_ignore_ascii_case(&entry.name));
                let active_target_idx = drag_ref.and_then(|d| d.target_idx);
                let drag_source_idx = drag_ref.map(|d| d.source_idx);
                let is_hovered = self.dm_hover_row == Some(idx);
                let is_drop_target = drag_ref.is_some()
                    && !is_dragging
                    && active_target_idx.unwrap_or(usize::MAX) == idx;
                let indicator_above =
                    is_drop_target && drag_source_idx.is_some_and(|src| idx < src);
                let indicator_below =
                    is_drop_target && drag_source_idx.is_some_and(|src| idx > src);
                let es = lang == AppLanguage::Spanish;
                let connector = entry.connector;
                let role_badge = if entry.connected {
                    connected_seen += 1;
                    match connected_seen {
                        1 => Some(lang.tr("Current", "Actual")),
                        2 => Some(lang.tr("Next", "Siguiente")),
                        _ => None,
                    }
                } else {
                    Some(lang.tr("Disconnected", "Desconectado"))
                };
                let dot_color = if entry.connected {
                    Color {
                        a: 255,
                        r: 59,
                        g: 165,
                        b: 92,
                    }
                } else {
                    Color {
                        a: 130,
                        r: 140,
                        g: 146,
                        b: 158,
                    }
                };
                let icon_box_bg = if entry.connected {
                    Color {
                        a: if is_dark { 30 } else { 20 },
                        r: 255,
                        g: 255,
                        b: 255,
                    }
                } else {
                    Color {
                        a: if is_dark { 18 } else { 12 },
                        r: 255,
                        g: 255,
                        b: 255,
                    }
                };
                let icon_fg = if entry.connected {
                    if connector == device_manager::DeviceConnector::Bluetooth {
                        Color {
                            a: 255,
                            r: 86,
                            g: 166,
                            b: 255,
                        }
                    } else {
                        text_fg
                    }
                } else {
                    self.muted_text()
                };
                let name_drag = entry.name.clone();
                let name_drop = entry.name.clone();
                let entry_connected = entry.connected;
                let name_up = entry.name.clone();
                let name_down = entry.name.clone();
                let name_excl = entry.name.clone();

                let badge_view: View = if let Some(lbl) = role_badge {
                    let is_curr = lbl == lang.tr("Current", "Actual");
                    Border::new()
                        .corner_radius(10.0)
                        .padding(windows_reactor::Thickness::new(7.0, 2.0, 7.0, 2.0))
                        .background(if is_curr {
                            Color {
                                a: if is_dark { 48 } else { 32 },
                                r: accent.r,
                                g: accent.g,
                                b: accent.b,
                            }
                        } else {
                            Color {
                                a: 28,
                                r: 255,
                                g: 255,
                                b: 255,
                            }
                        })
                        .vertical_alignment(VerticalAlignment::Center)
                        .content(
                            TextBlock::new()
                                .text(lbl)
                                .font_size(11.0)
                                .foreground(if is_curr { accent } else { self.muted_text() }),
                        )
                        .into()
                } else {
                    Rectangle::new().width(0.0).height(0.0).into()
                };

                let row_bg_eff = if is_drop_target {
                    Color {
                        a: if is_dark { 44 } else { 28 },
                        r: accent.r,
                        g: accent.g,
                        b: accent.b,
                    }
                } else if is_hovered {
                    if is_dark {
                        Color {
                            a: 38,
                            r: 255,
                            g: 255,
                            b: 255,
                        }
                    } else {
                        Color {
                            a: 24,
                            r: 0,
                            g: 0,
                            b: 0,
                        }
                    }
                } else {
                    row_bg
                };

                let row_border = if is_drop_target || is_dragging {
                    accent
                } else if is_hovered {
                    Color {
                        a: if is_dark { 58 } else { 42 },
                        r: 255,
                        g: 255,
                        b: 255,
                    }
                } else {
                    subtle_border
                };

                let drop_indicator_top: View = if indicator_above {
                    Rectangle::new()
                        .height(2.5)
                        .fill(accent)
                        .radius_x(1.25)
                        .radius_y(1.25)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .into()
                } else {
                    Rectangle::new().height(0.0).into()
                };
                let drop_indicator_bottom: View = if indicator_below {
                    Rectangle::new()
                        .height(2.5)
                        .fill(accent)
                        .radius_x(1.25)
                        .radius_y(1.25)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .into()
                } else {
                    Rectangle::new().height(0.0).into()
                };

                let row_card = Border::new()
                    .corner_radius(7.0)
                    .padding(windows_reactor::Thickness::new(10.0, 7.0, 8.0, 7.0))
                    .background(row_bg_eff)
                    .border_brush(row_border)
                    .border_thickness(if is_drop_target { 1.5 } else { 1.0 })
                    .opacity(if is_dragging { 0.40 } else { 1.0 })
                    .pointer_cursor(InputSystemCursorShape::Arrow)
                    .on_pointer_entered(
                        ctx.callback(move |_: PointerEventInfo| Msg::HoverDeviceRow(Some(idx))),
                    )
                    .on_pointer_exited(
                        ctx.callback(move |_: PointerEventInfo| Msg::HoverDeviceRow(None)),
                    )
                    .on_pointer_pressed(ctx.callback(move |ev: PointerEventInfo| {
                        Msg::StartDeviceDrag {
                            name: name_drag.clone(),
                            source_idx: idx,
                            connector,
                            connected: entry_connected,
                            x: ev.window_x,
                            y: ev.window_y,
                        }
                    }))
                    .on_pointer_released(ctx.callback(move |_: PointerEventInfo| {
                        Msg::DropDevicePriority {
                            channel: active_ch,
                            target_name: Some(name_drop.clone()),
                        }
                    }))
                    .content(
                        Grid::new()
                            .columns([
                                GridLength::Auto,
                                GridLength::Auto,
                                GridLength::Auto,
                                GridLength::Auto,
                                GridLength::Star(1.0),
                                GridLength::Auto,
                                GridLength::Auto,
                            ])
                            .column_spacing(9.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .children((
                                FontIcon::new()
                                    .glyph("\u{E700}")
                                    .font_size(11.0)
                                    .foreground(if is_hovered {
                                        text_fg
                                    } else {
                                        self.muted_text()
                                    })
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .grid_column(0),
                                TextBlock::new()
                                    .text(format!("{}", idx + 1))
                                    .font_size(11.5)
                                    .foreground(self.muted_text())
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .grid_column(1),
                                Border::new()
                                    .width(28.0)
                                    .height(28.0)
                                    .corner_radius(6.0)
                                    .background(icon_box_bg)
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .grid_column(2)
                                    .content(
                                        FontIcon::new()
                                            .glyph(connector.glyph())
                                            .font_size(14.0)
                                            .foreground(icon_fg)
                                            .horizontal_alignment(HorizontalAlignment::Center)
                                            .vertical_alignment(VerticalAlignment::Center),
                                    ),
                                Ellipse::new()
                                    .width(7.0)
                                    .height(7.0)
                                    .fill(dot_color)
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .grid_column(3),
                                StackPanel::new()
                                    .spacing(1.0)
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .grid_column(4)
                                    .children((
                                        TextBlock::new()
                                            .text(entry.name)
                                            .font_size(12.5)
                                            .foreground(if entry.connected {
                                                text_fg
                                            } else {
                                                self.muted_text()
                                            }),
                                        TextBlock::new()
                                            .text(connector.label(es))
                                            .font_size(10.5)
                                            .foreground(self.muted_text()),
                                    )),
                                Border::new()
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .content(badge_view)
                                    .grid_column(5),
                                StackPanel::new()
                                    .orientation(Orientation::Horizontal)
                                    .spacing(4.0)
                                    .grid_column(6)
                                    .children((
                                        Button::new().content("↑").is_enabled(idx > 0).on_click(
                                            ctx.message(Msg::MoveDevicePriority {
                                                channel: active_ch,
                                                name: name_up,
                                                delta: -1,
                                            }),
                                        ),
                                        Button::new()
                                            .content("↓")
                                            .is_enabled(idx + 1 < total)
                                            .on_click(ctx.message(Msg::MoveDevicePriority {
                                                channel: active_ch,
                                                name: name_down,
                                                delta: 1,
                                            })),
                                        Button::new()
                                            .content(lang.tr("Exclude", "Excluir"))
                                            .on_click(ctx.message(Msg::ExcludeDevice(name_excl))),
                                    )),
                            )),
                    );

                priority_rows.push(
                    StackPanel::new()
                        .spacing(3.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .children((drop_indicator_top, row_card, drop_indicator_bottom))
                        .into(),
                );
            }
        }

        let excluded_views: Vec<View> = if dm.excluded_devices.is_empty() {
            vec![TextBlock::new()
                .text(lang.tr(
                    "No user-excluded devices. Virtual RustMix endpoints are always auto-excluded.",
                    "Sin dispositivos excluidos manualmente. Los dispositivos virtuales RustMix siempre se excluyen.",
                ))
                .font_size(12.0)
                .foreground(self.muted_text())
                .text_wrapping(TextWrapping::Wrap)
                .into()]
        } else {
            dm.excluded_devices
                .iter()
                .map(|name| {
                    let restore_name = name.clone();
                    let excl_conn = dm.connector_for(name, active_ch == ChannelId::Mic);
                    let es = lang == AppLanguage::Spanish;
                    Border::new()
                        .corner_radius(7.0)
                        .padding(windows_reactor::Thickness::new(10.0, 6.0, 8.0, 6.0))
                        .background(row_bg)
                        .border_brush(subtle_border)
                        .border_thickness(1.0)
                        .content(
                            Grid::new()
                                .columns([
                                    GridLength::Auto,
                                    GridLength::Star(1.0),
                                    GridLength::Auto,
                                ])
                                .column_spacing(9.0)
                                .vertical_alignment(VerticalAlignment::Center)
                                .children((
                                    Border::new()
                                        .width(26.0)
                                        .height(26.0)
                                        .corner_radius(6.0)
                                        .background(Color {
                                            a: if is_dark { 18 } else { 12 },
                                            r: 255,
                                            g: 255,
                                            b: 255,
                                        })
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .grid_column(0)
                                        .content(
                                            FontIcon::new()
                                                .glyph(excl_conn.glyph())
                                                .font_size(13.0)
                                                .foreground(self.muted_text())
                                                .horizontal_alignment(HorizontalAlignment::Center)
                                                .vertical_alignment(VerticalAlignment::Center),
                                        ),
                                    StackPanel::new()
                                        .spacing(1.0)
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .grid_column(1)
                                        .children((
                                            TextBlock::new()
                                                .text(name.clone())
                                                .font_size(12.5)
                                                .foreground(self.muted_text()),
                                            TextBlock::new()
                                                .text(excl_conn.label(es))
                                                .font_size(10.5)
                                                .foreground(self.muted_text()),
                                        )),
                                    Button::new()
                                        .content(lang.tr("Restore", "Restaurar"))
                                        .on_click(ctx.message(Msg::RestoreDevice(restore_name)))
                                        .grid_column(2),
                                )),
                        )
                        .into()
                })
                .collect()
        };

        Border::new()
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .on_pointer_moved(ctx.callback(|ev: PointerEventInfo| Msg::MoveDeviceDrag {
                x: ev.window_x,
                y: ev.window_y,
            }))
            .on_pointer_released(ctx.callback(move |_: PointerEventInfo| {
                Msg::DropDevicePriority {
                    channel: active_ch,
                    target_name: None,
                }
            }))
            .content(
                StackPanel::new()
                    .spacing(12.0)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .children((
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(6.0)
                    .children(tab_views),
                Grid::new()
                    .columns([GridLength::Auto, GridLength::Auto, GridLength::Star(1.0)])
                    .column_spacing(24.0)
                    .children((
                        self.build_accent_toggle(
                            Some(lang.tr("Auto-switch fallback", "Cambio automático de respaldo")),
                            dm.auto_switch_fallback,
                            true,
                            lang.tr("On", "Sí"),
                            lang.tr("Off", "No"),
                            Msg::ToggleAutoSwitchFallback(!dm.auto_switch_fallback),
                            ctx,
                        )
                        .grid_column(0),
                        self.build_accent_toggle(
                            Some(lang.tr("Only connected devices", "Solo conectados")),
                            dm.only_connected_devices,
                            true,
                            lang.tr("On", "Sí"),
                            lang.tr("Off", "No"),
                            Msg::ToggleOnlyConnectedDevices(!dm.only_connected_devices),
                            ctx,
                        )
                        .grid_column(1),
                    )),
                TextBlock::new()
                    .text(lang.tr(
                        "Priority order (drag a row or use ↑/↓ to reorder; top connected device wins)",
                        "Orden de prioridad (arrastra una fila o usa ↑/↓ para reordenar; el primero conectado gana)",
                    ))
                    .font_size(11.5)
                    .foreground(self.muted_text()),
                StackPanel::new().spacing(6.0).children(priority_rows),
                Rectangle::new()
                    .height(1.0)
                    .fill(subtle_border)
                    .horizontal_alignment(HorizontalAlignment::Stretch),
                TextBlock::new()
                    .text(lang.tr("Excluded devices", "Dispositivos excluidos"))
                    .font_size(13.5)
                    .foreground(text_fg),
                StackPanel::new().spacing(6.0).children(excluded_views),
            )),
            )
            .into()
    }

    #[allow(clippy::too_many_lines)]
    fn build_settings_page(&self, ctx: &ViewContext<Self>) -> View {
        let lang = self.config.language;
        let cur_theme = self.config.effective_theme();
        let accent = self.accent_color();
        let [ar, ag, ab] = self.config.accent_rgb;
        let hex = format!("#{ar:02X}{ag:02X}{ab:02X}");

        let lang_idx = match self.config.language {
            AppLanguage::System => Some(0),
            AppLanguage::English => Some(1),
            AppLanguage::Spanish => Some(2),
        };
        let theme_idx = match cur_theme {
            ThemeMode::System => Some(0),
            ThemeMode::Light => Some(1),
            ThemeMode::Dark => Some(2),
        };
        let mat_idx = match self.config.backdrop {
            BackdropKind::Mica => Some(0),
            BackdropKind::MicaAlt => Some(1),
            BackdropKind::Acrylic => Some(2),
            BackdropKind::None => Some(3),
        };

        let lang_label = match lang_idx {
            Some(0) => lang.tr("System (auto)", "Sistema (auto)"),
            Some(1) => "English",
            _ => "Español",
        };
        let theme_label = match theme_idx {
            Some(0) => lang.tr("System", "Sistema"),
            Some(1) => lang.tr("Light", "Claro"),
            _ => lang.tr("Dark", "Oscuro"),
        };
        let mat_label = match mat_idx {
            Some(0) => "Mica",
            Some(1) => "Mica Alt",
            Some(2) => "Acrylic",
            _ => lang.tr("Solid", "Sólido"),
        };

        let general_body: View = StackPanel::new()
            .spacing(14.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .children((
                Grid::new()
                    .columns([GridLength::Star(1.0); 3])
                    .column_spacing(14.0)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .children((
                        self.build_accent_dropdown(
                            DropdownId::Language,
                            Some(lang.tr("Language", "Idioma")),
                            lang_label,
                            lang.tr("Language", "Idioma"),
                            true,
                            ctx,
                        )
                        .grid_column(0),
                        self.build_accent_dropdown(
                            DropdownId::Theme,
                            Some(lang.tr("Theme", "Tema")),
                            theme_label,
                            lang.tr("Theme", "Tema"),
                            true,
                            ctx,
                        )
                        .grid_column(1),
                        self.build_accent_dropdown(
                            DropdownId::Backdrop,
                            Some(lang.tr("Window material", "Material de ventana")),
                            mat_label,
                            lang.tr("Window material", "Material de ventana"),
                            true,
                            ctx,
                        )
                        .grid_column(2),
                    )),
                self.build_accent_toggle(
                    Some(lang.tr(
                        "Show WASAPI debug status in Mixer",
                        "Mostrar estado de depuración WASAPI en el Mezclador",
                    )),
                    self.config.show_debug_status,
                    true,
                    lang.tr("On", "Sí"),
                    lang.tr("Off", "No"),
                    Msg::ToggleDebugStatus(!self.config.show_debug_status),
                    ctx,
                ),
            ))
            .into();

        // Sleek transparent continuous Fluent hue ring toggled by clicking the boxless logo.
        let wheel_view: View = if self.show_color_wheel {
            const RING_PX: f64 = 160.0;
            const HALF: f64 = RING_PX * 0.5;
            const TRACK_R: f64 = 66.0;
            let (cur_h, _cur_s) = rgb_to_hs([ar, ag, ab]);
            let rad = cur_h.to_radians();
            let ind_x = HALF + TRACK_R * rad.cos() - 10.0;
            let ind_y = HALF + TRACK_R * rad.sin() - 10.0;
            let pick_at = |x: f64, y: f64| -> Msg {
                let dx = x - HALF;
                let dy = y - HALF;
                let hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                Msg::SetAccent(hsl_to_rgb(hue, 0.88, 0.56))
            };
            let ring_img = ensure_hue_ring_png().and_then(|p| Image::new().source_file(p).ok());
            let mut layers: Vec<View> = Vec::new();
            if let Some(img) = ring_img {
                layers.push(
                    img.width(RING_PX)
                        .height(RING_PX)
                        .is_hit_test_visible(false)
                        .canvas_left(0.0)
                        .canvas_top(0.0)
                        .into(),
                );
            }
            // Centered live hex readout in the hollow transparent middle
            layers.push(
                Border::new()
                    .width(RING_PX)
                    .height(RING_PX)
                    .is_hit_test_visible(false)
                    .canvas_left(0.0)
                    .canvas_top(0.0)
                    .content(
                        StackPanel::new()
                            .spacing(4.0)
                            .horizontal_alignment(HorizontalAlignment::Center)
                            .vertical_alignment(VerticalAlignment::Center)
                            .children((
                                Ellipse::new()
                                    .width(24.0)
                                    .height(24.0)
                                    .fill(accent)
                                    .horizontal_alignment(HorizontalAlignment::Center),
                                TextBlock::new()
                                    .text(hex.as_str())
                                    .font_size(12.0)
                                    .foreground(self.muted_text())
                                    .horizontal_alignment(HorizontalAlignment::Center),
                            )),
                    )
                    .into(),
            );
            // Clean Fluent selector thumb gliding along the hue ring
            layers.push(
                Border::new()
                    .width(20.0)
                    .height(20.0)
                    .corner_radius(10.0)
                    .background(accent)
                    .border_brush(Color {
                        a: 255,
                        r: 255,
                        g: 255,
                        b: 255,
                    })
                    .border_thickness(2.5)
                    .is_hit_test_visible(false)
                    .canvas_left(ind_x.clamp(0.0, RING_PX - 20.0))
                    .canvas_top(ind_y.clamp(0.0, RING_PX - 20.0))
                    .into(),
            );
            Border::new()
                .width(RING_PX)
                .height(RING_PX)
                .background(Color {
                    a: 1,
                    r: 0,
                    g: 0,
                    b: 0,
                })
                .horizontal_alignment(HorizontalAlignment::Left)
                .on_pointer_pressed(ctx.callback(move |ev: PointerEventInfo| pick_at(ev.x, ev.y)))
                .on_pointer_moved(ctx.callback(move |ev: PointerEventInfo| {
                    if ev.is_left_button_pressed {
                        pick_at(ev.x, ev.y)
                    } else {
                        Msg::Noop
                    }
                }))
                .content(
                    Canvas::new()
                        .width(RING_PX)
                        .height(RING_PX)
                        .children(layers),
                )
                .into()
        } else {
            StackPanel::new().into()
        };
        let appearance_body: View = StackPanel::new()
            .spacing(12.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .children((
                Grid::new()
                    .columns([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
                    .column_spacing(14.0)
                    .children((
                        Border::new()
                            .padding(2.0)
                            .background(Color {
                                a: 0,
                                r: 0,
                                g: 0,
                                b: 0,
                            })
                            .on_pointer_pressed(
                                ctx.callback(|_: PointerEventInfo| Msg::ToggleColorWheel),
                            )
                            .content(draw_logo_mark(accent, 42.0))
                            .grid_column(0),
                        StackPanel::new()
                            .spacing(3.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(1)
                            .children((
                                TextBlock::new()
                                    .text(format!(
                                        "{}  {hex}",
                                        lang.tr("Accent color", "Color de acento")
                                    ))
                                    .font_size(14.0),
                                TextBlock::new()
                                    .text(lang.tr(
                                        "Click the logo to open or close the chromatic colour wheel.",
                                        "Pulsa el logo para abrir o cerrar la rueda cromática.",
                                    ))
                                    .font_size(12.0)
                                    .foreground(self.muted_text())
                                    .text_wrapping(TextWrapping::Wrap),
                            )),
                        Button::new()
                            .content(lang.tr("Reset", "Restablecer"))
                            .vertical_alignment(VerticalAlignment::Center)
                            .on_click(ctx.message(Msg::ResetAccent))
                            .grid_column(2),
                    )),
                wheel_view,
            ))
            .into();
        let startup_body: View = Grid::new()
            .columns([GridLength::Star(1.0); 3])
            .column_spacing(14.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .children((
                self.build_accent_toggle(
                    Some(lang.tr("Start with Windows", "Iniciar con Windows")),
                    self.config.start_with_windows,
                    true,
                    lang.tr("On", "Sí"),
                    lang.tr("Off", "No"),
                    Msg::ToggleStartWithWindows(!self.config.start_with_windows),
                    ctx,
                )
                .grid_column(0),
                self.build_accent_toggle(
                    Some(lang.tr("Start in background", "Iniciar en bandeja")),
                    self.config.start_in_background,
                    true,
                    lang.tr("On", "Sí"),
                    lang.tr("Off", "No"),
                    Msg::ToggleStartInBackground(!self.config.start_in_background),
                    ctx,
                )
                .grid_column(1),
                self.build_accent_toggle(
                    Some(lang.tr("Minimize to tray on close", "Minimizar al cerrar")),
                    self.config.minimize_to_tray,
                    true,
                    lang.tr("On", "Sí"),
                    lang.tr("Off", "No"),
                    Msg::ToggleMinimizeToTray(!self.config.minimize_to_tray),
                    ctx,
                )
                .grid_column(2),
            ))
            .into();

        let up = self
            .updater_state
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        let ch_idx = match self.config.update_channel {
            updater::UpdateChannel::Stable => Some(0),
            updater::UpdateChannel::Beta => Some(1),
            updater::UpdateChannel::Development => Some(2),
        };
        let mut up_actions: Vec<View> = vec![
            Button::new()
                .content(if up.busy {
                    lang.tr("Working…", "Comprobando…")
                } else {
                    lang.tr("Check now", "Buscar ahora")
                })
                .is_enabled(!up.busy)
                .on_click(ctx.message(Msg::CheckForUpdates))
                .into(),
        ];
        if let Some(ref info) = up.available {
            up_actions.push(
                Button::new()
                    .content(lang.tr("What's new", "Novedades"))
                    .on_click(ctx.message(Msg::OpenChangelog))
                    .into(),
            );
            up_actions.push(
                Button::new()
                    .content(format!("{} {}", lang.tr("Install", "Instalar"), info.tag))
                    .is_enabled(!up.busy)
                    .on_click(ctx.message(Msg::InstallUpdate))
                    .into(),
            );
        }
        let updates_body: View = StackPanel::new()
            .spacing(12.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .children((
                Grid::new()
                    .columns([GridLength::Star(1.0), GridLength::Star(1.0)])
                    .column_spacing(14.0)
                    .children((
                        self.build_accent_dropdown(
                            DropdownId::UpdateChannel,
                            Some(lang.tr("Update channel", "Canal de actualización")),
                            match ch_idx {
                                Some(0) => lang.tr("Stable (main)", "Estable (main)"),
                                Some(1) => "Beta (beta)",
                                _ => {
                                    lang.tr("Development (development)", "Desarrollo (development)")
                                }
                            },
                            lang.tr("Update channel", "Canal de actualización"),
                            true,
                            ctx,
                        )
                        .grid_column(0),
                        self.build_accent_toggle(
                            Some(lang.tr("Check on startup", "Buscar al iniciar")),
                            self.config.check_updates_on_startup,
                            true,
                            lang.tr("On", "Sí"),
                            lang.tr("Off", "No"),
                            Msg::ToggleCheckUpdatesOnStartup(!self.config.check_updates_on_startup),
                            ctx,
                        )
                        .grid_column(1),
                    )),
                TextBlock::new()
                    .text(format!(
                        "{}: v{}  ·  {}  ·  {}: {}",
                        lang.tr("Installed", "Instalada"),
                        env!("CARGO_PKG_VERSION"),
                        up.status,
                        lang.tr("Last checked", "Última comprobación"),
                        up.last_checked
                    ))
                    .font_size(12.0)
                    .foreground(self.muted_text())
                    .text_wrapping(TextWrapping::Wrap),
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(8.0)
                    .children(up_actions),
            ))
            .into();

        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let heading_fg = if is_dark {
            Color {
                a: 255,
                r: 242,
                g: 244,
                b: 248,
            }
        } else {
            Color {
                a: 255,
                r: 22,
                g: 24,
                b: 30,
            }
        };

        let page_content: View = if let Some(cat) = self.settings_category {
            let (cat_glyph, cat_title, cat_sub, cat_body): (&'static str, &str, &str, View) =
                match cat {
                    SettingsCategory::Application => (
                        "\u{E790}",
                        lang.tr("Application", "Aplicación"),
                        lang.tr(
                            "Appearance, window material, accent colour, language, and debug status",
                            "Apariencia, material de ventana, color de acento, idioma y depuración",
                        ),
                        StackPanel::new()
                            .spacing(16.0)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .children((
                                general_body,
                                Rectangle::new()
                                    .height(1.0)
                                    .fill(self.card_border())
                                    .horizontal_alignment(HorizontalAlignment::Stretch),
                                appearance_body,
                            ))
                            .into(),
                    ),
                    SettingsCategory::System => (
                        "\u{E7E8}",
                        lang.tr("System", "Sistema"),
                        lang.tr(
                            "Updates, Windows startup, and system tray behavior",
                            "Actualizaciones, inicio con Windows y comportamiento en bandeja",
                        ),
                        StackPanel::new()
                            .spacing(16.0)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .children((
                                updates_body,
                                Rectangle::new()
                                    .height(1.0)
                                    .fill(self.card_border())
                                    .horizontal_alignment(HorizontalAlignment::Stretch),
                                startup_body,
                            ))
                            .into(),
                    ),
                    SettingsCategory::Devices => (
                        "\u{E7F4}",
                        lang.tr("Devices", "Dispositivos"),
                        lang.tr(
                            "Device Manager: per-channel priority, disconnected history, fallback & exclusions",
                            "Gestor de dispositivos: prioridad por canal, historial, respaldo y exclusiones",
                        ),
                        self.build_device_manager_body(ctx),
                    ),
                };

            let back_btn = Border::new()
                .width(34.0)
                .height(34.0)
                .corner_radius(6.0)
                .background(if is_dark {
                    Color {
                        a: 24,
                        r: 255,
                        g: 255,
                        b: 255,
                    }
                } else {
                    Color {
                        a: 18,
                        r: 0,
                        g: 0,
                        b: 0,
                    }
                })
                .border_brush(self.card_border())
                .border_thickness(1.0)
                .vertical_alignment(VerticalAlignment::Center)
                .pointer_cursor(InputSystemCursorShape::Arrow)
                .on_pointer_pressed(
                    ctx.callback(|_: PointerEventInfo| Msg::OpenSettingsCategory(None)),
                )
                .content(
                    FontIcon::new()
                        .glyph("\u{E72B}")
                        .font_size(14.0)
                        .foreground(heading_fg)
                        .horizontal_alignment(HorizontalAlignment::Center)
                        .vertical_alignment(VerticalAlignment::Center),
                );

            let breadcrumb_root = Border::new()
                .background(Color {
                    a: 1,
                    r: 0,
                    g: 0,
                    b: 0,
                })
                .pointer_cursor(InputSystemCursorShape::Arrow)
                .vertical_alignment(VerticalAlignment::Center)
                .on_pointer_pressed(
                    ctx.callback(|_: PointerEventInfo| Msg::OpenSettingsCategory(None)),
                )
                .content(
                    TextBlock::new()
                        .text(lang.tr("Settings", "Ajustes"))
                        .font_size(24.0)
                        .foreground(self.muted_text())
                        .vertical_alignment(VerticalAlignment::Center),
                );

            StackPanel::new()
                .spacing(16.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(12.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((
                            back_btn,
                            breadcrumb_root,
                            FontIcon::new()
                                .glyph("\u{E76C}")
                                .font_size(13.0)
                                .foreground(self.muted_text())
                                .vertical_alignment(VerticalAlignment::Center),
                            TextBlock::new()
                                .text(cat_title)
                                .font_size(26.0)
                                .foreground(heading_fg)
                                .vertical_alignment(VerticalAlignment::Center),
                        )),
                    self.settings_card(
                        StackPanel::new()
                            .spacing(14.0)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .children((
                                StackPanel::new()
                                    .orientation(Orientation::Horizontal)
                                    .spacing(12.0)
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .children((
                                        FontIcon::new()
                                            .glyph(cat_glyph)
                                            .font_size(18.0)
                                            .foreground(accent)
                                            .vertical_alignment(VerticalAlignment::Center),
                                        StackPanel::new().spacing(2.0).children((
                                            TextBlock::new()
                                                .text(cat_title)
                                                .font_size(16.0)
                                                .foreground(heading_fg),
                                            TextBlock::new()
                                                .text(cat_sub)
                                                .font_size(12.0)
                                                .foreground(self.muted_text()),
                                        )),
                                    )),
                                Rectangle::new()
                                    .height(1.0)
                                    .fill(self.card_border())
                                    .horizontal_alignment(HorizontalAlignment::Stretch),
                                cat_body,
                            ))
                            .into(),
                    ),
                ))
                .into()
        } else {
            let categories: [(SettingsCategory, &'static str, &str, &str); 3] = [
                (
                    SettingsCategory::Application,
                    "\u{E790}",
                    lang.tr("Application", "Aplicación"),
                    lang.tr(
                        "Appearance, window material, accent colour, language, and debug status",
                        "Apariencia, material de ventana, color de acento, idioma y depuración",
                    ),
                ),
                (
                    SettingsCategory::System,
                    "\u{E7E8}",
                    lang.tr("System", "Sistema"),
                    lang.tr(
                        "Updates, Windows startup, and system tray behavior",
                        "Actualizaciones, inicio con Windows y comportamiento en bandeja",
                    ),
                ),
                (
                    SettingsCategory::Devices,
                    "\u{E7F4}",
                    lang.tr("Devices", "Dispositivos"),
                    lang.tr(
                        "Device Manager: per-channel priority, disconnected history, fallback & exclusions",
                        "Gestor de dispositivos: prioridad por canal, historial, respaldo y exclusiones",
                    ),
                ),
            ];
            let cards: Vec<View> = categories
                .into_iter()
                .map(|(cat, glyph, title, sub)| {
                    let hovered = self.hovered_settings_cat == Some(cat);
                    Border::new()
                        .corner_radius(10.0)
                        .padding(windows_reactor::Thickness::new(18.0, 16.0, 16.0, 16.0))
                        .background(if hovered {
                            if is_dark {
                                Color {
                                    a: 42,
                                    r: 255,
                                    g: 255,
                                    b: 255,
                                }
                            } else {
                                Color {
                                    a: 24,
                                    r: 0,
                                    g: 0,
                                    b: 0,
                                }
                            }
                        } else {
                            self.card_bg()
                        })
                        .border_brush(if hovered { accent } else { self.card_border() })
                        .border_thickness(1.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .pointer_cursor(InputSystemCursorShape::Arrow)
                        .on_pointer_entered(ctx.callback(move |_: PointerEventInfo| {
                            Msg::HoverSettingsCategory(Some(cat))
                        }))
                        .on_pointer_exited(
                            ctx.callback(|_: PointerEventInfo| Msg::HoverSettingsCategory(None)),
                        )
                        .on_pointer_pressed(ctx.callback(move |_: PointerEventInfo| {
                            Msg::OpenSettingsCategory(Some(cat))
                        }))
                        .content(
                            Grid::new()
                                .columns([
                                    GridLength::Auto,
                                    GridLength::Star(1.0),
                                    GridLength::Auto,
                                ])
                                .column_spacing(16.0)
                                .vertical_alignment(VerticalAlignment::Center)
                                .children((
                                    Border::new()
                                        .width(40.0)
                                        .height(40.0)
                                        .corner_radius(8.0)
                                        .background(Color {
                                            a: if is_dark { 36 } else { 24 },
                                            r: accent.r,
                                            g: accent.g,
                                            b: accent.b,
                                        })
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .content(
                                            FontIcon::new()
                                                .glyph(glyph)
                                                .font_size(18.0)
                                                .foreground(accent)
                                                .horizontal_alignment(HorizontalAlignment::Center)
                                                .vertical_alignment(VerticalAlignment::Center),
                                        )
                                        .grid_column(0),
                                    StackPanel::new()
                                        .spacing(3.0)
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .grid_column(1)
                                        .children((
                                            TextBlock::new()
                                                .text(title)
                                                .font_size(15.5)
                                                .foreground(heading_fg),
                                            TextBlock::new()
                                                .text(sub)
                                                .font_size(12.0)
                                                .foreground(self.muted_text()),
                                        )),
                                    FontIcon::new()
                                        .glyph("\u{E76C}")
                                        .font_size(12.0)
                                        .foreground(if hovered {
                                            accent
                                        } else {
                                            self.muted_text()
                                        })
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .grid_column(2),
                                )),
                        )
                        .into()
                })
                .collect();

            StackPanel::new()
                .spacing(10.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    TextBlock::new()
                        .text(lang.tr("Settings", "Ajustes"))
                        .font_size(28.0)
                        .foreground(heading_fg),
                    Rectangle::new().height(4.0).width(0.0),
                    StackPanel::new().spacing(10.0).children(cards),
                ))
                .into()
        };

        ScrollViewer::new()
            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
            .vertical_scroll_bar_visibility(ScrollBarVisibility::Visible)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(
                Border::new()
                    .padding(CHANNEL_PAGE_PADDING)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .content(page_content),
            )
            .into()
    }
}

fn hsl_to_rgb(h_deg: f64, s: f64, l: f64) -> [u8; 3] {
    let h = ((h_deg % 360.0) + 360.0) % 360.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (rp, gp, bp) = match h as i32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    [
        ((rp + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((gp + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((bp + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}
fn rgb_to_hs(rgb: [u8; 3]) -> (f64, f64) {
    let r = f64::from(rgb[0]) / 255.0;
    let g = f64::from(rgb[1]) / 255.0;
    let b = f64::from(rgb[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let hue = if d < 1e-6 {
        0.0
    } else if (max - r).abs() < 1e-6 {
        ((g - b) / d).rem_euclid(6.0) * 60.0
    } else if (max - g).abs() < 1e-6 {
        ((b - r) / d + 2.0) * 60.0
    } else {
        ((r - g) / d + 4.0) * 60.0
    };
    let sat = if max < 1e-6 {
        0.0
    } else {
        (d / max).clamp(0.0, 1.0)
    };
    (hue, sat)
}

/// Generate and cache a smooth 200x200 true-alpha 32-bit RGBA PNG hollow Fluent hue ring.
fn ensure_hue_ring_png() -> Option<String> {
    thread_local! {
        static RING_CACHE: RefCell<Option<String>> = const { RefCell::new(None) };
    }
    if let Some(hit) = RING_CACHE.with(|c| c.borrow().clone()) {
        return Some(hit);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let dir = base.join("RustMix").join("cache");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("hue_ring_200.png");
    if !path.exists() {
        const S: usize = 200;
        let half = (S as f64) * 0.5;
        let r_outer = 92.0_f64;
        let r_inner = 72.0_f64;
        let mut raw = Vec::with_capacity(S * (1 + S * 4));
        for y in 0..S {
            raw.push(0); // PNG filter type 0 (None)
            for x in 0..S {
                let dx = (x as f64 + 0.5) - half;
                let dy = (y as f64 + 0.5) - half;
                let dist = (dx * dx + dy * dy).sqrt();
                let aa_out = (r_outer + 0.75 - dist).clamp(0.0, 1.0);
                let aa_in = (dist - (r_inner - 0.75)).clamp(0.0, 1.0);
                let alpha_f = aa_out.min(aa_in);
                if alpha_f > 0.0 {
                    let hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                    let [r, g, b] = hsl_to_rgb(hue, 0.88, 0.56);
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let a = (alpha_f * 255.0).round().clamp(0.0, 255.0) as u8;
                    raw.extend_from_slice(&[r, g, b, a]);
                } else {
                    raw.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
        let png = encode_rgba_png(S as u32, S as u32, &raw);
        if fs::write(&path, &png).is_err() {
            return None;
        }
    }
    let s = path.to_str().map(str::to_owned);
    if let Some(ref p) = s {
        RING_CACHE.with(|c| *c.borrow_mut() = Some(p.clone()));
    }
    s
}

fn crc32(data: &[u8]) -> u32 {
    let mut c: u32 = 0xFFFF_FFFF;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn encode_rgba_png(width: u32, height: u32, raw_scanlines: &[u8]) -> Vec<u8> {
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA

    // Stored (uncompressed) zlib stream — tiny code, zero deps, valid PNG everywhere
    let mut zlib = Vec::with_capacity(raw_scanlines.len() + 64);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> = raw_scanlines.chunks(65_535).collect();
    for (idx, ch) in chunks.iter().enumerate() {
        let is_last = idx + 1 == chunks.len();
        zlib.push(u8::from(is_last));
        let len = ch.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(ch);
    }
    zlib.extend_from_slice(&adler32(raw_scanlines).to_be_bytes());

    let mut out = Vec::with_capacity(zlib.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    push_png_chunk(&mut out, b"IHDR", &ihdr);
    push_png_chunk(&mut out, b"IDAT", &zlib);
    push_png_chunk(&mut out, b"IEND", &[]);
    out
}
impl Drop for RustMixWinUi {
    fn drop(&mut self) {
        self.config.capture_states(&self.states);
        self.config.chat_mix_balance = self.chat_mix.balance();
        self.config.save();
        clear_config_dirty();
        let mut shared = self.shared.borrow_mut();
        shared.config = self.config.clone();
        shared.states.clone_from(&self.states);
        if self.audio.is_some() || self.virtual_host.is_some() {
            shared.runtime = Some(AudioRuntime {
                audio: self.audio.take(),
                virtual_host: self.virtual_host.take(),
                dsp: self.dsp.take(),
                virtual_status: self.virtual_status.clone(),
                status: self.status.clone(),
            });
        }
        log_line("Main window closed; config saved and audio runtime handed back to tray host");
    }
}

impl Component for RustMixWinUi {
    type Input = SharedWindowInput;
    type Message = Msg;

    fn create(input: &SharedWindowInput, context: &ComponentContext<Self>) -> Self {
        let t_win = Instant::now();
        log_line("RustMix WinUI 3 main window opening");
        let (runtime, config, channels, states, cached_pb, cached_cap) = {
            let mut shared = input.shared.borrow_mut();
            let rt = shared.runtime.take();
            let cpb = shared.config.cached_playback_names.clone();
            let ccap = shared.config.cached_capture_names.clone();
            (
                rt,
                shared.config.clone(),
                shared.channels.clone(),
                shared.states.clone(),
                cpb,
                ccap,
            )
        };

        let (audio, virtual_host, dsp, virtual_status, engine_status) = match runtime {
            Some(rt) => (
                rt.audio,
                rt.virtual_host,
                rt.dsp,
                rt.virtual_status,
                rt.status,
            ),
            None => (
                None,
                None,
                None,
                "Starting virtual audio devices...".to_string(),
                "Starting audio engine...".to_string(),
            ),
        };

        let mut app = Self {
            shared: Rc::clone(&input.shared),
            app_sender: input.app_sender.clone(),
            audio,
            virtual_host,
            dsp,
            virtual_status,
            status: engine_status,
            channels,
            states,
            devices: Vec::new(),
            capture_devices: Vec::new(),
            cached_playback_names: cached_pb,
            cached_capture_names: cached_cap,
            selected_device_idx: HashMap::new(),
            sessions: Vec::new(),
            session_hold: HashMap::new(),
            assignments: HashMap::new(),
            routed_pids: HashMap::new(),
            ring_origin: HashMap::new(),
            mic_waveform: vec![0.0; 64],
            mic_meters: MicMeters::default(),
            display_peaks: [0.0; 6],
            peak_holds: [0.0; 6],
            peak_hold_until: [Instant::now(); 6],
            last_meter_tick: Instant::now(),
            frame_time_sum_ms: 0.0,
            frame_time_samples: 0,
            last_session_poll: Instant::now(),
            drag: None,
            editing_vol: None,
            editing_vol_text: String::new(),
            dragging_fader: None,
            dragging_eq: None,
            drag_eq_offset: (0.0, 0.0),
            drag_eq_graph_w: 960.0,
            selected_eq_band: HashMap::new(),
            eq_context_menu: None,
            hovered_eq_menu_item: None,
            hovered_eq_pill: None,
            eq_limit_notice: None,
            chat_mix: ChatMix::new(config.chat_mix_balance),
            defaults: DefaultEndpointStatus::default(),
            banner_note: None,
            pending_auto_defaults_until: None,
            pending_defaults_rx: None,
            last_defaults_retry: None,
            last_device_auto_check: Instant::now(),
            page: Page::Mixer,
            pane_open: true,
            pane_w_anim: 200.0,
            page_opacity: 1.0,
            tour_step: None,
            show_color_wheel: false,
            settings_open: [true, true, false, false, true],
            settings_category: None,
            hovered_settings_cat: None,
            dm_channel: ChannelId::Master,
            dm_drag: None,
            dm_hover_row: None,
            hovered_nav: None,
            nav_hover_y: 0.0,
            nav_hover_target_y: 0.0,
            nav_hover_alpha: 0.0,
            hovered_logo: false,
            hovered_update: false,
            hovered_update_dismiss: false,
            open_dropdown: None,
            hovered_dropdown_item: None,
            config,
            updater_state: std::sync::Arc::new(std::sync::Mutex::new(UpdaterUiState::default())),
        };
        if app.config.check_updates_on_startup {
            app.spawn_update_check();
        }
        if app.audio.is_some() {
            app.sync_all_dsp();
            app.refresh_audio();
        }
        log_line(&format!(
            "[startup] winui_create_ms={} ms (async audio={})",
            t_win.elapsed().as_millis(),
            app.audio.is_none()
        ));
        context.spawn_background(|token| {
            std::thread::sleep(Duration::from_millis(TICK_IDLE_MS));
            let _ = token;
            Msg::Tick
        });
        app
    }

    #[allow(clippy::too_many_lines)]
    fn update(&mut self, msg: Msg, context: &ComponentContext<Self>) {
        let mut save_config = false;
        let mut sync_app = false;
        match msg {
            Msg::Noop => {}
            Msg::Tick => {
                // Poll non-blocking Auto-set defaults reply without freezing the UI thread.
                if let Some(rx) = self.pending_defaults_rx.take() {
                    match rx.try_recv() {
                        Ok(Ok(status)) if status.all_configured() => {
                            self.defaults = status;
                            self.pending_auto_defaults_until = None;
                            self.banner_note = None;
                        }
                        Ok(Ok(status)) => {
                            self.defaults = status;
                            self.pending_auto_defaults_until =
                                Some(Instant::now() + Duration::from_secs(30));
                            self.last_defaults_retry = Some(Instant::now());
                            self.banner_note = Some(
                                "Waiting for virtual devices (RustMix - Game / Mic) to finish enumerating…"
                                    .to_string(),
                            );
                        }
                        Ok(Err(_)) => {
                            self.pending_auto_defaults_until =
                                Some(Instant::now() + Duration::from_secs(30));
                            self.last_defaults_retry = Some(Instant::now());
                            self.banner_note = Some(
                                "Waiting for virtual devices (RustMix - Game / Mic) to finish enumerating…"
                                    .to_string(),
                            );
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            self.pending_defaults_rx = Some(rx);
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            self.banner_note = None;
                        }
                    }
                }
                // Close open custom dropdown or EQ context menu on Escape.
                #[cfg(target_os = "windows")]
                {
                    let esc = flyout_win32::take_escape_pressed() || flyout_win32::escape_pressed();
                    if esc && self.open_dropdown.is_some() {
                        self.open_dropdown = None;
                        self.hovered_dropdown_item = None;
                    }
                    if esc && self.eq_context_menu.is_some() {
                        self.eq_context_menu = None;
                        self.hovered_eq_menu_item = None;
                    }
                    // Handle Enter (commit) and Esc (cancel) while editing inline channel %.
                    if let Some(edit_id) = self.editing_vol {
                        if esc {
                            self.editing_vol = None;
                            self.editing_vol_text.clear();
                        } else if flyout_win32::enter_pressed() {
                            let cleaned: String = self
                                .editing_vol_text
                                .chars()
                                .filter(|c| c.is_ascii_digit() || *c == '.')
                                .collect();
                            if let Ok(parsed) = cleaned.parse::<f64>() {
                                #[allow(clippy::cast_possible_truncation)]
                                let vol = (parsed / 100.0).clamp(0.0, 1.5) as f32;
                                if let Some(state) =
                                    self.states.iter_mut().find(|s| s.id == edit_id)
                                {
                                    state.set_volume(vol.min(1.0));
                                }
                                self.config.channel_volumes.insert(edit_id, vol);
                                self.apply_channel_audio(edit_id);
                                save_config = true;
                                sync_app = true;
                            }
                            self.editing_vol = None;
                            self.editing_vol_text.clear();
                        }
                    }
                }
                // Keep header virtual_status synced with background attach progress
                // even after the audio runtime itself has been adopted.
                let (startup_stage, startup_in_progress, ready_rt, startup_elapsed) = {
                    let startup_handle = std::sync::Arc::clone(&self.shared.borrow().startup);
                    startup_handle.lock().ok().map_or_else(
                        || (String::new(), false, None, 0u128),
                        |mut st| {
                            let stage = st.stage.clone();
                            let in_prog = st.in_progress;
                            let rt = if self.audio.is_none() {
                                st.ready_runtime.take()
                            } else {
                                None
                            };
                            let elapsed = st.started_at.elapsed().as_millis();
                            (stage, in_prog, rt, elapsed)
                        },
                    )
                };
                if !startup_stage.is_empty()
                    && (startup_in_progress || self.virtual_status.contains("attaching"))
                {
                    self.virtual_status = startup_stage.clone();
                }
                // Adopt background audio runtime once ready
                if let Some(rt) = ready_rt {
                    self.audio = rt.audio;
                    self.virtual_host = rt.virtual_host;
                    self.dsp = rt.dsp;
                    if !startup_in_progress && !startup_stage.is_empty() {
                        self.virtual_status = startup_stage;
                    } else if !self.virtual_status.contains("attached") {
                        self.virtual_status = rt.virtual_status;
                    }
                    self.status = rt.status;
                    self.sync_all_dsp();
                    self.refresh_audio();
                    self.config
                        .cached_playback_names
                        .clone_from(&self.cached_playback_names);
                    self.config
                        .cached_capture_names
                        .clone_from(&self.cached_capture_names);
                    save_config = true;
                    sync_app = true;
                    log_line(&format!(
                        "[startup] ui_adopted_runtime={startup_elapsed} ms ({})",
                        self.virtual_status
                    ));
                }
                // Live hot-plug check: detect disconnected/reconnected headphones & mics every ~1.2s
                // and auto-switch ALL channels + physical WASAPI bridge immediately.
                if self.last_device_auto_check.elapsed() >= Duration::from_millis(1200)
                    && let Some(audio) = self.audio.as_ref()
                {
                    self.last_device_auto_check = Instant::now();
                    let new_pb: Vec<AudioDevice> = audio
                        .list_devices()
                        .ok()
                        .map(|list| {
                            list.into_iter()
                                .filter(|d| !is_virtual_device(&d.name))
                                .collect()
                        })
                        .unwrap_or_default();
                    let new_cap: Vec<AudioDevice> = audio
                        .list_capture_devices()
                        .ok()
                        .map(|list| {
                            list.into_iter()
                                .filter(|d| !is_virtual_device(&d.name))
                                .collect()
                        })
                        .unwrap_or_default();
                    let pb_changed = !new_pb.is_empty()
                        && (new_pb.len() != self.devices.len()
                            || new_pb
                                .iter()
                                .zip(self.devices.iter())
                                .any(|(a, b)| a.id != b.id));
                    let cap_changed = new_cap.len() != self.capture_devices.len()
                        || new_cap
                            .iter()
                            .zip(self.capture_devices.iter())
                            .any(|(a, b)| a.id != b.id);
                    if pb_changed || cap_changed {
                        if !new_pb.is_empty() {
                            self.devices = new_pb;
                        }
                        self.capture_devices = new_cap;
                        let live_pb_names: Vec<String> =
                            self.devices.iter().map(|d| d.name.clone()).collect();
                        let live_cap_names: Vec<String> = self
                            .capture_devices
                            .iter()
                            .map(|d| d.name.clone())
                            .collect();
                        self.config
                            .device_manager
                            .sync_connected_devices(&live_pb_names, &live_cap_names);
                        let all_pb = rustmix_audio::enumerate_all_endpoints_with_bus(false)
                            .unwrap_or_default();
                        let all_cap = rustmix_audio::enumerate_all_endpoints_with_bus(true)
                            .unwrap_or_default();
                        self.config
                            .device_manager
                            .merge_all_endpoints_with_bus(&all_pb, &all_cap);
                        self.apply_device_manager_priority_all_channels();
                    }
                }
                // Retry queued "auto set defaults" until RustMix - Game & Mic enumerate or timeout expires
                if let Some(deadline) = self.pending_auto_defaults_until {
                    let now = Instant::now();
                    let due = self
                        .last_defaults_retry
                        .is_none_or(|prev| now.duration_since(prev) >= Duration::from_millis(450));
                    if due && let Some(audio) = self.audio.as_ref() {
                        self.last_defaults_retry = Some(now);
                        match audio.set_rustmix_defaults() {
                            Ok(status) if status.all_configured() => {
                                self.defaults = status;
                                self.pending_auto_defaults_until = None;
                                self.banner_note = None;
                            }
                            Ok(status) => {
                                self.defaults = status;
                                if now >= deadline {
                                    self.pending_auto_defaults_until = None;
                                    self.banner_note = Some(
                                        "Defaults could not be verified as RustMix - Game / RustMix - Mic."
                                            .to_string(),
                                    );
                                }
                            }
                            Err(err) => {
                                if now >= deadline {
                                    self.pending_auto_defaults_until = None;
                                    self.banner_note =
                                        Some(format!("Could not set defaults: {err}"));
                                } else {
                                    self.banner_note = Some(
                                        "Waiting for virtual devices (RustMix - Game / Mic) to finish enumerating…"
                                            .to_string(),
                                    );
                                }
                            }
                        }
                    } else if now >= deadline {
                        self.pending_auto_defaults_until = None;
                        self.banner_note = Some(
                            "Timed out waiting for RustMix virtual devices to enumerate."
                                .to_string(),
                        );
                    }
                }
                // Apply any quick-volume/mute changes made from the system tray flyout
                let pending = self
                    .shared
                    .borrow_mut()
                    .pending_flyout_changes
                    .drain(..)
                    .collect::<Vec<_>>();
                for (id, vol, muted) in pending {
                    if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                        if let Some(v) = vol {
                            state.set_volume(v);
                        }
                        if let Some(m) = muted {
                            state.muted = m;
                        }
                    }
                    self.apply_channel_audio(id);
                }
                let now = Instant::now();
                let dt_s = now
                    .duration_since(self.last_meter_tick)
                    .as_secs_f32()
                    .clamp(0.001, 0.25);
                self.last_meter_tick = now;

                let mut any_meter_active = false;
                if self.page == Page::Mixer
                    && let Some(host) = self.virtual_host.as_ref()
                {
                    let bs = host.bridge_stats();
                    let mut raw = [
                        bs.master_peak,
                        bs.channel_peaks[0],
                        bs.channel_peaks[1],
                        bs.channel_peaks[2],
                        bs.channel_peaks[3],
                        bs.channel_peaks[4],
                    ];
                    // If an app was dragged to another channel while its existing
                    // WASAPI stream is still physically feeding its original virtual
                    // ring buffer (Windows only migrates streams on reopen), map that
                    // vacated ring's live peak to the app's assigned meter column so
                    // the visual meter follows the assignment instantly.
                    let slot_of = |ch: ChannelId| -> Option<usize> {
                        match ch {
                            ChannelId::Game => Some(1),
                            ChannelId::Chat => Some(2),
                            ChannelId::Media => Some(3),
                            ChannelId::Aux => Some(4),
                            ChannelId::Master | ChannelId::Mic => None,
                        }
                    };
                    let mut assigned_counts = [0usize; 5];
                    for (s, _) in self.session_hold.values() {
                        let key = clean_display_name(&s.display_name).to_ascii_lowercase();
                        let ch = self
                            .config
                            .assignments
                            .get(&key)
                            .copied()
                            .or_else(|| self.assignments.get(&s.id).copied())
                            .unwrap_or_else(|| classify_session(s));
                        if let Some(slot) = slot_of(ch) {
                            assigned_counts[slot] = assigned_counts[slot].saturating_add(1);
                        }
                    }
                    let mut moved_from = [false; 5];
                    for (app_key, &origin_ch) in &self.ring_origin {
                        let Some(src_slot) = slot_of(origin_ch) else {
                            continue;
                        };
                        if assigned_counts[src_slot] > 0 || raw[src_slot] <= 0.004 {
                            continue;
                        }
                        if let Some(&target_ch) = self.config.assignments.get(app_key)
                            && target_ch != origin_ch
                            && let Some(dst_slot) = slot_of(target_ch)
                        {
                            raw[dst_slot] = raw[dst_slot].max(raw[src_slot]);
                            moved_from[src_slot] = true;
                        }
                    }
                    for slot in 1..=4 {
                        if moved_from[slot] {
                            raw[slot] = 0.0;
                        }
                    }
                    let attack_alpha = 1.0 - (-dt_s / METER_ATTACK_TAU_S).exp();
                    let decay_factor = (-dt_s / METER_DECAY_TAU_S).exp();
                    let hold_decay_factor = (-dt_s / PEAK_DECAY_TAU_S).exp();

                    for i in 0..6 {
                        let target = raw[i].clamp(0.0, 1.0);
                        let cur = self.display_peaks[i];
                        let next = if target >= cur {
                            (target - cur).mul_add(attack_alpha, cur)
                        } else {
                            cur * decay_factor
                        };
                        self.display_peaks[i] = if next < 0.004 { 0.0 } else { next };

                        if target >= self.peak_holds[i] {
                            self.peak_holds[i] = target;
                            self.peak_hold_until[i] = now + Duration::from_secs_f32(PEAK_HOLD_SECS);
                        } else if now >= self.peak_hold_until[i] {
                            let h = self.peak_holds[i] * hold_decay_factor;
                            self.peak_holds[i] = if h < 0.01 { 0.0 } else { h };
                        }

                        if self.display_peaks[i] > 0.004 || self.peak_holds[i] > 0.01 {
                            any_meter_active = true;
                        }
                    }

                    if any_meter_active {
                        self.frame_time_sum_ms += f64::from(dt_s) * 1000.0;
                        self.frame_time_samples = self.frame_time_samples.saturating_add(1);
                        if self.frame_time_samples >= 120 {
                            let avg = self.frame_time_sum_ms / f64::from(self.frame_time_samples);
                            let fps = if avg > 0.0 { 1000.0 / avg } else { 0.0 };
                            log_line(&format!(
                                "Mixer meters: avg_frame={avg:.1} ms (~{fps:.1} fps over 120 frames)"
                            ));
                            self.frame_time_sum_ms = 0.0;
                            self.frame_time_samples = 0;
                        }
                    }
                }
                if let Some(dsp) = self.dsp.as_ref()
                    && self.page == Page::Channel(ChannelId::Mic)
                {
                    self.mic_waveform = dsp.snapshot_waveform();
                    self.mic_meters = dsp.snapshot_mic_meters();
                    any_meter_active = true;
                }
                if self.drag.is_none()
                    && self.last_session_poll.elapsed()
                        >= Duration::from_millis(SESSION_POLL_INTERVAL_MS)
                {
                    self.last_session_poll = Instant::now();
                    self.refresh_sessions_only();
                }
                let next_ms = if any_meter_active {
                    TICK_ACTIVE_MS
                } else if self.page == Page::Mixer {
                    TICK_IDLE_MS
                } else {
                    TICK_STATIC_PAGE_MS
                };
                context.spawn_background(move |token| {
                    std::thread::sleep(Duration::from_millis(next_ms));
                    let _ = token;
                    Msg::Tick
                });
            }
            Msg::OpenChannel(id) => {
                if id != ChannelId::Master {
                    self.page = Page::Channel(id);
                }
            }
            Msg::StartDrag {
                app_key,
                label,
                icon_path,
                source,
                x,
                y,
            } => {
                self.drag = Some(DragState {
                    app_key,
                    label,
                    icon_path,
                    source,
                    target: source,
                    x,
                    y,
                });
            }
            Msg::MoveDrag { x, y } => {
                if let Some(drag) = &mut self.drag {
                    drag.x = x;
                    drag.y = y;
                }
            }
            Msg::HoverDragColumn(ch_id) => {
                if let Some(drag) = &mut self.drag {
                    drag.target = ch_id;
                }
            }
            Msg::EndDrag(explicit_target) => {
                if let Some(drag) = self.drag.take() {
                    let target = explicit_target.unwrap_or(drag.target);
                    if target != drag.source
                        && matches!(
                            target,
                            ChannelId::Game | ChannelId::Chat | ChannelId::Media | ChannelId::Aux
                        )
                    {
                        self.ring_origin
                            .entry(drag.app_key.clone())
                            .or_insert(drag.source);
                        self.config.assignments.insert(drag.app_key.clone(), target);
                        let mut pids_to_route = Vec::new();
                        for (s, _) in self.session_hold.values() {
                            if clean_display_name(&s.display_name).to_ascii_lowercase()
                                == drag.app_key
                            {
                                self.assignments.insert(s.id.clone(), target);
                                if !pids_to_route.contains(&s.pid) {
                                    pids_to_route.push(s.pid);
                                }
                            }
                        }
                        if let Some(audio) = self.audio.as_ref()
                            && let Some(ep) = virtual_endpoint_name(target)
                        {
                            for pid in pids_to_route {
                                match audio.route_app_to_channel(pid, ep) {
                                    Ok(()) => {
                                        self.routed_pids.insert(pid, target);
                                        log_line(&format!(
                                            "Rerouted app=\"{}\" pid={pid} -> \"{ep}\" ok",
                                            drag.app_key
                                        ));
                                    }
                                    Err(err) => {
                                        log_line(&format!(
                                            "Failed rerouting app=\"{}\" pid={pid} -> \"{ep}\": {err}",
                                            drag.app_key
                                        ));
                                    }
                                }
                            }
                        }
                        self.apply_channel_audio(drag.source);
                        self.apply_channel_audio(target);
                        if let Some(src_idx) = match drag.source {
                            ChannelId::Game => Some(1),
                            ChannelId::Chat => Some(2),
                            ChannelId::Media => Some(3),
                            ChannelId::Aux => Some(4),
                            _ => None,
                        } {
                            self.display_peaks[src_idx] = 0.0;
                            self.peak_holds[src_idx] = 0.0;
                        }
                        save_config = true;
                    }
                }
            }
            Msg::Navigate(tag) => {
                if let Some(tag) = tag {
                    let prev_page = self.page;
                    self.page = match tag.as_str() {
                        "mixer" => Page::Mixer,
                        "game" => Page::Channel(ChannelId::Game),
                        "chat" => Page::Channel(ChannelId::Chat),
                        "media" => Page::Channel(ChannelId::Media),
                        "aux" => Page::Channel(ChannelId::Aux),
                        "mic" => Page::Channel(ChannelId::Mic),
                        "tutorial" => {
                            self.tour_step = Some(0);
                            Page::Mixer
                        }
                        "changelog" => Page::Changelog,
                        "settings" => {
                            self.settings_category = None;
                            Page::Settings
                        }
                        _ => self.page,
                    };
                    if self.page != prev_page {
                        self.page_opacity = 1.0;
                    }
                }
            }
            Msg::RefreshAudio => self.refresh_audio(),
            Msg::AutoSetDefaults => {
                const AUTO_DEFAULTS_TIMEOUT_SECS: u64 = 30;
                if let Some(audio) = self.audio.as_ref() {
                    if self.pending_defaults_rx.is_none() {
                        match audio.set_rustmix_defaults_async() {
                            Ok(rx) => {
                                self.pending_defaults_rx = Some(rx);
                                self.banner_note =
                                    Some("Setting Windows default audio devices…".to_string());
                            }
                            Err(_) => {
                                self.pending_auto_defaults_until = Some(
                                    Instant::now()
                                        + Duration::from_secs(AUTO_DEFAULTS_TIMEOUT_SECS),
                                );
                                self.banner_note = Some(
                                    "Waiting for audio engine and virtual devices to finish starting…"
                                        .to_string(),
                                );
                            }
                        }
                    }
                } else {
                    self.pending_auto_defaults_until =
                        Some(Instant::now() + Duration::from_secs(AUTO_DEFAULTS_TIMEOUT_SECS));
                    self.last_defaults_retry = None;
                    self.banner_note = Some(
                        "Waiting for audio engine and virtual devices to finish starting…"
                            .to_string(),
                    );
                }
            }
            Msg::ChannelVolume { id, value } => {
                #[allow(clippy::cast_possible_truncation)]
                let vol = (value / 100.0).clamp(0.0, 1.5) as f32;
                if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                    state.set_volume(vol.min(1.0));
                }
                self.config.channel_volumes.insert(id, vol);
                self.apply_channel_audio(id);
                save_config = true;
                sync_app = true;
            }
            Msg::StartEditVolume(id) => {
                let current_pct = self
                    .config
                    .channel_volumes
                    .get(&id)
                    .copied()
                    .or_else(|| {
                        self.states
                            .iter()
                            .find(|s| s.id == id)
                            .map(ChannelState::volume)
                    })
                    .unwrap_or(1.0)
                    * 100.0;
                #[cfg(target_os = "windows")]
                let _ = flyout_win32::take_escape_pressed();
                self.editing_vol = Some(id);
                self.editing_vol_text = format!("{current_pct:.0}");
            }
            Msg::VolumeTextChanged { id, text } => {
                if text.contains('\n') || text.contains('\r') {
                    let cleaned: String = text
                        .chars()
                        .filter(|c| c.is_ascii_digit() || *c == '.')
                        .collect();
                    if let Ok(parsed) = cleaned.parse::<f64>() {
                        #[allow(clippy::cast_possible_truncation)]
                        let vol = (parsed / 100.0).clamp(0.0, 1.5) as f32;
                        if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                            state.set_volume(vol.min(1.0));
                        }
                        self.config.channel_volumes.insert(id, vol);
                        self.apply_channel_audio(id);
                        save_config = true;
                        sync_app = true;
                    }
                    self.editing_vol = None;
                    self.editing_vol_text.clear();
                } else {
                    self.editing_vol_text = text;
                }
            }
            Msg::CommitVolumeEdit(id) => {
                if self.editing_vol == Some(id) {
                    let cleaned: String = self
                        .editing_vol_text
                        .chars()
                        .filter(|c| c.is_ascii_digit() || *c == '.')
                        .collect();
                    if let Ok(parsed) = cleaned.parse::<f64>() {
                        #[allow(clippy::cast_possible_truncation)]
                        let vol = (parsed / 100.0).clamp(0.0, 1.5) as f32;
                        if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                            state.set_volume(vol.min(1.0));
                        }
                        self.config.channel_volumes.insert(id, vol);
                        self.apply_channel_audio(id);
                        save_config = true;
                        sync_app = true;
                    }
                    self.editing_vol = None;
                    self.editing_vol_text.clear();
                }
            }
            Msg::FaderPointerDown { id, y } => {
                self.dragging_fader = Some(id);
                let val = fader_y_to_pct(y);
                #[allow(clippy::cast_possible_truncation)]
                let vol = (val / 100.0).clamp(0.0, 1.5) as f32;
                if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                    state.set_volume(vol.min(1.0));
                }
                self.config.channel_volumes.insert(id, vol);
                self.apply_channel_audio(id);
                save_config = true;
                sync_app = true;
            }
            Msg::FaderPointerMove { id, y, pressed } => {
                if self.dragging_fader == Some(id) && pressed {
                    let val = fader_y_to_pct(y);
                    #[allow(clippy::cast_possible_truncation)]
                    let vol = (val / 100.0).clamp(0.0, 1.5) as f32;
                    if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                        state.set_volume(vol.min(1.0));
                    }
                    self.config.channel_volumes.insert(id, vol);
                    self.apply_channel_audio(id);
                    save_config = true;
                    sync_app = true;
                } else if !pressed && self.dragging_fader == Some(id) {
                    self.dragging_fader = None;
                }
            }
            Msg::FaderPointerUp => {
                self.dragging_fader = None;
            }
            Msg::EqGraphPointerDown {
                id,
                x,
                y,
                wx,
                wy,
                right_click,
                graph_w,
            } => {
                self.eq_context_menu = None;
                let page = self.config.playback_pages.entry(id).or_default();
                if page.eq_enabled {
                    let gw = if graph_w > 0.0 {
                        graph_w
                    } else {
                        current_eq_graph_width(self.pane_open)
                    };
                    if right_click {
                        #[cfg(target_os = "windows")]
                        let _ = flyout_win32::take_escape_pressed();
                        let nodes = page.ensure_eq_nodes_mut();
                        if let Some(hit) = eq_find_hit_node(nodes, x, y, gw, 20.0) {
                            self.selected_eq_band.insert(id, hit);
                            self.eq_context_menu = Some(EqContextMenu::Node {
                                id,
                                band: hit,
                                wx,
                                wy,
                            });
                        } else {
                            if nodes.len() >= EQ_MAX_NODES {
                                self.eq_limit_notice = Some(id);
                            }
                            self.eq_context_menu = Some(EqContextMenu::Empty {
                                id,
                                freq_hz: eq_x_to_freq(x, gw),
                                gain_db: eq_y_to_db(y),
                                wx,
                                wy,
                            });
                        }
                        return;
                    }
                    let nodes = page.ensure_eq_nodes_mut();
                    let band = eq_find_nearest_node(nodes, x, y, gw);
                    self.selected_eq_band.insert(id, band);
                    self.dragging_eq = Some((id, band));
                    self.drag_eq_graph_w = gw;
                    let node = &mut nodes[band];
                    let nx = eq_freq_to_x(node.freq_hz, gw);
                    let ny = eq_db_to_y(if node.kind.uses_gain() {
                        node.gain_db
                    } else {
                        0.0
                    });
                    let dist = (x - nx).hypot(y - ny);
                    if dist <= 22.0 {
                        // Preserve grab offset so clicking slightly off-center never jumps.
                        self.drag_eq_offset = (nx - x, ny - y);
                    } else {
                        self.drag_eq_offset = (0.0, 0.0);
                        node.freq_hz = eq_x_to_freq(x, gw);
                        if node.kind.uses_gain() {
                            node.gain_db = eq_y_to_db(y);
                        }
                        self.sync_channel_dsp(id);
                        save_config = true;
                    }
                }
            }
            Msg::EqGraphPointerMove {
                id,
                x,
                y,
                pressed,
                graph_w,
            } => {
                if let Some((drag_id, band)) = self.dragging_eq
                    && drag_id == id
                    && pressed
                {
                    let page = self.config.playback_pages.entry(id).or_default();
                    if page.eq_enabled {
                        let gw = if self.drag_eq_graph_w > 0.0 {
                            self.drag_eq_graph_w
                        } else if graph_w > 0.0 {
                            graph_w
                        } else {
                            current_eq_graph_width(self.pane_open)
                        };
                        let adj_x = x + self.drag_eq_offset.0;
                        let adj_y = y + self.drag_eq_offset.1;
                        let nodes = page.ensure_eq_nodes_mut();
                        let node = &mut nodes[band];
                        node.freq_hz = eq_x_to_freq(adj_x, gw);
                        if node.kind.uses_gain() {
                            node.gain_db = eq_y_to_db(adj_y);
                        }
                        self.sync_channel_dsp(id);
                        save_config = true;
                    }
                } else if !pressed {
                    self.dragging_eq = None;
                    self.drag_eq_offset = (0.0, 0.0);
                }
            }
            Msg::EqGraphPointerUp => {
                self.dragging_eq = None;
                self.drag_eq_offset = (0.0, 0.0);
            }
            Msg::ToggleMute(id) => {
                if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                    state.muted = !state.muted;
                    self.config.channel_mutes.insert(id, state.muted);
                }
                self.apply_channel_audio(id);
                save_config = true;
                sync_app = true;
            }
            Msg::SetChatMix(value) => {
                #[allow(clippy::cast_possible_truncation)]
                {
                    self.chat_mix = ChatMix::new(value as f32);
                }
                self.config.chat_mix_balance = self.chat_mix.balance();
                if let Some(host) = self.virtual_host.as_ref() {
                    host.controls().set_chatmix_balance(self.chat_mix.balance());
                }
                self.apply_channel_audio(ChannelId::Game);
                self.apply_channel_audio(ChannelId::Chat);
                save_config = true;
                sync_app = true;
            }
            Msg::ToggleDarkMode(on) => {
                self.config.dark_mode = on;
                self.config.theme_mode = Some(if on {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                });
                save_config = true;
                sync_app = true;
            }
            Msg::SetThemeMode(mode) => {
                self.config.theme_mode = Some(mode);
                if mode != ThemeMode::System {
                    self.config.dark_mode = mode == ThemeMode::Dark;
                }
                save_config = true;
                sync_app = true;
            }
            Msg::SetBackdrop(kind) => {
                self.config.backdrop = kind;
                save_config = true;
                sync_app = true;
            }
            Msg::SetAccent(rgb) => {
                self.config.accent_rgb = rgb;
                save_config = true;
                sync_app = true;
            }
            Msg::SetAccentChannel { channel, value } => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let byte = value.round().clamp(0.0, 255.0) as u8;
                if channel < 3 {
                    self.config.accent_rgb[channel] = byte;
                    save_config = true;
                    sync_app = true;
                }
            }
            Msg::ToggleStartWithWindows(on) => {
                self.config.start_with_windows = on;
                set_autostart_registry(on, self.config.start_in_background);
                save_config = true;
                sync_app = true;
            }
            Msg::ToggleStartInBackground(on) => {
                self.config.start_in_background = on;
                if self.config.start_with_windows {
                    set_autostart_registry(true, on);
                }
                save_config = true;
                sync_app = true;
            }
            Msg::ToggleMinimizeToTray(on) => {
                self.config.minimize_to_tray = on;
                save_config = true;
                sync_app = true;
            }
            Msg::CheckForUpdates => {
                self.spawn_update_check();
            }
            Msg::SetUpdateChannel(ch) => {
                self.config.update_channel = ch;
                save_config = true;
                self.spawn_update_check();
            }
            Msg::SetLanguage(lang) => {
                self.config.language = lang;
                save_config = true;
            }
            Msg::ToggleCheckUpdatesOnStartup(on) => {
                self.config.check_updates_on_startup = on;
                save_config = true;
            }
            Msg::DismissUpdate => {
                if let Ok(mut st) = self.updater_state.lock() {
                    st.dismissed = true;
                }
                if self.page == Page::Changelog {
                    self.page = Page::Mixer;
                }
            }
            Msg::OpenChangelog => {
                self.page = Page::Changelog;
            }
            Msg::StartTour => {
                self.tour_step = Some(0);
                self.page = Page::Mixer;
                self.page_opacity = 1.0;
            }
            Msg::TourNext => {
                if let Some(step) = self.tour_step {
                    let next = step + 1;
                    if next >= 6 {
                        self.tour_step = None;
                        self.page = Page::Mixer;
                    } else {
                        self.tour_step = Some(next);
                        self.page = tour_page_for(next);
                    }
                    self.page_opacity = 1.0;
                }
            }
            Msg::TourBack => {
                if let Some(step) = self.tour_step {
                    let prev = step.saturating_sub(1);
                    self.tour_step = Some(prev);
                    self.page = tour_page_for(prev);
                    self.page_opacity = 1.0;
                }
            }
            Msg::TourSkip => {
                self.tour_step = None;
            }
            Msg::ToggleSidebar => {
                self.pane_open = !self.pane_open;
                self.pane_w_anim = if self.pane_open { 200.0 } else { 52.0 };
            }
            Msg::ToggleColorWheel => {
                self.show_color_wheel = !self.show_color_wheel;
            }
            Msg::ResetAccent => {
                self.config.accent_rgb = DEFAULT_ACCENT;
                save_config = true;
            }
            Msg::ToggleSettingsSection(idx) => {
                if let Some(slot) = self.settings_open.get_mut(idx) {
                    *slot = !*slot;
                }
            }
            Msg::OpenSettingsCategory(cat) => {
                self.settings_category = cat;
                self.open_dropdown = None;
                self.hovered_dropdown_item = None;
            }
            Msg::OpenDeviceManagerForChannel(ch_id) => {
                self.open_dropdown = None;
                self.hovered_dropdown_item = None;
                self.dm_channel = ch_id;
                self.settings_category = Some(SettingsCategory::Devices);
                self.page = Page::Settings;
            }
            Msg::HoverSettingsCategory(cat) => {
                self.hovered_settings_cat = cat;
            }
            Msg::HoverNav(tag) => {
                let prev_in_top = matches!(
                    self.hovered_nav,
                    Some("mixer" | "game" | "chat" | "media" | "aux" | "mic")
                );
                let next_idx = match tag {
                    Some("mixer") => Some(0.0),
                    Some("game") => Some(1.0),
                    Some("chat") => Some(2.0),
                    Some("media") => Some(3.0),
                    Some("aux") => Some(4.0),
                    Some("mic") => Some(5.0),
                    _ => None,
                };
                if let Some(idx) = next_idx {
                    let target_y = idx * 40.0;
                    if !prev_in_top {
                        // First entry jumps directly to the hovered section, then glides smoothly.
                        self.nav_hover_y = target_y;
                    }
                    self.nav_hover_target_y = target_y;
                }
                self.hovered_nav = tag;
            }
            Msg::HoverLogo(hovered) => {
                self.hovered_logo = hovered;
            }
            Msg::HoverUpdate(hovered) => {
                self.hovered_update = hovered;
            }
            Msg::HoverUpdateDismiss(hovered) => {
                self.hovered_update_dismiss = hovered;
            }
            Msg::ToggleDebugStatus(on) => {
                self.config.show_debug_status = on;
                save_config = true;
            }
            Msg::ToggleAutoSwitchFallback(on) => {
                self.config.device_manager.auto_switch_fallback = on;
                if on {
                    self.refresh_audio();
                }
                save_config = true;
            }
            Msg::ToggleOnlyConnectedDevices(on) => {
                self.config.device_manager.only_connected_devices = on;
                save_config = true;
            }
            Msg::SelectDmChannel(ch) => {
                self.dm_channel = ch;
                self.dm_drag = None;
                self.dm_hover_row = None;
            }
            Msg::ExcludeDevice(name) => {
                self.config.device_manager.exclude_device(&name);
                self.refresh_audio();
                save_config = true;
            }
            Msg::RestoreDevice(name) => {
                self.config.device_manager.restore_device(&name);
                self.refresh_audio();
                save_config = true;
            }
            Msg::MoveDevicePriority {
                channel,
                name,
                delta,
            } => {
                self.config
                    .device_manager
                    .nudge_priority(channel, &name, delta);
                self.apply_device_manager_priority_all_channels();
                save_config = true;
            }
            Msg::StartDeviceDrag {
                name,
                source_idx,
                connector,
                connected,
                x,
                y,
            } => {
                self.dm_drag = Some(DmDragState {
                    name,
                    source_idx,
                    target_idx: None,
                    target_name: None,
                    connector,
                    connected,
                    x,
                    y,
                    start_y: y,
                });
            }
            Msg::MoveDeviceDrag { x, y } => {
                if let Some(drag) = &mut self.dm_drag {
                    drag.x = x;
                    drag.y = y;
                    // Compute live drop target index from pointer Y delta so dragging upward OR
                    // downward works smoothly even when WinUI swallows sibling PointerEntered events.
                    let entries = self
                        .config
                        .device_manager
                        .priority_entries_for(self.dm_channel);
                    if !entries.is_empty() {
                        const ROW_STRIDE_DIP: f64 = 58.0;
                        let delta_rows = ((y - drag.start_y) / ROW_STRIDE_DIP).round() as isize;
                        let target_idx = (drag.source_idx as isize + delta_rows)
                            .clamp(0, entries.len().saturating_sub(1) as isize)
                            as usize;
                        if target_idx == drag.source_idx {
                            drag.target_idx = None;
                            drag.target_name = None;
                        } else {
                            drag.target_idx = Some(target_idx);
                            drag.target_name = entries.get(target_idx).map(|e| e.name.clone());
                        }
                    }
                }
            }
            Msg::HoverDeviceRow(row) => {
                self.dm_hover_row = row;
                if let Some(drag) = &mut self.dm_drag {
                    if let Some(idx) = row {
                        if idx != drag.source_idx {
                            let entries = self
                                .config
                                .device_manager
                                .priority_entries_for(self.dm_channel);
                            drag.target_idx = Some(idx);
                            drag.target_name = entries.get(idx).map(|e| e.name.clone());
                        } else {
                            drag.target_idx = None;
                            drag.target_name = None;
                        }
                    }
                }
            }
            Msg::DropDevicePriority {
                channel,
                target_name,
            } => {
                if let Some(drag) = self.dm_drag.take() {
                    let resolved_target = target_name.or(drag.target_name);
                    if let Some(target) = resolved_target
                        && !target.eq_ignore_ascii_case(&drag.name)
                    {
                        self.config
                            .device_manager
                            .move_priority_to_target(channel, &drag.name, &target);
                        self.apply_device_manager_priority_all_channels();
                        save_config = true;
                    }
                }
                self.dm_hover_row = None;
            }
            Msg::EndDeviceDrag => {
                self.dm_drag = None;
                self.dm_hover_row = None;
            }
            Msg::ToggleDropdown(id) => {
                if self.open_dropdown.is_some_and(|(cur, ..)| cur == id) {
                    self.open_dropdown = None;
                    self.hovered_dropdown_item = None;
                } else {
                    #[cfg(target_os = "windows")]
                    let (ax, ay, ww, wh) =
                        flyout_win32::cursor_client_dip().unwrap_or((360.0, 220.0, 1280.0, 720.0));
                    #[cfg(not(target_os = "windows"))]
                    let (ax, ay, ww, wh) = (360.0, 220.0, 1280.0, 720.0);
                    #[cfg(target_os = "windows")]
                    let _ = flyout_win32::take_escape_pressed();
                    self.open_dropdown = Some((id, ax, ay, ww, wh));
                    self.hovered_dropdown_item = None;
                }
            }
            Msg::CloseDropdown => {
                self.open_dropdown = None;
                self.hovered_dropdown_item = None;
            }
            Msg::HoverDropdownItem(idx) => {
                self.hovered_dropdown_item = idx;
            }
            Msg::PickDropdownItem { id, index } => {
                self.open_dropdown = None;
                self.hovered_dropdown_item = None;
                match id {
                    DropdownId::Device(ch_id) => {
                        let live_devs = if ch_id == ChannelId::Mic {
                            &self.capture_devices
                        } else {
                            &self.devices
                        };
                        let real_idx = live_devs
                            .iter()
                            .enumerate()
                            .filter(|(_, d)| !self.config.device_manager.is_excluded(&d.name))
                            .nth(index)
                            .map(|(i, _)| i);
                        if let Some(raw) = real_idx {
                            self.update(
                                Msg::SelectDevice {
                                    id: ch_id,
                                    index: raw,
                                },
                                context,
                            );
                        }
                        return;
                    }
                    DropdownId::EqPreset(ch_id) => {
                        self.update(Msg::ApplyEqPreset(ch_id, index), context);
                        return;
                    }
                    DropdownId::EqFilterType(ch_id) => {
                        if let Some(&kind) = FilterKind::ALL.get(index) {
                            let max_idx = self
                                .config
                                .playback_pages
                                .get(&ch_id)
                                .map_or(0, |p| p.normalized_eq_nodes().len().saturating_sub(1));
                            let band = self
                                .selected_eq_band
                                .get(&ch_id)
                                .copied()
                                .unwrap_or(0)
                                .min(max_idx);
                            self.update(
                                Msg::SetEqBandKind {
                                    id: ch_id,
                                    band,
                                    kind,
                                },
                                context,
                            );
                        }
                        return;
                    }
                    DropdownId::Language => {
                        let lang = match index {
                            0 => AppLanguage::System,
                            1 => AppLanguage::English,
                            2 => AppLanguage::Spanish,
                            _ => return,
                        };
                        self.update(Msg::SetLanguage(lang), context);
                        return;
                    }
                    DropdownId::Theme => {
                        let mode = match index {
                            0 => ThemeMode::System,
                            1 => ThemeMode::Light,
                            2 => ThemeMode::Dark,
                            _ => return,
                        };
                        self.update(Msg::SetThemeMode(mode), context);
                        return;
                    }
                    DropdownId::Backdrop => {
                        let mat = match index {
                            0 => BackdropKind::Mica,
                            1 => BackdropKind::MicaAlt,
                            2 => BackdropKind::Acrylic,
                            3 => BackdropKind::None,
                            _ => return,
                        };
                        self.update(Msg::SetBackdrop(mat), context);
                        return;
                    }
                    DropdownId::UpdateChannel => {
                        let ch = match index {
                            0 => updater::UpdateChannel::Stable,
                            1 => updater::UpdateChannel::Beta,
                            2 => updater::UpdateChannel::Development,
                            _ => return,
                        };
                        self.update(Msg::SetUpdateChannel(ch), context);
                        return;
                    }
                }
            }
            Msg::InstallUpdate => {
                let info_opt = self
                    .updater_state
                    .lock()
                    .ok()
                    .and_then(|s| (!s.busy).then(|| s.available.clone()).flatten());
                if let Some(info) = info_opt {
                    self.config.capture_states(&self.states);
                    self.config.chat_mix_balance = self.chat_mix.balance();
                    self.config.save();
                    clear_config_dirty();
                    let st_arc = std::sync::Arc::clone(&self.updater_state);
                    let cfg_path = WinUiConfig::path();
                    if let Ok(mut st) = st_arc.lock() {
                        st.busy = true;
                        st.progress_pct = Some(35.0);
                        st.status = format!(
                            "Downloading RustMix-Setup.exe {} and verifying SHA-256…",
                            info.tag
                        );
                    }
                    let _ = std::thread::Builder::new()
                        .name("rustmix-update-install".to_owned())
                        .spawn(move || {
                            match updater::download_and_verify(&info, &updater::updates_dir()) {
                                Ok(installer_path) => {
                                    log_line(&format!(
                                        "Updater verified SHA-256 for {}; launching installer with visible progress (/UPDATE)",
                                        info.tag
                                    ));
                                    let _ = std::fs::copy(
                                        &cfg_path,
                                        cfg_path.with_extension("json.bak"),
                                    );
                                    match updater::launch_silent_installer(&installer_path) {
                                        Ok(()) => {
                                            if let Ok(mut st) = st_arc.lock() {
                                                st.progress_pct = Some(100.0);
                                                st.status = format!(
                                                    "Installing {}… RustMix will restart automatically.",
                                                    info.tag
                                                );
                                            }
                                            QUIT_REQUESTED.store(true, Ordering::Release);
                                        }
                                        Err(err) => {
                                            let msg = format!(
                                                "Failed launching updater: {err}. Rollback: keep current version; config backup at winui_config.json.bak"
                                            );
                                            log_line(&msg);
                                            if let Ok(mut st) = st_arc.lock() {
                                                st.busy = false;
                                                st.status = msg;
                                            }
                                        }
                                    }
                                }
                                Err(err) => {
                                    let msg = format!(
                                        "{err} Rollback: current version untouched; config preserved."
                                    );
                                    log_line(&msg);
                                    if let Ok(mut st) = st_arc.lock() {
                                        st.busy = false;
                                        st.status = msg;
                                    }
                                }
                            }
                        });
                }
            }
            Msg::SelectDevice { id, index } => {
                self.selected_device_idx.insert(id, index);
                let list = if id == ChannelId::Mic {
                    &self.capture_devices
                } else {
                    &self.devices
                };
                if let Some(dev) = list.get(index) {
                    if !is_virtual_device(&dev.name)
                        && let Some(dsp) = self.dsp.as_ref()
                    {
                        if id == ChannelId::Mic {
                            dsp.set_physical_mic(dev.id.clone(), dev.name.clone());
                        } else {
                            dsp.set_physical_output(dev.id.clone(), dev.name.clone());
                        }
                    }
                    self.config.selected_devices.insert(id, dev.id.clone());
                    save_config = true;
                }
            }
            Msg::ToggleEq(id, on) => {
                self.config.playback_pages.entry(id).or_default().eq_enabled = on;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::AddEqNode {
                id,
                freq_hz,
                gain_db,
            } => {
                self.eq_context_menu = None;
                let page = self.config.playback_pages.entry(id).or_default();
                let nodes = page.ensure_eq_nodes_mut();
                if nodes.len() >= EQ_MAX_NODES {
                    self.eq_limit_notice = Some(id);
                } else {
                    let clamped_freq = freq_hz.clamp(20.0, 20_000.0);
                    let insert_idx = nodes
                        .iter()
                        .position(|n| n.freq_hz > clamped_freq)
                        .unwrap_or(nodes.len());
                    nodes.insert(
                        insert_idx,
                        EqNodeState {
                            enabled: true,
                            kind: FilterKind::Peaking,
                            freq_hz: clamped_freq,
                            gain_db: gain_db.clamp(-12.0, 12.0),
                            q: 1.0,
                        },
                    );
                    self.selected_eq_band.insert(id, insert_idx);
                    self.eq_limit_notice = None;
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::DeleteEqNode { id, band } => {
                self.eq_context_menu = None;
                let page = self.config.playback_pages.entry(id).or_default();
                let nodes = page.ensure_eq_nodes_mut();
                if nodes.len() > EQ_MIN_NODES && band < nodes.len() {
                    nodes.remove(band);
                    let next_sel = band.min(nodes.len().saturating_sub(1));
                    self.selected_eq_band.insert(id, next_sel);
                    if self.eq_limit_notice == Some(id) {
                        self.eq_limit_notice = None;
                    }
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::CloseEqContextMenu => {
                self.eq_context_menu = None;
                self.hovered_eq_menu_item = None;
            }
            Msg::DismissEqLimitNotice => {
                self.eq_limit_notice = None;
            }
            Msg::HoverEqMenuItem(idx) => {
                self.hovered_eq_menu_item = idx;
            }
            Msg::HoverEqPill(idx) => {
                self.hovered_eq_pill = idx;
            }
            Msg::SelectEqBand(id, band) => {
                self.eq_context_menu = None;
                let max_idx = self
                    .config
                    .playback_pages
                    .get(&id)
                    .map_or(0, |p| p.normalized_eq_nodes().len().saturating_sub(1));
                self.selected_eq_band.insert(id, band.min(max_idx));
            }
            Msg::ToggleEqBand { id, band, enabled } => {
                self.eq_context_menu = None;
                let page = self.config.playback_pages.entry(id).or_default();
                let nodes = page.ensure_eq_nodes_mut();
                if let Some(node) = nodes.get_mut(band) {
                    node.enabled = enabled;
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::SetEqBand { id, band, db } => {
                let page = self.config.playback_pages.entry(id).or_default();
                let nodes = page.ensure_eq_nodes_mut();
                if let Some(node) = nodes.get_mut(band) {
                    node.gain_db = db.clamp(-12.0, 12.0);
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::SetEqBandFreq { id, band, freq_hz } => {
                let page = self.config.playback_pages.entry(id).or_default();
                let nodes = page.ensure_eq_nodes_mut();
                if let Some(node) = nodes.get_mut(band) {
                    node.freq_hz = freq_hz.clamp(20.0, 20_000.0);
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::SetEqBandQ { id, band, q } => {
                let page = self.config.playback_pages.entry(id).or_default();
                let nodes = page.ensure_eq_nodes_mut();
                if let Some(node) = nodes.get_mut(band) {
                    node.q = q.clamp(0.1, 18.0);
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::SetEqBandKind { id, band, kind } => {
                let page = self.config.playback_pages.entry(id).or_default();
                let nodes = page.ensure_eq_nodes_mut();
                if let Some(node) = nodes.get_mut(band) {
                    node.kind = kind;
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::SetEqPreamp(id, preamp_db) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .eq_preamp_db = normalize_preamp_db(preamp_db);
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::ApplyEqPreset(id, preset_idx) => {
                if let Some(&(_, gains)) = EQ_PRESETS.get(preset_idx) {
                    let page = self.config.playback_pages.entry(id).or_default();
                    page.eq_gains_db = gains;
                    let mapped = preset_5_to_6_gains(gains);
                    page.eq_nodes = DEFAULT_EQ_6
                        .iter()
                        .enumerate()
                        .map(|(i, &(kind, freq_hz, q))| EqNodeState {
                            enabled: true,
                            kind,
                            freq_hz,
                            gain_db: mapped[i],
                            q,
                        })
                        .collect();
                    self.selected_eq_band.insert(id, 0);
                    self.eq_limit_notice = None;
                    self.eq_context_menu = None;
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::ResetEq(id) => {
                let page = self.config.playback_pages.entry(id).or_default();
                page.eq_gains_db = [0.0; 5];
                page.eq_nodes = default_eq_nodes();
                page.eq_preamp_db = 0.0;
                self.selected_eq_band.insert(id, 0);
                self.eq_limit_notice = None;
                self.eq_context_menu = None;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::ToggleSpatial(id, on) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .spatial_enabled = on;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::SetSpatialHeadphones(id, on) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .spatial_headphones = on;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::SetSpatialImmersion(id, val) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .spatial_immersion = val;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::SetSpatialDistance(id, val) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .spatial_distance = val;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::ToggleBoost(id, on) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .boost_enabled = on;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::SetBoostDb(id, val) => {
                self.config.playback_pages.entry(id).or_default().boost_db = val;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::ToggleSmartVol(id, on) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .smart_vol_enabled = on;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::SetSmartVolLevel(id, val) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .smart_vol_level = val;
                self.sync_channel_dsp(id);
                save_config = true;
            }
            Msg::ToggleAiNc(on) => {
                self.config.mic_page.ai_nc_enabled = on;
                self.sync_mic_dsp();
                save_config = true;
            }
            Msg::SetAiNcStrength(val) => {
                self.config.mic_page.ai_nc_strength = val;
                self.sync_mic_dsp();
                save_config = true;
            }
            Msg::ToggleGate(on) => {
                self.config.mic_page.gate_enabled = on;
                self.sync_mic_dsp();
                save_config = true;
            }
            Msg::SetGateThreshold(val) => {
                self.config.mic_page.gate_threshold_db = val;
                self.sync_mic_dsp();
                save_config = true;
            }
            Msg::ToggleCompressor(on) => {
                self.config.mic_page.compressor_enabled = on;
                self.sync_mic_dsp();
                save_config = true;
            }
            Msg::SetCompressorLevel(val) => {
                self.config.mic_page.compressor_level = val;
                self.sync_mic_dsp();
                save_config = true;
            }
        }
        if save_config {
            self.config.capture_states(&self.states);
            self.config.chat_mix_balance = self.chat_mix.balance();
            mark_config_dirty();
            sync_app = true;
        }
        if sync_app {
            {
                let mut shared = self.shared.borrow_mut();
                shared.config = self.config.clone();
                shared.states.clone_from(&self.states);
            }
            let _ = self.app_sender.send(AppMsg::SyncFromWindow);
        }
    }

    fn view(&self, _input: &SharedWindowInput, ctx: &mut ViewContext<Self>) -> View {
        let content = match self.page {
            Page::Mixer => self.build_mixer_page(ctx),
            Page::Channel(ChannelId::Mic) => self.build_mic_page(ctx),
            Page::Channel(id) => self.build_playback_page(id, ctx),
            Page::Tutorial => self.build_tutorial_page(ctx),
            Page::Changelog => self.build_changelog_page(ctx),
            Page::Settings => self.build_settings_page(ctx),
        };
        let main_view: View = content;

        let accent = self.accent_color();
        let lang = self.config.language;
        let pane_w = self.pane_w_anim;
        let show_labels = pane_w > 118.0;
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let nav_fg = if is_dark {
            Color {
                a: 255,
                r: 238,
                g: 240,
                b: 245,
            }
        } else {
            Color {
                a: 255,
                r: 24,
                g: 26,
                b: 32,
            }
        };
        let nav_selected_bg = if is_dark {
            Color {
                a: 24,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 18,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let nav_bg = if is_dark {
            Color {
                a: 28,
                r: 0,
                g: 0,
                b: 0,
            }
        } else {
            Color {
                a: 14,
                r: 0,
                g: 0,
                b: 0,
            }
        };
        let make_nav_row =
            |tag: &'static str, label: &'static str, glyph: &'static str, target: Page| -> View {
                let selected = self.page == target;
                let hovered = self.hovered_nav == Some(tag);
                let hover_bg = if is_dark {
                    Color {
                        a: 15,
                        r: 255,
                        g: 255,
                        b: 255,
                    }
                } else {
                    Color {
                        a: 11,
                        r: 0,
                        g: 0,
                        b: 0,
                    }
                };
                let indicator = Rectangle::new()
                    .width(3.0)
                    .height(if selected {
                        18.0
                    } else if hovered {
                        10.0
                    } else {
                        16.0
                    })
                    .radius_x(1.5)
                    .radius_y(1.5)
                    .fill(if selected {
                        accent
                    } else if hovered {
                        Color {
                            a: 165,
                            r: accent.r,
                            g: accent.g,
                            b: accent.b,
                        }
                    } else {
                        Color {
                            a: 0,
                            r: 0,
                            g: 0,
                            b: 0,
                        }
                    })
                    .vertical_alignment(VerticalAlignment::Center);
                let icon = FontIcon::new()
                    .glyph(glyph)
                    .font_size(15.0)
                    .foreground(if selected {
                        accent
                    } else if hovered {
                        Color {
                            a: 235,
                            r: accent.r,
                            g: accent.g,
                            b: accent.b,
                        }
                    } else {
                        nav_fg
                    })
                    .opacity(if selected || hovered { 1.0 } else { 0.85 })
                    .vertical_alignment(VerticalAlignment::Center);
                let label_node = Border::new()
                    .opacity(if self.pane_open {
                        if selected || hovered { 1.0 } else { 0.84 }
                    } else {
                        0.0
                    })
                    .opacity_transition(Duration::from_millis(90))
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(
                        TextBlock::new()
                            .text(label)
                            .font_size(13.5)
                            .foreground(nav_fg)
                            .vertical_alignment(VerticalAlignment::Center),
                    );
                Border::new()
                    .height(38.0)
                    .corner_radius(6.0)
                    .padding(windows_reactor::Thickness::new(10.0, 0.0, 10.0, 0.0))
                    .background(
                        if matches!(tag, "tutorial" | "settings" | "update") && selected {
                            nav_selected_bg
                        } else if matches!(tag, "tutorial" | "settings" | "update") && hovered {
                            hover_bg
                        } else {
                            Color {
                                a: 1,
                                r: 0,
                                g: 0,
                                b: 0,
                            }
                        },
                    )
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .on_pointer_entered(
                        ctx.callback(move |_: PointerEventInfo| Msg::HoverNav(Some(tag))),
                    )
                    .on_pointer_exited(ctx.callback(|_: PointerEventInfo| Msg::HoverNav(None)))
                    .on_pointer_pressed(
                        ctx.callback(move |_: PointerEventInfo| {
                            Msg::Navigate(Some(tag.to_owned()))
                        }),
                    )
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(11.0)
                            .horizontal_alignment(HorizontalAlignment::Left)
                            .vertical_alignment(VerticalAlignment::Center)
                            .children((icon, label_node)),
                    )
                    .into()
            };

        let logo_toggle = Border::new()
            .height(40.0)
            .width(if self.pane_open { 184.0 } else { 36.0 })
            .corner_radius(6.0)
            .padding(windows_reactor::Thickness::new(6.0, 0.0, 6.0, 0.0))
            .background(if self.hovered_logo {
                if is_dark {
                    Color {
                        a: 18,
                        r: 255,
                        g: 255,
                        b: 255,
                    }
                } else {
                    Color {
                        a: 14,
                        r: 0,
                        g: 0,
                        b: 0,
                    }
                }
            } else {
                Color {
                    a: 1,
                    r: 0,
                    g: 0,
                    b: 0,
                }
            })
            .horizontal_alignment(HorizontalAlignment::Left)
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .on_pointer_entered(ctx.callback(|_: PointerEventInfo| Msg::HoverLogo(true)))
            .on_pointer_exited(ctx.callback(|_: PointerEventInfo| Msg::HoverLogo(false)))
            .on_pointer_pressed(ctx.callback(|_: PointerEventInfo| Msg::ToggleSidebar))
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(10.0)
                    .horizontal_alignment(HorizontalAlignment::Left)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        draw_logo_mark(accent, 24.0),
                        Border::new()
                            .opacity(if self.pane_open { 1.0 } else { 0.0 })
                            .opacity_transition(Duration::from_millis(90))
                            .vertical_alignment(VerticalAlignment::Center)
                            .content(
                                TextBlock::new()
                                    .text("RustMix")
                                    .font_size(15.0)
                                    .foreground(nav_fg)
                                    .vertical_alignment(VerticalAlignment::Center),
                            ),
                    )),
            );

        let sidebar_bg_slide = Border::new()
            .width(if self.pane_open { 200.0 } else { 52.0 })
            .background(Color {
                a: 255,
                r: nav_bg.r,
                g: nav_bg.g,
                b: nav_bg.b,
            })
            .corner_radius(CornerRadius {
                top_left: 0.0,
                top_right: 12.0,
                bottom_right: 0.0,
                bottom_left: 0.0,
            })
            .is_hit_test_visible(false)
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Stretch);

        let sidebar_fg = Border::new()
            .width(if self.pane_open { 200.0 } else { 52.0 })
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .padding(windows_reactor::Thickness::new(8.0, 8.0, 8.0, 8.0))
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Stretch)
            .content(
                Grid::new()
                    .rows([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
                    .row_spacing(6.0)
                    .children((
                        logo_toggle.grid_row(0),
                        {
                            let slide_w = (pane_w - 16.0).max(28.0);
                            let selected_idx: Option<f64> = match self.page {
                                Page::Mixer => Some(0.0),
                                Page::Channel(ChannelId::Game) => Some(1.0),
                                Page::Channel(ChannelId::Chat) => Some(2.0),
                                Page::Channel(ChannelId::Media) => Some(3.0),
                                Page::Channel(ChannelId::Aux) => Some(4.0),
                                Page::Channel(ChannelId::Mic) => Some(5.0),
                                _ => None,
                            };
                            let hover_idx: Option<f64> = match self.hovered_nav {
                                Some("mixer") => Some(0.0),
                                Some("game") => Some(1.0),
                                Some("chat") => Some(2.0),
                                Some("media") => Some(3.0),
                                Some("aux") => Some(4.0),
                                Some("mic") => Some(5.0),
                                _ => None,
                            };
                            let selected_y = selected_idx.unwrap_or(0.0) * 40.0;
                            let hover_y = hover_idx.unwrap_or(selected_idx.unwrap_or(0.0)) * 40.0;
                            let hover_bg = if is_dark {
                                Color {
                                    a: 18,
                                    r: 255,
                                    g: 255,
                                    b: 255,
                                }
                            } else {
                                Color {
                                    a: 14,
                                    r: 0,
                                    g: 0,
                                    b: 0,
                                }
                            };
                            // True GPU-composited WinUI 3 Composition transitions (60fps, zero rebuild/flash).
                            let sliding_pills = Canvas::new()
                                .is_hit_test_visible(false)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .vertical_alignment(VerticalAlignment::Stretch)
                                .children((
                                    Border::new()
                                        .width(if self.pane_open { 184.0 } else { 36.0 })
                                        .height(38.0)
                                        .corner_radius(6.0)
                                        .background(hover_bg)
                                        .is_hit_test_visible(false)
                                        .translation(0.0, hover_y)
                                        .translation_transition(Duration::from_millis(180))
                                        .opacity(if hover_idx.is_some() { 1.0 } else { 0.0 })
                                        .opacity_transition(Duration::from_millis(130)),
                                    Border::new()
                                        .width(if self.pane_open { 184.0 } else { 36.0 })
                                        .height(38.0)
                                        .corner_radius(6.0)
                                        .background(nav_selected_bg)
                                        .is_hit_test_visible(false)
                                        .translation(0.0, selected_y)
                                        .translation_transition(Duration::from_millis(210))
                                        .opacity(if selected_idx.is_some() { 1.0 } else { 0.0 })
                                        .opacity_transition(Duration::from_millis(150)),
                                ));
                            let nav_list = StackPanel::new().spacing(2.0).children((
                                make_nav_row(
                                    "mixer",
                                    lang.tr("Mixer", "Mezclador"),
                                    "\u{E9E9}",
                                    Page::Mixer,
                                ),
                                make_nav_row(
                                    "game",
                                    lang.tr("Game", "Juego"),
                                    "\u{E767}",
                                    Page::Channel(ChannelId::Game),
                                ),
                                make_nav_row(
                                    "chat",
                                    lang.tr("Chat", "Chat"),
                                    "\u{E8BD}",
                                    Page::Channel(ChannelId::Chat),
                                ),
                                make_nav_row(
                                    "media",
                                    lang.tr("Media", "Multimedia"),
                                    "\u{E768}",
                                    Page::Channel(ChannelId::Media),
                                ),
                                make_nav_row(
                                    "aux",
                                    lang.tr("Aux", "Aux"),
                                    "\u{E71C}",
                                    Page::Channel(ChannelId::Aux),
                                ),
                                make_nav_row(
                                    "mic",
                                    lang.tr("Mic", "Micrófono"),
                                    "\u{E720}",
                                    Page::Channel(ChannelId::Mic),
                                ),
                            ));
                            Grid::new()
                                .grid_row(1)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .vertical_alignment(VerticalAlignment::Stretch)
                                .children((sliding_pills, nav_list))
                        },
                        StackPanel::new().spacing(2.0).grid_row(2).children({
                            let has_avail = self
                                .updater_state
                                .lock()
                                .ok()
                                .is_some_and(|st| st.available.is_some());
                            let first_bottom: View = if has_avail {
                                let up_selected = self.page == Page::Changelog;
                                let up_hovered = self.hovered_nav == Some("update");
                                let up_hover_bg = if is_dark {
                                    Color {
                                        a: 28,
                                        r: accent.r,
                                        g: accent.g,
                                        b: accent.b,
                                    }
                                } else {
                                    Color {
                                        a: 20,
                                        r: accent.r,
                                        g: accent.g,
                                        b: accent.b,
                                    }
                                };
                                Border::new()
                                    .height(38.0)
                                    .corner_radius(6.0)
                                    .padding(if show_labels {
                                        windows_reactor::Thickness::new(10.0, 0.0, 10.0, 0.0)
                                    } else {
                                        windows_reactor::Thickness::new(6.0, 0.0, 6.0, 0.0)
                                    })
                                    .background(if up_selected || up_hovered {
                                        up_hover_bg
                                    } else {
                                        Color {
                                            a: 1,
                                            r: 0,
                                            g: 0,
                                            b: 0,
                                        }
                                    })
                                    .horizontal_alignment(HorizontalAlignment::Stretch)
                                    .pointer_cursor(InputSystemCursorShape::Arrow)
                                    .on_pointer_entered(ctx.callback(|_: PointerEventInfo| {
                                        Msg::HoverNav(Some("update"))
                                    }))
                                    .on_pointer_exited(
                                        ctx.callback(|_: PointerEventInfo| Msg::HoverNav(None)),
                                    )
                                    .on_pointer_pressed(
                                        ctx.callback(|_: PointerEventInfo| Msg::OpenChangelog),
                                    )
                                    .content(
                                        StackPanel::new()
                                            .orientation(Orientation::Horizontal)
                                            .spacing(11.0)
                                            .horizontal_alignment(if show_labels {
                                                HorizontalAlignment::Left
                                            } else {
                                                HorizontalAlignment::Center
                                            })
                                            .vertical_alignment(VerticalAlignment::Center)
                                            .children(if show_labels {
                                                vec![
                                                    FontIcon::new()
                                                        .glyph("\u{E896}")
                                                        .font_size(15.0)
                                                        .foreground(accent)
                                                        .vertical_alignment(
                                                            VerticalAlignment::Center,
                                                        )
                                                        .into(),
                                                    TextBlock::new()
                                                        .text(lang.tr("Update", "Actualizar"))
                                                        .font_size(13.5)
                                                        .foreground(accent)
                                                        .vertical_alignment(
                                                            VerticalAlignment::Center,
                                                        )
                                                        .into(),
                                                ]
                                            } else {
                                                vec![
                                                    FontIcon::new()
                                                        .glyph("\u{E896}")
                                                        .font_size(15.0)
                                                        .foreground(accent)
                                                        .vertical_alignment(
                                                            VerticalAlignment::Center,
                                                        )
                                                        .into(),
                                                ]
                                            }),
                                    )
                                    .into()
                            } else {
                                make_nav_row(
                                    "tutorial",
                                    lang.tr("Guide", "Guía"),
                                    "\u{E897}",
                                    Page::Tutorial,
                                )
                            };
                            vec![
                                first_bottom,
                                make_nav_row(
                                    "settings",
                                    lang.tr("Settings", "Ajustes"),
                                    "\u{E713}",
                                    Page::Settings,
                                ),
                            ]
                        }),
                    )),
            );

        let shell = Grid::new()
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .children((
                Border::new()
                    .margin(windows_reactor::Thickness::new(
                        if self.pane_open { 200.0 } else { 52.0 },
                        0.0,
                        0.0,
                        0.0,
                    ))
                    .opacity(self.page_opacity)
                    .opacity_transition(Duration::from_millis(160))
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .vertical_alignment(VerticalAlignment::Stretch)
                    .content(main_view),
                sidebar_bg_slide,
                sidebar_fg,
            ));

        let backdrop = match self.config.backdrop {
            BackdropKind::Mica => SystemBackdrop::Mica,
            BackdropKind::MicaAlt => SystemBackdrop::MicaAlt,
            BackdropKind::Acrylic => SystemBackdrop::Acrylic,
            BackdropKind::None => SystemBackdrop::None,
        };
        let theme = match self.config.effective_theme() {
            ThemeMode::System => WindowTheme::System,
            ThemeMode::Light => WindowTheme::Light,
            ThemeMode::Dark => WindowTheme::Dark,
        };
        let mut visuals = WindowVisuals::new().backdrop(backdrop).theme(theme);
        if let Some(icon_path) = ensure_accent_ico(self.config.accent_rgb) {
            visuals = visuals.icon(icon_path.clone());
            #[cfg(target_os = "windows")]
            flyout_win32::apply_main_window_icon(&icon_path);
        }
        ctx.window_visuals(visuals);
        #[cfg(target_os = "windows")]
        flyout_win32::apply_main_dwm_border(self.config.effective_theme() != ThemeMode::Light);
        #[cfg(target_os = "windows")]
        flyout_win32::apply_main_min_size(1120, 680);
        let mut layers: Vec<View> = vec![shell.into()];
        if let Some(step) = self.tour_step {
            layers.push(self.build_tour_overlay(step, ctx));
        }
        if let Some(dd_overlay) = self.build_dropdown_overlay(ctx) {
            layers.push(dd_overlay);
        }
        if let Some(eq_menu) = self.build_eq_context_menu_overlay(ctx) {
            layers.push(eq_menu);
        }
        if let Some(drag) = &self.dm_drag {
            let accent = self.accent_color();
            let ghost_left = (drag.x - 16.0).max(0.0);
            let ghost_top = (drag.y - 22.0).max(0.0);
            let ghost_fg = if drag.connected {
                Color {
                    a: 255,
                    r: 244,
                    g: 246,
                    b: 250,
                }
            } else {
                Color {
                    a: 220,
                    r: 190,
                    g: 196,
                    b: 208,
                }
            };
            let ghost = Border::new()
                .background(Color {
                    a: 240,
                    r: 30,
                    g: 32,
                    b: 40,
                })
                .border_brush(accent)
                .border_thickness(1.5)
                .corner_radius(8.0)
                .padding(windows_reactor::Thickness::new(10.0, 7.0, 12.0, 7.0))
                .opacity(0.96)
                .is_hit_test_visible(false)
                .canvas_left(ghost_left)
                .canvas_top(ghost_top)
                .content(
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(8.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((
                            FontIcon::new()
                                .glyph(drag.connector.glyph())
                                .font_size(14.0)
                                .foreground(
                                    if drag.connector == device_manager::DeviceConnector::Bluetooth
                                    {
                                        Color {
                                            a: 255,
                                            r: 86,
                                            g: 166,
                                            b: 255,
                                        }
                                    } else {
                                        ghost_fg
                                    },
                                )
                                .vertical_alignment(VerticalAlignment::Center),
                            TextBlock::new()
                                .text(&drag.name)
                                .font_size(12.5)
                                .foreground(ghost_fg)
                                .vertical_alignment(VerticalAlignment::Center),
                        )),
                );
            layers.push(
                Canvas::new()
                    .is_hit_test_visible(false)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .vertical_alignment(VerticalAlignment::Stretch)
                    .children((ghost,))
                    .into(),
            );
        }
        let final_root: View = if layers.len() == 1 {
            layers.pop().unwrap()
        } else {
            Grid::new()
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .vertical_alignment(VerticalAlignment::Stretch)
                .children(layers)
                .into()
        };
        let mut root_border = Border::new()
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .content(final_root);
        if self.eq_context_menu.is_some() {
            let sender = ctx.sender();
            root_border =
                root_border.on_preview_key_down(RoutedCallback::new(move |ev: KeyEventInfo| {
                    if ev.key == VirtualKey::ESCAPE {
                        let _ = sender.send(Msg::CloseEqContextMenu);
                        true
                    } else {
                        false
                    }
                }));
        }
        ctx.window_frame("", root_border)
    }
}

/// Generate and cache a 32×32 32-bit BGRA `.ico` containing the 3-fader `RustMix`
/// logo tinted by `accent_rgb`, so the window and taskbar icon follow the user's
/// accent color with zero pre-baked PNGs per color.
/// Extract a 32×32 ARGB icon from a Windows executable path into a cached `.ico` file.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn extract_app_icon_ico(exe_path: &str) -> Option<String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    if exe_path.is_empty() {
        return None;
    }
    thread_local! {
        static APP_ICON_CACHE: RefCell<std::collections::HashMap<String, Option<String>>> =
            RefCell::new(std::collections::HashMap::new());
    }
    if let Some(hit) = APP_ICON_CACHE.with(|c| c.borrow().get(exe_path).cloned()) {
        return hit;
    }

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in exe_path.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let dir = base.join("RustMix").join("cache").join("app_icons");
    let _ = fs::create_dir_all(&dir);
    let out_path = dir.join(format!("{hash:016x}.ico"));
    if out_path.exists() {
        let s = out_path.to_str().map(str::to_owned);
        APP_ICON_CACHE.with(|c| {
            c.borrow_mut().insert(exe_path.to_owned(), s.clone());
        });
        return s;
    }

    #[repr(C)]
    struct ShFileInfoW {
        h_icon: *mut core::ffi::c_void,
        i_icon: i32,
        dw_attributes: u32,
        sz_display_name: [u16; 260],
        sz_type_name: [u16; 80],
    }
    #[repr(C)]
    struct IconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: *mut core::ffi::c_void,
        hbm_color: *mut core::ffi::c_void,
    }
    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetFileInfoW(
            psz_path: *const u16,
            dw_file_attributes: u32,
            psfi: *mut ShFileInfoW,
            cb_file_info: u32,
            u_flags: u32,
        ) -> usize;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetIconInfo(h_icon: *mut core::ffi::c_void, piconinfo: *mut IconInfo) -> i32;
        fn DestroyIcon(h_icon: *mut core::ffi::c_void) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        fn DeleteDC(hdc: *mut core::ffi::c_void) -> i32;
        fn DeleteObject(ho: *mut core::ffi::c_void) -> i32;
        fn GetDIBits(
            hdc: *mut core::ffi::c_void,
            hbm: *mut core::ffi::c_void,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut u8,
            lpbmi: *mut BitmapInfoHeader,
            usage: u32,
        ) -> i32;
    }

    const SHGFI_ICON: u32 = 0x0000_0100;
    const SHGFI_LARGEICON: u32 = 0x0000_0000;
    const SIZE: usize = 32;
    let wide: Vec<u16> = OsStr::new(exe_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut result: Option<String> = None;

    unsafe {
        let mut sfi = std::mem::zeroed::<ShFileInfoW>();
        let ok = SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut sfi,
            u32::try_from(std::mem::size_of::<ShFileInfoW>()).unwrap_or(0),
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok != 0 && !sfi.h_icon.is_null() {
            let mut ii = std::mem::zeroed::<IconInfo>();
            if GetIconInfo(sfi.h_icon, &mut ii) != 0 && !ii.hbm_color.is_null() {
                let hdc = CreateCompatibleDC(std::ptr::null_mut());
                if !hdc.is_null() {
                    let mut bmi = BitmapInfoHeader {
                        bi_size: 40,
                        bi_width: SIZE as i32,
                        bi_height: SIZE as i32,
                        bi_planes: 1,
                        bi_bit_count: 32,
                        bi_compression: 0,
                        bi_size_image: (SIZE * SIZE * 4) as u32,
                        bi_x_pels_per_meter: 0,
                        bi_y_pels_per_meter: 0,
                        bi_clr_used: 0,
                        bi_clr_important: 0,
                    };
                    let mut xor = vec![0u8; SIZE * SIZE * 4];
                    let lines = GetDIBits(
                        hdc,
                        ii.hbm_color,
                        0,
                        SIZE as u32,
                        xor.as_mut_ptr(),
                        &mut bmi,
                        0,
                    );
                    if lines > 0 {
                        let and_size = SIZE * 4;
                        let img_size = (40 + xor.len() + and_size) as u32;
                        let mut out = Vec::with_capacity(6 + 16 + img_size as usize);
                        out.extend_from_slice(&0u16.to_le_bytes());
                        out.extend_from_slice(&1u16.to_le_bytes());
                        out.extend_from_slice(&1u16.to_le_bytes());
                        out.push(SIZE as u8);
                        out.push(SIZE as u8);
                        out.push(0);
                        out.push(0);
                        out.extend_from_slice(&1u16.to_le_bytes());
                        out.extend_from_slice(&32u16.to_le_bytes());
                        out.extend_from_slice(&img_size.to_le_bytes());
                        out.extend_from_slice(&22u32.to_le_bytes());
                        // BITMAPINFOHEADER (height doubled for XOR + AND)
                        out.extend_from_slice(&40u32.to_le_bytes());
                        out.extend_from_slice(&(SIZE as i32).to_le_bytes());
                        out.extend_from_slice(&((SIZE * 2) as i32).to_le_bytes());
                        out.extend_from_slice(&1u16.to_le_bytes());
                        out.extend_from_slice(&32u16.to_le_bytes());
                        out.extend_from_slice(&0u32.to_le_bytes());
                        out.extend_from_slice(&((xor.len() + and_size) as u32).to_le_bytes());
                        out.extend_from_slice(&0i32.to_le_bytes());
                        out.extend_from_slice(&0i32.to_le_bytes());
                        out.extend_from_slice(&0u32.to_le_bytes());
                        out.extend_from_slice(&0u32.to_le_bytes());
                        out.extend_from_slice(&xor);
                        out.resize(out.len() + and_size, 0);
                        if fs::write(&out_path, &out).is_ok() {
                            result = out_path.to_str().map(str::to_owned);
                        }
                    }
                    DeleteDC(hdc);
                }
                if !ii.hbm_color.is_null() {
                    DeleteObject(ii.hbm_color);
                }
                if !ii.hbm_mask.is_null() {
                    DeleteObject(ii.hbm_mask);
                }
            }
            DestroyIcon(sfi.h_icon);
        }
    }

    APP_ICON_CACHE.with(|c| {
        c.borrow_mut().insert(exe_path.to_owned(), result.clone());
    });
    result
}

#[cfg(not(target_os = "windows"))]
fn extract_app_icon_ico(_exe_path: &str) -> Option<String> {
    None
}

fn tour_page_for(step: usize) -> Page {
    match step {
        0..=2 => Page::Mixer,
        3 => Page::Channel(ChannelId::Game),
        4 => Page::Channel(ChannelId::Mic),
        _ => Page::Settings,
    }
}

fn ensure_accent_ico(accent_rgb: [u8; 3]) -> Option<String> {
    thread_local! {
        static ICO_CACHE: RefCell<Option<([u8; 3], String)>> = const { RefCell::new(None) };
    }
    if let Some(cached) = ICO_CACHE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|(rgb, _)| *rgb == accent_rgb)
            .map(|(_, path)| path.clone())
    }) {
        return Some(cached);
    }
    let [ar, ag, ab] = accent_rgb;
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let dir = base.join("RustMix").join("cache");
    if fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let path = dir.join(format!("rustmix_{ar:02x}{ag:02x}{ab:02x}.ico"));
    if !path.exists() {
        let bytes = build_logo_ico_32(accent_rgb);
        if fs::write(&path, bytes).is_err() {
            return None;
        }
    }
    let result = path.to_str().map(str::to_owned);
    if let Some(ref s) = result {
        ICO_CACHE.with(|c| {
            *c.borrow_mut() = Some((accent_rgb, s.clone()));
        });
    }
    result
}

#[allow(clippy::cast_precision_loss)]
fn build_logo_ico_32(accent_rgb: [u8; 3]) -> Vec<u8> {
    const SIZE: usize = 32;
    const HEADER_SIZE: usize = 6 + 16 + 40;
    const XOR_SIZE: usize = SIZE * SIZE * 4;
    const AND_ROW: usize = 4; // 32 pixels / 8 bits = 4 bytes per row
    const AND_SIZE: usize = SIZE * AND_ROW;
    const IMAGE_SIZE: u32 = (40 + XOR_SIZE + AND_SIZE) as u32;

    let mut out = Vec::with_capacity(HEADER_SIZE + XOR_SIZE + AND_SIZE);
    // ICONDIR
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = ICO
    out.extend_from_slice(&1u16.to_le_bytes()); // count = 1
    // ICONDIRENTRY
    out.push(SIZE as u8);
    out.push(SIZE as u8);
    out.push(0); // colors
    out.push(0); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bit count
    out.extend_from_slice(&IMAGE_SIZE.to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes()); // offset
    // BITMAPINFOHEADER
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(SIZE as i32).to_le_bytes());
    out.extend_from_slice(&((SIZE * 2) as i32).to_le_bytes()); // height * 2 (XOR + AND)
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bpp
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&((XOR_SIZE + AND_SIZE) as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    let [ar, ag, ab] = accent_rgb;
    let faders: [(f32, f32); 3] = [(8.0, 11.0), (16.0, 21.0), (24.0, 9.0)];

    // Bottom-up BGRA pixel rows
    for row in (0..SIZE).rev() {
        let y = row as f32 + 0.5;
        for col in 0..SIZE {
            let x = col as f32 + 0.5;
            // Rounded square badge background
            let dx = (x - 16.0).abs() - 10.0;
            let dy = (y - 16.0).abs() - 10.0;
            let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0);
            if dist > 6.0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let mut px = [36u8, 30, 28, 255]; // #1C1E24 in BGRA

            for &(cx, cap_y) in &faders {
                // Full track
                if (x - cx).abs() <= 1.2 && (5.0..=27.0).contains(&y) {
                    px = [110, 102, 98, 255];
                }
                // Filled accent lower track
                if (x - cx).abs() <= 1.2 && y >= cap_y && y <= 27.0 {
                    px = [ab, ag, ar, 255];
                }
                // Horizontal pill cap with accent border
                if (x - cx).abs() <= 3.1 && (y - cap_y).abs() <= 1.9 {
                    let is_border = (x - cx).abs() > 2.0 || (y - cap_y).abs() > 0.9;
                    px = if is_border {
                        [ab, ag, ar, 255]
                    } else {
                        [247, 245, 245, 255]
                    };
                }
            }
            out.extend_from_slice(&px);
        }
    }

    // AND mask (all 0 since alpha channel carries transparency)
    out.resize(out.len() + AND_SIZE, 0);
    out
}

/// Vectorial 3-fader `RustMix` logo mark drawn with `WinUI` 3 shapes tinted by the active accent.
fn draw_logo_mark(accent: Color, size: f64) -> View {
    let track_w = (size * 0.09).clamp(2.0, 4.0);
    let cap_w = (size * 0.22).max(5.0);
    let cap_h = (size * 0.13).max(3.0);
    let top = size * 0.12;
    let bottom = size * 0.88;
    let track_h = bottom - top;
    let track_bg = Color {
        a: 90,
        r: 140,
        g: 140,
        b: 150,
    };
    let cap_fill = Color {
        a: 255,
        r: 245,
        g: 245,
        b: 247,
    };

    let mut children: Vec<View> = Vec::new();
    for (x_frac, knob_frac) in [(0.20, 0.32), (0.50, 0.66), (0.80, 0.24)] {
        let cx = size * x_frac;
        let cap_y = track_h.mul_add(knob_frac, top);
        children.push(
            Rectangle::new()
                .width(track_w)
                .height(track_h)
                .radius_x(track_w * 0.5)
                .radius_y(track_w * 0.5)
                .fill(track_bg)
                .canvas_left(track_w.mul_add(-0.5, cx))
                .canvas_top(top)
                .into(),
        );
        children.push(
            Rectangle::new()
                .width(track_w)
                .height((bottom - cap_y).max(1.0))
                .radius_x(track_w * 0.5)
                .radius_y(track_w * 0.5)
                .fill(accent)
                .canvas_left(track_w.mul_add(-0.5, cx))
                .canvas_top(cap_y)
                .into(),
        );
        children.push(
            Rectangle::new()
                .width(cap_w)
                .height(cap_h)
                .radius_x(cap_h * 0.4)
                .radius_y(cap_h * 0.4)
                .fill(cap_fill)
                .stroke(accent)
                .stroke_thickness(1.2)
                .canvas_left(cap_w.mul_add(-0.5, cx))
                .canvas_top(cap_h.mul_add(-0.5, cap_y))
                .into(),
        );
    }

    Canvas::new()
        .width(size)
        .height(size)
        .children(children)
        .into()
}

const EQ_GRAPH_H: f64 = 232.0;
const EQ_PLOT_LEFT: f64 = 34.0;
const EQ_PLOT_RIGHT: f64 = 18.0;
const EQ_PAD_TOP: f64 = 18.0;
const EQ_PAD_BOTTOM: f64 = 26.0;
const EQ_LOG_MIN: f64 = 2.995_732_273_553_991; // 20.0_f64.ln()
const EQ_LOG_MAX: f64 = 9.903_487_552_536_127; // 20_000.0_f64.ln()

fn current_eq_graph_width(pane_open: bool) -> f64 {
    #[cfg(target_os = "windows")]
    let win_w = flyout_win32::main_client_size_dip().map_or(1280.0, |(w, _)| w);
    #[cfg(not(target_os = "windows"))]
    let win_w = 1280.0_f64;
    let sidebar_w = if pane_open { 200.0 } else { 52.0 };
    // Subtract sidebar, channel page outer padding (2x24), card padding+border (34),
    // subtle_surface padding (2x14), and scrollbar safety margin (12).
    (win_w - sidebar_w - CHANNEL_PAGE_PADDING * 2.0 - 34.0 - 28.0 - 12.0).clamp(520.0, 1800.0)
}

fn current_fader_height() -> f64 {
    #[cfg(target_os = "windows")]
    let win_h = flyout_win32::main_client_size_dip()
        .map(|(_, h)| h)
        .unwrap_or(720.0);
    #[cfg(not(target_os = "windows"))]
    let win_h = 720.0_f64;
    // Reserve ~400px for titlebar + header + channel title + device picker + %/mute + Assigned apps + padding.
    (win_h - 400.0).clamp(210.0, 620.0)
}

fn fader_y_from_pct(pct: f64) -> f64 {
    let h = current_fader_height();
    let clamped = pct.clamp(0.0, 150.0);
    h * (1.0 - clamped / 150.0)
}

fn fader_y_to_pct(y: f64) -> f64 {
    let h = current_fader_height();
    let norm = (1.0 - y / h).clamp(0.0, 1.0);
    norm * 150.0
}

fn eq_freq_to_x(freq_hz: f64, graph_w: f64) -> f64 {
    let plot_w = (graph_w - EQ_PLOT_LEFT - EQ_PLOT_RIGHT).max(1.0);
    let t = ((freq_hz.clamp(20.0, 20_000.0).ln() - EQ_LOG_MIN) / (EQ_LOG_MAX - EQ_LOG_MIN))
        .clamp(0.0, 1.0);
    t.mul_add(plot_w, EQ_PLOT_LEFT)
}

fn eq_x_to_freq(x: f64, graph_w: f64) -> f64 {
    let plot_w = (graph_w - EQ_PLOT_LEFT - EQ_PLOT_RIGHT).max(1.0);
    let t = ((x - EQ_PLOT_LEFT) / plot_w).clamp(0.0, 1.0);
    EQ_LOG_MIN.mul_add(1.0 - t, EQ_LOG_MAX * t).exp()
}

fn eq_db_to_y(db: f64) -> f64 {
    let usable = EQ_GRAPH_H - EQ_PAD_TOP - EQ_PAD_BOTTOM;
    let mid_y = usable.mul_add(0.5, EQ_PAD_TOP);
    let norm = (db / 12.0).clamp(-1.0, 1.0);
    norm.mul_add(-(usable * 0.5), mid_y)
}

fn eq_y_to_db(y: f64) -> f64 {
    let usable = EQ_GRAPH_H - EQ_PAD_TOP - EQ_PAD_BOTTOM;
    let mid_y = usable.mul_add(0.5, EQ_PAD_TOP);
    let half = usable * 0.5;
    let norm = ((mid_y - y) / half).clamp(-1.0, 1.0);
    ((norm * 12.0) * 10.0).round() / 10.0
}

fn eq_find_hit_node(
    nodes: &[EqNodeState],
    x: f64,
    y: f64,
    graph_w: f64,
    max_radius: f64,
) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, node) in nodes.iter().enumerate() {
        let nx = eq_freq_to_x(node.freq_hz, graph_w);
        let ny = eq_db_to_y(if node.kind.uses_gain() {
            node.gain_db
        } else {
            0.0
        });
        let dist = (x - nx).hypot(y - ny);
        if dist <= max_radius && best.is_none_or(|(_, bd)| dist < bd) {
            best = Some((i, dist));
        }
    }
    best.map(|(idx, _)| idx)
}

fn eq_find_nearest_node(nodes: &[EqNodeState], x: f64, y: f64, graph_w: f64) -> usize {
    let mut best = 0usize;
    let mut best_dist_sq = f64::MAX;
    for (i, node) in nodes.iter().enumerate() {
        let nx = eq_freq_to_x(node.freq_hz, graph_w);
        let ny = eq_db_to_y(if node.kind.uses_gain() {
            node.gain_db
        } else {
            0.0
        });
        let dx = x - nx;
        let dy = y - ny;
        let dist_sq = dx.mul_add(dx, dy * dy);
        if dist_sq < best_dist_sq {
            best_dist_sq = dist_sq;
            best = i;
        }
    }
    best
}

/// Interactive full-width 12-node parametric EQ curve evaluated with the real RBJ biquad DSP response.
#[allow(clippy::too_many_arguments)]
fn draw_eq_bars(
    id: ChannelId,
    nodes: &[EqNodeState],
    selected_band: usize,
    preamp_db: f64,
    enabled: bool,
    graph_w: f64,
    accent: Color,
    ctx: &ViewContext<RustMixWinUi>,
) -> View {
    let w = graph_w;
    let h = EQ_GRAPH_H;
    let usable = h - EQ_PAD_TOP - EQ_PAD_BOTTOM;
    let plot_w = (w - EQ_PLOT_LEFT - EQ_PLOT_RIGHT).max(1.0);
    let base_y = EQ_PAD_TOP + usable;
    let grid_line = Color {
        a: 32,
        r: 160,
        g: 166,
        b: 180,
    };
    let zero_line = Color {
        a: 105,
        r: 185,
        g: 192,
        b: 208,
    };
    let label_fg = Color {
        a: 165,
        r: 168,
        g: 175,
        b: 190,
    };
    let color = if enabled {
        accent
    } else {
        Color {
            a: 115,
            r: 140,
            g: 144,
            b: 155,
        }
    };
    let mut children: Vec<View> = Vec::new();
    for (frac, lbl) in [
        (0.0, "+12"),
        (0.25, "+6"),
        (0.5, "0"),
        (0.75, "-6"),
        (1.0, "-12"),
    ] {
        let y = usable.mul_add(frac, EQ_PAD_TOP);
        let is_zero = (frac - 0.5_f64).abs() < 0.01;
        children.push(
            Rectangle::new()
                .width(plot_w)
                .height(if is_zero { 1.5 } else { 1.0 })
                .fill(if is_zero { zero_line } else { grid_line })
                .canvas_left(EQ_PLOT_LEFT)
                .canvas_top(y)
                .into(),
        );
        children.push(
            TextBlock::new()
                .text(lbl)
                .font_size(10.0)
                .foreground(label_fg)
                .canvas_left(0.0)
                .canvas_top(y - 7.0)
                .into(),
        );
    }

    // Logarithmic vertical frequency grid lines + labels across full plot width
    for (freq, lbl) in [
        (20.0, "20"),
        (50.0, "50"),
        (100.0, "100"),
        (250.0, "250"),
        (500.0, "500"),
        (1_000.0, "1k"),
        (2_000.0, "2k"),
        (5_000.0, "5k"),
        (10_000.0, "10k"),
        (20_000.0, "20k"),
    ] {
        let cx = eq_freq_to_x(freq, w);
        children.push(
            Rectangle::new()
                .width(1.0)
                .height(usable)
                .fill(grid_line)
                .canvas_left(cx - 0.5)
                .canvas_top(EQ_PAD_TOP)
                .into(),
        );
        let lbl_left = (cx - 10.0).clamp(EQ_PLOT_LEFT - 6.0, w - 24.0);
        children.push(
            TextBlock::new()
                .text(lbl)
                .font_size(9.5)
                .foreground(label_fg)
                .canvas_left(lbl_left)
                .canvas_top(base_y + 5.0)
                .into(),
        );
    }

    // Evaluate real combined RBJ biquad magnitude response with extra bandwidth-aware
    // samples around each enabled node so narrow high-Q peaks/notches are never clipped.
    let steps = 128usize;
    let axis = eq_response_frequency_axis(steps + 1, nodes);
    let mut eq = ParametricEq::flat_12();
    eq.enabled = enabled;
    #[allow(clippy::cast_possible_truncation)]
    eq.set_preamp_db(preamp_db as f32);
    eq.bands = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            #[allow(clippy::cast_possible_truncation)]
            let mut b = EqBand::new(
                u8::try_from(i + 1).unwrap_or(1),
                n.kind,
                n.freq_hz as f32,
                n.gain_db as f32,
                n.q as f32,
            );
            b.enabled = n.enabled;
            b
        })
        .collect();
    let curve_db = ParametricEqProcessor::new(48_000, 2).map_or_else(
        |_| vec![0.0; axis.len()],
        |mut proc| {
            proc.update_params(&eq);
            proc.response_curve_db(&axis)
        },
    );

    // Layered translucent filled area under the EQ curve + crisp stroke (exact freq-mapped X)
    let fill_color = Color {
        a: if enabled { 54 } else { 18 },
        r: color.r,
        g: color.g,
        b: color.b,
    };
    let mut prev_x = eq_freq_to_x(f64::from(axis[0]), w);
    let mut prev_y = eq_db_to_y(f64::from(curve_db[0]));
    for (s, (&freq, &db)) in axis.iter().zip(curve_db.iter()).enumerate() {
        let x = eq_freq_to_x(f64::from(freq), w);
        let y = eq_db_to_y(f64::from(db));
        let seg_w = if s > 0 { (x - prev_x).max(1.0) } else { 1.0 };
        let fill_top = y.min(base_y);
        let fill_h = (base_y - fill_top).max(1.0);
        if s > 0 {
            children.push(
                Rectangle::new()
                    .width(seg_w + 0.75)
                    .height(fill_h)
                    .fill(fill_color)
                    .canvas_left(prev_x)
                    .canvas_top(fill_top)
                    .into(),
            );
            children.push(
                Line::new()
                    .x1(prev_x)
                    .y1(prev_y)
                    .x2(x)
                    .y2(y)
                    .stroke(color)
                    .stroke_thickness(if enabled { 2.6 } else { 1.4 })
                    .into(),
            );
            prev_x = x;
            prev_y = y;
        }
    }

    // Draggable circular EQ nodes: disabled nodes render as hollow muted rings (excluded from DSP/curve).
    let draw_node = |children: &mut Vec<View>, i: usize, node: &EqNodeState| {
        let is_sel = i == selected_band;
        let cx = eq_freq_to_x(node.freq_hz, w);
        let node_y = eq_db_to_y(if node.kind.uses_gain() {
            node.gain_db
        } else {
            0.0
        });
        let is_active = enabled && node.enabled;
        let node_fill = if is_active {
            color
        } else {
            Color {
                a: 225,
                r: 28,
                g: 30,
                b: 36,
            }
        };
        let node_stroke = if is_active {
            Color {
                a: if is_sel { 255 } else { 220 },
                r: 245,
                g: 247,
                b: 250,
            }
        } else {
            Color {
                a: if is_sel { 220 } else { 150 },
                r: 145,
                g: 150,
                b: 162,
            }
        };
        if is_active && is_sel {
            children.push(
                Ellipse::new()
                    .width(26.0)
                    .height(26.0)
                    .fill(Color {
                        a: 64,
                        r: color.r,
                        g: color.g,
                        b: color.b,
                    })
                    .canvas_left(cx - 13.0)
                    .canvas_top(node_y - 13.0)
                    .into(),
            );
        }
        let d = if is_sel { 16.0 } else { 12.0 };
        let r = d * 0.5;
        children.push(
            Ellipse::new()
                .width(d)
                .height(d)
                .fill(node_fill)
                .stroke(node_stroke)
                .stroke_thickness(if is_sel { 2.2 } else { 1.7 })
                .canvas_left(cx - r)
                .canvas_top(node_y - r)
                .into(),
        );
    };
    for (i, node) in nodes.iter().enumerate() {
        if i != selected_band {
            draw_node(&mut children, i, node);
        }
    }
    if let Some(node) = nodes.get(selected_band) {
        draw_node(&mut children, selected_band, node);
    }

    Border::new()
        .background(Color {
            a: 1,
            r: 0,
            g: 0,
            b: 0,
        })
        .width(w)
        .height(h)
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .on_pointer_pressed(
            ctx.callback(move |ev: PointerEventInfo| Msg::EqGraphPointerDown {
                id,
                x: ev.x,
                y: ev.y,
                wx: ev.window_x,
                wy: ev.window_y,
                right_click: ev.is_right_button_pressed,
                graph_w: w,
            }),
        )
        .on_pointer_moved(
            ctx.callback(move |ev: PointerEventInfo| Msg::EqGraphPointerMove {
                id,
                x: ev.x,
                y: ev.y,
                pressed: ev.is_left_button_pressed,
                graph_w: w,
            }),
        )
        .on_pointer_released(ctx.callback(|_: PointerEventInfo| Msg::EqGraphPointerUp))
        .content(Canvas::new().width(w).height(h).children(children))
        .into()
}

/// Live microphone waveform drawn from real `MicDspChain` peak ring samples.
fn draw_mic_waveform(samples: &[f32], peak_db: f32, enabled: bool, accent: Color) -> View {
    let w = 620.0_f64;
    let h = 76.0_f64;
    let mid_y = h * 0.5;
    let bars = samples.len().clamp(1, 64);
    let active_color = if peak_db > -55.0 {
        accent
    } else if enabled {
        Color {
            a: 150,
            r: accent.r,
            g: accent.g,
            b: accent.b,
        }
    } else {
        Color {
            a: 110,
            r: 140,
            g: 146,
            b: 160,
        }
    };
    let mut children: Vec<View> = Vec::with_capacity(bars);
    let step = w / bars as f64;
    let start = samples.len().saturating_sub(bars);
    for (i, &sample) in samples[start..].iter().enumerate() {
        let norm = f64::from(sample.abs()).clamp(0.0, 1.0);
        // Gentle visual compression so speech shows clearly without clipping quiet levels.
        let shaped = norm.sqrt();
        let bar_h = (shaped * h * 0.90).max(4.0);
        children.push(
            Rectangle::new()
                .width((step * 0.56).max(3.0))
                .height(bar_h)
                .radius_x(2.0)
                .radius_y(2.0)
                .fill(active_color)
                .canvas_left((i as f64).mul_add(step, step * 0.22))
                .canvas_top(bar_h.mul_add(-0.5, mid_y))
                .into(),
        );
    }
    Canvas::new()
        .width(w)
        .height(h)
        .horizontal_alignment(HorizontalAlignment::Center)
        .children(children)
        .into()
}

/// Radial 7-node Spatial Audio speaker ring drawn with `WinUI` 3 `Ellipse` shapes.
fn draw_spatial_ring(enabled: bool, distance: f64, accent: Color) -> View {
    let size = 148.0_f64;
    let cx = size * 0.5;
    let cy = size * 0.5;
    let ring_r = (size * 0.42) * (distance / 100.0).clamp(0.4, 1.0);
    let color = if enabled {
        accent
    } else {
        Color {
            a: 110,
            r: 140,
            g: 140,
            b: 150,
        }
    };

    let mut children: Vec<View> = vec![
        Ellipse::new()
            .width(ring_r * 2.0)
            .height(ring_r * 2.0)
            .stroke(color)
            .stroke_thickness(1.5)
            .canvas_left(cx - ring_r)
            .canvas_top(cy - ring_r)
            .into(),
        Ellipse::new()
            .width(12.0)
            .height(12.0)
            .fill(color)
            .canvas_left(cx - 6.0)
            .canvas_top(cy - 6.0)
            .into(),
    ];

    for i in 0..7 {
        #[allow(clippy::cast_precision_loss)]
        let angle = (f64::from(i) / 7.0).mul_add(TAU, -FRAC_PI_2);
        let px = ring_r.mul_add(angle.cos(), cx);
        let py = ring_r.mul_add(angle.sin(), cy);
        children.push(
            Ellipse::new()
                .width(8.0)
                .height(8.0)
                .fill(color)
                .canvas_left(px - 4.0)
                .canvas_top(py - 4.0)
                .into(),
        );
    }

    Canvas::new()
        .width(size)
        .height(size)
        .children(children)
        .into()
}

const fn virtual_endpoint_name(id: ChannelId) -> Option<&'static str> {
    match id {
        ChannelId::Game => Some("RustMix - Game"),
        ChannelId::Chat => Some("RustMix - Chat"),
        ChannelId::Media => Some("RustMix - Media"),
        ChannelId::Aux => Some("RustMix - Aux"),
        ChannelId::Master | ChannelId::Mic => None,
    }
}

const fn to_virtual_channel(id: ChannelId) -> Option<RustMixChannel> {
    match id {
        ChannelId::Master => None,
        ChannelId::Game => Some(RustMixChannel::Game),
        ChannelId::Chat => Some(RustMixChannel::Chat),
        ChannelId::Media => Some(RustMixChannel::Media),
        ChannelId::Aux => Some(RustMixChannel::Aux),
        ChannelId::Mic => Some(RustMixChannel::Mic),
    }
}

const fn channel_dsp_index(id: ChannelId) -> Option<usize> {
    match id {
        ChannelId::Game => Some(0),
        ChannelId::Chat => Some(1),
        ChannelId::Media => Some(2),
        ChannelId::Aux => Some(3),
        ChannelId::Master | ChannelId::Mic => None,
    }
}

fn select_preferred_physical_mic_index(devices: &[AudioDevice]) -> Option<usize> {
    let is_virtual = |name: &str| is_virtual_device(name);
    devices
        .iter()
        .position(|d| d.is_default && !is_virtual(&d.name))
        .or_else(|| {
            devices.iter().position(|d| {
                !is_virtual(&d.name) && !d.name.contains("Camo") && !d.name.contains("Iriun")
            })
        })
        .or_else(|| devices.iter().position(|d| !is_virtual(&d.name)))
        .or_else(|| devices.iter().position(|d| d.is_default))
}

fn select_preferred_physical_index(devices: &[AudioDevice]) -> Option<usize> {
    let is_virtual = |name: &str| name.to_ascii_lowercase().starts_with("rustmix - ");
    let is_mic_jack = |name: &str| {
        let l = name.to_ascii_lowercase();
        l.contains("microphone") || l.contains("kapsule")
    };
    devices
        .iter()
        .position(|d| d.is_default && !is_virtual(&d.name) && !is_mic_jack(&d.name))
        .or_else(|| {
            devices
                .iter()
                .position(|d| !is_virtual(&d.name) && !is_mic_jack(&d.name))
        })
        .or_else(|| devices.iter().position(|d| !is_virtual(&d.name)))
        .or_else(|| devices.iter().position(|d| d.is_default))
}

fn compact_device_name(name: &str) -> &str {
    let trimmed = name
        .strip_prefix("SteelSeries Sonar - ")
        .unwrap_or(name)
        .trim();
    if let Some((prefix, rest)) = trimmed.split_once(" (") {
        let p = prefix.trim();
        let inside = rest.strip_suffix(')').unwrap_or(rest).trim();
        if matches!(
            p.to_lowercase().as_str(),
            "speakers" | "headphones" | "headset" | "microphone"
        ) && !inside.is_empty()
        {
            return inside;
        }
        if !p.is_empty() {
            return p;
        }
    }
    trimmed
}

fn classify_session(session: &AudioSession) -> ChannelId {
    if let Some(ch) = session.channel {
        return ch;
    }
    let hay = format!("{} {}", session.display_name, session.app_path).to_lowercase();
    if [
        "discord",
        "teams",
        "zoom",
        "slack",
        "skype",
        "voicemeet",
        "mumble",
    ]
    .iter()
    .any(|k| hay.contains(k))
    {
        ChannelId::Chat
    } else if [
        "spotify", "chrome", "firefox", "edge", "brave", "opera", "vlc", "mpv", "youtube", "music",
    ]
    .iter()
    .any(|k| hay.contains(k))
    {
        ChannelId::Media
    } else {
        ChannelId::Game
    }
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "RustMix";

fn set_autostart_registry(enabled: bool, start_in_background: bool) {
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let result = if enabled {
            let Ok(exe) = std::env::current_exe() else {
                log_line("Autostart: failed to resolve current executable path");
                return;
            };
            let cmd = if start_in_background {
                format!("\"{}\" --background", exe.display())
            } else {
                format!("\"{}\"", exe.display())
            };
            Command::new("reg.exe")
                .args([
                    "add",
                    RUN_KEY,
                    "/v",
                    RUN_VALUE_NAME,
                    "/t",
                    "REG_SZ",
                    "/d",
                    &cmd,
                    "/f",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
        } else {
            Command::new("reg.exe")
                .args(["delete", RUN_KEY, "/v", RUN_VALUE_NAME, "/f"])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
        };
        match result {
            Ok(status) => log_line(&format!(
                "Autostart registry updated: enabled={enabled} background={start_in_background} status={status}"
            )),
            Err(err) => log_line(&format!("Autostart registry update failed: {err}")),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (enabled, start_in_background);
    }
}

struct AudioRuntime {
    audio: Option<WasapiThread>,
    virtual_host: Option<VirtualAudioHost>,
    dsp: Option<DspHookControls>,
    virtual_status: String,
    status: String,
}

struct StartupProgress {
    in_progress: bool,
    stage: String,
    started_at: Instant,
    ready_runtime: Option<AudioRuntime>,
}

type SharedStartup = std::sync::Arc<std::sync::Mutex<StartupProgress>>;

struct SharedAudio {
    runtime: Option<AudioRuntime>,
    startup: SharedStartup,
    channels: Vec<Channel>,
    states: Vec<ChannelState>,
    config: WinUiConfig,
    pending_flyout_changes: Vec<(ChannelId, Option<f32>, Option<bool>)>,
}

#[derive(Clone)]
struct SharedWindowInput {
    shared: Rc<RefCell<SharedAudio>>,
    app_sender: LocalSender<AppMsg>,
    flyout_anchor: Option<ScreenPoint>,
    rev: u64,
}

impl PartialEq for SharedWindowInput {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.shared, &other.shared)
            && self.flyout_anchor == other.flyout_anchor
            && self.rev == other.rev
    }
}

#[derive(Clone, Debug)]
enum AppMsg {
    TrayActivate(ScreenPoint),
    TrayMenu(Key),
    SyncFromWindow,
    FlushConfig,
    FlyoutVolume { id: ChannelId, value: f64 },
    FlyoutToggleMute(ChannelId),
    OpenMain,
    Quit,
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod flyout_win32 {
    use std::sync::atomic::{AtomicBool, Ordering};
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    const WS_EX_APPWINDOW: isize = 0x0004_0000;
    const VK_ESCAPE: i32 = 0x1B;
    static ESCAPE_PENDING: AtomicBool = AtomicBool::new(false);
    const SW_HIDE: i32 = 0;
    const SW_SHOWNOACTIVATE: i32 = 4;
    const SW_SHOW: i32 = 5;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> isize;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn GetAsyncKeyState(vkey: i32) -> i16;
        fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, new_long: isize) -> isize;
        fn ShowWindow(hwnd: isize, cmd_show: i32) -> i32;
        fn SetWindowPos(
            hwnd: isize,
            insert_after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
        fn EnumWindows(
            callback: unsafe extern "system" fn(hwnd: isize, lparam: isize) -> i32,
            lparam: isize,
        ) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
        fn GetWindowTextW(hwnd: isize, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
    }

    struct SearchCtx {
        target_pid: u32,
        found_hwnd: isize,
    }

    unsafe extern "system" fn enum_flyout_cb(hwnd: isize, lparam: isize) -> i32 {
        let ctx = unsafe { &mut *(lparam as *mut SearchCtx) };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &raw mut pid);
        }
        if pid != ctx.target_pid {
            return 1;
        }
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut buf = [0u16; 64];
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 64) };
        if len <= 0 {
            return 1;
        }
        let title = String::from_utf16_lossy(&buf[..len as usize]);
        // Only match the tray flyout window — never touch the main "RustMix" window.
        if title == "WinUI Desktop" || title == "RustMix Quick Mixer" {
            ctx.found_hwnd = hwnd;
            return 0;
        }
        1
    }

    /// Find the tray flyout HWND belonging to the current process.
    pub fn find_flyout_hwnd() -> isize {
        let mut ctx = SearchCtx {
            target_pid: std::process::id(),
            found_hwnd: 0,
        };
        unsafe {
            EnumWindows(enum_flyout_cb, (&raw mut ctx) as isize);
        }
        ctx.found_hwnd
    }

    pub fn foreground_hwnd() -> isize {
        unsafe { GetForegroundWindow() }
    }

    pub fn focus_window(hwnd: isize) {
        if hwnd != 0 {
            unsafe {
                SetForegroundWindow(hwnd);
            }
        }
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            attr: u32,
            value: *const core::ffi::c_void,
            size: u32,
        ) -> i32;
    }

    struct MainSearchCtx {
        target_pid: u32,
        found_hwnd: isize,
    }

    unsafe extern "system" fn enum_main_cb(hwnd: isize, lparam: isize) -> i32 {
        let ctx = unsafe { &mut *(lparam as *mut MainSearchCtx) };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &raw mut pid);
        }
        if pid != ctx.target_pid || unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut buf = [0u16; 64];
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 64) };
        let is_named = len > 0 && String::from_utf16_lossy(&buf[..len as usize]) == "RustMix";
        #[repr(C)]
        struct WinRc {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetWindowRect(hwnd: isize, rect: *mut WinRc) -> i32;
        }
        let mut rc = WinRc {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let is_main_size = unsafe { GetWindowRect(hwnd, &raw mut rc) } != 0
            && (rc.right - rc.left) >= 400
            && (rc.bottom - rc.top) >= 300;
        if is_named || is_main_size {
            ctx.found_hwnd = hwnd;
            return 0;
        }
        1
    }

    /// Set DWMWA_BORDER_COLOR on the main "RustMix" window so dark mode and
    /// Alt-Tab thumbnails never show a crisp white hairline on the left edge.
    pub fn apply_main_window_icon(ico_path: &str) {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn LoadImageW(
                hinst: isize,
                name: *const u16,
                img_type: u32,
                cx: i32,
                cy: i32,
                fu_load: u32,
            ) -> isize;
            fn SendMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        }
        const IMAGE_ICON: u32 = 1;
        const LR_LOADFROMFILE: u32 = 0x0010;
        const WM_SETICON: u32 = 0x0080;
        const ICON_SMALL: usize = 0;
        const ICON_BIG: usize = 1;

        let mut search = MainSearchCtx {
            target_pid: std::process::id(),
            found_hwnd: 0,
        };
        unsafe {
            EnumWindows(enum_main_cb, (&raw mut search) as isize);
        }
        if search.found_hwnd == 0 {
            return;
        }
        thread_local! {
            static LAST_APPLIED: std::cell::RefCell<(isize, String)> =
                const { std::cell::RefCell::new((0, String::new())) };
        }
        let same = LAST_APPLIED.with(|cell| {
            let b = cell.borrow();
            b.0 == search.found_hwnd && b.1 == ico_path
        });
        if same {
            return;
        }
        let wide: Vec<u16> = ico_path.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let hicon_big = LoadImageW(0, wide.as_ptr(), IMAGE_ICON, 32, 32, LR_LOADFROMFILE);
            let hicon_small = LoadImageW(0, wide.as_ptr(), IMAGE_ICON, 16, 16, LR_LOADFROMFILE);
            if hicon_big != 0 {
                SendMessageW(search.found_hwnd, WM_SETICON, ICON_BIG, hicon_big);
            }
            if hicon_small != 0 {
                SendMessageW(search.found_hwnd, WM_SETICON, ICON_SMALL, hicon_small);
            }
        }
        LAST_APPLIED.with(|cell| {
            *cell.borrow_mut() = (search.found_hwnd, ico_path.to_owned());
        });
    }

    pub fn apply_main_dwm_border(dark: bool) {
        const DWMWA_BORDER_COLOR: u32 = 34;
        const DWMWA_COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
        // #1C1E26 in Win32 COLORREF (0x00BBGGRR)
        const DARK_BORDER: u32 = 0x0026_1E1C;

        let mut search = MainSearchCtx {
            target_pid: std::process::id(),
            found_hwnd: 0,
        };
        unsafe {
            EnumWindows(enum_main_cb, (&raw mut search) as isize);
        }
        if search.found_hwnd == 0 {
            return;
        }
        let color = if dark {
            DARK_BORDER
        } else {
            DWMWA_COLOR_DEFAULT
        };
        unsafe {
            let _ = DwmSetWindowAttribute(
                search.found_hwnd,
                DWMWA_BORDER_COLOR,
                (&raw const color).cast(),
                4,
            );
        }
    }

    pub fn main_client_size_dip() -> Option<(f64, f64)> {
        #[repr(C)]
        struct Rect {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
            fn GetDpiForWindow(hwnd: isize) -> u32;
        }
        let mut search = MainSearchCtx {
            target_pid: std::process::id(),
            found_hwnd: 0,
        };
        unsafe {
            EnumWindows(enum_main_cb, (&raw mut search) as isize);
        }
        if search.found_hwnd == 0 {
            return None;
        }
        let mut rc = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            if GetClientRect(search.found_hwnd, &raw mut rc) == 0 {
                return None;
            }
            let dpi = GetDpiForWindow(search.found_hwnd).max(96);
            let scale = f64::from(dpi) / 96.0;
            Some((
                f64::from(rc.right - rc.left) / scale,
                f64::from(rc.bottom - rc.top) / scale,
            ))
        }
    }

    pub fn cursor_client_dip() -> Option<(f64, f64, f64, f64)> {
        #[repr(C)]
        struct Point {
            x: i32,
            y: i32,
        }
        #[repr(C)]
        struct Rect {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetCursorPos(pt: *mut Point) -> i32;
            fn ScreenToClient(hwnd: isize, pt: *mut Point) -> i32;
            fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
            fn GetDpiForWindow(hwnd: isize) -> u32;
        }
        let mut search = MainSearchCtx {
            target_pid: std::process::id(),
            found_hwnd: 0,
        };
        unsafe {
            EnumWindows(enum_main_cb, (&raw mut search) as isize);
        }
        if search.found_hwnd == 0 {
            return None;
        }
        let mut pt = Point { x: 0, y: 0 };
        let mut rc = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            if GetCursorPos(&raw mut pt) == 0 || ScreenToClient(search.found_hwnd, &raw mut pt) == 0
            {
                return None;
            }
            if GetClientRect(search.found_hwnd, &raw mut rc) == 0 {
                return None;
            }
            let dpi = GetDpiForWindow(search.found_hwnd).max(96);
            let scale = f64::from(dpi) / 96.0;
            Some((
                f64::from(pt.x) / scale,
                f64::from(pt.y) / scale,
                f64::from(rc.right - rc.left) / scale,
                f64::from(rc.bottom - rc.top) / scale,
            ))
        }
    }

    pub fn apply_main_min_size(min_w_dip: i32, min_h_dip: i32) {
        use std::collections::HashMap;
        use std::sync::atomic::{AtomicI32, Ordering};
        use std::sync::{LazyLock, Mutex};
        const GWLP_WNDPROC: i32 = -4;
        const WM_GETMINMAXINFO: u32 = 0x0024;

        static ORIG_WNDPROCS: LazyLock<Mutex<HashMap<isize, isize>>> =
            LazyLock::new(|| Mutex::new(HashMap::new()));
        static MIN_W_DIP: AtomicI32 = AtomicI32::new(1120);
        static MIN_H_DIP: AtomicI32 = AtomicI32::new(680);

        #[repr(C)]
        struct Point {
            x: i32,
            y: i32,
        }
        #[repr(C)]
        struct MinMaxInfo {
            pt_reserved: Point,
            pt_max_size: Point,
            pt_max_position: Point,
            pt_min_track_size: Point,
            pt_max_track_size: Point,
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
            fn CallWindowProcW(
                lp_prev_wnd_func: isize,
                hwnd: isize,
                msg: u32,
                w_param: usize,
                l_param: isize,
            ) -> isize;
            fn EnumChildWindows(
                hwnd_parent: isize,
                lp_enum_func: unsafe extern "system" fn(isize, isize) -> i32,
                l_param: isize,
            ) -> i32;
            fn GetDpiForWindow(hwnd: isize) -> u32;
            fn LoadCursorW(h_instance: isize, lp_cursor_name: usize) -> isize;
            fn GetCursor() -> isize;
            fn SetCursor(h_cursor: isize) -> isize;
        }

        unsafe extern "system" fn cursor_guard_wndproc(
            hwnd: isize,
            msg: u32,
            w_param: usize,
            l_param: isize,
        ) -> isize {
            const WM_SETCURSOR: u32 = 0x0020;
            const WM_KEYDOWN: u32 = 0x0100;
            const HTCLIENT: isize = 1;
            const IDC_ARROW: usize = 32512;
            const IDC_SIZENWSE: usize = 32642;
            const IDC_SIZENESW: usize = 32643;
            const IDC_SIZEWE: usize = 32644;
            const IDC_SIZENS: usize = 32645;
            const IDC_IBEAM: usize = 32513;

            if msg == WM_KEYDOWN && w_param == VK_ESCAPE as usize {
                ESCAPE_PENDING.store(true, Ordering::Release);
            }

            let orig = ORIG_WNDPROCS
                .lock()
                .ok()
                .and_then(|m| m.get(&hwnd).copied())
                .unwrap_or(0);
            let res = if orig != 0 {
                unsafe { CallWindowProcW(orig, hwnd, msg, w_param, l_param) }
            } else {
                0
            };
            if msg == WM_SETCURSOR && (l_param & 0xFFFF) == HTCLIENT {
                let cur = unsafe { GetCursor() };
                let s_ns = unsafe { LoadCursorW(0, IDC_SIZENS) };
                let s_we = unsafe { LoadCursorW(0, IDC_SIZEWE) };
                let s_nwse = unsafe { LoadCursorW(0, IDC_SIZENWSE) };
                let s_nesw = unsafe { LoadCursorW(0, IDC_SIZENESW) };
                let s_ib = unsafe { LoadCursorW(0, IDC_IBEAM) };
                if cur == s_ns || cur == s_we || cur == s_nwse || cur == s_nesw || cur == s_ib {
                    unsafe {
                        SetCursor(LoadCursorW(0, IDC_ARROW));
                    }
                    return 1;
                }
            }
            if msg == WM_GETMINMAXINFO && l_param != 0 {
                let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                let scale = f64::from(dpi) / 96.0;
                #[allow(clippy::cast_possible_truncation)]
                let min_w = (f64::from(MIN_W_DIP.load(Ordering::Relaxed)) * scale).round() as i32;
                #[allow(clippy::cast_possible_truncation)]
                let min_h = (f64::from(MIN_H_DIP.load(Ordering::Relaxed)) * scale).round() as i32;
                let info = unsafe { &mut *(l_param as *mut MinMaxInfo) };
                info.pt_min_track_size.x = info.pt_min_track_size.x.max(min_w);
                info.pt_min_track_size.y = info.pt_min_track_size.y.max(min_h);
            }
            res
        }

        fn subclass_hwnd(hwnd: isize) {
            if hwnd == 0 {
                return;
            }
            let already = ORIG_WNDPROCS
                .lock()
                .ok()
                .is_some_and(|m| m.contains_key(&hwnd));
            if already {
                return;
            }
            let proc_ptr = cursor_guard_wndproc as *const () as isize;
            let orig = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc_ptr) };
            if orig != 0 && orig != proc_ptr {
                if let Ok(mut map) = ORIG_WNDPROCS.lock() {
                    map.insert(hwnd, orig);
                }
            }
        }

        unsafe extern "system" fn enum_child_cb(child: isize, _lp: isize) -> i32 {
            subclass_hwnd(child);
            1
        }

        MIN_W_DIP.store(min_w_dip, Ordering::Relaxed);
        MIN_H_DIP.store(min_h_dip, Ordering::Relaxed);

        let mut search = MainSearchCtx {
            target_pid: std::process::id(),
            found_hwnd: 0,
        };
        unsafe {
            EnumWindows(enum_main_cb, (&raw mut search) as isize);
        }
        if search.found_hwnd == 0 {
            return;
        }
        // Subclass both the main frame HWND and ALL child HWNDs
        // (DesktopChildSiteBridge, InputNonClientPointerSource, InputSiteWindowClass, etc.)
        // so WM_SETCURSOR resize glitches are eliminated at the root cause.
        subclass_hwnd(search.found_hwnd);
        unsafe {
            EnumChildWindows(search.found_hwnd, enum_child_cb, 0);
        }
    }

    pub fn take_escape_pressed() -> bool {
        ESCAPE_PENDING.swap(false, Ordering::AcqRel)
    }

    pub fn escape_pressed() -> bool {
        unsafe { (GetAsyncKeyState(VK_ESCAPE) as u16 & 0x8000) != 0 }
    }

    pub fn enter_pressed() -> bool {
        const VK_RETURN: i32 = 0x0D;
        unsafe { (GetAsyncKeyState(VK_RETURN) as u16 & 0x8000) != 0 }
    }

    /// Convert the flyout into a true tool window and cycle SW_HIDE -> SW_SHOW
    /// so Windows 11 removes its taskbar hover preview and Alt+Tab entry immediately.
    pub fn hide_from_taskbar(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
            if next != ex {
                ShowWindow(hwnd, SW_HIDE);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
                SetWindowPos(
                    hwnd,
                    0,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                ShowWindow(hwnd, SW_SHOW);
            }
        }
    }
}

struct TrayFlyout {
    opened_at: Instant,
    hwnd: isize,
    styled: bool,
}

#[derive(Clone, Debug)]
enum FlyoutMsg {
    CheckDismiss,
}

impl Component for TrayFlyout {
    type Input = SharedWindowInput;
    type Message = FlyoutMsg;

    fn create(_input: &SharedWindowInput, ctx: &ComponentContext<Self>) -> Self {
        ctx.spawn_background(|_token| {
            std::thread::sleep(Duration::from_millis(40));
            FlyoutMsg::CheckDismiss
        });
        Self {
            opened_at: Instant::now(),
            hwnd: 0,
            styled: false,
        }
    }

    fn update(&mut self, msg: FlyoutMsg, ctx: &ComponentContext<Self>) {
        match msg {
            FlyoutMsg::CheckDismiss => {
                #[cfg(target_os = "windows")]
                {
                    if flyout_win32::escape_pressed() {
                        let _ = ctx.close_window();
                        return;
                    }
                    if !self.styled {
                        let found = flyout_win32::find_flyout_hwnd();
                        if found != 0 {
                            self.hwnd = found;
                            self.styled = true;
                            flyout_win32::hide_from_taskbar(found);
                            flyout_win32::focus_window(found);
                            self.opened_at = Instant::now();
                        }
                    } else {
                        let fg = flyout_win32::foreground_hwnd();
                        if self.opened_at.elapsed() >= Duration::from_millis(220)
                            && self.hwnd != 0
                            && fg != 0
                            && fg != self.hwnd
                        {
                            let _ = ctx.close_window();
                            return;
                        }
                    }
                }
                let next_ms = if self.styled { 80 } else { 30 };
                ctx.spawn_background(move |_token| {
                    std::thread::sleep(Duration::from_millis(next_ms));
                    FlyoutMsg::CheckDismiss
                });
            }
        }
    }

    fn view(&self, input: &SharedWindowInput, ctx: &mut ViewContext<Self>) -> View {
        let (channels, states, config) = {
            let shared = input.shared.borrow();
            (
                shared.channels.clone(),
                shared.states.clone(),
                shared.config.clone(),
            )
        };
        let [ar, ag, ab] = config.accent_rgb;
        let accent = Color {
            a: 255,
            r: ar,
            g: ag,
            b: ab,
        };
        let is_dark = config.effective_theme() != ThemeMode::Light;
        let panel_bg = if is_dark {
            Color {
                a: 180,
                r: 26,
                g: 28,
                b: 36,
            }
        } else {
            Color {
                a: 205,
                r: 248,
                g: 248,
                b: 252,
            }
        };
        let _panel_border = if is_dark {
            Color {
                a: 58,
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Color {
                a: 120,
                r: 180,
                g: 184,
                b: 196,
            }
        };
        let label_fg = if is_dark {
            Color {
                a: 255,
                r: 156,
                g: 163,
                b: 175,
            }
        } else {
            Color {
                a: 255,
                r: 82,
                g: 88,
                b: 100,
            }
        };
        let value_fg = if is_dark {
            Color {
                a: 255,
                r: 242,
                g: 244,
                b: 248,
            }
        } else {
            Color {
                a: 255,
                r: 24,
                g: 26,
                b: 32,
            }
        };
        let divider_bg = if is_dark {
            Color {
                a: 120,
                r: 72,
                g: 76,
                b: 90,
            }
        } else {
            Color {
                a: 110,
                r: 190,
                g: 194,
                b: 205,
            }
        };
        let muted_fg = Color {
            a: 255,
            r: 236,
            g: 83,
            b: 86,
        };

        let rows: Vec<View> =
            channels
                .iter()
                .map(|ch| {
                    let id = ch.id;
                    let state = states.iter().find(|s| s.id == id);
                    let vol_pct = config
                        .channel_volumes
                        .get(&id)
                        .copied()
                        .or_else(|| state.map(ChannelState::volume))
                        .map_or(100.0, |v| f64::from(v.clamp(0.0, 1.5)) * 100.0);
                    let muted = state.is_some_and(|s| s.muted);
                    let app_tx_vol = input.app_sender.clone();
                    let app_tx_mute = input.app_sender.clone();
                    let pct_text = if muted {
                        "Mute".to_string()
                    } else {
                        format!("{vol_pct:.0}%")
                    };
                    Grid::new()
                        .columns([
                            GridLength::Pixel(54.0),
                            GridLength::Star(1.0),
                            GridLength::Pixel(38.0),
                            GridLength::Pixel(32.0),
                        ])
                        .column_spacing(8.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((
                            TextBlock::new()
                                .text(ch.label.clone())
                                .font_size(12.5)
                                .foreground(label_fg)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(0),
                            {
                                let track_w: f64 = 160.0;
                                let frac = (vol_pct / 150.0).clamp(0.0, 1.0);
                                let left_w = (frac * track_w).clamp(0.0, track_w);
                                let right_w = (track_w - left_w).max(0.0);
                                let thumb_x = (left_w - 6.0).clamp(0.0, (track_w - 12.0).max(0.0));
                                let fill_col = if muted {
                                    Color {
                                        a: 72,
                                        r: 255,
                                        g: 255,
                                        b: 255,
                                    }
                                } else {
                                    accent
                                };
                                let track_col = if is_dark {
                                    Color {
                                        a: 52,
                                        r: 255,
                                        g: 255,
                                        b: 255,
                                    }
                                } else {
                                    Color {
                                        a: 42,
                                        r: 0,
                                        g: 0,
                                        b: 0,
                                    }
                                };
                                let app_tx_click = app_tx_vol.clone();
                                Border::new()
                                    .width(track_w)
                                    .height(20.0)
                                    .background(Color {
                                        a: 1,
                                        r: 0,
                                        g: 0,
                                        b: 0,
                                    })
                                    .opacity(if muted { 0.5 } else { 1.0 })
                                    .pointer_cursor(InputSystemCursorShape::Arrow)
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .on_pointer_pressed(app_tx_click.callback(
                                        move |ev: PointerEventInfo| {
                                            let v = ((ev.x / track_w).clamp(0.0, 1.0)) * 150.0;
                                            AppMsg::FlyoutVolume { id, value: v }
                                        },
                                    ))
                                    .content(
                                        Canvas::new()
                                            .width(track_w)
                                            .height(20.0)
                                            .is_hit_test_visible(false)
                                            .children((
                                                Rectangle::new()
                                                    .width(left_w)
                                                    .height(4.0)
                                                    .radius_x(2.0)
                                                    .radius_y(2.0)
                                                    .fill(fill_col)
                                                    .canvas_left(0.0)
                                                    .canvas_top(8.0),
                                                Rectangle::new()
                                                    .width(right_w)
                                                    .height(4.0)
                                                    .radius_x(2.0)
                                                    .radius_y(2.0)
                                                    .fill(track_col)
                                                    .canvas_left(left_w)
                                                    .canvas_top(8.0),
                                                Border::new()
                                                    .width(12.0)
                                                    .height(12.0)
                                                    .corner_radius(6.0)
                                                    .background(if muted {
                                                        Color {
                                                            a: 180,
                                                            r: 150,
                                                            g: 154,
                                                            b: 162,
                                                        }
                                                    } else {
                                                        accent
                                                    })
                                                    .border_brush(Color {
                                                        a: 255,
                                                        r: 240,
                                                        g: 242,
                                                        b: 246,
                                                    })
                                                    .border_thickness(1.5)
                                                    .canvas_left(thumb_x)
                                                    .canvas_top(4.0),
                                            )),
                                    )
                                    .grid_column(1)
                            },
                            TextBlock::new()
                                .text(pct_text)
                                .font_size(11.5)
                                .foreground(if muted { muted_fg } else { value_fg })
                                .horizontal_alignment(HorizontalAlignment::Right)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(2),
                            Border::new()
                                .background(if muted {
                                    Color {
                                        a: 42,
                                        r: 236,
                                        g: 83,
                                        b: 86,
                                    }
                                } else {
                                    Color {
                                        a: 0,
                                        r: 0,
                                        g: 0,
                                        b: 0,
                                    }
                                })
                                .corner_radius(6.0)
                                .padding(4.0)
                                .pointer_cursor(InputSystemCursorShape::Hand)
                                .horizontal_alignment(HorizontalAlignment::Center)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_pointer_pressed(app_tx_mute.callback(
                                    move |_: PointerEventInfo| AppMsg::FlyoutToggleMute(id),
                                ))
                                .content(
                                    FontIcon::new()
                                        .glyph(if muted { "\u{E74F}" } else { "\u{E767}" })
                                        .font_size(14.0)
                                        .foreground(if muted { muted_fg } else { label_fg }),
                                )
                                .grid_column(3),
                        ))
                        .into()
                })
                .collect();

        let header = Grid::new()
            .columns([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
            .column_spacing(8.0)
            .children((
                Border::new()
                    .content(draw_logo_mark(accent, 20.0))
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_column(0),
                TextBlock::new()
                    .text("RustMix")
                    .font_size(14.0)
                    .foreground(value_fg)
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_column(1),
                Border::new()
                    .background(Color {
                        a: 28,
                        r: 255,
                        g: 255,
                        b: 255,
                    })
                    .corner_radius(6.0)
                    .padding(6.0)
                    .pointer_cursor(InputSystemCursorShape::Hand)
                    .vertical_alignment(VerticalAlignment::Center)
                    .on_pointer_pressed(
                        input
                            .app_sender
                            .callback(|_: PointerEventInfo| AppMsg::OpenMain),
                    )
                    .content(
                        TextBlock::new()
                            .text("Open")
                            .font_size(11.5)
                            .foreground(value_fg),
                    )
                    .grid_column(2),
            ));

        let _ = (panel_bg, divider_bg);
        let footer = StackPanel::new().spacing(2.0).children((
            TextBlock::new()
                .text("Click: quick panel · Double-click: open window")
                .font_size(11.0)
                .foreground(label_fg),
            TextBlock::new()
                .text("Right-click tray: Open / Quit")
                .font_size(11.0)
                .foreground(label_fg),
        ));
        let body = Border::new()
            .padding(14.0)
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .content(StackPanel::new().spacing(8.0).children((
                header,
                StackPanel::new().spacing(4.0).children(rows),
                footer,
            )));

        let theme = match config.effective_theme() {
            ThemeMode::System => WindowTheme::System,
            ThemeMode::Light => WindowTheme::Light,
            ThemeMode::Dark => WindowTheme::Dark,
        };
        let mut visuals = WindowVisuals::new()
            .backdrop(SystemBackdrop::Acrylic)
            .theme(theme)
            .client_size(324.0, 348.0)
            .always_on_top(true)
            .minimizable(false)
            .maximizable(false);
        if let Some(pt) = input.flyout_anchor {
            visuals = visuals
                .initial_position(ScreenPoint::new((pt.x - 288).max(16), (pt.y - 372).max(16)));
        }
        if let Some(icon_path) = ensure_accent_ico(config.accent_rgb) {
            visuals = visuals.icon(icon_path);
        }
        ctx.window_visuals(visuals);
        // Collapsed TitleBar hides the native "WinUI Desktop" caption and X button
        // while keeping ExtendsContentIntoTitleBar enabled for a clean Acrylic flyout.
        Grid::new()
            .rows([GridLength::Auto, GridLength::Star(1.0)])
            .children((
                TitleBar::new()
                    .preferred_height(WindowTitleBarHeight::Collapsed)
                    .height(0.0)
                    .grid_row(0),
                body.grid_row(1),
            ))
            .into()
    }
}

struct RustMixApp {
    shared: Rc<RefCell<SharedAudio>>,
    app_sender: LocalSender<AppMsg>,
    flyout_anchor: Option<ScreenPoint>,
    rev: u64,
    last_tray_activate: Option<Instant>,
}

impl Application for RustMixApp {
    type Input = ();
    type Message = AppMsg;

    fn create(_input: &(), context: &ApplicationContext<Self>) -> Self {
        let t0 = Instant::now();
        let config = WinUiConfig::load();
        let config_ms = t0.elapsed().as_millis();
        let channels = Channel::defaults();
        let mut states: Vec<ChannelState> =
            channels.iter().map(|c| ChannelState::new(c.id)).collect();
        config.apply_states(&mut states);

        let startup: SharedStartup = std::sync::Arc::new(std::sync::Mutex::new(StartupProgress {
            in_progress: true,
            stage: "Starting audio engine...".to_string(),
            started_at: t0,
            ready_runtime: None,
        }));

        // Spawn WASAPI + device enumeration + parallel 5-device USB/IP attach
        // off the UI thread so the main window renders immediately (<500 ms).
        {
            let startup_bg = std::sync::Arc::clone(&startup);
            let config_bg = config.clone();
            let states_bg = states.clone();
            let _ = std::thread::Builder::new()
                .name("rustmix-startup".to_owned())
                .spawn(move || {
                    let t_wasapi = Instant::now();
                    let (audio, status_text) = match WasapiThread::spawn() {
                        Ok(thread) => (Some(thread), "WASAPI live".to_string()),
                        Err(err) => (None, format!("Audio unavailable: {err}")),
                    };
                    let wasapi_ms = t_wasapi.elapsed().as_millis();
                    log_line(&format!(
                        "[startup] wasapi_spawn={wasapi_ms} ms (ok={})",
                        audio.is_some()
                    ));

                    // Immediately apply persisted channel volumes/mutes to active WASAPI
                    // sessions before virtual devices attach or the UI adopts the runtime,
                    // preventing a brief 100% volume blast when reopening RustMix.
                    if let Some(ref thread) = audio
                        && let Ok(initial_sessions) = thread.list_sessions()
                    {
                        let master_vol = config_bg
                            .channel_volumes
                            .get(&ChannelId::Master)
                            .copied()
                            .unwrap_or(1.0)
                            .clamp(0.0, 1.0);
                        let master_muted = config_bg
                            .channel_mutes
                            .get(&ChannelId::Master)
                            .copied()
                            .unwrap_or(false);
                        let chat_mix = ChatMix::new(config_bg.chat_mix_balance);
                        let (mix_game, mix_chat) = chat_mix.gains();
                        let mut applied_count = 0usize;
                        for sess in &initial_sessions {
                            let app_key = clean_display_name(&sess.display_name)
                                .to_ascii_lowercase();
                            let ch_id = config_bg
                                .assignments
                                .get(&app_key)
                                .copied()
                                .unwrap_or_else(|| classify_session(sess));
                            let ch_vol = config_bg
                                .channel_volumes
                                .get(&ch_id)
                                .copied()
                                .unwrap_or(1.0)
                                .clamp(0.0, 1.0);
                            let ch_muted = config_bg
                                .channel_mutes
                                .get(&ch_id)
                                .copied()
                                .unwrap_or(false);
                            let mix = match ch_id {
                                ChannelId::Game => mix_game,
                                ChannelId::Chat => mix_chat,
                                _ => 1.0,
                            };
                            let eff_muted = master_muted || ch_muted;
                            let eff_vol = if eff_muted {
                                0.0
                            } else {
                                (master_vol * ch_vol * mix).clamp(0.0, 1.0)
                            };
                            let _ = thread.set_session_volume(&sess.id, eff_vol);
                            let _ = thread.set_session_mute(&sess.id, eff_muted);
                            applied_count += 1;
                        }
                        log_line(&format!(
                            "[startup] pre_applied_wasapi_volumes sessions={applied_count}"
                        ));
                    }

                    let (virtual_host, dsp, virtual_status) = if let Some(ref thread) = audio {
                        if let Ok(mut st) = startup_bg.lock() {
                            st.stage = "Enumerating audio devices...".to_string();
                        }
                        let t_enum = Instant::now();
                        let render = thread.list_devices().unwrap_or_default();
                        let capture = thread.list_capture_devices().unwrap_or_default();
                        let enum_ms = t_enum.elapsed().as_millis();
                        log_line(&format!(
                            "[startup] device_enum={enum_ms} ms (render={}, capture={})",
                            render.len(),
                            capture.len()
                        ));

                        if let Ok(mut st) = startup_bg.lock() {
                            st.stage = "Attaching virtual audio devices (5 parallel)...".to_string();
                        }
                        let pref_out = config_bg
                            .selected_devices
                            .get(&ChannelId::Master)
                            .or_else(|| config_bg.selected_devices.get(&ChannelId::Game))
                            .map(String::as_str);
                        let pref_mic = config_bg
                            .selected_devices
                            .get(&ChannelId::Mic)
                            .map(String::as_str);
                        let mut initial_controls = BridgeControlsState {
                            chatmix_balance: config_bg.chat_mix_balance.clamp(-1.0, 1.0),
                            ..BridgeControlsState::default()
                        };
                        for st in &states_bg {
                            match st.id {
                                ChannelId::Master => {
                                    initial_controls.master_gain = st.volume().clamp(0.0, 2.0);
                                    initial_controls.master_muted = st.muted;
                                }
                                ChannelId::Game => {
                                    initial_controls.channel_gains[0] = st.volume().clamp(0.0, 2.0);
                                    initial_controls.channel_mutes[0] = st.muted;
                                }
                                ChannelId::Chat => {
                                    initial_controls.channel_gains[1] = st.volume().clamp(0.0, 2.0);
                                    initial_controls.channel_mutes[1] = st.muted;
                                }
                                ChannelId::Media => {
                                    initial_controls.channel_gains[2] = st.volume().clamp(0.0, 2.0);
                                    initial_controls.channel_mutes[2] = st.muted;
                                }
                                ChannelId::Aux => {
                                    initial_controls.channel_gains[3] = st.volume().clamp(0.0, 2.0);
                                    initial_controls.channel_mutes[3] = st.muted;
                                }
                                ChannelId::Mic => {
                                    initial_controls.channel_gains[4] = st.volume().clamp(0.0, 2.0);
                                    initial_controls.channel_mutes[4] = st.muted;
                                }
                            }
                        }
                        let target_master_gain = initial_controls.master_gain;
                        let target_master_muted = initial_controls.master_muted;
                        // Start completely silent (0% + muted) until all virtual endpoints
                        // are attached and saved gains are ready (closes #16).
                        initial_controls.master_gain = 0.0;
                        initial_controls.master_muted = true;
                        log_line(&format!(
                            "[startup] starting_muted=true (target master={:.0}% muted={target_master_muted}) game={:.0}% chat={:.0}% media={:.0}% aux={:.0}% mic={:.0}%",
                            target_master_gain * 100.0,
                            initial_controls.channel_gains[0] * 100.0,
                            initial_controls.channel_gains[1] * 100.0,
                            initial_controls.channel_gains[2] * 100.0,
                            initial_controls.channel_gains[3] * 100.0,
                            initial_controls.channel_gains[4] * 100.0,
                        ));
                        let config_dsp = config_bg.clone();
                        let mic_muted_init = states_bg
                            .iter()
                            .find(|s| s.id == ChannelId::Mic)
                            .is_some_and(|s| s.muted);
                        let t_virt = Instant::now();
                        match start_virtual_host_deferred_with_controls(
                            &render,
                            &capture,
                            pref_out,
                            pref_mic,
                            initial_controls,
                            move |controls| {
                                for id in [
                                    ChannelId::Game,
                                    ChannelId::Chat,
                                    ChannelId::Media,
                                    ChannelId::Aux,
                                ] {
                                    apply_channel_dsp(controls, &config_dsp, id);
                                }
                                if let Ok(mut mcfg) = controls.mic_config.lock() {
                                    mcfg.muted = mic_muted_init;
                                    let nc_on = config_dsp.mic_page.ai_nc_enabled;
                                    #[allow(clippy::cast_possible_truncation)]
                                    let nc_strength =
                                        config_dsp.mic_page.ai_nc_strength.clamp(0.0, 1.0) as f32;
                                    mcfg.noise_cancellation.enabled = nc_on;
                                    mcfg.noise_cancellation.intensity = nc_strength;
                                    mcfg.background_reduction.enabled = nc_on;
                                    mcfg.background_reduction.amount = nc_strength;
                                    mcfg.impact_reduction.enabled = nc_on;
                                    mcfg.impact_reduction.amount = nc_strength;
                                    mcfg.noise_gate.enabled = config_dsp.mic_page.gate_enabled;
                                    mcfg.noise_gate.auto_threshold = false;
                                    #[allow(clippy::cast_possible_truncation)]
                                    {
                                        mcfg.noise_gate.threshold_db = config_dsp
                                            .mic_page
                                            .gate_threshold_db
                                            .clamp(-80.0, -20.0)
                                            as f32;
                                    }
                                    mcfg.noise_gate.range_db = -80.0;
                                    mcfg.noise_gate.hold_ms = 80.0;
                                    mcfg.noise_gate.release_ms = 90.0;
                                    mcfg.compressor.enabled =
                                        config_dsp.mic_page.compressor_enabled;
                                    #[allow(clippy::cast_possible_truncation)]
                                    let comp_lvl =
                                        config_dsp.mic_page.compressor_level.clamp(0.0, 1.0) as f32;
                                    mcfg.compressor.ratio = comp_lvl.mul_add(11.0, 1.0);
                                    mcfg.compressor.threshold_db = comp_lvl.mul_add(-32.0, -6.0);
                                    mcfg.compressor.makeup_gain_db = 0.0;
                                }
                            },
                        ) {
                            Ok((mut host, controls)) => {
                                let virt_ms = t_virt.elapsed().as_millis();
                                let startup_cb = std::sync::Arc::clone(&startup_bg);
                                let ctrl_cb = host.controls();
                                let t_attach_all = Instant::now();
                                host.attach_all_in_background(move |done, total, name| {
                                    let wall_ms = t_attach_all.elapsed().as_millis();
                                    log_line(&format!(
                                        "[startup] attach {done}/{total}: {name} [wall={wall_ms} ms]"
                                    ));
                                    if done >= total {
                                        ctrl_cb.set_master_gain(target_master_gain);
                                        ctrl_cb.set_master_mute(target_master_muted);
                                        log_line(&format!(
                                            "[startup] unmuted_after_attach master={:.0}% muted={target_master_muted} [wall={wall_ms} ms]",
                                            target_master_gain * 100.0
                                        ));
                                    }
                                    if let Ok(mut st) = startup_cb.lock() {
                                        if done >= total {
                                            st.stage = format!(
                                                "Virtual devices: {done}/{total} attached ({wall_ms} ms)"
                                            );
                                            st.in_progress = false;
                                        } else {
                                            st.stage = format!(
                                                "Attaching virtual devices ({done}/{total}): {name}"
                                            );
                                        }
                                    }
                                });
                                let msg = format!(
                                    "Virtual host ready ({virt_ms} ms); attaching 5/5 devices..."
                                );
                                log_line(&format!(
                                    "[startup] bridge_ready={virt_ms} ms (5 devices attaching in parallel)"
                                ));
                                // Headless cold-boot recovery: if the persisted physical output
                                // (e.g. Bluetooth Nothing Headphone (a)) wasn't ready at t=10ms,
                                // watch for it for up to 60s and rebind automatically even in
                                // `--background` tray-only mode.
                                let pref_out_watch = pref_out.map(str::to_owned);
                                let dsp_watch = controls.clone();
                                let watch_start = Instant::now();
                                let _ = std::thread::Builder::new()
                                    .name("rustmix-device-watch".to_owned())
                                    .spawn(move || {
                                        let Some(want_id) = pref_out_watch else {
                                            return;
                                        };
                                        let Ok(watcher) = WasapiThread::spawn() else {
                                            return;
                                        };
                                        while watch_start.elapsed() < Duration::from_secs(60) {
                                            let cur_id = dsp_watch
                                                .target_output
                                                .lock()
                                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                                .as_ref()
                                                .map(|(id, _)| id.clone());
                                            if cur_id.as_deref() == Some(want_id.as_str()) {
                                                break;
                                            }
                                            if let Ok(list) = watcher.list_devices()
                                                && let Some(dev) = list
                                                    .iter()
                                                    .find(|d| d.id == want_id && !is_virtual_device(&d.name))
                                            {
                                                dsp_watch.set_physical_output(
                                                    dev.id.clone(),
                                                    dev.name.clone(),
                                                );
                                                log_line(&format!(
                                                    "[bridge] cold-boot watcher rebound to \"{}\" (elapsed={} ms, was {:?})",
                                                    dev.name,
                                                    watch_start.elapsed().as_millis(),
                                                    cur_id
                                                ));
                                                break;
                                            }
                                            std::thread::sleep(Duration::from_secs(2));
                                        }
                                    });
                                (Some(host), Some(controls), msg)
                            }
                            Err(err) => {
                                let msg = format!("Virtual host unavailable: {err}");
                                log_line(&msg);
                                (None, None, msg)
                            }
                        }
                    } else {
                        (None, None, "Virtual host waiting for WASAPI".to_string())
                    };

                    let total_ms = t0.elapsed().as_millis();
                    log_line(&format!(
                        "[startup] background_audio_ready={total_ms} ms ({virtual_status})"
                    ));
                    if let Ok(mut st) = startup_bg.lock() {
                        st.stage = virtual_status.clone();
                        st.in_progress = false;
                        st.ready_runtime = Some(AudioRuntime {
                            audio,
                            virtual_host,
                            dsp,
                            virtual_status,
                            status: status_text,
                        });
                    }
                });
        }

        let start_hidden =
            config.start_in_background || std::env::args().any(|a| a == "--background");
        let shared = Rc::new(RefCell::new(SharedAudio {
            runtime: None,
            startup,
            channels,
            states,
            config,
            pending_flyout_changes: Vec::new(),
        }));

        // Register UI-thread poll timer for single-instance focus requests
        // and debounced config persistence even when the main window is closed.
        register_app_poll_timer(context.sender());

        if start_hidden {
            log_line(&format!(
                "[startup] config={config_ms} ms; starting minimized in system tray (--background)"
            ));
        } else {
            context.show_window("main");
            log_line(&format!(
                "[startup] config={config_ms} ms, show_window_called={} ms (non-blocking)",
                t0.elapsed().as_millis()
            ));
        }

        Self {
            shared,
            app_sender: context.sender(),
            flyout_anchor: None,
            rev: 0,
            last_tray_activate: None,
        }
    }

    fn update(&mut self, msg: AppMsg, context: &ApplicationContext<Self>) {
        match msg {
            AppMsg::TrayActivate(point) => {
                let now = Instant::now();
                let is_double = self
                    .last_tray_activate
                    .is_some_and(|prev| now.duration_since(prev) <= Duration::from_millis(450));
                self.last_tray_activate = Some(now);
                self.flyout_anchor = Some(point);
                self.rev = self.rev.wrapping_add(1);
                if is_double {
                    context.show_window("main");
                } else {
                    context.show_window("tray_flyout");
                }
            }
            AppMsg::TrayMenu(key) => {
                if key == Key::from("open") {
                    context.show_window("main");
                } else if key == Key::from("quick") {
                    context.show_window("tray_flyout");
                } else if key == Key::from("quit") {
                    self.flush_config_now();
                    context.exit();
                }
            }
            AppMsg::SyncFromWindow => {
                self.rev = self.rev.wrapping_add(1);
            }
            AppMsg::FlushConfig => {
                self.flush_config_now();
            }
            AppMsg::FlyoutVolume { id, value } => {
                #[allow(clippy::cast_possible_truncation)]
                let vol = (value / 100.0).clamp(0.0, 1.5) as f32;
                let mut shared = self.shared.borrow_mut();
                if let Some(state) = shared.states.iter_mut().find(|s| s.id == id) {
                    state.set_volume(vol.min(1.0));
                }
                shared.config.channel_volumes.insert(id, vol);
                if let Some(rt) = shared.runtime.as_ref() {
                    if let Some(host) = rt.virtual_host.as_ref() {
                        let ctrl = host.controls();
                        match id {
                            ChannelId::Master => ctrl.set_master_gain(vol),
                            _ => {
                                if let Some(rv) = to_virtual_channel(id) {
                                    ctrl.set_channel_gain(rv, vol);
                                }
                            }
                        }
                    }
                } else {
                    shared
                        .pending_flyout_changes
                        .push((id, Some(vol.min(1.0)), None));
                }
                mark_config_dirty();
                self.rev = self.rev.wrapping_add(1);
            }
            AppMsg::FlyoutToggleMute(id) => {
                let mut shared = self.shared.borrow_mut();
                let mut new_muted = false;
                if let Some(state) = shared.states.iter_mut().find(|s| s.id == id) {
                    state.muted = !state.muted;
                    new_muted = state.muted;
                }
                shared.config.channel_mutes.insert(id, new_muted);
                if let Some(rt) = shared.runtime.as_ref() {
                    if let Some(host) = rt.virtual_host.as_ref() {
                        let ctrl = host.controls();
                        match id {
                            ChannelId::Master => ctrl.set_master_mute(new_muted),
                            _ => {
                                if let Some(rv) = to_virtual_channel(id) {
                                    ctrl.set_channel_mute(rv, new_muted);
                                }
                            }
                        }
                    }
                    if id == ChannelId::Mic
                        && let Some(dsp) = rt.dsp.as_ref()
                        && let Ok(mut cfg) = dsp.mic_config.lock()
                    {
                        cfg.muted = new_muted;
                    }
                } else {
                    shared
                        .pending_flyout_changes
                        .push((id, None, Some(new_muted)));
                }
                mark_config_dirty();
                self.rev = self.rev.wrapping_add(1);
            }
            AppMsg::OpenMain => context.show_window("main"),
            AppMsg::Quit => {
                self.flush_config_now();
                context.exit();
            }
        }
    }

    fn view(&self, _input: &(), context: &ApplicationViewContext<Self>) -> ApplicationView {
        let (accent_rgb, minimize_to_tray) = {
            let shared = self.shared.borrow();
            (shared.config.accent_rgb, shared.config.minimize_to_tray)
        };
        let win_input = SharedWindowInput {
            shared: Rc::clone(&self.shared),
            app_sender: self.app_sender.clone(),
            flyout_anchor: self.flyout_anchor,
            rev: self.rev,
        };
        let mut view = ApplicationView::new()
            .window::<RustMixWinUi>("main", win_input.clone())
            .window::<TrayFlyout>("tray_flyout", win_input);

        if minimize_to_tray && let Some(icon_path) = ensure_accent_ico(accent_rgb) {
            let menu = Menu::new(
                [
                    MenuItem::item("open", "Open RustMix"),
                    MenuItem::item("quick", "Quick mixer"),
                    MenuItem::separator("sep"),
                    MenuItem::item("quit", "Quit"),
                ],
                context.callback(AppMsg::TrayMenu),
            );
            let icon = NotifyIcon::new(icon_path)
                .tooltip("RustMix")
                .on_activate(context.callback(AppMsg::TrayActivate))
                .menu(menu);
            view = view.notify_icon("tray", icon);
        }
        view
    }
}

impl RustMixApp {
    fn flush_config_now(&self) {
        let mut shared = self.shared.borrow_mut();
        let states_snapshot = shared.states.clone();
        shared.config.capture_states(&states_snapshot);
        shared.config.save();
        clear_config_dirty();
    }
}

// ---------------------------------------------------------------------------
// Single-instance guard + debounced config persistence timer
// ---------------------------------------------------------------------------
const CONFIG_DEBOUNCE_MS: u64 = 350;
static SHOW_MAIN_REQUESTED: AtomicBool = AtomicBool::new(false);
static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static CONFIG_DIRTY: AtomicBool = AtomicBool::new(false);

thread_local! {
    static APP_SENDER: RefCell<Option<LocalSender<AppMsg>>> = const { RefCell::new(None) };
    static CONFIG_DIRTY_AT: RefCell<Option<Instant>> = const { RefCell::new(None) };
}

fn mark_config_dirty() {
    CONFIG_DIRTY.store(true, Ordering::Release);
    CONFIG_DIRTY_AT.with(|slot| {
        *slot.borrow_mut() = Some(Instant::now());
    });
}

fn clear_config_dirty() {
    CONFIG_DIRTY.store(false, Ordering::Release);
    CONFIG_DIRTY_AT.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod single_instance {
    use super::SHOW_MAIN_REQUESTED;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::Ordering;

    type Handle = *mut c_void;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const EVENT_MODIFY_STATE: u32 = 0x0002;
    const INFINITE: u32 = 0xFFFF_FFFF;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> Handle;
        fn GetLastError() -> u32;
        fn CreateEventW(
            attrs: *const c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> Handle;
        fn OpenEventW(desired_access: u32, inherit_handle: i32, name: *const u16) -> Handle;
        fn SetEvent(event: Handle) -> i32;
        fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct SingleInstanceGuard {
        mutex: Handle,
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if !self.mutex.is_null() {
                unsafe {
                    CloseHandle(self.mutex);
                }
            }
        }
    }

    /// Acquires the per-session single-instance mutex.
    /// Returns `None` if another instance is already running (and signals it to focus).
    pub fn acquire_or_signal() -> Option<SingleInstanceGuard> {
        let mutex_name = wide("Local\\RustMix.SingleInstance");
        let event_name = wide("Local\\RustMix.ShowMainWindow");

        let mutex = unsafe { CreateMutexW(ptr::null(), 1, mutex_name.as_ptr()) };
        if !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let ev = OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr());
                if !ev.is_null() {
                    SetEvent(ev);
                    CloseHandle(ev);
                }
                CloseHandle(mutex);
            }
            return None;
        }

        let event = unsafe { CreateEventW(ptr::null(), 0, 0, event_name.as_ptr()) };
        if !event.is_null() {
            let ev_addr = event as usize;
            std::thread::spawn(move || {
                let ev = ev_addr as Handle;
                loop {
                    let wait = unsafe { WaitForSingleObject(ev, INFINITE) };
                    if wait != 0 {
                        break;
                    }
                    SHOW_MAIN_REQUESTED.store(true, Ordering::Release);
                }
                unsafe {
                    CloseHandle(ev);
                }
            });
        }

        Some(SingleInstanceGuard { mutex })
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn register_app_poll_timer(sender: LocalSender<AppMsg>) {
    use std::ffi::c_void;

    type TimerProc = Option<unsafe extern "system" fn(*mut c_void, u32, usize, u32)>;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetTimer(hwnd: *mut c_void, id_event: usize, elapse_ms: u32, func: TimerProc) -> usize;
    }

    unsafe extern "system" fn poll_timer_proc(
        _hwnd: *mut c_void,
        _msg: u32,
        _id_event: usize,
        _time: u32,
    ) {
        if SHOW_MAIN_REQUESTED.swap(false, Ordering::AcqRel) {
            APP_SENDER.with(|slot| {
                if let Some(tx) = slot.borrow().as_ref() {
                    let _ = tx.send(AppMsg::OpenMain);
                }
            });
        }
        if QUIT_REQUESTED.swap(false, Ordering::AcqRel) {
            APP_SENDER.with(|slot| {
                if let Some(tx) = slot.borrow().as_ref() {
                    let _ = tx.send(AppMsg::Quit);
                }
            });
        }
        if CONFIG_DIRTY.load(Ordering::Acquire) {
            let ready = CONFIG_DIRTY_AT.with(|slot| {
                slot.borrow()
                    .is_some_and(|at| at.elapsed() >= Duration::from_millis(CONFIG_DEBOUNCE_MS))
            });
            if ready {
                APP_SENDER.with(|slot| {
                    if let Some(tx) = slot.borrow().as_ref() {
                        let _ = tx.send(AppMsg::FlushConfig);
                    }
                });
            }
        }
    }

    APP_SENDER.with(|slot| {
        *slot.borrow_mut() = Some(sender);
    });

    unsafe {
        SetTimer(std::ptr::null_mut(), 0, 200, Some(poll_timer_proc));
    }
}

#[cfg(not(target_os = "windows"))]
fn register_app_poll_timer(_sender: LocalSender<AppMsg>) {}

fn main() {
    #[cfg(target_os = "windows")]
    let _single_instance = {
        let Some(guard) = single_instance::acquire_or_signal() else {
            log_line("Second instance detected; signaled existing RustMix instance and exited");
            return;
        };
        guard
    };

    if let Err(err) = App::run_application::<RustMixApp>(()) {
        log_line(&format!("WinUI 3 app failed: {err:?}"));
    }
}

#[cfg(test)]
mod eq_ui_tests {
    use super::*;

    #[test]
    fn eq_freq_and_gain_mapping_roundtrip_across_widths() {
        for &w in &[600.0_f64, 1_000.0, 1_500.0] {
            for &freq in &[20.0_f64, 100.0, 1_000.0, 6_000.0, 20_000.0] {
                let x = eq_freq_to_x(freq, w);
                let back = eq_x_to_freq(x, w);
                assert!(
                    (back - freq).abs() / freq < 1e-6,
                    "freq roundtrip failed at w={w} f={freq}: got {back}"
                );
            }
            assert!((eq_x_to_freq(0.0, w) - 20.0).abs() < 1e-6);
            assert!((eq_x_to_freq(w + 100.0, w) - 20_000.0).abs() < 1e-6);
        }
        for &db in &[-12.0_f64, -6.5, 0.0, 3.2, 12.0] {
            let y = eq_db_to_y(db);
            let back = eq_y_to_db(y);
            assert!(
                (back - db).abs() < 0.051,
                "gain roundtrip failed at db={db}: got {back}"
            );
        }
    }

    #[test]
    fn eq_hit_testing_matches_rendered_node_positions() {
        let nodes = default_eq_nodes();
        assert_eq!(nodes.len(), 6);
        for &w in &[600.0_f64, 1_120.0, 1_560.0] {
            for (idx, node) in nodes.iter().enumerate() {
                let x = eq_freq_to_x(node.freq_hz, w);
                let y = eq_db_to_y(node.gain_db);
                assert_eq!(
                    eq_find_nearest_node(&nodes, x, y, w),
                    idx,
                    "hit test mismatch for node {idx} at w={w}"
                );
                assert_eq!(
                    eq_find_hit_node(&nodes, x + 5.0, y - 4.0, w, 20.0),
                    Some(idx),
                    "right-click hit radius mismatch for node {idx} at w={w}"
                );
            }
            assert_eq!(eq_find_hit_node(&nodes, 50.0, 22.0, w, 20.0), None);
        }
    }

    #[test]
    fn eq_migration_preserves_saved_12_and_legacy_5() {
        // Legacy config with empty eq_nodes retains exact 5-band kind, freq, Q, and gain.
        let legacy_gains = [6.0, 2.0, -1.5, 6.0, -3.0];
        let legacy = ChannelPageState {
            eq_gains_db: legacy_gains,
            eq_nodes: Vec::new(),
            ..ChannelPageState::default()
        };
        let migrated = legacy.normalized_eq_nodes();
        assert_eq!(migrated.len(), 5);
        for (i, &(kind, freq_hz, q)) in LEGACY_EQ_5.iter().enumerate() {
            assert!(migrated[i].enabled);
            assert_eq!(migrated[i].kind, kind);
            assert!((migrated[i].freq_hz - freq_hz).abs() < 1e-6);
            assert!((migrated[i].q - q).abs() < 1e-6);
            assert!((migrated[i].gain_db - legacy_gains[i]).abs() < 1e-6);
        }

        // Verify the migrated ParametricEq produces the exact legacy RBJ response curve.
        let probe_freqs = [40.0_f32, 80.0, 260.0, 1_000.0, 1_400.0, 4_000.0, 12_000.0];
        let mut legacy_eq = ParametricEq {
            enabled: true,
            preamp_db: 0.0,
            bands: LEGACY_EQ_5
                .iter()
                .enumerate()
                .map(|(i, &(kind, f, q))| {
                    EqBand::new(
                        (i + 1) as u8,
                        kind,
                        f as f32,
                        legacy_gains[i] as f32,
                        q as f32,
                    )
                })
                .collect(),
            macros: rustmix_core::EqMacroSliders::default(),
        };
        let migrated_eq = build_parametric_eq(&legacy);
        let mut proc = ParametricEqProcessor::new(48_000, 2).expect("valid sr");
        proc.update_params(&legacy_eq);
        let expected_db = proc.response_curve_db(&probe_freqs);
        proc.update_params(&migrated_eq);
        let actual_db = proc.response_curve_db(&probe_freqs);
        for (a, b) in actual_db.iter().zip(expected_db.iter()) {
            assert!((a - b).abs() < 1e-4, "response mismatch: {a} vs {b}");
        }
        legacy_eq.enabled = false;

        // Existing saved 12-node config is preserved intact without truncation below 12.
        let saved_12 = ChannelPageState {
            eq_nodes: (0..12)
                .map(|i| EqNodeState {
                    enabled: i % 2 == 0,
                    kind: FilterKind::Peaking,
                    freq_hz: 40.0 * (f64::from(i) + 1.0),
                    gain_db: 1.5,
                    q: 1.2,
                })
                .collect(),
            ..ChannelPageState::default()
        };
        let kept = saved_12.normalized_eq_nodes();
        assert_eq!(kept.len(), 12);
        assert!(kept[0].enabled);
        assert!(!kept[1].enabled);
    }

    #[test]
    fn eq_preset_matcher_checks_all_node_parameters() {
        let flat = default_eq_nodes();
        assert_eq!(match_eq_preset(&flat), Some(0));

        let mut high_pass = flat.clone();
        high_pass[0].kind = FilterKind::HighPass;
        high_pass[0].freq_hz = 1_000.0;
        assert_eq!(match_eq_preset(&high_pass), None);

        let mut disabled = flat.clone();
        disabled[2].enabled = false;
        assert_eq!(match_eq_preset(&disabled), None);

        let mut shifted_freq = flat.clone();
        shifted_freq[3].freq_hz += 25.0;
        assert_eq!(match_eq_preset(&shifted_freq), None);

        let mut changed_q = flat.clone();
        changed_q[1].q = 2.0;
        assert_eq!(match_eq_preset(&changed_q), None);

        let mut changed_gain = flat;
        changed_gain[4].gain_db = 1.0;
        assert_eq!(match_eq_preset(&changed_gain), None);

        for (idx, &(_, gains)) in EQ_PRESETS.iter().enumerate() {
            let mapped = preset_5_to_6_gains(gains);
            let nodes: Vec<EqNodeState> = DEFAULT_EQ_6
                .iter()
                .enumerate()
                .map(|(i, &(kind, freq_hz, q))| EqNodeState {
                    enabled: true,
                    kind,
                    freq_hz,
                    gain_db: mapped[i],
                    q,
                })
                .collect();
            assert_eq!(match_eq_preset(&nodes), Some(idx));
        }
    }

    #[test]
    fn eq_response_axis_captures_high_q_peak_and_notch() {
        for &gain_db in &[12.0_f64, -12.0_f64] {
            let nodes = vec![EqNodeState {
                enabled: true,
                kind: FilterKind::Peaking,
                freq_hz: 1_000.0,
                gain_db,
                q: 18.0,
            }];
            let axis = eq_response_frequency_axis(129, &nodes);
            assert!(axis.windows(2).all(|w| w[0] < w[1]));
            assert!(axis.iter().all(|&f| (20.0..=20_000.0).contains(&f)));

            let mut eq = ParametricEq::flat_12();
            eq.enabled = true;
            eq.bands = vec![EqBand::new(
                1,
                FilterKind::Peaking,
                1_000.0,
                gain_db as f32,
                18.0,
            )];
            let mut proc = ParametricEqProcessor::new(48_000, 2).expect("valid sr");
            proc.update_params(&eq);
            let curve = proc.response_curve_db(&axis);
            let extreme = if gain_db > 0.0 {
                curve.iter().copied().fold(f32::NEG_INFINITY, f32::max)
            } else {
                curve.iter().copied().fold(f32::INFINITY, f32::min)
            };
            assert!(
                (f64::from(extreme) - gain_db).abs() < 0.05,
                "expected high-Q extreme near {gain_db} dB, got {extreme}"
            );
        }
    }

    #[test]
    fn winui_config_clamps_saved_preamp_on_load() {
        let dir =
            std::env::temp_dir().join(format!("rustmix_preamp_clamp_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let cfg_path = dir.join("winui_config.json");
        let sidecar_path = WinUiConfig::eq_sidecar_path(&cfg_path);

        let mut cfg = WinUiConfig::default();
        cfg.playback_pages.insert(
            ChannelId::Game,
            ChannelPageState {
                eq_preamp_db: 24.0,
                ..ChannelPageState::default()
            },
        );
        cfg.playback_pages.insert(
            ChannelId::Chat,
            ChannelPageState {
                eq_preamp_db: -30.0,
                ..ChannelPageState::default()
            },
        );
        fs::write(
            &cfg_path,
            serde_json::to_string(&cfg).expect("serialize config"),
        )
        .expect("write config");

        let loaded = WinUiConfig::load_from_paths(&cfg_path, &sidecar_path);
        assert!((loaded.playback_pages[&ChannelId::Game].eq_preamp_db - 12.0).abs() < 1e-6);
        assert!((loaded.playback_pages[&ChannelId::Chat].eq_preamp_db - (-12.0)).abs() < 1e-6);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn winui_config_rollback_preserves_custom_eq_via_sidecar() {
        let dir =
            std::env::temp_dir().join(format!("rustmix_eq_rollback_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let cfg_path = dir.join("winui_config.json");
        let sidecar_path = WinUiConfig::eq_sidecar_path(&cfg_path);

        let custom_nodes = vec![
            EqNodeState {
                enabled: true,
                kind: FilterKind::HighPass,
                freq_hz: 65.0,
                gain_db: 0.0,
                q: 0.85,
            },
            EqNodeState {
                enabled: true,
                kind: FilterKind::Peaking,
                freq_hz: 2_350.0,
                gain_db: 5.5,
                q: 4.2,
            },
        ];
        let mut head_cfg = WinUiConfig::default();
        head_cfg.playback_pages.insert(
            ChannelId::Game,
            ChannelPageState {
                eq_gains_db: [0.0; 5],
                eq_nodes: custom_nodes.clone(),
                eq_preamp_db: -3.5,
                ..ChannelPageState::default()
            },
        );
        head_cfg.save_to_paths(&cfg_path, &sidecar_path);

        // Simulate older build rewriting winui_config.json without eq_nodes / eq_preamp_db.
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&cfg_path).expect("read config"))
                .expect("parse json");
        if let Some(page_obj) = value
            .get_mut("playback_pages")
            .and_then(|m| m.get_mut("game"))
            .and_then(serde_json::Value::as_object_mut)
        {
            page_obj.remove("eq_nodes");
            page_obj.remove("eq_preamp_db");
        }
        fs::write(
            &cfg_path,
            serde_json::to_string_pretty(&value).expect("serialize stripped config"),
        )
        .expect("write stripped config");

        let recovered = WinUiConfig::load_from_paths(&cfg_path, &sidecar_path);
        let game = &recovered.playback_pages[&ChannelId::Game];
        assert_eq!(game.eq_nodes, custom_nodes);
        assert!((game.eq_preamp_db - (-3.5)).abs() < 1e-6);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn winui_config_sidecar_removed_on_empty_channels_and_ignored_on_reset() {
        let dir = std::env::temp_dir().join(format!(
            "rustmix_eq_sidecar_reset_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let cfg_path = dir.join("winui_config.json");
        let sidecar_path = WinUiConfig::eq_sidecar_path(&cfg_path);

        // Save custom EQ nodes + preamp (creates sidecar).
        let mut custom_cfg = WinUiConfig::default();
        custom_cfg.playback_pages.insert(
            ChannelId::Game,
            ChannelPageState {
                eq_nodes: vec![EqNodeState {
                    enabled: true,
                    kind: FilterKind::Peaking,
                    freq_hz: 3_000.0,
                    gain_db: 7.0,
                    q: 3.5,
                }],
                eq_preamp_db: -4.0,
                ..ChannelPageState::default()
            },
        );
        custom_cfg.save_to_paths(&cfg_path, &sidecar_path);
        assert!(sidecar_path.exists());

        // Deleting winui_config.json resets to defaults instead of resurrecting sidecar.
        fs::remove_file(&cfg_path).expect("remove main config");
        let reset_loaded = WinUiConfig::load_from_paths(&cfg_path, &sidecar_path);
        assert_eq!(
            reset_loaded.playback_pages,
            WinUiConfig::default().playback_pages
        );

        // Saving a config with empty playback_pages (no v2 channels) removes the stale sidecar.
        let mut empty_cfg = WinUiConfig::default();
        empty_cfg.playback_pages.clear();
        empty_cfg.save_to_paths(&cfg_path, &sidecar_path);
        assert!(!sidecar_path.exists());

        // Resetting a channel's EQ back to defaults overwrites the sidecar entry.
        custom_cfg.save_to_paths(&cfg_path, &sidecar_path);
        assert!(sidecar_path.exists());
        let mut default_eq_cfg = WinUiConfig::default();
        default_eq_cfg
            .playback_pages
            .insert(ChannelId::Game, ChannelPageState::default());
        default_eq_cfg.save_to_paths(&cfg_path, &sidecar_path);
        let reloaded = WinUiConfig::load_from_paths(&cfg_path, &sidecar_path);
        let game = &reloaded.playback_pages[&ChannelId::Game];
        assert_eq!(game.eq_nodes, default_eq_nodes());
        assert!(game.eq_preamp_db.abs() < 1e-6);

        let _ = fs::remove_dir_all(&dir);
    }
}
