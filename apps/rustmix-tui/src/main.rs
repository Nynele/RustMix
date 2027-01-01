//! Ultra-lightweight terminal UI for RustMix powered by `ratatui` + `crossterm`.
//!
//! Full mouse + keyboard support:
//! - Left sidebar navbar (`Mixer`, `Game`, `Chat`, `Media`, `Aux`, `Mic`, `Settings`)
//! - 6 vertical channel columns with **click/drag faders**, **mouse wheel** adjustment,
//!   live reacting meter bars from `VirtualAudioHost::bridge_stats()`, clickable `Mute`,
//!   per-channel device picker modal (virtual `RustMix - *` devices filtered out),
//!   and auto-refreshed `Assigned apps` (click to reassign + live route).
//! - Clean graceful `host.shutdown()` on exit (`q` / `Ctrl+C`) so `usbaudio.sys` never wedges.

#![allow(
    clippy::assigning_clones,
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::collapsible_match,
    clippy::doc_markdown,
    clippy::if_not_else,
    clippy::items_after_statements,
    clippy::map_unwrap_or,
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_value,
    clippy::suboptimal_flops,
    clippy::too_many_lines,
    clippy::unnecessary_lazy_evaluations
)]

#[allow(dead_code, clippy::while_float, clippy::chunks_exact_to_as_chunks)]
#[path = "../../rustmix/src/virtual_bridge.rs"]
mod virtual_bridge;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use rustmix_audio::{
    AudioBackend, AudioDevice, AudioSession, WasapiThread, clean_display_name, is_system_session,
    set_app_render_endpoint, set_default_endpoint_all_roles,
};
use rustmix_core::{ChannelEffects, ChannelId};
use rustmix_dsp::MicDspConfig;
use rustmix_virtual::{BridgeControlsState, RustMixChannel, VirtualAudioHost};
use serde::{Deserialize, Serialize};
use virtual_bridge::{DspHookControls, start_virtual_host_deferred_with_controls};

const ACCENT: Color = Color::Rgb(255, 122, 26);
const BG: Color = Color::Rgb(20, 16, 13);
const CARD: Color = Color::Rgb(32, 26, 22);
const PILL: Color = Color::Rgb(82, 58, 42);
const TEXT: Color = Color::Rgb(242, 232, 224);
const MUTED: Color = Color::Rgb(158, 142, 130);
const DANGER: Color = Color::Rgb(220, 74, 58);
const OK_GREEN: Color = Color::Rgb(92, 214, 152);

const APP_CHANNELS: [ChannelId; 6] = [
    ChannelId::Master,
    ChannelId::Game,
    ChannelId::Chat,
    ChannelId::Media,
    ChannelId::Aux,
    ChannelId::Mic,
];

const NAV_ITEMS: [Page; 7] = [
    Page::Mixer,
    Page::Channel(ChannelId::Game),
    Page::Channel(ChannelId::Chat),
    Page::Channel(ChannelId::Media),
    Page::Channel(ChannelId::Aux),
    Page::Channel(ChannelId::Mic),
    Page::Settings,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Mixer,
    Channel(ChannelId),
    Settings,
}

impl Page {
    fn label(self, es: bool) -> &'static str {
        match self {
            Self::Mixer => {
                if es {
                    "Mezclador"
                } else {
                    "Mixer"
                }
            }
            Self::Channel(ch) => channel_label(ch),
            Self::Settings => {
                if es {
                    "Ajustes"
                } else {
                    "Settings"
                }
            }
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Mixer => "≡",
            Self::Channel(ChannelId::Game) => "◉",
            Self::Channel(ChannelId::Chat) => "◎",
            Self::Channel(ChannelId::Media) => "▶",
            Self::Channel(ChannelId::Aux) => "◈",
            Self::Channel(ChannelId::Mic) => "●",
            Self::Channel(ChannelId::Master) => "◆",
            Self::Settings => "⚙",
        }
    }
}

fn channel_label(ch: ChannelId) -> &'static str {
    match ch {
        ChannelId::Master => "Master",
        ChannelId::Game => "Game",
        ChannelId::Chat => "Chat",
        ChannelId::Media => "Media",
        ChannelId::Aux => "Aux",
        ChannelId::Mic => "Mic",
    }
}

fn channel_color(ch: ChannelId) -> Color {
    match ch {
        ChannelId::Master | ChannelId::Game => ACCENT,
        ChannelId::Chat => Color::Rgb(106, 178, 255),
        ChannelId::Media => Color::Rgb(86, 214, 148),
        ChannelId::Aux => Color::Rgb(178, 138, 255),
        ChannelId::Mic => Color::Rgb(78, 210, 210),
    }
}

fn is_virtual(name: &str) -> bool {
    name.to_ascii_lowercase().contains("rustmix")
}

fn compact_name(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    let short = if let Some(s) = trimmed.find('(')
        && let Some(e) = trimmed.rfind(')')
        && e > s + 1
    {
        trimmed[s + 1..e].trim()
    } else {
        trimmed
    };
    let word = short.split_whitespace().next().unwrap_or(short);
    let chars: Vec<char> = word.chars().collect();
    if chars.len() > max_chars {
        let mut out: String = chars[..max_chars.saturating_sub(1)].iter().collect();
        out.push('…');
        out
    } else {
        word.to_string()
    }
}

fn app_key_for_session(sess: &AudioSession) -> String {
    if !sess.app_path.trim().is_empty() {
        sess.app_path.trim().to_ascii_lowercase()
    } else {
        sess.display_name.trim().to_ascii_lowercase()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct TuiConfig {
    channel_volumes: HashMap<ChannelId, f32>,
    channel_mutes: HashMap<ChannelId, bool>,
    selected_devices: HashMap<ChannelId, String>,
    app_assignments: HashMap<String, ChannelId>,
    channel_effects: HashMap<ChannelId, ChannelEffects>,
    mic_dsp: MicDspConfig,
    spanish: bool,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for TuiConfig {
    fn default() -> Self {
        let mut channel_volumes = HashMap::new();
        let mut channel_mutes = HashMap::new();
        for ch in APP_CHANNELS {
            channel_volumes.insert(ch, 1.0);
            channel_mutes.insert(ch, false);
        }
        Self {
            channel_volumes,
            channel_mutes,
            selected_devices: HashMap::new(),
            app_assignments: HashMap::new(),
            channel_effects: HashMap::new(),
            mic_dsp: MicDspConfig::default(),
            spanish: false,
            extra: serde_json::Map::new(),
        }
    }
}

impl TuiConfig {
    fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("RustMix").join("winui_config.json")
    }

    fn load() -> Self {
        let path = Self::path();
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(tmp, path);
            }
        }
    }
}

/// Interactive hit-regions recorded during the last render frame for exact mouse handling.
#[derive(Default)]
struct HitMap {
    nav_rects: Vec<(Rect, Page)>,
    fader_rects: [Rect; 6],
    mute_rects: [Rect; 6],
    device_rects: [Rect; 6],
    app_chips: Vec<(Rect, String, ChannelId)>,
    defaults_btn: Option<Rect>,
    popup_items: Vec<(Rect, String)>,
    popup_area: Option<Rect>,
    toggle_rows: Vec<(Rect, ToggleAction)>,
}

#[derive(Clone, Copy, Debug)]
enum ToggleAction {
    Spatial(ChannelId),
    Boost(ChannelId),
    SmartVol(ChannelId),
    MicNc,
    MicBg,
    MicGate,
    MicComp,
    Language,
    SetDefaults,
    Refresh,
}

struct App {
    config: TuiConfig,
    config_dirty: bool,
    needs_redraw: bool,
    page: Page,
    selected_col: usize,
    open_device_menu: Option<ChannelId>,
    dragging_fader: Option<usize>,
    should_quit: bool,
    status: Option<(String, Instant)>,
    audio: Option<WasapiThread>,
    virtual_host: Option<VirtualAudioHost>,
    dsp_controls: Option<DspHookControls>,
    devices: Vec<AudioDevice>,
    capture_devices: Vec<AudioDevice>,
    sessions: Vec<AudioSession>,
    peaks: [f32; 6],
    last_refresh: Instant,
    hits: HitMap,
}

impl App {
    fn new() -> Self {
        let config = TuiConfig::load();
        let audio = WasapiThread::spawn().ok();
        let (devices, capture_devices, sessions) = audio.as_ref().map_or_else(
            || (Vec::new(), Vec::new(), Vec::new()),
            |a| {
                (
                    a.list_devices().unwrap_or_default(),
                    a.list_capture_devices().unwrap_or_default(),
                    a.list_sessions()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|s| !is_system_session(s.pid, &s.app_path, &s.display_name))
                        .collect(),
                )
            },
        );

        let pref_out = config
            .selected_devices
            .get(&ChannelId::Master)
            .or_else(|| config.selected_devices.get(&ChannelId::Game))
            .map(String::as_str);
        let pref_mic = config
            .selected_devices
            .get(&ChannelId::Mic)
            .map(String::as_str);
        let order = [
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
                    .get(&order[i])
                    .copied()
                    .unwrap_or(1.0)
                    .clamp(0.0, 2.0)
            }),
            channel_mutes: std::array::from_fn(|i| {
                config
                    .channel_mutes
                    .get(&order[i])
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
        let init_mic = config.mic_dsp.clone();
        let init_mic_muted = initial_controls.channel_mutes[4];
        let init_fx: [ChannelEffects; 4] = std::array::from_fn(|i| {
            config
                .channel_effects
                .get(&order[i])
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
                    *mcfg = init_mic;
                    mcfg.muted = init_mic_muted;
                }
                controls.mark_mic_dirty();
            },
        ) {
            Ok((mut host, controls)) => {
                host.attach_all_in_background(|_, _, _| {});
                (Some(host), Some(controls))
            }
            Err(_) => (None, None),
        };

        Self {
            config,
            config_dirty: false,
            needs_redraw: true,
            page: Page::Mixer,
            selected_col: 0,
            open_device_menu: None,
            dragging_fader: None,
            should_quit: false,
            status: None,
            audio,
            virtual_host,
            dsp_controls,
            devices,
            capture_devices,
            sessions,
            peaks: [0.0; 6],
            last_refresh: Instant::now(),
            hits: HitMap::default(),
        }
    }

    fn vol(&self, ch: ChannelId) -> f32 {
        self.config
            .channel_volumes
            .get(&ch)
            .copied()
            .unwrap_or(1.0)
            .clamp(0.0, if ch == ChannelId::Master { 1.0 } else { 1.5 })
    }

    fn muted(&self, ch: ChannelId) -> bool {
        self.config.channel_mutes.get(&ch).copied().unwrap_or(false)
    }

    fn set_vol(&mut self, ch: ChannelId, v: f32) {
        if self.muted(ch) {
            return;
        }
        let max = if ch == ChannelId::Master { 1.0 } else { 1.5 };
        self.config.channel_volumes.insert(ch, v.clamp(0.0, max));
        self.sync_bridge();
        // Flush to disk on drag release / idle instead of every mouse-move pixel.
        self.config_dirty = true;
        self.needs_redraw = true;
    }

    fn flush_config_if_dirty(&mut self) {
        if self.config_dirty {
            self.config.save();
            self.config_dirty = false;
        }
    }

    fn toggle_mute(&mut self, ch: ChannelId) {
        let next = !self.muted(ch);
        self.config.channel_mutes.insert(ch, next);
        self.sync_bridge();
        self.config.save();
    }

    fn sync_bridge(&self) {
        let Some(host) = &self.virtual_host else {
            return;
        };
        let c = host.controls();
        c.set_master_gain(self.vol(ChannelId::Master));
        c.set_master_mute(self.muted(ChannelId::Master));
        for (cid, rch) in [
            (ChannelId::Game, RustMixChannel::Game),
            (ChannelId::Chat, RustMixChannel::Chat),
            (ChannelId::Media, RustMixChannel::Media),
            (ChannelId::Aux, RustMixChannel::Aux),
            (ChannelId::Mic, RustMixChannel::Mic),
        ] {
            c.set_channel_gain(rch, self.vol(cid));
            c.set_channel_mute(rch, self.muted(cid));
        }
    }

    fn sync_mic_dsp(&self) {
        if let Some(dsp) = &self.dsp_controls {
            if let Ok(mut mcfg) = dsp.mic_config.lock() {
                *mcfg = self.config.mic_dsp.clone();
                mcfg.muted = self.muted(ChannelId::Mic);
            }
            dsp.mark_mic_dirty();
        }
        self.config.save();
    }

    fn devices_for(&self, ch: ChannelId) -> Vec<&AudioDevice> {
        let src = if ch == ChannelId::Mic {
            &self.capture_devices
        } else {
            &self.devices
        };
        src.iter().filter(|d| !is_virtual(&d.name)).collect()
    }

    fn select_device_by_id(&mut self, ch: ChannelId, dev_id: &str) {
        self.config.selected_devices.insert(ch, dev_id.to_string());
        if let Some(dsp) = &self.dsp_controls {
            if ch == ChannelId::Mic {
                if let Some(d) = self.capture_devices.iter().find(|d| d.id == dev_id) {
                    dsp.set_physical_mic(d.id.clone(), d.name.clone());
                    if let Some(h) = &self.virtual_host {
                        h.controls().set_mic_device(Some(d.id.clone()));
                    }
                }
            } else if (ch == ChannelId::Master || ch == ChannelId::Game)
                && let Some(d) = self.devices.iter().find(|d| d.id == dev_id)
            {
                dsp.set_physical_output(d.id.clone(), d.name.clone());
                if let Some(h) = &self.virtual_host {
                    h.controls().set_output_device(Some(d.id.clone()));
                }
            }
        }
        self.config.save();
        self.open_device_menu = None;
    }

    fn refresh_audio(&mut self) {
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
                    .filter(|s| !is_system_session(s.pid, &s.app_path, &s.display_name))
                    .collect();
            }
        }
        self.last_refresh = Instant::now();
    }

    fn has_rustmix_default(&self) -> bool {
        let is_rmx = |d: &AudioDevice| d.is_default && is_virtual(&d.name);
        self.devices.iter().any(is_rmx) || self.capture_devices.iter().any(is_rmx)
    }

    fn set_rustmix_defaults(&mut self) {
        self.refresh_audio();
        let game = self
            .devices
            .iter()
            .find(|d| {
                let l = d.name.to_ascii_lowercase();
                l.contains("rustmix") && l.contains("game")
            })
            .map(|d| d.id.clone());
        let mic = self
            .capture_devices
            .iter()
            .find(|d| {
                let l = d.name.to_ascii_lowercase();
                l.contains("rustmix") && l.contains("mic")
            })
            .map(|d| d.id.clone());
        let mut ok = 0;
        if let Some(id) = game.as_deref()
            && set_default_endpoint_all_roles(id).is_ok()
        {
            ok += 1;
        }
        if let Some(id) = mic.as_deref()
            && set_default_endpoint_all_roles(id).is_ok()
        {
            ok += 1;
        }
        self.refresh_audio();
        let msg = if ok > 0 {
            if self.config.spanish {
                "RustMix fijado como predeterminado en Windows."
            } else {
                "RustMix set as Windows default (all roles)."
            }
        } else if self.config.spanish {
            "Aún no se detectan endpoints virtuales — reintenta en un momento."
        } else {
            "Virtual endpoints not ready yet — try again in a moment."
        };
        self.set_status(msg);
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now() + Duration::from_secs(4)));
    }

    fn cycle_app_channel(&mut self, app_key: String, current: ChannelId) {
        let next = match current {
            ChannelId::Game => ChannelId::Chat,
            ChannelId::Chat => ChannelId::Media,
            ChannelId::Media => ChannelId::Aux,
            _ => ChannelId::Game,
        };
        self.config.app_assignments.insert(app_key.clone(), next);
        self.config.save();
        let kw = channel_label(next).to_ascii_lowercase();
        if let Some(ep) = self
            .devices
            .iter()
            .find(|d| is_virtual(&d.name) && d.name.to_ascii_lowercase().contains(&kw))
        {
            for s in self
                .sessions
                .iter()
                .filter(|s| app_key_for_session(s) == app_key)
            {
                let _ = set_app_render_endpoint(s.pid, &ep.id);
            }
        }
        self.set_status(format!("Moved app -> {}", channel_label(next)));
    }

    fn tick(&mut self) {
        if let Some(h) = &self.virtual_host {
            let bs = h.bridge_stats();
            let raw = [
                bs.master_peak,
                bs.channel_peaks[0],
                bs.channel_peaks[1],
                bs.channel_peaks[2],
                bs.channel_peaks[3],
                bs.channel_peaks[4],
            ];
            let m_muted = self.muted(ChannelId::Master);
            let m_vol = self.vol(ChannelId::Master);
            for (i, ch) in APP_CHANNELS.iter().enumerate() {
                let muted = self.muted(*ch) || (*ch != ChannelId::Mic && m_muted);
                let scale = if *ch == ChannelId::Master || *ch == ChannelId::Mic {
                    1.0
                } else {
                    m_vol
                };
                let target = if muted {
                    0.0
                } else {
                    (raw[i] * self.vol(*ch).min(1.0) * scale).clamp(0.0, 1.0)
                };
                let next = if target > self.peaks[i] {
                    target
                } else {
                    (self.peaks[i] - 0.08).max(target)
                };
                if (next - self.peaks[i]).abs() > 0.008 {
                    self.peaks[i] = next;
                    self.needs_redraw = true;
                }
            }
        }
        if self.dragging_fader.is_none() {
            self.flush_config_if_dirty();
            if self.last_refresh.elapsed() >= Duration::from_millis(2500) {
                self.refresh_audio();
                self.needs_redraw = true;
            }
        }
        if let Some((_, until)) = &self.status
            && Instant::now() >= *until
        {
            self.status = None;
            self.needs_redraw = true;
        }
    }

    fn shutdown(&mut self) {
        if let Some(mut h) = self.virtual_host.take() {
            h.shutdown();
        }
    }

    fn update_fader_from_y(&mut self, col_idx: usize, y: u16) {
        let r = self.hits.fader_rects[col_idx];
        if r.height == 0 {
            return;
        }
        let ch = APP_CHANNELS[col_idx];
        let max = if ch == ChannelId::Master { 1.0 } else { 1.5 };
        let rel = (y.clamp(r.y, r.y + r.height - 1) - r.y) as f32;
        let denom = (r.height.saturating_sub(1)).max(1) as f32;
        let norm = (1.0 - rel / denom).clamp(0.0, 1.0);
        self.set_vol(ch, norm * max);
    }

    fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        if mods.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }
        if self.open_device_menu.is_some() && code == KeyCode::Esc {
            self.open_device_menu = None;
            return;
        }
        match code {
            KeyCode::Char('q' | 'Q') => self.should_quit = true,
            KeyCode::Char('1') => self.page = Page::Mixer,
            KeyCode::Char('2') => self.page = Page::Channel(ChannelId::Game),
            KeyCode::Char('3') => self.page = Page::Channel(ChannelId::Chat),
            KeyCode::Char('4') => self.page = Page::Channel(ChannelId::Media),
            KeyCode::Char('5') => self.page = Page::Channel(ChannelId::Aux),
            KeyCode::Char('6') => self.page = Page::Channel(ChannelId::Mic),
            KeyCode::Char('7') => self.page = Page::Settings,
            KeyCode::Left | KeyCode::Char('h') => {
                self.selected_col = self.selected_col.saturating_sub(1);
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.selected_col = (self.selected_col + 1).min(5);
            }
            KeyCode::Up | KeyCode::Char('k' | '+') => {
                let ch = APP_CHANNELS[self.selected_col];
                self.set_vol(ch, self.vol(ch) + 0.05);
            }
            KeyCode::Down | KeyCode::Char('j' | '-') => {
                let ch = APP_CHANNELS[self.selected_col];
                self.set_vol(ch, self.vol(ch) - 0.05);
            }
            KeyCode::Char('m' | 'M') => {
                let ch = APP_CHANNELS[self.selected_col];
                self.toggle_mute(ch);
            }
            KeyCode::Char('r' | 'R') => {
                self.refresh_audio();
                self.set_status("Refreshed audio devices & sessions.");
            }
            KeyCode::Char('d' | 'D') => {
                let ch = APP_CHANNELS[self.selected_col];
                self.open_device_menu = if self.open_device_menu == Some(ch) {
                    None
                } else {
                    Some(ch)
                };
            }
            _ => {}
        }
    }

    fn handle_mouse(&mut self, ev: MouseEvent) {
        let pos = (ev.column, ev.row);
        match ev.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(open_ch) = self.open_device_menu {
                    for (r, id) in &self.hits.popup_items {
                        if in_rect(*r, pos) {
                            let id = id.clone();
                            self.select_device_by_id(open_ch, &id);
                            return;
                        }
                    }
                    self.open_device_menu = None;
                    return;
                }
                for (r, p) in &self.hits.nav_rects {
                    if in_rect(*r, pos) {
                        self.page = *p;
                        return;
                    }
                }
                if let Some(r) = self.hits.defaults_btn
                    && in_rect(r, pos)
                {
                    self.set_rustmix_defaults();
                    return;
                }
                for (r, act) in &self.hits.toggle_rows.clone() {
                    if in_rect(*r, pos) {
                        self.apply_toggle(*act);
                        return;
                    }
                }
                if self.page == Page::Mixer {
                    for i in 0..6 {
                        if in_rect(self.hits.fader_rects[i], pos) {
                            self.selected_col = i;
                            self.dragging_fader = Some(i);
                            self.update_fader_from_y(i, ev.row);
                            return;
                        }
                        if in_rect(self.hits.mute_rects[i], pos) {
                            self.selected_col = i;
                            self.toggle_mute(APP_CHANNELS[i]);
                            return;
                        }
                        if in_rect(self.hits.device_rects[i], pos) {
                            self.selected_col = i;
                            let ch = APP_CHANNELS[i];
                            self.open_device_menu = Some(ch);
                            return;
                        }
                    }
                    for (r, key, ch) in &self.hits.app_chips.clone() {
                        if in_rect(*r, pos) {
                            self.cycle_app_channel(key.clone(), *ch);
                            return;
                        }
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(col) = self.dragging_fader {
                    self.update_fader_from_y(col, ev.row);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.dragging_fader = None;
                self.flush_config_if_dirty();
                self.needs_redraw = true;
            }
            MouseEventKind::ScrollUp => {
                if self.page == Page::Mixer {
                    for i in 0..6 {
                        if in_rect(self.hits.fader_rects[i], pos) {
                            let ch = APP_CHANNELS[i];
                            self.set_vol(ch, self.vol(ch) + 0.05);
                            return;
                        }
                    }
                }
            }
            MouseEventKind::ScrollDown => {
                if self.page == Page::Mixer {
                    for i in 0..6 {
                        if in_rect(self.hits.fader_rects[i], pos) {
                            let ch = APP_CHANNELS[i];
                            self.set_vol(ch, self.vol(ch) - 0.05);
                            return;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn apply_toggle(&mut self, act: ToggleAction) {
        match act {
            ToggleAction::Spatial(ch) => {
                let fx = self.config.channel_effects.entry(ch).or_default();
                fx.spatial.enabled = !fx.spatial.enabled;
                self.config.save();
            }
            ToggleAction::Boost(ch) => {
                let fx = self.config.channel_effects.entry(ch).or_default();
                fx.volume_boost.enabled = !fx.volume_boost.enabled;
                self.config.save();
            }
            ToggleAction::SmartVol(ch) => {
                let fx = self.config.channel_effects.entry(ch).or_default();
                fx.smart_volume.enabled = !fx.smart_volume.enabled;
                self.config.save();
            }
            ToggleAction::MicNc => {
                self.config.mic_dsp.noise_cancellation.enabled =
                    !self.config.mic_dsp.noise_cancellation.enabled;
                self.sync_mic_dsp();
            }
            ToggleAction::MicBg => {
                self.config.mic_dsp.background_reduction.enabled =
                    !self.config.mic_dsp.background_reduction.enabled;
                self.sync_mic_dsp();
            }
            ToggleAction::MicGate => {
                self.config.mic_dsp.noise_gate.enabled = !self.config.mic_dsp.noise_gate.enabled;
                self.sync_mic_dsp();
            }
            ToggleAction::MicComp => {
                self.config.mic_dsp.compressor.enabled = !self.config.mic_dsp.compressor.enabled;
                self.sync_mic_dsp();
            }
            ToggleAction::Language => {
                self.config.spanish = !self.config.spanish;
                self.config.save();
            }
            ToggleAction::SetDefaults => self.set_rustmix_defaults(),
            ToggleAction::Refresh => {
                self.refresh_audio();
                self.set_status("Refreshed.");
            }
        }
    }
}

fn in_rect(r: Rect, (x, y): (u16, u16)) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

fn render(f: &mut Frame<'_>, app: &mut App) {
    app.hits = HitMap::default();
    let area = f.area();
    f.render_widget(
        Block::default().style(Style::default().bg(BG).fg(TEXT)),
        area,
    );

    let root = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(19), Constraint::Min(40)])
        .split(area);

    render_navbar(f, app, root[0]);
    match app.page {
        Page::Mixer => render_mixer(f, app, root[1]),
        Page::Channel(ChannelId::Mic) => render_mic(f, app, root[1]),
        Page::Channel(ch) => render_channel(f, app, root[1], ch),
        Page::Settings => render_settings(f, app, root[1]),
    }

    if let Some(open_ch) = app.open_device_menu {
        render_device_popup(f, app, area, open_ch);
    }
}

fn render_navbar(f: &mut Frame<'_>, app: &mut App, area: Rect) {
    let es = app.config.spanish;
    let block = Block::default()
        .borders(Borders::RIGHT)
        .border_style(Style::default().fg(Color::Rgb(50, 40, 34)))
        .style(Style::default().bg(BG));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let title = Paragraph::new(Line::from(vec![
        Span::styled(
            " ▐█ ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "RustMix",
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
    ]));
    f.render_widget(title, Rect::new(inner.x, inner.y + 1, inner.width, 1));

    let ver = Paragraph::new(Line::from(Span::styled(
        format!("  v{}-tui", env!("CARGO_PKG_VERSION")),
        Style::default().fg(MUTED),
    )));
    f.render_widget(ver, Rect::new(inner.x, inner.y + 2, inner.width, 1));

    let mut y = inner.y + 4;
    for (idx, item) in NAV_ITEMS.iter().enumerate() {
        let is_settings = *item == Page::Settings;
        let row_y = if is_settings {
            inner.y + inner.height.saturating_sub(3)
        } else {
            let cur = y;
            y += 2;
            cur
        };
        if row_y >= inner.y + inner.height {
            continue;
        }
        let r = Rect::new(inner.x + 1, row_y, inner.width.saturating_sub(2), 1);
        let active = app.page == *item;
        let style = if active {
            Style::default()
                .bg(PILL)
                .fg(TEXT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(MUTED)
        };
        let label = format!(" {} {} ", item.icon(), item.label(es));
        f.render_widget(Paragraph::new(label).style(style), r);
        app.hits.nav_rects.push((r, *item));
        let _ = idx;
    }

    let hint = Paragraph::new(Line::from(Span::styled(
        "  q quit · mouse",
        Style::default().fg(Color::Rgb(110, 96, 86)),
    )));
    f.render_widget(
        hint,
        Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(1),
            inner.width,
            1,
        ),
    );
}

fn render_mixer(f: &mut Frame<'_>, app: &mut App, area: Rect) {
    let es = app.config.spanish;
    let show_defaults = !app.has_rustmix_default();
    let v = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(if show_defaults { 2 } else { 0 }),
            Constraint::Min(10),
            Constraint::Length(1),
        ])
        .split(area);

    let title_text = if es { "Mezclador" } else { "Mixer" };
    let hdr = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(10), Constraint::Length(12)])
        .split(v[0]);
    f.render_widget(
        Paragraph::new(Span::styled(
            title_text,
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        )),
        hdr[0],
    );
    let rbtn = Rect::new(hdr[1].x, hdr[1].y, hdr[1].width, 1);
    f.render_widget(
        Paragraph::new(if es { " Actualizar " } else { " Refresh " })
            .alignment(Alignment::Center)
            .style(Style::default().bg(PILL).fg(TEXT)),
        rbtn,
    );
    app.hits.toggle_rows.push((rbtn, ToggleAction::Refresh));

    if show_defaults {
        let bar = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(10), Constraint::Length(16)])
            .split(v[1]);
        f.render_widget(
            Paragraph::new(if es {
                "RustMix no está como salida predeterminada de Windows."
            } else {
                "RustMix is not set as your Windows default audio device."
            })
            .style(Style::default().fg(ACCENT)),
            bar[0],
        );
        let dbtn = Rect::new(bar[1].x, bar[1].y, bar[1].width, 1);
        f.render_widget(
            Paragraph::new(if es {
                " Fijar por def. "
            } else {
                " Set defaults "
            })
            .alignment(Alignment::Center)
            .style(
                Style::default()
                    .bg(ACCENT)
                    .fg(Color::Black)
                    .add_modifier(Modifier::BOLD),
            ),
            dbtn,
        );
        app.hits.defaults_btn = Some(dbtn);
    }

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![Constraint::Ratio(1, 6); 6])
        .split(v[2]);

    for (i, &ch) in APP_CHANNELS.iter().enumerate() {
        let selected = i == app.selected_col;
        let border_col = if selected {
            ACCENT
        } else {
            Color::Rgb(58, 46, 38)
        };
        let card = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_col))
            .style(Style::default().bg(CARD));
        let inner = card.inner(cols[i]);
        f.render_widget(card, cols[i]);
        if inner.height < 10 || inner.width < 8 {
            continue;
        }

        // Title
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("● ", Style::default().fg(channel_color(ch))),
                Span::styled(
                    channel_label(ch),
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                ),
            ]))
            .alignment(Alignment::Center),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );

        // Device trigger
        let devs = app.devices_for(ch);
        let active_name = app
            .config
            .selected_devices
            .get(&ch)
            .and_then(|id| devs.iter().find(|d| d.id == *id))
            .or_else(|| devs.first())
            .map(|d| compact_name(&d.name, (inner.width as usize).saturating_sub(4)))
            .unwrap_or_else(|| "Select".to_string());
        let dev_rect = Rect::new(inner.x, inner.y + 1, inner.width, 1);
        f.render_widget(
            Paragraph::new(format!("{active_name} ▾"))
                .alignment(Alignment::Center)
                .style(Style::default().bg(Color::Rgb(48, 38, 32)).fg(TEXT)),
            dev_rect,
        );
        app.hits.device_rects[i] = dev_rect;

        // Vertical fader + meter
        let fader_top = inner.y + 3;
        let footer_h = 6;
        let fader_h = inner.height.saturating_sub(3 + footer_h).max(4);
        let fader_area = Rect::new(inner.x, fader_top, inner.width, fader_h);
        app.hits.fader_rects[i] = fader_area;

        let vol = app.vol(ch);
        let muted = app.muted(ch);
        let max = if ch == ChannelId::Master { 1.0 } else { 1.5 };
        let norm = (vol / max).clamp(0.0, 1.0);
        let filled_rows = (norm * fader_h as f32).round() as u16;
        let peak_rows = (app.peaks[i].clamp(0.0, 1.0) * fader_h as f32).round() as u16;
        let mid_x = fader_area.x + fader_area.width / 2;

        for row in 0..fader_h {
            let y = fader_area.y + row;
            let from_bot = fader_h - row;
            let is_handle = from_bot == filled_rows.max(1);
            let fader_char = if is_handle {
                Span::styled(
                    "━━",
                    Style::default().fg(if muted { MUTED } else { ACCENT }),
                )
            } else if from_bot <= filled_rows {
                Span::styled(
                    "██",
                    Style::default().fg(if muted {
                        Color::Rgb(75, 62, 54)
                    } else {
                        ACCENT
                    }),
                )
            } else {
                Span::styled("││", Style::default().fg(Color::Rgb(68, 56, 48)))
            };
            let meter_char = if !muted && from_bot <= peak_rows {
                let mcol = if app.peaks[i] > 0.88 {
                    DANGER
                } else if app.peaks[i] > 0.65 {
                    ACCENT
                } else {
                    OK_GREEN
                };
                Span::styled("█", Style::default().fg(mcol))
            } else {
                Span::styled("░", Style::default().fg(Color::Rgb(58, 46, 38)))
            };
            let line = Line::from(vec![fader_char, Span::raw("  "), meter_char]);
            f.render_widget(
                Paragraph::new(line).alignment(Alignment::Center),
                Rect::new(
                    mid_x.saturating_sub(3).max(fader_area.x),
                    y,
                    fader_area.width.min(7),
                    1,
                ),
            );
        }

        // Percentage
        let pct_y = fader_top + fader_h;
        let pct_col = if muted {
            MUTED
        } else if vol > 1.005 {
            ACCENT
        } else {
            TEXT
        };
        f.render_widget(
            Paragraph::new(format!("{:.0}%", vol * 100.0))
                .alignment(Alignment::Center)
                .style(Style::default().fg(pct_col).add_modifier(Modifier::BOLD)),
            Rect::new(inner.x, pct_y, inner.width, 1),
        );

        // Mute button
        let mute_rect = Rect::new(inner.x, pct_y + 1, inner.width, 1);
        let mute_style = if muted {
            Style::default()
                .bg(DANGER)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(Color::Rgb(52, 42, 36)).fg(TEXT)
        };
        let mute_label = if muted {
            if es { "SILENCIADO" } else { "MUTED" }
        } else if es {
            "Silenciar"
        } else {
            "Mute"
        };
        f.render_widget(
            Paragraph::new(mute_label)
                .alignment(Alignment::Center)
                .style(mute_style),
            mute_rect,
        );
        app.hits.mute_rects[i] = mute_rect;

        // Assigned apps
        let apps_y = pct_y + 3;
        if ch == ChannelId::Master {
            f.render_widget(
                Paragraph::new(if es { "Bus principal" } else { "Master bus" })
                    .style(Style::default().fg(MUTED))
                    .alignment(Alignment::Center),
                Rect::new(inner.x, apps_y, inner.width, 1),
            );
        } else if ch == ChannelId::Mic {
            f.render_widget(
                Paragraph::new(if es { "Entrada mic" } else { "Capture input" })
                    .style(Style::default().fg(MUTED))
                    .alignment(Alignment::Center),
                Rect::new(inner.x, apps_y, inner.width, 1),
            );
        } else {
            let mut seen = Vec::new();
            let mut row_off = 0u16;
            for s in &app.sessions {
                let key = app_key_for_session(s);
                if seen.contains(&key) {
                    continue;
                }
                let assigned = app
                    .config
                    .app_assignments
                    .get(&key)
                    .copied()
                    .unwrap_or(ChannelId::Game);
                if assigned == ch && row_off < 3 && apps_y + row_off < inner.y + inner.height {
                    seen.push(key.clone());
                    let r = Rect::new(inner.x, apps_y + row_off, inner.width, 1);
                    let name = clean_display_name(&s.display_name);
                    f.render_widget(
                        Paragraph::new(format!("▸ {name}"))
                            .style(Style::default().fg(TEXT))
                            .alignment(Alignment::Left),
                        r,
                    );
                    app.hits.app_chips.push((r, key, ch));
                    row_off += 1;
                }
            }
            if row_off == 0 {
                f.render_widget(
                    Paragraph::new(if es { "Sin apps" } else { "No apps" })
                        .style(Style::default().fg(MUTED))
                        .alignment(Alignment::Center),
                    Rect::new(inner.x, apps_y, inner.width, 1),
                );
            }
        }
    }

    let status_text = app.status.as_ref().map_or_else(
        || {
            if es {
                "Click/arrastra faders · Rueda ±5% · Click app para mover canal · m mute · d dispositivo · q salir"
            } else {
                "Click/drag faders · Wheel ±5% · Click app to reassign · m mute · d device · q quit"
            }
        },
        |(s, _)| s.as_str(),
    );
    f.render_widget(
        Paragraph::new(status_text).style(Style::default().fg(MUTED)),
        v[3],
    );
}

fn render_channel(f: &mut Frame<'_>, app: &mut App, area: Rect, ch: ChannelId) {
    let fx = app
        .config
        .channel_effects
        .get(&ch)
        .copied()
        .unwrap_or_default();
    let v = Layout::default()
        .direction(Direction::Vertical)
        .margin(2)
        .constraints([
            Constraint::Length(2),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(1),
        ])
        .split(area);

    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("● ", Style::default().fg(channel_color(ch))),
            Span::styled(
                format!("{} Effects", channel_label(ch)),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
        ])),
        v[0],
    );

    let rows = [
        (
            "Spatial Audio",
            fx.spatial.enabled,
            ToggleAction::Spatial(ch),
        ),
        (
            "Volume Boost",
            fx.volume_boost.enabled,
            ToggleAction::Boost(ch),
        ),
        (
            "Smart Volume",
            fx.smart_volume.enabled,
            ToggleAction::SmartVol(ch),
        ),
    ];
    for (idx, (name, on, act)) in rows.into_iter().enumerate() {
        let r = Rect::new(v[idx + 1].x, v[idx + 1].y, v[idx + 1].width.min(54), 1);
        let badge = if on { " ON  " } else { " OFF " };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!("{name:<24}"), Style::default().fg(TEXT)),
                Span::styled(
                    badge,
                    Style::default()
                        .bg(if on { ACCENT } else { CARD })
                        .fg(if on { Color::Black } else { MUTED })
                        .add_modifier(Modifier::BOLD),
                ),
            ])),
            r,
        );
        app.hits.toggle_rows.push((r, act));
    }
}

fn render_mic(f: &mut Frame<'_>, app: &mut App, area: Rect) {
    let m = &app.config.mic_dsp;
    let v = Layout::default()
        .direction(Direction::Vertical)
        .margin(2)
        .constraints([
            Constraint::Length(2),
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Min(1),
        ])
        .split(area);

    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("● ", Style::default().fg(channel_color(ChannelId::Mic))),
            Span::styled(
                "Mic Noise Control",
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
        ])),
        v[0],
    );

    let meter_w = v[1].width.min(54) as usize;
    let lit = (app.peaks[5].clamp(0.0, 1.0) * meter_w as f32).round() as usize;
    let bar: String = "█".repeat(lit) + &"░".repeat(meter_w.saturating_sub(lit));
    f.render_widget(
        Paragraph::new(bar)
            .style(Style::default().fg(OK_GREEN))
            .block(Block::default().title(" Live Level ").borders(Borders::ALL)),
        Rect::new(v[1].x, v[1].y, v[1].width.min(56), 3),
    );

    let rows = [
        (
            "Noise Cancellation",
            m.noise_cancellation.enabled,
            ToggleAction::MicNc,
        ),
        (
            "Background Reduction",
            m.background_reduction.enabled,
            ToggleAction::MicBg,
        ),
        ("Noise Gate", m.noise_gate.enabled, ToggleAction::MicGate),
        ("Compressor", m.compressor.enabled, ToggleAction::MicComp),
    ];
    for (idx, (name, on, act)) in rows.into_iter().enumerate() {
        let r = Rect::new(v[idx + 2].x, v[idx + 2].y, v[idx + 2].width.min(54), 1);
        let badge = if on { " ON  " } else { " OFF " };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!("{name:<24}"), Style::default().fg(TEXT)),
                Span::styled(
                    badge,
                    Style::default()
                        .bg(if on { ACCENT } else { CARD })
                        .fg(if on { Color::Black } else { MUTED })
                        .add_modifier(Modifier::BOLD),
                ),
            ])),
            r,
        );
        app.hits.toggle_rows.push((r, act));
    }
}

fn render_settings(f: &mut Frame<'_>, app: &mut App, area: Rect) {
    let es = app.config.spanish;
    let v = Layout::default()
        .direction(Direction::Vertical)
        .margin(2)
        .constraints([
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Min(1),
        ])
        .split(area);

    f.render_widget(
        Paragraph::new(Span::styled(
            if es { "Ajustes" } else { "Settings" },
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        )),
        v[0],
    );

    let lang_r = Rect::new(v[1].x, v[1].y, 44, 1);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                if es {
                    "Idioma:                 "
                } else {
                    "Language:               "
                },
                Style::default().fg(TEXT),
            ),
            Span::styled(
                if es { " ES " } else { " EN " },
                Style::default()
                    .bg(PILL)
                    .fg(TEXT)
                    .add_modifier(Modifier::BOLD),
            ),
        ])),
        lang_r,
    );
    app.hits.toggle_rows.push((lang_r, ToggleAction::Language));

    let def_r = Rect::new(v[2].x, v[2].y, 44, 1);
    f.render_widget(
        Paragraph::new(if es {
            " Fijar RustMix como predeterminado "
        } else {
            " Set RustMix as Windows default "
        })
        .style(
            Style::default()
                .bg(ACCENT)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ),
        def_r,
    );
    app.hits
        .toggle_rows
        .push((def_r, ToggleAction::SetDefaults));

    let about = Paragraph::new(format!(
        "RustMix TUI v{} · GPL-3.0-only · Nynele\n{}",
        env!("CARGO_PKG_VERSION"),
        if es {
            "Config compartida: %APPDATA%\\RustMix\\winui_config.json"
        } else {
            "Shared config: %APPDATA%\\RustMix\\winui_config.json"
        }
    ))
    .style(Style::default().fg(MUTED))
    .wrap(Wrap { trim: true });
    f.render_widget(about, v[3]);
}

fn render_device_popup(frame: &mut Frame<'_>, app: &mut App, area: Rect, ch: ChannelId) {
    let devs: Vec<(String, String)> = app
        .devices_for(ch)
        .into_iter()
        .map(|d| (d.id.clone(), d.name.clone()))
        .collect();
    let popup_h = (devs.len() as u16 + 2)
        .min(area.height.saturating_sub(4))
        .max(4);
    let popup_w = 52.min(area.width.saturating_sub(4));
    let popup = Rect::new(
        area.x + (area.width.saturating_sub(popup_w)) / 2,
        area.y + (area.height.saturating_sub(popup_h)) / 2,
        popup_w,
        popup_h,
    );
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(format!(" {} Device ", channel_label(ch)))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(CARD));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    app.hits.popup_area = Some(popup);

    let active_id = app.config.selected_devices.get(&ch).map(String::as_str);
    for (idx, (id, name)) in devs.into_iter().enumerate() {
        let row_y = inner.y + idx as u16;
        if row_y >= inner.y + inner.height {
            break;
        }
        let row_rect = Rect::new(inner.x, row_y, inner.width, 1);
        let is_sel = active_id == Some(id.as_str());
        let prefix = if is_sel { "✓ " } else { "  " };
        let style = if is_sel {
            Style::default()
                .bg(PILL)
                .fg(TEXT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(TEXT)
        };
        frame.render_widget(
            Paragraph::new(format!("{prefix}{name}")).style(style),
            row_rect,
        );
        app.hits.popup_items.push((row_rect, id));
    }
}

fn main() -> io::Result<()> {
    // Prevent virtual_bridge eprintln! diagnostics from painting over the alternate screen.
    #[allow(unsafe_code)]
    unsafe {
        std::env::set_var("RUSTMIX_QUIET_STDERR", "1");
    }
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();

    while !app.should_quit {
        app.tick();
        if app.needs_redraw {
            terminal.draw(|f| render(f, &mut app))?;
            app.needs_redraw = false;
        }

        if event::poll(Duration::from_millis(16))? {
            loop {
                match event::read()? {
                    Event::Key(k) if k.kind == KeyEventKind::Press => {
                        app.handle_key(k.code, k.modifiers);
                        app.needs_redraw = true;
                    }
                    Event::Mouse(m) => {
                        app.handle_mouse(m);
                        app.needs_redraw = true;
                    }
                    Event::Resize(_, _) => {
                        app.needs_redraw = true;
                    }
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }

    app.flush_config_if_dirty();
    app.shutdown();
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    Ok(())
}
