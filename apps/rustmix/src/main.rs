mod theme;

use std::collections::HashMap;
use std::time::Duration;

use eframe::egui;
use rustmix_audio::{AudioBackend, AudioDevice, AudioSession, SessionEvent, WasapiThread};
use rustmix_core::{Channel, ChannelId, ChannelKind, ChannelState, ChatMix};
use theme::{
    ACCENT_PRESETS, DEFAULT_ACCENT, Palette, UiConfig, accent_color, accent_dim, apply_theme,
    channel_accent, draw_logo_mark, load_app_icon, session_chip_color,
};

const PRESET_PLACEHOLDER: &str = "Flat (DSP pending)";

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
    chat_mix: ChatMix,
    config: UiConfig,
    show_settings: bool,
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
            chat_mix: ChatMix::default(),
            config,
            show_settings: false,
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
                if let Some(default_dev) = devices.iter().find(|d| d.is_default) {
                    for ch in &self.channels {
                        self.selected_devices
                            .entry(ch.id)
                            .or_insert_with(|| default_dev.id.clone());
                    }
                }
                self.devices = devices;
            }
            Err(err) => {
                self.last_error = Some(format!("Device scan failed: {err}"));
            }
        }

        let mut newly_assigned: Vec<ChannelId> = Vec::new();
        match audio.list_sessions() {
            Ok(sessions) => {
                for session in &sessions {
                    if !self.assignments.contains_key(&session.id) {
                        let ch = classify_session(session);
                        self.assignments.insert(session.id.clone(), ch);
                        newly_assigned.push(ch);
                    }
                }
                let count = sessions.len();
                self.sessions = sessions;
                self.audio_status = format!(
                    "WASAPI live · {count} session{}",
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
            let count = self.sessions.len();
            self.audio_status = format!(
                "WASAPI live · {count} session{}",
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
                    .inner_margin(egui::Margin::symmetric(18.0, 11.0))
                    .stroke(egui::Stroke::new(1.0_f32, Palette::BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    draw_logo_mark(ui, accent, 24.0);
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("RUSTMIX")
                            .size(20.0)
                            .strong()
                            .color(accent),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new("Every app. Its own channel.")
                            .size(12.5)
                            .color(Palette::TEXT_DIM),
                    );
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
                        ui.add_space(6.0);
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
                        ui.add_space(10.0);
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
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(err).size(11.0).color(Palette::DANGER));
                }
            });

        if do_refresh {
            self.last_error = None;
            self.refresh_audio();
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
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-18.0, 58.0))
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new("THEME ACCENT")
                        .size(10.5)
                        .strong()
                        .color(Palette::TEXT_DIM),
                );
                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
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

                ui.add_space(10.0);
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

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Preview:")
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
                    .inner_margin(egui::Margin::symmetric(18.0, 12.0))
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
                    ui.add_space(16.0);
                    ui.label(
                        egui::RichText::new("GAME")
                            .size(12.0)
                            .strong()
                            .color(Palette::GAME),
                    );
                    ui.add_space(6.0);

                    let slider_width = (ui.available_width() - 250.0).clamp(180.0, 560.0);
                    ui.spacing_mut().slider_width = slider_width;
                    let slider = egui::Slider::new(&mut balance, -1.0..=1.0)
                        .show_value(false)
                        .trailing_fill(true);
                    ui.add_sized([slider_width, 22.0], slider);

                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("CHAT")
                            .size(12.0)
                            .strong()
                            .color(Palette::CHAT),
                    );
                    ui.add_space(16.0);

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

    fn draw_mixer_columns(&mut self, ctx: &egui::Context) {
        let mut dirty_channels: Vec<ChannelId> = Vec::new();
        let mut reassignments: Vec<(String, ChannelId)> = Vec::new();

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(Palette::BG)
                    .inner_margin(egui::Margin::same(14.0)),
            )
            .show(ctx, |ui| {
                let count = self.channels.len().max(1);
                let gap = 10.0_f32;
                #[allow(clippy::cast_precision_loss)]
                let total_gaps = gap * (count - 1) as f32;
                let avail_w = ui.available_width();
                let avail_h = ui.available_height();
                #[allow(clippy::cast_precision_loss)]
                let col_width = ((avail_w - total_gaps) / count as f32).max(176.0);

                egui::ScrollArea::horizontal()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(gap, 0.0);

                            for idx in 0..self.channels.len() {
                                let channel = &self.channels[idx];
                                let state = &mut self.states[idx];
                                let selected_device = self.selected_devices.get_mut(&channel.id);
                                let assigned: Vec<&AudioSession> = self
                                    .sessions
                                    .iter()
                                    .filter(|s| self.assignments.get(&s.id) == Some(&channel.id))
                                    .collect();

                                let change = draw_channel_strip(
                                    ui,
                                    channel,
                                    state,
                                    &self.devices,
                                    selected_device,
                                    &assigned,
                                    &self.channels,
                                    accent_color(self.config.accent_rgb),
                                    col_width,
                                    avail_h,
                                );

                                if change.audio_dirty {
                                    dirty_channels.push(channel.id);
                                }
                                if let Some(move_req) = change.reassign {
                                    reassignments.push(move_req);
                                }
                            }
                        });
                    });
            });

        for (session_id, target_channel) in reassignments {
            self.assignments.insert(session_id, target_channel);
            dirty_channels.push(target_channel);
        }

        dirty_channels.sort_by_key(|id| *id as u8);
        dirty_channels.dedup();
        for ch_id in dirty_channels {
            self.apply_channel_audio(ch_id);
        }
    }
}

impl eframe::App for RustMixApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events();
        self.draw_top_bar(ctx);
        self.draw_chatmix_bar(ctx);
        self.draw_mixer_columns(ctx);
        self.draw_settings_window(ctx);

        // Always schedule periodic repaints so the initial worker snapshot arrives promptly.
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

#[derive(Default)]
struct StripChange {
    audio_dirty: bool,
    reassign: Option<(String, ChannelId)>,
}

#[allow(clippy::too_many_arguments)]
fn draw_channel_strip(
    ui: &mut egui::Ui,
    channel: &Channel,
    state: &mut ChannelState,
    devices: &[AudioDevice],
    selected_device: Option<&mut String>,
    assigned: &[&AudioSession],
    all_channels: &[Channel],
    theme_accent: egui::Color32,
    col_width: f32,
    avail_height: f32,
) -> StripChange {
    let mut change = StripChange::default();
    let accent = channel_accent(channel.id);
    let inner_pad = 12.0_f32;
    let inner_width = inner_pad.mul_add(-2.0, col_width).max(120.0);
    let card_height = (avail_height - 4.0).max(460.0);

    let frame = egui::Frame::none()
        .fill(Palette::PANEL)
        .stroke(egui::Stroke::new(1.0_f32, Palette::BORDER))
        .rounding(egui::Rounding::same(8.0))
        .inner_margin(egui::Margin::same(inner_pad));

    frame.show(ui, |ui| {
        // Explicit top-down vertical layout prevents inheriting horizontal_top direction.
        ui.allocate_ui_with_layout(
            egui::vec2(inner_width, inner_pad.mul_add(-2.0, card_height)),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                ui.set_width(inner_width);
                draw_strip_header(ui, channel, state.muted, accent);
                ui.add_space(6.0);

                draw_device_selector(ui, channel, devices, selected_device, inner_width);
                ui.add_space(6.0);

                draw_preset_selector(ui, channel, inner_width);
                ui.add_space(12.0);

                let fader_height = (card_height - 320.0).clamp(150.0, 290.0);
                if draw_meter_and_fader(ui, state, theme_accent, inner_width, fader_height) {
                    change.audio_dirty = true;
                }
                ui.add_space(10.0);

                if draw_volume_and_mute(ui, state, inner_width) {
                    change.audio_dirty = true;
                }
                ui.add_space(8.0);

                ui.separator();
                ui.add_space(4.0);
                if let Some(req) = draw_assigned_apps(ui, channel, assigned, all_channels) {
                    change.reassign = Some(req);
                }
            },
        );
    });

    change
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

    let combo = egui::ComboBox::from_id_salt(("device", channel.id))
        .selected_text(truncate(selected_name, 22))
        .width(width)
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
    combo.response.on_hover_text(
        "Enumerated from WASAPI. Per-app device routing is pending backend support.",
    );
}

fn draw_preset_selector(ui: &mut egui::Ui, channel: &Channel, width: f32) {
    ui.label(
        egui::RichText::new("PRESET")
            .size(10.0)
            .color(Palette::TEXT_DIM),
    );
    let combo = egui::ComboBox::from_id_salt(("preset", channel.id))
        .selected_text(PRESET_PLACEHOLDER)
        .width(width)
        .show_ui(ui, |ui| {
            let _ = ui.selectable_label(true, PRESET_PLACEHOLDER);
        });
    combo
        .response
        .on_hover_text("EQ/DSP presets are implemented in rustmix-dsp (PR #7), not yet wired.");
}

fn draw_meter_and_fader(
    ui: &mut egui::Ui,
    state: &mut ChannelState,
    accent: egui::Color32,
    inner_width: f32,
    height: f32,
) -> bool {
    let mut changed = false;
    let mut vol = state.volume();
    let cluster_width = 78.0_f32;
    let left_pad = ((inner_width - cluster_width) * 0.5).max(0.0);

    ui.horizontal(|ui| {
        ui.add_space(left_pad);
        draw_inactive_meter(ui, accent, height);
        ui.add_space(16.0);

        ui.allocate_ui_with_layout(
            egui::vec2(44.0, height),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                ui.spacing_mut().slider_width = height;
                ui.spacing_mut().slider_rail_height = 6.0;
                let slider = egui::Slider::new(&mut vol, 0.0..=1.0)
                    .vertical()
                    .show_value(false)
                    .trailing_fill(true);
                if ui.add_sized([36.0, height], slider).changed() {
                    state.set_volume(vol);
                    changed = true;
                }
            },
        );
    });

    changed
}

fn draw_inactive_meter(ui: &mut egui::Ui, accent: egui::Color32, height: f32) {
    let width = 16.0_f32;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, Palette::METER_BG);
    painter.rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(1.0_f32, accent.linear_multiply(0.55)),
    );

    for i in 1..5 {
        #[allow(clippy::cast_precision_loss)]
        let t = i as f32 / 5.0;
        let y = (rect.height() - 8.0).mul_add(-t, rect.bottom() - 4.0);
        painter.line_segment(
            [
                egui::pos2(rect.right() + 2.0, y),
                egui::pos2(rect.right() + 6.0, y),
            ],
            egui::Stroke::new(1.0_f32, Palette::BORDER),
        );
    }

    response.on_hover_text("Live peak meters are not yet exposed by WasapiBackend (RMX-3).");
}

fn draw_volume_and_mute(ui: &mut egui::Ui, state: &mut ChannelState, _inner_width: f32) -> bool {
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

fn draw_assigned_apps(
    ui: &mut egui::Ui,
    channel: &Channel,
    assigned: &[&AudioSession],
    all_channels: &[Channel],
) -> Option<(String, ChannelId)> {
    ui.label(
        egui::RichText::new("ASSIGNED APPS")
            .size(10.0)
            .color(Palette::TEXT_DIM),
    );
    ui.add_space(4.0);

    if assigned.is_empty() {
        let msg = match channel.kind {
            ChannelKind::Capture => "No capture sessions",
            ChannelKind::Playback => "No apps assigned",
        };
        ui.label(
            egui::RichText::new(msg)
                .size(11.0)
                .italics()
                .color(Palette::TEXT_DIM),
        );
        return None;
    }

    let mut reassign: Option<(String, ChannelId)> = None;
    egui::ScrollArea::vertical()
        .id_salt(("apps_scroll", channel.id))
        .max_height(ui.available_height().max(72.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            for session in assigned {
                ui.horizontal(|ui| {
                    let chip_color = session_chip_color(&session.id);
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, chip_color);

                    let name = if session.display_name.trim().is_empty() {
                        format!("PID {}", session.pid)
                    } else {
                        session.display_name.clone()
                    };

                    let resp = ui.label(
                        egui::RichText::new(truncate(&name, 16))
                            .size(11.5)
                            .color(Palette::TEXT),
                    );
                    resp.on_hover_text(format!(
                        "{name}\nPID: {}\nVolume: {}%{}\nClick menu to reassign channel",
                        session.pid,
                        percent(session.volume),
                        if session.muted { " (muted)" } else { "" }
                    ));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::ComboBox::from_id_salt(("move", &session.id))
                            .selected_text("")
                            .width(20.0)
                            .show_ui(ui, |ui| {
                                for target in all_channels {
                                    if target.id == channel.id
                                        || target.kind != ChannelKind::Playback
                                    {
                                        continue;
                                    }
                                    if ui.selectable_label(false, &target.label).clicked() {
                                        reassign = Some((session.id.clone(), target.id));
                                    }
                                }
                            });
                    });
                });
            }
        });

    reassign
}

/// Simple heuristic to place newly discovered WASAPI sessions into a useful default channel.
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

fn percent(val: f32) -> i32 {
    #[allow(clippy::cast_possible_truncation)]
    let out = (val.clamp(0.0, 1.0) * 100.0).round() as i32;
    out
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_clamps_and_rounds() {
        assert_eq!(percent(-0.2), 0);
        assert_eq!(percent(0.504), 50);
        assert_eq!(percent(1.4), 100);
    }

    #[test]
    fn classify_session_assigns_expected_buckets() {
        let mk = |name: &str| AudioSession {
            id: name.to_string(),
            pid: 1,
            app_path: String::new(),
            display_name: name.to_string(),
            volume: 1.0,
            muted: false,
            channel: None,
        };
        assert_eq!(classify_session(&mk("Discord")), ChannelId::Chat);
        assert_eq!(classify_session(&mk("Spotify")), ChannelId::Media);
        assert_eq!(classify_session(&mk("SomeGame.exe")), ChannelId::Game);
    }
}
