#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;

use rustmix_audio::{
    AudioBackend, AudioDevice, AudioSession, DefaultEndpointStatus, WasapiThread,
    clean_display_name, is_system_session,
};
use rustmix_core::{Channel, ChannelId, ChannelKind, ChannelState, ChatMix};
use windows_reactor::{
    App, Border, Button, ComboBox, Component, ComponentContext, Expander, Grid, GridLength,
    InfoBar, InfoBarSeverity, NavigationView, NavigationViewBackButtonVisible, NavigationViewItem,
    NavigationViewPaneDisplayMode, Orientation, ScrollViewer, Slider, StackPanel, Symbol,
    SystemBackdrop, TextBlock, ToggleSwitch, View, ViewContext, WindowTheme, WindowVisuals,
};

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

#[derive(Clone, Debug)]
enum Msg {
    Navigate(Option<Rc<str>>),
    RefreshAudio,
    AutoSetDefaults,
    ChannelVolume { id: ChannelId, value: f64 },
    ToggleMute(ChannelId),
    SetChatMix(f64),
    ToggleDarkMode(bool),
    SelectDevice { id: ChannelId, index: usize },
    ToggleEq(ChannelId, bool),
    ToggleSpatial(ChannelId, bool),
    SetBoostDb(ChannelId, f64),
    ToggleSmartVol(ChannelId, bool),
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

#[derive(Clone, Debug)]
struct ChannelPageState {
    eq_enabled: bool,
    spatial_enabled: bool,
    boost_db: f64,
    smart_vol_enabled: bool,
}

impl Default for ChannelPageState {
    fn default() -> Self {
        Self {
            eq_enabled: true,
            spatial_enabled: false,
            boost_db: 0.0,
            smart_vol_enabled: false,
        }
    }
}

#[derive(Clone, Debug)]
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
    dark_mode: bool,
    playback_pages: HashMap<ChannelId, ChannelPageState>,
    mic_page: MicPageState,
}

impl RustMixWinUi {
    fn refresh_audio(&mut self) {
        let Some(audio) = self.audio.as_ref() else {
            return;
        };

        if let Ok(devices) = audio.list_devices() {
            let preferred_idx = select_preferred_physical_index(&devices);
            if let Some(idx) = preferred_idx {
                for ch in &self.channels {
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
                self.assignments
                    .entry(s.id.clone())
                    .or_insert_with(|| classify_session(&s));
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
                        .spacing(16.0)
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

    fn build_playback_page(&self, id: ChannelId, ctx: &ViewContext<Self>) -> View {
        let title = match id {
            ChannelId::Game => "Game",
            ChannelId::Chat => "Chat",
            ChannelId::Media => "Media",
            ChannelId::Aux => "Aux",
            ChannelId::Mic => "Mic",
        };
        let page = self.playback_pages.get(&id).cloned().unwrap_or_default();

        ScrollViewer::new()
            .content(
                Border::new().padding(24.0).content(
                    StackPanel::new().spacing(12.0).children((
                        TextBlock::new().text(title).font_size(28.0),
                        Expander::new()
                            .is_expanded(true)
                            .header("Parametric EQ")
                            .content(
                                ToggleSwitch::new()
                                    .header("Enable EQ")
                                    .is_on(page.eq_enabled)
                                    .on_toggled(ctx.callback(move |v| Msg::ToggleEq(id, v))),
                            ),
                        Expander::new()
                            .is_expanded(true)
                            .header("Spatial audio")
                            .content(
                                ToggleSwitch::new()
                                    .header("Enable spatial audio")
                                    .is_on(page.spatial_enabled)
                                    .on_toggled(ctx.callback(move |v| Msg::ToggleSpatial(id, v))),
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
                                ToggleSwitch::new()
                                    .header("Smooth sudden peaks")
                                    .is_on(page.smart_vol_enabled)
                                    .on_toggled(ctx.callback(move |v| Msg::ToggleSmartVol(id, v))),
                            ),
                    )),
                ),
            )
            .into()
    }

    fn build_mic_page(&self, ctx: &ViewContext<Self>) -> View {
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
                                        .is_on(self.mic_page.ai_nc_enabled)
                                        .on_toggled(ctx.callback(Msg::ToggleAiNc)),
                                    Slider::new()
                                        .header("Strength (Min to Max)")
                                        .minimum(0.0)
                                        .maximum(1.0)
                                        .value(self.mic_page.ai_nc_strength)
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
                                        .is_on(self.mic_page.gate_enabled)
                                        .on_toggled(ctx.callback(Msg::ToggleGate)),
                                    Slider::new()
                                        .header(format!(
                                            "Threshold: {:.0} dB",
                                            self.mic_page.gate_threshold_db
                                        ))
                                        .minimum(-80.0)
                                        .maximum(-10.0)
                                        .value(self.mic_page.gate_threshold_db)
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
                                        .is_on(self.mic_page.compressor_enabled)
                                        .on_toggled(ctx.callback(Msg::ToggleCompressor)),
                                    Slider::new()
                                        .header("Level")
                                        .minimum(0.0)
                                        .maximum(1.0)
                                        .value(self.mic_page.compressor_level)
                                        .on_value_changed(ctx.callback(Msg::SetCompressorLevel)),
                                )),
                            ),
                    )),
                ),
            )
            .into()
    }

    fn build_settings_page(&self, ctx: &ViewContext<Self>) -> View {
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
                                .is_on(self.dark_mode)
                                .on_toggled(ctx.callback(Msg::ToggleDarkMode)),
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
        let mut playback_pages = HashMap::new();
        for id in [
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
        ] {
            playback_pages.insert(id, ChannelPageState::default());
        }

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
            dark_mode: true,
            playback_pages,
            mic_page: MicPageState::default(),
        };
        app.refresh_audio();
        app
    }

    fn update(&mut self, msg: Msg, _context: &ComponentContext<Self>) {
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
            Msg::ToggleDarkMode(on) => self.dark_mode = on,
            Msg::SelectDevice { id, index } => {
                self.selected_device_idx.insert(id, index);
            }
            Msg::ToggleEq(id, on) => {
                self.playback_pages.entry(id).or_default().eq_enabled = on;
            }
            Msg::ToggleSpatial(id, on) => {
                self.playback_pages.entry(id).or_default().spatial_enabled = on;
            }
            Msg::SetBoostDb(id, val) => {
                self.playback_pages.entry(id).or_default().boost_db = val;
            }
            Msg::ToggleSmartVol(id, on) => {
                self.playback_pages.entry(id).or_default().smart_vol_enabled = on;
            }
            Msg::ToggleAiNc(on) => self.mic_page.ai_nc_enabled = on,
            Msg::SetAiNcStrength(val) => self.mic_page.ai_nc_strength = val,
            Msg::ToggleGate(on) => self.mic_page.gate_enabled = on,
            Msg::SetGateThreshold(val) => self.mic_page.gate_threshold_db = val,
            Msg::ToggleCompressor(on) => self.mic_page.compressor_enabled = on,
            Msg::SetCompressorLevel(val) => self.mic_page.compressor_level = val,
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

        ctx.window_visuals(WindowVisuals::new().backdrop(SystemBackdrop::Mica).theme(
            if self.dark_mode {
                WindowTheme::Dark
            } else {
                WindowTheme::Light
            },
        ));
        ctx.window_frame("RustMix", nav)
    }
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
