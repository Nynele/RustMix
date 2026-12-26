#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[path = "../../rustmix/src/virtual_bridge.rs"]
mod virtual_bridge;

use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rustmix_audio::{
    AudioBackend, AudioDevice, AudioSession, DefaultEndpointStatus, WasapiThread,
    clean_display_name, is_system_session,
};
use rustmix_core::{
    Channel, ChannelEffects, ChannelId, ChannelKind, ChannelState, ChatMix, EqBand, FilterKind,
    ParametricEq, SpatialMode,
};
use rustmix_dsp::MicMeters;
use rustmix_virtual::{RustMixChannel, VirtualAudioHost};
use serde::{Deserialize, Serialize};
use virtual_bridge::{DspHookControls, is_virtual_device, start_virtual_host_deferred};
use windows_reactor::{
    App, Application, ApplicationContext, ApplicationView, ApplicationViewContext, Border, Button,
    Canvas, Color, ComboBox, Component, ComponentContext, Ellipse, Grid, GridLength,
    HorizontalAlignment, Key, LocalSender, Menu, MenuItem, NavigationView,
    NavigationViewBackButtonVisible, NavigationViewItem, NavigationViewPaneDisplayMode, NotifyIcon,
    Orientation, PointerEventInfo, Rectangle, ScreenPoint, ScrollBarVisibility, ScrollViewer,
    Slider, StackPanel, Symbol, SystemBackdrop, TextBlock, ToggleSwitch, VerticalAlignment, View,
    ViewContext, WindowTheme, WindowVisuals,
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
const EQ_LABELS: [&str; 5] = ["80 Hz", "260 Hz", "1 kHz", "4 kHz", "12 kHz"];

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

const CHANNEL_PAGE_MAX_WIDTH: f64 = 1020.0;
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

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ChannelPageState {
    eq_enabled: bool,
    eq_gains_db: [f64; 5],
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

impl Default for ChannelPageState {
    fn default() -> Self {
        Self {
            eq_enabled: true,
            eq_gains_db: [0.0; 5],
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

    fn load() -> Self {
        let path = Self::path();
        let mut cfg = match fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str::<Self>(&raw).unwrap_or_else(|err| {
                log_line(&format!(
                    "Config parse failed ({err}); preserving backup and using defaults"
                ));
                let _ = fs::copy(&path, path.with_extension("json.bak"));
                Self::default()
            }),
            Err(_) => Self::default(),
        };
        // Clamp legacy high thresholds (e.g. -10 dB) that muted normal speech.
        cfg.mic_page.gate_threshold_db = cfg.mic_page.gate_threshold_db.clamp(-80.0, -20.0);
        cfg.chat_mix_balance = if cfg.chat_mix_balance.is_finite() {
            cfg.chat_mix_balance.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        for vol in cfg.channel_volumes.values_mut() {
            *vol = if vol.is_finite() {
                vol.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        cfg
    }

    fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, &json).is_ok() {
                if fs::rename(&tmp, &path).is_err() {
                    let _ = fs::write(&path, &json);
                    let _ = fs::remove_file(&tmp);
                }
            } else {
                let _ = fs::write(&path, &json);
            }
        }
    }

    fn capture_states(&mut self, states: &[ChannelState]) {
        for st in states {
            self.channel_volumes.insert(st.id, st.volume());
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
const TICK_ACTIVE_MS: u64 = 16; // ~60 fps when live meters / Mic waveform are moving
const TICK_IDLE_MS: u64 = 400; // 2.5 Hz when Mixer is silent
const TICK_STATIC_PAGE_MS: u64 = 1500; // 0.67 Hz on Game/Chat/Media/Aux/Settings
const SESSION_POLL_INTERVAL_MS: u64 = 2000;
const METER_ATTACK_TAU_S: f32 = 0.018;
const METER_DECAY_TAU_S: f32 = 0.22;
const PEAK_HOLD_SECS: f32 = 0.65;
const PEAK_DECAY_TAU_S: f32 = 0.45;

#[derive(Clone, Debug)]
struct DragState {
    app_key: String,
    label: String,
    source: ChannelId,
    target: ChannelId,
    x: f64,
    y: f64,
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
    SetEqBand {
        id: ChannelId,
        band: usize,
        db: f64,
    },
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Mixer,
    Channel(ChannelId),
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
    chat_mix: ChatMix,
    defaults: DefaultEndpointStatus,
    banner_note: Option<String>,
    page: Page,
    config: WinUiConfig,
}

impl RustMixWinUi {
    const fn accent_color(&self) -> Color {
        let [r, g, b] = self.config.accent_rgb;
        Color { a: 255, r, g, b }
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
            self.devices = devices;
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
            self.capture_devices = capture;
        }

        if let Ok(status) = audio.check_rustmix_defaults() {
            self.defaults = status;
            if self.defaults.all_configured() {
                self.banner_note = None;
            }
        }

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
            if self.routed_pids.get(&pid).copied() != Some(assigned)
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
        let (master_vol, master_muted) = self
            .states
            .iter()
            .find(|s| s.id == ChannelId::Master)
            .map_or((1.0_f32, false), |s| (s.volume(), s.muted));

        let Some(state) = self.states.iter().find(|s| s.id == id) else {
            return;
        };
        let ch_vol = state.volume();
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

fn apply_channel_dsp(dsp: &DspHookControls, config: &WinUiConfig, id: ChannelId) {
    let Some(idx) = channel_dsp_index(id) else {
        return;
    };
    let page = config.playback_pages.get(&id).cloned().unwrap_or_default();

    if let Ok(mut eqs) = dsp.channel_eqs.lock() {
        let mut eq = ParametricEq::flat();
        eq.enabled = page.eq_enabled;
        let specs = [
            (FilterKind::LowShelf, 80.0_f32, 0.7_f32),
            (FilterKind::Peaking, 260.0_f32, 1.0_f32),
            (FilterKind::Peaking, 1_000.0_f32, 1.0_f32),
            (FilterKind::Peaking, 4_000.0_f32, 1.0_f32),
            (FilterKind::HighShelf, 12_000.0_f32, 0.7_f32),
        ];
        eq.bands = specs
            .iter()
            .enumerate()
            .map(|(i, &(kind, freq, q))| {
                #[allow(clippy::cast_possible_truncation)]
                let gain = page.eq_gains_db[i] as f32;
                EqBand::new(u8::try_from(i + 1).unwrap_or(1), kind, freq, gain, q)
            })
            .collect();
        eqs[idx] = eq;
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

    fn nav_item(&self, tag: &str, label: &str, icon: Symbol, target: Page) -> NavigationViewItem {
        NavigationViewItem::new()
            .tag(tag)
            .content(label)
            .icon(icon)
            .is_selected(self.page == target)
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
                        .columns([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
                        .column_spacing(12.0)
                        .children((
                            Rectangle::new()
                                .width(4.0)
                                .height(24.0)
                                .radius_x(2.0)
                                .radius_y(2.0)
                                .fill(accent)
                                .vertical_alignment(VerticalAlignment::Center),
                            StackPanel::new()
                                .spacing(2.0)
                                .vertical_alignment(VerticalAlignment::Center)
                                .children((
                                    TextBlock::new(stage).font_size(13.0).semi_bold(),
                                    TextBlock::new("Window ready — virtual devices attach in parallel without blocking the UI.")
                                        .font_size(11.5)
                                        .opacity(0.78),
                                ))
                                .grid_column(1),
                            TextBlock::new(format!("{elapsed_ms} ms"))
                                .font_size(11.5)
                                .opacity(0.75)
                                .vertical_alignment(VerticalAlignment::Center)
                                .grid_column(2),
                        )),
                )
                .into();
        }
        if self.defaults.all_configured() {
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
                    .columns([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
                    .column_spacing(12.0)
                    .children((
                        Rectangle::new()
                            .width(4.0)
                            .height(24.0)
                            .radius_x(2.0)
                            .radius_y(2.0)
                            .fill(badge)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(0),
                        TextBlock::new()
                            .text(msg)
                            .font_size(13.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(1),
                        Button::new()
                            .content("Click to auto set defaults")
                            .vertical_alignment(VerticalAlignment::Center)
                            .on_click(ctx.message(Msg::AutoSetDefaults))
                            .grid_column(2),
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
                            .padding(8.0)
                            .opacity(if is_dragged_source { 0.45 } else { 1.0 })
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .on_pointer_pressed(ctx.callback(move |ev: PointerEventInfo| {
                                Msg::StartDrag {
                                    app_key: app_key.clone(),
                                    label: label_clone.clone(),
                                    source: ch_id,
                                    x: ev.window_x,
                                    y: ev.window_y,
                                }
                            }))
                            .content(
                                TextBlock::new()
                                    .text(display)
                                    .font_size(12.0)
                                    .horizontal_alignment(HorizontalAlignment::Center),
                            )
                            .into()
                    })
                    .collect();

                let apps_content: View = if apps.is_empty() {
                    let empty = match ch.kind {
                        ChannelKind::Master => "Master output bus",
                        ChannelKind::Playback => "No active apps",
                        ChannelKind::Capture => "No capture input",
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

                #[allow(clippy::cast_possible_truncation)]
                let pct = (state.volume() * 100.0).round() as i32;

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

                let meter_peak = if state.muted {
                    0.0
                } else {
                    self.display_peaks
                        .get(idx)
                        .copied()
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0)
                };
                let hold_peak = if state.muted {
                    0.0
                } else {
                    self.peak_holds
                        .get(idx)
                        .copied()
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0)
                };
                let meter_h = 260.0_f64;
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
                let fader_row = Grid::new()
                    .columns([GridLength::Auto, GridLength::Auto])
                    .column_spacing(10.0)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_row(2)
                    .children((
                        Slider::new()
                            .orientation(Orientation::Vertical)
                            .minimum(0.0)
                            .maximum(100.0)
                            .height(meter_h)
                            .horizontal_alignment(HorizontalAlignment::Center)
                            .vertical_alignment(VerticalAlignment::Center)
                            .value(f64::from(state.volume()) * 100.0)
                            .grid_column(0)
                            .on_value_changed(
                                ctx.callback(move |value| Msg::ChannelVolume { id: ch_id, value }),
                            ),
                        meter_bar,
                    ));

                Border::new()
                    .background(self.card_bg())
                    .border_brush(if is_drop_target {
                        accent
                    } else {
                        self.card_border()
                    })
                    .border_thickness(if is_drop_target { 2.0 } else { 1.0 })
                    .corner_radius(8.0)
                    .padding(12.0)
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
                                GridLength::Pixel(104.0),
                            ])
                            .row_spacing(8.0)
                            .children((
                                Grid::new()
                                    .columns([GridLength::Star(1.0), GridLength::Auto])
                                    .grid_row(0)
                                    .children((
                                        Button::new()
                                            .content(ch.label.as_str())
                                            .horizontal_alignment(HorizontalAlignment::Left)
                                            .on_click(ctx.message(Msg::OpenChannel(ch_id)))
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
                                ComboBox::new()
                                    .header("Device")
                                    .placeholder_text("Select device")
                                    .horizontal_alignment(HorizontalAlignment::Stretch)
                                    .items_source(names)
                                    .selected_index(selected)
                                    .grid_row(1)
                                    .on_selection_changed(ctx.callback(move |i: Option<usize>| {
                                        i.map_or(Msg::Noop, |index| Msg::SelectDevice {
                                            id: ch_id,
                                            index,
                                        })
                                    })),
                                fader_row,
                                Grid::new()
                                    .columns([GridLength::Star(1.0), GridLength::Auto])
                                    .column_spacing(8.0)
                                    .grid_row(3)
                                    .children((
                                        TextBlock::new()
                                            .text(format!("{pct}%"))
                                            .font_size(15.0)
                                            .vertical_alignment(VerticalAlignment::Center)
                                            .grid_column(0),
                                        Button::new()
                                            .content(if state.muted { "Muted" } else { "Mute" })
                                            .on_click(ctx.message(Msg::ToggleMute(ch_id)))
                                            .grid_column(1),
                                    )),
                                Rectangle::new()
                                    .height(1.0)
                                    .fill(self.card_border())
                                    .horizontal_alignment(HorizontalAlignment::Stretch)
                                    .grid_row(4),
                                TextBlock::new()
                                    .text("Assigned apps")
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
                        Grid::new()
                            .columns([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
                            .column_spacing(12.0)
                            .grid_row(0)
                            .children((
                                StackPanel::new()
                                    .orientation(Orientation::Horizontal)
                                    .spacing(10.0)
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .grid_column(0)
                                    .children((
                                        draw_logo_mark(accent, 28.0),
                                        TextBlock::new().text("Mixer").font_size(26.0),
                                    )),
                                TextBlock::new()
                                    .text(status_summary)
                                    .font_size(12.0)
                                    .foreground(self.muted_text())
                                    .horizontal_alignment(HorizontalAlignment::Right)
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .grid_column(1),
                                Button::new()
                                    .content("Refresh")
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .on_click(ctx.message(Msg::RefreshAudio))
                                    .grid_column(2),
                            )),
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
            let ghost_left = (drag.x - 270.0).max(0.0);
            let ghost_top = (drag.y - 18.0).max(0.0);
            let ghost = Border::new()
                .background(accent)
                .corner_radius(6.0)
                .padding(8.0)
                .opacity(0.92)
                .is_hit_test_visible(false)
                .canvas_left(ghost_left)
                .canvas_top(ghost_top)
                .content(
                    TextBlock::new()
                        .text(&drag.label)
                        .font_size(12.0)
                        .foreground(Color {
                            a: 255,
                            r: 20,
                            g: 22,
                            b: 28,
                        }),
                );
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

        let eq_sliders: Vec<View> = EQ_LABELS
            .iter()
            .enumerate()
            .map(|(band, label)| {
                let db = page.eq_gains_db[band];
                StackPanel::new()
                    .spacing(6.0)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .grid_column(i32::try_from(band).unwrap_or(0))
                    .children((
                        TextBlock::new()
                            .text(format!("{db:+.1} dB"))
                            .font_size(12.0)
                            .width(56.0)
                            .horizontal_alignment(HorizontalAlignment::Center),
                        Slider::new()
                            .orientation(Orientation::Vertical)
                            .minimum(-12.0)
                            .maximum(12.0)
                            .step_frequency(0.5)
                            .height(128.0)
                            .is_enabled(page.eq_enabled)
                            .horizontal_alignment(HorizontalAlignment::Center)
                            .value(db)
                            .on_value_changed(ctx.callback(move |v| Msg::SetEqBand {
                                id,
                                band,
                                db: v,
                            })),
                        TextBlock::new()
                            .text(*label)
                            .font_size(12.0)
                            .width(48.0)
                            .foreground(self.muted_text())
                            .horizontal_alignment(HorizontalAlignment::Center),
                    ))
                    .into()
            })
            .collect();

        let eq_card = self.settings_card(
            StackPanel::new()
                .spacing(12.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .children((
                    Grid::new()
                        .columns([GridLength::Star(1.0), GridLength::Auto, GridLength::Auto])
                        .column_spacing(12.0)
                        .children((
                            StackPanel::new().spacing(2.0).grid_column(0).children((
                                TextBlock::new().text("Parametric EQ").font_size(16.0),
                                TextBlock::new()
                                    .text("5-band live equalizer routed to this channel")
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            ToggleSwitch::new()
                                .on_content("On")
                                .off_content("Off")
                                .is_on(page.eq_enabled)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_toggled(ctx.callback(move |v| Msg::ToggleEq(id, v)))
                                .grid_column(1),
                            Button::new()
                                .content("Reset")
                                .is_enabled(page.eq_enabled)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_click(ctx.message(Msg::ResetEq(id)))
                                .grid_column(2),
                        )),
                    Border::new()
                        .background(self.subtle_surface())
                        .corner_radius(6.0)
                        .padding(12.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .content(draw_eq_bars(&page.eq_gains_db, page.eq_enabled, accent)),
                    Grid::new()
                        .columns([GridLength::Star(1.0); 5])
                        .column_spacing(8.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .children(eq_sliders),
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
                            ToggleSwitch::new()
                                .on_content("On")
                                .off_content("Off")
                                .is_on(page.spatial_enabled)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_toggled(ctx.callback(move |v| Msg::ToggleSpatial(id, v)))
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
                                    ToggleSwitch::new()
                                        .header("Output mode")
                                        .on_content("Headphones")
                                        .off_content("Speakers")
                                        .is_on(page.spatial_headphones)
                                        .is_enabled(page.spatial_enabled)
                                        .on_toggled(
                                            ctx.callback(move |v| Msg::SetSpatialHeadphones(id, v)),
                                        ),
                                    Slider::new()
                                        .header("Performance ↔ Immersion")
                                        .minimum(0.0)
                                        .maximum(1.0)
                                        .step_frequency(0.01)
                                        .is_enabled(page.spatial_enabled)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .value(page.spatial_immersion)
                                        .on_value_changed(
                                            ctx.callback(move |v| Msg::SetSpatialImmersion(id, v)),
                                        ),
                                    Slider::new()
                                        .header(format!("Distance: {:>3.0}", page.spatial_distance))
                                        .minimum(0.0)
                                        .maximum(100.0)
                                        .is_enabled(page.spatial_enabled)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .value(page.spatial_distance)
                                        .on_value_changed(
                                            ctx.callback(move |v| Msg::SetSpatialDistance(id, v)),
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
                            ToggleSwitch::new()
                                .on_content("On")
                                .off_content("Off")
                                .is_on(page.boost_enabled)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_toggled(ctx.callback(move |v| Msg::ToggleBoost(id, v)))
                                .grid_column(1),
                        )),
                    Slider::new()
                        .header(format!("Gain: {:>4.1} dB", page.boost_db))
                        .minimum(0.0)
                        .maximum(12.0)
                        .step_frequency(0.5)
                        .is_enabled(page.boost_enabled)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .value(page.boost_db)
                        .on_value_changed(ctx.callback(move |v| Msg::SetBoostDb(id, v))),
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
                            ToggleSwitch::new()
                                .on_content("On")
                                .off_content("Off")
                                .is_on(page.smart_vol_enabled)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_toggled(ctx.callback(move |v| Msg::ToggleSmartVol(id, v)))
                                .grid_column(1),
                        )),
                    Slider::new()
                        .header(format!("Level: {:.2}", page.smart_vol_level))
                        .minimum(0.0)
                        .maximum(1.0)
                        .step_frequency(0.01)
                        .is_enabled(page.smart_vol_enabled)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .value(page.smart_vol_level)
                        .on_value_changed(ctx.callback(move |v| Msg::SetSmartVolLevel(id, v))),
                ))
                .into(),
        );

        ScrollViewer::new()
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(
                Border::new()
                    .padding(CHANNEL_PAGE_PADDING)
                    .max_width(CHANNEL_PAGE_MAX_WIDTH)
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
                            ToggleSwitch::new()
                                .on_content("On")
                                .off_content("Off")
                                .is_on(mic.ai_nc_enabled)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_toggled(ctx.callback(Msg::ToggleAiNc))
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
                    Slider::new()
                        .header(format!("Strength: {:>3.0}%", mic.ai_nc_strength * 100.0))
                        .minimum(0.0)
                        .maximum(1.0)
                        .step_frequency(0.01)
                        .is_enabled(mic.ai_nc_enabled)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .value(mic.ai_nc_strength)
                        .on_value_changed(ctx.callback(Msg::SetAiNcStrength)),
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
                            ToggleSwitch::new()
                                .on_content("On")
                                .off_content("Off")
                                .is_on(mic.gate_enabled)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_toggled(ctx.callback(Msg::ToggleGate))
                                .grid_column(1),
                        )),
                    Slider::new()
                        .header(format!(
                            "Threshold: {:>4.0} dB  ({})",
                            mic.gate_threshold_db,
                            if self.mic_meters.gate_open {
                                "OPEN"
                            } else {
                                "CLOSED"
                            }
                        ))
                        .minimum(-80.0)
                        .maximum(-20.0)
                        .is_enabled(mic.gate_enabled)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .value(mic.gate_threshold_db.clamp(-80.0, -20.0))
                        .on_value_changed(ctx.callback(Msg::SetGateThreshold)),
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
                            ToggleSwitch::new()
                                .on_content("On")
                                .off_content("Off")
                                .is_on(mic.compressor_enabled)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_toggled(ctx.callback(Msg::ToggleCompressor))
                                .grid_column(1),
                        )),
                    Slider::new()
                        .header(format!(
                            "Level: {:>3.0}%  (GR {:+.1} dB)",
                            mic.compressor_level * 100.0,
                            self.mic_meters.compressor_gain_reduction_db
                        ))
                        .minimum(0.0)
                        .maximum(1.0)
                        .step_frequency(0.01)
                        .is_enabled(mic.compressor_enabled)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .value(mic.compressor_level)
                        .on_value_changed(ctx.callback(Msg::SetCompressorLevel)),
                ))
                .into(),
        );

        ScrollViewer::new()
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(
                Border::new()
                    .padding(CHANNEL_PAGE_PADDING)
                    .max_width(CHANNEL_PAGE_MAX_WIDTH)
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

    fn build_settings_page(&self, ctx: &ViewContext<Self>) -> View {
        let cur_theme = self.config.effective_theme();
        let theme_buttons: Vec<View> = [
            ("System", ThemeMode::System),
            ("Light", ThemeMode::Light),
            ("Dark", ThemeMode::Dark),
        ]
        .iter()
        .map(|&(name, mode)| {
            let selected = cur_theme == mode;
            let label = if selected {
                format!("• {name}")
            } else {
                name.to_string()
            };
            Button::new()
                .content(label)
                .on_click(ctx.message(Msg::SetThemeMode(mode)))
                .into()
        })
        .collect();

        let backdrop_buttons: Vec<View> = [
            ("Mica", BackdropKind::Mica),
            ("Mica Alt", BackdropKind::MicaAlt),
            ("Acrylic", BackdropKind::Acrylic),
            ("None", BackdropKind::None),
        ]
        .iter()
        .map(|&(name, kind)| {
            let selected = self.config.backdrop == kind;
            let label = if selected {
                format!("• {name}")
            } else {
                name.to_string()
            };
            Button::new()
                .content(label)
                .on_click(ctx.message(Msg::SetBackdrop(kind)))
                .into()
        })
        .collect();

        let preset_buttons: Vec<View> = ACCENT_PRESETS
            .iter()
            .map(|(name, rgb)| {
                let rgb = *rgb;
                let selected = self.config.accent_rgb == rgb;
                let label = if selected {
                    format!("• {name}")
                } else {
                    (*name).to_string()
                };
                Button::new()
                    .content(label)
                    .on_click(ctx.message(Msg::SetAccent(rgb)))
                    .into()
            })
            .collect();

        let [ar, ag, ab] = self.config.accent_rgb;
        let hex = format!("#{ar:02X}{ag:02X}{ab:02X}");

        ScrollViewer::new()
            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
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
                                TextBlock::new().text("Settings").font_size(28.0),
                                self.settings_card(
                                    StackPanel::new()
                                        .spacing(12.0)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .children((
                                            StackPanel::new().spacing(2.0).children((
                                                TextBlock::new().text("Theme").font_size(16.0),
                                                TextBlock::new()
                                                    .text("Follow Windows or force Light / Dark appearance")
                                                    .font_size(12.0)
                                                    .foreground(self.muted_text()),
                                            )),
                                            StackPanel::new()
                                                .orientation(Orientation::Horizontal)
                                                .spacing(8.0)
                                                .children(theme_buttons),
                                        ))
                                        .into(),
                                ),
                                self.settings_card(
                                    StackPanel::new()
                                        .spacing(12.0)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .children((
                                            StackPanel::new().spacing(2.0).children((
                                                TextBlock::new()
                                                    .text("Window material")
                                                    .font_size(16.0),
                                                TextBlock::new()
                                                    .text("Choose Mica, Mica Alt, Acrylic blur, or solid surface")
                                                    .font_size(12.0)
                                                    .foreground(self.muted_text()),
                                            )),
                                            StackPanel::new()
                                                .orientation(Orientation::Horizontal)
                                                .spacing(8.0)
                                                .children(backdrop_buttons),
                                        ))
                                        .into(),
                                ),
                                self.settings_card(
                                    StackPanel::new()
                                        .spacing(12.0)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .children((
                                            Grid::new()
                                                .columns([GridLength::Star(1.0), GridLength::Auto])
                                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                                .children((
                                                    TextBlock::new()
                                                        .text("Accent color")
                                                        .font_size(16.0)
                                                        .grid_column(0),
                                                    TextBlock::new()
                                                        .text(hex)
                                                        .font_size(12.0)
                                                        .foreground(self.muted_text())
                                                        .vertical_alignment(VerticalAlignment::Center)
                                                        .grid_column(1),
                                                )),
                                            StackPanel::new()
                                                .orientation(Orientation::Horizontal)
                                                .spacing(12.0)
                                                .children((
                                                    draw_logo_mark(self.accent_color(), 44.0),
                                                    StackPanel::new()
                                                        .orientation(Orientation::Horizontal)
                                                        .spacing(6.0)
                                                        .vertical_alignment(
                                                            VerticalAlignment::Center,
                                                        )
                                                        .children(preset_buttons),
                                                )),
                                            Grid::new()
                                                .columns([GridLength::Star(1.0); 3])
                                                .column_spacing(16.0)
                                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                                .children((
                                                    Slider::new()
                                                        .header(format!("Red: {ar}"))
                                                        .minimum(0.0)
                                                        .maximum(255.0)
                                                        .horizontal_alignment(
                                                            HorizontalAlignment::Stretch,
                                                        )
                                                        .value(f64::from(ar))
                                                        .grid_column(0)
                                                        .on_value_changed(ctx.callback(|value| {
                                                            Msg::SetAccentChannel {
                                                                channel: 0,
                                                                value,
                                                            }
                                                        })),
                                                    Slider::new()
                                                        .header(format!("Green: {ag}"))
                                                        .minimum(0.0)
                                                        .maximum(255.0)
                                                        .horizontal_alignment(
                                                            HorizontalAlignment::Stretch,
                                                        )
                                                        .value(f64::from(ag))
                                                        .grid_column(1)
                                                        .on_value_changed(ctx.callback(|value| {
                                                            Msg::SetAccentChannel {
                                                                channel: 1,
                                                                value,
                                                            }
                                                        })),
                                                    Slider::new()
                                                        .header(format!("Blue: {ab}"))
                                                        .minimum(0.0)
                                                        .maximum(255.0)
                                                        .horizontal_alignment(
                                                            HorizontalAlignment::Stretch,
                                                        )
                                                        .value(f64::from(ab))
                                                        .grid_column(2)
                                                        .on_value_changed(ctx.callback(|value| {
                                                            Msg::SetAccentChannel {
                                                                channel: 2,
                                                                value,
                                                            }
                                                        })),
                                                )),
                                        ))
                                        .into(),
                                ),
                                self.settings_card(
                                    StackPanel::new()
                                        .spacing(12.0)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .children((
                                            StackPanel::new().spacing(2.0).children((
                                                TextBlock::new()
                                                    .text("Startup & system tray")
                                                    .font_size(16.0),
                                                TextBlock::new()
                                                    .text("Control Windows launch and background tray behavior")
                                                    .font_size(12.0)
                                                    .foreground(self.muted_text()),
                                            )),
                                            ToggleSwitch::new()
                                                .header("Start with Windows")
                                                .on_content("On")
                                                .off_content("Off")
                                                .is_on(self.config.start_with_windows)
                                                .on_toggled(
                                                    ctx.callback(Msg::ToggleStartWithWindows),
                                                ),
                                            ToggleSwitch::new()
                                                .header("Start in background (minimized to tray)")
                                                .on_content("On")
                                                .off_content("Off")
                                                .is_on(self.config.start_in_background)
                                                .on_toggled(
                                                    ctx.callback(Msg::ToggleStartInBackground),
                                                ),
                                            ToggleSwitch::new()
                                                .header("Minimize to tray when closing window")
                                                .on_content("On")
                                                .off_content("Off")
                                                .is_on(self.config.minimize_to_tray)
                                                .on_toggled(
                                                    ctx.callback(Msg::ToggleMinimizeToTray),
                                                ),
                                        ))
                                        .into(),
                                ),
                            )),
                    ),
            )
            .into()
    }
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

        let (audio, virtual_host, dsp, virtual_status, status) = match runtime {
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
            status,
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
            chat_mix: ChatMix::new(config.chat_mix_balance),
            defaults: DefaultEndpointStatus::default(),
            banner_note: None,
            page: Page::Mixer,
            config,
        };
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
                // Adopt background audio runtime once async parallel device attach finishes
                if self.audio.is_none() {
                    let startup_handle = std::sync::Arc::clone(&self.shared.borrow().startup);
                    let taken = startup_handle.lock().ok().and_then(|mut st| {
                        let stage = st.stage.clone();
                        let rt = st.ready_runtime.take();
                        let elapsed = st.started_at.elapsed().as_millis();
                        Some((stage, rt, elapsed))
                    });
                    if let Some((stage, rt, elapsed)) = taken {
                        self.virtual_status = stage;
                        if let Some(rt) = rt {
                            self.audio = rt.audio;
                            self.virtual_host = rt.virtual_host;
                            self.dsp = rt.dsp;
                            self.virtual_status = rt.virtual_status;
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
                                "[startup] ui_adopted_runtime={elapsed} ms ({})",
                                self.virtual_status
                            ));
                        }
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
                    let raw = [
                        bs.master_peak,
                        bs.channel_peaks[0],
                        bs.channel_peaks[1],
                        bs.channel_peaks[2],
                        bs.channel_peaks[3],
                        bs.channel_peaks[4],
                    ];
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
                source,
                x,
                y,
            } => {
                self.drag = Some(DragState {
                    app_key,
                    label,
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
                        self.apply_channel_audio(target);
                        save_config = true;
                    }
                }
            }
            Msg::Navigate(tag) => {
                if let Some(tag) = tag {
                    self.page = match tag.as_str() {
                        "mixer" => Page::Mixer,
                        "game" => Page::Channel(ChannelId::Game),
                        "chat" => Page::Channel(ChannelId::Chat),
                        "media" => Page::Channel(ChannelId::Media),
                        "aux" => Page::Channel(ChannelId::Aux),
                        "mic" => Page::Channel(ChannelId::Mic),
                        "settings" => Page::Settings,
                        _ => self.page,
                    };
                }
            }
            Msg::RefreshAudio => self.refresh_audio(),
            Msg::AutoSetDefaults => {
                if let Some(audio) = self.audio.as_ref() {
                    match audio.set_rustmix_defaults() {
                        Ok(status) => {
                            self.defaults = status;
                            self.banner_note = (!self.defaults.all_configured()).then(|| {
                                "Defaults were not verified as RustMix - Game / RustMix - Mic."
                                    .to_string()
                            });
                        }
                        Err(err) => {
                            self.banner_note = Some(format!("Could not set defaults: {err}"));
                        }
                    }
                }
            }
            Msg::ChannelVolume { id, value } => {
                if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                    #[allow(clippy::cast_possible_truncation)]
                    let vol = (value / 100.0) as f32;
                    state.set_volume(vol);
                    self.config.channel_volumes.insert(id, state.volume());
                }
                self.apply_channel_audio(id);
                save_config = true;
                sync_app = true;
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
            Msg::SetEqBand { id, band, db } => {
                if band < 5 {
                    self.config
                        .playback_pages
                        .entry(id)
                        .or_default()
                        .eq_gains_db[band] = db.clamp(-12.0, 12.0);
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::ResetEq(id) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .eq_gains_db = [0.0; 5];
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
            Page::Settings => self.build_settings_page(ctx),
        };

        let nav = NavigationView::new()
            .pane_display_mode(NavigationViewPaneDisplayMode::Left)
            .is_back_button_visible(NavigationViewBackButtonVisible::Collapsed)
            .is_settings_visible(false)
            .open_pane_length(220.0)
            .pane_title("RustMix")
            .on_selected_tag_changed(
                ctx.callback(|tag: Option<Rc<str>>| Msg::Navigate(tag.map(|t| t.to_string()))),
            )
            .menu_items((
                self.nav_item("mixer", "Mixer", Symbol::Audio, Page::Mixer),
                self.nav_item(
                    "game",
                    "Game",
                    Symbol::Volume,
                    Page::Channel(ChannelId::Game),
                ),
                self.nav_item(
                    "chat",
                    "Chat",
                    Symbol::Message,
                    Page::Channel(ChannelId::Chat),
                ),
                self.nav_item(
                    "media",
                    "Media",
                    Symbol::Play,
                    Page::Channel(ChannelId::Media),
                ),
                self.nav_item("aux", "Aux", Symbol::Filter, Page::Channel(ChannelId::Aux)),
                self.nav_item(
                    "mic",
                    "Mic",
                    Symbol::MusicInfo,
                    Page::Channel(ChannelId::Mic),
                ),
            ))
            .footer_menu_items((self.nav_item(
                "settings",
                "Settings",
                Symbol::Setting,
                Page::Settings,
            ),))
            .content(content);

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
            visuals = visuals.icon(icon_path);
        }
        ctx.window_visuals(visuals);
        ctx.window_frame("RustMix", nav)
    }
}

/// Generate and cache a 32×32 32-bit BGRA `.ico` containing the 3-fader `RustMix`
/// logo tinted by `accent_rgb`, so the window and taskbar icon follow the user's
/// accent color with zero pre-baked PNGs per color.
fn ensure_accent_ico(accent_rgb: [u8; 3]) -> Option<String> {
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
    path.to_str().map(str::to_owned)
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

/// Large 5-band parametric EQ response graph on a `WinUI` 3 `Canvas`.
fn draw_eq_bars(gains: &[f64; 5], enabled: bool, accent: Color) -> View {
    let w = 620.0_f64;
    let h = 160.0_f64;
    let mid_y = h * 0.5;
    let grid_line = Color {
        a: 38,
        r: 160,
        g: 166,
        b: 180,
    };
    let zero_line = Color {
        a: 95,
        r: 180,
        g: 186,
        b: 200,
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
    for frac in [0.1, 0.3, 0.5, 0.7, 0.9] {
        let y = h * frac;
        let is_zero = (frac - 0.5_f64).abs() < 0.01;
        children.push(
            Rectangle::new()
                .width(w)
                .height(if is_zero { 1.5 } else { 1.0 })
                .fill(if is_zero { zero_line } else { grid_line })
                .canvas_left(0.0)
                .canvas_top(y)
                .into(),
        );
    }

    for (i, &db) in gains.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let cx = (i as f64 + 0.5) * (w / 5.0);
        let norm = (db / 12.0).clamp(-1.0, 1.0);
        let node_y = norm.mul_add(-(h * 0.40), mid_y);
        let bar_h = (mid_y - node_y).abs().max(2.0);
        let top = node_y.min(mid_y);
        children.push(
            Rectangle::new()
                .width(2.0)
                .height(h * 0.80)
                .fill(grid_line)
                .canvas_left(cx - 1.0)
                .canvas_top(h * 0.10)
                .into(),
        );
        children.push(
            Rectangle::new()
                .width(26.0)
                .height(bar_h)
                .radius_x(4.0)
                .radius_y(4.0)
                .fill(Color {
                    a: if enabled { 170 } else { 70 },
                    r: color.r,
                    g: color.g,
                    b: color.b,
                })
                .canvas_left(cx - 13.0)
                .canvas_top(top)
                .into(),
        );
        children.push(
            Ellipse::new()
                .width(14.0)
                .height(14.0)
                .fill(Color {
                    a: 255,
                    r: 245,
                    g: 247,
                    b: 250,
                })
                .stroke(color)
                .stroke_thickness(2.5)
                .canvas_left(cx - 7.0)
                .canvas_top(node_y - 7.0)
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
        let inside = rest.trim_end_matches(')').trim();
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
    rev: u64,
}

impl PartialEq for SharedWindowInput {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.shared, &other.shared) && self.rev == other.rev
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

struct TrayFlyout;

#[derive(Clone, Debug)]
enum FlyoutMsg {
    Volume(ChannelId, f64),
    ToggleMute(ChannelId),
    OpenMain,
    Quit,
}

impl Component for TrayFlyout {
    type Input = SharedWindowInput;
    type Message = FlyoutMsg;

    fn create(_input: &SharedWindowInput, _ctx: &ComponentContext<Self>) -> Self {
        Self
    }

    fn update(&mut self, _msg: FlyoutMsg, _ctx: &ComponentContext<Self>) {}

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
        let rows: Vec<View> = channels
            .iter()
            .map(|ch| {
                let id = ch.id;
                let state = states.iter().find(|s| s.id == id);
                let vol_pct = state.map_or(100.0, |s| f64::from(s.volume()) * 100.0);
                let muted = state.is_some_and(|s| s.muted);
                let mute_label = if muted { "Unmute" } else { "Mute" };
                let app_tx_vol = input.app_sender.clone();
                let app_tx_mute = input.app_sender.clone();
                let _ = ctx;
                Grid::new()
                    .columns([
                        GridLength::Pixel(56.0),
                        GridLength::Star(1.0),
                        GridLength::Pixel(38.0),
                        GridLength::Pixel(64.0),
                    ])
                    .column_spacing(8.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        TextBlock::new()
                            .text(ch.label.clone())
                            .font_size(13.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(0),
                        Slider::new()
                            .minimum(0.0)
                            .maximum(100.0)
                            .value(vol_pct)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .vertical_alignment(VerticalAlignment::Center)
                            .on_value_changed(
                                app_tx_vol
                                    .callback(move |value: f64| AppMsg::FlyoutVolume { id, value }),
                            )
                            .grid_column(1),
                        TextBlock::new()
                            .text(format!("{vol_pct:.0}%"))
                            .font_size(11.0)
                            .horizontal_alignment(HorizontalAlignment::Right)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(2),
                        Button::new()
                            .content(mute_label)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .on_click(app_tx_mute.message(AppMsg::FlyoutToggleMute(id)))
                            .grid_column(3),
                    ))
                    .into()
            })
            .collect();

        let header = Grid::new()
            .columns([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
            .column_spacing(10.0)
            .children((
                Border::new()
                    .content(draw_logo_mark(accent, 24.0))
                    .grid_column(0),
                TextBlock::new()
                    .text("RustMix")
                    .font_size(16.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_column(1),
                Button::new()
                    .content("Open")
                    .on_click(input.app_sender.message(AppMsg::OpenMain))
                    .grid_column(2),
            ));

        let footer = Grid::new()
            .columns([GridLength::Star(1.0), GridLength::Auto])
            .children((
                TextBlock::new()
                    .text("Quick mixer")
                    .font_size(11.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_column(0),
                Button::new()
                    .content("Quit")
                    .on_click(input.app_sender.message(AppMsg::Quit))
                    .grid_column(1),
            ));

        let body = Border::new().padding(14.0).min_width(320.0).content(
            StackPanel::new().spacing(10.0).children((
                header,
                StackPanel::new().spacing(8.0).children(rows),
                footer,
            )),
        );

        let backdrop = match config.backdrop {
            BackdropKind::Mica => SystemBackdrop::Mica,
            BackdropKind::MicaAlt => SystemBackdrop::MicaAlt,
            BackdropKind::Acrylic => SystemBackdrop::Acrylic,
            BackdropKind::None => SystemBackdrop::None,
        };
        let theme = match config.effective_theme() {
            ThemeMode::System => WindowTheme::System,
            ThemeMode::Light => WindowTheme::Light,
            ThemeMode::Dark => WindowTheme::Dark,
        };
        let mut visuals = WindowVisuals::new().backdrop(backdrop).theme(theme);
        if let Some(icon_path) = ensure_accent_ico(config.accent_rgb) {
            visuals = visuals.icon(icon_path);
        }
        ctx.window_visuals(visuals);
        ctx.window_frame("RustMix Quick Mixer", body)
    }
}

struct RustMixApp {
    shared: Rc<RefCell<SharedAudio>>,
    app_sender: LocalSender<AppMsg>,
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
                        let t_virt = Instant::now();
                        match start_virtual_host_with_prefs(&render, &capture, pref_out, pref_mic) {
                            Ok((host, controls)) => {
                                let virt_ms = t_virt.elapsed().as_millis();
                                let count = host.attached_ports().len();
                                let msg = format!(
                                    "Virtual devices: {count}/5 attached ({virt_ms} ms)"
                                );
                                log_line(&format!(
                                    "[startup] usbip_attach_and_bridge={virt_ms} ms ({count}/5 attached)"
                                ));
                                let ctrl = host.controls();
                                ctrl.set_chatmix_balance(config_bg.chat_mix_balance);
                                for st in &states_bg {
                                    match st.id {
                                        ChannelId::Master => {
                                            ctrl.set_master_gain(st.volume());
                                            ctrl.set_master_mute(st.muted);
                                        }
                                        _ => {
                                            if let Some(rv) = to_virtual_channel(st.id) {
                                                ctrl.set_channel_gain(rv, st.volume());
                                                ctrl.set_channel_mute(rv, st.muted);
                                            }
                                        }
                                    }
                                }
                                for id in [
                                    ChannelId::Game,
                                    ChannelId::Chat,
                                    ChannelId::Media,
                                    ChannelId::Aux,
                                ] {
                                    apply_channel_dsp(&controls, &config_bg, id);
                                }
                                if let Ok(mut mcfg) = controls.mic_config.lock() {
                                    if let Some(st) =
                                        states_bg.iter().find(|s| s.id == ChannelId::Mic)
                                    {
                                        mcfg.muted = st.muted;
                                    }
                                    let nc_on = config_bg.mic_page.ai_nc_enabled;
                                    #[allow(clippy::cast_possible_truncation)]
                                    let nc_strength =
                                        config_bg.mic_page.ai_nc_strength.clamp(0.0, 1.0) as f32;
                                    mcfg.noise_cancellation.enabled = nc_on;
                                    mcfg.noise_cancellation.intensity = nc_strength;
                                    mcfg.background_reduction.enabled = nc_on;
                                    mcfg.background_reduction.amount = nc_strength;
                                    mcfg.impact_reduction.enabled = nc_on;
                                    mcfg.impact_reduction.amount = nc_strength;
                                    mcfg.noise_gate.enabled = config_bg.mic_page.gate_enabled;
                                    mcfg.noise_gate.auto_threshold = false;
                                    #[allow(clippy::cast_possible_truncation)]
                                    {
                                        mcfg.noise_gate.threshold_db = config_bg
                                            .mic_page
                                            .gate_threshold_db
                                            .clamp(-80.0, -20.0)
                                            as f32;
                                    }
                                    mcfg.noise_gate.range_db = -80.0;
                                    mcfg.noise_gate.hold_ms = 80.0;
                                    mcfg.noise_gate.release_ms = 90.0;
                                    mcfg.compressor.enabled = config_bg.mic_page.compressor_enabled;
                                    #[allow(clippy::cast_possible_truncation)]
                                    let comp_lvl =
                                        config_bg.mic_page.compressor_level.clamp(0.0, 1.0) as f32;
                                    mcfg.compressor.ratio = comp_lvl.mul_add(11.0, 1.0);
                                    mcfg.compressor.threshold_db = comp_lvl.mul_add(-32.0, -6.0);
                                    mcfg.compressor.makeup_gain_db = 0.0;
                                }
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
            rev: 0,
            last_tray_activate: None,
        }
    }

    fn update(&mut self, msg: AppMsg, context: &ApplicationContext<Self>) {
        match msg {
            AppMsg::TrayActivate(_point) => {
                let now = Instant::now();
                let is_double = self
                    .last_tray_activate
                    .is_some_and(|prev| now.duration_since(prev) <= Duration::from_millis(450));
                self.last_tray_activate = Some(now);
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
                let vol = (value / 100.0).clamp(0.0, 1.0) as f32;
                let mut shared = self.shared.borrow_mut();
                if let Some(state) = shared.states.iter_mut().find(|s| s.id == id) {
                    state.set_volume(vol);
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
                    shared.pending_flyout_changes.push((id, Some(vol), None));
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
