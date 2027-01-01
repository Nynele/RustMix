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

mod dev_bar;
mod device_manager;
mod theme;
mod updater;
#[path = "../../rustmix/src/virtual_bridge.rs"]
mod virtual_bridge;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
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
use rustmix_dsp::MicMeters;
use rustmix_virtual::{BridgeControlsState, RustMixChannel, VirtualAudioHost};
use serde::{Deserialize, Serialize};
use virtual_bridge::{
    DspHookControls, is_virtual_device, start_virtual_host_deferred_with_controls,
};
use windows_reactor::{
    App, Application, ApplicationContext, ApplicationView, ApplicationViewContext, Border, Button,
    Canvas, Color, Component, ComponentContext, CornerRadius, Ellipse, FontIcon, Grid, GridLength,
    HorizontalAlignment, Image, InputModifiers, InputSystemCursorShape, Key, KeyEventInfo, Line,
    LocalSender, Orientation, PointerEventInfo, Rectangle, RoutedCallback, ScreenPoint,
    ScrollBarVisibility, ScrollViewer, Slider, StackPanel, SystemBackdrop, TextAlignment,
    TextBlock, TextBox, TextWrapping, TitleBar, VerticalAlignment, View, ViewContext, VirtualKey,
    WindowTheme, WindowTitleBarHeight, WindowVisuals,
};

const DEFAULT_ACCENT: [u8; 3] = [245, 148, 66];
/// Keep the Guide entry hidden until the hover-based setup guide (PR #32) is finished and approved.
const SHOW_GUIDE_NAV: bool = false;
const ACCENT_PRESETS: [(&str, [u8; 3]); 6] = [
    ("Rust", [245, 148, 66]),
    ("Blue", [0, 120, 212]),
    ("Green", [56, 178, 104]),
    ("Purple", [152, 102, 238]),
    ("Pink", [224, 82, 154]),
    ("Teal", [0, 168, 162]),
];
const EQ_LABELS: [&str; 5] = ["80 Hz", "260 Hz", "1 kHz", "4 kHz", "12 kHz"];
const EQ_PRESETS: [(&str, [f64; 5]); 6] = [
    ("Flat", [0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Bass Boost", [7.0, 4.5, 0.5, -0.5, 0.0]),
    ("Vocal Clarity", [-2.0, 1.5, 4.5, 3.0, 1.0]),
    ("FPS Footsteps", [-3.0, 0.0, 3.5, 5.5, 2.5]),
    ("Warm", [3.5, 2.5, 0.5, -1.5, -2.5]),
    ("Bright", [-1.0, -0.5, 1.0, 3.5, 5.5]),
];

fn log_line(msg: &str) {
    let path = dev_bar::log_file_path();
    if let Some(dir) = path.parent()
        && fs::create_dir_all(dir).is_err()
    {
        return;
    }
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
    /// Active built-in theme id (`""` / `"fluent"` = default, `"material3-expressive"`, or custom `.css` stem).
    #[serde(default)]
    theme_id: String,
    /// Preserve unknown config keys across builds/updates.
    #[serde(flatten)]
    extra: HashMap<String, serde_json::Value>,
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
            theme_id: String::new(),
            extra: HashMap::new(),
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
            .or_else(|| std::env::var_os("LOCALAPPDATA"))
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map_or_else(std::env::temp_dir, PathBuf::from);
        base.join("RustMix").join("winui_config.json")
    }

    fn legacy_paths() -> Vec<PathBuf> {
        let primary = Self::path();
        let mut paths = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let p = PathBuf::from(local)
                .join("RustMix")
                .join("winui_config.json");
            if p != primary {
                paths.push(p);
            }
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let p = dir.join("winui_config.json");
            if p != primary && !paths.contains(&p) {
                paths.push(p);
            }
        }
        paths
    }

    fn load() -> Self {
        let path = Self::path();
        let source_raw = fs::read_to_string(&path).ok().or_else(|| {
            Self::legacy_paths().into_iter().find_map(|legacy| {
                let raw = fs::read_to_string(&legacy).ok()?;
                if !serde_json::from_str::<serde_json::Value>(&raw).is_ok_and(|val| val.is_object())
                {
                    log_line(&format!(
                        "[config] skipped malformed or non-object legacy config {}",
                        legacy.display()
                    ));
                    return None;
                }
                log_line(&format!(
                    "[config] migrated legacy winui_config from {}",
                    legacy.display()
                ));
                Some(raw)
            })
        });
        let has_embedded_dm = source_raw.as_deref().is_some_and(|raw| {
            serde_json::from_str::<serde_json::Value>(raw)
                .ok()
                .and_then(|val| val.get("device_manager").map(serde_json::Value::is_object))
                .unwrap_or(false)
        });
        let mut cfg = match source_raw {
            Some(raw) => serde_json::from_str::<Self>(&raw).unwrap_or_else(|err| {
                log_line(&format!(
                    "Config parse failed ({err}); preserving backup and rescuing device settings"
                ));
                let _ = fs::copy(&path, path.with_extension("json.bak"));
                let mut rescued = Self::default();
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                    if let Some(dm_val) = val.get("device_manager")
                        && let Ok(dm) = serde_json::from_value::<
                            device_manager::DeviceManagerState,
                        >(dm_val.clone())
                    {
                        rescued.device_manager = dm;
                    }
                    if let Some(sel_val) = val.get("selected_devices")
                        && let Ok(sel) =
                            serde_json::from_value::<HashMap<ChannelId, String>>(sel_val.clone())
                    {
                        rescued.selected_devices = sel;
                    }
                }
                rescued
            }),
            None => Self::default(),
        };
        // Always load/migrate dedicated stable Device Manager file outside install dir so
        // schema changes in unrelated UI settings can never wipe priorities or exclusions.
        let dm_path = device_manager::DeviceManagerState::stable_path();
        let dm_legacy = device_manager::DeviceManagerState::legacy_paths();
        let embedded = has_embedded_dm.then_some(&cfg.device_manager);
        cfg.device_manager =
            device_manager::DeviceManagerState::load_with_migration(&dm_path, &dm_legacy, embedded);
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
        cfg
    }

    fn save(&self) -> bool {
        let mut snapshot = self.clone();
        snapshot.device_manager.revision = device_manager::DeviceManagerState::next_revision();

        let path = Self::path();
        let cfg_result = (|| -> std::io::Result<()> {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let json = serde_json::to_string_pretty(&snapshot)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            let tmp = path.with_extension("json.tmp");
            let write_result = (|| -> std::io::Result<()> {
                use std::io::Write;
                let mut f = fs::File::create(&tmp)?;
                f.write_all(json.as_bytes())?;
                f.sync_all()?;
                drop(f);
                fs::rename(&tmp, &path)?;
                Ok(())
            })();
            if let Err(err) = write_result {
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }
            Ok(())
        })();
        let mut ok = true;
        if let Err(err) = cfg_result {
            log_line(&format!("Config save failed ({err}); retaining dirty flag"));
            mark_config_dirty();
            ok = false;
        }
        if let Err(err) = snapshot.device_manager.save_stable() {
            log_line(&format!(
                "Device Manager stable save failed ({err}); retaining dirty flag"
            ));
            mark_config_dirty();
            ok = false;
        }
        ok
    }

    fn capture_states(&mut self, states: &[ChannelState]) {
        for st in states {
            let live = st.volume();
            let entry = self.channel_volumes.entry(st.id).or_insert(live);
            // Preserve >100% boost values when ChannelState::volume() is clamped at 1.0.
            if !(*entry > 1.0 && live >= 0.995) {
                *entry = live;
            }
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

/// Active pointer drag state for the shared `build_accent_slider` control.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SliderDragState {
    slider_id: u64,
    pointer_id: u32,
}

/// Stable identifier for a slider across re-renders while its label readout updates.
fn slider_drag_id(header: &str, min: f64, max: f64, track_w: f64) -> u64 {
    let prefix = header.split([':', '·']).next().unwrap_or(header).trim();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in prefix.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    for word in [min.to_bits(), max.to_bits(), track_w.to_bits()] {
        for byte in word.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// Maps an element-local pointer X position (DIPs) to a clamped slider value.
fn slider_x_to_value(x: f64, track_w: f64, min: f64, max: f64) -> f64 {
    let range = (max - min).max(1e-6);
    let frac = (x / track_w.max(1.0)).clamp(0.0, 1.0);
    min + frac * range
}

/// Computes the next slider value for keyboard navigation, returning `None` for unhandled keys.
fn slider_key_step(
    key: VirtualKey,
    modifiers: InputModifiers,
    value: f64,
    min: f64,
    max: f64,
) -> Option<f64> {
    let range = (max - min).max(1e-6);
    let step = if modifiers.contains(InputModifiers::SHIFT) {
        range * 0.01
    } else {
        range * 0.05
    };
    let big_step = range * 0.1;
    let next = match key {
        VirtualKey::LEFT | VirtualKey::DOWN => value - step,
        VirtualKey::RIGHT | VirtualKey::UP => value + step,
        VirtualKey::PAGE_DOWN => value - big_step,
        VirtualKey::PAGE_UP => value + big_step,
        VirtualKey::HOME => min,
        VirtualKey::END => max,
        _ => return None,
    };
    Some(next.clamp(min, max))
}

fn slider_clear_drag(slot: &mut Option<SliderDragState>, generation: &Cell<u64>) {
    if slot.take().is_some() {
        generation.set(generation.get().wrapping_add(1));
    }
}

/// Active pointer drag state for Mixer vertical volume faders.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FaderDragState {
    channel: ChannelId,
    pointer_id: u32,
}

/// Only primary (left) pointer presses start a Mixer fader drag.
const fn should_start_fader_drag(right_pressed: bool, middle_pressed: bool) -> bool {
    !right_pressed && !middle_pressed
}

/// Returns `true` when an event belongs to the currently captured fader drag.
fn fader_drag_matches(active: Option<FaderDragState>, channel: ChannelId, pointer_id: u32) -> bool {
    active
        == Some(FaderDragState {
            channel,
            pointer_id,
        })
}

fn fader_clear_drag(slot: &mut Option<FaderDragState>, generation: &Cell<u64>) {
    if slot.take().is_some() {
        generation.set(generation.get().wrapping_add(1));
    }
}

fn slider_pointer_pressed(
    slot: &mut Option<SliderDragState>,
    generation: &Cell<u64>,
    slider_id: u64,
    pointer_id: u32,
    enabled: bool,
    is_right_button_pressed: bool,
    is_middle_button_pressed: bool,
) -> bool {
    if !enabled || is_right_button_pressed || is_middle_button_pressed {
        if !enabled && slot.is_some_and(|d| d.slider_id == slider_id) {
            slider_clear_drag(slot, generation);
        }
        return false;
    }
    *slot = Some(SliderDragState {
        slider_id,
        pointer_id,
    });
    generation.set(generation.get().wrapping_add(1));
    true
}

fn apply_channel_volume_to_shared(
    shared_config: &mut WinUiConfig,
    shared_states: &mut [ChannelState],
    channel: ChannelId,
    volume: f32,
) {
    let vol = volume.clamp(0.0, 1.5);
    shared_config.channel_volumes.insert(channel, vol);
    if let Some(state) = shared_states.iter_mut().find(|s| s.id == channel) {
        state.set_volume(vol.min(1.0));
    }
}

fn fader_pointer_pressed(
    slot: &mut Option<FaderDragState>,
    generation: &Cell<u64>,
    channel: ChannelId,
    pointer_id: u32,
    right_pressed: bool,
    middle_pressed: bool,
) -> bool {
    if !should_start_fader_drag(right_pressed, middle_pressed) || slot.is_some() {
        return false;
    }
    *slot = Some(FaderDragState {
        channel,
        pointer_id,
    });
    generation.set(generation.get().wrapping_add(1));
    true
}

fn slider_pointer_moved(
    slot: &mut Option<SliderDragState>,
    generation: &Cell<u64>,
    slider_id: u64,
    pointer_id: u32,
    enabled: bool,
    is_left_button_pressed: bool,
) -> bool {
    if *slot
        != Some(SliderDragState {
            slider_id,
            pointer_id,
        })
    {
        return false;
    }
    if !enabled || !is_left_button_pressed {
        slider_clear_drag(slot, generation);
        return false;
    }
    true
}

fn slider_pointer_released(
    slot: &mut Option<SliderDragState>,
    generation: &Cell<u64>,
    slider_id: u64,
    pointer_id: u32,
    enabled: bool,
) -> bool {
    if *slot
        == Some(SliderDragState {
            slider_id,
            pointer_id,
        })
    {
        slider_clear_drag(slot, generation);
        return enabled;
    }
    false
}

/// Clears `slot` on queued `PointerCaptureLost` / `PointerCanceled` only if it
/// still belongs to the same slider and gesture generation that queued the event.
fn slider_pointer_interrupted(
    slot: &mut Option<SliderDragState>,
    generation: &Cell<u64>,
    slider_id: u64,
    expected_gen: u64,
) -> bool {
    if slot.is_some_and(|d| d.slider_id == slider_id) && generation.get() == expected_gen {
        slider_clear_drag(slot, generation);
        return true;
    }
    false
}

fn fader_pointer_moved(
    slot: &mut Option<FaderDragState>,
    generation: &Cell<u64>,
    channel: ChannelId,
    pointer_id: u32,
    left_pressed: bool,
) -> (bool, bool) {
    if !fader_drag_matches(*slot, channel, pointer_id) {
        return (false, false);
    }
    if !left_pressed {
        fader_clear_drag(slot, generation);
        return (false, true);
    }
    (true, false)
}

fn fader_pointer_released(
    slot: &mut Option<FaderDragState>,
    generation: &Cell<u64>,
    channel: ChannelId,
    pointer_id: u32,
) -> bool {
    if fader_drag_matches(*slot, channel, pointer_id) {
        fader_clear_drag(slot, generation);
        return true;
    }
    false
}

#[cfg(test)]
mod slider_tests {
    use super::*;

    #[test]
    fn slider_x_to_value_clamps_outside_track_bounds() {
        assert!((slider_x_to_value(-50.0, 340.0, 0.0, 100.0) - 0.0).abs() < 1e-9);
        assert!((slider_x_to_value(0.0, 340.0, 0.0, 100.0) - 0.0).abs() < 1e-9);
        assert!((slider_x_to_value(170.0, 340.0, 0.0, 100.0) - 50.0).abs() < 1e-9);
        assert!((slider_x_to_value(340.0, 340.0, 0.0, 100.0) - 100.0).abs() < 1e-9);
        assert!((slider_x_to_value(600.0, 340.0, 0.0, 100.0) - 100.0).abs() < 1e-9);
        // Negative range (Noise gate threshold -80..-20 dB)
        assert!((slider_x_to_value(0.0, 490.0, -80.0, -20.0) - (-80.0)).abs() < 1e-9);
        assert!((slider_x_to_value(245.0, 490.0, -80.0, -20.0) - (-50.0)).abs() < 1e-9);
        assert!((slider_x_to_value(999.0, 490.0, -80.0, -20.0) - (-20.0)).abs() < 1e-9);
        // Zero-width track stays safe
        assert!((slider_x_to_value(10.0, 0.0, 0.0, 12.0) - 12.0).abs() < 1e-9);
    }

    #[test]
    fn slider_drag_id_is_stable_across_value_updates_and_distinct_by_range() {
        let a1 = slider_drag_id("Distance:  20", 0.0, 100.0, 340.0);
        let a2 = slider_drag_id("Distance:  85", 0.0, 100.0, 340.0);
        assert_eq!(a1, a2);

        let eq_gain = slider_drag_id("Gain  ·  +1.5 dB", -12.0, 12.0, 220.0);
        let eq_gain_moved = slider_drag_id("Gain  ·  -3.0 dB", -12.0, 12.0, 220.0);
        let boost_gain = slider_drag_id("Gain:  3.0 dB", 0.0, 12.0, 420.0);
        assert_eq!(eq_gain, eq_gain_moved);
        assert_ne!(eq_gain, boost_gain);
    }

    #[test]
    fn slider_key_step_handles_arrows_shift_pages_home_end_and_clamping() {
        let none = InputModifiers::NONE;
        let shift = InputModifiers::SHIFT;
        assert_eq!(
            slider_key_step(VirtualKey::RIGHT, none, 50.0, 0.0, 100.0),
            Some(55.0)
        );
        assert_eq!(
            slider_key_step(VirtualKey::UP, none, 50.0, 0.0, 100.0),
            Some(55.0)
        );
        assert_eq!(
            slider_key_step(VirtualKey::LEFT, none, 50.0, 0.0, 100.0),
            Some(45.0)
        );
        assert_eq!(
            slider_key_step(VirtualKey::DOWN, shift, 50.0, 0.0, 100.0),
            Some(49.0)
        );
        assert_eq!(
            slider_key_step(VirtualKey::PAGE_UP, none, 95.0, 0.0, 100.0),
            Some(100.0)
        );
        assert_eq!(
            slider_key_step(VirtualKey::PAGE_DOWN, none, 5.0, 0.0, 100.0),
            Some(0.0)
        );
        assert_eq!(
            slider_key_step(VirtualKey::HOME, none, 50.0, -80.0, -20.0),
            Some(-80.0)
        );
        assert_eq!(
            slider_key_step(VirtualKey::END, none, 50.0, -80.0, -20.0),
            Some(-20.0)
        );
        assert_eq!(
            slider_key_step(VirtualKey::TAB, none, 50.0, 0.0, 100.0),
            None
        );
    }

    #[test]
    fn slider_pointer_transitions_skip_idle_hover_and_commit_release() {
        let id = slider_drag_id("Distance: 20", 0.0, 100.0, 340.0);
        let other_id = slider_drag_id("Gain: 3.0 dB", 0.0, 12.0, 420.0);
        let mut slot = None;
        let generation = Cell::new(0);

        // Idle hover over the track does not trigger an update.
        assert!(!slider_pointer_moved(
            &mut slot,
            &generation,
            id,
            1,
            true,
            false
        ));
        assert!(!slider_pointer_moved(
            &mut slot,
            &generation,
            id,
            1,
            true,
            true
        ));
        assert_eq!(slot, None);

        // Right/middle presses do not start a drag.
        assert!(!slider_pointer_pressed(
            &mut slot,
            &generation,
            id,
            1,
            true,
            true,
            false
        ));
        assert!(!slider_pointer_pressed(
            &mut slot,
            &generation,
            id,
            1,
            true,
            false,
            true
        ));
        assert_eq!(slot, None);

        // Valid press starts drag; matching move updates; other slider/pointer ignored.
        assert!(slider_pointer_pressed(
            &mut slot,
            &generation,
            id,
            7,
            true,
            false,
            false
        ));
        assert_eq!(
            slot,
            Some(SliderDragState {
                slider_id: id,
                pointer_id: 7,
            })
        );
        assert!(!slider_pointer_moved(
            &mut slot,
            &generation,
            other_id,
            7,
            true,
            true
        ));
        assert!(!slider_pointer_moved(
            &mut slot,
            &generation,
            id,
            8,
            true,
            true
        ));
        assert!(slider_pointer_moved(
            &mut slot,
            &generation,
            id,
            7,
            true,
            true
        ));

        // Release clears state and commits the final value; duplicate release is ignored.
        assert!(slider_pointer_released(&mut slot, &generation, id, 7, true));
        assert_eq!(slot, None);
        assert!(!slider_pointer_released(
            &mut slot,
            &generation,
            id,
            7,
            true
        ));

        // Move after button was released clears stale state without emitting an update.
        assert!(slider_pointer_pressed(
            &mut slot,
            &generation,
            id,
            7,
            true,
            false,
            false
        ));
        assert!(!slider_pointer_moved(
            &mut slot,
            &generation,
            id,
            7,
            true,
            false
        ));
        assert_eq!(slot, None);

        // Disabled slider clears any stale active drag for that slider.
        assert!(slider_pointer_pressed(
            &mut slot,
            &generation,
            id,
            7,
            true,
            false,
            false
        ));
        assert!(!slider_pointer_pressed(
            &mut slot,
            &generation,
            id,
            7,
            false,
            false,
            false
        ));
        assert_eq!(slot, None);
    }

    #[test]
    fn slider_stale_capture_lost_or_canceled_does_not_clear_new_repress() {
        let id = slider_drag_id("Distance: 20", 0.0, 100.0, 340.0);
        let mut slot = None;
        let generation = Cell::new(0);

        // Gesture #1 starts with mouse pointer_id=1.
        assert!(slider_pointer_pressed(
            &mut slot,
            &generation,
            id,
            1,
            true,
            false,
            false
        ));
        let gesture1_gen = generation.get();

        // Gesture #1 releases (WinUI queues capture-lost/canceled carrying gesture1_gen).
        assert!(slider_pointer_released(&mut slot, &generation, id, 1, true));
        assert_eq!(slot, None);

        // User immediately re-presses the same slider with the same pointer_id=1 (gesture #2).
        assert!(slider_pointer_pressed(
            &mut slot,
            &generation,
            id,
            1,
            true,
            false,
            false
        ));
        let gesture2_gen = generation.get();
        assert_ne!(gesture1_gen, gesture2_gen);

        // Stale queued capture-lost and canceled from gesture #1 must NOT clear gesture #2.
        assert!(!slider_pointer_interrupted(
            &mut slot,
            &generation,
            id,
            gesture1_gen
        ));
        assert!(!slider_pointer_interrupted(
            &mut slot,
            &generation,
            id,
            gesture1_gen
        ));
        assert_eq!(
            slot,
            Some(SliderDragState {
                slider_id: id,
                pointer_id: 1,
            })
        );
        assert!(slider_pointer_moved(
            &mut slot,
            &generation,
            id,
            1,
            true,
            true
        ));

        // Legitimate capture-lost/canceled for gesture #2 DOES clear it, and duplicates no-op.
        assert!(slider_pointer_interrupted(
            &mut slot,
            &generation,
            id,
            gesture2_gen
        ));
        assert_eq!(slot, None);
        assert!(!slider_pointer_interrupted(
            &mut slot,
            &generation,
            id,
            gesture2_gen
        ));
    }
}

/// Clears `slot` on queued `PointerCaptureLost` / `PointerCanceled` only if it
/// still belongs to the same channel and gesture generation that queued the event.
fn fader_pointer_interrupted(
    slot: &mut Option<FaderDragState>,
    generation: &Cell<u64>,
    channel: ChannelId,
    expected_gen: u64,
) -> bool {
    if slot.is_some_and(|d| d.channel == channel) && generation.get() == expected_gen {
        fader_clear_drag(slot, generation);
        return true;
    }
    false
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
    BannerAnimTick(u64),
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
        pointer_id: u32,
        y: f64,
        height: f64,
    },
    FaderPointerMove {
        id: ChannelId,
        pointer_id: u32,
        y: f64,
        height: f64,
        pressed: bool,
    },
    FaderPointerUp {
        id: ChannelId,
        pointer_id: u32,
        y: f64,
        height: f64,
    },
    FaderPointerCancel(ChannelId),
    EqGraphPointerDown {
        id: ChannelId,
        x: f64,
        y: f64,
    },
    EqGraphPointerMove {
        id: ChannelId,
        x: f64,
        y: f64,
        pressed: bool,
    },
    EqGraphPointerUp,
    ToggleMute(ChannelId),
    SetChatMix(f64),
    ToggleDarkMode(bool),
    SetThemeMode(ThemeMode),
    SelectTheme(String),
    SetThemeEditorName(String),
    SetThemeEditorCss(String),
    PreviewThemeCss,
    SaveCustomTheme,
    DeleteCustomTheme(String),
    ResetThemeEditorToBuiltin(theme::BuiltinTheme),
    ImportThemeFile,
    ExportThemeFile,
    OpenThemesFolder,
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
    CopyDevLogs,
    HoverCopyLogs(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropdownId {
    Device(ChannelId),
    EqPreset(ChannelId),
    Language,
    Theme,
    Backdrop,
    UpdateChannel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsCategory {
    Application,
    Themes,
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
    dragging_fader: Rc<RefCell<Option<FaderDragState>>>,
    fader_drag_gen: Rc<Cell<u64>>,
    dragging_eq: Option<(ChannelId, usize)>,
    chat_mix: ChatMix,
    defaults: DefaultEndpointStatus,
    defaults_checked: bool,
    last_defaults_check: Option<Instant>,
    banner_anim: f64,
    banner_anim_gen: u64,
    banner_anim_track: Option<(Instant, f64, f64)>,
    banner_last_is_startup: bool,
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
    last_hovered_dropdown_item: Option<usize>,
    slider_drag: Rc<RefCell<Option<SliderDragState>>>,
    slider_drag_gen: Rc<Cell<u64>>,
    synced_state_rev: u64,
    dev_copy_feedback: Option<(bool, Instant)>,
    hovered_copy_logs: bool,
    config: WinUiConfig,
    updater_state: std::sync::Arc<std::sync::Mutex<UpdaterUiState>>,
    active_tokens: theme::ThemeTokens,
    theme_errors: Vec<theme::ThemeParseError>,
    theme_editor_name: String,
    theme_editor_css: String,
    theme_status_msg: Option<String>,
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

const fn to_winui_color(c: theme::ThemeColor) -> Color {
    Color {
        a: c.a,
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

fn resolve_active_theme(config: &WinUiConfig) -> (theme::ThemeTokens, Vec<theme::ThemeParseError>) {
    let is_dark = config.effective_theme() != ThemeMode::Light;
    if let Some(builtin) = theme::BuiltinTheme::from_id(&config.theme_id) {
        return (
            theme::ThemeTokens::builtin(builtin, is_dark, config.accent_rgb),
            Vec::new(),
        );
    }
    let fallback =
        theme::ThemeTokens::builtin(theme::BuiltinTheme::Fluent, is_dark, config.accent_rgb);
    match theme::load_custom_theme_css(&config.theme_id) {
        Ok(css) => {
            let parsed = theme::parse_theme_css(&fallback, &css);
            (parsed.tokens, parsed.errors)
        }
        Err(err) => (
            fallback,
            vec![theme::ThemeParseError {
                line: 1,
                message: format!("Could not load custom theme '{}': {err}", config.theme_id),
            }],
        ),
    }
}

impl RustMixWinUi {
    const fn accent_color(&self) -> Color {
        to_winui_color(self.active_tokens.accent)
    }

    fn refresh_theme_tokens(&mut self) {
        let (tokens, errors) = resolve_active_theme(&self.config);
        self.active_tokens = tokens;
        self.theme_errors = errors;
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
    /// Keeps `selected_device_idx`, `config.selected_devices`, and the live bridge unified.
    fn update_cached_device_lists(&mut self, update_playback: bool, update_capture: bool) {
        if update_playback {
            apply_cached_device_snapshot(
                &self.devices,
                &mut self.cached_playback_names,
                &mut self.config.cached_playback_devices,
            );
            self.config
                .cached_playback_names
                .clone_from(&self.cached_playback_names);
        }
        if update_capture {
            apply_cached_device_snapshot(
                &self.capture_devices,
                &mut self.cached_capture_names,
                &mut self.config.cached_capture_devices,
            );
            self.config
                .cached_capture_names
                .clone_from(&self.cached_capture_names);
        }
    }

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

        let mut config_dirty = false;

        // Single physical output bridge follows Master priority; align all playback channels
        // to that effective device so Mixer labels, Settings, and bridge always agree.
        // If the bridge reported a failed open (e.g. 0x88890004 AUDCLNT_E_DEVICE_INVALIDATED)
        // for an endpoint that Windows still enumerates, quarantine it until it disappears
        // and fall back immediately to the next eligible device in priority order.
        let quarantined_pb_id = self.dsp.as_ref().and_then(|dsp| {
            let mut failed = dsp
                .failed_output_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(fid) = failed.clone() {
                if self.devices.iter().any(|d| d.id == fid) {
                    return Some(fid);
                }
                // Endpoint disappeared from enumeration: clear quarantine so returning
                // headphones are retried immediately on re-arrival.
                *failed = None;
            }
            None
        });
        let eligible_pb_names: Vec<String> = if let Some(ref fid) = quarantined_pb_id {
            self.devices
                .iter()
                .filter(|d| d.id != *fid)
                .map(|d| d.name.clone())
                .collect()
        } else {
            live_pb_names.clone()
        };
        let effective_pb_pos = self
            .config
            .device_manager
            .resolve_best_device(ChannelId::Master, &eligible_pb_names)
            .and_then(|best| {
                self.devices.iter().position(|d| {
                    d.name == best && quarantined_pb_id.as_deref() != Some(d.id.as_str())
                })
            });
        if let Some(pos) = effective_pb_pos {
            let dev = self.devices[pos].clone();
            for ch in [
                ChannelId::Master,
                ChannelId::Game,
                ChannelId::Chat,
                ChannelId::Media,
                ChannelId::Aux,
            ] {
                let idx_changed = self.selected_device_idx.get(&ch).copied() != Some(pos);
                if idx_changed {
                    self.selected_device_idx.insert(ch, pos);
                }
                let id_changed = self.config.selected_devices.get(&ch).map(String::as_str)
                    != Some(dev.id.as_str());
                if id_changed {
                    self.config.selected_devices.insert(ch, dev.id.clone());
                    config_dirty = true;
                }
                if ch == ChannelId::Master
                    && let Some(dsp) = self.dsp.as_ref()
                {
                    let cur_bridge = dsp
                        .target_output
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clone();
                    let cur_bridge_id = cur_bridge.as_ref().map(|(id, _)| id.as_str());
                    if cur_bridge_id != Some(dev.id.as_str()) {
                        let prev_name = cur_bridge.as_ref().map(|(_, n)| n.as_str());
                        dsp.set_physical_output(dev.id.clone(), dev.name.clone());
                        let verb = if idx_changed {
                            "auto-switched"
                        } else {
                            "rebound"
                        };
                        log_line(&format!(
                            "[device-manager] {verb} bridge output -> \"{}\"",
                            dev.name
                        ));
                        if let Some(old_name) = prev_name {
                            let is_fallback = !live_pb_names
                                .iter()
                                .any(|n| n.eq_ignore_ascii_case(old_name));
                            let (title, body) = format_device_switch_notification(
                                self.config.language,
                                false,
                                Some(old_name),
                                &dev.name,
                                is_fallback,
                            );
                            native_tray::notify(&title, &body);
                        }
                    }
                } else if idx_changed {
                    log_line(&format!(
                        "[device-manager] auto-switched {ch:?} -> \"{}\"",
                        dev.name
                    ));
                }
            }
        }

        if let Some(best) = self
            .config
            .device_manager
            .resolve_best_device(ChannelId::Mic, &live_cap_names)
            && let Some(pos) = self.capture_devices.iter().position(|d| d.name == best)
        {
            let dev = self.capture_devices[pos].clone();
            let idx_changed = self.selected_device_idx.get(&ChannelId::Mic).copied() != Some(pos);
            if idx_changed {
                self.selected_device_idx.insert(ChannelId::Mic, pos);
            }
            let id_changed = self
                .config
                .selected_devices
                .get(&ChannelId::Mic)
                .map(String::as_str)
                != Some(dev.id.as_str());
            if id_changed {
                self.config
                    .selected_devices
                    .insert(ChannelId::Mic, dev.id.clone());
                config_dirty = true;
            }
            if let Some(dsp) = self.dsp.as_ref() {
                let cur_mic = dsp
                    .target_mic
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                let cur_mic_id = cur_mic.as_ref().map(|(id, _)| id.as_str());
                if cur_mic_id != Some(dev.id.as_str()) {
                    let prev_mic_name = cur_mic.as_ref().map(|(_, n)| n.as_str());
                    dsp.set_physical_mic(dev.id.clone(), dev.name.clone());
                    let verb = if idx_changed {
                        "auto-switched"
                    } else {
                        "rebound"
                    };
                    log_line(&format!("[device-manager] {verb} Mic -> \"{}\"", dev.name));
                    if let Some(old_name) = prev_mic_name
                        && !old_name.eq_ignore_ascii_case(&dev.name)
                    {
                        let is_fallback = !live_cap_names
                            .iter()
                            .any(|n| n.eq_ignore_ascii_case(old_name));
                        let (title, body) = format_device_switch_notification(
                            self.config.language,
                            true,
                            Some(old_name),
                            &dev.name,
                            is_fallback,
                        );
                        native_tray::notify(&title, &body);
                    }
                }
            }
        }

        if config_dirty {
            {
                let mut shared = self.shared.borrow_mut();
                shared
                    .config
                    .selected_devices
                    .clone_from(&self.config.selected_devices);
                shared.config.device_manager = self.config.device_manager.clone();
            }
            let _ = self.config.save();
        }
    }

    fn refresh_audio(&mut self) {
        let Some(audio) = self.audio.as_ref() else {
            return;
        };
        let mut playback_ok = false;
        let mut capture_ok = false;

        let devices_res = audio.list_devices();
        let capture_res = audio.list_capture_devices();
        let defaults_res = audio.check_rustmix_defaults();

        match devices_res {
            Ok(all_devices) => {
                // Keep only unique real physical outputs in ComboBoxes so virtual RustMix devices
                // never cause routing loops or bloated/duplicate flyout entries.
                self.devices = dedup_physical_devices(all_devices);
                playback_ok = true;
            }
            Err(err) => {
                log_line(&format!("[audio] list_devices failed: {err}"));
            }
        }

        match capture_res {
            Ok(all_capture) => {
                self.capture_devices = dedup_physical_devices(all_capture);
                capture_ok = true;
            }
            Err(err) => {
                log_line(&format!("[audio] list_capture_devices failed: {err}"));
            }
        }

        if playback_ok || capture_ok {
            self.update_cached_device_lists(playback_ok, capture_ok);
            let live_playback_names: Option<Vec<String>> =
                playback_ok.then(|| self.devices.iter().map(|d| d.name.clone()).collect());
            let live_capture_names: Option<Vec<String>> = capture_ok.then(|| {
                self.capture_devices
                    .iter()
                    .map(|d| d.name.clone())
                    .collect()
            });
            // Merge ALL Windows endpoint states first (incl. disconnected/non-present Bluetooth
            // devices and bus/interface metadata for connector icons), then re-apply live active
            // enumeration so `playback_history`/`capture_history` connected flags stay exact.
            let all_pb = playback_ok
                .then(|| rustmix_audio::enumerate_all_endpoints_with_bus(false).ok())
                .flatten();
            let all_cap = capture_ok
                .then(|| rustmix_audio::enumerate_all_endpoints_with_bus(true).ok())
                .flatten();
            self.config
                .device_manager
                .merge_endpoints_with_bus_partial(all_pb.as_deref(), all_cap.as_deref());
            self.config.device_manager.sync_connected_devices_partial(
                live_playback_names.as_deref(),
                live_capture_names.as_deref(),
            );
            // Always restore saved selections and bridge targets regardless of auto_switch_fallback.
            if playback_ok {
                let channels_pb: Vec<ChannelId> = self
                    .channels
                    .iter()
                    .map(|ch| ch.id)
                    .filter(|&id| id != ChannelId::Mic)
                    .collect();
                sync_channel_group_and_bridge(
                    &self.devices,
                    &channels_pb,
                    &self.config.selected_devices,
                    &mut self.selected_device_idx,
                    false,
                    &self.config.device_manager,
                    self.dsp.as_ref(),
                );
            }
            if capture_ok {
                sync_channel_group_and_bridge(
                    &self.capture_devices,
                    &[ChannelId::Mic],
                    &self.config.selected_devices,
                    &mut self.selected_device_idx,
                    true,
                    &self.config.device_manager,
                    self.dsp.as_ref(),
                );
            }
        }

        match defaults_res {
            Ok(status) => {
                self.defaults = status;
                self.defaults_checked = true;
                self.last_defaults_check = Some(Instant::now());
                if self.defaults.all_configured() {
                    self.banner_note = None;
                }
            }
            Err(err) => {
                self.last_defaults_check = Some(Instant::now());
                log_line(&format!("[audio] check_rustmix_defaults failed: {err}"));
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
            drop(cfg);
            dsp.mark_mic_dirty();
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
        drop(eqs);
        dsp.mark_eq_dirty();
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
        drop(effects);
        dsp.mark_effects_dirty();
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
            let summary = format!(
                "MicDSP synced: nc={} ({:.0}%), gate={} ({:.0} dB, auto={}), comp={} (ratio {:.1}:1, thr {:.0} dB)",
                cfg.noise_cancellation.enabled,
                cfg.noise_cancellation.intensity * 100.0,
                cfg.noise_gate.enabled,
                cfg.noise_gate.threshold_db,
                cfg.noise_gate.auto_threshold,
                cfg.compressor.enabled,
                cfg.compressor.ratio,
                cfg.compressor.threshold_db
            );
            drop(cfg);
            dsp.mark_mic_dirty();
            log_line(&summary);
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
        to_winui_color(self.active_tokens.bg_card)
    }

    fn card_border(&self) -> Color {
        to_winui_color(self.active_tokens.border)
    }

    fn subtle_surface(&self) -> Color {
        to_winui_color(self.active_tokens.bg_subtle)
    }

    fn muted_text(&self) -> Color {
        to_winui_color(self.active_tokens.text_muted)
    }

    fn settings_card(&self, content: View) -> Border {
        let is_m3 = self.active_tokens.meter_style == theme::MeterStyle::Expressive;
        Border::new()
            .background(self.card_bg())
            .border_brush(self.card_border())
            .border_thickness(if is_m3 { 0.0 } else { 1.0 })
            .corner_radius(self.active_tokens.radius_card)
            .padding(self.active_tokens.card_padding)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(content)
    }

    fn startup_banner_info(&self) -> Option<(String, u128)> {
        self.shared
            .borrow()
            .startup
            .lock()
            .ok()
            .filter(|st| st.in_progress)
            .map(|st| (st.stage.clone(), st.started_at.elapsed().as_millis()))
    }

    fn infobar_target_visible(&self) -> bool {
        self.startup_banner_info().is_some()
            || should_show_defaults_banner(
                self.defaults_checked,
                self.audio.is_some(),
                &self.defaults,
            )
    }

    fn current_mixer_fader_height(&self) -> f64 {
        current_fader_height_for_banner(self.banner_anim > 0.01)
    }

    fn start_banner_transition(&mut self, target_visible: bool, context: &ComponentContext<Self>) {
        let target = if target_visible { 1.0 } else { 0.0 };
        if let Some((_, _, cur_target)) = self.banner_anim_track
            && (cur_target - target).abs() <= f64::EPSILON
        {
            return;
        }
        if self.banner_anim_track.is_none() && (self.banner_anim - target).abs() <= 0.002 {
            self.banner_anim = target;
            return;
        }
        self.banner_anim_gen = self.banner_anim_gen.wrapping_add(1);
        let anim_gen = self.banner_anim_gen;
        self.banner_anim_track = Some((Instant::now(), self.banner_anim, target));
        context.spawn_background(move |token| {
            std::thread::sleep(Duration::from_millis(BANNER_ANIM_TICK_MS));
            let _ = token;
            Msg::BannerAnimTick(anim_gen)
        });
    }

    fn build_infobar(&self, ctx: &ViewContext<Self>) -> View {
        let anim = self.banner_anim.clamp(0.0, 1.0);
        if anim <= 0.002 {
            return Rectangle::new().width(0.0).height(0.0).into();
        }
        let slot_h = (MIXER_INFOBAR_HEIGHT * anim).max(0.0);
        let bottom_gap = MIXER_INFOBAR_GAP * anim;
        let shell_opacity = banner_shell_opacity(anim);
        let content_opacity = banner_content_opacity(anim);
        let show_content = anim >= BANNER_CONTENT_MIN_ANIM;
        let border_w = if slot_h >= 2.0 { 1.0 } else { 0.0 };
        let startup_info = self.startup_banner_info();
        let show_startup = startup_info.as_ref().is_some()
            || (self.banner_last_is_startup
                && !should_show_defaults_banner(
                    self.defaults_checked,
                    self.audio.is_some(),
                    &self.defaults,
                ));
        let (bar_bg, badge, inner_opt): (Color, Color, Option<View>) = if show_startup {
            let (raw_stage, elapsed_ms) =
                startup_info.unwrap_or_else(|| ("Virtual devices ready".to_owned(), 0));
            let stage = localize_startup_stage(&raw_stage, self.config.language);
            let accent = self.accent_color();
            let bar_bg = Color {
                a: if self.config.dark_mode { 40 } else { 26 },
                r: accent.r,
                g: accent.g,
                b: accent.b,
            };
            let inner = show_content.then(|| {
                Grid::new()
                    .columns([GridLength::Star(1.0), GridLength::Auto])
                    .column_spacing(12.0)
                    .opacity(content_opacity)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        StackPanel::new()
                            .spacing(2.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .children((
                                TextBlock::new().text(stage).font_size(13.0),
                                TextBlock::new()
                                    .text(self.config.language.tr(
                                        "Window ready — virtual devices attach in parallel without blocking the UI.",
                                        "Ventana lista — los dispositivos virtuales se conectan en paralelo sin bloquear la UI.",
                                    ))
                                    .font_size(11.5)
                                    .opacity(0.78),
                            ))
                            .grid_column(0),
                        TextBlock::new()
                            .text(format!("{elapsed_ms} ms"))
                            .font_size(11.5)
                            .opacity(0.75)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(1),
                    ))
                    .into()
            });
            (bar_bg, accent, inner)
        } else {
            let mut msg = self
                .config
                .language
                .tr(
                    "Set RustMix devices as your default audio devices in Windows sound settings.",
                    "Configura los dispositivos RustMix como predeterminados en el sonido de Windows.",
                )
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
            let inner = show_content.then(|| {
                Grid::new()
                    .columns([GridLength::Star(1.0), GridLength::Auto])
                    .column_spacing(12.0)
                    .opacity(content_opacity)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        TextBlock::new()
                            .text(msg)
                            .font_size(12.5)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(0),
                        Button::new()
                            .content(
                                self.config
                                    .language
                                    .tr("Click to auto set defaults", "Configurar predeterminados"),
                            )
                            .vertical_alignment(VerticalAlignment::Center)
                            .on_click(ctx.message(Msg::AutoSetDefaults))
                            .grid_column(1),
                    ))
                    .into()
            });
            (bar_bg, badge, inner)
        };
        let content: View =
            inner_opt.unwrap_or_else(|| Rectangle::new().width(0.0).height(0.0).into());
        Border::new()
            .height(slot_h)
            .opacity(shell_opacity)
            .margin(windows_reactor::Thickness::new(0.0, 0.0, 0.0, bottom_gap))
            .background(bar_bg)
            .border_brush(badge)
            .border_thickness(
                if self.active_tokens.meter_style == theme::MeterStyle::Expressive {
                    0.0
                } else {
                    border_w
                },
            )
            .corner_radius(
                if self.active_tokens.meter_style == theme::MeterStyle::Expressive {
                    18.0
                } else {
                    6.0
                },
            )
            .padding(windows_reactor::Thickness::new(12.0, 0.0, 12.0, 0.0))
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .content(content)
            .into()
    }

    #[allow(clippy::too_many_lines)]
    fn build_mixer_page(&self, ctx: &ViewContext<Self>) -> View {
        let live_playback_names: Vec<String> = self
            .devices
            .iter()
            .map(|d| compact_device_name(&d.name).to_string())
            .collect();
        let live_capture_names: Vec<String> = self
            .capture_devices
            .iter()
            .map(|d| compact_device_name(&d.name).to_string())
            .collect();
        let playback_names = if live_playback_names.is_empty() {
            &self.cached_playback_names
        } else {
            &live_playback_names
        };
        let capture_names = if live_capture_names.is_empty() {
            &self.cached_capture_names
        } else {
            &live_capture_names
        };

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
                let meter_h = self.current_mixer_fader_height();
                let tick_y = fader_y_from_pct_with_height(100.0, meter_h);
                let meter_color = if meter_peak > 0.88 {
                    to_winui_color(self.active_tokens.meter_clip)
                } else if meter_peak > 0.65 {
                    to_winui_color(self.active_tokens.meter_tertiary)
                } else if self.active_tokens.meter_style == theme::MeterStyle::Expressive {
                    to_winui_color(self.active_tokens.meter_active)
                } else {
                    ch_dot_color
                };
                let m_w = self.active_tokens.meter_width;
                let mut meter_children = if self.active_tokens.meter_style
                    == theme::MeterStyle::Expressive
                {
                    let mut v = vec![
                        Rectangle::new()
                            .width(m_w)
                            .height(meter_h)
                            .radius_x(m_w * 0.5)
                            .radius_y(m_w * 0.5)
                            .fill(to_winui_color(self.active_tokens.meter_inactive))
                            .canvas_left(0.0)
                            .canvas_top(0.0)
                            .into(),
                    ];
                    v.push(build_mixer_rail_tick(
                        (m_w - MIXER_METER_TICK_WIDTH) * 0.5,
                        MIXER_METER_TICK_WIDTH,
                        tick_y,
                    ));
                    if meter_peak > 0.01 {
                        let fh = (f64::from(meter_peak) * meter_h).clamp(m_w * 0.75, meter_h);
                        let r = (m_w * 0.5).min(fh * 0.5);
                        v.push(
                            Rectangle::new()
                                .width(m_w)
                                .height(fh)
                                .radius_x(r)
                                .radius_y(r)
                                .fill(meter_color)
                                .canvas_left(0.0)
                                .canvas_top(meter_h - fh)
                                .into(),
                        );
                    }
                    if hold_peak > 0.02 {
                        let hy = ((1.0 - f64::from(hold_peak)) * meter_h).clamp(0.0, meter_h - 3.0);
                        v.push(
                            Rectangle::new()
                                .width(m_w)
                                .height(3.0)
                                .radius_x(1.5)
                                .radius_y(1.5)
                                .fill(to_winui_color(self.active_tokens.text_primary))
                                .canvas_left(0.0)
                                .canvas_top(hy)
                                .into(),
                        );
                    }
                    v
                } else {
                    // Shared rounded capsule geometry matching the Fluent fader line exactly.
                    let mut v = build_mixer_rail_base(0.0, meter_h, tick_y);
                    v.push(build_mixer_rail_tick(
                        (MIXER_METER_WIDTH - MIXER_METER_TICK_WIDTH) * 0.5,
                        MIXER_METER_TICK_WIDTH,
                        tick_y,
                    ));
                    if let Some(seg) = compute_meter_fill_geometry(meter_peak, meter_h) {
                        v.push(render_capsule_segment(seg, meter_color));
                    }
                    if let Some(seg) = compute_meter_peak_hold_geometry(hold_peak, meter_h) {
                        v.push(render_capsule_segment(
                            seg,
                            Color {
                                a: 235,
                                r: 245,
                                g: 247,
                                b: 252,
                            },
                        ));
                    }
                    v
                };
                let _ = &mut meter_children;
                let meter_bar = Canvas::new()
                    .width(m_w)
                    .height(meter_h)
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_column(1)
                    .children(meter_children);
                let fader_w = MIXER_FADER_HIT_WIDTH;
                let thumb_y = fader_y_from_pct_with_height(f64::from(vol_f32) * 100.0, meter_h);
                // Follow the single user-selected accent color everywhere (logo, faders, EQ, tray).
                let is_m3 = self.active_tokens.meter_style == theme::MeterStyle::Expressive;
                let blue_fill = accent;
                let rail_w = if is_m3 {
                    self.active_tokens.meter_width
                } else {
                    MIXER_RAIL_WIDTH
                };
                let fader_rail_children = if is_m3 {
                    let mut v = vec![
                        Rectangle::new()
                            .width(rail_w)
                            .height(meter_h)
                            .radius_x(rail_w * 0.5)
                            .radius_y(rail_w * 0.5)
                            .fill(to_winui_color(self.active_tokens.bg_surface_high))
                            .canvas_left(0.0)
                            .canvas_top(0.0)
                            .into(),
                    ];
                    let fill_h = (meter_h - thumb_y).clamp(0.0, meter_h);
                    if fill_h > 2.0 {
                        let r = (rail_w * 0.5).min(fill_h * 0.5);
                        v.push(
                            Rectangle::new()
                                .width(rail_w)
                                .height(fill_h)
                                .radius_x(r)
                                .radius_y(r)
                                .fill(if state.muted {
                                    to_winui_color(self.active_tokens.meter_inactive)
                                } else {
                                    blue_fill
                                })
                                .canvas_left(0.0)
                                .canvas_top(meter_h - fill_h)
                                .into(),
                        );
                    }
                    v
                } else {
                    // Render the Fluent fader rail as a direct bare sibling Canvas matching meter_bar.
                    let mut v = build_mixer_rail_base(0.0, meter_h, tick_y);
                    if let Some(seg) =
                        compute_fader_fill_geometry(f64::from(vol_f32) * 100.0, meter_h, tick_y)
                    {
                        v.push(render_capsule_segment(seg, blue_fill));
                    }
                    v
                };
                let fader_rail = Canvas::new()
                    .width(rail_w)
                    .height(meter_h)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .is_hit_test_visible(false)
                    .grid_column(0)
                    .children(fader_rail_children);
                // Crisp rounded tick mark at 100% and tactile draggable thumb knob.
                let thumb_size = if is_m3 {
                    self.active_tokens.slider_thumb_size
                } else {
                    MIXER_FADER_THUMB_SIZE
                };
                let thumb_stroke = if f64::from(vol_f32) > 1.005 {
                    Color {
                        a: 255,
                        r: 185,
                        g: 192,
                        b: 205,
                    }
                } else if is_m3 {
                    to_winui_color(self.active_tokens.bg_surface)
                } else {
                    blue_fill
                };
                let thumb_fill = if is_m3 {
                    if state.muted {
                        to_winui_color(self.active_tokens.text_muted)
                    } else {
                        blue_fill
                    }
                } else {
                    Color {
                        a: 255,
                        r: 245,
                        g: 247,
                        b: 250,
                    }
                };
                let fader_overlay_children: Vec<View> = vec![
                    build_mixer_rail_tick(
                        (fader_w - MIXER_FADER_TICK_WIDTH) * 0.5,
                        MIXER_FADER_TICK_WIDTH,
                        tick_y,
                    ),
                    Ellipse::new()
                        .width(thumb_size)
                        .height(thumb_size)
                        .fill(thumb_fill)
                        .stroke(thumb_stroke)
                        .stroke_thickness(if is_m3 { 3.0 } else { 2.5 })
                        .canvas_left((fader_w - thumb_size) * 0.5)
                        .canvas_top((thumb_y - thumb_size * 0.5).clamp(0.0, meter_h - thumb_size))
                        .into(),
                ];
                let fader_overlay = Canvas::new()
                    .width(fader_w)
                    .height(meter_h)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .is_hit_test_visible(false)
                    .grid_column(0)
                    .children(fader_overlay_children);
                let fader_active_gen = self
                    .dragging_fader
                    .borrow()
                    .filter(|d| d.channel == ch_id)
                    .map(|_| self.fader_drag_gen.get());
                let fader_down_slot = Rc::clone(&self.dragging_fader);
                let fader_move_slot = Rc::clone(&self.dragging_fader);
                let fader_up_slot = Rc::clone(&self.dragging_fader);
                let fader_down_gen = Rc::clone(&self.fader_drag_gen);
                let fader_move_gen = Rc::clone(&self.fader_drag_gen);
                let fader_up_gen = Rc::clone(&self.fader_drag_gen);
                let fader_press_cb =
                    ctx.callback(move |(pointer_id, y): (u32, f64)| Msg::FaderPointerDown {
                        id: ch_id,
                        pointer_id,
                        y,
                        height: meter_h,
                    });
                let fader_move_cb =
                    ctx.callback(move |(pointer_id, y): (u32, f64)| Msg::FaderPointerMove {
                        id: ch_id,
                        pointer_id,
                        y,
                        height: meter_h,
                        pressed: true,
                    });
                let fader_release_cb =
                    ctx.callback(move |(pointer_id, y): (u32, f64)| Msg::FaderPointerUp {
                        id: ch_id,
                        pointer_id,
                        y,
                        height: meter_h,
                    });
                let fader_cancel_cb = ctx.callback(move |()| Msg::FaderPointerCancel(ch_id));
                let fader_cancel_cb_move = fader_cancel_cb.clone();
                let mut fader_hit = Border::new()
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
                    .capture_pointer_on_press(true)
                    .on_pointer_pressed(RoutedCallback::new(move |ev: PointerEventInfo| {
                        let accepted = fader_pointer_pressed(
                            &mut fader_down_slot.borrow_mut(),
                            &fader_down_gen,
                            ch_id,
                            ev.pointer_id,
                            ev.is_right_button_pressed,
                            ev.is_middle_button_pressed,
                        );
                        if accepted {
                            fader_press_cb.call((ev.pointer_id, ev.y));
                        }
                        accepted
                    }))
                    .on_pointer_moved(RoutedCallback::new(move |ev: PointerEventInfo| {
                        let (emit_move, emit_cancel) = fader_pointer_moved(
                            &mut fader_move_slot.borrow_mut(),
                            &fader_move_gen,
                            ch_id,
                            ev.pointer_id,
                            ev.is_left_button_pressed,
                        );
                        if emit_move {
                            fader_move_cb.call((ev.pointer_id, ev.y));
                            true
                        } else if emit_cancel {
                            fader_cancel_cb_move.call(());
                            false
                        } else {
                            false
                        }
                    }))
                    .on_pointer_released(RoutedCallback::new(move |ev: PointerEventInfo| {
                        let accepted = fader_pointer_released(
                            &mut fader_up_slot.borrow_mut(),
                            &fader_up_gen,
                            ch_id,
                            ev.pointer_id,
                        );
                        if accepted {
                            fader_release_cb.call((ev.pointer_id, ev.y));
                        }
                        accepted
                    }))
                    .grid_column(0);
                if let Some(expected_gen) = fader_active_gen {
                    let lost_slot = Rc::clone(&self.dragging_fader);
                    let cancel_slot = Rc::clone(&self.dragging_fader);
                    let lost_gen = Rc::clone(&self.fader_drag_gen);
                    let cancel_gen = Rc::clone(&self.fader_drag_gen);
                    let lost_cb = fader_cancel_cb.clone();
                    fader_hit = fader_hit
                        .on_pointer_capture_lost(ctx.callback(move |()| {
                            if fader_pointer_interrupted(
                                &mut lost_slot.borrow_mut(),
                                &lost_gen,
                                ch_id,
                                expected_gen,
                            ) {
                                lost_cb.call(());
                            }
                            Msg::Noop
                        }))
                        .on_pointer_canceled(ctx.callback(move |()| {
                            if fader_pointer_interrupted(
                                &mut cancel_slot.borrow_mut(),
                                &cancel_gen,
                                ch_id,
                                expected_gen,
                            ) {
                                fader_cancel_cb.call(());
                            }
                            Msg::Noop
                        }));
                }
                let fader_row = Grid::new()
                    .columns([
                        GridLength::Pixel(fader_w),
                        GridLength::Pixel(self.active_tokens.meter_width),
                    ])
                    .column_spacing(10.0)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .grid_row(2)
                    .children((fader_rail, fader_overlay, fader_hit, meter_bar));

                Border::new()
                    .background(self.card_bg())
                    .border_brush(if is_drop_target {
                        accent
                    } else {
                        self.card_border()
                    })
                    .border_thickness(if is_drop_target {
                        2.0
                    } else if self.active_tokens.meter_style == theme::MeterStyle::Expressive {
                        0.0
                    } else {
                        1.0
                    })
                    .corner_radius(self.active_tokens.radius_card)
                    .padding(
                        if self.active_tokens.meter_style == theme::MeterStyle::Expressive {
                            14.0
                        } else {
                            10.0
                        },
                    )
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
                                GridLength::Pixel(MIXER_DEVICE_ROW_HEIGHT),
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
                                .height(MIXER_DEVICE_ROW_HEIGHT)
                                .vertical_alignment(VerticalAlignment::Top)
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
                                        if self.active_tokens.meter_style
                                            == theme::MeterStyle::Expressive
                                        {
                                            let danger = to_winui_color(self.active_tokens.danger);
                                            let pill_bg = if state.muted {
                                                danger
                                            } else {
                                                to_winui_color(self.active_tokens.bg_surface_high)
                                            };
                                            let pill_fg = if state.muted {
                                                Color {
                                                    a: 255,
                                                    r: 255,
                                                    g: 255,
                                                    b: 255,
                                                }
                                            } else {
                                                to_winui_color(self.active_tokens.text_primary)
                                            };
                                            View::from(
                                                Border::new()
                                                    .corner_radius(16.0)
                                                    .padding(windows_reactor::Thickness::new(
                                                        14.0, 6.0, 14.0, 6.0,
                                                    ))
                                                    .background(pill_bg)
                                                    .vertical_alignment(VerticalAlignment::Center)
                                                    .pointer_cursor(InputSystemCursorShape::Arrow)
                                                    .on_pointer_pressed(ctx.callback(
                                                        move |_: PointerEventInfo| {
                                                            Msg::ToggleMute(ch_id)
                                                        },
                                                    ))
                                                    .content(
                                                        TextBlock::new()
                                                            .text(if state.muted {
                                                                self.config
                                                                    .language
                                                                    .tr("Muted", "Silenciado")
                                                            } else {
                                                                self.config
                                                                    .language
                                                                    .tr("Mute", "Silenciar")
                                                            })
                                                            .font_size(12.0)
                                                            .foreground(pill_fg)
                                                            .horizontal_alignment(
                                                                HorizontalAlignment::Center,
                                                            )
                                                            .vertical_alignment(
                                                                VerticalAlignment::Center,
                                                            ),
                                                    )
                                                    .grid_column(2),
                                            )
                                        } else {
                                            View::from(
                                                Button::new()
                                                    .content(if state.muted {
                                                        self.config
                                                            .language
                                                            .tr("Muted", "Silenciado")
                                                    } else {
                                                        self.config.language.tr("Mute", "Silenciar")
                                                    })
                                                    .vertical_alignment(VerticalAlignment::Center)
                                                    .on_click(ctx.message(Msg::ToggleMute(ch_id)))
                                                    .grid_column(2),
                                            )
                                        },
                                    )),
                                Rectangle::new()
                                    .height(
                                        if self.active_tokens.meter_style
                                            == theme::MeterStyle::Expressive
                                        {
                                            0.0
                                        } else {
                                            1.0
                                        },
                                    )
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
                                    .background(
                                        if self.active_tokens.meter_style
                                            == theme::MeterStyle::Expressive
                                        {
                                            Color {
                                                a: 0,
                                                r: 0,
                                                g: 0,
                                                b: 0,
                                            }
                                        } else {
                                            self.subtle_surface()
                                        },
                                    )
                                    .corner_radius(self.active_tokens.radius_control.min(18.0))
                                    .padding(
                                        if self.active_tokens.meter_style
                                            == theme::MeterStyle::Expressive
                                        {
                                            2.0
                                        } else {
                                            6.0
                                        },
                                    )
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
            .background(
                if self.active_tokens.meter_style == theme::MeterStyle::Expressive {
                    to_winui_color(self.active_tokens.bg_surface)
                } else {
                    Color {
                        a: 0,
                        r: 0,
                        g: 0,
                        b: 0,
                    }
                },
            )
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
                    .rows([
                        GridLength::Pixel(MIXER_HEADER_HEIGHT + MIXER_INFOBAR_GAP),
                        GridLength::Pixel(banner_occupied_height(self.banner_anim)),
                        GridLength::Star(1.0),
                    ])
                    .row_spacing(0.0)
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
                                .width(34.0)
                                .height(34.0)
                                .corner_radius(
                                    if self.active_tokens.meter_style
                                        == theme::MeterStyle::Expressive
                                    {
                                        17.0
                                    } else {
                                        6.0
                                    },
                                )
                                .background(
                                    if self.active_tokens.meter_style
                                        == theme::MeterStyle::Expressive
                                    {
                                        to_winui_color(self.active_tokens.bg_subtle)
                                    } else if self.config.effective_theme() != ThemeMode::Light {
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
                                    },
                                )
                                .border_brush(self.card_border())
                                .border_thickness(
                                    if self.active_tokens.meter_style
                                        == theme::MeterStyle::Expressive
                                    {
                                        0.0
                                    } else {
                                        1.0
                                    },
                                )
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
                                .margin(windows_reactor::Thickness::new(
                                    0.0,
                                    0.0,
                                    0.0,
                                    MIXER_INFOBAR_GAP,
                                ))
                                .grid_row(0)
                                .children((
                                    StackPanel::new()
                                        .orientation(Orientation::Horizontal)
                                        .spacing(12.0)
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .grid_column(0)
                                        .children((TextBlock::new()
                                            .text(self.config.language.tr("Mixer", "Mezclador"))
                                            .font_size(26.0),)),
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
                        Border::new()
                            .height(banner_occupied_height(self.banner_anim))
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .vertical_alignment(VerticalAlignment::Top)
                            .grid_row(1)
                            .content(self.build_infobar(ctx)),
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
            let ghost_top = dev_bar::drag_ghost_top(drag.y, 20.0);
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

        let eq_top_labels: Vec<View> = EQ_LABELS
            .iter()
            .enumerate()
            .map(|(band, label)| {
                let db = page.eq_gains_db[band];
                StackPanel::new()
                    .spacing(2.0)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .grid_column(i32::try_from(band).unwrap_or(0))
                    .children((
                        TextBlock::new()
                            .text(*label)
                            .font_size(11.5)
                            .foreground(self.muted_text())
                            .horizontal_alignment(HorizontalAlignment::Center),
                        TextBlock::new()
                            .text(format!("{db:+.1} dB"))
                            .font_size(13.0)
                            .foreground(if page.eq_enabled && db.abs() > 0.05 {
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
                            })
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
                                    .text(
                                        self.config.language.tr("Parametric EQ", "EQ paramétrico"),
                                    )
                                    .font_size(16.0),
                                TextBlock::new()
                                    .text(self.config.language.tr(
                                        "Drag any point on the curve or pick a preset",
                                        "Arrastra cualquier punto de la curva o elige un preajuste",
                                    ))
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            {
                                let eq_sel = EQ_PRESETS.iter().position(|(_, vals)| {
                                    vals.iter()
                                        .zip(page.eq_gains_db.iter())
                                        .all(|(a, b)| (a - b).abs() < 0.05)
                                });
                                let eq_label = eq_sel.map_or("", |idx| EQ_PRESETS[idx].0);
                                self.build_accent_dropdown(
                                    DropdownId::EqPreset(id),
                                    None,
                                    eq_label,
                                    self.config.language.tr("Preset", "Preajuste"),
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
                                self.config.language.tr("On", "Act."),
                                self.config.language.tr("Off", "Des."),
                                Msg::ToggleEq(id, !page.eq_enabled),
                                ctx,
                            )
                            .grid_column(2),
                            Button::new()
                                .content(self.config.language.tr("Reset", "Restablecer"))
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
                                .spacing(8.0)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .children((
                                    Grid::new()
                                        .columns([GridLength::Star(1.0); 5])
                                        .column_spacing(4.0)
                                        .width(EQ_GRAPH_W)
                                        .horizontal_alignment(HorizontalAlignment::Center)
                                        .children(eq_top_labels),
                                    draw_eq_bars(
                                        id,
                                        &page.eq_gains_db,
                                        page.eq_enabled,
                                        accent,
                                        ctx,
                                    ),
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
                                TextBlock::new()
                                    .text(
                                        self.config.language.tr("Spatial audio", "Audio espacial"),
                                    )
                                    .font_size(16.0),
                                TextBlock::new()
                                    .text(self.config.language.tr(
                                        "Tune directionality and perceived soundstage",
                                        "Ajusta la direccionalidad y la escena sonora percibida",
                                    ))
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                page.spatial_enabled,
                                true,
                                self.config.language.tr("On", "Act."),
                                self.config.language.tr("Off", "Des."),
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
                                        Some(
                                            self.config
                                                .language
                                                .tr("Output mode", "Modo de salida"),
                                        ),
                                        page.spatial_headphones,
                                        page.spatial_enabled,
                                        self.config.language.tr("Headphones", "Auriculares"),
                                        self.config.language.tr("Speakers", "Altavoces"),
                                        Msg::SetSpatialHeadphones(id, !page.spatial_headphones),
                                        ctx,
                                    ),
                                    self.build_accent_slider(
                                        self.config.language.tr(
                                            "Performance ↔ Immersion",
                                            "Rendimiento ↔ Inmersión",
                                        ),
                                        page.spatial_immersion,
                                        0.0,
                                        1.0,
                                        340.0,
                                        page.spatial_enabled,
                                        move |v| Msg::SetSpatialImmersion(id, v),
                                        ctx,
                                    ),
                                    self.build_accent_slider(
                                        format!(
                                            "{}: {:>3.0}",
                                            self.config.language.tr("Distance", "Distancia"),
                                            page.spatial_distance
                                        ),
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
                                TextBlock::new()
                                    .text(
                                        self.config
                                            .language
                                            .tr("Volume boost", "Refuerzo de volumen"),
                                    )
                                    .font_size(16.0),
                                TextBlock::new()
                                    .text(self.config.language.tr(
                                        "Clean extra gain above 0 dB",
                                        "Ganancia extra limpia por encima de 0 dB",
                                    ))
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                page.boost_enabled,
                                true,
                                self.config.language.tr("On", "Act."),
                                self.config.language.tr("Off", "Des."),
                                Msg::ToggleBoost(id, !page.boost_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    self.build_accent_slider(
                        format!(
                            "{}: {:>4.1} dB",
                            self.config.language.tr("Gain", "Ganancia"),
                            page.boost_db
                        ),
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
                                TextBlock::new()
                                    .text(
                                        self.config
                                            .language
                                            .tr("Smart volume", "Volumen inteligente"),
                                    )
                                    .font_size(16.0),
                                TextBlock::new()
                                    .text(self.config.language.tr(
                                        "Smooth sudden loudness spikes",
                                        "Suaviza picos repentinos de volumen",
                                    ))
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                page.smart_vol_enabled,
                                true,
                                self.config.language.tr("On", "Act."),
                                self.config.language.tr("Off", "Des."),
                                Msg::ToggleSmartVol(id, !page.smart_vol_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    self.build_accent_slider(
                        format!(
                            "{}: {:.2}",
                            self.config.language.tr("Level", "Nivel"),
                            page.smart_vol_level
                        ),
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
                                        .text(self.config.language.tr(
                                            "Voice noise cancellation",
                                            "Cancelación de ruido de voz",
                                        ))
                                        .font_size(16.0),
                                    TextBlock::new()
                                        .text(self.config.language.tr(
                                            "Adaptive broadband suppression for the virtual microphone path",
                                            "Supresión adaptativa de banda ancha para el micrófono virtual",
                                        ))
                                        .font_size(12.0)
                                        .foreground(self.muted_text()),
                                )),
                            self.build_accent_toggle(
                                None,
                                mic.ai_nc_enabled,
                                true,
                                self.config.language.tr("On", "Act."),
                                self.config.language.tr("Off", "Des."),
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
                            "{}: {:+.1} dB RMS · {}: {:+.1} dB",
                            self.config.language.tr("Live input", "Entrada en vivo"),
                            self.mic_meters.input_rms_db,
                            self.config.language.tr("Output peak", "Pico de salida"),
                            self.mic_meters.output_peak_db
                        ))
                        .font_size(12.0)
                        .foreground(self.muted_text()),
                    self.build_accent_slider(
                        format!(
                            "{}: {:>3.0}%",
                            self.config.language.tr("Strength", "Intensidad"),
                            mic.ai_nc_strength * 100.0
                        ),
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
                                TextBlock::new()
                                    .text(self.config.language.tr("Noise gate", "Puerta de ruido"))
                                    .font_size(16.0),
                                TextBlock::new()
                                    .text(self.config.language.tr(
                                        "Mute microphone below threshold between phrases",
                                        "Silencia el micrófono por debajo del umbral entre frases",
                                    ))
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                mic.gate_enabled,
                                true,
                                self.config.language.tr("On", "Act."),
                                self.config.language.tr("Off", "Des."),
                                Msg::ToggleGate(!mic.gate_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    self.build_accent_slider(
                        format!(
                            "{}: {:>4.0} dB  ({})",
                            self.config.language.tr("Threshold", "Umbral"),
                            mic.gate_threshold_db,
                            if self.mic_meters.gate_open {
                                self.config.language.tr("OPEN", "ABIERTA")
                            } else {
                                self.config.language.tr("CLOSED", "CERRADA")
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
                                TextBlock::new()
                                    .text(self.config.language.tr("Compressor", "Compresor"))
                                    .font_size(16.0),
                                TextBlock::new()
                                    .text(self.config.language.tr(
                                        "Keep vocal loudness consistent during loud peaks",
                                        "Mantiene el volumen vocal consistente en los picos fuertes",
                                    ))
                                    .font_size(12.0)
                                    .foreground(self.muted_text()),
                            )),
                            self.build_accent_toggle(
                                None,
                                mic.compressor_enabled,
                                true,
                                self.config.language.tr("On", "Act."),
                                self.config.language.tr("Off", "Des."),
                                Msg::ToggleCompressor(!mic.compressor_enabled),
                                ctx,
                            )
                            .grid_column(1),
                        )),
                    self.build_accent_slider(
                        format!(
                            "{}: {:>3.0}%  (GR {:+.1} dB)",
                            self.config.language.tr("Level", "Nivel"),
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
                                TextBlock::new()
                                    .text(self.config.language.tr("Mic", "Micrófono"))
                                    .font_size(28.0),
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
                let sel = self.config.playback_pages.get(&ch_id).and_then(|page| {
                    EQ_PRESETS.iter().position(|(_, vals)| {
                        vals.iter()
                            .zip(page.eq_gains_db.iter())
                            .all(|(a, b)| (a - b).abs() < 0.05)
                    })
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
        let is_m3 = self.active_tokens.meter_style == theme::MeterStyle::Expressive;
        let trigger = Border::new()
            .height(if is_m3 { 36.0 } else { 32.0 })
            .corner_radius(if is_m3 { 18.0 } else { 6.0 })
            .border_thickness(if is_m3 {
                if is_open { 1.5 } else { 0.0 }
            } else if is_open {
                1.5
            } else {
                1.0
            })
            .border_brush(border_col)
            .background(if is_m3 {
                to_winui_color(self.active_tokens.bg_subtle)
            } else {
                bg
            })
            .padding(windows_reactor::Thickness::new(
                if is_m3 { 14.0 } else { 10.0 },
                0.0,
                if is_m3 { 12.0 } else { 9.0 },
                0.0,
            ))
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

        let sl_track_h = self.active_tokens.slider_track_height;
        let sl_thumb_d = self.active_tokens.slider_thumb_size;
        let sl_bar_h = sl_thumb_d.max(22.0) + 2.0;
        let sl_track_top = (sl_bar_h - sl_track_h) * 0.5;
        let sl_thumb_top = (sl_bar_h - sl_thumb_d) * 0.5;
        let sl_track_r = sl_track_h * 0.5;
        let sl_thumb_r = sl_thumb_d * 0.5;
        let left_w = (t * track_w).clamp(0.0, track_w);
        let right_w = (track_w - left_w).max(0.0);
        let thumb_x = (left_w - sl_thumb_r).clamp(0.0, (track_w - sl_thumb_d).max(0.0));
        let header_text = header.into();
        let slider_id = slider_drag_id(&header_text, min, max, track_w);

        let active_gen = self
            .slider_drag
            .borrow()
            .filter(|d| d.slider_id == slider_id)
            .map(|_| self.slider_drag_gen.get());
        let drag_down = Rc::clone(&self.slider_drag);
        let drag_move = Rc::clone(&self.slider_drag);
        let drag_up = Rc::clone(&self.slider_drag);
        let gen_down = Rc::clone(&self.slider_drag_gen);
        let gen_move = Rc::clone(&self.slider_drag_gen);
        let gen_up = Rc::clone(&self.slider_drag_gen);
        let value_cb = ctx.callback(move |v: f64| on_change(v));
        let press_cb = value_cb.clone();
        let move_cb = value_cb.clone();
        let release_cb = value_cb.clone();
        let key_cb = value_cb;

        let mut bar = Border::new()
            .width(track_w)
            .height(22.0)
            .background(Color {
                a: 1,
                r: 0,
                g: 0,
                b: 0,
            })
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .capture_pointer_on_press(enabled)
            .is_tab_stop(enabled)
            .allow_focus_on_interaction(enabled)
            .focus_on_pointer_release(enabled)
            // Use routed callbacks so idle pointer hover never queues `Msg::Noop`
            // (which triggers a full view rebuild) and so release runs synchronously
            // before any queued `PointerCaptureLost` raised by `ReleasePointerCapture`.
            .on_pointer_pressed(RoutedCallback::new(move |ev: PointerEventInfo| {
                let accepted = {
                    let mut slot = drag_down.borrow_mut();
                    slider_pointer_pressed(
                        &mut slot,
                        &gen_down,
                        slider_id,
                        ev.pointer_id,
                        enabled,
                        ev.is_right_button_pressed,
                        ev.is_middle_button_pressed,
                    )
                };
                if accepted {
                    press_cb.call(slider_x_to_value(ev.x, track_w, min, max));
                }
                accepted
            }))
            .on_pointer_moved(RoutedCallback::new(move |ev: PointerEventInfo| {
                let accepted = {
                    let mut slot = drag_move.borrow_mut();
                    slider_pointer_moved(
                        &mut slot,
                        &gen_move,
                        slider_id,
                        ev.pointer_id,
                        enabled,
                        ev.is_left_button_pressed,
                    )
                };
                if accepted {
                    move_cb.call(slider_x_to_value(ev.x, track_w, min, max));
                }
                accepted
            }))
            .on_pointer_released(RoutedCallback::new(move |ev: PointerEventInfo| {
                let accepted = {
                    let mut slot = drag_up.borrow_mut();
                    slider_pointer_released(&mut slot, &gen_up, slider_id, ev.pointer_id, enabled)
                };
                if accepted {
                    release_cb.call(slider_x_to_value(ev.x, track_w, min, max));
                }
                accepted
            }))
            .on_preview_key_down(RoutedCallback::new(move |ev: KeyEventInfo| {
                if !enabled {
                    return false;
                }
                if let Some(next) = slider_key_step(ev.key, ev.modifiers, value, min, max) {
                    key_cb.call(next);
                    true
                } else {
                    false
                }
            }));
        // `windows-reactor` only exposes queued `Callback<()>` for capture-lost and cancel
        // events. Attach them only while this slider has an active gesture and bind them to
        // its generation so a stale queued event cannot clear a newer press on the same slider.
        if let Some(expected_gen) = active_gen {
            let drag_lost = Rc::clone(&self.slider_drag);
            let drag_cancel = Rc::clone(&self.slider_drag);
            let gen_lost = Rc::clone(&self.slider_drag_gen);
            let gen_cancel = Rc::clone(&self.slider_drag_gen);
            bar = bar
                .on_pointer_capture_lost(ctx.callback(move |()| {
                    let mut slot = drag_lost.borrow_mut();
                    slider_pointer_interrupted(&mut slot, &gen_lost, slider_id, expected_gen);
                    Msg::Noop
                }))
                .on_pointer_canceled(ctx.callback(move |()| {
                    let mut slot = drag_cancel.borrow_mut();
                    slider_pointer_interrupted(&mut slot, &gen_cancel, slider_id, expected_gen);
                    Msg::Noop
                }));
        }
        let bar = bar.content(
            Canvas::new()
                .width(track_w)
                .height(sl_bar_h)
                .is_hit_test_visible(false)
                .children((
                    Rectangle::new()
                        .width(left_w)
                        .height(sl_track_h)
                        .radius_x(sl_track_r)
                        .radius_y(sl_track_r)
                        .fill(fill_col)
                        .canvas_left(0.0)
                        .canvas_top(sl_track_top),
                    Rectangle::new()
                        .width(right_w)
                        .height(sl_track_h)
                        .radius_x(sl_track_r)
                        .radius_y(sl_track_r)
                        .fill(track_col)
                        .canvas_left(left_w)
                        .canvas_top(sl_track_top),
                    Border::new()
                        .width(sl_thumb_d)
                        .height(sl_thumb_d)
                        .corner_radius(sl_thumb_r)
                        .background(thumb_bg)
                        .border_brush(thumb_border)
                        .border_thickness(2.0)
                        .canvas_left(thumb_x)
                        .canvas_top(sl_thumb_top),
                )),
        );

        StackPanel::new()
            .spacing(4.0)
            .opacity(if enabled { 1.0 } else { 0.55 })
            .children((
                TextBlock::new()
                    .text(header_text)
                    .font_size(12.0)
                    .foreground(self.muted_text()),
                bar,
            ))
            .into()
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
        let titlebar_h = dev_bar::titlebar_height();
        let win_h = (win_h - titlebar_h).max(200.0);
        // Subtract the custom title-bar height so every popup hugs its trigger (4px gap).
        let ay_local = (ay - titlebar_h).max(0.0);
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

        let item_count = items.len();
        let hovered_idx = self.hovered_dropdown_item;
        let has_configure_footer = matches!(id, DropdownId::Device(_));
        // Same sliding accent-pill behavior as the sidebar: the single orange highlight
        // follows hover across all options (including Configure…) instead of staying stuck
        // on the selected item; when not hovering, it glides back to the selected item.
        // If nothing is selected, keep the pill at its last hovered row while it fades out.
        // The checkmark tick always stays on the selected item.
        let (pill_target_y, pill_visible) = dropdown_pill_state(
            hovered_idx,
            self.last_hovered_dropdown_item,
            selected,
            item_count,
            has_configure_footer,
            row_h,
        );
        let hover_pill = Border::new()
            .height(row_h)
            .corner_radius(5.0)
            .background(Color {
                a: if is_dark { 46 } else { 32 },
                r: accent.r,
                g: accent.g,
                b: accent.b,
            })
            .border_brush(Color {
                a: if is_dark { 64 } else { 44 },
                r: accent.r,
                g: accent.g,
                b: accent.b,
            })
            .border_thickness(1.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Top)
            .is_hit_test_visible(false)
            .translation(0.0, pill_target_y)
            .translation_transition(Duration::from_millis(160))
            .opacity(if pill_visible { 1.0 } else { 0.0 })
            .opacity_transition(Duration::from_millis(130));

        let mut rows: Vec<View> = Vec::with_capacity(item_count);
        for (idx, label) in items.into_iter().enumerate() {
            let is_sel = selected == Some(idx);
            let row = Border::new()
                .height(row_h)
                .corner_radius(5.0)
                .background(Color {
                    a: 0,
                    r: 0,
                    g: 0,
                    b: 0,
                })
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
            let configure_idx = item_count;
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
                    .on_pointer_entered(ctx.callback(move |_: PointerEventInfo| {
                        Msg::HoverDropdownItem(Some(configure_idx))
                    }))
                    .on_pointer_exited(
                        ctx.callback(|_: PointerEventInfo| Msg::HoverDropdownItem(None)),
                    )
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
            .content(Grid::new().children((hover_pill, list)))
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

    #[allow(dead_code)]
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
                                    .content(
                                        self.config
                                            .language
                                            .tr("Back to Mixer", "Volver al Mezclador"),
                                    )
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

        let lang = self.config.language;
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
                    localize_update_channel(self.config.update_channel, lang).to_owned(),
                    if info.setup_size > 0 {
                        format!("{mb:.1} MB")
                    } else {
                        lang.tr("Installer", "Instalador").to_owned()
                    },
                    notes,
                    true,
                )
            } else {
                (
                    format!("v{}", env!("CARGO_PKG_VERSION")),
                    localize_update_channel(self.config.update_channel, lang).to_owned(),
                    lang.tr("Up to date", "Actualizado").to_owned(),
                    installed_changelog_notes(lang).to_owned(),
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
                                        lang.tr(
                                            "Downloading & verifying…",
                                            "Descargando y verificando…",
                                        )
                                    } else {
                                        lang.tr("Install update", "Instalar actualización")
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
                    .content(lang.tr("Later", "Más tarde"))
                    .vertical_alignment(VerticalAlignment::Center)
                    .on_click(ctx.message(Msg::Navigate(Some("mixer".to_owned()))))
                    .into(),
            );
        } else {
            action_children.push(
                Button::new()
                    .content(lang.tr("Check for updates", "Buscar actualizaciones"))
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
                    .rows([GridLength::Auto, GridLength::Star(1.0), GridLength::Auto])
                    .row_spacing(16.0)
                    .children((
                        Grid::new()
                            .columns([GridLength::Star(1.0), GridLength::Auto])
                            .grid_row(0)
                            .children((
                                StackPanel::new().spacing(6.0).grid_column(0).children((
                                    TextBlock::new()
                                        .text(lang.tr("What's new", "Novedades"))
                                        .font_size(26.0),
                                    TextBlock::new()
                                        .text(if has_update {
                                            format!(
                                                "{}: v{}  →  {}: {} · {} · {} · {}",
                                                lang.tr("Current", "Actual"),
                                                env!("CARGO_PKG_VERSION"),
                                                lang.tr("New", "Nueva"),
                                                tag_label,
                                                channel_label,
                                                size_label,
                                                lang.tr("SHA-256 verified", "SHA-256 verificado"),
                                            )
                                        } else {
                                            format!(
                                                "{}: v{} · {} {channel_label} · {size_label}",
                                                lang.tr("Installed", "Instalada"),
                                                env!("CARGO_PKG_VERSION"),
                                                lang.tr("channel", "canal"),
                                            )
                                        })
                                        .font_size(12.0)
                                        .foreground(self.muted_text()),
                                )),
                                Button::new()
                                    .content(
                                        self.config
                                            .language
                                            .tr("Back to Mixer", "Volver al Mezclador"),
                                    )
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
                                    .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                                    .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                                    .content(StackPanel::new().spacing(8.0).children(note_views)),
                            ),
                        StackPanel::new().spacing(12.0).grid_row(2).children((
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

        // Unify "Current" badge with the real active physical bridge device (Master for all
        // playback channels until independent per-channel outputs exist, Mic for capture).
        let active_bridge_name: Option<String> = if active_ch == ChannelId::Mic {
            self.dsp
                .as_ref()
                .and_then(|dsp| {
                    dsp.target_mic
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .as_ref()
                        .map(|(_, name)| name.clone())
                })
                .or_else(|| {
                    self.selected_device_idx
                        .get(&ChannelId::Mic)
                        .and_then(|&i| self.capture_devices.get(i))
                        .map(|d| d.name.clone())
                })
        } else {
            self.dsp
                .as_ref()
                .and_then(|dsp| {
                    dsp.target_output
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .as_ref()
                        .map(|(_, name)| name.clone())
                })
                .or_else(|| {
                    self.selected_device_idx
                        .get(&ChannelId::Master)
                        .and_then(|&i| self.devices.get(i))
                        .map(|d| d.name.clone())
                })
        };
        let active_entry_idx: Option<usize> = active_bridge_name.as_deref().and_then(|name| {
            entries
                .iter()
                .position(|e| e.connected && e.name.eq_ignore_ascii_case(name))
        });
        let mut next_assigned = false;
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
                let es = lang.resolve() == AppLanguage::Spanish;
                let connector = entry.connector;
                let role_badge = if entry.connected {
                    connected_seen += 1;
                    if let Some(curr_idx) = active_entry_idx {
                        if idx == curr_idx {
                            Some(lang.tr("Current", "Actual"))
                        } else if !next_assigned {
                            next_assigned = true;
                            Some(lang.tr("Next", "Siguiente"))
                        } else {
                            None
                        }
                    } else {
                        match connected_seen {
                            1 => Some(lang.tr("Current", "Actual")),
                            2 => Some(lang.tr("Next", "Siguiente")),
                            _ => None,
                        }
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
                    let es = lang.resolve() == AppLanguage::Spanish;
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
    fn build_themes_body(&self, ctx: &ViewContext<Self>) -> View {
        let lang = self.config.language;
        let accent = self.accent_color();
        let active_id = if self.config.theme_id.is_empty() {
            theme::BuiltinTheme::Fluent.id()
        } else {
            self.config.theme_id.as_str()
        };

        let builtin_cards: Vec<View> = theme::BuiltinTheme::ALL
            .into_iter()
            .enumerate()
            .map(|(idx, builtin)| {
                let is_active = theme::BuiltinTheme::from_id(active_id) == Some(builtin);
                let id_str = builtin.id().to_string();
                let desc = match builtin {
                    theme::BuiltinTheme::Fluent => lang.tr(
                        "Default WinUI 3 look with crisp 8px cards and standard capsule meters",
                        "Aspecto WinUI 3 predeterminado con tarjetas de 8px y medidores estándar",
                    ),
                    theme::BuiltinTheme::Material3Expressive => lang.tr(
                        "Orange-seeded (#ff7a1a) tonal surfaces, 26px cards, thick sliders & expressive tonal meters",
                        "Superficies tonales naranjas (#ff7a1a), tarjetas de 26px, sliders gruesos y medidores expresivos",
                    ),
                };
                Border::new()
                    .corner_radius(self.active_tokens.radius_control.min(20.0))
                    .padding(14.0)
                    .background(if is_active {
                        Color {
                            a: 42,
                            r: accent.r,
                            g: accent.g,
                            b: accent.b,
                        }
                    } else {
                        self.subtle_surface()
                    })
                    .border_brush(if is_active {
                        accent
                    } else {
                        self.card_border()
                    })
                    .border_thickness(if is_active { 1.5 } else { 1.0 })
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .on_pointer_pressed(
                        ctx.callback(move |_: PointerEventInfo| Msg::SelectTheme(id_str.clone())),
                    )
                    .content(
                        StackPanel::new().spacing(4.0).children((
                            TextBlock::new()
                                .text(if is_active {
                                    format!("{}  ·  {}", builtin.label(), lang.tr("Active", "Activo"))
                                } else {
                                    builtin.label().to_string()
                                })
                                .font_size(14.0)
                                .foreground(if is_active {
                                    accent
                                } else {
                                    to_winui_color(self.active_tokens.text_primary)
                                }),
                            TextBlock::new()
                                .text(desc)
                                .font_size(11.5)
                                .text_wrapping(TextWrapping::Wrap)
                                .foreground(self.muted_text()),
                        )),
                    )
                    .grid_column(i32::try_from(idx).unwrap_or(0))
                    .into()
            })
            .collect();

        let custom_names = theme::list_custom_themes();
        let custom_section: View = if custom_names.is_empty() {
            TextBlock::new()
                .text(lang.tr(
                    "No custom .css themes saved yet. Use the editor below to create or import one.",
                    "Aún no hay temas .css guardados. Usa el editor de abajo para crear o importar uno.",
                ))
                .font_size(12.0)
                .foreground(self.muted_text())
                .into()
        } else {
            let rows: Vec<View> = custom_names
                .into_iter()
                .map(|name| {
                    let is_active = active_id == name;
                    let sel_name = name.clone();
                    let del_name = name.clone();
                    Border::new()
                        .corner_radius(self.active_tokens.radius_control.min(16.0))
                        .padding(10.0)
                        .background(if is_active {
                            Color {
                                a: 36,
                                r: accent.r,
                                g: accent.g,
                                b: accent.b,
                            }
                        } else {
                            self.subtle_surface()
                        })
                        .border_brush(if is_active {
                            accent
                        } else {
                            self.card_border()
                        })
                        .border_thickness(1.0)
                        .content(
                            Grid::new()
                                .columns([
                                    GridLength::Star(1.0),
                                    GridLength::Auto,
                                    GridLength::Auto,
                                ])
                                .column_spacing(8.0)
                                .children((
                                    TextBlock::new()
                                        .text(format!("{name}.css"))
                                        .font_size(13.0)
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .foreground(if is_active {
                                            accent
                                        } else {
                                            to_winui_color(self.active_tokens.text_primary)
                                        })
                                        .grid_column(0),
                                    Button::new()
                                        .content(if is_active {
                                            lang.tr("Active", "Activo")
                                        } else {
                                            lang.tr("Apply", "Aplicar")
                                        })
                                        .on_click(ctx.message(Msg::SelectTheme(sel_name)))
                                        .grid_column(1),
                                    Button::new()
                                        .content(lang.tr("Delete", "Eliminar"))
                                        .on_click(ctx.message(Msg::DeleteCustomTheme(del_name)))
                                        .grid_column(2),
                                )),
                        )
                        .into()
                })
                .collect();
            StackPanel::new().spacing(6.0).children(rows).into()
        };

        let status_view: View = if let Some(msg) = &self.theme_status_msg {
            TextBlock::new()
                .text(msg.clone())
                .font_size(12.0)
                .foreground(if self.theme_errors.is_empty() {
                    accent
                } else {
                    to_winui_color(self.active_tokens.danger)
                })
                .into()
        } else {
            Rectangle::new().width(0.0).height(0.0).into()
        };

        // Plain validation errors banner (no left vertical accent bars).
        let errors_view: View = if self.theme_errors.is_empty() {
            Rectangle::new().width(0.0).height(0.0).into()
        } else {
            let err_lines: String = self
                .theme_errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            let danger = to_winui_color(self.active_tokens.danger);
            Border::new()
                .background(Color {
                    a: 32,
                    r: danger.r,
                    g: danger.g,
                    b: danger.b,
                })
                .border_brush(danger)
                .border_thickness(1.0)
                .corner_radius(self.active_tokens.radius_control.min(16.0))
                .padding(12.0)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .content(
                    TextBlock::new()
                        .text(err_lines)
                        .font_size(12.0)
                        .text_wrapping(TextWrapping::Wrap)
                        .foreground(danger),
                )
                .into()
        };

        StackPanel::new()
            .spacing(16.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .children((
                TextBlock::new()
                    .text(lang.tr("Built-in themes", "Temas integrados"))
                    .font_size(14.0),
                Grid::new()
                    .columns([GridLength::Star(1.0), GridLength::Star(1.0)])
                    .column_spacing(12.0)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .children(builtin_cards),
                Rectangle::new()
                    .height(1.0)
                    .fill(self.card_border())
                    .horizontal_alignment(HorizontalAlignment::Stretch),
                Grid::new()
                    .columns([GridLength::Star(1.0), GridLength::Auto, GridLength::Auto, GridLength::Auto])
                    .column_spacing(8.0)
                    .children((
                        TextBlock::new()
                            .text(lang.tr("Custom CSS themes", "Temas CSS personalizados"))
                            .font_size(14.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(0),
                        Button::new()
                            .content(lang.tr("Import .css", "Importar .css"))
                            .on_click(ctx.message(Msg::ImportThemeFile))
                            .grid_column(1),
                        Button::new()
                            .content(lang.tr("Export .css", "Exportar .css"))
                            .on_click(ctx.message(Msg::ExportThemeFile))
                            .grid_column(2),
                        Button::new()
                            .content(lang.tr("Open folder", "Abrir carpeta"))
                            .on_click(ctx.message(Msg::OpenThemesFolder))
                            .grid_column(3),
                    )),
                custom_section,
                Rectangle::new()
                    .height(1.0)
                    .fill(self.card_border())
                    .horizontal_alignment(HorizontalAlignment::Stretch),
                TextBlock::new()
                    .text(lang.tr(
                        "CSS-subset editor (supports :root --rmx-* tokens + .rmx-card, .rmx-control, .rmx-slider, .rmx-meter)",
                        "Editor de subconjunto CSS (soporta tokens :root --rmx-* + .rmx-card, .rmx-control, .rmx-slider, .rmx-meter)",
                    ))
                    .font_size(12.0)
                    .text_wrapping(TextWrapping::Wrap)
                    .foreground(self.muted_text()),
                Grid::new()
                    .columns([GridLength::Star(1.0), GridLength::Auto, GridLength::Auto, GridLength::Auto])
                    .column_spacing(8.0)
                    .children((
                        TextBox::new()
                            .text(self.theme_editor_name.clone())
                            .placeholder_text("theme-name")
                            .on_text_changed(ctx.callback(|s: Rc<str>| Msg::SetThemeEditorName(s.to_string())))
                            .grid_column(0),
                        Button::new()
                            .content(lang.tr("Preview", "Vista previa"))
                            .on_click(ctx.message(Msg::PreviewThemeCss))
                            .grid_column(1),
                        Button::new()
                            .content(lang.tr("Save theme", "Guardar tema"))
                            .on_click(ctx.message(Msg::SaveCustomTheme))
                            .grid_column(2),
                        Button::new()
                            .content(lang.tr("Reset to Fluent", "Restablecer a Fluent"))
                            .on_click(ctx.message(Msg::ResetThemeEditorToBuiltin(
                                theme::BuiltinTheme::Fluent,
                            )))
                            .grid_column(3),
                    )),
                TextBox::new()
                    .text(self.theme_editor_css.clone())
                    .accepts_return(true)
                    .text_wrapping(TextWrapping::Wrap)
                    .min_height(210.0)
                    .on_text_changed(ctx.callback(|s: Rc<str>| Msg::SetThemeEditorCss(s.to_string()))),
                status_view,
                errors_view,
            ))
            .into()
    }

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
                    SettingsCategory::Themes => (
                        "\u{E771}",
                        lang.tr("Themes", "Temas"),
                        lang.tr(
                            "Built-in themes (Fluent / Material 3 Expressive) and custom CSS-subset user themes",
                            "Temas integrados (Fluent / Material 3 Expressive) y temas personalizados con CSS",
                        ),
                        self.build_themes_body(ctx),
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
            let categories: [(SettingsCategory, &'static str, &str, &str); 4] = [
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
                    SettingsCategory::Themes,
                    "\u{E771}",
                    lang.tr("Themes", "Temas"),
                    lang.tr(
                        "Fluent (default), Material 3 Expressive, and custom CSS-subset themes",
                        "Fluent (predeterminado), Material 3 Expressive y temas CSS personalizados",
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
        fader_clear_drag(&mut self.dragging_fader.borrow_mut(), &self.fader_drag_gen);
        self.pull_shared_channel_state();
        self.apply_pending_master_after_attach();
        self.config.capture_states(&self.states);
        self.config.chat_mix_balance = self.chat_mix.balance();
        self.config.save();
        clear_config_dirty();
        let mut shared = self.shared.borrow_mut();
        shared.config = self.config.clone();
        shared.states.clone_from(&self.states);
        shared.live_controls = None;
        shared.live_mic_config = None;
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

impl RustMixWinUi {
    /// Pulls canonical channel volumes/mutes from `SharedAudio` into the main window
    /// without fighting an actively dragged main-window fader or emitting feedback loops.
    /// Keeps updates pending whenever audio isn't ready yet or a channel matches `dragging_fader`.
    fn pull_shared_channel_state(&mut self) -> bool {
        let audio_ready = self.audio.is_some() || self.virtual_host.is_some() || self.dsp.is_some();
        let Some(ready_ids) = ({
            let mut shared = self.shared.borrow_mut();
            pull_shared_state_into(
                &mut self.config,
                &mut self.states,
                &mut shared,
                &mut self.synced_state_rev,
                self.dragging_fader.borrow().map(|d| d.channel),
                audio_ready,
            )
        }) else {
            return false;
        };
        for id in ready_ids {
            self.apply_channel_audio(id);
        }
        true
    }

    /// Replays every channel's current canonical controls after runtime adoption
    /// (skipping Master until background attach finishes, and skipping any channel
    /// whose tray update is still deferred behind an active main-window drag).
    fn replay_channel_controls_after_adopt(&mut self) {
        let attach_ready = {
            let startup = std::sync::Arc::clone(&self.shared.borrow().startup);
            startup.lock().ok().is_some_and(|st| st.attach_complete)
        };
        let deferred_drag = {
            let shared = self.shared.borrow();
            self.dragging_fader
                .borrow()
                .map(|d| d.channel)
                .filter(|id| shared.pending_audio_sync.contains(id))
        };
        let channel_ids: Vec<ChannelId> = self.channels.iter().map(|c| c.id).collect();
        for id in channel_ids {
            if deferred_drag == Some(id) {
                continue;
            }
            if id == ChannelId::Master && !attach_ready {
                continue;
            }
            self.apply_channel_audio(id);
        }
        if attach_ready && deferred_drag != Some(ChannelId::Master) {
            let startup = std::sync::Arc::clone(&self.shared.borrow().startup);
            if let Ok(mut st) = startup.lock() {
                st.apply_master_pending = false;
            }
        }
    }

    /// Handles the background attach-completion signal by applying the current
    /// canonical Master gain/mute instead of letting the attach thread restore a
    /// stale startup snapshot over live user edits.
    fn apply_pending_master_after_attach(&mut self) {
        if self.virtual_host.is_none() && self.audio.is_none() {
            return;
        }
        let should_apply = {
            let shared = self.shared.borrow();
            let deferred_master = self
                .dragging_fader
                .borrow()
                .is_some_and(|d| d.channel == ChannelId::Master)
                && shared.pending_audio_sync.contains(&ChannelId::Master);
            if deferred_master {
                false
            } else if let Ok(mut st) = shared.startup.lock() {
                take_pending_master_after_attach(&mut st)
            } else {
                false
            }
        };
        if should_apply {
            let (m_vol, m_muted) = canonical_master_controls(&self.config, &self.states);
            self.apply_channel_audio(ChannelId::Master);
            log_line(&format!(
                "[startup] unmuted_after_attach master={:.0}% muted={m_muted}",
                m_vol * 100.0
            ));
        }
    }
}

impl Component for RustMixWinUi {
    type Input = SharedWindowInput;
    type Message = Msg;

    fn create(input: &SharedWindowInput, context: &ComponentContext<Self>) -> Self {
        let t_win = Instant::now();
        log_line("RustMix WinUI 3 main window opening");
        let (runtime, config, channels, states, cached_pb, cached_cap, synced_state_rev) = {
            let mut shared = input.shared.borrow_mut();
            let rt = shared.runtime.take();
            if let Some(ref r) = rt {
                shared.live_controls = r.virtual_host.as_ref().map(VirtualAudioHost::controls);
                shared.live_mic_config =
                    r.dsp.as_ref().map(|d| std::sync::Arc::clone(&d.mic_config));
            }
            let cpb = shared.config.cached_playback_names.clone();
            let ccap = shared.config.cached_capture_names.clone();
            (
                rt,
                shared.config.clone(),
                shared.channels.clone(),
                shared.states.clone(),
                cpb,
                ccap,
                shared.state_rev,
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

        let (active_tokens, theme_errors) = resolve_active_theme(&config);
        let initial_css = active_tokens.to_css();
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
            dragging_fader: Rc::new(RefCell::new(None)),
            fader_drag_gen: Rc::new(Cell::new(0)),
            dragging_eq: None,
            chat_mix: ChatMix::new(config.chat_mix_balance),
            defaults: DefaultEndpointStatus::default(),
            defaults_checked: false,
            last_defaults_check: None,
            banner_anim: 0.0,
            banner_anim_gen: 0,
            banner_anim_track: None,
            banner_last_is_startup: false,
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
            last_hovered_dropdown_item: None,
            slider_drag: Rc::new(RefCell::new(None)),
            slider_drag_gen: Rc::new(Cell::new(0)),
            synced_state_rev,
            dev_copy_feedback: None,
            hovered_copy_logs: false,
            config,
            updater_state: std::sync::Arc::new(std::sync::Mutex::new(UpdaterUiState::default())),
            active_tokens,
            theme_errors,
            theme_editor_name: "my-theme".to_string(),
            theme_editor_css: initial_css,
            theme_status_msg: None,
        };
        if app.config.check_updates_on_startup {
            app.spawn_update_check();
        }
        if app.audio.is_some() {
            app.sync_all_dsp();
            app.refresh_audio();
        } else {
            // Pre-populate selected indices from cached devices so the Mixer does not
            // flash "Select device" while the background audio engine initializes.
            for ch in &app.channels {
                let is_capture = ch.kind == ChannelKind::Capture;
                let cached_devs = if is_capture {
                    &app.config.cached_capture_devices
                } else {
                    &app.config.cached_playback_devices
                };
                let cached_names = if is_capture {
                    &app.cached_capture_names
                } else {
                    &app.cached_playback_names
                };
                let saved_id = app.config.selected_devices.get(&ch.id).map(String::as_str);
                if let Some(idx) = resolve_cached_device_index(
                    cached_devs,
                    cached_names,
                    saved_id,
                    is_capture,
                    &app.config.device_manager,
                    ch.id,
                ) {
                    app.selected_device_idx.insert(ch.id, idx);
                }
            }
        }
        // Start banner animation settled at its initial state so opening Mixer does not flash.
        let initial_startup = app.startup_banner_info().is_some();
        app.banner_last_is_startup = initial_startup;
        app.banner_anim = if app.infobar_target_visible() {
            1.0
        } else {
            0.0
        };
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

    fn input_changed(&mut self, _input: &SharedWindowInput, _context: &ComponentContext<Self>) {
        self.pull_shared_channel_state();
        self.apply_pending_master_after_attach();
    }

    #[allow(clippy::too_many_lines)]
    fn update(&mut self, msg: Msg, context: &ComponentContext<Self>) {
        if !matches!(msg, Msg::Noop) {
            self.pull_shared_channel_state();
        }
        let mut save_config = false;
        let mut sync_app = false;
        let mut fader_edited: Option<ChannelId> = None;
        let mut sync_volume_only: Option<(ChannelId, f32)> = None;
        match msg {
            Msg::Noop => {}
            Msg::Tick => {
                // Poll non-blocking Auto-set defaults reply without freezing the UI thread.
                if let Some(rx) = self.pending_defaults_rx.take() {
                    match rx.try_recv() {
                        Ok(Ok(status)) if status.all_configured() => {
                            self.defaults = status;
                            self.defaults_checked = true;
                            self.pending_auto_defaults_until = None;
                            self.banner_note = None;
                        }
                        Ok(Ok(status)) => {
                            self.defaults = status;
                            self.defaults_checked = true;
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
                // Clear temporary "Logs copied" / "Copy failed" feedback in the dev top bar.
                // Keep expanded and roll back to "Copy logs" if the cursor is still over it.
                if dev_bar::IS_DEV_BUILD
                    && let Some((_, at)) = self.dev_copy_feedback
                    && at.elapsed() >= Duration::from_millis(2400)
                {
                    #[cfg(target_os = "windows")]
                    {
                        let tb_h = dev_bar::titlebar_height();
                        let hit_w = copy_logs_expanded_hit_width(self.dev_copy_feedback);
                        self.hovered_copy_logs =
                            flyout_win32::cursor_client_dip().is_some_and(|(cx, cy, ww, _)| {
                                cx >= ww - (144.0 + hit_w)
                                    && cx < ww - 144.0
                                    && cy >= 0.0
                                    && cy < tb_h
                            });
                    }
                    self.dev_copy_feedback = None;
                }
                // Guard against missed pointer-exit when moving from the Copy logs caption control
                // directly into native Win32 Minimize/Maximize/Close buttons.
                #[cfg(target_os = "windows")]
                if dev_bar::IS_DEV_BUILD && self.hovered_copy_logs {
                    let tb_h = dev_bar::titlebar_height();
                    let hit_w = copy_logs_expanded_hit_width(self.dev_copy_feedback);
                    let inside =
                        flyout_win32::cursor_client_dip().is_some_and(|(cx, cy, ww, _)| {
                            cx >= ww - (144.0 + hit_w) && cx < ww - 144.0 && cy >= 0.0 && cy < tb_h
                        });
                    if !inside {
                        self.hovered_copy_logs = false;
                    }
                }
                // Close open custom dropdown on Escape.
                #[cfg(target_os = "windows")]
                if self.open_dropdown.is_some() && flyout_win32::escape_pressed() {
                    self.open_dropdown = None;
                    self.hovered_dropdown_item = None;
                    self.last_hovered_dropdown_item = None;
                }
                // Handle Enter (commit) and Esc (cancel) while editing inline channel %.
                #[cfg(target_os = "windows")]
                if let Some(edit_id) = self.editing_vol {
                    if flyout_win32::escape_pressed() {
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
                            if let Some(state) = self.states.iter_mut().find(|s| s.id == edit_id) {
                                state.set_volume(vol.min(1.0));
                            }
                            self.config.channel_volumes.insert(edit_id, vol);
                            self.apply_channel_audio(edit_id);
                            fader_edited = Some(edit_id);
                            save_config = true;
                            sync_app = true;
                        }
                        self.editing_vol = None;
                        self.editing_vol_text.clear();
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
                                st.ready_controls = None;
                                st.ready_mic_config = None;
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
                    {
                        let mut shared = self.shared.borrow_mut();
                        shared.live_controls =
                            self.virtual_host.as_ref().map(VirtualAudioHost::controls);
                        shared.live_mic_config = self
                            .dsp
                            .as_ref()
                            .map(|d| std::sync::Arc::clone(&d.mic_config));
                    }
                    if !startup_in_progress && !startup_stage.is_empty() {
                        self.virtual_status = startup_stage;
                    } else if !self.virtual_status.contains("attached") {
                        self.virtual_status = rt.virtual_status;
                    }
                    self.status = rt.status;
                    self.pull_shared_channel_state();
                    self.sync_all_dsp();
                    self.replay_channel_controls_after_adopt();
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
                // Retry default endpoint verification if it hasn't succeeded yet.
                if !self.defaults_checked
                    && self
                        .last_defaults_check
                        .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
                    && let Some(audio) = self.audio.as_ref()
                {
                    self.last_defaults_check = Some(Instant::now());
                    match audio.check_rustmix_defaults() {
                        Ok(status) => {
                            self.defaults = status;
                            self.defaults_checked = true;
                            if self.defaults.all_configured() {
                                self.banner_note = None;
                            }
                        }
                        Err(err) => {
                            log_line(&format!(
                                "[audio] check_rustmix_defaults retry failed: {err}"
                            ));
                        }
                    }
                }
                // Live hot-plug check: detect disconnected/reconnected headphones & mics every ~1.2s
                // and auto-switch ALL channels + physical WASAPI bridge immediately.
                if self.last_device_auto_check.elapsed() >= Duration::from_millis(3000)
                    && let Some(audio) = self.audio.as_ref()
                {
                    self.last_device_auto_check = Instant::now();
                    let (new_pb_opt, new_cap_opt, defaults_res_opt) = {
                        let new_pb_opt = audio.list_devices().ok().map(dedup_physical_devices);
                        let new_cap_opt = audio
                            .list_capture_devices()
                            .ok()
                            .map(dedup_physical_devices);
                        let pb_changed = new_pb_opt
                            .as_ref()
                            .is_some_and(|new_pb| device_list_changed(&self.devices, new_pb));
                        let cap_changed = new_cap_opt.as_ref().is_some_and(|new_cap| {
                            device_list_changed(&self.capture_devices, new_cap)
                        });
                        let defaults_res_opt = if pb_changed || cap_changed {
                            Some(audio.check_rustmix_defaults())
                        } else {
                            None
                        };
                        (
                            pb_changed.then_some(new_pb_opt).flatten(),
                            cap_changed.then_some(new_cap_opt).flatten(),
                            defaults_res_opt,
                        )
                    };
                    if new_pb_opt.is_some() || new_cap_opt.is_some() {
                        let pb_updated = new_pb_opt.is_some();
                        let cap_updated = new_cap_opt.is_some();
                        if let Some(new_pb) = new_pb_opt {
                            self.devices = new_pb;
                        }
                        if let Some(new_cap) = new_cap_opt {
                            self.capture_devices = new_cap;
                        }
                        self.update_cached_device_lists(pb_updated, cap_updated);
                        let live_pb_names: Vec<String> =
                            self.devices.iter().map(|d| d.name.clone()).collect();
                        let live_cap_names: Vec<String> = self
                            .capture_devices
                            .iter()
                            .map(|d| d.name.clone())
                            .collect();
                        let all_pb = rustmix_audio::enumerate_all_endpoints_with_bus(false)
                            .unwrap_or_default();
                        let all_cap = rustmix_audio::enumerate_all_endpoints_with_bus(true)
                            .unwrap_or_default();
                        // Merge full endpoint metadata first (for disconnected BT & connector icons),
                        // then re-apply live connected truth so unplugged devices are never stale.
                        self.config
                            .device_manager
                            .merge_all_endpoints_with_bus(&all_pb, &all_cap);
                        self.config.device_manager.sync_connected_devices_partial(
                            pb_updated.then_some(live_pb_names.as_slice()),
                            cap_updated.then_some(live_cap_names.as_slice()),
                        );
                        self.apply_device_manager_priority_all_channels();
                        if let Some(Ok(status)) = defaults_res_opt {
                            self.defaults = status;
                            self.defaults_checked = true;
                            self.last_defaults_check = Some(Instant::now());
                            if self.defaults.all_configured() {
                                self.banner_note = None;
                            }
                        }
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
                                self.defaults_checked = true;
                                self.pending_auto_defaults_until = None;
                                self.banner_note = None;
                            }
                            Ok(status) => {
                                self.defaults = status;
                                self.defaults_checked = true;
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
                let now = Instant::now();
                let dt_s = now
                    .duration_since(self.last_meter_tick)
                    .as_secs_f32()
                    .clamp(0.001, 0.25);
                self.last_meter_tick = now;

                let mut any_meter_active = false;
                let startup_vis = self.startup_banner_info().is_some();
                if startup_vis {
                    self.banner_last_is_startup = true;
                } else if should_show_defaults_banner(
                    self.defaults_checked,
                    self.audio.is_some(),
                    &self.defaults,
                ) {
                    self.banner_last_is_startup = false;
                }
                let banner_target = self.infobar_target_visible();
                self.start_banner_transition(banner_target, context);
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
                    if !self.ring_origin.is_empty() {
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
                    slider_clear_drag(&mut self.slider_drag.borrow_mut(), &self.slider_drag_gen);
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
                        slider_clear_drag(
                            &mut self.slider_drag.borrow_mut(),
                            &self.slider_drag_gen,
                        );
                    }
                }
            }
            Msg::RefreshAudio => self.refresh_audio(),
            Msg::BannerAnimTick(anim_gen) => {
                if anim_gen != self.banner_anim_gen {
                    return;
                }
                if let Some((started_at, from, target)) = self.banner_anim_track {
                    let (next, active) =
                        eval_banner_anim(from, target, started_at.elapsed().as_secs_f64());
                    self.banner_anim = next;
                    if active {
                        context.spawn_background(move |token| {
                            std::thread::sleep(Duration::from_millis(BANNER_ANIM_TICK_MS));
                            let _ = token;
                            Msg::BannerAnimTick(anim_gen)
                        });
                    } else {
                        self.banner_anim_track = None;
                    }
                }
            }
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
                        fader_edited = Some(id);
                        save_config = true;
                        sync_app = true;
                    }
                    self.editing_vol = None;
                    self.editing_vol_text.clear();
                }
            }
            Msg::FaderPointerDown {
                id,
                pointer_id: _,
                y,
                height,
            } => {
                let vol = fader_volume_from_pointer(y, height);
                if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                    state.set_volume(vol.min(1.0));
                }
                self.config.channel_volumes.insert(id, vol);
                self.apply_channel_audio(id);
                fader_edited = Some(id);
                sync_volume_only = Some((id, vol));
            }
            Msg::FaderPointerMove {
                id,
                pointer_id: _,
                y,
                height,
                pressed,
            } => {
                if pressed {
                    let vol = fader_volume_from_pointer(y, height);
                    if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                        state.set_volume(vol.min(1.0));
                    }
                    self.config.channel_volumes.insert(id, vol);
                    self.apply_channel_audio(id);
                    fader_edited = Some(id);
                    sync_volume_only = Some((id, vol));
                } else {
                    fader_clear_drag(&mut self.dragging_fader.borrow_mut(), &self.fader_drag_gen);
                    self.pull_shared_channel_state();
                    self.apply_pending_master_after_attach();
                }
            }
            Msg::FaderPointerUp {
                id,
                pointer_id: _,
                y,
                height,
            } => {
                let vol = fader_volume_from_pointer(y, height);
                if let Some(state) = self.states.iter_mut().find(|s| s.id == id) {
                    state.set_volume(vol.min(1.0));
                }
                self.config.channel_volumes.insert(id, vol);
                self.apply_channel_audio(id);
                fader_edited = Some(id);
                sync_volume_only = Some((id, vol));
                self.apply_pending_master_after_attach();
            }
            Msg::FaderPointerCancel(id) => {
                if self
                    .dragging_fader
                    .borrow()
                    .is_some_and(|d| d.channel == id)
                {
                    fader_clear_drag(&mut self.dragging_fader.borrow_mut(), &self.fader_drag_gen);
                }
            }
            Msg::EqGraphPointerDown { id, x, y } => {
                let page = self.config.playback_pages.entry(id).or_default();
                if page.eq_enabled {
                    let band = eq_x_to_band(x);
                    let db = eq_y_to_db(y);
                    self.dragging_eq = Some((id, band));
                    page.eq_gains_db[band] = db;
                    self.sync_channel_dsp(id);
                    save_config = true;
                }
            }
            Msg::EqGraphPointerMove {
                id,
                x: _,
                y,
                pressed,
            } => {
                if let Some((drag_id, band)) = self.dragging_eq
                    && drag_id == id
                    && pressed
                {
                    let page = self.config.playback_pages.entry(id).or_default();
                    if page.eq_enabled {
                        page.eq_gains_db[band] = eq_y_to_db(y);
                        self.sync_channel_dsp(id);
                        save_config = true;
                    }
                } else if !pressed {
                    self.dragging_eq = None;
                }
            }
            Msg::EqGraphPointerUp => {
                self.dragging_eq = None;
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
                self.refresh_theme_tokens();
                save_config = true;
                sync_app = true;
            }
            Msg::SetThemeMode(mode) => {
                self.config.theme_mode = Some(mode);
                if mode != ThemeMode::System {
                    self.config.dark_mode = mode == ThemeMode::Dark;
                }
                self.refresh_theme_tokens();
                save_config = true;
                sync_app = true;
            }
            Msg::SelectTheme(theme_id) => {
                self.config.theme_id = theme_id;
                self.refresh_theme_tokens();
                self.theme_editor_css = self.active_tokens.to_css();
                self.theme_status_msg = Some(if self.theme_errors.is_empty() {
                    format!(
                        "Active theme: {}",
                        if self.config.theme_id.is_empty() {
                            "fluent"
                        } else {
                            &self.config.theme_id
                        }
                    )
                } else {
                    "Theme failed validation — fell back to built-in Fluent theme.".to_string()
                });
                save_config = true;
                sync_app = true;
            }
            Msg::SetThemeEditorName(name) => {
                self.theme_editor_name = name;
            }
            Msg::SetThemeEditorCss(css) => {
                self.theme_editor_css = css;
            }
            Msg::PreviewThemeCss => {
                let is_dark = self.config.effective_theme() != ThemeMode::Light;
                let base = theme::ThemeTokens::builtin(
                    theme::BuiltinTheme::from_id(&self.config.theme_id)
                        .unwrap_or(theme::BuiltinTheme::Material3Expressive),
                    is_dark,
                    self.config.accent_rgb,
                );
                let res = theme::parse_theme_css(&base, &self.theme_editor_css);
                self.theme_errors = res.errors;
                if self.theme_errors.is_empty() {
                    self.active_tokens = res.tokens;
                    self.theme_status_msg =
                        Some("Preview applied (click Save to keep).".to_string());
                } else {
                    self.active_tokens = base;
                    self.theme_status_msg =
                        Some("CSS validation errors — using built-in fallback.".to_string());
                }
            }
            Msg::SaveCustomTheme => {
                let is_dark = self.config.effective_theme() != ThemeMode::Light;
                let base = theme::ThemeTokens::builtin(
                    theme::BuiltinTheme::Fluent,
                    is_dark,
                    self.config.accent_rgb,
                );
                let res = theme::parse_theme_css(&base, &self.theme_editor_css);
                if !res.errors.is_empty() {
                    self.theme_errors = res.errors;
                    self.theme_status_msg = Some("Fix CSS errors before saving.".to_string());
                } else {
                    match theme::save_custom_theme_css(
                        &self.theme_editor_name,
                        &self.theme_editor_css,
                    ) {
                        Ok(path) => {
                            let stem = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("custom")
                                .to_string();
                            self.config.theme_id = stem.clone();
                            self.theme_errors.clear();
                            self.active_tokens = res.tokens;
                            self.theme_status_msg = Some(format!("Saved & activated '{stem}'."));
                            save_config = true;
                            sync_app = true;
                        }
                        Err(err) => {
                            self.theme_status_msg = Some(format!("Save failed: {err}"));
                        }
                    }
                }
            }
            Msg::DeleteCustomTheme(name) => {
                if let Err(err) = theme::delete_custom_theme(&name) {
                    self.theme_status_msg = Some(format!("Delete failed: {err}"));
                } else {
                    if self.config.theme_id == name {
                        self.config.theme_id = theme::BuiltinTheme::Fluent.id().to_string();
                        save_config = true;
                        sync_app = true;
                    }
                    self.refresh_theme_tokens();
                    self.theme_status_msg = Some(format!("Deleted theme '{name}'."));
                }
            }
            Msg::ResetThemeEditorToBuiltin(builtin) => {
                let is_dark = self.config.effective_theme() != ThemeMode::Light;
                let tokens = theme::ThemeTokens::builtin(builtin, is_dark, self.config.accent_rgb);
                self.config.theme_id = builtin.id().to_string();
                self.active_tokens = tokens.clone();
                self.theme_errors.clear();
                self.theme_editor_css = tokens.to_css();
                self.theme_status_msg = Some(format!("Reset to {}.", builtin.label()));
                save_config = true;
                sync_app = true;
            }
            Msg::ImportThemeFile =>
            {
                #[cfg(target_os = "windows")]
                if let Some(path) = theme_file_dialog::open_css() {
                    match theme::import_theme_from_path(&path) {
                        Ok((name, css)) => {
                            self.theme_editor_name = name;
                            self.theme_editor_css = css;
                            self.theme_status_msg = Some(format!(
                                "Imported '{}' — click Preview or Save.",
                                path.display()
                            ));
                        }
                        Err(err) => {
                            self.theme_status_msg = Some(format!("Import failed: {err}"));
                        }
                    }
                }
            }
            Msg::ExportThemeFile => {
                #[cfg(target_os = "windows")]
                if let Some(path) = theme_file_dialog::save_css(&self.theme_editor_name) {
                    match theme::export_theme_to_path(&self.theme_editor_css, &path) {
                        Ok(()) => {
                            self.theme_status_msg =
                                Some(format!("Exported to '{}'.", path.display()));
                        }
                        Err(err) => {
                            self.theme_status_msg = Some(format!("Export failed: {err}"));
                        }
                    }
                }
            }
            Msg::OpenThemesFolder => {
                let dir = theme::themes_dir();
                let _ = fs::create_dir_all(&dir);
                #[cfg(target_os = "windows")]
                let _ = Command::new("explorer.exe").arg(&dir).spawn();
            }
            Msg::SetBackdrop(kind) => {
                self.config.backdrop = kind;
                save_config = true;
                sync_app = true;
            }
            Msg::SetAccent(rgb) => {
                self.config.accent_rgb = rgb;
                self.refresh_theme_tokens();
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
                self.last_hovered_dropdown_item = None;
            }
            Msg::OpenDeviceManagerForChannel(ch_id) => {
                self.open_dropdown = None;
                self.hovered_dropdown_item = None;
                self.last_hovered_dropdown_item = None;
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
                self.config.save();
                save_config = true;
            }
            Msg::ToggleOnlyConnectedDevices(on) => {
                self.config.device_manager.only_connected_devices = on;
                self.config.save();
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
                self.config.save();
                save_config = true;
            }
            Msg::RestoreDevice(name) => {
                self.config.device_manager.restore_device(&name);
                self.refresh_audio();
                self.config.save();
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
                self.config.save();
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
                        self.config.save();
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
                    self.last_hovered_dropdown_item = None;
                } else {
                    #[cfg(target_os = "windows")]
                    let (ax, ay, ww, wh) =
                        flyout_win32::cursor_client_dip().unwrap_or((360.0, 220.0, 1280.0, 720.0));
                    #[cfg(not(target_os = "windows"))]
                    let (ax, ay, ww, wh) = (360.0, 220.0, 1280.0, 720.0);
                    self.open_dropdown = Some((id, ax, ay, ww, wh));
                    self.hovered_dropdown_item = None;
                    self.last_hovered_dropdown_item = None;
                }
            }
            Msg::CloseDropdown => {
                self.open_dropdown = None;
                self.hovered_dropdown_item = None;
                self.last_hovered_dropdown_item = None;
            }
            Msg::HoverDropdownItem(idx) => {
                self.hovered_dropdown_item = idx;
                if let Some(i) = idx {
                    self.last_hovered_dropdown_item = Some(i);
                }
            }
            Msg::PickDropdownItem { id, index } => {
                self.open_dropdown = None;
                self.hovered_dropdown_item = None;
                self.last_hovered_dropdown_item = None;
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
            Msg::CopyDevLogs => {
                if !dev_bar::IS_DEV_BUILD {
                    return;
                }
                #[cfg(target_os = "windows")]
                let owner_hwnd = flyout_win32::main_window_hwnd();
                #[cfg(not(target_os = "windows"))]
                let owner_hwnd = 0;
                let ok =
                    match dev_bar::copy_logs_to_clipboard(&dev_bar::log_file_path(), owner_hwnd) {
                        Ok(()) => true,
                        Err(err) => {
                            log_line(&format!("Top bar: failed to copy logs to clipboard: {err}"));
                            false
                        }
                    };
                self.dev_copy_feedback = Some((ok, Instant::now()));
                self.hovered_copy_logs = false;
            }
            Msg::HoverCopyLogs(hovered) => {
                if dev_bar::IS_DEV_BUILD {
                    self.hovered_copy_logs = hovered;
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
                                Ok((installer_path, expected_sha256)) => {
                                    log_line(&format!(
                                        "Updater verified SHA-256 for {}; launching installer with visible progress (/UPDATE)",
                                        info.tag
                                    ));
                                    let _ = std::fs::copy(
                                        &cfg_path,
                                        cfg_path.with_extension("json.bak"),
                                    );
                                    match updater::launch_silent_installer(
                                        &installer_path,
                                        &expected_sha256,
                                    ) {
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
                if let Some(dev) = list.get(index).cloned() {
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
                    if !is_virtual_device(&dev.name) {
                        self.config.device_manager.promote_priority(id, &dev.name);
                        // Single physical output bridge follows Master priority; keep all playback
                        // channels aligned so hotplug/restart never reverts the manual selection.
                        if id != ChannelId::Mic {
                            self.config
                                .device_manager
                                .promote_priority(ChannelId::Master, &dev.name);
                            for ch in [
                                ChannelId::Master,
                                ChannelId::Game,
                                ChannelId::Chat,
                                ChannelId::Media,
                                ChannelId::Aux,
                            ] {
                                self.selected_device_idx.insert(ch, index);
                                self.config.selected_devices.insert(ch, dev.id.clone());
                            }
                        }
                    }
                    self.config.save();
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
            Msg::ApplyEqPreset(id, preset_idx) => {
                if let Some(&(_, gains)) = EQ_PRESETS.get(preset_idx) {
                    let page = self.config.playback_pages.entry(id).or_default();
                    page.eq_gains_db = gains;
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
                let preserved_drag = self
                    .dragging_fader
                    .borrow()
                    .map(|d| d.channel)
                    .filter(|id| {
                        fader_edited != Some(*id) && shared.pending_audio_sync.contains(id)
                    });
                if let Some(edited_id) = fader_edited {
                    shared.pending_audio_sync.retain(|&ch| ch != edited_id);
                }
                let preserved_vol =
                    preserved_drag.and_then(|id| shared.config.channel_volumes.get(&id).copied());
                let preserved_state_vol = preserved_drag.and_then(|id| {
                    shared
                        .states
                        .iter()
                        .find(|s| s.id == id)
                        .map(ChannelState::volume)
                });
                shared.config = self.config.clone();
                shared.states.clone_from(&self.states);
                if let Some(drag_id) = preserved_drag {
                    if let Some(v) = preserved_vol {
                        shared.config.channel_volumes.insert(drag_id, v);
                    } else {
                        shared.config.channel_volumes.remove(&drag_id);
                    }
                    if let Some(sv) = preserved_state_vol
                        && let Some(st) = shared.states.iter_mut().find(|s| s.id == drag_id)
                    {
                        st.set_volume(sv);
                    }
                }
                shared.state_rev = shared.state_rev.wrapping_add(1);
                if preserved_drag.is_none() {
                    self.synced_state_rev = shared.state_rev;
                }
            }
            let _ = self.app_sender.send(AppMsg::SyncFromWindow);
        } else if let Some((id, vol)) = sync_volume_only {
            {
                let mut shared_ref = self.shared.borrow_mut();
                let shared = &mut *shared_ref;
                apply_channel_volume_to_shared(&mut shared.config, &mut shared.states, id, vol);
                // Mirror concurrent tray mute changes back into Mixer state.
                self.config
                    .channel_mutes
                    .clone_from(&shared.config.channel_mutes);
                for st in &mut self.states {
                    if let Some(&muted) = shared.config.channel_mutes.get(&st.id) {
                        st.muted = muted;
                    }
                }
            }
            mark_config_dirty();
            let _ = self.app_sender.send(AppMsg::SyncFromWindow);
        }
    }

    fn view(&self, _input: &SharedWindowInput, ctx: &mut ViewContext<Self>) -> View {
        let content = match self.page {
            Page::Mixer => self.build_mixer_page(ctx),
            Page::Channel(ChannelId::Mic) => self.build_mic_page(ctx),
            Page::Channel(id) => self.build_playback_page(id, ctx),
            Page::Tutorial if SHOW_GUIDE_NAV => self.build_tutorial_page(ctx),
            Page::Tutorial => self.build_mixer_page(ctx),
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
        let make_nav_row = |tag: &'static str,
                            label: &'static str,
                            glyph: &'static str,
                            target: Page|
         -> View {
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
                    if matches!(tag, "tutorial" | "changelog" | "settings" | "update") && selected {
                        nav_selected_bg
                    } else if matches!(tag, "tutorial" | "changelog" | "settings" | "update")
                        && hovered
                    {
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
                    ctx.callback(move |_: PointerEventInfo| Msg::Navigate(Some(tag.to_owned()))),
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
            .background(
                if self.active_tokens.meter_style == theme::MeterStyle::Expressive {
                    to_winui_color(self.active_tokens.bg_surface_container)
                } else {
                    Color {
                        a: 255,
                        r: nav_bg.r,
                        g: nav_bg.g,
                        b: nav_bg.b,
                    }
                },
            )
            .corner_radius(CornerRadius {
                top_left: 0.0,
                top_right: if self.active_tokens.meter_style == theme::MeterStyle::Expressive {
                    24.0
                } else {
                    12.0
                },
                bottom_right: if self.active_tokens.meter_style == theme::MeterStyle::Expressive {
                    24.0
                } else {
                    0.0
                },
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
                            let pill_r = if self.active_tokens.meter_style
                                == theme::MeterStyle::Expressive
                            {
                                19.0
                            } else {
                                6.0
                            };
                            let mot_ms = self.active_tokens.motion_duration_ms;
                            let sliding_pills = Canvas::new()
                                .is_hit_test_visible(false)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .vertical_alignment(VerticalAlignment::Stretch)
                                .children((
                                    Border::new()
                                        .width(if self.pane_open { 184.0 } else { 36.0 })
                                        .height(38.0)
                                        .corner_radius(pill_r)
                                        .background(hover_bg)
                                        .is_hit_test_visible(false)
                                        .translation(0.0, hover_y)
                                        .translation_transition(Duration::from_millis(
                                            if self.active_tokens.reduced_motion {
                                                0
                                            } else {
                                                mot_ms
                                            },
                                        ))
                                        .opacity(if hover_idx.is_some() { 1.0 } else { 0.0 })
                                        .opacity_transition(Duration::from_millis(130)),
                                    Border::new()
                                        .width(if self.pane_open { 184.0 } else { 36.0 })
                                        .height(38.0)
                                        .corner_radius(pill_r)
                                        .background(nav_selected_bg)
                                        .is_hit_test_visible(false)
                                        .translation(0.0, selected_y)
                                        .translation_transition(Duration::from_millis(
                                            if self.active_tokens.reduced_motion {
                                                0
                                            } else {
                                                mot_ms + 30
                                            },
                                        ))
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
                                    "changelog",
                                    lang.tr("What's new", "Novedades"),
                                    "\u{E82D}",
                                    Page::Changelog,
                                )
                            };
                            let settings_row = make_nav_row(
                                "settings",
                                lang.tr("Settings", "Ajustes"),
                                "\u{E713}",
                                Page::Settings,
                            );
                            vec![first_bottom, settings_row]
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
        if let Some(drag) = &self.dm_drag {
            let accent = self.accent_color();
            let ghost_left = (drag.x - 16.0).max(0.0);
            let ghost_top = dev_bar::drag_ghost_top(drag.y, 22.0);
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
        let app_root: View = if layers.len() == 1 {
            layers.pop().unwrap()
        } else {
            Grid::new()
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .vertical_alignment(VerticalAlignment::Stretch)
                .children(layers)
                .into()
        };
        if !dev_bar::IS_DEV_BUILD {
            return ctx.window_frame("", app_root);
        }
        ctx.window_title("");
        let titlebar_h = dev_bar::titlebar_height();
        let top_bar_base = Grid::new()
            .columns([
                GridLength::Star(1.0),
                GridLength::Pixel(48.0),
                GridLength::Pixel(144.0),
            ])
            .height(titlebar_h)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .children((self.build_dev_titlebar(ctx).grid_column(0),));
        let top_bar = Grid::new()
            .height(titlebar_h)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .grid_row(0)
            .children((
                top_bar_base,
                self.build_copy_logs_caption_control(ctx, titlebar_h),
            ));
        Grid::new()
            .rows([GridLength::Auto, GridLength::Star(1.0)])
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .children((
                top_bar,
                Border::new()
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .vertical_alignment(VerticalAlignment::Stretch)
                    .grid_row(1)
                    .content(app_root),
            ))
            .into()
    }
}

impl RustMixWinUi {
    fn build_dev_titlebar(&self, _ctx: &ViewContext<Self>) -> TitleBar {
        if !dev_bar::IS_DEV_BUILD {
            return TitleBar::new().preferred_height(WindowTitleBarHeight::Standard);
        }

        let info = dev_bar::build_info();
        let accent = self.accent_color();
        let is_dark = self.config.effective_theme() != ThemeMode::Light;

        let primary_fg = if is_dark {
            Color {
                a: 215,
                r: 232,
                g: 236,
                b: 244,
            }
        } else {
            Color {
                a: 225,
                r: 32,
                g: 36,
                b: 44,
            }
        };
        let muted_fg = if is_dark {
            Color {
                a: 150,
                r: 192,
                g: 198,
                b: 210,
            }
        } else {
            Color {
                a: 165,
                r: 82,
                g: 88,
                b: 100,
            }
        };
        let sep_fg = if is_dark {
            Color {
                a: 95,
                r: 192,
                g: 198,
                b: 210,
            }
        } else {
            Color {
                a: 110,
                r: 82,
                g: 88,
                b: 100,
            }
        };

        let branch = if info.branch.trim().is_empty() {
            "local"
        } else {
            info.branch.trim()
        };
        let commit = if info.commit.trim().is_empty() {
            "unknown"
        } else {
            info.commit.trim()
        };

        let sep = || -> View {
            TextBlock::new()
                .text("·")
                .font_size(11.5)
                .foreground(sep_fg)
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        };

        let build_label = if info.label.trim().is_empty() {
            "Test build"
        } else {
            info.label.trim()
        };
        let mut left_items: Vec<View> = vec![
            TextBlock::new()
                .text(build_label)
                .font_size(11.5)
                .foreground(accent)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
        ];
        if !info.pr.trim().is_empty() {
            let pr_label = format!("PR #{}", info.pr.trim().trim_start_matches('#'));
            left_items.push(sep());
            left_items.push(
                TextBlock::new()
                    .text(pr_label)
                    .font_size(11.5)
                    .foreground(primary_fg)
                    .vertical_alignment(VerticalAlignment::Center)
                    .into(),
            );
        }
        left_items.push(sep());
        left_items.push(
            TextBlock::new()
                .text(branch)
                .font_size(11.5)
                .foreground(muted_fg)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
        );
        left_items.push(sep());
        left_items.push(
            TextBlock::new()
                .text(commit)
                .font_size(11.5)
                .foreground(sep_fg)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
        );

        let left_header = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(7.0)
            .margin(windows_reactor::Thickness::new(14.0, 0.0, 0.0, 0.0))
            .vertical_alignment(VerticalAlignment::Center)
            .children(left_items);

        TitleBar::new()
            .preferred_height(WindowTitleBarHeight::Tall)
            .left_header(left_header)
    }

    fn build_copy_logs_caption_control(&self, ctx: &ViewContext<Self>, height: f64) -> View {
        let is_dark = self.config.effective_theme() != ThemeMode::Light;
        let expanded = self.hovered_copy_logs || self.dev_copy_feedback.is_some();
        let is_copied = matches!(self.dev_copy_feedback, Some((true, _)));
        let is_failed = matches!(self.dev_copy_feedback, Some((false, _)));
        let label_w = match self.dev_copy_feedback {
            Some((true, _)) => COPY_LOGS_COPIED_W,
            Some((false, _)) => COPY_LOGS_FAILED_W,
            None => COPY_LOGS_LABEL_W,
        };
        let default_fg = if is_dark {
            Color {
                a: if self.hovered_copy_logs { 255 } else { 220 },
                r: 238,
                g: 240,
                b: 246,
            }
        } else {
            Color {
                a: if self.hovered_copy_logs { 255 } else { 215 },
                r: 24,
                g: 28,
                b: 36,
            }
        };
        let copied_fg = Color {
            a: 255,
            r: if is_dark { 118 } else { 28 },
            g: if is_dark { 222 } else { 126 },
            b: if is_dark { 154 } else { 66 },
        };
        let failed_fg = Color {
            a: 255,
            r: if is_dark { 255 } else { 176 },
            g: if is_dark { 142 } else { 42 },
            b: if is_dark { 144 } else { 44 },
        };
        let icon_fg = if is_copied {
            copied_fg
        } else if is_failed {
            failed_fg
        } else {
            default_fg
        };
        let glyph = if is_copied {
            "\u{E73E}"
        } else if is_failed {
            "\u{E783}"
        } else {
            "\u{E8C8}"
        };

        // Single rigid group inside a hardware-clipped ScrollViewer whose right edge sits
        // flush with the native Minimize button (fromRight = 144px). Any pixels sliding right
        // are clipped cleanly behind that boundary instead of bleeding over Minimize.
        const GROUP_GAP: f64 = 6.0;
        const INNER_RIGHT_PAD: f64 = 12.0;
        let closed_shift_x: f64 = label_w + GROUP_GAP - 6.0; // centers 12px icon at fromRight = 168px
        let hit_w = if expanded {
            copy_logs_expanded_hit_width(self.dev_copy_feedback)
        } else {
            48.0
        };

        // Vertical roll + cross-fade between "Copy logs", "Logs copied", and "Copy failed".
        let make_slot_label = |text: &'static str, fg: Color, active: bool, rest_y: f64| -> View {
            let show = expanded && active;
            Border::new()
                .horizontal_alignment(HorizontalAlignment::Right)
                .vertical_alignment(VerticalAlignment::Center)
                .translation(0.0, if show { 0.0 } else { rest_y })
                .translation_transition(Duration::from_millis(190))
                .opacity(if show { 1.0 } else { 0.0 })
                .opacity_transition(Duration::from_millis(if show { 170 } else { 120 }))
                .content(
                    TextBlock::new()
                        .text(text)
                        .font_size(11.5)
                        .foreground(fg)
                        .horizontal_alignment(HorizontalAlignment::Right)
                        .vertical_alignment(VerticalAlignment::Center),
                )
                .into()
        };

        let animated_label_stack = Grid::new()
            .width(label_w)
            .height(20.0)
            .vertical_alignment(VerticalAlignment::Center)
            .children((
                make_slot_label("Copy logs", default_fg, !is_copied && !is_failed, -9.0),
                make_slot_label("Logs copied", copied_fg, is_copied, 9.0),
                make_slot_label("Copy failed", failed_fg, is_failed, 9.0),
            ));

        let visual_group = Border::new()
            .height(height)
            .margin(windows_reactor::Thickness::new(
                0.0,
                0.0,
                INNER_RIGHT_PAD,
                0.0,
            ))
            .horizontal_alignment(HorizontalAlignment::Right)
            .vertical_alignment(VerticalAlignment::Center)
            .is_hit_test_visible(false)
            .translation(if expanded { 0.0 } else { closed_shift_x }, 0.0)
            .translation_transition(Duration::from_millis(210))
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(GROUP_GAP)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        FontIcon::new()
                            .glyph(glyph)
                            .font_size(12.0)
                            .foreground(icon_fg)
                            .vertical_alignment(VerticalAlignment::Center),
                        animated_label_stack,
                    )),
            );

        let clipped_visual = ScrollViewer::new()
            .width(160.0)
            .height(height)
            .margin(windows_reactor::Thickness::new(0.0, 0.0, 144.0, 0.0))
            .horizontal_alignment(HorizontalAlignment::Right)
            .vertical_alignment(VerticalAlignment::Center)
            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Hidden)
            .vertical_scroll_bar_visibility(ScrollBarVisibility::Disabled)
            .is_hit_test_visible(false)
            .content(
                Grid::new()
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .vertical_alignment(VerticalAlignment::Stretch)
                    .children((visual_group,)),
            );

        // Separate hit target so resizing it never clips the animated label.
        let hit_box = Border::new()
            .width(hit_w)
            .height(height)
            .margin(windows_reactor::Thickness::new(0.0, 0.0, 144.0, 0.0))
            .background(Color {
                a: 1,
                r: 0,
                g: 0,
                b: 0,
            })
            .horizontal_alignment(HorizontalAlignment::Right)
            .vertical_alignment(VerticalAlignment::Center)
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .on_pointer_entered(ctx.callback(|_: PointerEventInfo| Msg::HoverCopyLogs(true)))
            .on_pointer_exited(ctx.callback(|_: PointerEventInfo| Msg::HoverCopyLogs(false)))
            .on_pointer_pressed(ctx.callback(|_: PointerEventInfo| Msg::CopyDevLogs));

        Grid::new()
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .children((clipped_visual, hit_box))
            .into()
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

const EQ_GRAPH_W: f64 = 640.0;
const EQ_GRAPH_H: f64 = 200.0;
const EQ_PAD_TOP: f64 = 18.0;
const EQ_PAD_BOTTOM: f64 = 18.0;

// Shared Mixer rail dimensions used by BOTH the volume fader line and level meter/visor
// across all 6 strips (including Master) so both match exactly in width and corner radius.

const MIXER_HEADER_HEIGHT: f64 = 38.0;
const MIXER_INFOBAR_HEIGHT: f64 = 64.0;
const MIXER_INFOBAR_GAP: f64 = 12.0;
const BANNER_ANIM_TICK_MS: u64 = 16;
const BANNER_ANIM_DURATION_S: f64 = 0.24;
const BANNER_CONTENT_MIN_ANIM: f64 = 0.62;
const MIXER_DEVICE_ROW_HEIGHT: f64 = 56.0;
const MIXER_CARD_CHROME_HEIGHT: f64 = 278.0;
const MIXER_FADER_PAD_Y: f64 = 14.0;
const MIXER_FADER_MIN_HEIGHT: f64 = 140.0;
const MIXER_FADER_MAX_HEIGHT: f64 = 760.0;

fn compute_fader_height(win_h: f64, banner_anim: f64) -> f64 {
    let outer_chrome =
        36.0 + 40.0 + MIXER_INFOBAR_GAP + MIXER_HEADER_HEIGHT + banner_occupied_height(banner_anim);
    let available = win_h - outer_chrome - MIXER_CARD_CHROME_HEIGHT - MIXER_FADER_PAD_Y * 2.0;
    available.clamp(MIXER_FADER_MIN_HEIGHT, MIXER_FADER_MAX_HEIGHT)
}

fn eval_banner_anim(from: f64, target: f64, elapsed_s: f64) -> (f64, bool) {
    let p = (elapsed_s / BANNER_ANIM_DURATION_S).clamp(0.0, 1.0);
    if p >= 1.0 {
        return (target, false);
    }
    let eased = if target >= from {
        1.0 - (1.0 - p).powi(3)
    } else if p < 0.5 {
        4.0 * p * p * p
    } else {
        1.0 - (-2.0 * p + 2.0).powi(3) / 2.0
    };
    (from + (target - from) * eased, true)
}

fn banner_shell_opacity(anim: f64) -> f64 {
    (anim / BANNER_CONTENT_MIN_ANIM).clamp(0.0, 1.0)
}

fn banner_content_opacity(anim: f64) -> f64 {
    ((anim - BANNER_CONTENT_MIN_ANIM) / (1.0 - BANNER_CONTENT_MIN_ANIM)).clamp(0.0, 1.0)
}

fn banner_occupied_height(anim: f64) -> f64 {
    (MIXER_INFOBAR_HEIGHT + MIXER_INFOBAR_GAP) * anim.clamp(0.0, 1.0)
}

const COPY_LOGS_LABEL_W: f64 = 56.0;
const COPY_LOGS_COPIED_W: f64 = 68.0;
const COPY_LOGS_FAILED_W: f64 = 64.0;

const fn copy_logs_expanded_hit_width(feedback: Option<(bool, Instant)>) -> f64 {
    let label_w = match feedback {
        Some((true, _)) => COPY_LOGS_COPIED_W,
        Some((false, _)) => COPY_LOGS_FAILED_W,
        None => COPY_LOGS_LABEL_W,
    };
    12.0 + label_w + 6.0 + 12.0 + 22.0
}

const MIXER_RAIL_WIDTH: f64 = 6.0;
const MIXER_RAIL_RADIUS: f64 = MIXER_RAIL_WIDTH * 0.5;
const MIXER_RAIL_BASE_COLOR: Color = Color {
    a: 55,
    r: 160,
    g: 166,
    b: 178,
};
const MIXER_RAIL_BOOST_OVERLAY: Color = Color {
    a: 48,
    r: 160,
    g: 166,
    b: 178,
};
const MIXER_RAIL_TICK_COLOR: Color = Color {
    a: 215,
    r: 225,
    g: 230,
    b: 238,
};

const MIXER_METER_WIDTH: f64 = MIXER_RAIL_WIDTH;
const MIXER_METER_RADIUS: f64 = MIXER_RAIL_RADIUS;
const MIXER_METER_TICK_WIDTH: f64 = 10.0;
const MIXER_PEAK_HOLD_HEIGHT: f64 = 2.0;
const MIXER_PEAK_HOLD_RADIUS: f64 = MIXER_PEAK_HOLD_HEIGHT * 0.5;

const MIXER_FADER_HIT_WIDTH: f64 = 34.0;
const MIXER_FADER_TRACK_WIDTH: f64 = MIXER_RAIL_WIDTH;
const MIXER_FADER_RADIUS: f64 = MIXER_RAIL_RADIUS;
const MIXER_FADER_TICK_WIDTH: f64 = 18.0;
const MIXER_FADER_THUMB_SIZE: f64 = 18.0;

const MIXER_TICK_HEIGHT: f64 = 1.5;
const MIXER_TICK_RADIUS: f64 = MIXER_TICK_HEIGHT * 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
struct CapsuleSegment {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    corner_radius: CornerRadius,
}

fn clamp_pill_radius(max_radius: f64, height: f64) -> f64 {
    max_radius.max(0.0).min(height.max(0.0) * 0.5)
}

/// Computes the maximum centered width of a horizontal rounded bar (`height = 2 * bar_r`)
/// placed at `[top, top + 2 * bar_r]` so it remains strictly inside a vertical capsule
/// (`width x height`, semicircle caps of radius `width / 2`).
fn capsule_rounded_band_width(
    capsule_w: f64,
    capsule_h: f64,
    top: f64,
    band_h: f64,
    bar_r: f64,
) -> f64 {
    let w = capsule_w.max(0.0);
    let h = capsule_h.max(0.0);
    let br = clamp_pill_radius(bar_r, band_h);
    let outer_r = (w * 0.5).min(h * 0.5);
    if w <= 0.0 || h <= 0.0 || outer_r <= 0.0 {
        return 0.0;
    }
    let yc = (top + band_h * 0.5).clamp(br, (h - br).max(br));
    let dy = if yc < outer_r {
        outer_r - yc
    } else if yc > h - outer_r {
        yc - (h - outer_r)
    } else {
        return w;
    };
    let radial = (outer_r - br).max(0.0);
    let max_center_dx = (radial * radial - dy * dy).max(0.0).sqrt();
    (2.0 * (max_center_dx + br)).min(w)
}

/// Shared rounded geometry for the Mixer level-meter fill across 0%, low, mid, near-full,
/// and 100%/clipping levels so the fill never overflows the outer pill silhouette.
fn compute_meter_fill_geometry(meter_peak: f32, meter_h: f64) -> Option<CapsuleSegment> {
    let h = meter_h.max(0.0);
    let raw_fill_h = (f64::from(meter_peak.clamp(0.0, 1.0)) * h).clamp(0.0, h);
    if raw_fill_h <= 0.5 || h <= 0.0 {
        return None;
    }
    let fill_h = raw_fill_h.max(2.0).min(h);
    let r = MIXER_METER_RADIUS.min(h * 0.5);
    if fill_h < MIXER_METER_WIDTH {
        // Internally tangent dot inside the bottom semicircle cap prevents corner overflow at low levels.
        let d = fill_h.min(MIXER_METER_WIDTH);
        return Some(CapsuleSegment {
            left: (MIXER_METER_WIDTH - d) * 0.5,
            top: h - d,
            width: d,
            height: d,
            corner_radius: CornerRadius::uniform(d * 0.5),
        });
    }
    Some(CapsuleSegment {
        left: 0.0,
        top: h - fill_h,
        width: MIXER_METER_WIDTH,
        height: fill_h,
        corner_radius: CornerRadius::uniform(r),
    })
}

/// Shared rounded geometry for the Mixer peak-hold indicator, clipped to stay inside the
/// capsule's top and bottom semicircle caps even at 100% / clipping.
fn compute_meter_peak_hold_geometry(hold_peak: f32, meter_h: f64) -> Option<CapsuleSegment> {
    let h = meter_h.max(0.0);
    let clamped = hold_peak.clamp(0.0, 1.0);
    if clamped <= 0.02 || h <= 0.0 {
        return None;
    }
    let bar_h = MIXER_PEAK_HOLD_HEIGHT;
    let top = ((1.0 - f64::from(clamped)) * h - bar_h * 0.5).clamp(0.0, (h - bar_h).max(0.0));
    let width =
        capsule_rounded_band_width(MIXER_METER_WIDTH, h, top, bar_h, MIXER_PEAK_HOLD_RADIUS)
            .max(bar_h);
    Some(CapsuleSegment {
        left: (MIXER_METER_WIDTH - width) * 0.5,
        top,
        width,
        height: bar_h,
        corner_radius: CornerRadius::uniform(clamp_pill_radius(MIXER_PEAK_HOLD_RADIUS, bar_h)),
    })
}

/// Shared rounded geometry for the Mixer fader filled bar (relative to the track's left edge).
/// Uses a flat top at 100% to meet the boost zone and tick mark without a pinched seam, and an
/// internally tangent rounded cap at very low levels so nothing protrudes past the track bottom.
fn compute_fader_fill_geometry(pct: f64, meter_h: f64, tick_y: f64) -> Option<CapsuleSegment> {
    let h = meter_h.max(0.0);
    let thumb_y = fader_y_from_pct_with_height(pct, h);
    let fill_top = thumb_y.max(tick_y);
    let fill_h = (h - fill_top).max(0.0);
    if fill_h <= 0.5 || h <= 0.0 {
        return None;
    }
    let r = MIXER_FADER_RADIUS.min(h * 0.5);
    if fill_h < MIXER_FADER_TRACK_WIDTH {
        let d = fill_h.min(MIXER_FADER_TRACK_WIDTH);
        return Some(CapsuleSegment {
            left: (MIXER_FADER_TRACK_WIDTH - d) * 0.5,
            top: h - d,
            width: d,
            height: d,
            corner_radius: CornerRadius::uniform(d * 0.5),
        });
    }
    let top_r = if fill_top <= tick_y + 0.5 { 0.0 } else { r };
    Some(CapsuleSegment {
        left: 0.0,
        top: fill_top,
        width: MIXER_FADER_TRACK_WIDTH,
        height: fill_h,
        corner_radius: CornerRadius::new(top_r, top_r, r, r),
    })
}

fn rounded_panel(
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    corner_radius: CornerRadius,
    fill: Color,
) -> View {
    Border::new()
        .width(width)
        .height(height)
        .corner_radius(corner_radius)
        .background(fill)
        .canvas_left(left)
        .canvas_top(top)
        .into()
}

fn rounded_rect(left: f64, top: f64, width: f64, height: f64, radius: f64, fill: Color) -> View {
    let r = clamp_pill_radius(radius, width.min(height));
    Rectangle::new()
        .width(width)
        .height(height)
        .radius_x(r)
        .radius_y(r)
        .fill(fill)
        .canvas_left(left)
        .canvas_top(top)
        .into()
}

fn build_mixer_rail_base(left: f64, meter_h: f64, tick_y: f64) -> Vec<View> {
    vec![
        rounded_rect(
            left,
            0.0,
            MIXER_RAIL_WIDTH,
            meter_h,
            MIXER_RAIL_RADIUS,
            MIXER_RAIL_BASE_COLOR,
        ),
        rounded_panel(
            left,
            0.0,
            MIXER_RAIL_WIDTH,
            tick_y,
            CornerRadius::new(MIXER_RAIL_RADIUS, MIXER_RAIL_RADIUS, 0.0, 0.0),
            MIXER_RAIL_BOOST_OVERLAY,
        ),
    ]
}

fn build_mixer_rail_tick(left: f64, width: f64, tick_y: f64) -> View {
    rounded_rect(
        left,
        tick_y - MIXER_TICK_HEIGHT * 0.5,
        width,
        MIXER_TICK_HEIGHT,
        MIXER_TICK_RADIUS,
        MIXER_RAIL_TICK_COLOR,
    )
}

/// Dispatches a `CapsuleSegment` to the WinUI 3 primitive that rounds cleanly at its exact size:
/// - Circular low-level dots use `Ellipse`.
/// - Segments >= 8 DIPs wide with per-corner radii use `Border`.
/// - Narrower uniform-radius segments (e.g. 6 DIP fader fill, 2 DIP peak hold) use `Rectangle`.
fn render_capsule_segment(seg: CapsuleSegment, fill: Color) -> View {
    let cr = seg.corner_radius;
    let is_uniform = (cr.top_left - cr.top_right).abs() < 1e-6
        && (cr.top_left - cr.bottom_left).abs() < 1e-6
        && (cr.top_left - cr.bottom_right).abs() < 1e-6;
    if is_uniform
        && (seg.width - seg.height).abs() < 1e-6
        && (cr.top_left - seg.width * 0.5).abs() < 1e-6
    {
        return Ellipse::new()
            .width(seg.width)
            .height(seg.height)
            .fill(fill)
            .canvas_left(seg.left)
            .canvas_top(seg.top)
            .into();
    }
    if is_uniform {
        rounded_rect(seg.left, seg.top, seg.width, seg.height, cr.top_left, fill)
    } else {
        rounded_panel(seg.left, seg.top, seg.width, seg.height, cr, fill)
    }
}

fn fader_y_from_pct_with_height(pct: f64, h: f64) -> f64 {
    let clamped = pct.clamp(0.0, 150.0);
    h.max(0.0) * (1.0 - clamped / 150.0)
}

fn current_fader_height_for_banner(banner_visible: bool) -> f64 {
    #[cfg(target_os = "windows")]
    let win_h = flyout_win32::main_client_size_dip()
        .map(|(_, h)| h)
        .unwrap_or(720.0);
    #[cfg(not(target_os = "windows"))]
    let win_h = 720.0_f64;
    // Reserve ~432px (plus ~76px when the Mixer infobar is visible) so the rounded top/bottom
    // caps of fader_canvas and meter_bar are never clipped by Grid row 2 or neighboring rows.
    let reserve = if banner_visible { 508.0 } else { 432.0 };
    (win_h - reserve).clamp(180.0, 620.0)
}

fn current_fader_height() -> f64 {
    current_fader_height_for_banner(false)
}

fn fader_y_from_pct(pct: f64) -> f64 {
    fader_y_from_pct_with_height(pct, current_fader_height())
}

fn fader_y_to_pct_with_height(y: f64, h: f64) -> f64 {
    let norm = (1.0 - y / h.max(1.0)).clamp(0.0, 1.0);
    norm * 150.0
}

fn fader_volume_from_pointer(y: f64, rendered_height: f64) -> f32 {
    let val = fader_y_to_pct_with_height(y, rendered_height);
    #[allow(clippy::cast_possible_truncation)]
    {
        (val / 100.0).clamp(0.0, 1.5) as f32
    }
}

fn fader_y_to_pct(y: f64) -> f64 {
    fader_y_to_pct_with_height(y, current_fader_height())
}

fn eq_x_to_band(x: f64) -> usize {
    let band_xs: [f64; 5] = [
        EQ_GRAPH_W * 0.10,
        EQ_GRAPH_W * 0.30,
        EQ_GRAPH_W * 0.50,
        EQ_GRAPH_W * 0.70,
        EQ_GRAPH_W * 0.90,
    ];
    let mut best = 0usize;
    let mut best_dist = f64::MAX;
    for (i, &bx) in band_xs.iter().enumerate() {
        let d = (x - bx).abs();
        if d < best_dist {
            best_dist = d;
            best = i;
        }
    }
    best
}

fn eq_y_to_db(y: f64) -> f64 {
    let usable = EQ_GRAPH_H - EQ_PAD_TOP - EQ_PAD_BOTTOM;
    let mid_y = usable.mul_add(0.5, EQ_PAD_TOP);
    let half = usable * 0.5;
    let norm = ((mid_y - y) / half).clamp(-1.0, 1.0);
    ((norm * 12.0) * 2.0).round() / 2.0
}

/// Interactive Sonar/Spotify-style 5-band parametric EQ curve on a `WinUI` 3 `Canvas`.
fn draw_eq_bars(
    id: ChannelId,
    gains: &[f64; 5],
    enabled: bool,
    accent: Color,
    ctx: &ViewContext<RustMixWinUi>,
) -> View {
    let w = EQ_GRAPH_W;
    let h = EQ_GRAPH_H;
    let usable = h - EQ_PAD_TOP - EQ_PAD_BOTTOM;
    let mid_y = usable.mul_add(0.5, EQ_PAD_TOP);
    let grid_line = Color {
        a: 34,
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
                .width(w - 30.0)
                .height(if is_zero { 1.5 } else { 1.0 })
                .fill(if is_zero { zero_line } else { grid_line })
                .canvas_left(28.0)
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

    let band_xs: [f64; 5] = [w * 0.10, w * 0.30, w * 0.50, w * 0.70, w * 0.90];
    let point_y: [f64; 5] = std::array::from_fn(|i| {
        let norm = (gains[i] / 12.0).clamp(-1.0, 1.0);
        norm.mul_add(-(usable * 0.5), mid_y)
    });

    // Smooth cosine interpolation through the 5 band control points
    let sample_y = |x: f64| -> f64 {
        if x <= band_xs[0] {
            return point_y[0];
        }
        if x >= band_xs[4] {
            return point_y[4];
        }
        for i in 0..4 {
            if x <= band_xs[i + 1] {
                let t = (x - band_xs[i]) / (band_xs[i + 1] - band_xs[i]);
                let s = (1.0 - (t * std::f64::consts::PI).cos()) * 0.5;
                return (point_y[i + 1] - point_y[i]).mul_add(s, point_y[i]);
            }
        }
        mid_y
    };

    // Vertical guide lines per band
    for &cx in &band_xs {
        children.push(
            Rectangle::new()
                .width(1.0)
                .height(usable)
                .fill(grid_line)
                .canvas_left(cx - 0.5)
                .canvas_top(EQ_PAD_TOP)
                .into(),
        );
    }

    // Layered translucent filled area under the EQ curve (Sonar/Spotify style)
    let base_y = EQ_PAD_TOP + usable;
    let fill_color = Color {
        a: if enabled { 56 } else { 20 },
        r: color.r,
        g: color.g,
        b: color.b,
    };
    let steps = 96usize;
    let start_x = band_xs[0];
    let end_x = band_xs[4];
    #[allow(clippy::cast_precision_loss)]
    let strip_w = (end_x - start_x) / steps as f64;
    let mut prev_x = start_x;
    let mut prev_y = sample_y(prev_x);
    for s in 0..=steps {
        #[allow(clippy::cast_precision_loss)]
        let x = (s as f64).mul_add(strip_w, start_x);
        let y = sample_y(x);
        let fill_top = y.min(base_y);
        let fill_h = (base_y - fill_top).max(1.0);
        children.push(
            Rectangle::new()
                .width(strip_w + 1.0)
                .height(fill_h)
                .fill(fill_color)
                .canvas_left(x - strip_w * 0.5)
                .canvas_top(fill_top)
                .into(),
        );
        if s > 0 {
            children.push(
                Line::new()
                    .x1(prev_x)
                    .y1(prev_y)
                    .x2(x)
                    .y2(y)
                    .stroke(color)
                    .stroke_thickness(if enabled { 2.8 } else { 1.5 })
                    .into(),
            );
            prev_x = x;
            prev_y = y;
        }
    }

    // Outer subtle glow + crisp draggable circular band nodes
    for i in 0..5 {
        let cx = band_xs[i];
        let node_y = point_y[i];
        if enabled {
            children.push(
                Ellipse::new()
                    .width(24.0)
                    .height(24.0)
                    .fill(Color {
                        a: 48,
                        r: color.r,
                        g: color.g,
                        b: color.b,
                    })
                    .canvas_left(cx - 12.0)
                    .canvas_top(node_y - 12.0)
                    .into(),
            );
        }
        children.push(
            Ellipse::new()
                .width(15.0)
                .height(15.0)
                .fill(color)
                .stroke(Color {
                    a: 255,
                    r: 245,
                    g: 247,
                    b: 250,
                })
                .stroke_thickness(2.2)
                .canvas_left(cx - 7.5)
                .canvas_top(node_y - 7.5)
                .into(),
        );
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
        .horizontal_alignment(HorizontalAlignment::Center)
        .on_pointer_pressed(
            ctx.callback(move |ev: PointerEventInfo| Msg::EqGraphPointerDown {
                id,
                x: ev.x,
                y: ev.y,
            }),
        )
        .on_pointer_moved(
            ctx.callback(move |ev: PointerEventInfo| Msg::EqGraphPointerMove {
                id,
                x: ev.x,
                y: ev.y,
                pressed: ev.is_left_button_pressed,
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

fn dedup_physical_devices(devices: Vec<AudioDevice>) -> Vec<AudioDevice> {
    let mut out: Vec<AudioDevice> = Vec::with_capacity(devices.len());
    for dev in devices {
        if is_virtual_device(&dev.name) {
            continue;
        }
        if let Some(existing) = out.iter_mut().find(|d| d.id.eq_ignore_ascii_case(&dev.id)) {
            if dev.is_default {
                *existing = dev;
            }
            continue;
        }
        out.push(dev);
    }
    out
}

fn should_show_defaults_banner(
    defaults_checked: bool,
    audio_available: bool,
    status: &DefaultEndpointStatus,
) -> bool {
    if !audio_available || !defaults_checked {
        return false;
    }
    let any_rustmix_default = status.playback_is_rustmix_game
        || status.capture_is_rustmix_mic
        || status
            .playback_default_name
            .as_deref()
            .is_some_and(|n| n.to_ascii_lowercase().contains("rustmix"))
        || status
            .capture_default_name
            .as_deref()
            .is_some_and(|n| n.to_ascii_lowercase().contains("rustmix"));
    !any_rustmix_default
}

fn resolve_channel_device_index(
    devices: &[AudioDevice],
    saved_id: Option<&str>,
    is_capture: bool,
    dm: &device_manager::DeviceManagerState,
    ch: ChannelId,
) -> Option<usize> {
    if devices.is_empty() {
        return None;
    }
    if dm.auto_switch_fallback {
        let live_names: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
        if let Some(best) = dm.resolve_best_device(ch, &live_names)
            && let Some(pos) = devices
                .iter()
                .position(|d| d.name.eq_ignore_ascii_case(&best) && !dm.is_excluded(&d.name))
        {
            return Some(pos);
        }
    }
    if let Some(saved) = saved_id
        && let Some(pos) = devices
            .iter()
            .position(|d| d.id == saved && !dm.is_excluded(&d.name))
    {
        return Some(pos);
    }
    let allowed: Vec<(usize, AudioDevice)> = devices
        .iter()
        .enumerate()
        .filter(|(_, d)| !dm.is_excluded(&d.name))
        .map(|(i, d)| (i, d.clone()))
        .collect();
    if allowed.is_empty() {
        return None;
    }
    let allowed_devs: Vec<AudioDevice> = allowed.iter().map(|(_, d)| d.clone()).collect();
    let local_idx = if is_capture {
        select_preferred_physical_mic_index(&allowed_devs)
    } else {
        select_preferred_physical_index(&allowed_devs)
    };
    local_idx.and_then(|i| allowed.get(i).map(|(orig, _)| *orig))
}

fn resolve_cached_device_index(
    cached_devices: &[CachedDevice],
    cached_names: &[String],
    saved_id: Option<&str>,
    is_capture: bool,
    dm: &device_manager::DeviceManagerState,
    ch: ChannelId,
) -> Option<usize> {
    if !cached_devices.is_empty() {
        let as_audio: Vec<AudioDevice> = cached_devices
            .iter()
            .map(|d| AudioDevice {
                id: d.id.clone(),
                name: d.name.clone(),
                is_default: false,
            })
            .collect();
        return resolve_channel_device_index(&as_audio, saved_id, is_capture, dm, ch);
    }
    cached_names
        .iter()
        .position(|name| !is_virtual_device(name) && !dm.is_excluded(name))
}

fn rebind_bridge_output_if_needed(
    dsp: &DspHookControls,
    dev: &AudioDevice,
    log_label: &str,
) -> bool {
    let cur_bridge_id = dsp
        .target_output
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|(id, _)| id.clone());
    if cur_bridge_id.as_deref() != Some(dev.id.as_str()) {
        dsp.set_physical_output(dev.id.clone(), dev.name.clone());
        log_line(&format!("{log_label} -> \"{}\"", dev.name));
        true
    } else {
        false
    }
}

fn rebind_bridge_mic_if_needed(dsp: &DspHookControls, dev: &AudioDevice, log_label: &str) -> bool {
    let cur_bridge_id = dsp
        .target_mic
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|(id, _)| id.clone());
    if cur_bridge_id.as_deref() != Some(dev.id.as_str()) {
        dsp.set_physical_mic(dev.id.clone(), dev.name.clone());
        log_line(&format!("{log_label} -> \"{}\"", dev.name));
        true
    } else {
        false
    }
}

fn sync_channel_group_and_bridge(
    devices: &[AudioDevice],
    channels: &[ChannelId],
    selected_devices: &HashMap<ChannelId, String>,
    selected_device_idx: &mut HashMap<ChannelId, usize>,
    is_capture: bool,
    dm: &device_manager::DeviceManagerState,
    dsp: Option<&DspHookControls>,
) {
    let bridge_channel = if is_capture {
        ChannelId::Mic
    } else {
        ChannelId::Master
    };
    for &ch_id in channels {
        let saved_id = selected_devices.get(&ch_id).map(String::as_str);
        if let Some(idx) = resolve_channel_device_index(devices, saved_id, is_capture, dm, ch_id) {
            selected_device_idx.insert(ch_id, idx);
            if ch_id == bridge_channel
                && let Some(dsp) = dsp
            {
                let dev = &devices[idx];
                if is_capture {
                    rebind_bridge_mic_if_needed(dsp, dev, "[bridge] synced mic");
                } else {
                    rebind_bridge_output_if_needed(dsp, dev, "[bridge] synced output");
                }
            }
        } else {
            selected_device_idx.remove(&ch_id);
        }
    }
}

fn apply_cached_device_snapshot(
    devices: &[AudioDevice],
    cached_names: &mut Vec<String>,
    cached_devices: &mut Vec<CachedDevice>,
) {
    *cached_names = devices
        .iter()
        .map(|d| compact_device_name(&d.name).to_string())
        .collect();
    *cached_devices = devices
        .iter()
        .map(|d| CachedDevice {
            id: d.id.clone(),
            name: d.name.clone(),
        })
        .collect();
}

fn device_list_changed(current: &[AudioDevice], next: &[AudioDevice]) -> bool {
    next.len() != current.len()
        || next
            .iter()
            .zip(current.iter())
            .any(|(a, b)| a.id != b.id || a.name != b.name)
}

fn filter_eligible_devices(
    devices: &[AudioDevice],
    dm: &device_manager::DeviceManagerState,
) -> Vec<AudioDevice> {
    devices
        .iter()
        .filter(|d| !dm.is_excluded(&d.name))
        .cloned()
        .collect()
}

fn resolve_cold_boot_recovery_device(
    list: &[AudioDevice],
    want_id: &str,
    dm: &device_manager::DeviceManagerState,
) -> Option<AudioDevice> {
    let eligible = filter_eligible_devices(&dedup_physical_devices(list.to_vec()), dm);
    let idx = resolve_channel_device_index(&eligible, Some(want_id), false, dm, ChannelId::Master)?;
    let dev = eligible.get(idx)?;
    (dev.id == want_id).then(|| dev.clone())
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
    let is_virtual = |name: &str| is_virtual_device(name);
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
    /// Live bridge controls handle exposed while `ready_runtime` awaits adoption
    /// by the main window (so tray-only edits reach the bridge immediately).
    ready_controls: Option<rustmix_virtual::BridgeControls>,
    /// Live Mic DSP config handle exposed while `ready_runtime` awaits adoption.
    ready_mic_config: Option<std::sync::Arc<std::sync::Mutex<rustmix_dsp::MicDspConfig>>>,
    /// True once all background virtual-device attachments have finished.
    attach_complete: bool,
    /// True when the UI thread still needs to apply the current canonical Master
    /// gain/mute after attach completion (never a stale startup snapshot).
    apply_master_pending: bool,
}

fn mark_attach_finished(st: &mut StartupProgress, stage: String) {
    st.stage = stage;
    st.in_progress = false;
    st.attach_complete = true;
    st.apply_master_pending = true;
}

fn take_pending_master_after_attach(st: &mut StartupProgress) -> bool {
    if st.attach_complete && st.apply_master_pending {
        st.apply_master_pending = false;
        true
    } else {
        false
    }
}

fn canonical_channel_controls(
    config: &WinUiConfig,
    states: &[ChannelState],
    id: ChannelId,
) -> (f32, bool) {
    let vol = config
        .channel_volumes
        .get(&id)
        .copied()
        .or_else(|| states.iter().find(|s| s.id == id).map(ChannelState::volume))
        .unwrap_or(1.0_f32)
        .clamp(0.0, 1.5);
    let muted = states
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.muted)
        .or_else(|| config.channel_mutes.get(&id).copied())
        .unwrap_or(false);
    (vol, muted)
}

fn canonical_master_controls(config: &WinUiConfig, states: &[ChannelState]) -> (f32, bool) {
    canonical_channel_controls(config, states, ChannelId::Master)
}

/// Resolves the live virtual bridge controls handle across all ownership states:
/// open main window (`live_controls`), handed-back tray runtime (`runtime`), or
/// background runtime awaiting adoption (`startup.ready_controls`).
fn shared_live_controls(s: &SharedAudio) -> Option<rustmix_virtual::BridgeControls> {
    s.live_controls
        .clone()
        .or_else(|| {
            s.runtime
                .as_ref()
                .and_then(|rt| rt.virtual_host.as_ref().map(VirtualAudioHost::controls))
        })
        .or_else(|| {
            s.startup
                .lock()
                .ok()
                .and_then(|st| st.ready_controls.clone())
        })
}

/// Resolves the live Mic DSP config handle across all ownership states:
/// open main window (`live_mic_config`), handed-back tray runtime (`runtime`), or
/// background runtime awaiting adoption (`startup.ready_mic_config`).
fn shared_live_mic_config(
    s: &SharedAudio,
) -> Option<std::sync::Arc<std::sync::Mutex<rustmix_dsp::MicDspConfig>>> {
    s.live_mic_config
        .clone()
        .or_else(|| {
            s.runtime.as_ref().and_then(|rt| {
                rt.dsp
                    .as_ref()
                    .map(|d| std::sync::Arc::clone(&d.mic_config))
            })
        })
        .or_else(|| {
            s.startup
                .lock()
                .ok()
                .and_then(|st| st.ready_mic_config.clone())
        })
}

/// Replays canonical channel volumes/mutes onto live bridge controls (and Mic DSP
/// mute when available). Leaves Master untouched when `include_master` is `false`
/// so startup silence stays intact until background device attachment finishes.
fn replay_channels_to_controls(
    ctrl: &rustmix_virtual::BridgeControls,
    mic_cfg: Option<&std::sync::Arc<std::sync::Mutex<rustmix_dsp::MicDspConfig>>>,
    channels: &[Channel],
    config: &WinUiConfig,
    states: &[ChannelState],
    include_master: bool,
) {
    for ch in channels {
        if ch.id == ChannelId::Master && !include_master {
            continue;
        }
        let (vol, muted) = canonical_channel_controls(config, states, ch.id);
        match ch.id {
            ChannelId::Master => {
                ctrl.set_master_gain(vol);
                ctrl.set_master_mute(muted);
            }
            _ => {
                if let Some(rv) = to_virtual_channel(ch.id) {
                    ctrl.set_channel_gain(rv, vol);
                    ctrl.set_channel_mute(rv, muted);
                }
            }
        }
        if ch.id == ChannelId::Mic
            && let Some(mic_cfg) = mic_cfg
            && let Ok(mut cfg) = mic_cfg.lock()
        {
            cfg.muted = muted;
        }
    }
}

/// Handles `AppMsg::AttachComplete` (and headless `ready_runtime` arrival).
/// Returns `(wake_window, applied_master)`.
fn handle_headless_attach_complete(
    shared: &Rc<RefCell<SharedAudio>>,
) -> (bool, Option<(f32, bool)>) {
    let s = shared.borrow();
    if s.live_controls.is_some() {
        let wake = s
            .startup
            .lock()
            .ok()
            .is_some_and(|st| st.attach_complete && st.apply_master_pending);
        return (wake, None);
    }
    let Some(ctrl) = shared_live_controls(&s) else {
        return (false, None);
    };
    let mic_cfg = shared_live_mic_config(&s);
    let include_master = s
        .startup
        .lock()
        .ok()
        .is_some_and(|mut st| take_pending_master_after_attach(&mut st));
    replay_channels_to_controls(
        &ctrl,
        mic_cfg.as_ref(),
        &s.channels,
        &s.config,
        &s.states,
        include_master,
    );
    let applied_master = include_master.then(|| canonical_master_controls(&s.config, &s.states));
    (false, applied_master)
}

type SharedStartup = std::sync::Arc<std::sync::Mutex<StartupProgress>>;

struct SharedAudio {
    runtime: Option<AudioRuntime>,
    /// Live virtual bridge controls handle while `RustMixWinUi` owns `virtual_host`,
    /// so tray quick panel drags apply audio gain/mute synchronously without waiting
    /// for a main-window tick.
    live_controls: Option<rustmix_virtual::BridgeControls>,
    live_mic_config: Option<std::sync::Arc<std::sync::Mutex<rustmix_dsp::MicDspConfig>>>,
    startup: SharedStartup,
    channels: Vec<Channel>,
    states: Vec<ChannelState>,
    config: WinUiConfig,
    /// Monotonic revision bumped whenever canonical channel volumes/mutes change
    /// from either the main window or the tray quick panel.
    state_rev: u64,
    /// Channels whose WASAPI session volume/mute need syncing in `RustMixWinUi`.
    pending_audio_sync: Vec<ChannelId>,
}

/// Copies canonical channel volumes and mute states from `src` into `dst`,
/// skipping volume overwrite for `skip_vol_id` so an active drag never fights.
/// Returns `true` if `skip_vol_id` prevented a differing volume update from merging.
fn sync_channel_volumes_and_mutes(
    dst_config: &mut WinUiConfig,
    dst_states: &mut [ChannelState],
    src_config: &WinUiConfig,
    src_states: &[ChannelState],
    skip_vol_id: Option<ChannelId>,
) -> bool {
    let mut skipped_vol = false;
    for (&id, &vol) in &src_config.channel_volumes {
        let clamped = vol.clamp(0.0, 1.5);
        if skip_vol_id == Some(id) {
            let dst_vol = dst_config.channel_volumes.get(&id).copied();
            if dst_vol.is_none_or(|d| (d - clamped).abs() > 1e-6) {
                skipped_vol = true;
            }
            continue;
        }
        dst_config.channel_volumes.insert(id, clamped);
        if let Some(st) = dst_states.iter_mut().find(|s| s.id == id) {
            st.set_volume(clamped.min(1.0));
        }
    }
    for (&id, &muted) in &src_config.channel_mutes {
        dst_config.channel_mutes.insert(id, muted);
        if let Some(st) = dst_states.iter_mut().find(|s| s.id == id) {
            st.muted = muted;
        }
    }
    for src in src_states {
        if let Some(dst) = dst_states.iter_mut().find(|s| s.id == src.id) {
            dst.muted = src.muted;
            if !src_config.channel_volumes.contains_key(&src.id) {
                if skip_vol_id == Some(src.id) {
                    if (dst.volume() - src.volume()).abs() > 1e-6 {
                        skipped_vol = true;
                    }
                } else {
                    dst.set_volume(src.volume());
                }
            }
        }
    }
    skipped_vol
}

/// Pulls canonical volumes/mutes from `shared` into destination state while
/// keeping updates pending when `audio_ready` is false or a channel matches
/// `dragging_fader`. Returns `None` when nothing was pending.
fn pull_shared_state_into(
    dst_config: &mut WinUiConfig,
    dst_states: &mut [ChannelState],
    shared: &mut SharedAudio,
    synced_state_rev: &mut u64,
    dragging_fader: Option<ChannelId>,
    audio_ready: bool,
) -> Option<Vec<ChannelId>> {
    if shared.state_rev == *synced_state_rev && shared.pending_audio_sync.is_empty() {
        return None;
    }
    let skipped_drag = sync_channel_volumes_and_mutes(
        dst_config,
        dst_states,
        &shared.config,
        &shared.states,
        dragging_fader,
    );
    let mut ready_ids = Vec::new();
    let mut deferred_ids = Vec::new();
    if audio_ready {
        for id in std::mem::take(&mut shared.pending_audio_sync) {
            if dragging_fader == Some(id) {
                deferred_ids.push(id);
            } else {
                ready_ids.push(id);
            }
        }
    } else {
        deferred_ids = std::mem::take(&mut shared.pending_audio_sync);
    }
    shared.pending_audio_sync = deferred_ids;
    if audio_ready && !skipped_drag && shared.pending_audio_sync.is_empty() {
        *synced_state_rev = shared.state_rev;
    }
    Some(ready_ids)
}

/// Writes a channel volume (`0..=150%`) to the single shared source of truth,
/// bumps `state_rev`, marks the channel for WASAPI session sync, and pushes the
/// new gain immediately to the live virtual audio host.
fn apply_shared_channel_volume(
    shared: &Rc<RefCell<SharedAudio>>,
    id: ChannelId,
    value_pct: f64,
) -> (f32, u64) {
    #[allow(clippy::cast_possible_truncation)]
    let vol = (value_pct / 100.0).clamp(0.0, 1.5) as f32;
    let mut s = shared.borrow_mut();
    if let Some(state) = s.states.iter_mut().find(|st| st.id == id) {
        state.set_volume(vol.min(1.0));
    }
    s.config.channel_volumes.insert(id, vol);
    if !s.pending_audio_sync.contains(&id) {
        s.pending_audio_sync.push(id);
    }
    let ctrl = shared_live_controls(&s);
    if let Some(ctrl) = ctrl {
        match id {
            ChannelId::Master => ctrl.set_master_gain(vol),
            _ => {
                if let Some(rv) = to_virtual_channel(id) {
                    ctrl.set_channel_gain(rv, vol);
                }
            }
        }
    }
    s.state_rev = s.state_rev.wrapping_add(1);
    let rev = s.state_rev;
    drop(s);
    mark_config_dirty();
    (vol, rev)
}

/// Toggles a channel mute in the single shared source of truth, bumps `state_rev`,
/// marks the channel for WASAPI session sync, and pushes the mute immediately to
/// the live virtual audio host / Mic DSP.
fn toggle_shared_channel_mute(shared: &Rc<RefCell<SharedAudio>>, id: ChannelId) -> (bool, u64) {
    let mut s = shared.borrow_mut();
    let mut new_muted = false;
    if let Some(state) = s.states.iter_mut().find(|st| st.id == id) {
        state.muted = !state.muted;
        new_muted = state.muted;
    }
    s.config.channel_mutes.insert(id, new_muted);
    if !s.pending_audio_sync.contains(&id) {
        s.pending_audio_sync.push(id);
    }
    let ctrl = shared_live_controls(&s);
    if let Some(ctrl) = ctrl {
        match id {
            ChannelId::Master => ctrl.set_master_mute(new_muted),
            _ => {
                if let Some(rv) = to_virtual_channel(id) {
                    ctrl.set_channel_mute(rv, new_muted);
                }
            }
        }
    }
    if id == ChannelId::Mic {
        let mic_cfg = shared_live_mic_config(&s);
        if let Some(mic_cfg) = mic_cfg
            && let Ok(mut cfg) = mic_cfg.lock()
        {
            cfg.muted = new_muted;
            drop(cfg);
            if let Some(dsp) = s.runtime.as_ref().and_then(|rt| rt.dsp.as_ref()) {
                dsp.mark_mic_dirty();
            }
        }
    }
    s.state_rev = s.state_rev.wrapping_add(1);
    let rev = s.state_rev;
    drop(s);
    mark_config_dirty();
    (new_muted, rev)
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
    AttachComplete,
    FlushConfig,
    FlyoutVolume { id: ChannelId, value: f64 },
    FlyoutToggleMute(ChannelId),
    OpenMain,
    Quit,
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod flyout_win32 {
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    const WS_EX_APPWINDOW: isize = 0x0004_0000;
    const VK_ESCAPE: i32 = 0x1B;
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

    pub fn main_window_hwnd() -> isize {
        let mut search = MainSearchCtx {
            target_pid: std::process::id(),
            found_hwnd: 0,
        };
        unsafe {
            EnumWindows(enum_main_cb, (&raw mut search) as isize);
        }
        search.found_hwnd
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
            const HTCLIENT: isize = 1;
            const IDC_ARROW: usize = 32512;
            const IDC_SIZENWSE: usize = 32642;
            const IDC_SIZENESW: usize = 32643;
            const IDC_SIZEWE: usize = 32644;
            const IDC_SIZENS: usize = 32645;
            const IDC_IBEAM: usize = 32513;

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

const FLYOUT_CLIENT_W: f64 = 348.0;
const FLYOUT_CLIENT_H: f64 = 356.0;
const FLYOUT_PADDING: f64 = 14.0;
const FLYOUT_LABEL_W: f64 = 56.0;
const FLYOUT_TRACK_W: f64 = 160.0;
const FLYOUT_VALUE_W: f64 = 48.0;
const FLYOUT_MUTE_W: f64 = 32.0;
const FLYOUT_COL_GAP: f64 = 8.0;
const FLYOUT_VOL_MIN: f64 = 0.0;
const FLYOUT_VOL_MAX: f64 = 150.0;
const FLYOUT_THUMB_D: f64 = 12.0;

#[cfg(test)]
mod tray_flyout_slider_tests {
    use super::*;

    #[test]
    fn tray_flyout_layout_fits_without_clipping() {
        let inner_w = FLYOUT_CLIENT_W - 2.0 * FLYOUT_PADDING;
        let row_w =
            FLYOUT_LABEL_W + FLYOUT_TRACK_W + FLYOUT_VALUE_W + FLYOUT_MUTE_W + 3.0 * FLYOUT_COL_GAP;
        assert!(
            row_w <= inner_w + 1e-9,
            "row width {row_w} exceeds flyout inner width {inner_w}"
        );
        // Track at 138% leaves a clearly visible unfilled segment up to 150%.
        let frac_138 = (138.0 / FLYOUT_VOL_MAX).clamp(0.0, 1.0);
        let left_138 = frac_138 * FLYOUT_TRACK_W;
        let right_138 = FLYOUT_TRACK_W - left_138;
        let thumb_138 =
            (left_138 - FLYOUT_THUMB_D / 2.0).clamp(0.0, FLYOUT_TRACK_W - FLYOUT_THUMB_D);
        assert!((frac_138 - 0.92).abs() < 1e-9);
        assert!(right_138 > 12.0);
        assert!(thumb_138 + FLYOUT_THUMB_D <= FLYOUT_TRACK_W);
        // Track at 150% keeps thumb fully inside [0, FLYOUT_TRACK_W].
        let thumb_150 =
            (FLYOUT_TRACK_W - FLYOUT_THUMB_D / 2.0).clamp(0.0, FLYOUT_TRACK_W - FLYOUT_THUMB_D);
        assert!((thumb_150 + FLYOUT_THUMB_D - FLYOUT_TRACK_W).abs() < 1e-9);
        // Value column fits "138%", "150%", and "Mute".
        const { assert!(FLYOUT_VALUE_W >= 44.0) };
    }

    #[test]
    fn tray_flyout_slider_drag_ids_are_unique_per_channel() {
        let channels = Channel::defaults();
        let mut ids = Vec::new();
        for ch in &channels {
            let id = slider_drag_id(
                &format!("tray-{}", ch.label),
                FLYOUT_VOL_MIN,
                FLYOUT_VOL_MAX,
                FLYOUT_TRACK_W,
            );
            assert!(!ids.contains(&id), "duplicate slider id for {}", ch.label);
            ids.push(id);
        }
    }

    #[test]
    fn tray_flyout_slider_maps_and_steps_full_0_to_150_range() {
        assert!(
            (slider_x_to_value(-20.0, FLYOUT_TRACK_W, FLYOUT_VOL_MIN, FLYOUT_VOL_MAX) - 0.0).abs()
                < 1e-9
        );
        assert!(
            (slider_x_to_value(147.2, FLYOUT_TRACK_W, FLYOUT_VOL_MIN, FLYOUT_VOL_MAX) - 138.0)
                .abs()
                < 1e-9
        );
        assert!(
            (slider_x_to_value(
                FLYOUT_TRACK_W,
                FLYOUT_TRACK_W,
                FLYOUT_VOL_MIN,
                FLYOUT_VOL_MAX
            ) - 150.0)
                .abs()
                < 1e-9
        );
        assert!(
            (slider_x_to_value(300.0, FLYOUT_TRACK_W, FLYOUT_VOL_MIN, FLYOUT_VOL_MAX) - 150.0)
                .abs()
                < 1e-9
        );

        let none = InputModifiers::NONE;
        let shift = InputModifiers::SHIFT;
        assert_eq!(
            slider_key_step(
                VirtualKey::RIGHT,
                none,
                138.0,
                FLYOUT_VOL_MIN,
                FLYOUT_VOL_MAX
            ),
            Some(145.5)
        );
        assert_eq!(
            slider_key_step(
                VirtualKey::RIGHT,
                shift,
                138.0,
                FLYOUT_VOL_MIN,
                FLYOUT_VOL_MAX
            ),
            Some(139.5)
        );
        assert_eq!(
            slider_key_step(
                VirtualKey::PAGE_UP,
                none,
                140.0,
                FLYOUT_VOL_MIN,
                FLYOUT_VOL_MAX
            ),
            Some(150.0)
        );
        assert_eq!(
            slider_key_step(
                VirtualKey::HOME,
                none,
                138.0,
                FLYOUT_VOL_MIN,
                FLYOUT_VOL_MAX
            ),
            Some(0.0)
        );
        assert_eq!(
            slider_key_step(VirtualKey::END, none, 138.0, FLYOUT_VOL_MIN, FLYOUT_VOL_MAX),
            Some(150.0)
        );
    }

    #[test]
    fn shared_state_sync_preserves_boost_and_skips_active_drag() {
        let channels = Channel::defaults();
        let mut src_states: Vec<ChannelState> =
            channels.iter().map(|c| ChannelState::new(c.id)).collect();
        let mut dst_states = src_states.clone();
        let mut src_cfg = WinUiConfig::default();
        let mut dst_cfg = WinUiConfig::default();
        src_cfg.channel_volumes.insert(ChannelId::Mic, 1.38);
        src_cfg.channel_volumes.insert(ChannelId::Game, 0.42);
        src_cfg.channel_mutes.insert(ChannelId::Mic, true);
        if let Some(st) = src_states.iter_mut().find(|s| s.id == ChannelId::Mic) {
            st.muted = true;
        }
        dst_cfg.channel_volumes.insert(ChannelId::Game, 0.77);

        // Skip Game because it is actively being dragged in the destination view.
        let skipped = sync_channel_volumes_and_mutes(
            &mut dst_cfg,
            &mut dst_states,
            &src_cfg,
            &src_states,
            Some(ChannelId::Game),
        );
        assert!(skipped);
        assert!((dst_cfg.channel_volumes[&ChannelId::Mic] - 1.38).abs() < 1e-6);
        assert!((dst_cfg.channel_volumes[&ChannelId::Game] - 0.77).abs() < 1e-6);
        assert!(dst_cfg.channel_mutes[&ChannelId::Mic]);
        assert!(
            dst_states
                .iter()
                .find(|s| s.id == ChannelId::Mic)
                .unwrap()
                .muted
        );
        assert!(
            (dst_states
                .iter()
                .find(|s| s.id == ChannelId::Mic)
                .unwrap()
                .volume()
                - 1.0)
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn apply_shared_volume_and_mute_update_shared_source_without_clamping_boost() {
        let channels = Channel::defaults();
        let states: Vec<ChannelState> = channels.iter().map(|c| ChannelState::new(c.id)).collect();
        let shared = Rc::new(RefCell::new(SharedAudio {
            runtime: None,
            live_controls: None,
            live_mic_config: None,
            startup: std::sync::Arc::new(std::sync::Mutex::new(StartupProgress {
                in_progress: false,
                stage: String::new(),
                started_at: Instant::now(),
                ready_runtime: None,
                ready_controls: None,
                ready_mic_config: None,
                attach_complete: false,
                apply_master_pending: false,
            })),
            channels,
            states,
            config: WinUiConfig::default(),
            state_rev: 0,
            pending_audio_sync: Vec::new(),
        }));

        let (vol1, rev1) = apply_shared_channel_volume(&shared, ChannelId::Mic, 138.0);
        let (vol2, rev2) = apply_shared_channel_volume(&shared, ChannelId::Mic, 150.0);
        assert!((vol1 - 1.38).abs() < 1e-5);
        assert!((vol2 - 1.50).abs() < 1e-5);
        assert_eq!(rev1, 1);
        assert_eq!(rev2, 2);
        {
            let s = shared.borrow();
            assert!((s.config.channel_volumes[&ChannelId::Mic] - 1.50).abs() < 1e-5);
            assert_eq!(s.pending_audio_sync, vec![ChannelId::Mic]);
        }

        let (muted, rev3) = toggle_shared_channel_mute(&shared, ChannelId::Mic);
        assert!(muted);
        assert_eq!(rev3, 3);
        let s = shared.borrow();
        assert!(s.config.channel_mutes[&ChannelId::Mic]);
        assert!(
            s.states
                .iter()
                .find(|st| st.id == ChannelId::Mic)
                .unwrap()
                .muted
        );
    }

    #[test]
    fn pull_shared_state_defers_active_drag_until_release() {
        let channels = Channel::defaults();
        let states: Vec<ChannelState> = channels.iter().map(|c| ChannelState::new(c.id)).collect();
        let mut dst_cfg = WinUiConfig::default();
        dst_cfg.channel_volumes.insert(ChannelId::Game, 0.80);
        dst_cfg.channel_volumes.insert(ChannelId::Mic, 0.50);
        let mut dst_states = states.clone();
        let shared = Rc::new(RefCell::new(SharedAudio {
            runtime: None,
            live_controls: None,
            live_mic_config: None,
            startup: std::sync::Arc::new(std::sync::Mutex::new(StartupProgress {
                in_progress: false,
                stage: String::new(),
                started_at: Instant::now(),
                ready_runtime: None,
                ready_controls: None,
                ready_mic_config: None,
                attach_complete: true,
                apply_master_pending: false,
            })),
            channels,
            states,
            config: WinUiConfig::default(),
            state_rev: 0,
            pending_audio_sync: Vec::new(),
        }));
        let mut synced_rev = 0;

        let _ = apply_shared_channel_volume(&shared, ChannelId::Game, 0.0);
        let _ = apply_shared_channel_volume(&shared, ChannelId::Mic, 130.0);

        // While dragging Game, Mic syncs immediately but Game stays pending and unacknowledged.
        let ready = {
            let mut s = shared.borrow_mut();
            pull_shared_state_into(
                &mut dst_cfg,
                &mut dst_states,
                &mut s,
                &mut synced_rev,
                Some(ChannelId::Game),
                true,
            )
            .unwrap()
        };
        assert_eq!(ready, vec![ChannelId::Mic]);
        assert!((dst_cfg.channel_volumes[&ChannelId::Mic] - 1.30).abs() < 1e-5);
        assert!((dst_cfg.channel_volumes[&ChannelId::Game] - 0.80).abs() < 1e-5);
        assert_eq!(synced_rev, 0);
        assert_eq!(shared.borrow().pending_audio_sync, vec![ChannelId::Game]);

        // Re-pulling during the same drag keeps Game deferred.
        let ready_again = {
            let mut s = shared.borrow_mut();
            pull_shared_state_into(
                &mut dst_cfg,
                &mut dst_states,
                &mut s,
                &mut synced_rev,
                Some(ChannelId::Game),
                true,
            )
            .unwrap()
        };
        assert_eq!(ready_again, Vec::<ChannelId>::new());
        assert_eq!(synced_rev, 0);
        assert_eq!(shared.borrow().pending_audio_sync, vec![ChannelId::Game]);

        // After drag cleanup clears dragging_fader, Game reconciles and rev advances.
        let after_release = {
            let mut s = shared.borrow_mut();
            pull_shared_state_into(
                &mut dst_cfg,
                &mut dst_states,
                &mut s,
                &mut synced_rev,
                None,
                true,
            )
            .unwrap()
        };
        assert_eq!(after_release, vec![ChannelId::Game]);
        assert!((dst_cfg.channel_volumes[&ChannelId::Game] - 0.0).abs() < 1e-5);
        assert_eq!(shared.borrow().pending_audio_sync, Vec::<ChannelId>::new());
        assert_eq!(synced_rev, shared.borrow().state_rev);
    }

    #[test]
    fn pull_shared_state_retains_pending_sync_before_audio_ready() {
        let channels = Channel::defaults();
        let states: Vec<ChannelState> = channels.iter().map(|c| ChannelState::new(c.id)).collect();
        let mut dst_cfg = WinUiConfig::default();
        dst_cfg.channel_volumes.insert(ChannelId::Mic, 0.80);
        let mut dst_states = states.clone();
        let shared = Rc::new(RefCell::new(SharedAudio {
            runtime: None,
            live_controls: None,
            live_mic_config: None,
            startup: std::sync::Arc::new(std::sync::Mutex::new(StartupProgress {
                in_progress: false,
                stage: String::new(),
                started_at: Instant::now(),
                ready_runtime: None,
                ready_controls: None,
                ready_mic_config: None,
                attach_complete: false,
                apply_master_pending: false,
            })),
            channels,
            states,
            config: WinUiConfig::default(),
            state_rev: 0,
            pending_audio_sync: Vec::new(),
        }));
        let mut synced_rev = 0;

        let _ = apply_shared_channel_volume(&shared, ChannelId::Mic, 0.0);
        let _ = toggle_shared_channel_mute(&shared, ChannelId::Master);

        // Before runtime adoption, UI state merges but pending_audio_sync and rev stay open.
        let ready = {
            let mut s = shared.borrow_mut();
            pull_shared_state_into(
                &mut dst_cfg,
                &mut dst_states,
                &mut s,
                &mut synced_rev,
                None,
                false,
            )
            .unwrap()
        };
        assert_eq!(ready, Vec::<ChannelId>::new());
        assert!((dst_cfg.channel_volumes[&ChannelId::Mic] - 0.0).abs() < 1e-5);
        assert!(
            dst_states
                .iter()
                .find(|st| st.id == ChannelId::Master)
                .unwrap()
                .muted
        );
        assert_eq!(synced_rev, 0);
        assert_eq!(
            shared.borrow().pending_audio_sync,
            vec![ChannelId::Mic, ChannelId::Master]
        );

        // Once audio is ready, deferred updates replay and rev advances.
        let adopted = {
            let mut s = shared.borrow_mut();
            pull_shared_state_into(
                &mut dst_cfg,
                &mut dst_states,
                &mut s,
                &mut synced_rev,
                None,
                true,
            )
            .unwrap()
        };
        assert_eq!(adopted, vec![ChannelId::Mic, ChannelId::Master]);
        assert_eq!(shared.borrow().pending_audio_sync, Vec::<ChannelId>::new());
        assert_eq!(synced_rev, shared.borrow().state_rev);
    }

    #[test]
    fn attach_completion_preserves_live_master_edits_over_startup_snapshot() {
        let initial = BridgeControlsState {
            master_gain: 0.0,
            master_muted: true,
            ..BridgeControlsState::default()
        };
        let controls = rustmix_virtual::BridgeControls::with_initial(initial);
        let mut startup = StartupProgress {
            in_progress: true,
            stage: "Attaching...".to_string(),
            started_at: Instant::now(),
            ready_runtime: None,
            ready_controls: None,
            ready_mic_config: None,
            attach_complete: false,
            apply_master_pending: false,
        };
        let mut config = WinUiConfig::default();
        config.channel_volumes.insert(ChannelId::Master, 0.85);
        let mut states = vec![ChannelState::new(ChannelId::Master)];

        // User mutes Master and lowers gain to 45% before attach completes.
        config.channel_volumes.insert(ChannelId::Master, 0.45);
        config.channel_mutes.insert(ChannelId::Master, true);
        states[0].set_volume(0.45);
        states[0].muted = true;
        controls.set_master_gain(0.45);
        controls.set_master_mute(true);

        // Attach completion only signals the UI thread; it does not touch `controls`.
        mark_attach_finished(&mut startup, "Virtual devices: 5/5 attached".to_string());
        assert!(startup.attach_complete);
        assert!(startup.apply_master_pending);
        let snap = controls.snapshot();
        assert!((snap.master_gain - 0.45).abs() < 1e-5);
        assert!(snap.master_muted);

        // UI thread consumes the signal once and applies canonical Master state.
        assert!(take_pending_master_after_attach(&mut startup));
        let (m_vol, m_muted) = canonical_master_controls(&config, &states);
        controls.set_master_gain(m_vol);
        controls.set_master_mute(m_muted);
        let snap_after = controls.snapshot();
        assert!((snap_after.master_gain - 0.45).abs() < 1e-5);
        assert!(snap_after.master_muted);
        assert!(!take_pending_master_after_attach(&mut startup));
    }

    #[test]
    fn tray_only_pre_adoption_edits_reach_bridge_controls_and_mic_dsp() {
        let channels = Channel::defaults();
        let states: Vec<ChannelState> = channels.iter().map(|c| ChannelState::new(c.id)).collect();
        let shared = Rc::new(RefCell::new(SharedAudio {
            runtime: None,
            live_controls: None,
            live_mic_config: None,
            startup: std::sync::Arc::new(std::sync::Mutex::new(StartupProgress {
                in_progress: true,
                stage: "Starting...".to_string(),
                started_at: Instant::now(),
                ready_runtime: None,
                ready_controls: None,
                ready_mic_config: None,
                attach_complete: false,
                apply_master_pending: false,
            })),
            channels,
            states,
            config: WinUiConfig::default(),
            state_rev: 0,
            pending_audio_sync: Vec::new(),
        }));

        // Edits made before `ready_runtime` exists are persisted and queued.
        let _ = apply_shared_channel_volume(&shared, ChannelId::Game, 35.0);
        let _ = apply_shared_channel_volume(&shared, ChannelId::Mic, 140.0);
        let _ = toggle_shared_channel_mute(&shared, ChannelId::Mic);
        let _ = apply_shared_channel_volume(&shared, ChannelId::Master, 45.0);
        let _ = toggle_shared_channel_mute(&shared, ChannelId::Master);

        // Background runtime lands with startup silence while device attach is still running.
        let controls = rustmix_virtual::BridgeControls::with_initial(BridgeControlsState {
            master_gain: 0.0,
            master_muted: true,
            ..BridgeControlsState::default()
        });
        let mic_cfg =
            std::sync::Arc::new(std::sync::Mutex::new(rustmix_dsp::MicDspConfig::default()));
        {
            let startup = std::sync::Arc::clone(&shared.borrow().startup);
            let mut st = startup.lock().unwrap();
            st.ready_controls = Some(controls.clone());
            st.ready_mic_config = Some(std::sync::Arc::clone(&mic_cfg));
        }

        // Headless arrival replays non-Master channels while keeping Master startup-silent.
        let (wake, applied_master) = handle_headless_attach_complete(&shared);
        assert!(!wake);
        assert_eq!(applied_master, None);
        let snap = controls.snapshot();
        assert!((snap.channel_gains[0] - 0.35).abs() < 1e-5); // Game
        assert!((snap.channel_gains[4] - 1.40).abs() < 1e-5); // Mic
        assert!(snap.channel_mutes[4]); // Mic muted on bridge
        assert!(mic_cfg.lock().unwrap().muted); // Mic muted on DSP
        assert!((snap.master_gain - 0.0).abs() < 1e-5); // Startup silence preserved
        assert!(snap.master_muted);

        // Pre-attach live tray edits reach the bridge immediately via `ready_controls`.
        let _ = apply_shared_channel_volume(&shared, ChannelId::Game, 62.0);
        let _ = apply_shared_channel_volume(&shared, ChannelId::Chat, 125.0);
        let snap_live = controls.snapshot();
        assert!((snap_live.channel_gains[0] - 0.62).abs() < 1e-5);
        assert!((snap_live.channel_gains[1] - 1.25).abs() < 1e-5);

        // Attach completes: headless replay releases Master to current canonical state.
        {
            let startup = std::sync::Arc::clone(&shared.borrow().startup);
            let mut st = startup.lock().unwrap();
            mark_attach_finished(&mut st, "Virtual devices: 5/5 attached".to_string());
        }
        let (wake2, applied_master2) = handle_headless_attach_complete(&shared);
        assert!(!wake2);
        assert!(applied_master2.is_some());
        let snap_after = controls.snapshot();
        assert!((snap_after.master_gain - 0.45).abs() < 1e-5);
        assert!(snap_after.master_muted);
        assert!((snap_after.channel_gains[0] - 0.62).abs() < 1e-5);
        assert!((snap_after.channel_gains[1] - 1.25).abs() < 1e-5);
        assert!((snap_after.channel_gains[4] - 1.40).abs() < 1e-5);
        assert!(snap_after.channel_mutes[4]);
        assert!(mic_cfg.lock().unwrap().muted);

        // Post-attach live tray edits also reach the bridge immediately.
        let _ = apply_shared_channel_volume(&shared, ChannelId::Aux, 80.0);
        let _ = toggle_shared_channel_mute(&shared, ChannelId::Master);
        let snap_post = controls.snapshot();
        assert!((snap_post.channel_gains[3] - 0.80).abs() < 1e-5);
        assert!(!snap_post.master_muted);

        // Pending WASAPI sync remains queued for when the main window eventually opens.
        let pending = shared.borrow().pending_audio_sync.clone();
        for ch in [
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Aux,
            ChannelId::Mic,
            ChannelId::Master,
        ] {
            assert!(pending.contains(&ch));
        }
    }
}

struct TrayFlyout {
    shared: Rc<RefCell<SharedAudio>>,
    app_sender: LocalSender<AppMsg>,
    opened_at: Instant,
    hwnd: isize,
    styled: bool,
    slider_drag: Rc<RefCell<Option<SliderDragState>>>,
    synced_state_rev: u64,
}

#[derive(Clone, Debug)]
enum FlyoutMsg {
    CheckDismiss,
    SetVolume { id: ChannelId, value: f64 },
    ToggleMute(ChannelId),
    Noop,
}

impl Component for TrayFlyout {
    type Input = SharedWindowInput;
    type Message = FlyoutMsg;

    fn create(input: &SharedWindowInput, ctx: &ComponentContext<Self>) -> Self {
        let synced_state_rev = input.shared.borrow().state_rev;
        ctx.spawn_background(|_token| {
            std::thread::sleep(Duration::from_millis(40));
            FlyoutMsg::CheckDismiss
        });
        Self {
            shared: Rc::clone(&input.shared),
            app_sender: input.app_sender.clone(),
            opened_at: Instant::now(),
            hwnd: 0,
            styled: false,
            slider_drag: Rc::new(RefCell::new(None)),
            synced_state_rev,
        }
    }

    fn input_changed(&mut self, _input: &SharedWindowInput, _ctx: &ComponentContext<Self>) {
        self.synced_state_rev = self.shared.borrow().state_rev;
    }

    fn update(&mut self, msg: FlyoutMsg, ctx: &ComponentContext<Self>) {
        match msg {
            FlyoutMsg::Noop => {}
            FlyoutMsg::SetVolume { id, value } => {
                let (_vol, rev) = apply_shared_channel_volume(&self.shared, id, value);
                self.synced_state_rev = rev;
                let _ = self.app_sender.send(AppMsg::SyncFromWindow);
            }
            FlyoutMsg::ToggleMute(id) => {
                let (_muted, rev) = toggle_shared_channel_mute(&self.shared, id);
                self.synced_state_rev = rev;
                let _ = self.app_sender.send(AppMsg::SyncFromWindow);
            }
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

        let tick_100_x = FLYOUT_TRACK_W * (100.0 / FLYOUT_VOL_MAX);
        let rows: Vec<View> = channels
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
                let pct_text = if muted {
                    "Mute".to_string()
                } else {
                    format!("{vol_pct:.0}%")
                };
                Grid::new()
                    .columns([
                        GridLength::Pixel(FLYOUT_LABEL_W),
                        GridLength::Pixel(FLYOUT_TRACK_W),
                        GridLength::Pixel(FLYOUT_VALUE_W),
                        GridLength::Pixel(FLYOUT_MUTE_W),
                    ])
                    .column_spacing(FLYOUT_COL_GAP)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        TextBlock::new()
                            .text(ch.label.clone())
                            .font_size(12.5)
                            .foreground(label_fg)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(0),
                        {
                            let track_w = FLYOUT_TRACK_W;
                            let frac = (vol_pct / FLYOUT_VOL_MAX).clamp(0.0, 1.0);
                            let left_w = (frac * track_w).clamp(0.0, track_w);
                            let right_w = (track_w - left_w).max(0.0);
                            let thumb_x = (left_w - FLYOUT_THUMB_D / 2.0)
                                .clamp(0.0, (track_w - FLYOUT_THUMB_D).max(0.0));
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
                            let slider_id = slider_drag_id(
                                &format!("tray-{}", ch.label),
                                FLYOUT_VOL_MIN,
                                FLYOUT_VOL_MAX,
                                track_w,
                            );
                            let drag_down = Rc::clone(&self.slider_drag);
                            let drag_move = Rc::clone(&self.slider_drag);
                            let drag_up = Rc::clone(&self.slider_drag);
                            let drag_lost = Rc::clone(&self.slider_drag);
                            let drag_cancel = Rc::clone(&self.slider_drag);
                            let key_cb =
                                ctx.callback(move |v: f64| FlyoutMsg::SetVolume { id, value: v });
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
                                .capture_pointer_on_press(true)
                                .is_tab_stop(true)
                                .allow_focus_on_interaction(true)
                                .focus_on_pointer_release(true)
                                .on_pointer_pressed(ctx.callback(move |ev: PointerEventInfo| {
                                    if ev.is_right_button_pressed || ev.is_middle_button_pressed {
                                        return FlyoutMsg::Noop;
                                    }
                                    *drag_down.borrow_mut() = Some(SliderDragState {
                                        slider_id,
                                        pointer_id: ev.pointer_id,
                                    });
                                    FlyoutMsg::SetVolume {
                                        id,
                                        value: slider_x_to_value(
                                            ev.x,
                                            track_w,
                                            FLYOUT_VOL_MIN,
                                            FLYOUT_VOL_MAX,
                                        ),
                                    }
                                }))
                                .on_pointer_moved(ctx.callback(move |ev: PointerEventInfo| {
                                    let is_active = *drag_move.borrow()
                                        == Some(SliderDragState {
                                            slider_id,
                                            pointer_id: ev.pointer_id,
                                        });
                                    if !is_active {
                                        return FlyoutMsg::Noop;
                                    }
                                    if !ev.is_left_button_pressed && !ev.is_captured {
                                        *drag_move.borrow_mut() = None;
                                        return FlyoutMsg::Noop;
                                    }
                                    FlyoutMsg::SetVolume {
                                        id,
                                        value: slider_x_to_value(
                                            ev.x,
                                            track_w,
                                            FLYOUT_VOL_MIN,
                                            FLYOUT_VOL_MAX,
                                        ),
                                    }
                                }))
                                .on_pointer_released(ctx.callback(move |ev: PointerEventInfo| {
                                    let mut slot = drag_up.borrow_mut();
                                    if *slot
                                        == Some(SliderDragState {
                                            slider_id,
                                            pointer_id: ev.pointer_id,
                                        })
                                    {
                                        *slot = None;
                                        return FlyoutMsg::SetVolume {
                                            id,
                                            value: slider_x_to_value(
                                                ev.x,
                                                track_w,
                                                FLYOUT_VOL_MIN,
                                                FLYOUT_VOL_MAX,
                                            ),
                                        };
                                    }
                                    FlyoutMsg::Noop
                                }))
                                .on_pointer_capture_lost(ctx.callback(move |()| {
                                    let mut slot = drag_lost.borrow_mut();
                                    if slot.is_some_and(|d| d.slider_id == slider_id) {
                                        *slot = None;
                                    }
                                    FlyoutMsg::Noop
                                }))
                                .on_pointer_canceled(ctx.callback(move |()| {
                                    let mut slot = drag_cancel.borrow_mut();
                                    if slot.is_some_and(|d| d.slider_id == slider_id) {
                                        *slot = None;
                                    }
                                    FlyoutMsg::Noop
                                }))
                                .on_preview_key_down(RoutedCallback::new(
                                    move |ev: KeyEventInfo| {
                                        if let Some(next) = slider_key_step(
                                            ev.key,
                                            ev.modifiers,
                                            vol_pct,
                                            FLYOUT_VOL_MIN,
                                            FLYOUT_VOL_MAX,
                                        ) {
                                            key_cb.call(next);
                                            true
                                        } else {
                                            false
                                        }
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
                                            Rectangle::new()
                                                .width(1.0)
                                                .height(8.0)
                                                .fill(divider_bg)
                                                .canvas_left(tick_100_x - 0.5)
                                                .canvas_top(6.0),
                                            Border::new()
                                                .width(FLYOUT_THUMB_D)
                                                .height(FLYOUT_THUMB_D)
                                                .corner_radius(FLYOUT_THUMB_D / 2.0)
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
                            .on_pointer_pressed(
                                ctx.callback(move |_: PointerEventInfo| FlyoutMsg::ToggleMute(id)),
                            )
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

        let scale_row = Grid::new()
            .columns([
                GridLength::Pixel(FLYOUT_LABEL_W),
                GridLength::Pixel(FLYOUT_TRACK_W),
                GridLength::Pixel(FLYOUT_VALUE_W),
                GridLength::Pixel(FLYOUT_MUTE_W),
            ])
            .column_spacing(FLYOUT_COL_GAP)
            .children((Canvas::new()
                .width(FLYOUT_TRACK_W)
                .height(14.0)
                .is_hit_test_visible(false)
                .children((
                    TextBlock::new()
                        .text("0")
                        .font_size(10.0)
                        .foreground(label_fg)
                        .canvas_left(0.0)
                        .canvas_top(0.0),
                    TextBlock::new()
                        .text("100%")
                        .font_size(10.0)
                        .foreground(label_fg)
                        .width(32.0)
                        .text_alignment(TextAlignment::Center)
                        .canvas_left((tick_100_x - 16.0).max(0.0))
                        .canvas_top(0.0),
                    TextBlock::new()
                        .text("150%")
                        .font_size(10.0)
                        .foreground(label_fg)
                        .width(34.0)
                        .text_alignment(TextAlignment::Right)
                        .canvas_left(FLYOUT_TRACK_W - 34.0)
                        .canvas_top(0.0),
                ))
                .grid_column(1),));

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

        let _ = panel_bg;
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
            .padding(FLYOUT_PADDING)
            .pointer_cursor(InputSystemCursorShape::Arrow)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .content(StackPanel::new().spacing(8.0).children((
                header,
                StackPanel::new().spacing(4.0).children(rows),
                scale_row,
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
            .client_size(FLYOUT_CLIENT_W, FLYOUT_CLIENT_H)
            .always_on_top(true)
            .minimizable(false)
            .maximizable(false);
        if let Some(pt) = input.flyout_anchor {
            visuals = visuals
                .initial_position(ScreenPoint::new((pt.x - 312).max(16), (pt.y - 380).max(16)));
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

struct TrayKeepAlive;

impl Component for TrayKeepAlive {
    type Input = ();
    type Message = ();

    fn create(_input: &(), _ctx: &ComponentContext<Self>) -> Self {
        Self
    }

    fn update(&mut self, _msg: (), _ctx: &ComponentContext<Self>) {}

    fn view(&self, _input: &(), ctx: &mut ViewContext<Self>) -> View {
        ctx.window_visuals(
            WindowVisuals::new()
                .client_size(1.0, 1.0)
                .initial_position(ScreenPoint::new(-32000, -32000))
                .minimizable(false)
                .maximizable(false),
        );
        let _ = native_tray::hide_keepalive_window();
        ctx.window_frame(
            "RustMixTrayKeepAlive",
            Grid::new().rows([GridLength::Star(1.0)]),
        )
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
            ready_controls: None,
            ready_mic_config: None,
            attach_complete: false,
            apply_master_pending: false,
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
                        let render = dedup_physical_devices(
                            thread.list_devices().unwrap_or_default(),
                        );
                        let capture = dedup_physical_devices(
                            thread.list_capture_devices().unwrap_or_default(),
                        );
                        let enum_ms = t_enum.elapsed().as_millis();
                        log_line(&format!(
                            "[startup] device_enum={enum_ms} ms (render={}, capture={})",
                            render.len(),
                            capture.len()
                        ));

                        if let Ok(mut st) = startup_bg.lock() {
                            st.stage = "Attaching virtual audio devices (5 parallel)...".to_string();
                        }
                        let bridge_render: Vec<_> = render
                            .iter()
                            .filter(|d| {
                                !is_virtual_device(&d.name)
                                    && !config_bg.device_manager.is_excluded(&d.name)
                            })
                            .cloned()
                            .collect();
                        let bridge_capture: Vec<_> = capture
                            .iter()
                            .filter(|d| {
                                !is_virtual_device(&d.name)
                                    && !config_bg.device_manager.is_excluded(&d.name)
                            })
                            .cloned()
                            .collect();
                        let live_render_names: Vec<String> =
                            bridge_render.iter().map(|d| d.name.clone()).collect();
                        let live_capture_names: Vec<String> =
                            bridge_capture.iter().map(|d| d.name.clone()).collect();
                        let saved_out_id = config_bg
                            .selected_devices
                            .get(&ChannelId::Master)
                            .or_else(|| config_bg.selected_devices.get(&ChannelId::Game))
                            .map(String::as_str);
                        let saved_mic_id = config_bg
                            .selected_devices
                            .get(&ChannelId::Mic)
                            .map(String::as_str);
                        let dm_out_id = config_bg
                            .device_manager
                            .auto_switch_fallback
                            .then(|| {
                                config_bg
                                    .device_manager
                                    .resolve_best_device(ChannelId::Master, &live_render_names)
                            })
                            .flatten()
                            .and_then(|name| bridge_render.iter().find(|d| d.name == name))
                            .map(|d| d.id.as_str());
                        let dm_mic_id = config_bg
                            .device_manager
                            .auto_switch_fallback
                            .then(|| {
                                config_bg
                                    .device_manager
                                    .resolve_best_device(ChannelId::Mic, &live_capture_names)
                            })
                            .flatten()
                            .and_then(|name| bridge_capture.iter().find(|d| d.name == name))
                            .map(|d| d.id.as_str());
                        let pref_out = dm_out_id.or_else(|| {
                            saved_out_id.filter(|id| bridge_render.iter().any(|d| d.id == *id))
                        });
                        let pref_mic = dm_mic_id.or_else(|| {
                            saved_mic_id.filter(|id| bridge_capture.iter().any(|d| d.id == *id))
                        });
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
                            &bridge_render,
                            &bridge_capture,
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
                                    drop(mcfg);
                                    controls.mark_mic_dirty();
                                }
                            },
                        ) {
                            Ok((mut host, controls)) => {
                                let virt_ms = t_virt.elapsed().as_millis();
                                let startup_cb = std::sync::Arc::clone(&startup_bg);
                                let t_attach_all = Instant::now();
                                host.attach_all_in_background(move |done, total, name| {
                                    let wall_ms = t_attach_all.elapsed().as_millis();
                                    log_line(&format!(
                                        "[startup] attach {done}/{total}: {name} [wall={wall_ms} ms]"
                                    ));
                                    if let Ok(mut st) = startup_cb.lock() {
                                        if done >= total {
                                            mark_attach_finished(
                                                &mut st,
                                                format!(
                                                    "Virtual devices: {done}/{total} attached ({wall_ms} ms)"
                                                ),
                                            );
                                            ATTACH_COMPLETE_PENDING.store(
                                                true,
                                                std::sync::atomic::Ordering::Release,
                                            );
                                        }
                                    }
                                });
                                let msg = format!(
                                    "Virtual host ready ({virt_ms} ms); attaching 5/5 devices..."
                                );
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
                        st.ready_controls = virtual_host.as_ref().map(VirtualAudioHost::controls);
                        st.ready_mic_config = dsp
                            .as_ref()
                            .map(|d| std::sync::Arc::clone(&d.mic_config));
                        st.ready_runtime = Some(AudioRuntime {
                            audio,
                            virtual_host,
                            dsp,
                            virtual_status,
                            status: status_text,
                        });
                    }
                    // Signal the UI thread so tray-only mode immediately replays any
                    // pre-ready edits (leaving Master silent until `attach_complete`).
                    ATTACH_COMPLETE_PENDING.store(true, Ordering::Release);
                });
        }

        let minimize_to_tray = config.minimize_to_tray;
        let start_hidden =
            config.start_in_background || std::env::args().any(|a| a == "--background");
        let shared = Rc::new(RefCell::new(SharedAudio {
            runtime: None,
            live_controls: None,
            live_mic_config: None,
            startup,
            channels,
            states,
            config,
            state_rev: 0,
            pending_audio_sync: Vec::new(),
        }));

        // Register UI-thread poll timer for single-instance focus requests
        // and debounced config persistence even when the main window is closed.
        register_app_poll_timer(context.sender());

        if start_hidden {
            context.show_window("tray_host");
            log_line(&format!(
                "[startup] config={config_ms} ms; starting minimized in system tray (--background)"
            ));
        } else {
            if minimize_to_tray {
                context.show_window("tray_host");
            }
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
                    if let Some(anchor) = native_tray::take_last_anchor() {
                        self.flyout_anchor = Some(anchor);
                    }
                    self.rev = self.rev.wrapping_add(1);
                    context.show_window("tray_flyout");
                } else if key == Key::from("restart") {
                    self.flush_config_now();
                    {
                        let shared = self.shared.borrow();
                        log_line(&format!(
                            "[restart] flushed selected_devices={} volumes={} mutes={} chatmix={:.2}",
                            shared.config.selected_devices.len(),
                            shared.config.channel_volumes.len(),
                            shared.config.channel_mutes.len(),
                            shared.config.chat_mix_balance
                        ));
                    }
                    native_tray::remove();
                    if spawn_restart_self() {
                        context.exit();
                    } else {
                        let (accent_rgb, minimize_to_tray, lang) = {
                            let shared = self.shared.borrow();
                            (
                                shared.config.accent_rgb,
                                shared.config.minimize_to_tray,
                                shared.config.language,
                            )
                        };
                        native_tray::sync(minimize_to_tray, ensure_accent_ico(accent_rgb), lang);
                    }
                } else if key == Key::from("quit") {
                    self.flush_config_now();
                    native_tray::remove();
                    context.exit();
                }
            }
            AppMsg::SyncFromWindow => {
                self.rev = self.rev.wrapping_add(1);
            }
            AppMsg::AttachComplete => {
                let (wake_window, applied_headless) = handle_headless_attach_complete(&self.shared);
                if let Some((m_vol, m_muted)) = applied_headless {
                    log_line(&format!(
                        "[startup] unmuted_after_attach_headless master={:.0}% muted={m_muted}",
                        m_vol * 100.0
                    ));
                }
                if wake_window {
                    self.rev = self.rev.wrapping_add(1);
                }
            }
            AppMsg::FlushConfig => {
                self.flush_config_now();
            }
            AppMsg::FlyoutVolume { id, value } => {
                let _ = apply_shared_channel_volume(&self.shared, id, value);
                self.rev = self.rev.wrapping_add(1);
            }
            AppMsg::FlyoutToggleMute(id) => {
                let _ = toggle_shared_channel_mute(&self.shared, id);
                self.rev = self.rev.wrapping_add(1);
            }
            AppMsg::OpenMain => context.show_window("main"),
            AppMsg::Quit => {
                self.flush_config_now();
                native_tray::remove();
                context.exit();
            }
        }
    }

    fn view(&self, _input: &(), _context: &ApplicationViewContext<Self>) -> ApplicationView {
        let (accent_rgb, minimize_to_tray, lang) = {
            let shared = self.shared.borrow();
            (
                shared.config.accent_rgb,
                shared.config.minimize_to_tray,
                shared.config.language,
            )
        };
        let win_input = SharedWindowInput {
            shared: Rc::clone(&self.shared),
            app_sender: self.app_sender.clone(),
            flyout_anchor: self.flyout_anchor,
            rev: self.rev,
        };
        native_tray::sync(minimize_to_tray, ensure_accent_ico(accent_rgb), lang);
        ApplicationView::new()
            .window::<TrayKeepAlive>("tray_host", ())
            .window::<RustMixWinUi>("main", win_input.clone())
            .window::<TrayFlyout>("tray_flyout", win_input)
    }
}

impl RustMixApp {
    fn flush_config_now(&self) {
        let mut shared = self.shared.borrow_mut();
        let states_snapshot = shared.states.clone();
        shared.config.capture_states(&states_snapshot);
        if shared.config.save() {
            clear_config_dirty();
        }
    }
}

// ---------------------------------------------------------------------------
// Single-instance guard + debounced config persistence timer
// ---------------------------------------------------------------------------
const CONFIG_DEBOUNCE_MS: u64 = 350;
static SHOW_MAIN_REQUESTED: AtomicBool = AtomicBool::new(false);
static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static ATTACH_COMPLETE_PENDING: AtomicBool = AtomicBool::new(false);
static CONFIG_DIRTY: AtomicBool = AtomicBool::new(false);
static KEEPALIVE_HIDDEN: AtomicBool = AtomicBool::new(false);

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
mod native_tray {
    use super::{APP_SENDER, AppLanguage, AppMsg, Key, ScreenPoint, log_line};
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};
    use std::ptr;

    type Handle = *mut c_void;
    type Hwnd = *mut c_void;
    type Hicon = *mut c_void;
    type Hmenu = *mut c_void;
    type Hinstance = *mut c_void;
    type Lresult = isize;
    type Wparam = usize;
    type Lparam = isize;

    const WM_NULL: u32 = 0x0000;
    const WM_CONTEXTMENU: u32 = 0x007B;
    const WM_USER: u32 = 0x0400;
    const WM_TRAYICON: u32 = WM_USER + 42;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONUP: u32 = 0x0205;

    const NIM_ADD: u32 = 0x0000_0000;
    const NIM_MODIFY: u32 = 0x0000_0001;
    const NIM_DELETE: u32 = 0x0000_0002;
    const NIF_MESSAGE: u32 = 0x0000_0001;
    const NIF_ICON: u32 = 0x0000_0002;
    const NIF_TIP: u32 = 0x0000_0004;
    const NIF_INFO: u32 = 0x0000_0010;
    const NIIF_INFO: u32 = 0x0000_0001;
    const ICON_ID: u32 = 1;

    const IMAGE_ICON: u32 = 1;
    const LR_LOADFROMFILE: u32 = 0x0000_0010;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;

    const MF_STRING: u32 = 0x0000_0000;
    const MF_SEPARATOR: u32 = 0x0000_0800;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_BOTTOMALIGN: u32 = 0x0020;
    const TPM_NONOTIFY: u32 = 0x0080;
    const TPM_RETURNCMD: u32 = 0x0100;

    const IDM_OPEN: usize = 1001;
    const IDM_QUICK: usize = 1002;
    const IDM_RESTART: usize = 1003;
    const IDM_QUIT: usize = 1004;

    const PREFERRED_APP_MODE_ALLOW_DARK: i32 = 1;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, Wparam, Lparam) -> Lresult>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: Hinstance,
        h_icon: Hicon,
        h_cursor: Handle,
        hbr_background: Handle,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: Hicon,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        hwnd: Hwnd,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: Hicon,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: [u8; 16],
        h_balloon_icon: Hicon,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> Hinstance;
        fn LoadLibraryW(file_name: *const u16) -> Handle;
        fn GetProcAddress(module: Handle, proc_name: *const u8) -> *const c_void;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> Hwnd;
        fn ShowWindow(hwnd: isize, cmd_show: i32) -> i32;
        fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, new_long: isize) -> isize;
        fn RegisterClassExW(wc: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: Hwnd,
            menu: Hmenu,
            instance: Hinstance,
            param: *mut c_void,
        ) -> Hwnd;
        fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: Wparam, lparam: Lparam) -> Lresult;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn GetSystemMetrics(index: i32) -> i32;
        fn LoadImageW(
            instance: isize,
            name: *const u16,
            img_type: u32,
            cx: i32,
            cy: i32,
            load: u32,
        ) -> isize;
        fn DestroyIcon(icon: Hicon) -> i32;
        fn GetCursorPos(point: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: Wparam, lparam: Lparam) -> i32;
        fn CreatePopupMenu() -> Hmenu;
        fn AppendMenuW(menu: Hmenu, flags: u32, new_item: usize, text: *const u16) -> i32;
        fn TrackPopupMenuEx(
            menu: Hmenu,
            flags: u32,
            x: i32,
            y: i32,
            hwnd: Hwnd,
            params: *const c_void,
        ) -> i32;
        fn DestroyMenu(menu: Hmenu) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn Shell_NotifyIconW(message: u32, data: *const NotifyIconDataW) -> i32;
    }

    struct TrayState {
        hwnd: Hwnd,
        hicon: Hicon,
        icon_path: Option<PathBuf>,
        added: bool,
        lang: AppLanguage,
        taskbar_created_msg: u32,
        uxtheme_ready: bool,
        flush_menu_themes: Option<unsafe extern "system" fn()>,
        last_menu_anchor: Option<ScreenPoint>,
    }

    thread_local! {
        static TRAY_STATE: RefCell<TrayState> = RefCell::new(TrayState {
            hwnd: ptr::null_mut(),
            hicon: ptr::null_mut(),
            icon_path: None,
            added: false,
            lang: AppLanguage::System,
            taskbar_created_msg: 0,
            uxtheme_ready: false,
            flush_menu_themes: None,
            last_menu_anchor: None,
        });
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn tip_buf(text: &str) -> [u16; 128] {
        let mut buf = [0u16; 128];
        for (slot, unit) in buf.iter_mut().take(127).zip(text.encode_utf16()) {
            *slot = unit;
        }
        buf
    }

    fn init_dark_menu_theme(state: &mut TrayState) {
        if state.uxtheme_ready {
            return;
        }
        state.uxtheme_ready = true;
        unsafe {
            let dll = wide("uxtheme.dll");
            let module = LoadLibraryW(dll.as_ptr());
            if module.is_null() {
                return;
            }
            // Ordinal 135: SetPreferredAppMode(AllowDark = 1)
            let set_mode = GetProcAddress(module, 135usize as *const u8);
            if !set_mode.is_null() {
                let func: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
                func(PREFERRED_APP_MODE_ALLOW_DARK);
            }
            // Ordinal 136: FlushMenuThemes()
            let flush = GetProcAddress(module, 136usize as *const u8);
            if !flush.is_null() {
                let func: unsafe extern "system" fn() = std::mem::transmute(flush);
                func();
                state.flush_menu_themes = Some(func);
            }
        }
    }

    fn load_small_icon(path: &Path) -> Hicon {
        let path_w = wide(&path.to_string_lossy());
        unsafe {
            let cx = GetSystemMetrics(SM_CXSMICON).max(16);
            let cy = GetSystemMetrics(SM_CYSMICON).max(16);
            LoadImageW(0, path_w.as_ptr(), IMAGE_ICON, cx, cy, LR_LOADFROMFILE) as Hicon
        }
    }

    fn make_nid(hwnd: Hwnd, hicon: Hicon) -> NotifyIconDataW {
        NotifyIconDataW {
            cb_size: u32::try_from(std::mem::size_of::<NotifyIconDataW>()).unwrap_or(0),
            hwnd,
            u_id: ICON_ID,
            u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            u_callback_message: WM_TRAYICON,
            h_icon: hicon,
            sz_tip: tip_buf("RustMix"),
            dw_state: 0,
            dw_state_mask: 0,
            sz_info: [0; 256],
            u_timeout_or_version: 0,
            sz_info_title: [0; 64],
            dw_info_flags: 0,
            guid_item: [0; 16],
            h_balloon_icon: ptr::null_mut(),
        }
    }

    fn ensure_hwnd(state: &mut TrayState) -> bool {
        if !state.hwnd.is_null() {
            return true;
        }
        init_dark_menu_theme(state);
        unsafe {
            let class_name = wide("RustMixNativeTrayHost");
            let instance = GetModuleHandleW(ptr::null());
            let wc = WndClassExW {
                cb_size: u32::try_from(std::mem::size_of::<WndClassExW>()).unwrap_or(0),
                style: 0,
                lpfn_wnd_proc: Some(tray_wnd_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: instance,
                h_icon: ptr::null_mut(),
                h_cursor: ptr::null_mut(),
                hbr_background: ptr::null_mut(),
                lpsz_menu_name: ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
                h_icon_sm: ptr::null_mut(),
            };
            let _ = RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null_mut(),
            );
            if hwnd.is_null() {
                log_line("native_tray: failed to create tray host window");
                return false;
            }
            let tb = wide("TaskbarCreated");
            state.taskbar_created_msg = RegisterWindowMessageW(tb.as_ptr());
            state.hwnd = hwnd;
        }
        true
    }

    fn show_context_menu(hwnd: Hwnd) {
        let (lang, flush) = TRAY_STATE.with(|cell| {
            let st = cell.borrow();
            (st.lang, st.flush_menu_themes)
        });
        unsafe {
            if let Some(flush_fn) = flush {
                flush_fn();
            }
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let open_text = wide(lang.tr("Open RustMix", "Abrir RustMix"));
            let quick_text = wide(lang.tr("Quick mixer", "Mezclador rápido"));
            let restart_text = wide(lang.tr("Restart RustMix", "Reiniciar RustMix"));
            let quit_text = wide(lang.tr("Quit", "Salir"));
            AppendMenuW(menu, MF_STRING, IDM_OPEN, open_text.as_ptr());
            AppendMenuW(menu, MF_STRING, IDM_QUICK, quick_text.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            AppendMenuW(menu, MF_STRING, IDM_RESTART, restart_text.as_ptr());
            AppendMenuW(menu, MF_STRING, IDM_QUIT, quit_text.as_ptr());

            let mut pt = Point { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            TRAY_STATE.with(|cell| {
                cell.borrow_mut().last_menu_anchor = Some(ScreenPoint::new(pt.x, pt.y));
            });
            SetForegroundWindow(hwnd as isize);
            let cmd = TrackPopupMenuEx(
                menu,
                TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                hwnd,
                ptr::null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);

            let key = match usize::try_from(cmd).ok() {
                Some(IDM_OPEN) => Some("open"),
                Some(IDM_QUICK) => Some("quick"),
                Some(IDM_RESTART) => Some("restart"),
                Some(IDM_QUIT) => Some("quit"),
                _ => None,
            };
            if let Some(key) = key {
                APP_SENDER.with(|slot| {
                    if let Some(tx) = slot.borrow().as_ref() {
                        let _ = tx.send(AppMsg::TrayMenu(Key::from(key)));
                    }
                });
            }
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: Hwnd,
        msg: u32,
        wparam: Wparam,
        lparam: Lparam,
    ) -> Lresult {
        let is_taskbar_created = TRAY_STATE.with(|cell| {
            cell.try_borrow()
                .is_ok_and(|st| st.taskbar_created_msg != 0 && msg == st.taskbar_created_msg)
        });
        if is_taskbar_created {
            TRAY_STATE.with(|cell| {
                let st = cell.borrow();
                if st.added && !st.hicon.is_null() {
                    let nid = make_nid(st.hwnd, st.hicon);
                    unsafe {
                        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
                    }
                }
            });
            return 0;
        }
        if msg == WM_TRAYICON {
            let event = u32::try_from(lparam & 0xFFFF).unwrap_or(0);
            match event {
                WM_LBUTTONUP => {
                    let mut pt = Point { x: 0, y: 0 };
                    unsafe {
                        GetCursorPos(&mut pt);
                    }
                    APP_SENDER.with(|slot| {
                        if let Some(tx) = slot.borrow().as_ref() {
                            let _ = tx.send(AppMsg::TrayActivate(ScreenPoint::new(pt.x, pt.y)));
                        }
                    });
                    return 0;
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    show_context_menu(hwnd);
                    return 0;
                }
                _ => {}
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub fn sync(enabled: bool, icon_path: Option<String>, lang: AppLanguage) {
        TRAY_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            st.lang = lang;
            if !enabled {
                if st.added && !st.hwnd.is_null() {
                    let nid = make_nid(st.hwnd, st.hicon);
                    unsafe {
                        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                    }
                    st.added = false;
                }
                return;
            }
            let Some(path) = icon_path.map(PathBuf::from) else {
                return;
            };
            if !ensure_hwnd(&mut st) {
                return;
            }
            let path_changed = st.icon_path.as_ref() != Some(&path);
            if path_changed {
                let new_icon = load_small_icon(&path);
                if !new_icon.is_null() {
                    if !st.hicon.is_null() {
                        unsafe {
                            let _ = DestroyIcon(st.hicon);
                        }
                    }
                    st.hicon = new_icon;
                    st.icon_path = Some(path);
                }
            }
            if st.hicon.is_null() {
                return;
            }
            let nid = make_nid(st.hwnd, st.hicon);
            if !st.added {
                unsafe {
                    if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                        st.added = true;
                    }
                }
            } else if path_changed {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
                }
            }
        });
    }

    pub fn hide_keepalive_window() -> bool {
        const GWL_EXSTYLE: i32 = -20;
        const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
        const WS_EX_APPWINDOW: isize = 0x0004_0000;
        const SW_HIDE: i32 = 0;

        let title = wide("RustMixTrayKeepAlive");
        unsafe {
            let hwnd = FindWindowW(ptr::null(), title.as_ptr());
            if !hwnd.is_null() {
                let raw = hwnd as isize;
                let ex = GetWindowLongPtrW(raw, GWL_EXSTYLE);
                let patched = (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
                if patched != ex {
                    let _ = SetWindowLongPtrW(raw, GWL_EXSTYLE, patched);
                }
                let _ = ShowWindow(raw, SW_HIDE);
                return true;
            }
        }
        false
    }

    pub fn take_last_anchor() -> Option<ScreenPoint> {
        TRAY_STATE.with(|cell| cell.borrow_mut().last_menu_anchor.take())
    }

    /// Shows a native Windows notification balloon/toast anchored to the RustMix tray icon.
    pub fn notify(title: &str, body: &str) {
        TRAY_STATE.with(|cell| {
            let st = cell.borrow();
            if !st.added || st.hwnd.is_null() {
                return;
            }
            let mut nid = make_nid(st.hwnd, st.hicon);
            nid.u_flags = NIF_INFO;
            nid.dw_info_flags = NIIF_INFO;
            write_utf16_buf(&mut nid.sz_info_title, title);
            write_utf16_buf(&mut nid.sz_info, body);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        });
    }

    fn write_utf16_buf<const N: usize>(buf: &mut [u16; N], text: &str) {
        let units: Vec<u16> = text.encode_utf16().take(N.saturating_sub(1)).collect();
        buf.fill(0);
        buf[..units.len()].copy_from_slice(&units);
    }

    pub fn remove() {
        TRAY_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            if st.added && !st.hwnd.is_null() {
                let nid = make_nid(st.hwnd, st.hicon);
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                }
                st.added = false;
            }
        });
    }
}

#[cfg(not(target_os = "windows"))]
mod native_tray {
    use super::AppLanguage;

    pub fn sync(_enabled: bool, _icon_path: Option<String>, _lang: AppLanguage) {}
    pub fn hide_keepalive_window() -> bool {
        true
    }
    pub fn take_last_anchor() -> Option<ScreenPoint> {
        None
    }
    pub fn notify(_title: &str, _body: &str) {}
    pub fn remove() {}
}

fn localize_update_channel(channel: updater::UpdateChannel, lang: AppLanguage) -> &'static str {
    match channel {
        updater::UpdateChannel::Stable => lang.tr("Stable", "Estable"),
        updater::UpdateChannel::Beta => lang.tr("Beta", "Beta"),
        updater::UpdateChannel::Development => lang.tr("Development", "Desarrollo"),
    }
}

fn localize_startup_stage(stage: &str, lang: AppLanguage) -> String {
    if lang.resolve() != AppLanguage::Spanish {
        return stage.to_owned();
    }
    match stage {
        "Starting..." => return "Iniciando...".to_owned(),
        "Starting audio engine..." => return "Iniciando motor de audio...".to_owned(),
        "Starting virtual audio devices..." => {
            return "Iniciando dispositivos de audio virtuales...".to_owned();
        }
        "Enumerating audio devices..." => return "Enumerando dispositivos de audio...".to_owned(),
        "Attaching virtual audio devices (5 parallel)..." => {
            return "Conectando dispositivos de audio virtuales (5 en paralelo)...".to_owned();
        }
        "Virtual devices ready" => return "Dispositivos virtuales listos".to_owned(),
        "Virtual host waiting for WASAPI" => {
            return "Host virtual esperando a WASAPI".to_owned();
        }
        _ => {}
    }
    if let Some(rest) = stage.strip_prefix("Virtual devices: ") {
        let translated = rest.replace(" attached", " conectados");
        return format!("Dispositivos virtuales: {translated}");
    }
    if let Some(rest) = stage.strip_prefix("Virtual host ready (") {
        if let Some((ms, _)) = rest.split_once("); attaching ") {
            return format!("Host virtual listo ({ms}); conectando 5/5 dispositivos...");
        }
    }
    if let Some(err) = stage.strip_prefix("Virtual host unavailable: ") {
        return format!("Host virtual no disponible: {err}");
    }
    stage.to_owned()
}

fn installed_changelog_notes(lang: AppLanguage) -> &'static str {
    if lang.resolve() == AppLanguage::Spanish {
        r"## RustMix v0.2.0-beta.3
- Entrada permanente de **Novedades** en la barra lateral para consultar los cambios tras cada actualización.
- Traducción completa al español en Mezclador, canales de reproducción (EQ, audio espacial, refuerzo, volumen inteligente), Micrófono, Ajustes, bandeja y notificaciones.
- Ocultada la entrada **Guía** hasta que la versión rediseñada esté lista.

## RustMix v0.2.0-beta.2
- Enrutamiento por canal estable al desconectar/reconectar auriculares USB o jack y al reiniciar desde la bandeja.
- Fallback automático con notificaciones nativas de Windows indicando el dispositivo activo y el anterior (con soporte automático EN/ES).
- Corrección de uso excesivo de CPU y chasquidos en el servidor USB/IP.
- Menú de bandeja estilo Windows 11 con **Abrir RustMix**, **Mezclador rápido**, **Reiniciar RustMix** y **Salir**.
- Raíles redondeados unificados de 6 DIP y captura de puntero en faders y controles deslizantes.
- Persistencia atómica del Administrador de dispositivos (`winui_config.json` + `device_manager.json`).
- Endurecimiento de seguridad en USB/IP capture IN (límite 64 KiB) y en el actualizador (SHA-256 en memoria y bloqueo `FileShare::Read` antes de `RunAs`).
- Migración de licencia a **GPL-3.0-only** (`Nynele`).

## RustMix v0.2.0-beta.1
- Primera versión beta pública con 5 canales virtuales (`Game`, `Chat`, `Media`, `Aux`, `Mic`), DSP de micrófono y actualizador automático."
    } else {
        r"## RustMix v0.2.0-beta.3
- Permanent **What's new** entry in the sidebar to view release highlights and changelog history after updates.
- Complete Spanish localization across Mixer, playback channels (EQ, spatial audio, volume boost, smart volume), Microphone, Settings, tray, and notifications.
- Hidden unfinished **Guide** entry until the hover-based setup guide lands.

## RustMix v0.2.0-beta.2
- Reliable per-channel routing across physical unplug/replug and tray restarts.
- Automatic fallback with native Windows notifications naming the active and previous devices (auto EN/ES).
- Eliminated USB/IP spin-wait CPU burn and audio crackle.
- Windows 11-style tray menu with **Open RustMix**, **Quick mixer**, **Restart RustMix**, and **Quit**.
- Unified rounded 6 DIP fader and level-meter rails with reliable pointer capture.
- Atomic Device Manager persistence (`winui_config.json` + `device_manager.json`).
- Security hardening for USB/IP capture IN (64 KiB cap) and updater (in-memory SHA-256 + `FileShare::Read` lock before `RunAs`).
- License migration to **GPL-3.0-only** (`Nynele`).

## RustMix v0.2.0-beta.1
- First public beta featuring 5 virtual endpoints (`Game`, `Chat`, `Media`, `Aux`, `Mic`), microphone DSP, and auto-updater."
    }
}

fn format_device_switch_notification(
    lang: AppLanguage,
    is_mic: bool,
    from_name: Option<&str>,
    to_name: &str,
    is_fallback: bool,
) -> (String, String) {
    let to_short = compact_device_name(to_name);
    let from_short = from_name.map(compact_device_name);
    let es = lang.resolve() == AppLanguage::Spanish;
    let title = match (is_mic, is_fallback, es) {
        (false, true, false) => "Audio output switched (fallback)",
        (false, true, true) => "Salida de audio cambiada (alternativa)",
        (false, false, false) => "Audio output switched",
        (false, false, true) => "Salida de audio cambiada",
        (true, true, false) => "Microphone switched (fallback)",
        (true, true, true) => "Micrófono cambiado (alternativa)",
        (true, false, false) => "Microphone switched",
        (true, false, true) => "Micrófono cambiado",
    };
    let body = match (from_short, is_fallback, es) {
        (Some(old), true, false) => format!("Using \"{to_short}\" instead of \"{old}\""),
        (Some(old), true, true) => format!("Usando \"{to_short}\" en lugar de \"{old}\""),
        (Some(old), false, false) => format!("Now using \"{to_short}\" (was \"{old}\")"),
        (Some(old), false, true) => format!("Ahora usando \"{to_short}\" (antes \"{old}\")"),
        (None, _, false) => format!("Now using \"{to_short}\""),
        (None, _, true) => format!("Ahora usando \"{to_short}\""),
    };
    (title.to_owned(), body)
}

fn spawn_restart_self() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        log_line("Restart failed: could not resolve current executable path");
        return false;
    };
    match std::process::Command::new(&exe).arg("--restart").spawn() {
        Ok(_) => {
            log_line("Restart requested: spawned replacement RustMix instance");
            true
        }
        Err(err) => {
            log_line(&format!(
                "Restart failed: could not spawn {}: {err}",
                exe.display()
            ));
            false
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod single_instance {
    use super::SHOW_MAIN_REQUESTED;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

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
        try_acquire(true)
    }

    /// Waits for an exiting instance to release the mutex during `--restart`.
    pub fn wait_and_acquire(max_wait: Duration) -> Option<SingleInstanceGuard> {
        let deadline = Instant::now() + max_wait;
        loop {
            if let Some(guard) = try_acquire(false) {
                return Some(guard);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }

    fn try_acquire(signal_existing: bool) -> Option<SingleInstanceGuard> {
        let mutex_name = wide("Local\\RustMix.SingleInstance");
        let event_name = wide("Local\\RustMix.ShowMainWindow");

        let mutex = unsafe { CreateMutexW(ptr::null(), 1, mutex_name.as_ptr()) };
        if !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                if signal_existing {
                    let ev = OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr());
                    if !ev.is_null() {
                        SetEvent(ev);
                        CloseHandle(ev);
                    }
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
        if !KEEPALIVE_HIDDEN.load(Ordering::Acquire) && native_tray::hide_keepalive_window() {
            KEEPALIVE_HIDDEN.store(true, Ordering::Release);
        }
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
        if ATTACH_COMPLETE_PENDING.swap(false, Ordering::AcqRel) {
            APP_SENDER.with(|slot| {
                if let Some(tx) = slot.borrow().as_ref() {
                    let _ = tx.send(AppMsg::AttachComplete);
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
        let restarting = std::env::args().any(|arg| arg == "--restart");
        let guard = if restarting {
            single_instance::wait_and_acquire(Duration::from_secs(6))
        } else {
            single_instance::acquire_or_signal()
        };
        let Some(guard) = guard else {
            log_line("Second instance detected; signaled existing RustMix instance and exited");
            return;
        };
        guard
    };

    if let Err(err) = App::run_application::<RustMixApp>(()) {
        log_line(&format!("WinUI 3 app failed: {err:?}"));
    }
}

fn dropdown_pill_state(
    hovered_idx: Option<usize>,
    last_hovered_idx: Option<usize>,
    selected: Option<usize>,
    item_count: usize,
    has_configure_footer: bool,
    row_h: f64,
) -> (f64, bool) {
    let active_pill_idx = hovered_idx.or(selected);
    let pill_target_y = active_pill_idx.or(last_hovered_idx).map_or(0.0, |i| {
        if has_configure_footer && i >= item_count {
            // Past the 1px hairline + 1px top + 1px bottom margin onto Configure…
            (item_count as f64) * row_h + 3.0
        } else {
            (i.min(item_count.saturating_sub(1)) as f64) * row_h
        }
    });
    let pill_visible = active_pill_idx
        .is_some_and(|i| i < item_count || (has_configure_footer && i == item_count));
    (pill_target_y, pill_visible)
}

#[cfg(test)]
mod dropdown_pill_tests {
    use super::dropdown_pill_state;

    const ROW_H: f64 = 24.0;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < f64::EPSILON,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn hover_moves_pill_to_hovered_row_and_shows_it() {
        let (y, visible) = dropdown_pill_state(Some(3), Some(3), Some(1), 5, false, ROW_H);
        assert_close(y, 3.0 * ROW_H);
        assert!(visible);
    }

    #[test]
    fn leaving_item_with_selection_glides_back_to_selected_row() {
        let (y, visible) = dropdown_pill_state(None, Some(4), Some(1), 5, false, ROW_H);
        assert_close(y, 1.0 * ROW_H);
        assert!(visible);
    }

    #[test]
    fn leaving_item_without_selection_stays_at_last_hovered_row_while_fading_out() {
        let (y, visible) = dropdown_pill_state(None, Some(3), None, 5, false, ROW_H);
        assert_close(y, 3.0 * ROW_H);
        assert!(!visible);
    }

    #[test]
    fn leaving_configure_footer_without_selection_stays_on_footer_while_fading_out() {
        let (y, visible) = dropdown_pill_state(None, Some(3), None, 3, true, ROW_H);
        assert_close(y, 3.0 * ROW_H + 3.0);
        assert!(!visible);
    }

    #[test]
    fn no_hover_no_history_and_no_selection_defaults_to_origin_hidden() {
        let (y, visible) = dropdown_pill_state(None, None, None, 4, true, ROW_H);
        assert_close(y, 0.0);
        assert!(!visible);
    }

    #[test]
    fn stale_last_hover_without_footer_clamps_to_last_row_hidden() {
        let (y, visible) = dropdown_pill_state(None, Some(6), None, 4, false, ROW_H);
        assert_close(y, 3.0 * ROW_H);
        assert!(!visible);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_inside_capsule(seg: CapsuleSegment, capsule_w: f64, capsule_h: f64) {
        assert!(seg.width > 0.0);
        assert!(seg.height > 0.0);
        assert!(seg.left >= -1e-6);
        assert!(seg.top >= -1e-6);
        assert!(seg.left + seg.width <= capsule_w + 1e-6);
        assert!(seg.top + seg.height <= capsule_h + 1e-6);
        // Radii must be finite, non-negative, and bounded by half the smaller dimension.
        let cr = seg.corner_radius;
        assert!(cr.is_finite_non_negative());
        let max_r = (seg.width.min(seg.height)) * 0.5 + 1e-6;
        assert!(cr.top_left <= max_r);
        assert!(cr.top_right <= max_r);
        assert!(cr.bottom_right <= max_r);
        assert!(cr.bottom_left <= max_r);
        // Check each corner circle center stays within the outer capsule boundary.
        let outer_r = (capsule_w * 0.5).min(capsule_h * 0.5);
        let corners = [
            (seg.left + cr.top_left, seg.top + cr.top_left, cr.top_left),
            (
                seg.left + seg.width - cr.top_right,
                seg.top + cr.top_right,
                cr.top_right,
            ),
            (
                seg.left + seg.width - cr.bottom_right,
                seg.top + seg.height - cr.bottom_right,
                cr.bottom_right,
            ),
            (
                seg.left + cr.bottom_left,
                seg.top + seg.height - cr.bottom_left,
                cr.bottom_left,
            ),
        ];
        for (cx, cy, r) in corners {
            let cap_cy = if cy < outer_r {
                outer_r
            } else if cy > capsule_h - outer_r {
                capsule_h - outer_r
            } else {
                cy
            };
            let dx = cx - capsule_w * 0.5;
            let dy = cy - cap_cy;
            let dist = (dx * dx + dy * dy).sqrt();
            assert!(
                dist + r <= outer_r + 1e-6,
                "corner ({cx}, {cy}) r={r} overflows capsule {capsule_w}x{capsule_h} (dist={dist}, outer_r={outer_r})"
            );
        }
    }

    pub fn dev(id: &str, name: &str, is_default: bool) -> AudioDevice {
        AudioDevice {
            id: id.to_owned(),
            name: name.to_owned(),
            is_default,
        }
    }

    #[test]
    fn dedup_physical_devices_filters_virtual_and_duplicate_ids() {
        let input = vec![
            dev("id-virt", "Speakers (RustMix - Game)", false),
            dev("id-1", "Headphones (A)", false),
            dev("ID-1", "Headphones (A)", true),
            dev("id-2", "Headphones (B)", false),
        ];
        let out = dedup_physical_devices(input);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].id, "ID-1");
        assert!(out[0].is_default);
        assert_eq!(out[1].id, "id-2");
    }

    #[test]
    fn resolve_channel_device_index_skips_excluded_and_handles_saved() {
        let devices = vec![
            dev("id-a", "Headphones (Excluded)", true),
            dev("id-b", "Headphones (Active)", false),
        ];
        let mut dm = device_manager::DeviceManagerState::default();
        dm.exclude_device("Headphones (Excluded)");

        // Even when auto-switch is off and saved ID points to an excluded device,
        // pick the non-excluded physical output.
        dm.auto_switch_fallback = false;
        assert_eq!(
            resolve_channel_device_index(&devices, Some("id-a"), false, &dm, ChannelId::Master),
            Some(1)
        );
        // Saved non-excluded device is preserved.
        assert_eq!(
            resolve_channel_device_index(&devices, Some("id-b"), false, &dm, ChannelId::Master),
            Some(1)
        );
        // Empty list returns None cleanly.
        assert_eq!(
            resolve_channel_device_index(&[], Some("id-b"), false, &dm, ChannelId::Master),
            None
        );

        // When auto-switch is enabled, Device Manager priority wins.
        dm.auto_switch_fallback = true;
        dm.sync_connected_devices(
            &[
                "Headphones (Excluded)".to_owned(),
                "Headphones (Active)".to_owned(),
            ],
            &[],
        );
        assert_eq!(
            resolve_channel_device_index(&devices, None, false, &dm, ChannelId::Master),
            Some(1)
        );
    }

    #[test]
    fn resolve_cached_device_index_prepopulates_before_runtime_adoption() {
        let cached = vec![
            CachedDevice {
                id: "id-excl".to_owned(),
                name: "Realtek Digital Output (Realtek(R) Audio)".to_owned(),
            },
            CachedDevice {
                id: "id-ok".to_owned(),
                name: "Headphones (Nothing Headphone (a))".to_owned(),
            },
        ];
        let names = vec![
            "Realtek Digital Output".to_owned(),
            "Nothing Headphone (a)".to_owned(),
        ];
        let mut dm = device_manager::DeviceManagerState::default();
        dm.exclude_device("Realtek Digital Output (Realtek(R) Audio)");
        assert_eq!(
            resolve_cached_device_index(
                &cached,
                &names,
                Some("id-ok"),
                false,
                &dm,
                ChannelId::Master
            ),
            Some(1)
        );
    }

    #[test]
    fn defaults_banner_only_shows_after_check_when_needed() {
        let empty = DefaultEndpointStatus::default();
        assert!(!should_show_defaults_banner(false, true, &empty));
        assert!(!should_show_defaults_banner(true, false, &empty));
        assert!(should_show_defaults_banner(true, true, &empty));

        let configured = DefaultEndpointStatus {
            playback_is_rustmix_game: true,
            capture_is_rustmix_mic: true,
            playback_default_name: Some("Speakers (RustMix - Game)".to_owned()),
            capture_default_name: Some("Microphone (RustMix - Mic)".to_owned()),
            ..DefaultEndpointStatus::default()
        };
        assert!(!should_show_defaults_banner(true, true, &configured));
    }

    #[test]
    fn mixer_fader_height_preserves_spacing_across_window_heights() {
        for win_h in [680.0, 720.0, 756.0, 900.0, 1080.0] {
            for banner_anim in [0.0, 0.5, 1.0] {
                let outer_chrome = 36.0
                    + 40.0
                    + MIXER_INFOBAR_GAP
                    + MIXER_HEADER_HEIGHT
                    + banner_occupied_height(banner_anim);
                let fader_h = compute_fader_height(win_h, banner_anim);
                let fader_row_h = win_h - outer_chrome - MIXER_CARD_CHROME_HEIGHT;
                assert!(
                    (MIXER_FADER_MIN_HEIGHT..=MIXER_FADER_MAX_HEIGHT).contains(&fader_h),
                    "fader height {fader_h} out of bounds for win_h={win_h} banner={banner_anim}"
                );
                assert!(
                    fader_h + MIXER_FADER_PAD_Y * 2.0 <= fader_row_h + f64::EPSILON,
                    "fader height {fader_h} leaves insufficient padding in row {fader_row_h} for win_h={win_h} banner={banner_anim}"
                );
            }
            // When banner collapses, faders must expand to reclaim the freed space.
            assert!(
                compute_fader_height(win_h, 0.0) > compute_fader_height(win_h, 1.0),
                "expected taller fader when banner is hidden at win_h={win_h}"
            );
        }
    }

    #[test]
    fn meter_fill_is_hidden_at_zero_and_rounded_at_all_levels() {
        let h = 320.0;
        assert_eq!(compute_meter_fill_geometry(0.0, h), None);
        assert_eq!(compute_meter_fill_geometry(0.001, h), None);

        for peak in [0.005_f32, 0.01, 0.02, 0.05, 0.25, 0.5, 0.67, 0.9, 0.99, 1.0] {
            let seg = compute_meter_fill_geometry(peak, h).expect("fill should be visible");
            assert_inside_capsule(seg, MIXER_METER_WIDTH, h);
            assert!(seg.corner_radius.top_left > 0.0);
            assert!(seg.corner_radius.bottom_left > 0.0);
        }

        // At 100% the fill matches the full outer capsule silhouette.
        let full = compute_meter_fill_geometry(1.0, h).expect("full fill");
        assert!((full.top - 0.0).abs() < 1e-6);
        assert!((full.height - h).abs() < 1e-6);
        assert_eq!(
            full.corner_radius,
            CornerRadius::uniform(MIXER_METER_RADIUS)
        );
    }

    #[test]
    fn banner_animation_interpolates_and_settles_cleanly() {
        // Appear (0 -> 1) rises monotonically and settles at exact 1.0.
        let mut prev = 0.0;
        for step in 1..=16 {
            let (next, active) = eval_banner_anim(0.0, 1.0, f64::from(step) * 0.016);
            assert!(next >= prev);
            prev = next;
            if step == 16 {
                assert!(!active);
                assert!((next - 1.0).abs() < f64::EPSILON);
            }
        }
        // Disappear (1 -> 0) drops monotonically and settles at exact 0.0.
        prev = 1.0;
        for step in 1..=16 {
            let (next, active) = eval_banner_anim(1.0, 0.0, f64::from(step) * 0.016);
            assert!(next <= prev);
            prev = next;
            if step == 16 {
                assert!(!active);
                assert!(next.abs() < f64::EPSILON);
            }
        }
        // Content fades out completely before shell collapses below control height.
        assert!(banner_content_opacity(BANNER_CONTENT_MIN_ANIM).abs() < f64::EPSILON);
        assert!(banner_content_opacity(0.4) < f64::EPSILON);
        assert!((banner_shell_opacity(BANNER_CONTENT_MIN_ANIM) - 1.0).abs() < f64::EPSILON);
        assert!(banner_shell_opacity(0.31) > 0.45 && banner_shell_opacity(0.31) < 0.55);
    }

    #[test]
    fn manual_select_promote_priority_survives_restart_with_auto_switch() {
        let dev_a = dev("id-a", "Headphones (A)", true);
        let dev_b = dev("id-b", "Speakers (B)", false);
        let devices = vec![dev_a.clone(), dev_b.clone()];
        let mut dm = device_manager::DeviceManagerState {
            auto_switch_fallback: true,
            ..Default::default()
        };
        dm.channel_priority.insert(
            ChannelId::Game,
            vec![dev_a.name.clone(), dev_b.name.clone()],
        );
        let mut selected = HashMap::new();
        selected.insert(ChannelId::Game, dev_b.id.clone());
        dm.promote_priority(ChannelId::Game, &dev_b.name);

        assert_eq!(
            resolve_channel_device_index(
                &devices,
                selected.get(&ChannelId::Game).map(String::as_str),
                false,
                &dm,
                ChannelId::Game,
            ),
            Some(1)
        );
        dm.exclude_device(&dev_a.name);
        dm.promote_priority(ChannelId::Game, &dev_a.name);
        assert_eq!(dm.channel_priority[&ChannelId::Game][0], dev_b.name);
    }

    #[test]
    fn rebind_and_sync_keep_mixer_selection_and_bridge_target_aligned() {
        let dsp = DspHookControls::default();
        let mic_a = dev("mic-a", "Microphone (A)", true);
        let mic_b = dev("mic-b", "Microphone (B)", false);
        let out_a = dev("out-a", "Speakers (A)", true);
        let out_b = dev("out-b", "Headphones (B)", false);

        // Start bound to Mic A at index 0.
        dsp.set_physical_mic(mic_a.id.clone(), mic_a.name.clone());
        let mut selected = HashMap::new();
        let mut selected_idx = HashMap::new();
        selected_idx.insert(ChannelId::Mic, 0);

        // With auto-switch enabled, higher-priority Mic B reconnects at index 1:
        // syncing updates both the displayed index and dsp.target_mic.
        let mut dm = device_manager::DeviceManagerState {
            auto_switch_fallback: true,
            ..Default::default()
        };
        dm.channel_priority.insert(
            ChannelId::Mic,
            vec!["Microphone (B)".to_owned(), "Microphone (A)".to_owned()],
        );
        sync_channel_group_and_bridge(
            &[mic_a.clone(), mic_b.clone()],
            &[ChannelId::Mic],
            &selected,
            &mut selected_idx,
            true,
            &dm,
            Some(&dsp),
        );
        assert_eq!(selected_idx.get(&ChannelId::Mic), Some(&1));
        assert_eq!(
            dsp.target_mic
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("mic-b")
        );

        // Even if selected index is already aligned, rebind_bridge_mic_if_needed updates stale target_mic.
        dsp.set_physical_mic(mic_a.id.clone(), mic_a.name.clone());
        assert!(rebind_bridge_mic_if_needed(&dsp, &mic_b, "[test] mic"));
        assert!(!rebind_bridge_mic_if_needed(&dsp, &mic_b, "[test] mic"));
        assert_eq!(
            dsp.target_mic
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("mic-b")
        );

        // With auto-switch disabled, saved unavailable output falls back and rebinds bridge too.
        dm.auto_switch_fallback = false;
        selected.insert(ChannelId::Master, "out-missing".to_owned());
        dsp.set_physical_output("out-missing".to_owned(), "Headphones (Missing)".to_owned());
        sync_channel_group_and_bridge(
            &[out_a.clone(), out_b.clone()],
            &[ChannelId::Master],
            &selected,
            &mut selected_idx,
            false,
            &dm,
            Some(&dsp),
        );
        assert_eq!(selected_idx.get(&ChannelId::Master), Some(&0));
        assert_eq!(
            dsp.target_output
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("out-a")
        );

        // With auto-switch disabled, saved present output B stays selected even if A is default.
        selected.insert(ChannelId::Master, "out-b".to_owned());
        sync_channel_group_and_bridge(
            &[out_a, out_b],
            &[ChannelId::Master],
            &selected,
            &mut selected_idx,
            false,
            &dm,
            Some(&dsp),
        );
        assert_eq!(selected_idx.get(&ChannelId::Master), Some(&1));
        assert_eq!(
            dsp.target_output
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("out-b")
        );
    }

    #[test]
    fn cold_boot_missing_preferred_fallback_and_restart_recovery() {
        let headset = AudioDevice {
            id: "out-headset".to_owned(),
            name: "Headphones (Nothing Headphone (a))".to_owned(),
            is_default: false,
        };
        let speakers = AudioDevice {
            id: "out-speakers".to_owned(),
            name: "Speakers (Realtek)".to_owned(),
            is_default: true,
        };

        let mut dm = device_manager::DeviceManagerState {
            auto_switch_fallback: true,
            ..Default::default()
        };
        dm.channel_priority.insert(
            ChannelId::Master,
            vec![headset.name.clone(), speakers.name.clone()],
        );

        // 1. Cold boot with preferred headset absent -> immediate fallback to Speakers.
        let mut selected = HashMap::new();
        selected.insert(ChannelId::Master, headset.id.clone());
        let mut selected_idx = HashMap::new();
        let dsp = DspHookControls::default();
        assert!(dsp.target_output.lock().unwrap().is_none());

        sync_channel_group_and_bridge(
            std::slice::from_ref(&speakers),
            &[ChannelId::Master],
            &selected,
            &mut selected_idx,
            false,
            &dm,
            Some(&dsp),
        );
        assert_eq!(selected_idx.get(&ChannelId::Master), Some(&0));
        assert_eq!(
            dsp.target_output
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("out-speakers")
        );

        // 2. Preferred headset powers on later -> automatically rebinds bridge to headset.
        sync_channel_group_and_bridge(
            &[speakers.clone(), headset.clone()],
            &[ChannelId::Master],
            &selected,
            &mut selected_idx,
            false,
            &dm,
            Some(&dsp),
        );
        assert_eq!(selected_idx.get(&ChannelId::Master), Some(&1));
        assert_eq!(
            dsp.target_output
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("out-headset")
        );

        // 3. Restart after broken empty cold boot (target_output = None, stale saved id)
        //    -> recovers immediately when any eligible device is present.
        let dsp_restart = DspHookControls::default();
        selected.insert(ChannelId::Master, "out-stale-deleted".to_owned());
        selected_idx.clear();
        sync_channel_group_and_bridge(
            &[speakers],
            &[ChannelId::Master],
            &selected,
            &mut selected_idx,
            false,
            &dm,
            Some(&dsp_restart),
        );
        assert_eq!(selected_idx.get(&ChannelId::Master), Some(&0));
        assert_eq!(
            dsp_restart
                .target_output
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("out-speakers")
        );
    }

    #[test]
    fn quarantined_failed_output_falls_back_even_when_still_enumerated() {
        let headset = AudioDevice {
            id: "out-headset".to_owned(),
            name: "Headphones (Nothing Headphone (a))".to_owned(),
            is_default: false,
        };
        let speakers = AudioDevice {
            id: "out-speakers".to_owned(),
            name: "Headphones (Krom Kapsule Microphone)".to_owned(),
            is_default: true,
        };
        let dm = device_manager::DeviceManagerState {
            auto_switch_fallback: true,
            channel_priority: HashMap::from([(
                ChannelId::Master,
                vec![headset.name.clone(), speakers.name.clone()],
            )]),
            ..Default::default()
        };
        let devs = [headset.clone(), speakers.clone()];
        let failed_id = Some(headset.id.as_str());
        let eligible_names: Vec<String> = devs
            .iter()
            .filter(|d| failed_id != Some(d.id.as_str()))
            .map(|d| d.name.clone())
            .collect();
        let picked = dm
            .resolve_best_device(ChannelId::Master, &eligible_names)
            .and_then(|best| {
                devs.iter()
                    .position(|d| d.name == best && failed_id != Some(d.id.as_str()))
            });
        assert_eq!(picked, Some(1));
        assert_eq!(devs[1].name, speakers.name);
    }

    #[test]
    fn meter_peak_hold_stays_clipped_inside_capsule_caps() {
        let h = 320.0;
        assert_eq!(compute_meter_peak_hold_geometry(0.0, h), None);
        assert_eq!(compute_meter_peak_hold_geometry(0.02, h), None);

        for peak in [0.025_f32, 0.05, 0.5, 0.95, 0.99, 1.0] {
            let seg = compute_meter_peak_hold_geometry(peak, h).expect("peak hold visible");
            assert_inside_capsule(seg, MIXER_METER_WIDTH, h);
            assert_eq!(
                seg.corner_radius,
                CornerRadius::uniform(MIXER_PEAK_HOLD_RADIUS)
            );
        }

        // At 100% / clipping the peak-hold marker must narrow inside the top semicircle cap.
        let top = compute_meter_peak_hold_geometry(1.0, h).expect("clipping peak hold");
        assert!(top.width < MIXER_METER_WIDTH);
    }

    #[test]
    fn fader_fill_has_clean_rounded_ends_and_flat_seam_at_100_pct() {
        let h = 320.0;
        let tick_y = fader_y_from_pct_with_height(100.0, h);
        assert_eq!(compute_fader_fill_geometry(0.0, h, tick_y), None);

        for pct in [1.0, 2.0, 5.0, 25.0, 50.0, 99.0, 100.0, 125.0, 150.0] {
            let seg = compute_fader_fill_geometry(pct, h, tick_y).expect("fader fill visible");
            assert_inside_capsule(seg, MIXER_FADER_TRACK_WIDTH, h);
            assert!(seg.corner_radius.bottom_left > 0.0);
            assert!(seg.corner_radius.bottom_right > 0.0);
        }

        // At 100% and 150% the fill stops cleanly at tick_y with a flat top (no pinch seam).
        for pct in [100.0, 150.0] {
            let seg = compute_fader_fill_geometry(pct, h, tick_y).expect("fill at/above 100%");
            assert!((seg.top - tick_y).abs() < 1e-6);
            assert_eq!(seg.corner_radius.top_left, 0.0);
            assert_eq!(seg.corner_radius.top_right, 0.0);
            assert_eq!(seg.corner_radius.bottom_left, MIXER_FADER_RADIUS);
            assert_eq!(seg.corner_radius.bottom_right, MIXER_FADER_RADIUS);
        }
    }

    #[test]
    fn mixer_hit_area_and_scaling_heights_are_preserved() {
        // Hit area must stay 34 DIPs wide; meter/visor and fader rails must match exactly.
        assert_eq!(MIXER_FADER_HIT_WIDTH, 34.0);
        assert_eq!(MIXER_METER_WIDTH, MIXER_FADER_TRACK_WIDTH);
        assert_eq!(MIXER_METER_WIDTH, MIXER_RAIL_WIDTH);
        assert_eq!(MIXER_METER_RADIUS, MIXER_FADER_RADIUS);
        assert_eq!(MIXER_METER_RADIUS, MIXER_RAIL_RADIUS);
        // Geometry invariants must hold across banner-visible/hidden min/default/max fader heights.
        for h in [180.0, 249.0, 325.0, 480.0, 620.0] {
            let tick_y = fader_y_from_pct_with_height(100.0, h);
            let m_full = compute_meter_fill_geometry(1.0, h).expect("meter 100%");
            let f_full = compute_fader_fill_geometry(100.0, h, tick_y).expect("fader 100%");
            assert_eq!(m_full.width, f_full.width);
            assert_eq!(
                m_full.corner_radius.bottom_left,
                f_full.corner_radius.bottom_left
            );
            assert_eq!(
                m_full.corner_radius.bottom_right,
                f_full.corner_radius.bottom_right
            );
            assert_inside_capsule(
                compute_meter_fill_geometry(0.99, h).expect("meter 99%"),
                MIXER_METER_WIDTH,
                h,
            );
            assert_inside_capsule(
                compute_meter_peak_hold_geometry(1.0, h).expect("peak 100%"),
                MIXER_METER_WIDTH,
                h,
            );
            assert_inside_capsule(f_full, MIXER_FADER_TRACK_WIDTH, h);
        }
    }

    #[test]
    fn fader_pointer_mapping_uses_rendered_height_when_banner_state_changes() {
        let banner_h = 260.0;
        let no_banner_h = banner_h + 76.0;
        let expected_vol = 0.75_f32;
        let y_on_banner_rail =
            fader_y_from_pct_with_height(f64::from(expected_vol) * 100.0, banner_h);

        // Using the captured render-time height preserves the rendered volume without a jump.
        let mapped_with_rendered_h = fader_volume_from_pointer(y_on_banner_rail, banner_h);
        assert!(
            (mapped_with_rendered_h - expected_vol).abs() < 1e-5,
            "expected {expected_vol}, got {mapped_with_rendered_h}"
        );

        // Recomputing with the post-transition height would mis-map the pointer event.
        let mapped_with_live_h = fader_volume_from_pointer(y_on_banner_rail, no_banner_h);
        assert!(
            (mapped_with_live_h - expected_vol).abs() > 0.1,
            "expected banner height mismatch to produce a visible jump, got {mapped_with_live_h}"
        );

        // Both ends remain clamped to [0.0, 1.5] even if y falls outside the rendered rail.
        assert_eq!(fader_volume_from_pointer(-10.0, banner_h), 1.5);
        assert_eq!(fader_volume_from_pointer(banner_h + 10.0, banner_h), 0.0);
        // Guard against degenerate zero/negative rendered heights.
        assert_eq!(fader_volume_from_pointer(0.0, 0.0), 1.5);
    }
}

#[cfg(test)]
mod fader_drag_tests {
    use super::tests::dev;
    use super::*;

    #[test]
    fn fader_drag_only_starts_on_primary_button() {
        assert!(should_start_fader_drag(false, false));
        assert!(!should_start_fader_drag(true, false));
        assert!(!should_start_fader_drag(false, true));
        assert!(!should_start_fader_drag(true, true));
    }

    #[test]
    fn fader_drag_matches_channel_and_pointer_id() {
        let active = Some(FaderDragState {
            channel: ChannelId::Game,
            pointer_id: 42,
        });
        assert!(fader_drag_matches(active, ChannelId::Game, 42));
        assert!(!fader_drag_matches(active, ChannelId::Game, 99));
        assert!(!fader_drag_matches(active, ChannelId::Chat, 42));
        assert!(!fader_drag_matches(None, ChannelId::Game, 42));
    }

    #[test]
    fn fader_y_projection_clamps_to_zero_and_150_percent() {
        let h = 320.0;
        assert!((fader_y_to_pct_with_height(-120.0, h) - 150.0).abs() < 1e-9);
        assert!((fader_y_to_pct_with_height(0.0, h) - 150.0).abs() < 1e-9);
        assert!((fader_y_to_pct_with_height(h / 3.0, h) - 100.0).abs() < 1e-6);
        assert!((fader_y_to_pct_with_height(h * 0.5, h) - 75.0).abs() < 1e-9);
        assert!((fader_y_to_pct_with_height(h, h) - 0.0).abs() < 1e-9);
        assert!((fader_y_to_pct_with_height(h + 250.0, h) - 0.0).abs() < 1e-9);
        // Zero-height guard
        assert!(fader_y_to_pct_with_height(10.0, 0.0).is_finite());
    }

    #[test]
    fn fader_pointer_skips_idle_hover_and_ignores_stale_capture_lost() {
        let mut slot = None;
        let generation = Cell::new(0);

        assert_eq!(
            fader_pointer_moved(&mut slot, &generation, ChannelId::Game, 1, false),
            (false, false)
        );
        assert_eq!(
            fader_pointer_moved(&mut slot, &generation, ChannelId::Game, 1, true),
            (false, false)
        );

        assert!(fader_pointer_pressed(
            &mut slot,
            &generation,
            ChannelId::Game,
            1,
            false,
            false
        ));
        let gen1 = generation.get();
        assert!(fader_pointer_released(
            &mut slot,
            &generation,
            ChannelId::Game,
            1
        ));
        assert_eq!(slot, None);

        assert!(fader_pointer_pressed(
            &mut slot,
            &generation,
            ChannelId::Game,
            1,
            false,
            false
        ));
        let gen2 = generation.get();
        assert_ne!(gen1, gen2);
        assert!(!fader_pointer_interrupted(
            &mut slot,
            &generation,
            ChannelId::Game,
            gen1
        ));
        assert_eq!(
            fader_pointer_moved(&mut slot, &generation, ChannelId::Game, 1, true),
            (true, false)
        );
        assert!(fader_pointer_interrupted(
            &mut slot,
            &generation,
            ChannelId::Game,
            gen2
        ));
        assert_eq!(slot, None);
        assert!(fader_pointer_pressed(
            &mut slot,
            &generation,
            ChannelId::Game,
            1,
            false,
            false
        ));
        assert_eq!(
            fader_pointer_moved(&mut slot, &generation, ChannelId::Game, 1, false),
            (false, true)
        );
        assert_eq!(slot, None);
    }

    #[test]
    fn fader_pointer_pressed_rejects_second_pointer_during_active_drag() {
        let mut slot = None;
        let generation = Cell::new(0);

        assert!(fader_pointer_pressed(
            &mut slot,
            &generation,
            ChannelId::Game,
            1,
            false,
            false
        ));
        let gen1 = generation.get();

        // A second pointer pressing while pointer 1 is dragging must be rejected.
        assert!(!fader_pointer_pressed(
            &mut slot,
            &generation,
            ChannelId::Game,
            2,
            false,
            false
        ));
        assert_eq!(
            slot,
            Some(FaderDragState {
                channel: ChannelId::Game,
                pointer_id: 1,
            })
        );
        assert_eq!(generation.get(), gen1);
    }

    #[test]
    fn apply_channel_volume_to_shared_preserves_concurrent_tray_mute() {
        let mut shared_cfg = WinUiConfig::default();
        shared_cfg.channel_mutes.insert(ChannelId::Chat, true);
        shared_cfg.channel_volumes.insert(ChannelId::Chat, 0.25);

        let mut shared_states = vec![ChannelState::new(ChannelId::Chat)];
        shared_states[0].muted = true;
        shared_states[0].set_volume(0.25);

        apply_channel_volume_to_shared(&mut shared_cfg, &mut shared_states, ChannelId::Game, 1.25);
        assert!((shared_cfg.channel_volumes[&ChannelId::Game] - 1.25).abs() < 1e-6);
        assert_eq!(shared_cfg.channel_mutes.get(&ChannelId::Chat), Some(&true));
        assert!(shared_states[0].muted);
        assert!((shared_states[0].volume() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn cache_snapshot_clears_only_updated_direction_and_detects_empty_disconnect() {
        let mut names = vec!["Old Mic".to_owned()];
        let mut cached = vec![CachedDevice {
            id: "mic-old".to_owned(),
            name: "Microphone (Old Mic)".to_owned(),
        }];

        // Successful empty enumeration clears that direction's cache.
        apply_cached_device_snapshot(&[], &mut names, &mut cached);
        assert_eq!(names, Vec::<String>::new());
        assert_eq!(cached, Vec::<CachedDevice>::new());

        // Disconnecting the last physical playback device is detected as a list change.
        let pb = vec![dev("out-1", "Speakers (A)", true)];
        assert!(device_list_changed(&pb, &[]));
        assert!(!device_list_changed(&[], &[]));
        assert!(!device_list_changed(&pb, &pb));
    }

    #[test]
    fn resolve_cached_device_index_preserves_exclusion_rejection() {
        let cached = vec![CachedDevice {
            id: "id-a".to_owned(),
            name: "Headphones (A)".to_owned(),
        }];
        // Compact display label is "A", which is NOT excluded; full endpoint name IS excluded.
        let names = vec!["A".to_owned()];
        let mut dm = device_manager::DeviceManagerState::default();
        dm.exclude_device("Headphones (A)");

        assert_eq!(
            resolve_cached_device_index(
                &cached,
                &names,
                Some("id-a"),
                false,
                &dm,
                ChannelId::Master
            ),
            None
        );
        // When endpoint records are unavailable, name-only fallback still applies.
        assert_eq!(
            resolve_cached_device_index(&[], &names, Some("id-a"), false, &dm, ChannelId::Master),
            Some(0)
        );
    }

    #[test]
    fn eligible_filter_and_cold_boot_recovery_enforce_exclusions_and_saved_target() {
        let out_a = dev("out-a", "Speakers (A)", true);
        let out_b = dev("out-b", "Headphones (B)", false);
        let virt = dev("virt", "Speakers (RustMix - Game)", false);
        let mut dm = device_manager::DeviceManagerState {
            auto_switch_fallback: false,
            ..Default::default()
        };
        dm.exclude_device("Speakers (A)");

        let eligible = filter_eligible_devices(std::slice::from_ref(&out_a), &dm);
        assert_eq!(eligible, Vec::<AudioDevice>::new());

        // Excluded saved device is never returned by cold-boot recovery.
        assert!(
            resolve_cold_boot_recovery_device(&[out_a.clone(), out_b.clone()], "out-a", &dm)
                .is_none()
        );
        // Virtual device is never returned by cold-boot recovery.
        assert!(resolve_cold_boot_recovery_device(&[virt], "virt", &dm).is_none());
        // Eligible saved device B IS recovered even when fallback A is present.
        dm.restore_device("Speakers (A)");
        assert_eq!(
            resolve_cold_boot_recovery_device(&[out_a.clone(), out_b.clone()], "out-b", &dm)
                .map(|d| d.id),
            Some("out-b".to_owned())
        );
        // When B is absent, recovery returns None (keeps polling, does not stop on fallback A).
        assert!(
            resolve_cold_boot_recovery_device(std::slice::from_ref(&out_a), "out-b", &dm).is_none()
        );

        // With auto-switch enabled, higher-priority A prevents downgrading to lower-priority B.
        dm.auto_switch_fallback = true;
        dm.channel_priority.insert(
            ChannelId::Master,
            vec!["Speakers (A)".to_owned(), "Headphones (B)".to_owned()],
        );
        assert!(
            resolve_cold_boot_recovery_device(&[out_a.clone(), out_b.clone()], "out-b", &dm)
                .is_none()
        );
        // If saved B has higher priority than A, recovery returns B.
        dm.channel_priority.insert(
            ChannelId::Master,
            vec!["Headphones (B)".to_owned(), "Speakers (A)".to_owned()],
        );
        assert_eq!(
            resolve_cold_boot_recovery_device(&[out_a, out_b], "out-b", &dm).map(|d| d.id),
            Some("out-b".to_owned())
        );
    }

    #[test]
    fn hot_plug_empty_then_reappear_preserves_saved_selection_without_auto_switch() {
        let out_a = dev("out-a", "Speakers (A)", true);
        let out_b = dev("out-b", "Headphones (B)", false);
        let mic_a = dev("mic-a", "Microphone (A)", true);
        let mic_b = dev("mic-b", "Microphone (B)", false);

        let dsp = DspHookControls::default();
        let mut dm = device_manager::DeviceManagerState {
            auto_switch_fallback: false,
            ..Default::default()
        };
        let pb_channels = [
            ChannelId::Master,
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
        ];
        let selected_devices = HashMap::from([
            (ChannelId::Master, "out-b".to_owned()),
            (ChannelId::Game, "out-b".to_owned()),
            (ChannelId::Mic, "mic-b".to_owned()),
        ]);
        let initial_saved = selected_devices.clone();
        let mut selected_idx = HashMap::new();
        let mut cached_pb_names = Vec::new();
        let mut cached_pb_devices = Vec::new();

        // 1. Initial live state: saved non-default devices are selected and bound.
        let initial_pb = vec![out_a.clone(), out_b.clone()];
        let initial_cap = vec![mic_a.clone(), mic_b.clone()];
        dm.sync_connected_devices(
            &initial_pb
                .iter()
                .map(|d| d.name.clone())
                .collect::<Vec<_>>(),
            &initial_cap
                .iter()
                .map(|d| d.name.clone())
                .collect::<Vec<_>>(),
        );
        apply_cached_device_snapshot(&initial_pb, &mut cached_pb_names, &mut cached_pb_devices);
        sync_channel_group_and_bridge(
            &initial_pb,
            &pb_channels,
            &selected_devices,
            &mut selected_idx,
            false,
            &dm,
            Some(&dsp),
        );
        sync_channel_group_and_bridge(
            &initial_cap,
            &[ChannelId::Mic],
            &selected_devices,
            &mut selected_idx,
            true,
            &dm,
            Some(&dsp),
        );
        assert_eq!(selected_idx.get(&ChannelId::Master), Some(&1));
        assert_eq!(selected_idx.get(&ChannelId::Game), Some(&1));
        assert_eq!(selected_idx.get(&ChannelId::Mic), Some(&1));
        assert_eq!(
            dsp.target_output
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("out-b")
        );
        assert_eq!(
            dsp.target_mic
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("mic-b")
        );

        // 2. Transient empty enumeration: live indices clear, cache clears in memory,
        //    but saved selected_devices, bridge retry targets, and history entries remain intact.
        assert!(device_list_changed(&initial_pb, &[]));
        dm.sync_connected_devices(&[], &[]);
        apply_cached_device_snapshot(&[], &mut cached_pb_names, &mut cached_pb_devices);
        sync_channel_group_and_bridge(
            &[],
            &pb_channels,
            &selected_devices,
            &mut selected_idx,
            false,
            &dm,
            Some(&dsp),
        );
        sync_channel_group_and_bridge(
            &[],
            &[ChannelId::Mic],
            &selected_devices,
            &mut selected_idx,
            true,
            &dm,
            Some(&dsp),
        );
        assert_eq!(selected_idx.get(&ChannelId::Master), None);
        assert_eq!(selected_idx.get(&ChannelId::Game), None);
        assert_eq!(selected_idx.get(&ChannelId::Mic), None);
        assert_eq!(selected_devices, initial_saved);
        assert_eq!(
            dsp.target_output
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("out-b")
        );
        assert_eq!(
            dsp.target_mic
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("mic-b")
        );
        assert_eq!(cached_pb_names, Vec::<String>::new());
        assert_eq!(cached_pb_devices, Vec::<CachedDevice>::new());
        assert!(
            dm.playback_history
                .iter()
                .any(|h| h.name == out_b.name && !h.connected)
        );

        // 3. Only fallback Speakers (A) appears temporarily: UI & bridge use A,
        //    but saved selected_devices must NOT be overwritten with A.
        let fallback_pb = std::slice::from_ref(&out_a);
        assert!(device_list_changed(&[], fallback_pb));
        dm.sync_connected_devices(std::slice::from_ref(&out_a.name), &[]);
        apply_cached_device_snapshot(fallback_pb, &mut cached_pb_names, &mut cached_pb_devices);
        sync_channel_group_and_bridge(
            fallback_pb,
            &pb_channels,
            &selected_devices,
            &mut selected_idx,
            false,
            &dm,
            Some(&dsp),
        );
        assert_eq!(selected_idx.get(&ChannelId::Master), Some(&0));
        assert_eq!(selected_idx.get(&ChannelId::Game), Some(&0));
        assert_eq!(selected_devices, initial_saved);
        assert_eq!(
            dsp.target_output
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("out-a")
        );

        // 4. Saved devices reappear alongside default A: both selection and bridge rebind to B,
        //    saved selected_devices stays unchanged, and cache repopulates cleanly.
        assert!(device_list_changed(fallback_pb, &initial_pb));
        dm.sync_connected_devices(
            &initial_pb
                .iter()
                .map(|d| d.name.clone())
                .collect::<Vec<_>>(),
            &initial_cap
                .iter()
                .map(|d| d.name.clone())
                .collect::<Vec<_>>(),
        );
        apply_cached_device_snapshot(&initial_pb, &mut cached_pb_names, &mut cached_pb_devices);
        sync_channel_group_and_bridge(
            &initial_pb,
            &pb_channels,
            &selected_devices,
            &mut selected_idx,
            false,
            &dm,
            Some(&dsp),
        );
        sync_channel_group_and_bridge(
            &initial_cap,
            &[ChannelId::Mic],
            &selected_devices,
            &mut selected_idx,
            true,
            &dm,
            Some(&dsp),
        );
        assert_eq!(selected_idx.get(&ChannelId::Master), Some(&1));
        assert_eq!(selected_idx.get(&ChannelId::Game), Some(&1));
        assert_eq!(selected_idx.get(&ChannelId::Mic), Some(&1));
        assert_eq!(selected_devices, initial_saved);
        assert_eq!(
            dsp.target_output
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("out-b")
        );
        assert_eq!(
            dsp.target_mic
                .lock()
                .unwrap()
                .as_ref()
                .map(|(id, _)| id.as_str()),
            Some("mic-b")
        );
        assert_eq!(cached_pb_names, vec!["A".to_owned(), "B".to_owned()]);
        assert_eq!(cached_pb_devices.len(), 2);
        assert!(
            dm.playback_history
                .iter()
                .any(|h| h.name == out_b.name && h.connected)
        );
    }
}

#[cfg(test)]
mod device_notification_tests {
    use super::*;

    #[test]
    fn installed_changelog_matches_selected_language() {
        let es = installed_changelog_notes(AppLanguage::Spanish);
        assert!(es.contains("Novedades"));
        assert!(es.contains("Mezclador"));
        let en = installed_changelog_notes(AppLanguage::English);
        assert!(en.contains("What's new"));
        assert!(en.contains("Mixer"));
    }

    #[test]
    fn localizes_update_channel_and_startup_stages() {
        assert_eq!(
            localize_update_channel(updater::UpdateChannel::Stable, AppLanguage::Spanish),
            "Estable"
        );
        assert_eq!(
            localize_update_channel(updater::UpdateChannel::Beta, AppLanguage::Spanish),
            "Beta"
        );
        assert_eq!(
            localize_update_channel(updater::UpdateChannel::Development, AppLanguage::Spanish),
            "Desarrollo"
        );
        assert_eq!(
            localize_update_channel(updater::UpdateChannel::Stable, AppLanguage::English),
            "Stable"
        );
        assert_eq!(
            localize_startup_stage("Virtual devices ready", AppLanguage::Spanish),
            "Dispositivos virtuales listos"
        );
        assert_eq!(
            localize_startup_stage(
                "Attaching virtual audio devices (5 parallel)...",
                AppLanguage::Spanish
            ),
            "Conectando dispositivos de audio virtuales (5 en paralelo)..."
        );
        assert_eq!(
            localize_startup_stage(
                "Virtual devices: 5/5 attached (66 ms)",
                AppLanguage::Spanish
            ),
            "Dispositivos virtuales: 5/5 conectados (66 ms)"
        );
        assert_eq!(
            localize_startup_stage(
                "Virtual host ready (42 ms); attaching 5/5 devices...",
                AppLanguage::Spanish
            ),
            "Host virtual listo (42 ms); conectando 5/5 dispositivos..."
        );
        assert_eq!(
            localize_startup_stage("Virtual devices ready", AppLanguage::English),
            "Virtual devices ready"
        );
    }

    #[test]
    fn formats_device_switch_and_fallback_notifications() {
        let (t, b) = format_device_switch_notification(
            AppLanguage::English,
            false,
            Some("Realtek HD Audio 2nd output (Realtek(R) Audio)"),
            "Headphones (Krom Kapsule Microphone)",
            true,
        );
        assert!(t.contains("fallback"));
        assert!(b.contains("Krom Kapsule Microphone"));
        assert!(b.contains("Realtek HD Audio 2nd output"));

        let (t_es, b_es) = format_device_switch_notification(
            AppLanguage::Spanish,
            true,
            Some("Microphone (USB)"),
            "Microphone (Headset)",
            false,
        );
        assert!(t_es.contains("Micrófono"));
        assert!(b_es.contains("Headset"));
        assert!(b_es.contains("USB"));
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod theme_file_dialog {
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::ptr;

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut c_void,
        h_instance: *mut c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: *const c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
        fn GetSaveFileNameW(ofn: *mut OpenFileNameW) -> i32;
    }

    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn css_filter() -> Vec<u16> {
        "RustMix CSS Theme (*.css)\0*.css\0All Files (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect()
    }

    pub fn open_css() -> Option<PathBuf> {
        let mut buf = vec![0u16; 1024];
        let filter = css_filter();
        let title = wide_z("Import RustMix Theme (.css)");
        let def_ext = wide_z("css");
        let mut ofn = OpenFileNameW {
            l_struct_size: u32::try_from(std::mem::size_of::<OpenFileNameW>()).unwrap_or(0),
            hwnd_owner: ptr::null_mut(),
            h_instance: ptr::null_mut(),
            lpstr_filter: filter.as_ptr(),
            lpstr_custom_filter: ptr::null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: buf.as_mut_ptr(),
            n_max_file: u32::try_from(buf.len()).unwrap_or(1024),
            lpstr_file_title: ptr::null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: ptr::null(),
            lpstr_title: title.as_ptr(),
            flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: def_ext.as_ptr(),
            l_cust_data: 0,
            lpfn_hook: ptr::null(),
            lp_template_name: ptr::null(),
            pv_reserved: ptr::null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };
        if unsafe { GetOpenFileNameW(&mut ofn) } != 0 {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
        } else {
            None
        }
    }

    pub fn save_css(default_name: &str) -> Option<PathBuf> {
        let mut buf = vec![0u16; 1024];
        let initial = format!("{}.css", default_name.trim().trim_end_matches(".css"));
        for (dst, u) in buf.iter_mut().take(1023).zip(initial.encode_utf16()) {
            *dst = u;
        }
        let filter = css_filter();
        let title = wide_z("Export RustMix Theme (.css)");
        let def_ext = wide_z("css");
        let mut ofn = OpenFileNameW {
            l_struct_size: u32::try_from(std::mem::size_of::<OpenFileNameW>()).unwrap_or(0),
            hwnd_owner: ptr::null_mut(),
            h_instance: ptr::null_mut(),
            lpstr_filter: filter.as_ptr(),
            lpstr_custom_filter: ptr::null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: buf.as_mut_ptr(),
            n_max_file: u32::try_from(buf.len()).unwrap_or(1024),
            lpstr_file_title: ptr::null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: ptr::null(),
            lpstr_title: title.as_ptr(),
            flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: def_ext.as_ptr(),
            l_cust_data: 0,
            lpfn_hook: ptr::null(),
            lp_template_name: ptr::null(),
            pv_reserved: ptr::null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };
        if unsafe { GetSaveFileNameW(&mut ofn) } != 0 {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
        } else {
            None
        }
    }
}
