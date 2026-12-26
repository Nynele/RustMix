mod channel_pages;
mod theme;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use channel_pages::{AppPage, draw_channel_page, draw_page_tabs};

use eframe::egui;
use rustmix_audio::{
    AudioBackend, AudioDevice, AudioSession, DefaultEndpointStatus, SessionEvent, WasapiThread,
    clean_display_name, is_system_session,
};
use rustmix_core::{Channel, ChannelId, ChannelKind, ChannelState, ChatMix};
use theme::{
    ACCENT_PRESETS, DEFAULT_ACCENT, Palette, UiConfig, accent_color, accent_dim, apply_theme,
    channel_accent, draw_logo_mark, load_app_icon, session_chip_color,
};

// Single spacing scale used across the whole UI.
const SP_SM: f32 = 4.0;
const SP_MD: f32 = 8.0;
const SP_LG: f32 = 12.0;
const SP_XL: f32 = 16.0;

const DEFAULT_PRESET: &str = "Flat";
const BANNER_BADGE_RED: egui::Color32 = egui::Color32::from_rgb(236, 83, 86);
const BANNER_BG: egui::Color32 = egui::Color32::from_rgb(35, 39, 46);
/// Keep emitting sessions visible briefly across speech pauses / quiet passages.
const SESSION_HOLD_SECS: f64 = 2.5;
/// Automatic background session poll interval so apps appear live when they start playing.
const SESSION_POLL_SECS: f64 = 0.35;

fn main() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 760.0])
        .with_min_inner_size([980.0, 640.0])
        .with_title("RustMix");

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let config = UiConfig::load();
    let initial_accent = config.accent_rgb;

    eframe::run_native(
        "RustMix",
        options,
        Box::new(move |cc| {
            apply_theme(&cc.egui_ctx, initial_accent);
            Ok(Box::new(RustMixApp::new(config)))
        }),
    )
}

#[derive(Debug, Clone)]
struct AppGroup {
    key: String,
    label: String,
    session_ids: Vec<String>,
    pids: Vec<u32>,
    volume: f32,
    muted: bool,
}

#[derive(Debug, Clone)]
struct DragPayload {
    key: String,
    label: String,
    session_ids: Vec<String>,
    source_channel: ChannelId,
}

struct RustMixApp {
    audio: Option<WasapiThread>,
    audio_status: String,
    audio_live: bool,
    channels: Vec<Channel>,
    states: Vec<ChannelState>,
    selected_devices: HashMap<ChannelId, String>,
    assignments: HashMap<String, ChannelId>,
    devices: Vec<AudioDevice>,
    sessions: Vec<AudioSession>,
    session_last_seen: HashMap<String, f64>,
    last_session_poll: f64,
    chat_mix: ChatMix,
    config: UiConfig,
    active_page: AppPage,
    show_settings: bool,
    default_status: DefaultEndpointStatus,
    dragging_app: Option<DragPayload>,
    card_rects: HashMap<ChannelId, egui::Rect>,
    drop_flash: Option<(ChannelId, f64)>,
    banner_message: Option<String>,
    last_error: Option<String>,
}

impl RustMixApp {
    fn new(config: UiConfig) -> Self {
        let channels = Channel::defaults();
        let states = channels.iter().map(|c| ChannelState::new(c.id)).collect();

        let (audio, audio_status, audio_live) = match WasapiThread::spawn() {
            Ok(thread) => (Some(thread), "WASAPI live".to_string(), true),
            Err(err) => (None, format!("Audio unavailable: {err}"), false),
        };

        let mut app = Self {
            audio,
            audio_status,
            audio_live,
            channels,
            states,
            selected_devices: HashMap::new(),
            assignments: HashMap::new(),
            devices: Vec::new(),
            sessions: Vec::new(),
            session_last_seen: HashMap::new(),
            last_session_poll: -SESSION_POLL_SECS,
            chat_mix: ChatMix::default(),
            config,
            active_page: AppPage::Mixer,
            show_settings: false,
            default_status: DefaultEndpointStatus::default(),
            dragging_app: None,
            card_rects: HashMap::new(),
            drop_flash: None,
            banner_message: None,
            last_error: None,
        };
        app.refresh_audio();
        app
    }

    fn refresh_audio(&mut self) {
        let Some(audio) = self.audio.as_ref() else {
            return;
        };

        match audio.list_devices() {
            Ok(devices) => {
                // Default each channel to a physical output device (e.g. headphones/speakers),
                // never a RustMix virtual endpoint.
                let physical_default = devices
                    .iter()
                    .find(|d| d.is_default && !is_rustmix_virtual_device(&d.name))
                    .or_else(|| devices.iter().find(|d| !is_rustmix_virtual_device(&d.name)))
                    .or_else(|| devices.iter().find(|d| d.is_default));
                if let Some(dev) = physical_default {
                    for ch in &self.channels {
                        self.selected_devices
                            .entry(ch.id)
                            .or_insert_with(|| dev.id.clone());
                    }
                }
                self.devices = devices;
            }
            Err(err) => {
                self.last_error = Some(format!("Device scan failed: {err}"));
            }
        }

        if let Ok(status) = audio.check_rustmix_defaults() {
            self.default_status = status;
            if self.default_status.all_configured() {
                self.banner_message = None;
            }
        }

        let mut newly_assigned: Vec<ChannelId> = Vec::new();
        match audio.list_sessions() {
            Ok(sessions) => {
                for session in &sessions {
                    if is_hidden_session(session) {
                        continue;
                    }
                    if !self.assignments.contains_key(&session.id) {
                        let key = friendly_session_name(session).to_lowercase();
                        let ch = self
                            .config
                            .assignments
                            .get(&key)
                            .copied()
                            .filter(|c| c.kind() == ChannelKind::Playback)
                            .unwrap_or_else(|| classify_session(session));
                        self.assignments.insert(session.id.clone(), ch);
                        newly_assigned.push(ch);
                    }
                }
                let count = group_count(&sessions);
                self.sessions = sessions;
                self.audio_status = format!(
                    "WASAPI live · {count} app{}",
                    if count == 1 { "" } else { "s" }
                );
            }
            Err(err) => {
                self.last_error = Some(format!("Session scan failed: {err}"));
            }
        }

        newly_assigned.sort_by_key(|id| *id as u8);
        newly_assigned.dedup();
        for ch_id in newly_assigned {
            self.apply_channel_audio(ch_id);
        }
    }

    fn poll_live_sessions(&mut self, now: f64) {
        if now - self.last_session_poll < SESSION_POLL_SECS {
            return;
        }
        self.last_session_poll = now;

        let Some(audio) = self.audio.as_ref() else {
            return;
        };

        let Ok(emitting) = audio.list_sessions() else {
            return;
        };

        let mut newly_assigned: Vec<ChannelId> = Vec::new();
        for session in emitting {
            if is_hidden_session(&session) {
                continue;
            }
            self.session_last_seen.insert(session.id.clone(), now);
            if !self.assignments.contains_key(&session.id) {
                let key = friendly_session_name(&session).to_lowercase();
                let ch = self
                    .config
                    .assignments
                    .get(&key)
                    .copied()
                    .filter(|c| c.kind() == ChannelKind::Playback)
                    .unwrap_or_else(|| classify_session(&session));
                self.assignments.insert(session.id.clone(), ch);
                newly_assigned.push(ch);
            }
            if let Some(existing) = self.sessions.iter_mut().find(|s| s.id == session.id) {
                *existing = session;
            } else {
                self.sessions.push(session);
            }
        }

        // Expire sessions only after SESSION_HOLD_SECS without a peak above threshold.
        self.sessions.retain(|s| {
            self.session_last_seen
                .get(&s.id)
                .is_some_and(|&seen_at| now - seen_at <= SESSION_HOLD_SECS)
        });
        self.session_last_seen
            .retain(|_, seen_at| now - *seen_at <= SESSION_HOLD_SECS);
        let active_ids: std::collections::HashSet<&str> =
            self.sessions.iter().map(|s| s.id.as_str()).collect();
        self.assignments
            .retain(|id, _| active_ids.contains(id.as_str()));

        let count = group_count(&self.sessions);
        self.audio_status = format!(
            "WASAPI live · {count} app{}",
            if count == 1 { "" } else { "s" }
        );

        newly_assigned.sort_by_key(|id| *id as u8);
        newly_assigned.dedup();
        for ch_id in newly_assigned {
            self.apply_channel_audio(ch_id);
        }
    }

    fn poll_events(&mut self) {
        let events = self
            .audio
            .as_ref()
            .map_or_else(Vec::new, AudioBackend::drain_events);
        if events.is_empty() {
            return;
        }

        let mut needs_refresh = false;
        for event in events {
            match event {
                SessionEvent::Created => needs_refresh = true,
                SessionEvent::Removed { session_id, .. } => {
                    self.sessions.retain(|s| s.id != session_id);
                    self.assignments.remove(&session_id);
                }
                SessionEvent::VolumeChanged {
                    session_id,
                    volume,
                    muted,
                } => {
                    if let Some(s) = self.sessions.iter_mut().find(|s| s.id == session_id) {
                        s.volume = volume;
                        s.muted = muted;
                    }
                }
            }
        }

        if needs_refresh {
            if let Some(audio) = self.audio.as_ref()
                && let Err(err) = audio.sync_session_notifications()
            {
                self.last_error = Some(format!("Notification sync failed: {err}"));
            }
            self.refresh_audio();
        } else {
            let count = group_count(&self.sessions);
            self.audio_status = format!(
                "WASAPI live · {count} app{}",
                if count == 1 { "" } else { "s" }
            );
        }
    }

    fn apply_channel_audio(&mut self, channel_id: ChannelId) {
        let Some(audio) = self.audio.as_ref() else {
            return;
        };
        let Some(state) = self.states.iter().find(|s| s.id == channel_id) else {
            return;
        };

        let (game_gain, chat_gain) = self.chat_mix.gains();
        let mix_gain = match channel_id {
            ChannelId::Game => game_gain,
            ChannelId::Chat => chat_gain,
            _ => 1.0,
        };
        let effective_vol = (state.volume() * mix_gain).clamp(0.0, 1.0);
        let effective_muted = state.muted || mix_gain <= f32::EPSILON;

        for session in &mut self.sessions {
            if self.assignments.get(&session.id).copied() != Some(channel_id) {
                continue;
            }
            if let Err(err) = audio.set_session_volume(&session.id, effective_vol) {
                self.last_error = Some(format!("Volume update failed: {err}"));
            } else {
                session.volume = effective_vol;
            }
            if let Err(err) = audio.set_session_mute(&session.id, effective_muted) {
                self.last_error = Some(format!("Mute update failed: {err}"));
            } else {
                session.muted = effective_muted;
            }
        }
    }

    fn draw_top_bar(&mut self, ctx: &egui::Context) {
        let mut do_refresh = false;
        let accent = accent_color(self.config.accent_rgb);
        let dim = accent_dim(self.config.accent_rgb);

        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::none()
                    .fill(Palette::BG_BAR)
                    .inner_margin(egui::Margin::symmetric(SP_XL, SP_LG))
                    .stroke(egui::Stroke::new(1.0_f32, Palette::BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    draw_logo_mark(ui, accent, 24.0);
                    ui.add_space(SP_SM);
                    ui.label(
                        egui::RichText::new("RUSTMIX")
                            .size(20.0)
                            .strong()
                            .color(accent),
                    );
                    ui.add_space(SP_MD);
                    draw_page_tabs(ui, &mut self.active_page, accent, self.config.accent_rgb);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let settings_stroke = if self.show_settings {
                            accent
                        } else {
                            Palette::BORDER
                        };
                        let settings_fill = if self.show_settings {
                            dim
                        } else {
                            Palette::PANEL_ALT
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Settings")
                                        .size(12.0)
                                        .color(Palette::TEXT),
                                )
                                .fill(settings_fill)
                                .stroke(egui::Stroke::new(1.0_f32, settings_stroke)),
                            )
                            .clicked()
                        {
                            self.show_settings = !self.show_settings;
                        }
                        ui.add_space(SP_SM);
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Refresh")
                                        .size(12.0)
                                        .color(Palette::TEXT),
                                )
                                .fill(Palette::PANEL_ALT)
                                .stroke(egui::Stroke::new(1.0_f32, Palette::BORDER)),
                            )
                            .clicked()
                        {
                            do_refresh = true;
                        }
                        ui.add_space(SP_MD);
                        let status_color = if self.audio_live {
                            accent
                        } else {
                            Palette::DANGER
                        };
                        ui.label(
                            egui::RichText::new(&self.audio_status)
                                .size(11.5)
                                .color(status_color),
                        );
                    });
                });
                if let Some(err) = self.last_error.as_deref() {
                    ui.add_space(SP_SM);
                    ui.label(egui::RichText::new(err).size(11.0).color(Palette::DANGER));
                }
            });

        if do_refresh {
            self.last_error = None;
            self.refresh_audio();
        }
    }

    fn draw_default_device_banner(&mut self, ctx: &egui::Context) {
        if self.default_status.all_configured() {
            return;
        }

        let mut clicked_auto_set = false;
        let banner_h = 40.0_f32;

        egui::TopBottomPanel::top("default_device_banner")
            .exact_height(banner_h)
            .frame(
                egui::Frame::none()
                    .fill(Palette::BG)
                    .inner_margin(egui::Margin::symmetric(SP_LG, SP_SM)),
            )
            .show(ctx, |ui| {
                let row_h = 32.0_f32;
                let (bar_rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), row_h),
                    egui::Sense::hover(),
                );
                let painter = ui.painter_at(bar_rect);

                // Dark banner body
                painter.rect_filled(bar_rect, 4.0, BANNER_BG);

                // Left coral/red square icon badge with white muted-speaker glyph
                let badge_rect = egui::Rect::from_min_size(bar_rect.min, egui::vec2(row_h, row_h));
                painter.rect_filled(
                    badge_rect,
                    egui::Rounding {
                        nw: 4.0,
                        sw: 4.0,
                        ne: 0.0,
                        se: 0.0,
                    },
                    BANNER_BADGE_RED,
                );
                draw_muted_speaker_icon(&painter, badge_rect.center(), 16.0, Palette::TEXT);

                // Banner message + underlined clickable link
                let text_rect = egui::Rect::from_min_max(
                    egui::pos2(badge_rect.right() + SP_LG, bar_rect.top()),
                    egui::pos2(bar_rect.right() - SP_MD, bar_rect.bottom()),
                );
                ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(text_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(
                            egui::RichText::new(
                                "Set RustMix devices as your default audio devices in your Windows sound settings.",
                            )
                            .size(12.5)
                            .color(Palette::TEXT),
                        );

                        let link = ui.add(
                            egui::Label::new(
                                egui::RichText::new("Click to auto set defaults")
                                    .size(12.5)
                                    .underline()
                                    .color(Palette::TEXT),
                            )
                            .sense(egui::Sense::click()),
                        );
                        if link.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if link.clicked() {
                            clicked_auto_set = true;
                        }
                    },
                );
            });

        if let Some(msg) = self.banner_message.as_deref() {
            egui::TopBottomPanel::top("default_device_banner_note")
                .frame(
                    egui::Frame::none()
                        .fill(Palette::BG)
                        .inner_margin(egui::Margin::symmetric(SP_LG, 2.0)),
                )
                .show(ctx, |ui| {
                    ui.label(egui::RichText::new(msg).size(11.0).color(Palette::TEXT_DIM));
                });
        }

        if clicked_auto_set {
            self.try_auto_set_defaults();
        }
    }

    fn try_auto_set_defaults(&mut self) {
        let Some(audio) = self.audio.as_ref() else {
            self.banner_message = Some("Audio backend is not available.".to_string());
            return;
        };

        match audio.set_rustmix_defaults() {
            Ok(status) => {
                self.default_status = status;
                if self.default_status.all_configured() {
                    self.banner_message = None;
                } else {
                    self.banner_message = Some(
                        "Defaults were not verified as RustMix - Game / RustMix - Mic.".to_string(),
                    );
                }
            }
            Err(err) => {
                self.banner_message = Some(format!("Could not set defaults: {err}"));
            }
        }
    }

    fn draw_settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }

        let mut open = self.show_settings;
        let mut new_accent = self.config.accent_rgb;
        let mut changed = false;

        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(300.0)
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-SP_XL, 58.0))
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new("THEME ACCENT")
                        .size(10.5)
                        .strong()
                        .color(Palette::TEXT_DIM),
                );
                ui.add_space(SP_SM);

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(SP_MD, SP_MD);
                    for preset in ACCENT_PRESETS {
                        let is_selected = new_accent == preset.rgb;
                        let color = accent_color(preset.rgb);
                        let stroke = if is_selected {
                            egui::Stroke::new(2.0_f32, Palette::TEXT)
                        } else {
                            egui::Stroke::new(1.0_f32, Palette::BORDER)
                        };
                        let btn = egui::Button::new(
                            egui::RichText::new(preset.name)
                                .size(11.5)
                                .color(Palette::BG)
                                .strong(),
                        )
                        .fill(color)
                        .stroke(stroke);
                        if ui.add(btn).clicked() {
                            new_accent = preset.rgb;
                            changed = true;
                        }
                    }
                });

                ui.add_space(SP_LG);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Custom color:")
                            .size(12.0)
                            .color(Palette::TEXT),
                    );
                    if egui::color_picker::color_edit_button_srgb(ui, &mut new_accent).changed() {
                        changed = true;
                    }
                });

                ui.add_space(SP_MD);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Logo preview:")
                            .size(11.5)
                            .color(Palette::TEXT_DIM),
                    );
                    draw_logo_mark(ui, accent_color(new_accent), 28.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Reset default").clicked() {
                            new_accent = DEFAULT_ACCENT;
                            changed = true;
                        }
                    });
                });
            });

        self.show_settings = open;

        if changed {
            self.config.accent_rgb = new_accent;
            apply_theme(ctx, new_accent);
            if let Err(err) = self.config.save() {
                self.last_error = Some(err);
            }
        }
    }

    fn draw_chatmix_bar(&mut self, ctx: &egui::Context) {
        let mut balance = self.chat_mix.balance();
        let prev_balance = balance;
        let accent = accent_color(self.config.accent_rgb);

        egui::TopBottomPanel::bottom("chatmix_bar")
            .frame(
                egui::Frame::none()
                    .fill(Palette::BG_BAR)
                    .inner_margin(egui::Margin::symmetric(SP_XL, SP_LG))
                    .stroke(egui::Stroke::new(1.0_f32, Palette::BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("CHATMIX")
                            .size(13.0)
                            .strong()
                            .color(accent),
                    );
                    ui.add_space(SP_XL);
                    ui.label(
                        egui::RichText::new("GAME")
                            .size(12.0)
                            .strong()
                            .color(Palette::GAME),
                    );
                    ui.add_space(SP_MD);

                    let slider_width = (ui.available_width() - 250.0).max(160.0);
                    let _ = draw_chatmix_slider(ui, &mut balance, accent, slider_width);

                    ui.add_space(SP_MD);
                    ui.label(
                        egui::RichText::new("CHAT")
                            .size(12.0)
                            .strong()
                            .color(Palette::CHAT),
                    );
                    ui.add_space(SP_XL);

                    // Compute gains after the slider updates balance so percentages stay in sync.
                    self.chat_mix = ChatMix::new(balance);
                    let (game_gain, chat_gain) = self.chat_mix.gains();
                    let game_pct = percent(game_gain);
                    let chat_pct = percent(chat_gain);
                    ui.label(
                        egui::RichText::new(format!("Game {game_pct}%  |  Chat {chat_pct}%"))
                            .size(12.0)
                            .color(Palette::TEXT_DIM),
                    );
                });
            });

        if (balance - prev_balance).abs() > f32::EPSILON {
            self.apply_channel_audio(ChannelId::Game);
            self.apply_channel_audio(ChannelId::Chat);
        }
    }

    fn hovered_drop_target(&self, pointer_pos: Option<egui::Pos2>) -> Option<ChannelId> {
        let drag = self.dragging_app.as_ref()?;
        let pos = pointer_pos?;
        self.channels.iter().find_map(|ch| {
            let rect = self.card_rects.get(&ch.id)?;
            (ch.kind == ChannelKind::Playback && ch.id != drag.source_channel && rect.contains(pos))
                .then_some(ch.id)
        })
    }

    fn flash_alpha_for(&self, channel_id: ChannelId, now: f64) -> Option<f32> {
        let (id, start) = self.drop_flash?;
        let elapsed = now - start;
        if id != channel_id || !(0.0..0.35).contains(&elapsed) {
            return None;
        }
        #[allow(clippy::cast_possible_truncation)]
        let alpha = (1.0 - elapsed / 0.35) as f32;
        Some(alpha)
    }

    fn draw_mixer_columns(&mut self, ctx: &egui::Context) {
        let mut dirty_channels: Vec<ChannelId> = Vec::new();
        let mut reassignments: Vec<(String, Vec<String>, ChannelId)> = Vec::new();
        let mut started_drag: Option<DragPayload> = None;
        let theme_accent = accent_color(self.config.accent_rgb);

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.dragging_app = None;
        }
        let pointer_pos = ctx.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.hover_pos()));
        let pointer_released = ctx.input(|i| i.pointer.any_released());
        let now = ctx.input(|i| i.time);
        if self.dragging_app.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let hovered_drop_channel = self.hovered_drop_target(pointer_pos);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(Palette::BG)
                    .inner_margin(egui::Margin::same(SP_LG)),
            )
            .show(ctx, |ui| {
                let count = self.channels.len().max(1);
                let gap = SP_MD;
                #[allow(clippy::cast_precision_loss)]
                let total_gaps = gap * (count - 1) as f32;
                let avail_w = ui.available_width();
                let avail_h = ui.available_height();
                #[allow(clippy::cast_precision_loss)]
                let col_width = (avail_w - total_gaps) / count as f32;

                // Open, borderless equal-width columns separated only by subtle hairlines.
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(gap, 0.0);

                    let total_channels = self.channels.len();
                    for idx in 0..total_channels {
                        let channel_id = self.channels[idx].id;
                        let flash_alpha = self.flash_alpha_for(channel_id, now);
                        let channel = &self.channels[idx];
                        let state = &mut self.states[idx];
                        let selected_device = self.selected_devices.get_mut(&channel.id);
                        let assigned_sessions: Vec<&AudioSession> = self
                            .sessions
                            .iter()
                            .filter(|s| self.assignments.get(&s.id) == Some(&channel.id))
                            .collect();
                        let groups = group_sessions(&assigned_sessions);
                        let is_hovered_target = hovered_drop_channel == Some(channel.id);
                        let dragged_key = self.dragging_app.as_ref().map(|d| d.key.as_str());

                        let (change, card_rect) = draw_channel_strip(
                            ui,
                            channel,
                            state,
                            &self.devices,
                            selected_device,
                            &groups,
                            &self.channels,
                            theme_accent,
                            col_width,
                            avail_h,
                            is_hovered_target,
                            dragged_key,
                            flash_alpha,
                        );
                        self.card_rects.insert(channel.id, card_rect);

                        // Subtle vertical hairline divider between sibling columns.
                        if idx + 1 < total_channels {
                            draw_column_divider(ui, card_rect, gap);
                        }

                        if change.audio_dirty {
                            dirty_channels.push(channel.id);
                        }
                        if let Some(move_req) = change.reassign {
                            reassignments.push(move_req);
                        }
                        if let Some(drag) = change.started_drag {
                            started_drag = Some(drag);
                        }
                    }
                });
            });

        if let Some(drag) = started_drag {
            self.dragging_app = Some(drag);
        }
        if pointer_released
            && let (Some(drag), Some(target_id)) = (&self.dragging_app, hovered_drop_channel)
        {
            reassignments.push((drag.key.clone(), drag.session_ids.clone(), target_id));
            self.drop_flash = Some((target_id, now));
        }
        self.draw_drag_ghost(ctx, pointer_pos, theme_accent);
        if pointer_released {
            self.dragging_app = None;
        }
        if self.drop_flash.is_some_and(|(_, t)| now - t >= 0.35) {
            self.drop_flash = None;
        }
        if self.dragging_app.is_some() || self.drop_flash.is_some() {
            ctx.request_repaint();
        }
        self.apply_reassignments(reassignments, &mut dirty_channels);
    }

    fn draw_drag_ghost(
        &self,
        ctx: &egui::Context,
        pointer_pos: Option<egui::Pos2>,
        accent: egui::Color32,
    ) {
        if let (Some(drag), Some(pos)) = (&self.dragging_app, pointer_pos) {
            let chip_color = session_chip_color(&drag.key);
            let initial = drag
                .label
                .chars()
                .next()
                .map_or_else(|| "?".to_string(), |c| c.to_uppercase().to_string());
            let ghost_pos = pos + egui::vec2(10.0, -14.0);

            egui::Area::new(egui::Id::new("drag_app_ghost"))
                .order(egui::Order::Tooltip)
                .fixed_pos(ghost_pos)
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(Palette::PANEL_ALT)
                        .stroke(egui::Stroke::new(1.5_f32, accent))
                        .rounding(egui::Rounding::same(8.0))
                        .shadow(egui::epaint::Shadow {
                            offset: egui::vec2(0.0, 4.0),
                            blur: 10.0,
                            spread: 0.0,
                            color: egui::Color32::from_black_alpha(120),
                        })
                        .inner_margin(egui::Margin::symmetric(SP_MD, 6.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (badge_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(18.0, 18.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(badge_rect, 4.0, chip_color);
                                ui.painter().text(
                                    badge_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    initial,
                                    egui::FontId::proportional(10.5),
                                    Palette::BG,
                                );
                                ui.label(
                                    egui::RichText::new(&drag.label)
                                        .size(12.5)
                                        .strong()
                                        .color(Palette::TEXT),
                                );
                            });
                        });
                });
        }
    }

    fn apply_reassignments(
        &mut self,
        reassignments: Vec<(String, Vec<String>, ChannelId)>,
        dirty_channels: &mut Vec<ChannelId>,
    ) {
        let mut config_dirty = false;
        for (app_key, session_ids, target_channel) in reassignments {
            for session_id in session_ids {
                self.assignments.insert(session_id, target_channel);
            }
            self.config.assignments.insert(app_key, target_channel);
            config_dirty = true;
            dirty_channels.push(target_channel);
        }
        if config_dirty && let Err(err) = self.config.save() {
            self.last_error = Some(err);
        }

        dirty_channels.sort_by_key(|id| *id as u8);
        dirty_channels.dedup();
        let to_apply = std::mem::take(dirty_channels);
        for ch_id in to_apply {
            self.apply_channel_audio(ch_id);
        }
    }
}

impl eframe::App for RustMixApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        self.poll_events();
        self.poll_live_sessions(now);
        self.draw_top_bar(ctx);
        self.draw_default_device_banner(ctx);
        match self.active_page {
            AppPage::Mixer => {
                self.draw_chatmix_bar(ctx);
                self.draw_mixer_columns(ctx);
            }
            AppPage::Channel(channel_id) => {
                let accent = accent_color(self.config.accent_rgb);
                let mut pages_dirty = false;
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::none()
                            .fill(Palette::BG)
                            .inner_margin(egui::Margin::symmetric(SP_XL, SP_LG)),
                    )
                    .show(ctx, |ui| {
                        pages_dirty =
                            draw_channel_page(ui, channel_id, &mut self.config.pages, accent);
                    });
                if pages_dirty && let Err(err) = self.config.save() {
                    self.last_error = Some(err);
                }
            }
        }
        self.draw_settings_window(ctx);

        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

#[derive(Default)]
struct StripChange {
    audio_dirty: bool,
    reassign: Option<(String, Vec<String>, ChannelId)>,
    started_drag: Option<DragPayload>,
}

fn draw_column_divider(ui: &egui::Ui, card_rect: egui::Rect, gap: f32) {
    let div_x = gap.mul_add(0.5, card_rect.right());
    let line_top = card_rect.top() + SP_LG;
    let line_bottom = card_rect.bottom() - SP_LG;
    ui.painter().line_segment(
        [egui::pos2(div_x, line_top), egui::pos2(div_x, line_bottom)],
        egui::Stroke::new(1.0_f32, Palette::BORDER.linear_multiply(0.5)),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_channel_strip(
    ui: &mut egui::Ui,
    channel: &Channel,
    state: &mut ChannelState,
    devices: &[AudioDevice],
    selected_device: Option<&mut String>,
    groups: &[AppGroup],
    all_channels: &[Channel],
    theme_accent: egui::Color32,
    col_width: f32,
    avail_height: f32,
    is_hovered_target: bool,
    dragged_key: Option<&str>,
    flash_alpha: Option<f32>,
) -> (StripChange, egui::Rect) {
    let mut change = StripChange::default();
    let accent = channel_accent(channel.id);
    let inner_pad = SP_LG;
    let inner_width = inner_pad.mul_add(-2.0, col_width).max(120.0);
    // Lock every card to the exact same height; excess apps scroll inside the apps well.
    let card_height = (avail_height - 2.0).max(460.0);
    let content_height = inner_pad.mul_add(-2.0, card_height);
    let apps_height = 136.0_f32.min((content_height * 0.28).max(96.0));
    let header_and_controls_est = 166.0_f32;
    let fader_height = (content_height - apps_height - header_and_controls_est).clamp(140.0, 320.0);

    // Open Sonar-style surface: sit directly on the background; only hover/drag shows a surface.
    let (border_stroke, card_fill) = if is_hovered_target {
        (
            egui::Stroke::new(1.5_f32, theme_accent),
            theme_accent.linear_multiply(0.07),
        )
    } else if let Some(alpha) = flash_alpha {
        (
            egui::Stroke::new(1.5_f32, theme_accent.linear_multiply(alpha)),
            theme_accent.linear_multiply(0.10 * alpha),
        )
    } else {
        (egui::Stroke::NONE, egui::Color32::TRANSPARENT)
    };

    let frame = egui::Frame::none()
        .fill(card_fill)
        .stroke(border_stroke)
        .rounding(egui::Rounding::same(8.0))
        .inner_margin(egui::Margin::same(inner_pad));

    let resp = frame.show(ui, |ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(inner_width, content_height),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                ui.set_width(inner_width);
                ui.set_min_height(content_height);
                ui.set_max_height(content_height);

                draw_strip_header(ui, channel, state.muted, accent);
                ui.add_space(SP_MD);

                draw_device_selector(ui, channel, devices, selected_device, inner_width);
                ui.add_space(SP_MD);

                draw_preset_selector(ui, channel, inner_width);
                ui.add_space(SP_LG);

                if draw_custom_fader(ui, state, theme_accent, inner_width, fader_height) {
                    change.audio_dirty = true;
                }
                ui.add_space(SP_MD);

                if draw_volume_and_mute(ui, state) {
                    change.audio_dirty = true;
                }
                ui.add_space(SP_MD);

                ui.separator();
                ui.add_space(SP_SM);
                let (reassign, drag) =
                    draw_assigned_apps(ui, channel, groups, all_channels, apps_height, dragged_key);
                change.reassign = reassign;
                change.started_drag = drag;
            },
        );
    });

    (change, resp.response.rect)
}

fn draw_strip_header(ui: &mut egui::Ui, channel: &Channel, muted: bool, accent: egui::Color32) {
    ui.horizontal(|ui| {
        let role = match channel.kind {
            ChannelKind::Playback => "PLAYBACK",
            ChannelKind::Capture => "CAPTURE",
        };
        ui.label(egui::RichText::new(role).size(10.0).strong().color(accent));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let dot_color = if muted { Palette::MUTED } else { accent };
            let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.0, dot_color);
        });
    });
    ui.label(
        egui::RichText::new(&channel.label)
            .size(16.0)
            .strong()
            .color(Palette::TEXT),
    );
}

fn draw_device_selector(
    ui: &mut egui::Ui,
    channel: &Channel,
    devices: &[AudioDevice],
    selected_device: Option<&mut String>,
    width: f32,
) {
    ui.label(
        egui::RichText::new("DEVICE")
            .size(10.0)
            .color(Palette::TEXT_DIM),
    );
    let current_id = selected_device.as_deref().map(String::as_str);
    let selected_name = current_id
        .and_then(|id| devices.iter().find(|d| d.id == id))
        .map_or("No devices", |d| d.name.as_str());

    // Scale visible text with the column width so names stay readable without hard clipping.
    let display = compact_device_name(selected_name);
    let combo = egui::ComboBox::from_id_salt(("device", channel.id))
        .selected_text(display)
        .width(width)
        .wrap_mode(egui::TextWrapMode::Truncate)
        .show_ui(ui, |ui| {
            if let Some(selected) = selected_device {
                for device in devices {
                    let label = if device.is_default {
                        format!("{} (default)", device.name)
                    } else {
                        device.name.clone()
                    };
                    if ui.selectable_label(*selected == device.id, label).clicked() {
                        selected.clone_from(&device.id);
                    }
                }
            }
        });
    combo.response.on_hover_text(selected_name);
}

fn draw_preset_selector(ui: &mut egui::Ui, channel: &Channel, width: f32) {
    ui.label(
        egui::RichText::new("PRESET")
            .size(10.0)
            .color(Palette::TEXT_DIM),
    );
    egui::ComboBox::from_id_salt(("preset", channel.id))
        .selected_text(DEFAULT_PRESET)
        .width(width)
        .show_ui(ui, |ui| {
            let _ = ui.selectable_label(true, DEFAULT_PRESET);
        });
}

/// Custom-drawn vertical fader with hover/pressed feedback, accent fill, and tick marks.
fn draw_custom_fader(
    ui: &mut egui::Ui,
    state: &mut ChannelState,
    accent: egui::Color32,
    width: f32,
    height: f32,
) -> bool {
    let mut changed = false;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click_and_drag());

    let track_top = rect.top() + 10.0;
    let track_bottom = rect.bottom() - 10.0;
    let track_h = (track_bottom - track_top).max(1.0);
    let cx = rect.center().x;

    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let norm = 1.0 - ((pos.y - track_top) / track_h).clamp(0.0, 1.0);
            state.set_volume(norm);
            changed = true;
        }
    } else if response.double_clicked() {
        state.set_volume(1.0);
        changed = true;
    }

    let painter = ui.painter_at(rect);
    let active_accent = if state.muted { Palette::MUTED } else { accent };
    let is_hot = response.hovered() || response.dragged();

    // Subtle dB/percentage tick marks on both sides of the track.
    for i in 0..=4 {
        #[allow(clippy::cast_precision_loss)]
        let frac = i as f32 / 4.0;
        let y = track_h.mul_add(-frac, track_bottom);
        let tick_len = if i % 2 == 0 { 10.0 } else { 6.0 };
        let tick_color = Palette::BORDER;
        painter.line_segment(
            [
                egui::pos2(cx - 14.0 - tick_len, y),
                egui::pos2(cx - 14.0, y),
            ],
            egui::Stroke::new(1.0_f32, tick_color),
        );
        painter.line_segment(
            [
                egui::pos2(cx + 14.0, y),
                egui::pos2(cx + 14.0 + tick_len, y),
            ],
            egui::Stroke::new(1.0_f32, tick_color),
        );
    }

    // Track rail
    let track_w = 8.0_f32;
    let track_rect = egui::Rect::from_min_max(
        egui::pos2(track_w.mul_add(-0.5, cx), track_top),
        egui::pos2(track_w.mul_add(0.5, cx), track_bottom),
    );
    painter.rect_filled(track_rect, 4.0, Palette::METER_BG);
    painter.rect_stroke(track_rect, 4.0, egui::Stroke::new(1.0_f32, Palette::BORDER));

    // Accent fill from bottom up to thumb
    let vol = state.volume().clamp(0.0, 1.0);
    let thumb_y = track_h.mul_add(-vol, track_bottom);
    if vol > 0.0 {
        let fill_rect = egui::Rect::from_min_max(
            egui::pos2(track_rect.left() + 1.0, thumb_y),
            egui::pos2(track_rect.right() - 1.0, track_bottom - 1.0),
        );
        painter.rect_filled(fill_rect, 3.0, active_accent);
    }

    // Hover/drag halo ring + crisp fader cap
    let cap_size = if is_hot {
        egui::vec2(26.0, 14.0)
    } else {
        egui::vec2(24.0, 12.0)
    };
    let cap_rect = egui::Rect::from_center_size(egui::pos2(cx, thumb_y), cap_size);
    if is_hot {
        painter.rect_filled(
            cap_rect.expand(3.0),
            6.0,
            active_accent.linear_multiply(0.28),
        );
    }
    painter.rect_filled(cap_rect, 4.0, Palette::TEXT);
    painter.rect_stroke(cap_rect, 4.0, egui::Stroke::new(1.5_f32, active_accent));
    // Center grip line on cap
    painter.line_segment(
        [
            egui::pos2(cap_rect.left() + 5.0, thumb_y),
            egui::pos2(cap_rect.right() - 5.0, thumb_y),
        ],
        egui::Stroke::new(1.2_f32, Palette::BG),
    );

    changed
}

/// Custom-drawn horizontal `ChatMix` slider spanning the full distance between GAME and CHAT.
fn draw_chatmix_slider(
    ui: &mut egui::Ui,
    balance: &mut f32,
    accent: egui::Color32,
    width: f32,
) -> bool {
    let mut changed = false;
    let height = 22.0_f32;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click_and_drag());

    let left = rect.left() + 8.0;
    let right = rect.right() - 8.0;
    let span = (right - left).max(1.0);
    let cy = rect.center().y;

    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let norm = ((pos.x - left) / span).clamp(0.0, 1.0);
            *balance = norm.mul_add(2.0, -1.0);
            changed = true;
        }
    } else if response.double_clicked() {
        *balance = 0.0;
        changed = true;
    }

    let painter = ui.painter_at(rect);
    let is_hot = response.hovered() || response.dragged();

    let track_rect =
        egui::Rect::from_min_max(egui::pos2(left, cy - 3.0), egui::pos2(right, cy + 3.0));
    painter.rect_filled(track_rect, 3.0, Palette::METER_BG);
    painter.rect_stroke(track_rect, 3.0, egui::Stroke::new(1.0_f32, Palette::BORDER));

    // Center detent tick
    let mid_x = span.mul_add(0.5, left);
    painter.line_segment(
        [egui::pos2(mid_x, cy - 8.0), egui::pos2(mid_x, cy + 8.0)],
        egui::Stroke::new(1.0_f32, Palette::BORDER),
    );

    let thumb_x = span.mul_add(f32::midpoint(*balance, 1.0), left);
    let (fill_l, fill_r) = if thumb_x >= mid_x {
        (mid_x, thumb_x)
    } else {
        (thumb_x, mid_x)
    };
    if fill_r - fill_l > 0.5 {
        let fill_rect =
            egui::Rect::from_min_max(egui::pos2(fill_l, cy - 2.0), egui::pos2(fill_r, cy + 2.0));
        painter.rect_filled(fill_rect, 2.0, accent);
    }

    let radius = if is_hot { 8.0 } else { 7.0 };
    if is_hot {
        painter.circle_filled(
            egui::pos2(thumb_x, cy),
            radius + 3.0,
            accent.linear_multiply(0.28),
        );
    }
    painter.circle_filled(egui::pos2(thumb_x, cy), radius, Palette::TEXT);
    painter.circle_stroke(
        egui::pos2(thumb_x, cy),
        radius,
        egui::Stroke::new(1.5_f32, accent),
    );

    changed
}

fn draw_volume_and_mute(ui: &mut egui::Ui, state: &mut ChannelState) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let pct = format!("{}%", percent(state.volume()));
        ui.label(
            egui::RichText::new(pct)
                .size(18.0)
                .strong()
                .color(if state.muted {
                    Palette::TEXT_DIM
                } else {
                    Palette::TEXT
                }),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mute_text = if state.muted { "MUTED" } else { "MUTE" };
            let mute_color = if state.muted {
                Palette::DANGER
            } else {
                Palette::TEXT_DIM
            };
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(mute_text)
                            .size(11.0)
                            .strong()
                            .color(mute_color),
                    )
                    .fill(Palette::PANEL_ALT)
                    .stroke(egui::Stroke::new(1.0_f32, mute_color)),
                )
                .clicked()
            {
                state.muted = !state.muted;
                changed = true;
            }
        });
    });
    changed
}

type AssignedAppsResult = (
    Option<(String, Vec<String>, ChannelId)>,
    Option<DragPayload>,
);

fn draw_assigned_apps(
    ui: &mut egui::Ui,
    channel: &Channel,
    groups: &[AppGroup],
    all_channels: &[Channel],
    apps_height: f32,
    dragged_key: Option<&str>,
) -> AssignedAppsResult {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("ASSIGNED APPS")
                .size(10.0)
                .color(Palette::TEXT_DIM),
        );
        if !groups.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(groups.len().to_string())
                        .size(10.0)
                        .color(Palette::TEXT_DIM),
                );
            });
        }
    });
    ui.add_space(SP_SM);

    let mut reassign: Option<(String, Vec<String>, ChannelId)> = None;
    let mut started_drag: Option<DragPayload> = None;
    // Borderless assigned-apps region with internal scroll so columns breathe.
    let well_h = (apps_height - 20.0).max(64.0);
    egui::ScrollArea::vertical()
        .id_salt(("apps_scroll", channel.id))
        .max_height(well_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if groups.is_empty() {
                let msg = match channel.kind {
                    ChannelKind::Capture => "No active capture input",
                    ChannelKind::Playback => "Drop an app here",
                };
                ui.vertical_centered(|ui| {
                    ui.add_space((well_h - 18.0).max(0.0) * 0.5);
                    ui.label(
                        egui::RichText::new(msg)
                            .size(11.0)
                            .italics()
                            .color(Palette::TEXT_DIM.linear_multiply(0.7)),
                    );
                });
                return;
            }

            ui.spacing_mut().item_spacing.y = SP_SM;
            for group in groups {
                let is_being_dragged = dragged_key == Some(group.key.as_str());
                let (target, dragged) =
                    draw_app_group_row(ui, channel.id, group, all_channels, is_being_dragged);
                if let Some(target_ch) = target {
                    reassign = Some((group.key.clone(), group.session_ids.clone(), target_ch));
                }
                if dragged {
                    started_drag = Some(DragPayload {
                        key: group.key.clone(),
                        label: group.label.clone(),
                        session_ids: group.session_ids.clone(),
                        source_channel: channel.id,
                    });
                }
            }
        });

    (reassign, started_drag)
}

fn draw_app_group_row(
    ui: &mut egui::Ui,
    current_channel: ChannelId,
    group: &AppGroup,
    all_channels: &[Channel],
    is_being_dragged: bool,
) -> (Option<ChannelId>, bool) {
    let mut target_channel = None;
    let mut drag_started = false;
    let alpha = if is_being_dragged { 0.35 } else { 1.0 };

    ui.horizontal(|ui| {
        // Rounded initial badge (replaces plain square until Win32 .exe icon extraction lands in rustmix-audio).
        let chip_color = session_chip_color(&group.key).linear_multiply(alpha);
        let (badge_rect, badge_resp) =
            ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::click_and_drag());
        ui.painter().rect_filled(badge_rect, 4.0, chip_color);
        let initial = group
            .label
            .chars()
            .next()
            .map_or_else(|| "?".to_string(), |c| c.to_uppercase().to_string());
        ui.painter().text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            initial,
            egui::FontId::proportional(10.0),
            Palette::BG.linear_multiply(alpha),
        );

        let label_text = if group.session_ids.len() > 1 {
            format!("{} ×{}", group.label, group.session_ids.len())
        } else {
            group.label.clone()
        };

        let resp = ui.add(
            egui::Label::new(
                egui::RichText::new(label_text)
                    .size(11.5)
                    .color(Palette::TEXT.linear_multiply(alpha)),
            )
            .truncate()
            .sense(egui::Sense::click_and_drag()),
        );
        if resp.drag_started() || badge_resp.drag_started() {
            drag_started = true;
        }
        if !is_being_dragged && (resp.hovered() || badge_resp.hovered()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        resp.on_hover_text(format!(
            "{}\nDrag onto another channel or click arrow\nSessions: {}\nPIDs: {}\nVolume: {}%{}",
            group.label,
            group.session_ids.len(),
            group
                .pids
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            percent(group.volume),
            if group.muted { " (muted)" } else { "" }
        ));

        // Vector-drawn downward triangle button (never renders as a missing-glyph box).
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let popup_id = ui.make_persistent_id(("reassign_menu", current_channel, &group.key));
            let (btn_rect, btn_resp) =
                ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
            if btn_resp.hovered() {
                ui.painter().rect_filled(btn_rect, 3.0, Palette::PANEL_ALT);
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let c = btn_rect.center();
            let arrow_color = if btn_resp.hovered() {
                Palette::TEXT
            } else {
                Palette::TEXT_DIM
            };
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(c.x - 4.0, c.y - 2.0),
                    egui::pos2(c.x + 4.0, c.y - 2.0),
                    egui::pos2(c.x, c.y + 3.0),
                ],
                arrow_color,
                egui::Stroke::NONE,
            ));
            if btn_resp.clicked() {
                ui.memory_mut(|mem| mem.toggle_popup(popup_id));
            }
            egui::popup::popup_below_widget(
                ui,
                popup_id,
                &btn_resp,
                egui::PopupCloseBehavior::CloseOnClick,
                |ui| {
                    ui.set_min_width(96.0);
                    for target in all_channels {
                        if target.id == current_channel || target.kind != ChannelKind::Playback {
                            continue;
                        }
                        if ui.button(&target.label).clicked() {
                            target_channel = Some(target.id);
                        }
                    }
                },
            );
        });
    });
    (target_channel, drag_started)
}

/// Cleans raw Windows resource strings and strips `.exe` extensions for readable app labels.
fn friendly_session_name(session: &AudioSession) -> String {
    let cleaned = clean_display_name(&session.display_name);
    if !cleaned.is_empty() {
        return cleaned.replace('.', " ");
    }

    if !session.app_path.trim().is_empty()
        && let Some(file_name) = Path::new(&session.app_path).file_name()
    {
        let raw = file_name.to_string_lossy();
        let cleaned_file = clean_display_name(&raw);
        if !cleaned_file.is_empty() {
            return cleaned_file.replace('.', " ");
        }
    }

    format!("PID {}", session.pid)
}

/// Produces a concise device label for narrow columns; full name stays in hover tooltip & menu.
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

/// Returns `true` for virtual endpoints exposed by `RustMix` itself.
fn is_rustmix_virtual_device(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("rustmix - ")
}

/// Hides Windows system processes and `RustMix` itself from the mixer's app list.
fn is_hidden_session(session: &AudioSession) -> bool {
    if session.pid == std::process::id() {
        return true;
    }
    let name = session.display_name.trim().to_ascii_lowercase();
    let path = session.app_path.to_ascii_lowercase();
    if name == "rustmix" || name == "rustmix.exe" || path.ends_with("rustmix.exe") {
        return true;
    }
    is_system_session(session.pid, &session.app_path, &session.display_name)
}

/// Groups multiple WASAPI sessions belonging to the same app (e.g. `Discord ×2`), skipping hidden processes.
fn group_sessions(sessions: &[&AudioSession]) -> Vec<AppGroup> {
    let mut map: BTreeMap<String, AppGroup> = BTreeMap::new();
    for session in sessions {
        if is_hidden_session(session) {
            continue;
        }
        let label = friendly_session_name(session);
        let key = label.to_lowercase();
        let entry = map.entry(key.clone()).or_insert_with(|| AppGroup {
            key,
            label,
            session_ids: Vec::new(),
            pids: Vec::new(),
            volume: session.volume,
            muted: session.muted,
        });
        entry.session_ids.push(session.id.clone());
        if !entry.pids.contains(&session.pid) {
            entry.pids.push(session.pid);
        }
    }
    map.into_values().collect()
}

fn group_count(sessions: &[AudioSession]) -> usize {
    let refs: Vec<&AudioSession> = sessions.iter().collect();
    group_sessions(&refs).len()
}

/// Vector-drawn white muted-speaker icon for the default-device banner badge.
fn draw_muted_speaker_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    color: egui::Color32,
) {
    let half = size * 0.5;
    let body = [
        egui::pos2(size.mul_add(-0.42, center.x), size.mul_add(-0.18, center.y)),
        egui::pos2(size.mul_add(-0.14, center.x), size.mul_add(-0.18, center.y)),
        egui::pos2(size.mul_add(0.14, center.x), size.mul_add(-0.42, center.y)),
        egui::pos2(size.mul_add(0.14, center.x), size.mul_add(0.42, center.y)),
        egui::pos2(size.mul_add(-0.14, center.x), size.mul_add(0.18, center.y)),
        egui::pos2(size.mul_add(-0.42, center.x), size.mul_add(0.18, center.y)),
    ];
    painter.add(egui::Shape::convex_polygon(
        body.to_vec(),
        color,
        egui::Stroke::NONE,
    ));
    painter.line_segment(
        [
            egui::pos2(half.mul_add(-0.85, center.x), half.mul_add(-0.85, center.y)),
            egui::pos2(half.mul_add(0.85, center.x), half.mul_add(0.85, center.y)),
        ],
        egui::Stroke::new(2.0_f32, color),
    );
}

/// Simple heuristic to place newly discovered WASAPI sessions into a useful default channel.
fn classify_session(session: &AudioSession) -> ChannelId {
    if let Some(ch) = session.channel {
        return ch;
    }
    let hay = format!("{} {}", friendly_session_name(session), session.app_path).to_lowercase();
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

fn percent(val: f32) -> i32 {
    #[allow(clippy::cast_possible_truncation)]
    let out = (val.clamp(0.0, 1.0) * 100.0).round() as i32;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_session(id: &str, name: &str, pid: u32) -> AudioSession {
        AudioSession {
            id: id.to_string(),
            pid,
            app_path: String::new(),
            display_name: name.to_string(),
            volume: 1.0,
            muted: false,
            channel: None,
        }
    }

    #[test]
    fn percent_clamps_and_rounds() {
        assert_eq!(percent(-0.2), 0);
        assert_eq!(percent(0.504), 50);
        assert_eq!(percent(1.4), 100);
    }

    #[test]
    fn friendly_name_falls_back_to_pid_for_resource_strings() {
        let s = mk_session("sys", r"@%SystemRoot%\System32\AudioSrv.Dll,-202", 42);
        assert_eq!(friendly_session_name(&s), "PID 42");
    }

    #[test]
    fn group_sessions_merges_duplicates_and_filters_system() {
        let s1 = mk_session("a", "Discord.exe", 10);
        let s2 = mk_session("b", "Discord.exe", 11);
        let s3 = mk_session("c", "audiodg.exe", 12);
        let s4 = mk_session("d", "Flow.Launcher.exe", 13);
        let refs = [&s1, &s2, &s3, &s4];
        let groups = group_sessions(&refs);
        assert_eq!(groups.len(), 2);
        let discord = groups.iter().find(|g| g.label == "Discord").unwrap();
        assert_eq!(discord.session_ids.len(), 2);
        assert!(groups.iter().any(|g| g.label == "Flow Launcher"));
    }

    #[test]
    fn compact_device_name_strips_adapter_parenthetical() {
        assert_eq!(
            compact_device_name("Gaming (SteelSeries Sonar Virtual Audio Device)"),
            "Gaming"
        );
        assert_eq!(
            compact_device_name("Speakers (HyperX Cloud II)"),
            "HyperX Cloud II"
        );
    }

    #[test]
    fn classify_session_assigns_expected_buckets() {
        assert_eq!(
            classify_session(&mk_session("1", "Discord", 1)),
            ChannelId::Chat
        );
        assert_eq!(
            classify_session(&mk_session("2", "Spotify", 2)),
            ChannelId::Media
        );
        assert_eq!(
            classify_session(&mk_session("3", "SomeGame.exe", 3)),
            ChannelId::Game
        );
    }
}
