//! Fluent 2 / `WinUI` 3 channel pages for `RustMix`: `Game`, `Chat`, `Media`, `Aux`, and `Mic`.
//!
//! All presets, labels, and DSP curves are original to `RustMix` (no third-party assets or text).
//! Controls persist per channel in `UiConfig`; live audio processing is applied by `rustmix-dsp`
//! / `rustmix-virtual` when wired into the audio bridge.

use std::collections::HashMap;
use std::f32::consts::TAU;

use eframe::egui;
use rustmix_core::ChannelId;
use serde::{Deserialize, Serialize};

use crate::theme::{
    FluentTokens, RADIUS_CARD, RADIUS_CONTROL, SP_4, SP_8, SP_12, SP_16, SP_24, TYPE_BODY,
    TYPE_CAPTION, TYPE_SUBTITLE, TYPE_TITLE,
};

/// Active top-level page in the left `NavigationView` pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppPage {
    #[default]
    Mixer,
    Channel(ChannelId),
    Settings,
}

/// Single parametric EQ band.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

/// Spatial rendering target mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SpatialMode {
    #[default]
    Headphones,
    Speakers,
}

/// Per-channel Spatial Audio tuning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpatialSettings {
    pub enabled: bool,
    pub mode: SpatialMode,
    /// `0.0` = Performance (directional clarity), `1.0` = Immersion (wider room feel).
    pub performance_immersion: f32,
    /// Virtual speaker distance in `0.0..=100.0`.
    pub distance: f32,
}

impl Default for SpatialSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: SpatialMode::Headphones,
            performance_immersion: 0.5,
            distance: 75.0,
        }
    }
}

/// Playback channel processing settings (`Game`, `Chat`, `Media`, `Aux`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackChannelSettings {
    pub active_preset: String,
    pub eq_enabled: bool,
    pub bands: Vec<EqBand>,
    pub spatial: SpatialSettings,
    /// Gain boost in `0.0..=12.0` dB.
    pub volume_boost_db: f32,
    pub smart_volume_enabled: bool,
    pub smart_volume_level: f32,
}

impl Default for PlaybackChannelSettings {
    fn default() -> Self {
        Self {
            active_preset: "Flat".to_string(),
            eq_enabled: true,
            bands: default_eq_bands(),
            spatial: SpatialSettings::default(),
            volume_boost_db: 0.0,
            smart_volume_enabled: false,
            smart_volume_level: 0.35,
        }
    }
}

/// Microphone processing settings (`Mic`).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicSettings {
    pub active_preset: String,
    pub ai_nc_enabled: bool,
    pub ai_nc_strength: f32,
    pub nr_bg_enabled: bool,
    pub nr_bg_level: f32,
    pub nr_impact_enabled: bool,
    pub nr_impact_level: f32,
    pub gate_enabled: bool,
    pub gate_threshold_db: f32,
    pub gate_auto: bool,
    pub compressor_enabled: bool,
    pub compressor_level: f32,
}

impl Default for MicSettings {
    fn default() -> Self {
        Self {
            active_preset: "Natural".to_string(),
            ai_nc_enabled: false,
            ai_nc_strength: 0.65,
            nr_bg_enabled: false,
            nr_bg_level: 0.5,
            nr_impact_enabled: false,
            nr_impact_level: 0.5,
            gate_enabled: false,
            gate_threshold_db: -48.0,
            gate_auto: true,
            compressor_enabled: false,
            compressor_level: 0.35,
        }
    }
}

/// Saved preset entry (built-in or custom) for a single channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresetEntry {
    pub name: String,
    pub channel: ChannelId,
    pub built_in: bool,
    pub favorite: bool,
    pub playback: Option<PlaybackChannelSettings>,
    pub mic: Option<MicSettings>,
}

/// Persisted state for all channel pages and custom presets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelPagesState {
    pub playback: HashMap<ChannelId, PlaybackChannelSettings>,
    pub mic: MicSettings,
    pub presets: Vec<PresetEntry>,
    #[serde(skip)]
    pub search_query: String,
    #[serde(skip)]
    pub new_preset_name: String,
    #[serde(skip)]
    pub rename_target: Option<String>,
    #[serde(skip)]
    pub rename_buffer: String,
}

impl Default for ChannelPagesState {
    fn default() -> Self {
        let mut playback = HashMap::new();
        for id in [
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
        ] {
            playback.insert(id, PlaybackChannelSettings::default());
        }
        Self {
            playback,
            mic: MicSettings::default(),
            presets: built_in_presets(),
            search_query: String::new(),
            new_preset_name: String::new(),
            rename_target: None,
            rename_buffer: String::new(),
        }
    }
}

impl ChannelPagesState {
    pub fn apply_preset(&mut self, channel: ChannelId, preset: &PresetEntry) {
        if channel == ChannelId::Mic {
            if let Some(mic) = &preset.mic {
                self.mic = mic.clone();
                self.mic.active_preset.clone_from(&preset.name);
            }
        } else if let Some(pb) = &preset.playback {
            let mut next = pb.clone();
            next.active_preset.clone_from(&preset.name);
            self.playback.insert(channel, next);
        }
    }

    pub fn save_custom_preset(&mut self, channel: ChannelId, raw_name: &str) -> bool {
        let name = raw_name.trim();
        if name.is_empty()
            || self
                .presets
                .iter()
                .any(|p| p.channel == channel && p.name.eq_ignore_ascii_case(name))
        {
            return false;
        }
        let entry = if channel == ChannelId::Mic {
            let mut mic = self.mic.clone();
            mic.active_preset = name.to_string();
            self.mic.active_preset = name.to_string();
            PresetEntry {
                name: name.to_string(),
                channel,
                built_in: false,
                favorite: false,
                playback: None,
                mic: Some(mic),
            }
        } else {
            let mut pb = self.playback.get(&channel).cloned().unwrap_or_default();
            pb.active_preset = name.to_string();
            self.playback.insert(channel, pb.clone());
            PresetEntry {
                name: name.to_string(),
                channel,
                built_in: false,
                favorite: false,
                playback: Some(pb),
                mic: None,
            }
        };
        self.presets.push(entry);
        true
    }

    pub fn rename_custom_preset(&mut self, channel: ChannelId, old: &str, new_raw: &str) -> bool {
        let new_name = new_raw.trim();
        if new_name.is_empty()
            || self
                .presets
                .iter()
                .any(|p| p.channel == channel && p.name.eq_ignore_ascii_case(new_name))
        {
            return false;
        }
        let Some(entry) = self
            .presets
            .iter_mut()
            .find(|p| p.channel == channel && !p.built_in && p.name == old)
        else {
            return false;
        };
        entry.name = new_name.to_string();
        if channel == ChannelId::Mic && self.mic.active_preset == old {
            self.mic.active_preset = new_name.to_string();
        } else if let Some(pb) = self.playback.get_mut(&channel)
            && pb.active_preset == old
        {
            pb.active_preset = new_name.to_string();
        }
        true
    }

    pub fn delete_custom_preset(&mut self, channel: ChannelId, name: &str) -> bool {
        let Some(pos) = self
            .presets
            .iter()
            .position(|p| p.channel == channel && !p.built_in && p.name == name)
        else {
            return false;
        };
        self.presets.remove(pos);
        true
    }

    pub fn toggle_favorite(&mut self, channel: ChannelId, name: &str) {
        if let Some(entry) = self
            .presets
            .iter_mut()
            .find(|p| p.channel == channel && p.name == name)
        {
            entry.favorite = !entry.favorite;
        }
    }
}

fn default_eq_bands() -> Vec<EqBand> {
    vec![
        EqBand {
            freq_hz: 80.0,
            gain_db: 0.0,
            q: 0.9,
        },
        EqBand {
            freq_hz: 260.0,
            gain_db: 0.0,
            q: 1.1,
        },
        EqBand {
            freq_hz: 1_000.0,
            gain_db: 0.0,
            q: 1.2,
        },
        EqBand {
            freq_hz: 4_000.0,
            gain_db: 0.0,
            q: 1.1,
        },
        EqBand {
            freq_hz: 12_000.0,
            gain_db: 0.0,
            q: 0.9,
        },
    ]
}

fn make_pb(name: &str, gains: [f32; 5], spatial: bool, boost_db: f32) -> PlaybackChannelSettings {
    let mut bands = default_eq_bands();
    for (band, gain) in bands.iter_mut().zip(gains) {
        band.gain_db = gain;
    }
    PlaybackChannelSettings {
        active_preset: name.to_string(),
        eq_enabled: true,
        bands,
        spatial: SpatialSettings {
            enabled: spatial,
            ..SpatialSettings::default()
        },
        volume_boost_db: boost_db,
        smart_volume_enabled: false,
        smart_volume_level: 0.35,
    }
}

#[allow(clippy::too_many_lines)]
fn built_in_presets() -> Vec<PresetEntry> {
    let pb = |channel, name: &str, gains: [f32; 5], spatial, boost| PresetEntry {
        name: name.to_string(),
        channel,
        built_in: true,
        favorite: false,
        playback: Some(make_pb(name, gains, spatial, boost)),
        mic: None,
    };

    vec![
        pb(
            ChannelId::Game,
            "Flat",
            [0.0, 0.0, 0.0, 0.0, 0.0],
            false,
            0.0,
        ),
        pb(
            ChannelId::Game,
            "Tactical clarity",
            [-2.0, -1.0, 1.5, 4.0, 2.5],
            true,
            0.0,
        ),
        pb(
            ChannelId::Game,
            "Story depth",
            [3.5, 1.5, 0.0, 1.5, 2.0],
            true,
            1.0,
        ),
        pb(
            ChannelId::Chat,
            "Flat",
            [0.0, 0.0, 0.0, 0.0, 0.0],
            false,
            0.0,
        ),
        pb(
            ChannelId::Chat,
            "Clear speech",
            [-4.0, -1.0, 3.0, 2.5, 1.0],
            false,
            1.5,
        ),
        pb(
            ChannelId::Chat,
            "Warm voice",
            [-1.5, 2.0, 1.5, 0.5, -0.5],
            false,
            0.0,
        ),
        pb(
            ChannelId::Media,
            "Flat",
            [0.0, 0.0, 0.0, 0.0, 0.0],
            false,
            0.0,
        ),
        pb(
            ChannelId::Media,
            "Warm studio",
            [3.0, 1.0, 0.0, 1.5, 2.5],
            false,
            0.0,
        ),
        pb(
            ChannelId::Media,
            "Crisp detail",
            [1.0, -0.5, 1.0, 3.0, 4.0],
            false,
            0.0,
        ),
        pb(
            ChannelId::Aux,
            "Flat",
            [0.0, 0.0, 0.0, 0.0, 0.0],
            false,
            0.0,
        ),
        pb(
            ChannelId::Aux,
            "Balanced aux",
            [0.5, 0.5, 0.0, 0.5, 0.5],
            false,
            0.0,
        ),
        pb(
            ChannelId::Aux,
            "Soft background",
            [-2.0, -1.0, -2.5, -1.5, -1.0],
            false,
            0.0,
        ),
        PresetEntry {
            name: "Natural".to_string(),
            channel: ChannelId::Mic,
            built_in: true,
            favorite: false,
            playback: None,
            mic: Some(MicSettings::default()),
        },
        PresetEntry {
            name: "Broadcast voice".to_string(),
            channel: ChannelId::Mic,
            built_in: true,
            favorite: false,
            playback: None,
            mic: Some(MicSettings {
                active_preset: "Broadcast voice".to_string(),
                ai_nc_enabled: true,
                ai_nc_strength: 0.75,
                gate_enabled: true,
                gate_threshold_db: -44.0,
                compressor_enabled: true,
                compressor_level: 0.55,
                ..MicSettings::default()
            }),
        },
        PresetEntry {
            name: "Quiet room".to_string(),
            channel: ChannelId::Mic,
            built_in: true,
            favorite: false,
            playback: None,
            mic: Some(MicSettings {
                active_preset: "Quiet room".to_string(),
                ai_nc_enabled: true,
                ai_nc_strength: 0.5,
                gate_enabled: true,
                gate_threshold_db: -52.0,
                compressor_enabled: true,
                compressor_level: 0.3,
                ..MicSettings::default()
            }),
        },
    ]
}

const fn channel_title(id: ChannelId) -> &'static str {
    match id {
        ChannelId::Game => "Game",
        ChannelId::Chat => "Chat",
        ChannelId::Media => "Media",
        ChannelId::Aux => "Aux",
        ChannelId::Master => "Master",
        ChannelId::Mic => "Mic",
    }
}

/// Renders a Fluent 2 `SettingsCard` container.
pub fn settings_card(
    ui: &mut egui::Ui,
    tokens: FluentTokens,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::none()
        .fill(tokens.card_fill)
        .stroke(egui::Stroke::new(1.0_f32, tokens.stroke_subtle))
        .rounding(egui::Rounding::same(RADIUS_CARD))
        .inner_margin(egui::Margin::same(SP_16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

/// Renders a channel page (`Game`/`Chat`/`Media`/`Aux` or `Mic`) using Fluent 2 `SettingsCard` rows.
pub fn draw_channel_page(
    ui: &mut egui::Ui,
    channel: ChannelId,
    state: &mut ChannelPagesState,
    tokens: FluentTokens,
    accent: egui::Color32,
) -> bool {
    let mut dirty = false;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(channel_title(channel))
                    .size(TYPE_TITLE)
                    .strong()
                    .color(tokens.text_primary),
            );
            ui.add_space(SP_16);

            if draw_preset_card(ui, channel, state, tokens, accent) {
                dirty = true;
            }
            ui.add_space(SP_12);

            if channel == ChannelId::Mic {
                if draw_mic_cards(ui, &mut state.mic, tokens, accent) {
                    dirty = true;
                }
            } else {
                let pb = state.playback.entry(channel).or_default();
                if draw_playback_cards(ui, pb, tokens, accent) {
                    dirty = true;
                }
            }
            ui.add_space(SP_24);
        });
    dirty
}

#[allow(clippy::too_many_lines)]
fn draw_preset_card(
    ui: &mut egui::Ui,
    channel: ChannelId,
    state: &mut ChannelPagesState,
    tokens: FluentTokens,
    accent: egui::Color32,
) -> bool {
    let mut dirty = false;
    let active_name = if channel == ChannelId::Mic {
        state.mic.active_preset.clone()
    } else {
        state
            .playback
            .get(&channel)
            .map_or_else(|| "Flat".to_string(), |p| p.active_preset.clone())
    };
    let channel_presets: Vec<PresetEntry> = state
        .presets
        .iter()
        .filter(|p| p.channel == channel)
        .cloned()
        .collect();
    let query = state.search_query.trim().to_ascii_lowercase();
    let filtered: Vec<PresetEntry> = channel_presets
        .iter()
        .filter(|p| query.is_empty() || p.name.to_ascii_lowercase().contains(&query))
        .cloned()
        .collect();

    settings_card(ui, tokens, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(SP_8, SP_8);
            ui.label(
                egui::RichText::new("Preset")
                    .size(TYPE_BODY)
                    .strong()
                    .color(tokens.text_primary),
            );
            egui::ComboBox::from_id_salt(("page_preset_select", channel))
                .selected_text(&active_name)
                .width(180.0)
                .show_ui(ui, |ui| {
                    for preset in &filtered {
                        let label = if preset.favorite {
                            format!("* {}", preset.name)
                        } else {
                            preset.name.clone()
                        };
                        if ui
                            .selectable_label(preset.name == active_name, label)
                            .clicked()
                        {
                            state.apply_preset(channel, preset);
                            dirty = true;
                        }
                    }
                });

            let is_fav = channel_presets
                .iter()
                .any(|p| p.name == active_name && p.favorite);
            if ui
                .button(
                    egui::RichText::new(if is_fav { "Unstar" } else { "Favorite" })
                        .size(TYPE_CAPTION)
                        .color(if is_fav {
                            accent
                        } else {
                            tokens.text_secondary
                        }),
                )
                .clicked()
            {
                state.toggle_favorite(channel, &active_name);
                dirty = true;
            }

            ui.add(
                egui::TextEdit::singleline(&mut state.search_query)
                    .hint_text("Search presets")
                    .desired_width(140.0),
            );

            ui.add(
                egui::TextEdit::singleline(&mut state.new_preset_name)
                    .hint_text("New preset name")
                    .desired_width(140.0),
            );
            if ui.button("Save").clicked() {
                let new_name = state.new_preset_name.clone();
                if state.save_custom_preset(channel, &new_name) {
                    state.new_preset_name.clear();
                    dirty = true;
                }
            }

            let active_is_custom = channel_presets
                .iter()
                .any(|p| !p.built_in && p.name == active_name);
            if active_is_custom {
                if ui.button("Rename").clicked() {
                    state.rename_target = Some(active_name.clone());
                    state.rename_buffer.clone_from(&active_name);
                }
                if ui.button("Delete").clicked() {
                    state.delete_custom_preset(channel, &active_name);
                    dirty = true;
                }
            }
        });

        if let Some(target) = state.rename_target.clone() {
            ui.add_space(SP_8);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Rename to")
                        .size(TYPE_CAPTION)
                        .color(tokens.text_secondary),
                );
                ui.add(egui::TextEdit::singleline(&mut state.rename_buffer).desired_width(160.0));
                if ui.button("Apply").clicked() {
                    let next = state.rename_buffer.clone();
                    if state.rename_custom_preset(channel, &target, &next) {
                        dirty = true;
                    }
                    state.rename_target = None;
                }
                if ui.button("Cancel").clicked() {
                    state.rename_target = None;
                }
            });
        }

        let favorites: Vec<PresetEntry> = channel_presets
            .into_iter()
            .filter(|p| p.favorite)
            .take(9)
            .collect();
        if !favorites.is_empty() {
            ui.add_space(SP_8);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new("Favorites")
                        .size(TYPE_CAPTION)
                        .color(tokens.text_tertiary),
                );
                for fav in &favorites {
                    let selected = fav.name == active_name;
                    let btn =
                        egui::Button::new(egui::RichText::new(&fav.name).size(TYPE_CAPTION).color(
                            if selected {
                                egui::Color32::WHITE
                            } else {
                                tokens.text_primary
                            },
                        ))
                        .fill(if selected {
                            accent
                        } else {
                            tokens.control_fill
                        })
                        .rounding(egui::Rounding::same(RADIUS_CONTROL));
                    if ui.add(btn).clicked() {
                        state.apply_preset(channel, fav);
                        dirty = true;
                    }
                }
            });
        }
    });

    dirty
}

#[allow(clippy::too_many_lines)]
fn draw_playback_cards(
    ui: &mut egui::Ui,
    pb: &mut PlaybackChannelSettings,
    tokens: FluentTokens,
    accent: egui::Color32,
) -> bool {
    let mut dirty = false;

    settings_card(ui, tokens, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("Parametric EQ")
                        .size(TYPE_SUBTITLE)
                        .strong()
                        .color(tokens.text_primary),
                );
                ui.label(
                    egui::RichText::new("Drag nodes to shape frequency response (-12 to +12 dB).")
                        .size(TYPE_CAPTION)
                        .color(tokens.text_secondary),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if draw_fluent_toggle(ui, &mut pb.eq_enabled, tokens, accent) {
                    dirty = true;
                }
                ui.add_space(SP_8);
                if ui.button("Reset").clicked() {
                    pb.bands = default_eq_bands();
                    dirty = true;
                }
            });
        });
        ui.add_space(SP_12);
        if draw_eq_graph(ui, &mut pb.bands, pb.eq_enabled, tokens, accent) {
            dirty = true;
        }
    });

    ui.add_space(SP_12);

    settings_card(ui, tokens, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("Spatial audio")
                        .size(TYPE_SUBTITLE)
                        .strong()
                        .color(tokens.text_primary),
                );
                ui.label(
                    egui::RichText::new(
                        "Balance directional clarity (Performance) vs wider room feel (Immersion).",
                    )
                    .size(TYPE_CAPTION)
                    .color(tokens.text_secondary),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if draw_fluent_toggle(ui, &mut pb.spatial.enabled, tokens, accent) {
                    dirty = true;
                }
                ui.add_space(SP_8);
                if ui
                    .selectable_label(pb.spatial.mode == SpatialMode::Speakers, "Speakers")
                    .clicked()
                {
                    pb.spatial.mode = SpatialMode::Speakers;
                    dirty = true;
                }
                if ui
                    .selectable_label(pb.spatial.mode == SpatialMode::Headphones, "Headphones")
                    .clicked()
                {
                    pb.spatial.mode = SpatialMode::Headphones;
                    dirty = true;
                }
            });
        });
        ui.add_space(SP_16);
        ui.horizontal(|ui| {
            draw_spatial_ring(ui, &pb.spatial, tokens, accent);
            ui.add_space(SP_24);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Performance")
                            .size(TYPE_CAPTION)
                            .color(tokens.text_secondary),
                    );
                    if ui
                        .add(
                            egui::Slider::new(&mut pb.spatial.performance_immersion, 0.0..=1.0)
                                .show_value(false),
                        )
                        .changed()
                    {
                        dirty = true;
                    }
                    ui.label(
                        egui::RichText::new("Immersion")
                            .size(TYPE_CAPTION)
                            .color(tokens.text_secondary),
                    );
                });
                ui.add_space(SP_12);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Distance")
                            .size(TYPE_CAPTION)
                            .color(tokens.text_secondary),
                    );
                    if ui
                        .add(
                            egui::Slider::new(&mut pb.spatial.distance, 0.0..=100.0)
                                .max_decimals(0),
                        )
                        .changed()
                    {
                        dirty = true;
                    }
                });
            });
        });
    });

    ui.add_space(SP_12);

    ui.columns(2, |cols| {
        settings_card(&mut cols[0], tokens, |ui| {
            ui.label(
                egui::RichText::new("Volume boost")
                    .size(TYPE_BODY)
                    .strong()
                    .color(tokens.text_primary),
            );
            ui.label(
                egui::RichText::new("Additional clean gain for quieter channels.")
                    .size(TYPE_CAPTION)
                    .color(tokens.text_secondary),
            );
            ui.add_space(SP_12);
            if ui
                .add(
                    egui::Slider::new(&mut pb.volume_boost_db, 0.0..=12.0)
                        .suffix(" dB")
                        .max_decimals(1),
                )
                .changed()
            {
                dirty = true;
            }
        });

        settings_card(&mut cols[1], tokens, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new("Smart volume")
                            .size(TYPE_BODY)
                            .strong()
                            .color(tokens.text_primary),
                    );
                    ui.label(
                        egui::RichText::new("Smooth out sudden loud peaks.")
                            .size(TYPE_CAPTION)
                            .color(tokens.text_secondary),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if draw_fluent_toggle(ui, &mut pb.smart_volume_enabled, tokens, accent) {
                        dirty = true;
                    }
                });
            });
            ui.add_space(SP_12);
            if ui
                .add(egui::Slider::new(&mut pb.smart_volume_level, 0.0..=1.0).max_decimals(2))
                .changed()
            {
                dirty = true;
            }
        });
    });

    dirty
}

#[allow(clippy::too_many_lines)]
fn draw_mic_cards(
    ui: &mut egui::Ui,
    mic: &mut MicSettings,
    tokens: FluentTokens,
    accent: egui::Color32,
) -> bool {
    let mut dirty = false;

    settings_card(ui, tokens, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("Voice noise cancellation")
                        .size(TYPE_SUBTITLE)
                        .strong()
                        .color(tokens.text_primary),
                );
                ui.label(
                    egui::RichText::new("Reduce steady room noise and fan hum on your mic feed.")
                        .size(TYPE_CAPTION)
                        .color(tokens.text_secondary),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if draw_fluent_toggle(ui, &mut mic.ai_nc_enabled, tokens, accent) {
                    dirty = true;
                }
            });
        });
        ui.add_space(SP_12);
        ui.horizontal(|ui| {
            let time = ui.ctx().input(|i| i.time);
            draw_live_waveform(
                ui,
                mic.ai_nc_enabled,
                mic.ai_nc_strength,
                tokens,
                accent,
                time,
            );
            if mic.ai_nc_enabled {
                ui.ctx().request_repaint();
            }
            ui.add_space(SP_16);
            ui.label(
                egui::RichText::new("Min")
                    .size(TYPE_CAPTION)
                    .color(tokens.text_secondary),
            );
            if ui
                .add(egui::Slider::new(&mut mic.ai_nc_strength, 0.0..=1.0).show_value(false))
                .changed()
            {
                dirty = true;
            }
            ui.label(
                egui::RichText::new("Max")
                    .size(TYPE_CAPTION)
                    .color(tokens.text_secondary),
            );
        });
    });

    ui.add_space(SP_12);

    ui.columns(2, |cols| {
        settings_card(&mut cols[0], tokens, |ui| {
            ui.label(
                egui::RichText::new("Noise reduction")
                    .size(TYPE_BODY)
                    .strong()
                    .color(tokens.text_primary),
            );
            let sub = if mic.ai_nc_enabled {
                "Paused while Voice noise cancellation is active."
            } else {
                "Control background hum and sudden impact clicks."
            };
            ui.label(
                egui::RichText::new(sub)
                    .size(TYPE_CAPTION)
                    .color(tokens.text_secondary),
            );
            ui.add_space(SP_12);
            ui.add_enabled_ui(!mic.ai_nc_enabled, |ui| {
                ui.horizontal(|ui| {
                    if draw_fluent_toggle(ui, &mut mic.nr_bg_enabled, tokens, accent) {
                        dirty = true;
                    }
                    ui.label(egui::RichText::new("Background").size(TYPE_BODY));
                    if ui
                        .add(egui::Slider::new(&mut mic.nr_bg_level, 0.0..=1.0).max_decimals(2))
                        .changed()
                    {
                        dirty = true;
                    }
                });
                ui.add_space(SP_8);
                ui.horizontal(|ui| {
                    if draw_fluent_toggle(ui, &mut mic.nr_impact_enabled, tokens, accent) {
                        dirty = true;
                    }
                    ui.label(egui::RichText::new("Impact").size(TYPE_BODY));
                    if ui
                        .add(egui::Slider::new(&mut mic.nr_impact_level, 0.0..=1.0).max_decimals(2))
                        .changed()
                    {
                        dirty = true;
                    }
                });
            });
        });

        settings_card(&mut cols[1], tokens, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new("Noise gate")
                            .size(TYPE_BODY)
                            .strong()
                            .color(tokens.text_primary),
                    );
                    ui.label(
                        egui::RichText::new("Silence your mic between spoken phrases.")
                            .size(TYPE_CAPTION)
                            .color(tokens.text_secondary),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if draw_fluent_toggle(ui, &mut mic.gate_enabled, tokens, accent) {
                        dirty = true;
                    }
                });
            });
            ui.add_space(SP_12);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Threshold")
                        .size(TYPE_CAPTION)
                        .color(tokens.text_secondary),
                );
                if ui
                    .add(
                        egui::Slider::new(&mut mic.gate_threshold_db, -80.0..=-10.0)
                            .suffix(" dB")
                            .max_decimals(0),
                    )
                    .changed()
                {
                    dirty = true;
                }
            });
            ui.add_space(SP_4);
            if ui
                .checkbox(
                    &mut mic.gate_auto,
                    "Automatically compute noise gate threshold",
                )
                .changed()
            {
                dirty = true;
            }
        });
    });

    ui.add_space(SP_12);

    settings_card(ui, tokens, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("Compressor")
                        .size(TYPE_BODY)
                        .strong()
                        .color(tokens.text_primary),
                );
                ui.label(
                    egui::RichText::new("Keep quiet and loud speech levels balanced.")
                        .size(TYPE_CAPTION)
                        .color(tokens.text_secondary),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if draw_fluent_toggle(ui, &mut mic.compressor_enabled, tokens, accent) {
                    dirty = true;
                }
            });
        });
        ui.add_space(SP_12);
        if ui
            .add(egui::Slider::new(&mut mic.compressor_level, 0.0..=1.0).max_decimals(2))
            .changed()
        {
            dirty = true;
        }
    });

    dirty
}

/// Interactive log-frequency parametric EQ graph with draggable nodes.
fn draw_eq_graph(
    ui: &mut egui::Ui,
    bands: &mut [EqBand],
    enabled: bool,
    tokens: FluentTokens,
    accent: egui::Color32,
) -> bool {
    let mut changed = false;
    let height = 210.0_f32;
    let width = ui.available_width().max(320.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, RADIUS_CARD, tokens.track_bg);
    painter.rect_stroke(
        rect,
        RADIUS_CARD,
        egui::Stroke::new(1.0_f32, tokens.stroke_subtle),
    );

    let inner = rect.shrink(20.0);

    for db in [-12.0_f32, -6.0, 0.0, 6.0, 12.0] {
        let y = db_to_y(db, inner);
        let color = if db == 0.0 {
            tokens.stroke_control
        } else {
            tokens.stroke_subtle.linear_multiply(0.45)
        };
        painter.line_segment(
            [egui::pos2(inner.left(), y), egui::pos2(inner.right(), y)],
            egui::Stroke::new(1.0_f32, color),
        );
    }

    for freq in [
        50.0_f32, 100.0, 250.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0,
    ] {
        let x = freq_to_x(freq, inner);
        painter.line_segment(
            [egui::pos2(x, inner.top()), egui::pos2(x, inner.bottom())],
            egui::Stroke::new(1.0_f32, tokens.stroke_subtle.linear_multiply(0.4)),
        );
    }

    if enabled
        && (response.dragged() || response.clicked())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let mut best_idx = None;
        let mut best_dist = f32::MAX;
        for (i, band) in bands.iter().enumerate() {
            let d = egui::pos2(freq_to_x(band.freq_hz, inner), db_to_y(band.gain_db, inner))
                .distance(pos);
            if d < best_dist {
                best_dist = d;
                best_idx = Some(i);
            }
        }
        if let Some(i) = best_idx
            && best_dist < 48.0
        {
            bands[i].freq_hz = x_to_freq(pos.x, inner).clamp(25.0, 18_000.0);
            bands[i].gain_db = y_to_db(pos.y, inner).clamp(-12.0, 12.0);
            changed = true;
        }
    }

    let line_color = if enabled {
        accent
    } else {
        tokens.text_tertiary
    };
    let steps = 96;
    let mut points = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        #[allow(clippy::cast_precision_loss)]
        let t = i as f32 / steps as f32;
        let x = inner.width().mul_add(t, inner.left());
        points.push(egui::pos2(
            x,
            db_to_y(combined_gain_db(x_to_freq(x, inner), bands), inner),
        ));
    }
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(2.0_f32, line_color),
    ));

    for band in bands.iter() {
        let pos = egui::pos2(freq_to_x(band.freq_hz, inner), db_to_y(band.gain_db, inner));
        painter.circle_filled(pos, 7.0, tokens.card_fill);
        painter.circle_stroke(pos, 7.0, egui::Stroke::new(2.0_f32, line_color));
    }

    changed
}

fn draw_spatial_ring(
    ui: &mut egui::Ui,
    spatial: &SpatialSettings,
    tokens: FluentTokens,
    accent: egui::Color32,
) {
    let size = 128.0_f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let base_r = size * 0.42;
    let ring_r = base_r * (spatial.distance / 100.0).clamp(0.4, 1.0);
    let color = if spatial.enabled {
        accent
    } else {
        tokens.stroke_control
    };

    painter.circle_stroke(
        center,
        base_r,
        egui::Stroke::new(1.0_f32, tokens.stroke_subtle),
    );
    painter.circle_stroke(center, ring_r, egui::Stroke::new(1.5_f32, color));
    painter.circle_filled(center, 7.0, tokens.text_secondary);

    for i in 0..7 {
        #[allow(clippy::cast_precision_loss)]
        let angle = (i as f32 / 7.0).mul_add(TAU, -std::f32::consts::FRAC_PI_2);
        let p = egui::pos2(
            ring_r.mul_add(angle.cos(), center.x),
            ring_r.mul_add(angle.sin(), center.y),
        );
        painter.circle_filled(p, 4.0, color);
    }
}

fn draw_live_waveform(
    ui: &mut egui::Ui,
    enabled: bool,
    strength: f32,
    tokens: FluentTokens,
    accent: egui::Color32,
    time: f64,
) {
    let width = 220.0_f32;
    let height = 40.0_f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let color = if enabled {
        accent
    } else {
        tokens.text_tertiary
    };
    let amp = if enabled {
        height * 0.36 * 0.7_f32.mul_add(strength.mul_add(-0.3, 1.0), 0.3)
    } else {
        height * 0.10
    };
    #[allow(clippy::cast_possible_truncation)]
    let phase = (time * 3.2) as f32;
    let steps = 48;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        #[allow(clippy::cast_precision_loss)]
        let t = i as f32 / steps as f32;
        let envelope = (t * std::f32::consts::PI).sin();
        let y = (t.mul_add(16.0, phase).sin() * amp).mul_add(envelope, rect.center().y);
        pts.push(egui::pos2(rect.width().mul_add(t, rect.left()), y));
    }
    painter.add(egui::Shape::line(pts, egui::Stroke::new(2.0_f32, color)));
}

/// Fluent 2 pill `ToggleSwitch` (40×20).
pub fn draw_fluent_toggle(
    ui: &mut egui::Ui,
    on: &mut bool,
    tokens: FluentTokens,
    accent: egui::Color32,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(40.0, 20.0), egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let painter = ui.painter_at(rect);
    if *on {
        painter.rect_filled(rect, 10.0, accent);
        painter.circle_filled(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            6.5,
            egui::Color32::WHITE,
        );
    } else {
        painter.rect_filled(rect, 10.0, tokens.control_fill);
        painter.rect_stroke(
            rect,
            10.0,
            egui::Stroke::new(1.0_f32, tokens.stroke_control),
        );
        painter.circle_filled(
            egui::pos2(rect.left() + 10.0, rect.center().y),
            6.0,
            tokens.text_secondary,
        );
    }
    resp.clicked()
}

fn freq_to_x(freq: f32, rect: egui::Rect) -> f32 {
    let min = 20.0_f32.ln();
    let max = 20_000.0_f32.ln();
    let t = ((freq.clamp(20.0, 20_000.0).ln() - min) / (max - min)).clamp(0.0, 1.0);
    rect.width().mul_add(t, rect.left())
}

fn x_to_freq(x: f32, rect: egui::Rect) -> f32 {
    let min = 20.0_f32.ln();
    let max = 20_000.0_f32.ln();
    let t = ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
    (max - min).mul_add(t, min).exp()
}

fn db_to_y(db: f32, rect: egui::Rect) -> f32 {
    let t = (db.clamp(-12.0, 12.0) + 12.0) / 24.0;
    rect.height().mul_add(-t, rect.bottom())
}

fn y_to_db(y: f32, rect: egui::Rect) -> f32 {
    let t = 1.0 - ((y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
    t.mul_add(24.0, -12.0)
}

fn combined_gain_db(freq: f32, bands: &[EqBand]) -> f32 {
    let log_f = freq.ln();
    let mut sum = 0.0_f32;
    for band in bands {
        let d = (log_f - band.freq_hz.ln()) * band.q * 1.4;
        sum = band.gain_db.mul_add((-d * d).exp(), sum);
    }
    sum.clamp(-12.0, 12.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_preset_save_rename_delete_roundtrip() {
        let mut state = ChannelPagesState::default();
        assert!(state.save_custom_preset(ChannelId::Game, "My FPS"));
        assert!(!state.save_custom_preset(ChannelId::Game, "my fps"));
        assert!(state.rename_custom_preset(ChannelId::Game, "My FPS", "Arena"));
        assert!(state.delete_custom_preset(ChannelId::Game, "Arena"));
        assert!(!state.delete_custom_preset(ChannelId::Game, "Flat"));
    }

    #[test]
    fn eq_frequency_conversion_roundtrips() {
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(500.0, 200.0));
        let x = freq_to_x(1_000.0, rect);
        let back = x_to_freq(x, rect);
        assert!((back - 1_000.0).abs() < 2.0);
    }
}
