#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[path = "../../rustmix/src/virtual_bridge.rs"]
mod virtual_bridge;

use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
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
use virtual_bridge::{DspHookControls, is_virtual_device, start_virtual_host_with_prefs};
use windows_reactor::{
    App, Border, Button, Canvas, Color, ComboBox, Component, ComponentContext, Ellipse, Grid,
    GridLength, HorizontalAlignment, NavigationView, NavigationViewBackButtonVisible,
    NavigationViewItem, NavigationViewPaneDisplayMode, Orientation, PointerEventInfo, Rectangle,
    ScrollViewer, Slider, StackPanel, Symbol, SystemBackdrop, TextBlock, ToggleSwitch,
    VerticalAlignment, View, ViewContext, WindowTheme, WindowVisuals,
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

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ChannelPageState {
    eq_enabled: bool,
    eq_gains_db: [f64; 5],
    spatial_enabled: bool,
    spatial_headphones: bool,
    spatial_immersion: f64,
    spatial_distance: f64,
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
            gate_threshold_db: -48.0,
            compressor_enabled: false,
            compressor_level: 0.35,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WinUiConfig {
    dark_mode: bool,
    accent_rgb: [u8; 3],
    #[serde(default)]
    selected_devices: HashMap<ChannelId, String>,
    #[serde(default)]
    assignments: HashMap<String, ChannelId>,
    #[serde(default)]
    playback_pages: HashMap<ChannelId, ChannelPageState>,
    #[serde(default)]
    mic_page: MicPageState,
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
            accent_rgb: DEFAULT_ACCENT,
            selected_devices: HashMap::new(),
            assignments: HashMap::new(),
            playback_pages,
            mic_page: MicPageState::default(),
        }
    }
}

impl WinUiConfig {
    fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        base.join("RustMix").join("winui_config.json")
    }

    fn load() -> Self {
        fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }
}

const SESSION_HOLD_SECS: u64 = 3;
const TICK_MS: u64 = 80;
const SESSION_POLL_EVERY_TICKS: u64 = 25;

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
    SetAccent([u8; 3]),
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
    SetBoostDb(ChannelId, f64),
    ToggleSmartVol(ChannelId, bool),
    SetSmartVolLevel(ChannelId, f64),
    ToggleAiNc(bool),
    SetAiNcStrength(f64),
    ToggleGate(bool),
    SetGateThreshold(f64),
    ToggleCompressor(bool),
    SetCompressorLevel(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Mixer,
    Channel(ChannelId),
    Settings,
}

struct RustMixWinUi {
    audio: Option<WasapiThread>,
    virtual_host: Option<VirtualAudioHost>,
    dsp: Option<DspHookControls>,
    virtual_status: String,
    status: String,
    channels: Vec<Channel>,
    states: Vec<ChannelState>,
    devices: Vec<AudioDevice>,
    capture_devices: Vec<AudioDevice>,
    selected_device_idx: HashMap<ChannelId, usize>,
    sessions: Vec<AudioSession>,
    session_hold: HashMap<String, (AudioSession, Instant)>,
    assignments: HashMap<String, ChannelId>,
    routed_pids: HashMap<u32, ChannelId>,
    mic_waveform: Vec<f32>,
    mic_meters: MicMeters,
    tick_count: u64,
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
                        log_line(&format!("Routed app=\"{app_key}\" pid={pid} -> \"{ep}\" ok"));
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

    fn sync_channel_dsp(&self, id: ChannelId) {
        let (Some(dsp), Some(idx)) = (self.dsp.as_ref(), channel_dsp_index(id)) else {
            return;
        };
        let page = self
            .config
            .playback_pages
            .get(&id)
            .cloned()
            .unwrap_or_default();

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
                fx.volume_boost.enabled = page.boost_db > 0.05;
                fx.volume_boost.set_gain_db(page.boost_db as f32);
                fx.smart_volume.enabled = page.smart_vol_enabled;
                fx.smart_volume.set_amount(page.smart_vol_level as f32);
            }
            effects[idx] = fx;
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
        let playback_names: Vec<String> = self
            .devices
            .iter()
            .map(|d| compact_device_name(&d.name).to_string())
            .collect();
        let capture_names: Vec<String> = self
            .capture_devices
            .iter()
            .map(|d| compact_device_name(&d.name).to_string())
            .collect();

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
                                Slider::new()
                                    .orientation(Orientation::Vertical)
                                    .minimum(0.0)
                                    .maximum(100.0)
                                    .height(260.0)
                                    .horizontal_alignment(HorizontalAlignment::Center)
                                    .vertical_alignment(VerticalAlignment::Center)
                                    .value(f64::from(state.volume()) * 100.0)
                                    .grid_row(2)
                                    .on_value_changed(ctx.callback(move |value| {
                                        Msg::ChannelVolume { id: ch_id, value }
                                    })),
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
                            .horizontal_alignment(HorizontalAlignment::Center),
                        Slider::new()
                            .orientation(Orientation::Vertical)
                            .minimum(-12.0)
                            .maximum(12.0)
                            .step_frequency(0.5)
                            .height(128.0)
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
                        .columns([GridLength::Auto, GridLength::Star(1.0)])
                        .column_spacing(20.0)
                        .children((
                            Border::new()
                                .background(self.subtle_surface())
                                .corner_radius(8.0)
                                .padding(12.0)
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
                                        .on_toggled(
                                            ctx.callback(move |v| Msg::SetSpatialHeadphones(id, v)),
                                        ),
                                    Slider::new()
                                        .header("Performance ↔ Immersion")
                                        .minimum(0.0)
                                        .maximum(1.0)
                                        .step_frequency(0.01)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .value(page.spatial_immersion)
                                        .on_value_changed(
                                            ctx.callback(move |v| Msg::SetSpatialImmersion(id, v)),
                                        ),
                                    Slider::new()
                                        .header(format!("Distance: {:.0}", page.spatial_distance))
                                        .minimum(0.0)
                                        .maximum(100.0)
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
                    TextBlock::new().text("Volume boost").font_size(16.0),
                    TextBlock::new()
                        .text("Extra clean gain above 0 dB for quiet sources")
                        .font_size(12.0)
                        .foreground(self.muted_text()),
                    Slider::new()
                        .header(format!("Gain: {:.1} dB", page.boost_db))
                        .minimum(0.0)
                        .maximum(12.0)
                        .step_frequency(0.5)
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
                        .children((
                            StackPanel::new().spacing(2.0).grid_column(0).children((
                                TextBlock::new().text("Smart volume").font_size(16.0),
                                TextBlock::new()
                                    .text("Smooth sudden loudness spikes automatically")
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
                        .header(format!("Strength: {:.0}%", mic.ai_nc_strength * 100.0))
                        .minimum(0.0)
                        .maximum(1.0)
                        .step_frequency(0.01)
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
                        .header(format!("Threshold: {:.0} dB", mic.gate_threshold_db))
                        .minimum(-80.0)
                        .maximum(-10.0)
                        .horizontal_alignment(HorizontalAlignment::Stretch)
                        .value(mic.gate_threshold_db)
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
                        .header(format!("Level: {:.0}%", mic.compressor_level * 100.0))
                        .minimum(0.0)
                        .maximum(1.0)
                        .step_frequency(0.01)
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

        ScrollViewer::new()
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(
                Border::new()
                    .padding(24.0)
                    .max_width(920.0)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .content(
                        StackPanel::new()
                            .spacing(16.0)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .children((
                                TextBlock::new().text("Settings").font_size(28.0),
                                self.settings_card(
                                    Grid::new()
                                        .columns([GridLength::Star(1.0), GridLength::Auto])
                                        .children((
                                            StackPanel::new()
                                                .spacing(2.0)
                                                .grid_column(0)
                                                .children((
                                                    TextBlock::new()
                                                        .text("Appearance")
                                                        .font_size(16.0),
                                                    TextBlock::new()
                                                        .text("Switch between Windows dark and light Mica themes")
                                                        .font_size(12.0)
                                                        .foreground(self.muted_text()),
                                                )),
                                            ToggleSwitch::new()
                                                .on_content("Dark")
                                                .off_content("Light")
                                                .is_on(self.config.dark_mode)
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .on_toggled(ctx.callback(Msg::ToggleDarkMode))
                                                .grid_column(1),
                                        ))
                                        .into(),
                                ),
                                self.settings_card(
                                    StackPanel::new()
                                        .spacing(12.0)
                                        .horizontal_alignment(HorizontalAlignment::Stretch)
                                        .children((
                                            TextBlock::new().text("Accent color").font_size(16.0),
                                            StackPanel::new()
                                                .orientation(Orientation::Horizontal)
                                                .spacing(16.0)
                                                .children((
                                                    draw_logo_mark(self.accent_color(), 44.0),
                                                    StackPanel::new()
                                                        .orientation(Orientation::Horizontal)
                                                        .spacing(8.0)
                                                        .vertical_alignment(
                                                            VerticalAlignment::Center,
                                                        )
                                                        .children(preset_buttons),
                                                )),
                                        ))
                                        .into(),
                                ),
                            )),
                    ),
            )
            .into()
    }
}

impl Component for RustMixWinUi {
    type Input = ();
    type Message = Msg;

    fn create(_input: &(), context: &ComponentContext<Self>) -> Self {
        log_line("RustMix WinUI 3 starting");
        let channels = Channel::defaults();
        let states = channels.iter().map(|c| ChannelState::new(c.id)).collect();
        let (audio, status_text) = match WasapiThread::spawn() {
            Ok(thread) => (Some(thread), "WASAPI live".to_string()),
            Err(err) => (None, format!("Audio unavailable: {err}")),
        };
        let config = WinUiConfig::load();

        let (virtual_host, dsp, virtual_status) = if let Some(ref thread) = audio {
            let render = thread.list_devices().unwrap_or_default();
            let capture = thread.list_capture_devices().unwrap_or_default();
            let pref_out = config
                .selected_devices
                .get(&ChannelId::Master)
                .or_else(|| config.selected_devices.get(&ChannelId::Game))
                .map(String::as_str);
            let pref_mic = config
                .selected_devices
                .get(&ChannelId::Mic)
                .map(String::as_str);
            match start_virtual_host_with_prefs(&render, &capture, pref_out, pref_mic) {
                Ok((host, controls)) => {
                    let count = host.attached_ports().len();
                    let msg = format!("Virtual devices: {count}/5 attached");
                    log_line(&msg);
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

        let mut app = Self {
            audio,
            virtual_host,
            dsp,
            virtual_status,
            status: status_text,
            channels,
            states,
            devices: Vec::new(),
            capture_devices: Vec::new(),
            selected_device_idx: HashMap::new(),
            sessions: Vec::new(),
            session_hold: HashMap::new(),
            assignments: HashMap::new(),
            routed_pids: HashMap::new(),
            mic_waveform: vec![0.0; 64],
            mic_meters: MicMeters::default(),
            tick_count: 0,
            drag: None,
            chat_mix: ChatMix::default(),
            defaults: DefaultEndpointStatus::default(),
            banner_note: None,
            page: Page::Mixer,
            config,
        };
        app.sync_all_dsp();
        app.refresh_audio();
        context.spawn_background(|token| {
            std::thread::sleep(Duration::from_millis(TICK_MS));
            let _ = token;
            Msg::Tick
        });
        app
    }

    #[allow(clippy::too_many_lines)]
    fn update(&mut self, msg: Msg, context: &ComponentContext<Self>) {
        let mut save_config = false;
        match msg {
            Msg::Noop => {}
            Msg::Tick => {
                self.tick_count = self.tick_count.wrapping_add(1);
                if let Some(dsp) = self.dsp.as_ref()
                    && self.page == Page::Channel(ChannelId::Mic)
                {
                    self.mic_waveform = dsp.snapshot_waveform();
                    self.mic_meters = dsp.snapshot_mic_meters();
                }
                if self.tick_count.is_multiple_of(SESSION_POLL_EVERY_TICKS) && self.drag.is_none() {
                    self.refresh_sessions_only();
                }
                context.spawn_background(|token| {
                    std::thread::sleep(Duration::from_millis(TICK_MS));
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
                    state.set_volume((value / 100.0) as f32);
                }
                self.apply_channel_audio(id);
            }
            Msg::ToggleMute(id) => {
                if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                    state.muted = !state.muted;
                }
                self.apply_channel_audio(id);
            }
            Msg::SetChatMix(value) => {
                #[allow(clippy::cast_possible_truncation)]
                {
                    self.chat_mix = ChatMix::new(value as f32);
                }
                if let Some(host) = self.virtual_host.as_ref() {
                    host.controls().set_chatmix_balance(self.chat_mix.balance());
                }
                self.apply_channel_audio(ChannelId::Game);
                self.apply_channel_audio(ChannelId::Chat);
            }
            Msg::ToggleDarkMode(on) => {
                self.config.dark_mode = on;
                save_config = true;
            }
            Msg::SetAccent(rgb) => {
                self.config.accent_rgb = rgb;
                save_config = true;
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
            self.config.save();
        }
    }

    fn view(&self, _input: &(), ctx: &mut ViewContext<Self>) -> View {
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

        ctx.window_visuals(WindowVisuals::new().backdrop(SystemBackdrop::Mica).theme(
            if self.config.dark_mode {
                WindowTheme::Dark
            } else {
                WindowTheme::Light
            },
        ));
        ctx.window_frame("RustMix", nav)
    }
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

fn main() {
    if let Err(err) = App::run_component::<RustMixWinUi>(()) {
        log_line(&format!("WinUI 3 app failed: {err:?}"));
    }
}
