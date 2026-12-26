#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;

use rustmix_audio::{
    AudioBackend, AudioDevice, AudioSession, DefaultEndpointStatus, WasapiThread,
    clean_display_name, is_system_session,
};
use rustmix_core::{Channel, ChannelId, ChannelKind, ChannelState, ChatMix};
use serde::{Deserialize, Serialize};
use windows_reactor::{
    App, Border, Button, Canvas, Color, ComboBox, Component, ComponentContext, Ellipse, Expander,
    FontWeight, Grid, GridLength, HorizontalAlignment, InfoBar, InfoBarSeverity, NavigationView,
    NavigationViewBackButtonVisible, NavigationViewItem, NavigationViewPaneDisplayMode,
    Orientation, Rectangle, ScrollViewer, Slider, StackPanel, Symbol, SystemBackdrop, TextBlock,
    ToggleSwitch, VerticalAlignment, View, ViewContext, WindowTheme, WindowVisuals,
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

#[derive(Clone, Debug)]
enum Msg {
    Navigate(Option<Rc<str>>),
    RefreshAudio,
    AutoSetDefaults,
    ChannelVolume { id: ChannelId, value: f64 },
    ToggleMute(ChannelId),
    SetChatMix(f64),
    ToggleDarkMode(bool),
    SetAccent([u8; 3]),
    SelectDevice { id: ChannelId, index: usize },
    ToggleEq(ChannelId, bool),
    SetEqBand { id: ChannelId, band: usize, db: f64 },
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
    status: String,
    channels: Vec<Channel>,
    states: Vec<ChannelState>,
    devices: Vec<AudioDevice>,
    selected_device_idx: HashMap<ChannelId, usize>,
    sessions: Vec<AudioSession>,
    assignments: HashMap<String, ChannelId>,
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

        if let Ok(devices) = audio.list_devices() {
            let preferred_idx = select_preferred_physical_index(&devices);
            for ch in &self.channels {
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

        if let Ok(status) = audio.check_rustmix_defaults() {
            self.defaults = status;
            if self.defaults.all_configured() {
                self.banner_note = None;
            }
        }

        if let Ok(sessions) = audio.list_sessions() {
            let mut active = Vec::new();
            for s in sessions {
                if s.pid == std::process::id()
                    || is_system_session(s.pid, &s.app_path, &s.display_name)
                {
                    continue;
                }
                let app_key = clean_display_name(&s.display_name).to_ascii_lowercase();
                self.assignments.entry(s.id.clone()).or_insert_with(|| {
                    self.config
                        .assignments
                        .get(&app_key)
                        .copied()
                        .unwrap_or_else(|| classify_session(&s))
                });
                active.push(s);
            }
            let count = active.len();
            self.sessions = active;
            self.status = format!(
                "WASAPI live · {count} active session{}",
                if count == 1 { "" } else { "s" }
            );
        }
    }

    fn apply_channel_audio(&mut self, id: ChannelId) {
        let Some(audio) = self.audio.as_ref() else {
            return;
        };
        let Some(state) = self.states.iter().find(|s| s.id == id) else {
            return;
        };
        let (game_gain, chat_gain) = self.chat_mix.gains();
        let mix_gain = match id {
            ChannelId::Game => game_gain,
            ChannelId::Chat => chat_gain,
            _ => 1.0,
        };
        let vol = (state.volume() * mix_gain).clamp(0.0, 1.0);
        let muted = state.muted || mix_gain <= f32::EPSILON;

        for s in &mut self.sessions {
            if self.assignments.get(&s.id).copied() != Some(id) {
                continue;
            }
            if audio.set_session_volume(&s.id, vol).is_ok() {
                s.volume = vol;
            }
            if audio.set_session_mute(&s.id, muted).is_ok() {
                s.muted = muted;
            }
        }
    }

    fn nav_item(&self, tag: &str, label: &str, icon: Symbol, target: Page) -> NavigationViewItem {
        NavigationViewItem::new()
            .tag(tag)
            .content(label)
            .icon(icon)
            .is_selected(self.page == target)
    }

    fn build_infobar(&self, ctx: &ViewContext<Self>) -> View {
        let show = !self.defaults.all_configured();
        let mut msg =
            "Set RustMix devices as your default audio devices in Windows sound settings."
                .to_string();
        if let Some(note) = &self.banner_note {
            msg.push(' ');
            msg.push_str(note);
        }
        StackPanel::new()
            .spacing(8.0)
            .children((
                InfoBar::new()
                    .severity(InfoBarSeverity::Warning)
                    .title("Default audio devices")
                    .message(msg)
                    .is_open(show)
                    .is_closable(false),
                Button::new()
                    .content("Auto set defaults")
                    .on_click(ctx.message(Msg::AutoSetDefaults)),
            ))
            .into()
    }

    #[allow(clippy::too_many_lines)]
    fn build_mixer_page(&self, ctx: &ViewContext<Self>) -> View {
        let device_names: Vec<String> = self
            .devices
            .iter()
            .map(|d| compact_device_name(&d.name).to_string())
            .collect();

        let columns: Vec<View> =
            self.channels
                .iter()
                .enumerate()
                .map(|(idx, ch)| {
                    let state = &self.states[idx];
                    let ch_id = ch.id;
                    let selected = self.selected_device_idx.get(&ch_id).copied();
                    let apps: Vec<View> = self
                        .sessions
                        .iter()
                        .filter(|s| self.assignments.get(&s.id) == Some(&ch_id))
                        .map(|s| {
                            let name = clean_display_name(&s.display_name);
                            let display = if name.is_empty() {
                                format!("PID {}", s.pid)
                            } else {
                                name
                            };
                            TextBlock::new().text(display).font_size(12.0).into()
                        })
                        .collect();

                    let apps_panel: View = if apps.is_empty() {
                        let empty = match ch.kind {
                            ChannelKind::Playback => "No active apps",
                            ChannelKind::Master => "All playback channels",
                            ChannelKind::Capture => "No capture input",
                        };
                        TextBlock::new().text(empty).font_size(12.0).into()
                    } else {
                        StackPanel::new().spacing(4.0).children(apps).into()
                    };

                    #[allow(clippy::cast_possible_truncation)]
                    let pct = (state.volume() * 100.0).round() as i32;

                    Border::new()
                        .padding(12.0)
                        .grid_column(i32::try_from(idx).unwrap_or(0))
                        .content(
                            StackPanel::new().spacing(10.0).children((
                                TextBlock::new().text(&ch.label).font_size(16.0),
                                ComboBox::new()
                                    .header("Device")
                                    .placeholder_text("Physical output")
                                    .items_source(device_names.clone())
                                    .selected_index(selected)
                                    .on_selection_changed(ctx.callback(move |i: Option<usize>| {
                                        i.map_or(Msg::RefreshAudio, |index| Msg::SelectDevice {
                                            id: ch_id,
                                            index,
                                        })
                                    })),
                                Slider::new()
                                    .orientation(Orientation::Vertical)
                                    .minimum(0.0)
                                    .maximum(100.0)
                                    .height(220.0)
                                    .value(f64::from(state.volume()) * 100.0)
                                    .on_value_changed(ctx.callback(move |value| {
                                        Msg::ChannelVolume { id: ch_id, value }
                                    })),
                                TextBlock::new().text(format!("{pct}%")).font_size(16.0),
                                Button::new()
                                    .content(if state.muted { "Muted" } else { "Mute" })
                                    .on_click(ctx.message(Msg::ToggleMute(ch_id))),
                                TextBlock::new().text("Assigned apps").font_size(12.0),
                                apps_panel,
                            )),
                        )
                        .into()
                })
                .collect();

        let (game_gain, chat_gain) = self.chat_mix.gains();
        #[allow(clippy::cast_possible_truncation)]
        let game_pct = (game_gain * 100.0).round() as i32;
        #[allow(clippy::cast_possible_truncation)]
        let chat_pct = (chat_gain * 100.0).round() as i32;

        Border::new()
            .padding(24.0)
            .content(
                StackPanel::new().spacing(16.0).children((
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(12.0)
                        .children((
                            TextBlock::new().text("Mixer").font_size(28.0),
                            TextBlock::new().text(&self.status).font_size(12.0),
                            Button::new()
                                .content("Refresh")
                                .on_click(ctx.message(Msg::RefreshAudio)),
                        )),
                    self.build_infobar(ctx),
                    Grid::new()
                        .columns([GridLength::Star(1.0); 5])
                        .children(columns),
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(12.0)
                        .children((
                            TextBlock::new().text("ChatMix").font_size(14.0),
                            TextBlock::new().text("Game").font_size(12.0),
                            Slider::new()
                                .minimum(-1.0)
                                .maximum(1.0)
                                .step_frequency(0.01)
                                .width(420.0)
                                .value(f64::from(self.chat_mix.balance()))
                                .on_value_changed(ctx.callback(Msg::SetChatMix)),
                            TextBlock::new().text("Chat").font_size(12.0),
                            TextBlock::new()
                                .text(format!("Game {game_pct}% · Chat {chat_pct}%"))
                                .font_size(12.0),
                        )),
                )),
            )
            .into()
    }

    #[allow(clippy::too_many_lines)]
    fn build_playback_page(&self, id: ChannelId, ctx: &ViewContext<Self>) -> View {
        let title = match id {
            ChannelId::Game => "Game",
            ChannelId::Chat => "Chat",
            ChannelId::Media => "Media",
            ChannelId::Aux => "Aux",
            ChannelId::Master => "Master",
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
                    .spacing(4.0)
                    .grid_column(i32::try_from(band).unwrap_or(0))
                    .children((
                        TextBlock::new()
                            .text(format!("{db:+.1} dB"))
                            .font_size(11.0),
                        Slider::new()
                            .orientation(Orientation::Vertical)
                            .minimum(-12.0)
                            .maximum(12.0)
                            .step_frequency(0.5)
                            .height(140.0)
                            .value(db)
                            .on_value_changed(ctx.callback(move |v| Msg::SetEqBand {
                                id,
                                band,
                                db: v,
                            })),
                        TextBlock::new().text(*label).font_size(11.0),
                    ))
                    .into()
            })
            .collect();

        ScrollViewer::new()
            .content(
                Border::new().padding(24.0).content(
                    StackPanel::new().spacing(12.0).children((
                        TextBlock::new().text(title).font_size(28.0),
                        Expander::new()
                            .is_expanded(true)
                            .header("Parametric EQ")
                            .content(
                                StackPanel::new().spacing(10.0).children((
                                    StackPanel::new()
                                        .orientation(Orientation::Horizontal)
                                        .spacing(12.0)
                                        .children((
                                            ToggleSwitch::new()
                                                .header("Enable EQ")
                                                .is_on(page.eq_enabled)
                                                .on_toggled(
                                                    ctx.callback(move |v| Msg::ToggleEq(id, v)),
                                                ),
                                            Button::new()
                                                .content("Reset EQ")
                                                .on_click(ctx.message(Msg::ResetEq(id))),
                                        )),
                                    draw_eq_bars(&page.eq_gains_db, page.eq_enabled, accent),
                                    Grid::new()
                                        .columns([GridLength::Star(1.0); 5])
                                        .children(eq_sliders),
                                )),
                            ),
                        Expander::new()
                            .is_expanded(true)
                            .header("Spatial audio")
                            .content(
                                StackPanel::new().spacing(10.0).children((StackPanel::new()
                                    .orientation(Orientation::Horizontal)
                                    .spacing(16.0)
                                    .children((
                                        draw_spatial_ring(
                                            page.spatial_enabled,
                                            page.spatial_distance,
                                            accent,
                                        ),
                                        StackPanel::new().spacing(8.0).children((
                                            ToggleSwitch::new()
                                                .header("Enable spatial audio")
                                                .is_on(page.spatial_enabled)
                                                .on_toggled(
                                                    ctx.callback(move |v| {
                                                        Msg::ToggleSpatial(id, v)
                                                    }),
                                                ),
                                            ToggleSwitch::new()
                                                .header("Headphone mode")
                                                .is_on(page.spatial_headphones)
                                                .on_toggled(ctx.callback(move |v| {
                                                    Msg::SetSpatialHeadphones(id, v)
                                                })),
                                            Slider::new()
                                                .header("Performance ↔ Immersion")
                                                .minimum(0.0)
                                                .maximum(1.0)
                                                .width(260.0)
                                                .value(page.spatial_immersion)
                                                .on_value_changed(ctx.callback(move |v| {
                                                    Msg::SetSpatialImmersion(id, v)
                                                })),
                                            Slider::new()
                                                .header(format!(
                                                    "Distance: {:.0}",
                                                    page.spatial_distance
                                                ))
                                                .minimum(0.0)
                                                .maximum(100.0)
                                                .width(260.0)
                                                .value(page.spatial_distance)
                                                .on_value_changed(ctx.callback(move |v| {
                                                    Msg::SetSpatialDistance(id, v)
                                                })),
                                        )),
                                    )),)),
                            ),
                        Expander::new()
                            .is_expanded(true)
                            .header("Volume boost")
                            .content(
                                Slider::new()
                                    .header(format!("Gain: {:.1} dB", page.boost_db))
                                    .minimum(0.0)
                                    .maximum(12.0)
                                    .value(page.boost_db)
                                    .on_value_changed(
                                        ctx.callback(move |v| Msg::SetBoostDb(id, v)),
                                    ),
                            ),
                        Expander::new()
                            .is_expanded(true)
                            .header("Smart volume")
                            .content(
                                StackPanel::new().spacing(8.0).children((
                                    ToggleSwitch::new()
                                        .header("Smooth sudden peaks")
                                        .is_on(page.smart_vol_enabled)
                                        .on_toggled(
                                            ctx.callback(move |v| Msg::ToggleSmartVol(id, v)),
                                        ),
                                    Slider::new()
                                        .header(format!("Level: {:.2}", page.smart_vol_level))
                                        .minimum(0.0)
                                        .maximum(1.0)
                                        .value(page.smart_vol_level)
                                        .on_value_changed(
                                            ctx.callback(move |v| Msg::SetSmartVolLevel(id, v)),
                                        ),
                                )),
                            ),
                    )),
                ),
            )
            .into()
    }

    fn build_mic_page(&self, ctx: &ViewContext<Self>) -> View {
        let mic = &self.config.mic_page;
        ScrollViewer::new()
            .content(
                Border::new().padding(24.0).content(
                    StackPanel::new().spacing(12.0).children((
                        TextBlock::new().text("Mic").font_size(28.0),
                        Expander::new()
                            .is_expanded(true)
                            .header("Voice noise cancellation")
                            .content(
                                StackPanel::new().spacing(8.0).children((
                                    ToggleSwitch::new()
                                        .header("Enable voice noise cancellation")
                                        .is_on(mic.ai_nc_enabled)
                                        .on_toggled(ctx.callback(Msg::ToggleAiNc)),
                                    Slider::new()
                                        .header("Strength (Min to Max)")
                                        .minimum(0.0)
                                        .maximum(1.0)
                                        .value(mic.ai_nc_strength)
                                        .on_value_changed(ctx.callback(Msg::SetAiNcStrength)),
                                )),
                            ),
                        Expander::new()
                            .is_expanded(true)
                            .header("Noise gate")
                            .content(
                                StackPanel::new().spacing(8.0).children((
                                    ToggleSwitch::new()
                                        .header("Enable noise gate")
                                        .is_on(mic.gate_enabled)
                                        .on_toggled(ctx.callback(Msg::ToggleGate)),
                                    Slider::new()
                                        .header(format!(
                                            "Threshold: {:.0} dB",
                                            mic.gate_threshold_db
                                        ))
                                        .minimum(-80.0)
                                        .maximum(-10.0)
                                        .value(mic.gate_threshold_db)
                                        .on_value_changed(ctx.callback(Msg::SetGateThreshold)),
                                )),
                            ),
                        Expander::new()
                            .is_expanded(true)
                            .header("Compressor")
                            .content(
                                StackPanel::new().spacing(8.0).children((
                                    ToggleSwitch::new()
                                        .header("Enable compressor")
                                        .is_on(mic.compressor_enabled)
                                        .on_toggled(ctx.callback(Msg::ToggleCompressor)),
                                    Slider::new()
                                        .header("Level")
                                        .minimum(0.0)
                                        .maximum(1.0)
                                        .value(mic.compressor_level)
                                        .on_value_changed(ctx.callback(Msg::SetCompressorLevel)),
                                )),
                            ),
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

        Border::new()
            .padding(24.0)
            .content(
                StackPanel::new().spacing(16.0).children((
                    TextBlock::new().text("Settings").font_size(28.0),
                    Expander::new()
                        .is_expanded(true)
                        .header("Appearance")
                        .content(
                            ToggleSwitch::new()
                                .header("Dark theme")
                                .is_on(self.config.dark_mode)
                                .on_toggled(ctx.callback(Msg::ToggleDarkMode)),
                        ),
                    Expander::new()
                        .is_expanded(true)
                        .header("Accent color")
                        .content(
                            StackPanel::new().spacing(12.0).children((
                                draw_logo_mark(self.accent_color(), 44.0),
                                StackPanel::new()
                                    .orientation(Orientation::Horizontal)
                                    .spacing(8.0)
                                    .children(preset_buttons),
                            )),
                        ),
                )),
            )
            .into()
    }
}

impl Component for RustMixWinUi {
    type Input = ();
    type Message = Msg;

    fn create(_input: &(), _context: &ComponentContext<Self>) -> Self {
        log_line("RustMix WinUI 3 starting");
        let channels = Channel::defaults();
        let states = channels.iter().map(|c| ChannelState::new(c.id)).collect();
        let (audio, status_text) = match WasapiThread::spawn() {
            Ok(thread) => (Some(thread), "WASAPI live".to_string()),
            Err(err) => (None, format!("Audio unavailable: {err}")),
        };
        let config = WinUiConfig::load();

        let mut app = Self {
            audio,
            status: status_text,
            channels,
            states,
            devices: Vec::new(),
            selected_device_idx: HashMap::new(),
            sessions: Vec::new(),
            assignments: HashMap::new(),
            chat_mix: ChatMix::default(),
            defaults: DefaultEndpointStatus::default(),
            banner_note: None,
            page: Page::Mixer,
            config,
        };
        app.refresh_audio();
        app
    }

    #[allow(clippy::too_many_lines)]
    fn update(&mut self, msg: Msg, _context: &ComponentContext<Self>) {
        let mut save_config = false;
        match msg {
            Msg::Navigate(tag) => {
                if let Some(tag) = tag {
                    self.page = match tag.as_ref() {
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
                if let Some(dev) = self.devices.get(index) {
                    self.config.selected_devices.insert(id, dev.id.clone());
                    save_config = true;
                }
            }
            Msg::ToggleEq(id, on) => {
                self.config.playback_pages.entry(id).or_default().eq_enabled = on;
                save_config = true;
            }
            Msg::SetEqBand { id, band, db } => {
                if band < 5 {
                    self.config
                        .playback_pages
                        .entry(id)
                        .or_default()
                        .eq_gains_db[band] = db.clamp(-12.0, 12.0);
                    save_config = true;
                }
            }
            Msg::ResetEq(id) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .eq_gains_db = [0.0; 5];
                save_config = true;
            }
            Msg::ToggleSpatial(id, on) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .spatial_enabled = on;
                save_config = true;
            }
            Msg::SetSpatialHeadphones(id, on) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .spatial_headphones = on;
                save_config = true;
            }
            Msg::SetSpatialImmersion(id, val) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .spatial_immersion = val;
                save_config = true;
            }
            Msg::SetSpatialDistance(id, val) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .spatial_distance = val;
                save_config = true;
            }
            Msg::SetBoostDb(id, val) => {
                self.config.playback_pages.entry(id).or_default().boost_db = val;
                save_config = true;
            }
            Msg::ToggleSmartVol(id, on) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .smart_vol_enabled = on;
                save_config = true;
            }
            Msg::SetSmartVolLevel(id, val) => {
                self.config
                    .playback_pages
                    .entry(id)
                    .or_default()
                    .smart_vol_level = val;
                save_config = true;
            }
            Msg::ToggleAiNc(on) => {
                self.config.mic_page.ai_nc_enabled = on;
                save_config = true;
            }
            Msg::SetAiNcStrength(val) => {
                self.config.mic_page.ai_nc_strength = val;
                save_config = true;
            }
            Msg::ToggleGate(on) => {
                self.config.mic_page.gate_enabled = on;
                save_config = true;
            }
            Msg::SetGateThreshold(val) => {
                self.config.mic_page.gate_threshold_db = val;
                save_config = true;
            }
            Msg::ToggleCompressor(on) => {
                self.config.mic_page.compressor_enabled = on;
                save_config = true;
            }
            Msg::SetCompressorLevel(val) => {
                self.config.mic_page.compressor_level = val;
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
            .on_selected_tag_changed(ctx.callback(Msg::Navigate))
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

        let titlebar = Border::new()
            .height(38.0)
            .padding(12.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(8.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        draw_logo_mark(self.accent_color(), 18.0),
                        TextBlock::new()
                            .text("RustMix")
                            .font_size(13.5)
                            .font_weight(FontWeight::BOLD)
                            .vertical_alignment(VerticalAlignment::Center),
                    )),
            );

        let shell = Grid::new()
            .rows([GridLength::Auto, GridLength::Star(1.0)])
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .children((titlebar.grid_row(0), nav.grid_row(1)));

        ctx.window_visuals(WindowVisuals::new().backdrop(SystemBackdrop::Mica).theme(
            if self.config.dark_mode {
                WindowTheme::Dark
            } else {
                WindowTheme::Light
            },
        ));
        ctx.window_frame("RustMix", shell)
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

/// Visual 5-band EQ response bars on a `WinUI` 3 `Canvas`.
fn draw_eq_bars(gains: &[f64; 5], enabled: bool, accent: Color) -> View {
    let w = 420.0_f64;
    let h = 64.0_f64;
    let mid_y = h * 0.5;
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
        Rectangle::new()
            .width(w)
            .height(1.0)
            .fill(Color {
                a: 80,
                r: 140,
                g: 140,
                b: 150,
            })
            .canvas_left(0.0)
            .canvas_top(mid_y)
            .into(),
    ];

    for (i, &db) in gains.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let cx = (i as f64 + 0.5) * (w / 5.0);
        let norm = (db / 12.0).clamp(-1.0, 1.0);
        let bar_h = (norm.abs() * (h * 0.44)).max(3.0);
        let top = if norm >= 0.0 { mid_y - bar_h } else { mid_y };
        children.push(
            Rectangle::new()
                .width(18.0)
                .height(bar_h)
                .radius_x(3.0)
                .radius_y(3.0)
                .fill(color)
                .canvas_left(cx - 9.0)
                .canvas_top(top)
                .into(),
        );
    }

    Canvas::new().width(w).height(h).children(children).into()
}

/// Radial 7-node Spatial Audio speaker ring drawn with `WinUI` 3 `Ellipse` shapes.
fn draw_spatial_ring(enabled: bool, distance: f64, accent: Color) -> View {
    let size = 120.0_f64;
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
