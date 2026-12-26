//! Sonar-inspired channel pages for `RustMix`: `Game`, `Chat`, `Media`, `Aux`, and `Mic`.
//!
//! All presets, labels, and DSP curves are original to `RustMix` (no third-party assets or text).
//! Controls persist per channel in `UiConfig`; live audio processing is applied by `rustmix-dsp`
//! / `rustmix-virtual` when wired into the audio bridge.

use std::collections::HashMap;
use std::f32::consts::TAU;

use eframe::egui;
use rustmix_core::ChannelId;
use serde::{Deserialize, Serialize};

use crate::theme::{Palette, accent_dim};

const SP_SM: f32 = 4.0;
const SP_MD: f32 = 8.0;
const SP_LG: f32 = 12.0;
const SP_XL: f32 = 16.0;

/// Active top-level page in `RustMix`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppPage {
    #[default]
    Mixer,
    Channel(ChannelId),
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
    #[serde(skip)]
    pub mic_recording: bool,
    #[serde(skip)]
    pub mic_playing: bool,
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
            mic_recording: false,
            mic_playing: false,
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
        if name.is_empty() {
            return false;
        }
        if self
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
        if new_name.is_empty() {
            return false;
        }
        if self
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
            "Tactical Clarity",
            [-2.0, -1.0, 1.5, 4.0, 2.5],
            true,
            0.0,
        ),
        pb(
            ChannelId::Game,
            "Story Depth",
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
            "Clear Speech",
            [-4.0, -1.0, 3.0, 2.5, 1.0],
            false,
            1.5,
        ),
        pb(
            ChannelId::Chat,
            "Warm Voice",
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
            "Warm Studio",
            [3.0, 1.0, 0.0, 1.5, 2.5],
            false,
            0.0,
        ),
        pb(
            ChannelId::Media,
            "Crisp Detail",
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
            "Balanced Aux",
            [0.5, 0.5, 0.0, 0.5, 0.5],
            false,
            0.0,
        ),
        pb(
            ChannelId::Aux,
            "Soft Background",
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
            name: "Broadcast Voice".to_string(),
            channel: ChannelId::Mic,
            built_in: true,
            favorite: false,
            playback: None,
            mic: Some(MicSettings {
                active_preset: "Broadcast Voice".to_string(),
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
            name: "Quiet Room".to_string(),
            channel: ChannelId::Mic,
            built_in: true,
            favorite: false,
            playback: None,
            mic: Some(MicSettings {
                active_preset: "Quiet Room".to_string(),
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

/// Renders the open top navigation tab strip (`Mixer | Game | Chat | Media | Aux | Mic`).
pub fn draw_page_tabs(
    ui: &mut egui::Ui,
    active_page: &mut AppPage,
    accent: egui::Color32,
    accent_rgb: [u8; 3],
) {
    let tabs: [(&str, AppPage); 6] = [
        ("Mixer", AppPage::Mixer),
        ("Game", AppPage::Channel(ChannelId::Game)),
        ("Chat", AppPage::Channel(ChannelId::Chat)),
        ("Media", AppPage::Channel(ChannelId::Media)),
        ("Aux", AppPage::Channel(ChannelId::Aux)),
        ("Mic", AppPage::Channel(ChannelId::Mic)),
    ];

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (idx, (label, page)) in tabs.iter().enumerate() {
            if idx == 1 {
                ui.add_space(4.0);
                let (sep, _) = ui.allocate_exact_size(egui::vec2(1.0, 16.0), egui::Sense::hover());
                ui.painter().rect_filled(sep, 0.0, Palette::BORDER);
                ui.add_space(4.0);
            }
            let selected = *active_page == *page;
            let fill = if selected {
                accent_dim(accent_rgb)
            } else {
                egui::Color32::TRANSPARENT
            };
            let stroke = if selected {
                egui::Stroke::new(1.0_f32, accent)
            } else {
                egui::Stroke::NONE
            };
            let text_color = if selected {
                Palette::TEXT
            } else {
                Palette::TEXT_DIM
            };
            let btn = egui::Button::new(egui::RichText::new(*label).size(12.5).color(text_color))
                .fill(fill)
                .stroke(stroke)
                .rounding(egui::Rounding::same(5.0));
            if ui.add(btn).clicked() {
                *active_page = *page;
            }
        }
    });
}

/// Renders either a playback channel page (`Game`/`Chat`/`Media`/`Aux`) or the `Mic` page.
/// Returns `true` when any setting changed and should be persisted.
pub fn draw_channel_page(
    ui: &mut egui::Ui,
    channel: ChannelId,
    state: &mut ChannelPagesState,
    accent: egui::Color32,
) -> bool {
    let mut dirty = false;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(SP_SM);
            if draw_preset_bar(ui, channel, state, accent) {
                dirty = true;
            }
            ui.add_space(SP_XL);
            ui.separator();
            ui.add_space(SP_XL);

            if channel == ChannelId::Mic {
                if draw_mic_page_body(ui, &mut state.mic, accent) {
                    dirty = true;
                }
            } else {
                let pb = state.playback.entry(channel).or_default();
                if draw_playback_page_body(ui, pb, accent) {
                    dirty = true;
                }
            }
            ui.add_space(SP_XL);
        });
    dirty
}

#[allow(clippy::too_many_lines)]
fn draw_preset_bar(
    ui: &mut egui::Ui,
    channel: ChannelId,
    state: &mut ChannelPagesState,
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

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(SP_MD, SP_SM);
        ui.label(
            egui::RichText::new("PRESET")
                .size(10.0)
                .strong()
                .color(Palette::TEXT_DIM),
        );

        egui::ComboBox::from_id_salt(("page_preset_select", channel))
            .selected_text(&active_name)
            .width(170.0)
            .show_ui(ui, |ui| {
                for preset in &filtered {
                    let selected = preset.name == active_name;
                    let label = if preset.favorite {
                        format!("* {}", preset.name)
                    } else {
                        preset.name.clone()
                    };
                    if ui.selectable_label(selected, label).clicked() {
                        state.apply_preset(channel, preset);
                        dirty = true;
                    }
                }
            });

        let is_fav = channel_presets
            .iter()
            .any(|p| p.name == active_name && p.favorite);
        let fav_label = if is_fav { "Unstar" } else { "Star" };
        if ui
            .add(
                egui::Button::new(egui::RichText::new(fav_label).size(11.5).color(if is_fav {
                    accent
                } else {
                    Palette::TEXT_DIM
                }))
                .fill(Palette::INPUT_BG),
            )
            .clicked()
        {
            state.toggle_favorite(channel, &active_name);
            dirty = true;
        }

        ui.add(
            egui::TextEdit::singleline(&mut state.search_query)
                .hint_text("Search presets…")
                .desired_width(140.0),
        );

        ui.add_space(SP_MD);
        ui.add(
            egui::TextEdit::singleline(&mut state.new_preset_name)
                .hint_text("New preset name")
                .desired_width(130.0),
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
        ui.add_space(SP_SM);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Rename to:")
                    .size(11.5)
                    .color(Palette::TEXT_DIM),
            );
            ui.add(egui::TextEdit::singleline(&mut state.rename_buffer).desired_width(150.0));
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

    // Favorites strip
    let favorites: Vec<PresetEntry> = channel_presets
        .into_iter()
        .filter(|p| p.favorite)
        .take(9)
        .collect();
    if !favorites.is_empty() {
        ui.add_space(SP_MD);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new("FAVORITES")
                    .size(10.0)
                    .color(Palette::TEXT_DIM),
            );
            for fav in &favorites {
                let selected = fav.name == active_name;
                let btn = egui::Button::new(
                    egui::RichText::new(&fav.name)
                        .size(11.5)
                        .color(if selected { Palette::BG } else { Palette::TEXT }),
                )
                .fill(if selected { accent } else { Palette::INPUT_BG });
                if ui.add(btn).clicked() {
                    state.apply_preset(channel, fav);
                    dirty = true;
                }
            }
        });
    }

    dirty
}

#[allow(clippy::too_many_lines)]
fn draw_playback_page_body(
    ui: &mut egui::Ui,
    pb: &mut PlaybackChannelSettings,
    accent: egui::Color32,
) -> bool {
    let mut dirty = false;

    // Parametric EQ section
    ui.horizontal(|ui| {
        if draw_toggle_switch(ui, &mut pb.eq_enabled, accent) {
            dirty = true;
        }
        ui.label(
            egui::RichText::new("PARAMETRIC EQ")
                .size(13.0)
                .strong()
                .color(Palette::TEXT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Reset EQ").clicked() {
                pb.bands = default_eq_bands();
                dirty = true;
            }
        });
    });
    ui.add_space(SP_MD);
    if draw_eq_graph(ui, &mut pb.bands, pb.eq_enabled, accent) {
        dirty = true;
    }

    ui.add_space(SP_XL);
    ui.separator();
    ui.add_space(SP_XL);

    // Spatial Audio section
    ui.horizontal(|ui| {
        if draw_toggle_switch(ui, &mut pb.spatial.enabled, accent) {
            dirty = true;
        }
        ui.label(
            egui::RichText::new("SPATIAL AUDIO")
                .size(13.0)
                .strong()
                .color(Palette::TEXT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
    ui.add_space(SP_MD);

    ui.horizontal(|ui| {
        draw_spatial_ring(ui, &pb.spatial, accent);
        ui.add_space(SP_XL);
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new(
                    "Balance directional clarity (Performance) vs wider room feel (Immersion).",
                )
                .size(12.0)
                .color(Palette::TEXT_DIM),
            );
            ui.add_space(SP_LG);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Performance")
                        .size(11.5)
                        .color(Palette::TEXT_DIM),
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
                        .size(11.5)
                        .color(Palette::TEXT_DIM),
                );
            });
            ui.add_space(SP_MD);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Distance")
                        .size(11.5)
                        .color(Palette::TEXT_DIM),
                );
                if ui
                    .add(
                        egui::Slider::new(&mut pb.spatial.distance, 0.0..=100.0)
                            .suffix("")
                            .max_decimals(0),
                    )
                    .changed()
                {
                    dirty = true;
                }
            });
        });
    });

    ui.add_space(SP_XL);
    ui.separator();
    ui.add_space(SP_XL);

    // Volume Boost + Smart Volume row
    ui.columns(2, |cols| {
        cols[0].label(
            egui::RichText::new("VOLUME BOOST")
                .size(13.0)
                .strong()
                .color(Palette::TEXT),
        );
        cols[0].add_space(SP_MD);
        cols[0].horizontal(|ui| {
            ui.label(
                egui::RichText::new("Gain")
                    .size(12.0)
                    .color(Palette::TEXT_DIM),
            );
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

        cols[1].horizontal(|ui| {
            if draw_toggle_switch(ui, &mut pb.smart_volume_enabled, accent) {
                dirty = true;
            }
            ui.label(
                egui::RichText::new("SMART VOLUME")
                    .size(13.0)
                    .strong()
                    .color(Palette::TEXT),
            );
        });
        cols[1].add_space(SP_MD);
        cols[1].horizontal(|ui| {
            ui.label(
                egui::RichText::new("Level")
                    .size(12.0)
                    .color(Palette::TEXT_DIM),
            );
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
fn draw_mic_page_body(ui: &mut egui::Ui, mic: &mut MicSettings, accent: egui::Color32) -> bool {
    let mut dirty = false;

    // Voice Noise Cancellation (original naming; no third-party branding)
    ui.horizontal(|ui| {
        if draw_toggle_switch(ui, &mut mic.ai_nc_enabled, accent) {
            dirty = true;
        }
        ui.label(
            egui::RichText::new("VOICE NOISE CANCELLATION")
                .size(13.0)
                .strong()
                .color(Palette::TEXT),
        );
    });
    ui.add_space(SP_MD);
    ui.horizontal(|ui| {
        let time = ui.ctx().input(|i| i.time);
        draw_live_waveform(ui, mic.ai_nc_enabled, mic.ai_nc_strength, accent, time);
        if mic.ai_nc_enabled {
            ui.ctx().request_repaint();
        }
        ui.add_space(SP_LG);
        ui.label(
            egui::RichText::new("Min")
                .size(11.5)
                .color(Palette::TEXT_DIM),
        );
        if ui
            .add(egui::Slider::new(&mut mic.ai_nc_strength, 0.0..=1.0).show_value(false))
            .changed()
        {
            dirty = true;
        }
        ui.label(
            egui::RichText::new("Max")
                .size(11.5)
                .color(Palette::TEXT_DIM),
        );
    });

    ui.add_space(SP_XL);
    ui.separator();
    ui.add_space(SP_XL);

    ui.columns(2, |cols| {
        // Noise Reduction
        cols[0].label(
            egui::RichText::new("NOISE REDUCTION")
                .size(13.0)
                .strong()
                .color(Palette::TEXT),
        );
        if mic.ai_nc_enabled {
            cols[0].label(
                egui::RichText::new("Paused while Voice Noise Cancellation is active")
                    .size(11.0)
                    .italics()
                    .color(Palette::TEXT_DIM),
            );
        }
        cols[0].add_space(SP_MD);
        cols[0].add_enabled_ui(!mic.ai_nc_enabled, |ui| {
            ui.horizontal(|ui| {
                if draw_toggle_switch(ui, &mut mic.nr_bg_enabled, accent) {
                    dirty = true;
                }
                ui.label("Background");
                if ui
                    .add(egui::Slider::new(&mut mic.nr_bg_level, 0.0..=1.0).max_decimals(2))
                    .changed()
                {
                    dirty = true;
                }
            });
            ui.add_space(SP_SM);
            ui.horizontal(|ui| {
                if draw_toggle_switch(ui, &mut mic.nr_impact_enabled, accent) {
                    dirty = true;
                }
                ui.label("Impact");
                if ui
                    .add(egui::Slider::new(&mut mic.nr_impact_level, 0.0..=1.0).max_decimals(2))
                    .changed()
                {
                    dirty = true;
                }
            });
        });

        // Noise Gate
        cols[1].horizontal(|ui| {
            if draw_toggle_switch(ui, &mut mic.gate_enabled, accent) {
                dirty = true;
            }
            ui.label(
                egui::RichText::new("NOISE GATE")
                    .size(13.0)
                    .strong()
                    .color(Palette::TEXT),
            );
        });
        cols[1].add_space(SP_MD);
        cols[1].horizontal(|ui| {
            ui.label("Threshold");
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
        cols[1].add_space(SP_SM);
        if cols[1]
            .checkbox(
                &mut mic.gate_auto,
                "Automatically compute the threshold for the noise gate.",
            )
            .changed()
        {
            dirty = true;
        }
    });

    ui.add_space(SP_XL);
    ui.separator();
    ui.add_space(SP_XL);

    // Compressor
    ui.horizontal(|ui| {
        if draw_toggle_switch(ui, &mut mic.compressor_enabled, accent) {
            dirty = true;
        }
        ui.label(
            egui::RichText::new("COMPRESSOR")
                .size(13.0)
                .strong()
                .color(Palette::TEXT),
        );
    });
    ui.add_space(SP_MD);
    ui.horizontal(|ui| {
        ui.label("Level");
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
    accent: egui::Color32,
) -> bool {
    let mut changed = false;
    let height = 210.0_f32;
    let width = ui.available_width().max(320.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, 6.0, Palette::METER_BG);
    painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0_f32, Palette::BORDER));

    let pad = 20.0_f32;
    let inner = rect.shrink(pad);

    // dB horizontal grid lines
    for db in [-12.0_f32, -6.0, 0.0, 6.0, 12.0] {
        let y = db_to_y(db, inner);
        let color = if db == 0.0 {
            Palette::BORDER
        } else {
            Palette::BORDER.linear_multiply(0.4)
        };
        painter.line_segment(
            [egui::pos2(inner.left(), y), egui::pos2(inner.right(), y)],
            egui::Stroke::new(1.0_f32, color),
        );
    }

    // Frequency vertical grid lines
    for freq in [
        50.0_f32, 100.0, 250.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0,
    ] {
        let x = freq_to_x(freq, inner);
        painter.line_segment(
            [egui::pos2(x, inner.top()), egui::pos2(x, inner.bottom())],
            egui::Stroke::new(1.0_f32, Palette::BORDER.linear_multiply(0.35)),
        );
    }

    // Handle dragging the nearest band node
    if enabled
        && (response.dragged() || response.clicked())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let mut best_idx = None;
        let mut best_dist = f32::MAX;
        for (i, band) in bands.iter().enumerate() {
            let bx = freq_to_x(band.freq_hz, inner);
            let by = db_to_y(band.gain_db, inner);
            let d = egui::pos2(bx, by).distance(pos);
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

    // Combined EQ curve
    let line_color = if enabled { accent } else { Palette::MUTED };
    let steps = 96;
    let mut points = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        #[allow(clippy::cast_precision_loss)]
        let t = i as f32 / steps as f32;
        let x = inner.width().mul_add(t, inner.left());
        let freq = x_to_freq(x, inner);
        let gain = combined_gain_db(freq, bands);
        points.push(egui::pos2(x, db_to_y(gain, inner)));
    }
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(2.0_f32, line_color),
    ));

    // Draggable band nodes
    for band in bands.iter() {
        let pos = egui::pos2(freq_to_x(band.freq_hz, inner), db_to_y(band.gain_db, inner));
        painter.circle_filled(pos, 7.0, Palette::TEXT);
        painter.circle_stroke(pos, 7.0, egui::Stroke::new(2.0_f32, line_color));
    }

    changed
}

fn draw_spatial_ring(ui: &mut egui::Ui, spatial: &SpatialSettings, accent: egui::Color32) {
    let size = 128.0_f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let base_r = size * 0.42;
    let scale = (spatial.distance / 100.0).clamp(0.4, 1.0);
    let ring_r = base_r * scale;
    let color = if spatial.enabled {
        accent
    } else {
        Palette::BORDER
    };

    painter.circle_stroke(center, base_r, egui::Stroke::new(1.0_f32, Palette::BORDER));
    painter.circle_stroke(center, ring_r, egui::Stroke::new(1.5_f32, color));
    painter.circle_filled(center, 7.0, Palette::TEXT_DIM);

    // 7 virtual speaker nodes arranged around the listener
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
    accent: egui::Color32,
    time: f64,
) {
    let width = 220.0_f32;
    let height = 40.0_f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let color = if enabled { accent } else { Palette::MUTED };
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

fn draw_toggle_switch(ui: &mut egui::Ui, on: &mut bool, accent: egui::Color32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(34.0, 18.0), egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let painter = ui.painter_at(rect);
    let bg = if *on { accent } else { Palette::PANEL_ALT };
    painter.rect_filled(rect, 9.0, bg);
    let knob_x = if *on {
        rect.right() - 9.0
    } else {
        rect.left() + 9.0
    };
    painter.circle_filled(egui::pos2(knob_x, rect.center().y), 6.5, Palette::TEXT);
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
