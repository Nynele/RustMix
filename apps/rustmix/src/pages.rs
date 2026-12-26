//! Open, less-boxed Sonar-style channel pages (`Game`, `Chat`, `Media`, `Aux`, `Mic`).
//!
//! Original `RustMix` layout, icons, names, and starter presets.
//! No third-party SteelSeries assets, text, or branding are copied.

use std::f32::consts::TAU;

use eframe::egui;
use rustmix_core::{
    ChannelId, ChannelPreset, EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MAX_Q, EQ_MIN_FREQ_HZ,
    EQ_MIN_GAIN_DB, EQ_MIN_Q, EqRegion, MAX_FAVORITE_SLOTS, ParametricEq, PresetOrigin,
    SpatialMode,
};
use rustmix_dsp::{ParametricEqProcessor, TestLoopbackState, log_frequency_axis};
use rustmix_virtual::DEFAULT_SAMPLE_RATE;

use crate::channel_state::{ChannelPagesState, playback_index};
use crate::theme::{Palette, channel_accent};
use crate::virtual_bridge::{ChannelTestKind, DspHookControls, MicTestCmd};

/// Active top-level navigation tab in `RustMix`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppTab {
    #[default]
    Mixer,
    Game,
    Chat,
    Media,
    Aux,
    Mic,
}

impl AppTab {
    pub const ALL: [Self; 6] = [
        Self::Mixer,
        Self::Game,
        Self::Chat,
        Self::Media,
        Self::Aux,
        Self::Mic,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mixer => "Mixer",
            Self::Game => "Game",
            Self::Chat => "Chat",
            Self::Media => "Media",
            Self::Aux => "Aux",
            Self::Mic => "Mic",
        }
    }

    pub const fn channel_id(self) -> Option<ChannelId> {
        match self {
            Self::Mixer => None,
            Self::Game => Some(ChannelId::Game),
            Self::Chat => Some(ChannelId::Chat),
            Self::Media => Some(ChannelId::Media),
            Self::Aux => Some(ChannelId::Aux),
            Self::Mic => Some(ChannelId::Mic),
        }
    }
}

/// Ephemeral UI state for the channel pages (search bar, dialogs, dragging).
#[derive(Default)]
pub struct PagesUiState {
    pub search_open: bool,
    pub search_query: String,
    pub show_save_dialog: bool,
    pub show_rename_dialog: bool,
    pub draft_preset_name: String,
    pub dragging_band: Option<usize>,
    pub dialog_error: Option<String>,
    pub dirty_save: bool,
}

/// Renders the clean top tab bar (`Mixer | Game | Chat | Media | Aux | Mic`).
pub fn draw_tab_bar(ui: &mut egui::Ui, active: &mut AppTab) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for tab in AppTab::ALL {
            if tab == AppTab::Game {
                ui.add_space(4.0);
                let (sep, _) = ui.allocate_exact_size(egui::vec2(1.0, 18.0), egui::Sense::hover());
                ui.painter().rect_filled(sep, 0.0, Palette::BORDER);
                ui.add_space(4.0);
            }
            let is_active = *active == tab;
            let accent = tab.channel_id().map_or(Palette::TEXT, channel_accent);
            let text_color = if is_active {
                Palette::TEXT
            } else {
                Palette::TEXT_DIM
            };
            let fill = if is_active {
                accent.gamma_multiply(0.18)
            } else {
                egui::Color32::TRANSPARENT
            };
            let btn = egui::Button::new(
                egui::RichText::new(tab.label())
                    .size(13.5)
                    .strong()
                    .color(text_color),
            )
            .fill(fill)
            .rounding(egui::Rounding::same(5.0))
            .min_size(egui::vec2(58.0, 28.0));

            let resp = ui.add(btn);
            if is_active {
                let underline = egui::Rect::from_min_max(
                    egui::pos2(resp.rect.left() + 8.0, resp.rect.bottom() - 2.5),
                    egui::pos2(resp.rect.right() - 8.0, resp.rect.bottom() - 0.5),
                );
                ui.painter().rect_filled(underline, 1.0, accent);
            }
            if resp.clicked() {
                *active = tab;
            }
        }
    });
}

/// Draw a sleek open toggle pill switch (less boxy than checkboxes).
fn toggle_switch(ui: &mut egui::Ui, on: &mut bool, accent: egui::Color32) -> egui::Response {
    let desired = egui::vec2(38.0, 20.0);
    let (rect, mut response) = ui.allocate_exact_size(desired, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
    let track_color = if *on { accent } else { Palette::PANEL_ALT };
    let radius = rect.height() * 0.5;
    let painter = ui.painter();
    painter.rect_filled(rect, radius, track_color);
    let thumb_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
    painter.circle_filled(
        egui::pos2(thumb_x, rect.center().y),
        radius - 3.0,
        Palette::TEXT,
    );
    response
}

/// Draw an open section header separated only by subtle whitespace + thin underline.
fn section_header(
    ui: &mut egui::Ui,
    title: &str,
    enabled: &mut bool,
    accent: egui::Color32,
    right_content: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= toggle_switch(ui, enabled, accent).changed();
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(title)
                .size(13.0)
                .strong()
                .color(if *enabled {
                    Palette::TEXT
                } else {
                    Palette::TEXT_DIM
                }),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(14.0);
            right_content(ui);
        });
    });
    changed
}

/// Subtle horizontal hairline divider for open, unboxed layout rhythm.
fn hairline(ui: &mut egui::Ui) {
    ui.add_space(6.0);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 0.0, Palette::BORDER.gamma_multiply(0.55));
    ui.add_space(8.0);
}

/// Render a full playback channel page (`Game`, `Chat`, `Media`, or `Aux`).
#[allow(clippy::too_many_lines)]
pub fn draw_playback_page(
    ui: &mut egui::Ui,
    channel: ChannelId,
    state: &mut ChannelPagesState,
    ui_state: &mut PagesUiState,
    dsp: Option<&DspHookControls>,
) {
    let Some(idx) = playback_index(channel) else {
        return;
    };
    let accent = channel_accent(channel);
    ui.visuals_mut().selection.bg_fill = accent;

    // 1) Shared Preset Bar (active preset, search, 9 favorites, test buttons)
    draw_playback_preset_bar(ui, channel, idx, accent, state, ui_state, dsp);
    hairline(ui);

    // 2) Parametric EQ section
    let mut reset_eq = false;
    let eq_changed_toggle = section_header(
        ui,
        "EQUALIZER",
        &mut state.playback_eqs[idx].enabled,
        accent,
        |ui| {
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new("Reset")
                            .size(11.5)
                            .color(Palette::TEXT_DIM),
                    )
                    .fill(egui::Color32::TRANSPARENT),
                )
                .clicked()
            {
                reset_eq = true;
            }
        },
    );
    if reset_eq {
        state.playback_eqs[idx].reset();
        state.active_playback_presets[idx] = "custom".to_owned();
        ui_state.dirty_save = true;
    }
    if eq_changed_toggle {
        ui_state.dirty_save = true;
    }

    ui.add_space(6.0);
    let eq_modified = draw_eq_graph(
        ui,
        &mut state.playback_eqs[idx],
        accent,
        &mut ui_state.dragging_band,
    );
    if eq_modified {
        state.active_playback_presets[idx] = "custom".to_owned();
        ui_state.dirty_save = true;
    }

    ui.add_space(10.0);
    if draw_eq_macro_sliders(ui, &mut state.playback_eqs[idx], accent) {
        state.active_playback_presets[idx] = "custom".to_owned();
        ui_state.dirty_save = true;
    }

    hairline(ui);

    // 3) Spatial Audio section (open layout: soundstage visual left, sliders right)
    let mut mode = state.playback_effects[idx].spatial.mode;
    let sp_toggle = section_header(
        ui,
        "SPATIAL AUDIO",
        &mut state.playback_effects[idx].spatial.enabled,
        accent,
        |ui| {
            let speaker_btn = egui::Button::new(
                egui::RichText::new("Speaker")
                    .size(11.5)
                    .color(if mode == SpatialMode::Speaker {
                        Palette::BG
                    } else {
                        Palette::TEXT_DIM
                    })
                    .strong(),
            )
            .fill(if mode == SpatialMode::Speaker {
                accent
            } else {
                Palette::PANEL_ALT
            })
            .rounding(egui::Rounding::same(4.0));
            if ui.add(speaker_btn).clicked() {
                mode = SpatialMode::Speaker;
            }

            let hp_btn = egui::Button::new(
                egui::RichText::new("Headphone")
                    .size(11.5)
                    .color(if mode == SpatialMode::Headphone {
                        Palette::BG
                    } else {
                        Palette::TEXT_DIM
                    })
                    .strong(),
            )
            .fill(if mode == SpatialMode::Headphone {
                accent
            } else {
                Palette::PANEL_ALT
            })
            .rounding(egui::Rounding::same(4.0));
            if ui.add(hp_btn).clicked() {
                mode = SpatialMode::Headphone;
            }
        },
    );
    if mode != state.playback_effects[idx].spatial.mode || sp_toggle {
        state.playback_effects[idx].spatial.mode = mode;
        ui_state.dirty_save = true;
    }

    ui.add_space(8.0);
    let sp_enabled = state.playback_effects[idx].spatial.enabled;
    ui.horizontal(|ui| {
        draw_spatial_ring(
            ui,
            accent,
            sp_enabled,
            state.playback_effects[idx].spatial.mode,
            state.playback_effects[idx].spatial.tuning,
            state.playback_effects[idx].spatial.distance,
        );
        ui.add_space(24.0);
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new("Tuning")
                    .size(12.5)
                    .strong()
                    .color(if sp_enabled {
                        Palette::TEXT
                    } else {
                        Palette::TEXT_DIM
                    }),
            );
            ui.label(
                egui::RichText::new(
                    "Shift toward Performance for tighter focus, or Immersion for a wider stereo stage.",
                )
                .size(11.5)
                .color(Palette::TEXT_DIM),
            );
            ui.add_space(10.0);

            ui.add_enabled_ui(sp_enabled, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Performance")
                            .size(11.5)
                            .color(Palette::TEXT_DIM),
                    );
                    let mut tuning = state.playback_effects[idx].spatial.tuning;
                    ui.spacing_mut().slider_width = 300.0;
                    let slider = egui::Slider::new(&mut tuning, -1.0..=1.0)
                        .show_value(false)
                        .trailing_fill(true);
                    if ui.add(slider).changed() {
                        state.playback_effects[idx].spatial.set_tuning(tuning);
                        ui_state.dirty_save = true;
                    }
                    ui.label(
                        egui::RichText::new("Immersion")
                            .size(11.5)
                            .color(Palette::TEXT_DIM),
                    );
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [74.0, 18.0],
                        egui::Label::new(
                            egui::RichText::new("Distance")
                                .size(11.5)
                                .color(Palette::TEXT_DIM),
                        ),
                    );
                    let mut dist_pct = state.playback_effects[idx].spatial.distance * 100.0;
                    ui.spacing_mut().slider_width = 300.0;
                    let slider = egui::Slider::new(&mut dist_pct, 0.0..=100.0)
                        .show_value(false)
                        .trailing_fill(true);
                    if ui.add(slider).changed() {
                        state.playback_effects[idx]
                            .spatial
                            .set_distance(dist_pct / 100.0);
                        ui_state.dirty_save = true;
                    }
                    ui.label(
                        egui::RichText::new(format!("{dist_pct:.0}"))
                            .size(11.5)
                            .monospace()
                            .color(Palette::TEXT),
                    );
                });
            });
        });
    });

    hairline(ui);

    // 4) Bottom open two-column split: Volume Boost | Smart Volume
    ui.columns(2, |cols| {
        let left = &mut cols[0];
        if section_header(
            left,
            "VOLUME BOOST",
            &mut state.playback_effects[idx].volume_boost.enabled,
            accent,
            |_| {},
        ) {
            ui_state.dirty_save = true;
        }
        left.add_space(6.0);
        let boost_on = state.playback_effects[idx].volume_boost.enabled;
        left.add_enabled_ui(boost_on, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Gain")
                        .size(11.5)
                        .color(Palette::TEXT_DIM),
                );
                let mut gain = state.playback_effects[idx].volume_boost.gain_db;
                ui.spacing_mut().slider_width = (ui.available_width() - 72.0).max(160.0);
                if ui
                    .add(
                        egui::Slider::new(&mut gain, 0.0..=12.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                {
                    state.playback_effects[idx].volume_boost.set_gain_db(gain);
                    ui_state.dirty_save = true;
                }
                ui.label(
                    egui::RichText::new(format!("{gain:.1} dB"))
                        .size(11.5)
                        .monospace()
                        .color(Palette::TEXT),
                );
            });
        });

        let right = &mut cols[1];
        if section_header(
            right,
            "SMART VOLUME",
            &mut state.playback_effects[idx].smart_volume.enabled,
            accent,
            |_| {},
        ) {
            ui_state.dirty_save = true;
        }
        right.add_space(6.0);
        let smart_on = state.playback_effects[idx].smart_volume.enabled;
        right.add_enabled_ui(smart_on, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Level")
                        .size(11.5)
                        .color(Palette::TEXT_DIM),
                );
                let mut amount = state.playback_effects[idx].smart_volume.amount;
                ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(140.0);
                if ui
                    .add(
                        egui::Slider::new(&mut amount, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                {
                    state.playback_effects[idx].smart_volume.set_amount(amount);
                    ui_state.dirty_save = true;
                }
                ui.label(
                    egui::RichText::new(format!("{amount:.2}"))
                        .size(11.5)
                        .monospace()
                        .color(Palette::TEXT),
                );
            });
        });
    });

    // Sync live DSP hooks every frame when modified.
    if let Some(dsp) = dsp {
        if let Ok(mut eqs) = dsp.channel_eqs.lock()
            && eqs[idx] != state.playback_eqs[idx]
        {
            eqs[idx] = state.playback_eqs[idx].clone();
        }
        if let Ok(mut fxs) = dsp.channel_effects.lock()
            && fxs[idx] != state.playback_effects[idx]
        {
            fxs[idx] = state.playback_effects[idx];
        }
    }

    draw_playback_preset_dialogs(ui.ctx(), channel, idx, state, ui_state);
}

/// Shared preset bar for playback channels (selector, star, menu, search, 9 favorites, test tones).
#[allow(clippy::too_many_lines)]
fn draw_playback_preset_bar(
    ui: &mut egui::Ui,
    channel: ChannelId,
    idx: usize,
    accent: egui::Color32,
    state: &mut ChannelPagesState,
    ui_state: &mut PagesUiState,
    dsp: Option<&DspHookControls>,
) {
    let active_id = state.active_playback_presets[idx].clone();
    let active_name = state.active_playback_preset_name(idx);
    let fav_slot = state.is_playback_favorited(channel, &active_id);
    let fav_count = state.preset_library.favorite_count(channel);

    ui.horizontal(|ui| {
        // Active preset badge + selector dropdown
        let (badge, _) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::hover());
        ui.painter().rect_filled(badge, 6.0, accent);
        ui.painter().text(
            badge.center(),
            egui::Align2::CENTER_CENTER,
            channel_badge_glyph(channel),
            egui::FontId::proportional(15.0),
            Palette::BG,
        );

        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new("PRESET")
                    .size(9.5)
                    .strong()
                    .color(Palette::TEXT_DIM),
            );
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt(("preset_select", idx))
                    .selected_text(
                        egui::RichText::new(&active_name)
                            .size(13.0)
                            .strong()
                            .color(Palette::TEXT),
                    )
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        let ids: Vec<(String, String, bool)> = state
                            .preset_library
                            .search(channel, "")
                            .into_iter()
                            .map(|p| {
                                (
                                    p.id.clone(),
                                    p.name.clone(),
                                    p.origin == PresetOrigin::Custom,
                                )
                            })
                            .collect();
                        for (id, name, is_custom) in ids {
                            let label = if is_custom {
                                format!("{name} (Custom)")
                            } else {
                                name
                            };
                            if ui.selectable_label(id == active_id, label).clicked() {
                                state.apply_playback_preset(idx, &id);
                                ui_state.dirty_save = true;
                            }
                        }
                    });

                // Favorite star toggle
                let star_label = if fav_slot.is_some() { "★" } else { "☆" };
                if ui
                    .button(egui::RichText::new(star_label).size(14.0).color(
                        if fav_slot.is_some() {
                            accent
                        } else {
                            Palette::TEXT_DIM
                        },
                    ))
                    .on_hover_text("Toggle favorite")
                    .clicked()
                {
                    if let Some(slot) = fav_slot {
                        let _ = state.preset_library.set_favorite_slot(channel, slot, None);
                        ui_state.dirty_save = true;
                    } else if state.preset_library.get(&active_id).is_some() {
                        let free = state
                            .next_free_playback_slot(channel)
                            .or(Some(0))
                            .unwrap_or(0);
                        let _ = state.preset_library.set_favorite_slot(
                            channel,
                            free,
                            Some(active_id.clone()),
                        );
                        ui_state.dirty_save = true;
                    }
                }

                // Preset actions menu (Save / Rename / Delete)
                ui.menu_button("...", |ui| {
                    if ui.button("Save as custom…").clicked() {
                        ui_state.draft_preset_name = String::new();
                        ui_state.dialog_error = None;
                        ui_state.show_save_dialog = true;
                        ui.close_menu();
                    }
                    let is_custom = state
                        .preset_library
                        .get(&active_id)
                        .is_some_and(|p| p.origin == PresetOrigin::Custom);
                    if ui
                        .add_enabled(is_custom, egui::Button::new("Rename…"))
                        .clicked()
                    {
                        ui_state.draft_preset_name = active_name.clone();
                        ui_state.dialog_error = None;
                        ui_state.show_rename_dialog = true;
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(is_custom, egui::Button::new("Delete custom"))
                        .clicked()
                    {
                        let _ = state.preset_library.remove_custom(&active_id);
                        state.active_playback_presets[idx] = "custom".to_owned();
                        ui_state.dirty_save = true;
                        ui.close_menu();
                    }
                });

                // Search toggle
                if ui
                    .add(
                        egui::Button::new(egui::RichText::new("Search").size(11.5).color(
                            if ui_state.search_open {
                                accent
                            } else {
                                Palette::TEXT_DIM
                            },
                        ))
                        .fill(if ui_state.search_open {
                            accent.gamma_multiply(0.16)
                        } else {
                            Palette::PANEL_ALT
                        }),
                    )
                    .clicked()
                {
                    ui_state.search_open = !ui_state.search_open;
                }
            });
        });

        ui.add_space(16.0);

        // Favorites (N/9) row
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new(format!("FAVORITES ({fav_count}/{MAX_FAVORITE_SLOTS})"))
                    .size(9.5)
                    .strong()
                    .color(Palette::TEXT_DIM),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let slots: Vec<Option<(String, String)>> = state
                    .preset_library
                    .favorite_slots(channel)
                    .into_iter()
                    .map(|opt| opt.map(|p| (p.id.clone(), p.name.clone())))
                    .collect();
                for slot_opt in slots {
                    if let Some((pid, pname)) = slot_opt {
                        let is_curr = pid == active_id;
                        let short: String = pname.chars().take(6).collect();
                        let resp = ui
                            .add_sized(
                                [54.0, 26.0],
                                egui::Button::new(
                                    egui::RichText::new(short).size(10.0).color(if is_curr {
                                        Palette::BG
                                    } else {
                                        Palette::TEXT
                                    }),
                                )
                                .fill(if is_curr { accent } else { Palette::PANEL_ALT })
                                .rounding(egui::Rounding::same(4.0)),
                            )
                            .on_hover_text(pname);
                        if resp.clicked() {
                            state.apply_playback_preset(idx, &pid);
                            ui_state.dirty_save = true;
                        }
                    } else {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(48.0, 26.0), egui::Sense::hover());
                        ui.painter().rect_stroke(
                            r,
                            4.0,
                            egui::Stroke::new(1.0, Palette::BORDER.gamma_multiply(0.55)),
                        );
                    }
                }
            });
        });

        // Right-aligned live TEST buttons (synthesized tones through this channel's live DSP!)
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("TEST")
                        .size(9.5)
                        .strong()
                        .color(Palette::TEXT_DIM),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (label, kind) in [
                        ("Bass", ChannelTestKind::Bass),
                        ("Voice", ChannelTestKind::Voice),
                        ("Ping", ChannelTestKind::Ping),
                        ("Sweep", ChannelTestKind::Sweep),
                    ] {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(label).size(10.5).color(Palette::TEXT),
                                )
                                .fill(Palette::PANEL_ALT)
                                .rounding(egui::Rounding::same(4.0)),
                            )
                            .on_hover_text("Plays through this channel's live EQ & effects")
                            .clicked()
                            && let Some(dsp) = dsp
                        {
                            dsp.trigger_test_tone(idx, kind);
                        }
                    }
                });
            });
        });
    });

    // Expandable live preset search strip
    if ui_state.search_open {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Find:")
                    .size(11.5)
                    .color(Palette::TEXT_DIM),
            );
            ui.add_sized(
                [220.0, 22.0],
                egui::TextEdit::singleline(&mut ui_state.search_query).hint_text("Filter presets…"),
            );
            let matches: Vec<(String, String)> = state
                .preset_library
                .search(channel, &ui_state.search_query)
                .into_iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            for (pid, pname) in matches.into_iter().take(6) {
                if ui.selectable_label(pid == active_id, pname).clicked() {
                    state.apply_playback_preset(idx, &pid);
                    ui_state.dirty_save = true;
                }
            }
        });
    }
}

fn draw_playback_preset_dialogs(
    ctx: &egui::Context,
    channel: ChannelId,
    idx: usize,
    state: &mut ChannelPagesState,
    ui_state: &mut PagesUiState,
) {
    if ui_state.show_save_dialog {
        let mut open = true;
        egui::Window::new("Save Custom Preset")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut ui_state.draft_preset_name)
                        .hint_text("Preset name"),
                );
                if let Some(err) = ui_state.dialog_error.as_deref() {
                    ui.label(egui::RichText::new(err).size(11.0).color(Palette::DANGER));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        let name = ui_state.draft_preset_name.trim().to_owned();
                        if name.is_empty() {
                            ui_state.dialog_error = Some("Name cannot be empty.".to_owned());
                        } else {
                            let slug: String = name
                                .to_ascii_lowercase()
                                .chars()
                                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                                .collect();
                            let id = format!("custom.{channel:?}.{slug}").to_ascii_lowercase();
                            let preset = ChannelPreset::custom(
                                id.clone(),
                                name,
                                channel,
                                state.playback_eqs[idx].clone(),
                                state.playback_effects[idx],
                            );
                            match state.preset_library.add_custom(preset) {
                                Ok(()) => {
                                    state.active_playback_presets[idx] = id;
                                    ui_state.show_save_dialog = false;
                                    ui_state.dirty_save = true;
                                }
                                Err(e) => ui_state.dialog_error = Some(e.to_string()),
                            }
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        ui_state.show_save_dialog = false;
                    }
                });
            });
        if !open {
            ui_state.show_save_dialog = false;
        }
    }

    if ui_state.show_rename_dialog {
        let mut open = true;
        egui::Window::new("Rename Custom Preset")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut ui_state.draft_preset_name)
                        .hint_text("New name"),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Rename").clicked() {
                        let name = ui_state.draft_preset_name.trim().to_owned();
                        let active_id = state.active_playback_presets[idx].clone();
                        if !name.is_empty()
                            && let Some(p) = state
                                .preset_library
                                .presets
                                .iter_mut()
                                .find(|p| p.id == active_id && p.origin == PresetOrigin::Custom)
                        {
                            p.name = name;
                            ui_state.show_rename_dialog = false;
                            ui_state.dirty_save = true;
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        ui_state.show_rename_dialog = false;
                    }
                });
            });
        if !open {
            ui_state.show_rename_dialog = false;
        }
    }
}

/// Interactive ±12 dB logarithmic (20 Hz–20 kHz) parametric EQ curve graph.
#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
fn draw_eq_graph(
    ui: &mut egui::Ui,
    eq: &mut ParametricEq,
    accent: egui::Color32,
    dragging: &mut Option<usize>,
) -> bool {
    let mut changed = false;

    // Region labels bar (open subtle labels, not boxed cards)
    ui.horizontal(|ui| {
        let total_w = ui.available_width() - 42.0;
        ui.add_space(40.0);
        for region in EqRegion::ALL {
            let w = total_w / 6.0;
            ui.allocate_ui(egui::vec2(w, 16.0), |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        egui::RichText::new(region.label().to_ascii_uppercase())
                            .size(9.5)
                            .color(Palette::TEXT_DIM),
                    );
                });
            });
        }
    });

    let desired_h = 220.0_f32;
    let (full_rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), desired_h),
        egui::Sense::click_and_drag(),
    );
    let plot_rect = egui::Rect::from_min_max(
        egui::pos2(full_rect.left() + 42.0, full_rect.top() + 8.0),
        egui::pos2(full_rect.right() - 22.0, full_rect.bottom() - 22.0),
    );
    let painter = ui.painter_at(full_rect);
    painter.rect_filled(plot_rect, 4.0, Palette::METER_BG);

    let min_ln = EQ_MIN_FREQ_HZ.ln();
    let max_ln = EQ_MAX_FREQ_HZ.ln();
    let freq_to_x = |f: f32| -> f32 {
        let t = (f.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ).ln() - min_ln) / (max_ln - min_ln);
        plot_rect.width().mul_add(t, plot_rect.left())
    };
    let x_to_freq = |x: f32| -> f32 {
        let t = ((x - plot_rect.left()) / plot_rect.width()).clamp(0.0, 1.0);
        t.mul_add(max_ln - min_ln, min_ln).exp()
    };
    let db_to_y = |db: f32| -> f32 {
        let t = (EQ_MAX_GAIN_DB - db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB))
            / (EQ_MAX_GAIN_DB - EQ_MIN_GAIN_DB);
        plot_rect.height().mul_add(t, plot_rect.top())
    };
    let y_to_db = |y: f32| -> f32 {
        let t = ((y - plot_rect.top()) / plot_rect.height()).clamp(0.0, 1.0);
        t.mul_add(-(EQ_MAX_GAIN_DB - EQ_MIN_GAIN_DB), EQ_MAX_GAIN_DB)
    };

    // Horizontal dB gridlines
    for db in [12.0_f32, 6.0, 0.0, -6.0, -12.0] {
        let y = db_to_y(db);
        let stroke = if db == 0.0 {
            egui::Stroke::new(1.2, Palette::BORDER)
        } else {
            egui::Stroke::new(0.6, Palette::BORDER.gamma_multiply(0.35))
        };
        painter.line_segment(
            [
                egui::pos2(plot_rect.left(), y),
                egui::pos2(plot_rect.right(), y),
            ],
            stroke,
        );
        let lbl = if db > 0.0 {
            format!("+{db:.0} dB")
        } else {
            format!("{db:.0} dB")
        };
        painter.text(
            egui::pos2(plot_rect.left() - 6.0, y),
            egui::Align2::RIGHT_CENTER,
            lbl,
            egui::FontId::proportional(9.5),
            Palette::TEXT_DIM,
        );
    }

    // Vertical frequency gridlines
    for (freq, lbl) in [
        (20.0_f32, "20Hz"),
        (50.0, "50Hz"),
        (100.0, "100Hz"),
        (200.0, "200Hz"),
        (500.0, "500Hz"),
        (1_000.0, "1kHz"),
        (2_000.0, "2kHz"),
        (5_000.0, "5kHz"),
        (10_000.0, "10kHz"),
        (20_000.0, "20kHz"),
    ] {
        let x = freq_to_x(freq);
        painter.line_segment(
            [
                egui::pos2(x, plot_rect.top()),
                egui::pos2(x, plot_rect.bottom()),
            ],
            egui::Stroke::new(0.6, Palette::BORDER.gamma_multiply(0.35)),
        );
        painter.text(
            egui::pos2(x, plot_rect.bottom() + 10.0),
            egui::Align2::CENTER_CENTER,
            lbl,
            egui::FontId::proportional(9.5),
            Palette::TEXT_DIM,
        );
    }

    // Compute exact real transfer-function response curve via rustmix-dsp.
    let mut eval_proc = ParametricEqProcessor::new(DEFAULT_SAMPLE_RATE, 1).ok();
    let freqs = log_frequency_axis(160);
    let curve_db = if let Some(ref mut proc) = eval_proc {
        proc.update_params(eq);
        proc.response_curve_db(&freqs)
    } else {
        vec![0.0; freqs.len()]
    };
    let line_color = if eq.enabled {
        accent
    } else {
        Palette::TEXT_DIM.gamma_multiply(0.6)
    };
    let points: Vec<egui::Pos2> = freqs
        .iter()
        .zip(curve_db.iter())
        .map(|(&f, &db)| egui::pos2(freq_to_x(f), db_to_y(db)))
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(2.2, line_color),
    ));

    // Band node colors (original subtle palette)
    const NODE_COLORS: [egui::Color32; 6] = [
        egui::Color32::from_rgb(164, 128, 255),
        egui::Color32::from_rgb(98, 176, 255),
        egui::Color32::from_rgb(96, 214, 194),
        egui::Color32::from_rgb(240, 122, 168),
        egui::Color32::from_rgb(245, 134, 86),
        egui::Color32::from_rgb(242, 196, 92),
    ];

    // Pointer interaction for dragging nodes (X = freq, Y = gain) + scroll wheel for Q
    if let Some(pointer_pos) = response.interact_pointer_pos() {
        if response.drag_started() {
            let nearest = eq
                .bands
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let p = egui::pos2(freq_to_x(b.frequency_hz), db_to_y(b.gain_db));
                    (i, p.distance(pointer_pos))
                })
                .filter(|(_, d)| *d < 18.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);
            *dragging = nearest;
        }
        if response.dragged()
            && let Some(idx) = *dragging
            && let Some(band) = eq.bands.get_mut(idx)
        {
            band.set_frequency_hz(x_to_freq(pointer_pos.x));
            band.set_gain_db(y_to_db(pointer_pos.y));
            changed = true;
        }
    }
    if response.drag_stopped() {
        *dragging = None;
    }

    // Hover scroll to adjust Q on nearest band
    if let Some(hover_pos) = response.hover_pos() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.1
            && let Some(idx) = eq
                .bands
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let p = egui::pos2(freq_to_x(b.frequency_hz), db_to_y(b.gain_db));
                    (i, p.distance(hover_pos))
                })
                .filter(|(_, d)| *d < 20.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        {
            let next_q = (eq.bands[idx].q + scroll * 0.015).clamp(EQ_MIN_Q, EQ_MAX_Q);
            eq.bands[idx].set_q(next_q);
            changed = true;
        }
    }

    // Draw draggable nodes + live readout tooltip
    for (i, band) in eq.bands.iter().enumerate() {
        let center = egui::pos2(freq_to_x(band.frequency_hz), db_to_y(band.gain_db));
        let color = if eq.enabled {
            NODE_COLORS[i % NODE_COLORS.len()]
        } else {
            Palette::MUTED
        };
        let radius = if *dragging == Some(i) { 7.5 } else { 5.5 };
        painter.circle_filled(center, radius, color);
        painter.circle_stroke(center, radius, egui::Stroke::new(1.5, Palette::BG));

        if *dragging == Some(i) {
            let freq_txt = if band.frequency_hz >= 1_000.0 {
                format!("{:.2} kHz", band.frequency_hz / 1_000.0)
            } else {
                format!("{:.0} Hz", band.frequency_hz)
            };
            painter.text(
                egui::pos2(center.x, (center.y - 16.0).max(plot_rect.top() + 10.0)),
                egui::Align2::CENTER_BOTTOM,
                format!("{freq_txt}  {:+.1} dB  Q{:.2}", band.gain_db, band.q),
                egui::FontId::monospace(10.0),
                Palette::TEXT,
            );
        }
    }

    changed
}

/// Bass / Voice / Treble macro sliders below the EQ curve.
fn draw_eq_macro_sliders(ui: &mut egui::Ui, eq: &mut ParametricEq, accent: egui::Color32) -> bool {
    let mut changed = false;
    let enabled = eq.enabled;
    ui.add_enabled_ui(enabled, |ui| {
        ui.columns(3, |cols| {
            let mut bass = eq.macros.bass_db;
            if macro_slider(&mut cols[0], "Bass", &mut bass, accent) {
                eq.macros.set_bass_db(bass);
                changed = true;
            }
            let mut voice = eq.macros.voice_db;
            if macro_slider(&mut cols[1], "Voice", &mut voice, accent) {
                eq.macros.set_voice_db(voice);
                changed = true;
            }
            let mut treble = eq.macros.treble_db;
            if macro_slider(&mut cols[2], "Treble", &mut treble, accent) {
                eq.macros.set_treble_db(treble);
                changed = true;
            }
        });
    });
    changed
}

fn macro_slider(ui: &mut egui::Ui, label: &str, value: &mut f32, _accent: egui::Color32) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized(
            [42.0, 18.0],
            egui::Label::new(
                egui::RichText::new(label)
                    .size(11.5)
                    .color(Palette::TEXT_DIM),
            ),
        );
        ui.spacing_mut().slider_width = (ui.available_width() - 88.0).max(90.0);
        let resp = ui.add(
            egui::Slider::new(value, EQ_MIN_GAIN_DB..=EQ_MAX_GAIN_DB)
                .show_value(false)
                .trailing_fill(true),
        );
        if resp.changed() {
            changed = true;
        }
        ui.label(
            egui::RichText::new(format!("{value:+.1} dB"))
                .size(11.0)
                .monospace()
                .color(Palette::TEXT),
        );
    });
    changed
}

/// Subtle circular soundstage visual for Spatial Audio reacting to Mode, Tuning & Distance.
fn draw_spatial_ring(
    ui: &mut egui::Ui,
    accent: egui::Color32,
    enabled: bool,
    mode: SpatialMode,
    tuning: f32,
    distance: f32,
) {
    let size = 128.0_f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let max_r = size * 0.44;
    painter.circle_filled(center, max_r + 4.0, Palette::METER_BG);
    painter.circle_stroke(
        center,
        max_r,
        egui::Stroke::new(1.0, Palette::BORDER.gamma_multiply(0.5)),
    );

    let ring_r = max_r * distance.mul_add(0.45, 0.45);
    let color = if enabled {
        accent
    } else {
        Palette::TEXT_DIM.gamma_multiply(0.4)
    };
    let count = match mode {
        SpatialMode::Headphone => 6,
        SpatialMode::Speaker => 4,
    };
    for i in 0..count {
        #[allow(clippy::cast_precision_loss)]
        let angle = (i as f32 / count as f32) * TAU - std::f32::consts::FRAC_PI_2;
        let spread = tuning.mul_add(0.08, 1.0);
        let p = egui::pos2(
            (ring_r * spread).mul_add(angle.cos(), center.x),
            (ring_r * spread).mul_add(angle.sin(), center.y),
        );
        painter.circle_stroke(p, 5.5, egui::Stroke::new(1.2, color));
        painter.circle_filled(p, 2.0, color);
    }
    // Center listener dot
    painter.circle_filled(center, 7.0, Palette::PANEL_ALT);
    painter.circle_stroke(center, 7.0, egui::Stroke::new(1.5, color));
}

/// Render the Mic page with honest adaptive noise cancellation, live waveform,
/// noise reduction, noise gate, compressor, meters, and record/playback test.
#[allow(clippy::too_many_lines)]
pub fn draw_mic_page(
    ui: &mut egui::Ui,
    state: &mut ChannelPagesState,
    ui_state: &mut PagesUiState,
    dsp: Option<&DspHookControls>,
) {
    let accent = channel_accent(ChannelId::Mic);
    ui.visuals_mut().selection.bg_fill = accent;

    // 1) Mic Preset Bar + live Test Record / Play buttons
    draw_mic_preset_bar(ui, accent, state, ui_state, dsp);
    hairline(ui);

    // 2) Adaptive Noise Cancellation (honest naming — no Clearcast branding!)
    if section_header(
        ui,
        "ADAPTIVE NOISE CANCELLATION",
        &mut state.mic_config.noise_cancellation.enabled,
        accent,
        |ui| {
            ui.label(
                egui::RichText::new("Real-time local DSP suppressor (no cloud)")
                    .size(11.0)
                    .color(Palette::TEXT_DIM),
            );
        },
    ) {
        ui_state.dirty_save = true;
    }

    ui.add_space(6.0);
    let nc_on = state.mic_config.noise_cancellation.enabled;
    let waveform = dsp.map_or_else(Vec::new, DspHookControls::snapshot_waveform);
    ui.horizontal(|ui| {
        draw_live_waveform(ui, &waveform, accent, nc_on);
        ui.add_space(18.0);
        ui.add_enabled_ui(nc_on, |ui| {
            ui.label(
                egui::RichText::new("Min")
                    .size(11.5)
                    .color(Palette::TEXT_DIM),
            );
            let mut strength = state.mic_config.noise_cancellation.intensity;
            ui.spacing_mut().slider_width = (ui.available_width() - 56.0).max(200.0);
            if ui
                .add(
                    egui::Slider::new(&mut strength, 0.0..=1.0)
                        .show_value(false)
                        .trailing_fill(true),
                )
                .changed()
            {
                state.mic_config.noise_cancellation.intensity = strength.clamp(0.0, 1.0);
                ui_state.dirty_save = true;
            }
            ui.label(
                egui::RichText::new("Max")
                    .size(11.5)
                    .color(Palette::TEXT_DIM),
            );
        });
    });

    hairline(ui);

    // 3) Noise Reduction | Noise Gate (open two-column split)
    ui.columns(2, |cols| {
        let left = &mut cols[0];
        left.label(
            egui::RichText::new("NOISE REDUCTION")
                .size(13.0)
                .strong()
                .color(if nc_on {
                    Palette::TEXT_DIM
                } else {
                    Palette::TEXT
                }),
        );
        if nc_on {
            left.label(
                egui::RichText::new("Disabled while Adaptive Noise Cancellation is active.")
                    .size(11.0)
                    .color(Palette::TEXT_DIM),
            );
        }
        left.add_space(6.0);
        left.add_enabled_ui(!nc_on, |ui| {
            ui.horizontal(|ui| {
                if toggle_switch(
                    ui,
                    &mut state.mic_config.background_reduction.enabled,
                    accent,
                )
                .changed()
                {
                    ui_state.dirty_save = true;
                }
                ui.add_sized(
                    [74.0, 18.0],
                    egui::Label::new(
                        egui::RichText::new("Background")
                            .size(11.5)
                            .color(Palette::TEXT_DIM),
                    ),
                );
                let mut amt = state.mic_config.background_reduction.amount;
                ui.spacing_mut().slider_width = (ui.available_width() - 58.0).max(140.0);
                if ui
                    .add(
                        egui::Slider::new(&mut amt, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                {
                    state.mic_config.background_reduction.amount = amt.clamp(0.0, 1.0);
                    ui_state.dirty_save = true;
                }
                ui.label(
                    egui::RichText::new(format!("{amt:.2}"))
                        .size(11.0)
                        .monospace()
                        .color(Palette::TEXT),
                );
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if toggle_switch(ui, &mut state.mic_config.impact_reduction.enabled, accent)
                    .changed()
                {
                    ui_state.dirty_save = true;
                }
                ui.add_sized(
                    [74.0, 18.0],
                    egui::Label::new(
                        egui::RichText::new("Impact")
                            .size(11.5)
                            .color(Palette::TEXT_DIM),
                    ),
                );
                let mut amt = state.mic_config.impact_reduction.amount;
                ui.spacing_mut().slider_width = (ui.available_width() - 58.0).max(140.0);
                if ui
                    .add(
                        egui::Slider::new(&mut amt, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                {
                    state.mic_config.impact_reduction.amount = amt.clamp(0.0, 1.0);
                    ui_state.dirty_save = true;
                }
                ui.label(
                    egui::RichText::new(format!("{amt:.2}"))
                        .size(11.0)
                        .monospace()
                        .color(Palette::TEXT),
                );
            });
        });

        let right = &mut cols[1];
        if section_header(
            right,
            "NOISE GATE",
            &mut state.mic_config.noise_gate.enabled,
            accent,
            |_| {},
        ) {
            ui_state.dirty_save = true;
        }
        right.add_space(6.0);
        let gate_on = state.mic_config.noise_gate.enabled;
        right.add_enabled_ui(gate_on, |ui| {
            let auto = state.mic_config.noise_gate.auto_threshold;
            ui.add_enabled_ui(!auto, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Threshold")
                            .size(11.5)
                            .color(Palette::TEXT_DIM),
                    );
                    let mut thresh = state.mic_config.noise_gate.threshold_db;
                    ui.spacing_mut().slider_width = (ui.available_width() - 74.0).max(140.0);
                    if ui
                        .add(
                            egui::Slider::new(&mut thresh, -90.0..=0.0)
                                .show_value(false)
                                .trailing_fill(true),
                        )
                        .changed()
                    {
                        state.mic_config.noise_gate.threshold_db = thresh.clamp(-90.0, 0.0);
                        ui_state.dirty_save = true;
                    }
                    ui.label(
                        egui::RichText::new(format!("{thresh:.1} dB"))
                            .size(11.0)
                            .monospace()
                            .color(Palette::TEXT),
                    );
                });
            });
            ui.add_space(4.0);
            if ui
                .checkbox(
                    &mut state.mic_config.noise_gate.auto_threshold,
                    "Automatically compute threshold from room noise floor",
                )
                .changed()
            {
                ui_state.dirty_save = true;
            }
        });
    });

    hairline(ui);

    // 4) Compressor
    if section_header(
        ui,
        "COMPRESSOR",
        &mut state.mic_config.compressor.enabled,
        accent,
        |_| {},
    ) {
        ui_state.dirty_save = true;
    }
    ui.add_space(6.0);
    let comp_on = state.mic_config.compressor.enabled;
    ui.add_enabled_ui(comp_on, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Level")
                    .size(11.5)
                    .color(Palette::TEXT_DIM),
            );
            let mut level = ChannelPagesState::compressor_level_from_config(&state.mic_config);
            ui.spacing_mut().slider_width = (ui.available_width() / 2.0 - 110.0).max(200.0);
            if ui
                .add(
                    egui::Slider::new(&mut level, 0.0..=1.0)
                        .show_value(false)
                        .trailing_fill(true),
                )
                .changed()
            {
                ChannelPagesState::apply_compressor_level(&mut state.mic_config, level);
                ui_state.dirty_save = true;
            }
            ui.label(
                egui::RichText::new(format!("{level:.2}"))
                    .size(11.5)
                    .monospace()
                    .color(Palette::TEXT),
            );
        });
    });

    // Subtle live Mic meter readout
    if let Some(dsp) = dsp {
        let m = dsp.snapshot_mic_meters();
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "IN {:+.1} dB   ·   OUT {:+.1} dB   ·   GATE {}   ·   GR {:+.1} dB",
                    m.input_peak_db,
                    m.output_peak_db,
                    if m.gate_open { "OPEN" } else { "CLOSED" },
                    m.compressor_gain_reduction_db
                ))
                .size(10.5)
                .monospace()
                .color(Palette::TEXT_DIM),
            );
        });

        // Push live Mic DSP config into the virtual Mic bridge.
        if let Ok(mut cfg) = dsp.mic_config.lock()
            && *cfg != state.mic_config
        {
            *cfg = state.mic_config.clone();
        }
    }

    draw_mic_preset_dialogs(ui.ctx(), state, ui_state);
}

#[allow(clippy::too_many_lines)]
fn draw_mic_preset_bar(
    ui: &mut egui::Ui,
    accent: egui::Color32,
    state: &mut ChannelPagesState,
    ui_state: &mut PagesUiState,
    dsp: Option<&DspHookControls>,
) {
    let active_id = state.active_mic_preset.clone();
    let active_name = state.active_mic_preset_name();
    let fav_slot = state.is_mic_favorited(&active_id);
    let fav_count = state.mic_favorite_count();
    let test_state = dsp.map_or(TestLoopbackState::Idle, DspHookControls::mic_test_state);

    ui.horizontal(|ui| {
        let (badge, _) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::hover());
        ui.painter().rect_filled(badge, 6.0, accent);
        ui.painter().text(
            badge.center(),
            egui::Align2::CENTER_CENTER,
            "M",
            egui::FontId::proportional(16.0),
            Palette::BG,
        );

        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new("PRESET")
                    .size(9.5)
                    .strong()
                    .color(Palette::TEXT_DIM),
            );
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("mic_preset_select")
                    .selected_text(
                        egui::RichText::new(&active_name)
                            .size(13.0)
                            .strong()
                            .color(Palette::TEXT),
                    )
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        let list: Vec<(String, String, bool)> = state
                            .mic_preset_store
                            .list()
                            .into_iter()
                            .map(|p| (p.id.clone(), p.name.clone(), !p.builtin))
                            .collect();
                        for (id, name, is_custom) in list {
                            let label = if is_custom {
                                format!("{name} (Custom)")
                            } else {
                                name
                            };
                            if ui.selectable_label(id == active_id, label).clicked() {
                                state.apply_mic_preset(&id);
                                ui_state.dirty_save = true;
                            }
                        }
                    });

                let star_label = if fav_slot.is_some() { "★" } else { "☆" };
                if ui
                    .button(egui::RichText::new(star_label).size(14.0).color(
                        if fav_slot.is_some() {
                            accent
                        } else {
                            Palette::TEXT_DIM
                        },
                    ))
                    .on_hover_text("Toggle favorite")
                    .clicked()
                {
                    if let Some(slot) = fav_slot {
                        state.mic_favorites[slot] = None;
                        ui_state.dirty_save = true;
                    } else if let Some(free) = state.mic_favorites.iter().position(Option::is_none)
                    {
                        state.mic_favorites[free] = Some(active_id.clone());
                        ui_state.dirty_save = true;
                    }
                }

                ui.menu_button("...", |ui| {
                    if ui.button("Save as custom…").clicked() {
                        ui_state.draft_preset_name = String::new();
                        ui_state.dialog_error = None;
                        ui_state.show_save_dialog = true;
                        ui.close_menu();
                    }
                    let is_custom = state
                        .mic_preset_store
                        .get(&active_id)
                        .is_some_and(|p| !p.builtin);
                    if ui
                        .add_enabled(is_custom, egui::Button::new("Rename…"))
                        .clicked()
                    {
                        ui_state.draft_preset_name = active_name.clone();
                        ui_state.dialog_error = None;
                        ui_state.show_rename_dialog = true;
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(is_custom, egui::Button::new("Delete custom"))
                        .clicked()
                    {
                        let _ = state.mic_preset_store.delete_custom(&active_id);
                        for slot in &mut state.mic_favorites {
                            if slot.as_deref() == Some(&active_id) {
                                *slot = None;
                            }
                        }
                        state.active_mic_preset = "balanced_voice".to_owned();
                        ui_state.dirty_save = true;
                        ui.close_menu();
                    }
                });

                if ui
                    .add(
                        egui::Button::new(egui::RichText::new("Search").size(11.5).color(
                            if ui_state.search_open {
                                accent
                            } else {
                                Palette::TEXT_DIM
                            },
                        ))
                        .fill(if ui_state.search_open {
                            accent.gamma_multiply(0.16)
                        } else {
                            Palette::PANEL_ALT
                        }),
                    )
                    .clicked()
                {
                    ui_state.search_open = !ui_state.search_open;
                }
            });
        });

        ui.add_space(16.0);

        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new(format!("FAVORITES ({fav_count}/{MAX_FAVORITE_SLOTS})"))
                    .size(9.5)
                    .strong()
                    .color(Palette::TEXT_DIM),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for slot in &state.mic_favorites.clone() {
                    if let Some(pid) = slot
                        && let Some(p) = state.mic_preset_store.get(pid)
                    {
                        let is_curr = pid == &active_id;
                        let short: String = p.name.chars().take(6).collect();
                        let resp = ui
                            .add_sized(
                                [54.0, 26.0],
                                egui::Button::new(
                                    egui::RichText::new(short).size(10.0).color(if is_curr {
                                        Palette::BG
                                    } else {
                                        Palette::TEXT
                                    }),
                                )
                                .fill(if is_curr { accent } else { Palette::PANEL_ALT })
                                .rounding(egui::Rounding::same(4.0)),
                            )
                            .on_hover_text(&p.name);
                        if resp.clicked() {
                            state.apply_mic_preset(pid);
                            ui_state.dirty_save = true;
                        }
                    } else {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(48.0, 26.0), egui::Sense::hover());
                        ui.painter().rect_stroke(
                            r,
                            4.0,
                            egui::Stroke::new(1.0, Palette::BORDER.gamma_multiply(0.55)),
                        );
                    }
                }
            });
        });

        // Right-aligned live Mic Test (Record / Play processed loopback)
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("TEST")
                        .size(9.5)
                        .strong()
                        .color(Palette::TEXT_DIM),
                );
                ui.horizontal(|ui| {
                    let is_rec = test_state == TestLoopbackState::Recording;
                    let is_play = test_state == TestLoopbackState::Playing;
                    let can_play = matches!(
                        test_state,
                        TestLoopbackState::Ready | TestLoopbackState::Playing
                    );

                    let rec_label = if is_rec { "Stop" } else { "Rec" };
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(rec_label).size(11.0).color(if is_rec {
                                    Palette::BG
                                } else {
                                    Palette::DANGER
                                }),
                            )
                            .fill(if is_rec {
                                Palette::DANGER
                            } else {
                                Palette::PANEL_ALT
                            }),
                        )
                        .on_hover_text("Record up to 6s of mic and run through live DSP chain")
                        .clicked()
                        && let Some(dsp) = dsp
                    {
                        dsp.send_mic_test_cmd(if is_rec {
                            MicTestCmd::StopRecord
                        } else {
                            MicTestCmd::StartRecord
                        });
                    }

                    let play_label = if is_play { "Stop" } else { "Play" };
                    if ui
                        .add_enabled(
                            can_play,
                            egui::Button::new(
                                egui::RichText::new(play_label)
                                    .size(11.0)
                                    .color(if is_play { Palette::BG } else { Palette::TEXT }),
                            )
                            .fill(if is_play {
                                accent
                            } else {
                                Palette::PANEL_ALT
                            }),
                        )
                        .on_hover_text("Hear the processed mic recording in your headphones")
                        .clicked()
                        && let Some(dsp) = dsp
                    {
                        dsp.send_mic_test_cmd(if is_play {
                            MicTestCmd::StopPlayback
                        } else {
                            MicTestCmd::StartPlayback
                        });
                    }
                });
            });
        });
    });

    if ui_state.search_open {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Find:")
                    .size(11.5)
                    .color(Palette::TEXT_DIM),
            );
            ui.add_sized(
                [220.0, 22.0],
                egui::TextEdit::singleline(&mut ui_state.search_query)
                    .hint_text("Filter mic presets…"),
            );
            let matches: Vec<(String, String)> = state
                .search_mic_presets(&ui_state.search_query)
                .into_iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            for (pid, pname) in matches.into_iter().take(6) {
                if ui.selectable_label(pid == active_id, pname).clicked() {
                    state.apply_mic_preset(&pid);
                    ui_state.dirty_save = true;
                }
            }
        });
    }
}

fn draw_mic_preset_dialogs(
    ctx: &egui::Context,
    state: &mut ChannelPagesState,
    ui_state: &mut PagesUiState,
) {
    if ui_state.show_save_dialog {
        let mut open = true;
        egui::Window::new("Save Custom Mic Preset")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut ui_state.draft_preset_name)
                        .hint_text("Mic preset name"),
                );
                if let Some(err) = ui_state.dialog_error.as_deref() {
                    ui.label(egui::RichText::new(err).size(11.0).color(Palette::DANGER));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        let name = ui_state.draft_preset_name.trim().to_owned();
                        if name.is_empty() {
                            ui_state.dialog_error = Some("Name cannot be empty.".to_owned());
                        } else {
                            match state.mic_preset_store.add_custom(
                                &name,
                                "Custom user mic preset",
                                &state.mic_config,
                            ) {
                                Ok(id) => {
                                    state.active_mic_preset = id;
                                    ui_state.show_save_dialog = false;
                                    ui_state.dirty_save = true;
                                }
                                Err(e) => ui_state.dialog_error = Some(e.to_string()),
                            }
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        ui_state.show_save_dialog = false;
                    }
                });
            });
        if !open {
            ui_state.show_save_dialog = false;
        }
    }

    if ui_state.show_rename_dialog {
        let mut open = true;
        egui::Window::new("Rename Custom Mic Preset")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut ui_state.draft_preset_name)
                        .hint_text("New name"),
                );
                if let Some(err) = ui_state.dialog_error.as_deref() {
                    ui.label(egui::RichText::new(err).size(11.0).color(Palette::DANGER));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Rename").clicked() {
                        let name = ui_state.draft_preset_name.trim().to_owned();
                        let active_id = state.active_mic_preset.clone();
                        match state.mic_preset_store.rename_custom(&active_id, &name) {
                            Ok(()) => {
                                ui_state.show_rename_dialog = false;
                                ui_state.dirty_save = true;
                            }
                            Err(e) => ui_state.dialog_error = Some(e.to_string()),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        ui_state.show_rename_dialog = false;
                    }
                });
            });
        if !open {
            ui_state.show_rename_dialog = false;
        }
    }
}

/// Live scrolling waveform for the Mic Adaptive Noise Cancellation section.
fn draw_live_waveform(ui: &mut egui::Ui, samples: &[f32], accent: egui::Color32, active: bool) {
    let size = egui::vec2(300.0, 56.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let color = if active {
        accent
    } else {
        Palette::TEXT_DIM.gamma_multiply(0.4)
    };
    let mid_y = rect.center().y;
    if samples.is_empty() {
        painter.line_segment(
            [
                egui::pos2(rect.left(), mid_y),
                egui::pos2(rect.right(), mid_y),
            ],
            egui::Stroke::new(1.5, color),
        );
        return;
    }
    let step = rect.width() / samples.len().max(1) as f32;
    let mut pts = Vec::with_capacity(samples.len());
    for (i, &peak) in samples.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let x = step.mul_add(i as f32, rect.left());
        let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
        let amp = (peak * 2.4).clamp(0.03, 0.95) * (rect.height() * 0.45);
        pts.push(egui::pos2(x, amp.mul_add(sign, mid_y)));
    }
    painter.add(egui::Shape::line(pts, egui::Stroke::new(2.0, color)));
}

const fn channel_badge_glyph(ch: ChannelId) -> &'static str {
    match ch {
        ChannelId::Master | ChannelId::Game => "G",
        ChannelId::Chat => "C",
        ChannelId::Media => "M",
        ChannelId::Aux => "A",
        ChannelId::Mic => "I",
    }
}
