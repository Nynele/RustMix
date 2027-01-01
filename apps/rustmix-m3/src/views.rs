//! Reworked Material 3 Expressive views for channel pages (EQ + Spatial Audio + Effects),
//! dedicated Mic Voice & Noise Control (NO equalizer on Mic), and Settings categories.

#![allow(float_literal_f32_fallback)]

use iced::alignment::{Horizontal, Vertical};
use iced::widget::canvas::Canvas;
use iced::widget::{
    Column, Row, Space, button, column, container, row, scrollable, slider, text, text_editor,
    text_input, toggler,
};
use iced::{Background, Color, Element, Length, Padding};
use rustmix_core::{ChannelId, FilterKind, SpatialMode};
use rustmix_dsp::MicPreset;

use super::{
    APP_CHANNELS, EqCurveProgram, Message, NavGlyph, NavIconProgram, RustMixM3, SettingsCategory,
    UpdateChannel, channel_glyph, channel_label, compact_device_name, filter_short_label, ic,
    theme,
};

const FILTER_KINDS: [(FilterKind, &str); 5] = [
    (FilterKind::LowShelf, "Low Shelf"),
    (FilterKind::Peaking, "Peaking"),
    (FilterKind::HighShelf, "High Shelf"),
    (FilterKind::HighPass, "High Pass"),
    (FilterKind::LowPass, "Low Pass"),
];

impl RustMixM3 {
    fn pill_colors(&self) -> (Color, Color) {
        if self.config.dark_mode {
            (
                Color::from_rgb8(0x52, 0x3A, 0x2A),
                Color::from_rgb8(0xFF, 0xDF, 0xCC),
            )
        } else {
            (
                Color::from_rgb8(0xFF, 0xDC, 0xC6),
                Color::from_rgb8(0x2F, 0x15, 0x00),
            )
        }
    }

    pub(super) fn view_channel(&self, id: ChannelId) -> Element<'_, Message> {
        if id == ChannelId::Mic {
            return self.view_mic();
        }

        let t = &self.tokens;
        let text_primary = ic(t.text_primary);
        let text_muted = ic(t.text_muted);
        let card_bg = ic(t.bg_card);
        let pill_bg = ic(t.bg_subtle);
        let high_bg = ic(t.bg_surface_high);
        let accent = ic(t.accent);
        let danger = ic(t.danger);
        let card_radius = t.radius_card as f32;
        let (sec_container, on_sec_container) = self.pill_colors();
        let ch_color = channel_glyph(id);

        let eq = self.eq_state(id);
        let sel_idx = self
            .selected_eq_node
            .get(&id)
            .copied()
            .unwrap_or(0)
            .min(eq.nodes.len().saturating_sub(1));
        let sel_node = &eq.nodes[sel_idx];
        let can_add = eq.nodes.len() < 12;
        let can_delete = eq.nodes.len() > 1;

        let eq_canvas = Canvas::new(EqCurveProgram {
            channel_id: id,
            eq: eq.clone(),
            selected: sel_idx,
            accent,
            text_muted,
            grid_color: Color {
                a: 0.14,
                ..text_primary
            },
            cache: &self.eq_cache,
        })
        .width(Length::Fill)
        .height(230);

        let mut pills = Row::new().spacing(8);
        for (i, node) in eq.nodes.iter().enumerate() {
            let is_sel = i == sel_idx;
            let lbl = format!("{} · {}", i + 1, filter_short_label(node.kind));
            let fg = if is_sel {
                on_sec_container
            } else if node.enabled {
                text_primary
            } else {
                text_muted
            };
            pills = pills.push(
                button(
                    text(lbl)
                        .size(12)
                        .align_x(Horizontal::Center)
                        .width(Length::Fill)
                        .color(fg),
                )
                .width(Length::FillPortion(1))
                .padding(Padding::from([9, 6]))
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(if is_sel {
                        sec_container
                    } else if matches!(status, button::Status::Hovered) {
                        high_bg
                    } else {
                        pill_bg
                    })),
                    border: iced::border::rounded(if is_sel { 14.0 } else { 999.0 }),
                    ..Default::default()
                })
                .on_press(Message::SelectEqNode(id, i)),
            );
        }

        let mut kind_row = Row::new().spacing(6);
        for (kind, label) in FILTER_KINDS {
            let active = sel_node.kind == kind;
            let fg = if active { on_sec_container } else { text_muted };
            kind_row = kind_row.push(
                button(text(label).size(11.5).color(fg))
                    .padding(Padding::from([6, 12]))
                    .style(move |_, _| button::Style {
                        background: Some(Background::Color(if active {
                            sec_container
                        } else {
                            pill_bg
                        })),
                        border: iced::border::rounded(999.0),
                        ..Default::default()
                    })
                    .on_press(Message::SetEqNodeKind(id, sel_idx, kind)),
            );
        }

        let delete_btn: Element<'_, Message> = if can_delete {
            button(text("Delete node").size(12).color(danger))
                .padding(Padding::from([7, 14]))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(Color { a: 0.14, ..danger })),
                    border: iced::border::rounded(999.0),
                    ..Default::default()
                })
                .on_press(Message::DeleteEqNode(id, sel_idx))
                .into()
        } else {
            Space::with_width(0).into()
        };

        let inspector_top = row![
            text(format!("Node {} · {:.0} Hz", sel_idx + 1, sel_node.freq_hz))
                .size(13.5)
                .color(accent),
            toggler(sel_node.enabled)
                .label("Enabled")
                .on_toggle(move |on| Message::ToggleEqNodeEnabled(id, sel_idx, on)),
            Space::with_width(Length::Fill),
            kind_row,
            delete_btn,
        ]
        .spacing(12)
        .align_y(Vertical::Center);

        let inspector_sliders = row![
            column![
                text(format!("Frequency · {:.0} Hz", sel_node.freq_hz))
                    .size(12)
                    .color(text_muted),
                slider(
                    20.0_f64.ln()..=20_000.0_f64.ln(),
                    sel_node.freq_hz.ln(),
                    move |v| Message::SetEqNodeFreq(id, sel_idx, v.exp()),
                )
                .step(0.01),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
            column![
                text(format!("Gain · {:+.1} dB", sel_node.gain_db))
                    .size(12)
                    .color(text_muted),
                slider(-12.0..=12.0, sel_node.gain_db, move |v| {
                    Message::SetEqNodeGain(id, sel_idx, v)
                })
                .step(0.5),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
            column![
                text(format!("Q · {:.2}", sel_node.q))
                    .size(12)
                    .color(text_muted),
                slider(0.1_f64.ln()..=18.0_f64.ln(), sel_node.q.ln(), move |v| {
                    Message::SetEqNodeQ(id, sel_idx, v.exp())
                })
                .step(0.02),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
            column![
                text(format!("Preamp · {:+.1} dB", eq.preamp_db))
                    .size(12)
                    .color(text_muted),
                slider(-12.0..=12.0, eq.preamp_db, move |v| {
                    Message::SetEqPreamp(id, v)
                })
                .step(0.5),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
        ]
        .spacing(16)
        .align_y(Vertical::Center);

        let count_badge = container(
            text(format!("{} / 12", eq.nodes.len()))
                .size(12)
                .color(on_sec_container),
        )
        .padding(Padding::from([6, 12]))
        .style(move |_| container::Style {
            background: Some(Background::Color(sec_container)),
            border: iced::border::rounded(999.0),
            ..Default::default()
        });

        let add_btn = button(text("+ Add node").size(12.5).color(if can_add {
            text_primary
        } else {
            text_muted
        }))
        .padding(Padding::from([8, 14]))
        .style(move |_, _| button::Style {
            background: Some(Background::Color(pill_bg)),
            border: iced::border::rounded(999.0),
            ..Default::default()
        });
        let add_btn = if can_add {
            add_btn.on_press(Message::AddEqNode(id))
        } else {
            add_btn
        };

        let eq_card = container(
            column![
                row![
                    text("Parametric EQ").size(18).color(text_primary),
                    count_badge,
                    Space::with_width(Length::Fill),
                    add_btn,
                    toggler(eq.enabled)
                        .label(if eq.enabled { "On" } else { "Off" })
                        .on_toggle(move |on| Message::ToggleEqEnabled(id, on)),
                    button(text("Reset").size(12.5).color(text_primary))
                        .padding(Padding::from([8, 16]))
                        .style(move |_, _| button::Style {
                            background: Some(Background::Color(pill_bg)),
                            border: iced::border::rounded(999.0),
                            ..Default::default()
                        })
                        .on_press(Message::ResetEq(id)),
                ]
                .spacing(10)
                .align_y(Vertical::Center),
                eq_canvas,
                pills,
                inspector_top,
                inspector_sliders,
            ]
            .spacing(16),
        )
        .width(Length::Fill)
        .padding(22)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: iced::border::rounded(card_radius),
            ..Default::default()
        });

        // Spatial Audio & Playback Effects (restored from rustmix_core::effects)
        let fx = self.effects_state(id);
        let sp = fx.spatial;
        let vb = fx.volume_boost;
        let sv = fx.smart_volume;

        let mode_btn = |label: &'static str, mode: SpatialMode| -> Element<'_, Message> {
            let active = sp.mode == mode;
            let fg = if active {
                on_sec_container
            } else {
                text_primary
            };
            button(text(label).size(12.5).color(fg))
                .padding(Padding::from([8, 16]))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(if active {
                        sec_container
                    } else {
                        pill_bg
                    })),
                    border: iced::border::rounded(if active { 14.0 } else { 999.0 }),
                    ..Default::default()
                })
                .on_press(Message::SetSpatialMode(id, mode))
                .into()
        };

        let spatial_card = container(
            column![
                row![
                    text("Spatial Audio").size(18).color(text_primary),
                    Space::with_width(Length::Fill),
                    mode_btn("Headphone", SpatialMode::Headphone),
                    mode_btn("Speaker", SpatialMode::Speaker),
                    toggler(sp.enabled)
                        .label(if sp.enabled { "On" } else { "Off" })
                        .on_toggle(move |on| Message::ToggleSpatialEnabled(id, on)),
                ]
                .spacing(10)
                .align_y(Vertical::Center),
                row![
                    column![
                        text(format!(
                            "Tuning · {} ({:+.0}%)",
                            if sp.tuning < -0.1 {
                                "Performance"
                            } else if sp.tuning > 0.1 {
                                "Immersion"
                            } else {
                                "Balanced"
                            },
                            sp.tuning * 100.0
                        ))
                        .size(12.5)
                        .color(text_muted),
                        slider(-1.0..=1.0, sp.tuning, move |v| {
                            Message::SetSpatialTuning(id, v)
                        })
                        .step(0.05),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                    column![
                        text(format!("Distance · {:.0}%", sp.distance * 100.0))
                            .size(12.5)
                            .color(text_muted),
                        slider(0.0..=1.0, sp.distance, move |v| {
                            Message::SetSpatialDistance(id, v)
                        })
                        .step(0.02),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(24),
            ]
            .spacing(16),
        )
        .width(Length::Fill)
        .padding(22)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: iced::border::rounded(card_radius),
            ..Default::default()
        });

        let dynamics_card = container(
            row![
                column![
                    row![
                        text("Volume Boost").size(16).color(text_primary),
                        Space::with_width(Length::Fill),
                        toggler(vb.enabled)
                            .label(if vb.enabled { "On" } else { "Off" })
                            .on_toggle(move |on| Message::ToggleVolumeBoost(id, on)),
                    ]
                    .align_y(Vertical::Center),
                    text(format!("Makeup gain · +{:.1} dB", vb.gain_db))
                        .size(12.5)
                        .color(text_muted),
                    slider(0.0..=12.0, vb.gain_db, move |v| {
                        Message::SetVolumeBoostDb(id, v)
                    })
                    .step(0.5),
                ]
                .spacing(10)
                .width(Length::FillPortion(1)),
                column![
                    row![
                        text("Smart Volume").size(16).color(text_primary),
                        Space::with_width(Length::Fill),
                        toggler(sv.enabled)
                            .label(if sv.enabled { "On" } else { "Off" })
                            .on_toggle(move |on| Message::ToggleSmartVolume(id, on)),
                    ]
                    .align_y(Vertical::Center),
                    row![
                        column![
                            text(format!("Amount · {:.0}%", sv.amount * 100.0))
                                .size(12)
                                .color(text_muted),
                            slider(0.0..=1.0, sv.amount, move |v| {
                                Message::SetSmartVolumeAmount(id, v)
                            })
                            .step(0.05),
                        ]
                        .spacing(6)
                        .width(Length::FillPortion(1)),
                        column![
                            text(format!("Target · {:.0} dBFS", sv.normalize_db))
                                .size(12)
                                .color(text_muted),
                            slider(-24.0..=0.0, sv.normalize_db, move |v| {
                                Message::SetSmartVolumeTarget(id, v)
                            })
                            .step(1.0),
                        ]
                        .spacing(6)
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(16),
                ]
                .spacing(10)
                .width(Length::FillPortion(1)),
            ]
            .spacing(28),
        )
        .width(Length::Fill)
        .padding(22)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: iced::border::rounded(card_radius),
            ..Default::default()
        });

        let dsp_note = container(
            text("Settings are saved per channel and ready for real-time virtual audio routing (Phase 2).")
                .size(12)
                .color(text_muted),
        )
        .padding(Padding::from([10, 16]))
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(pill_bg)),
            border: iced::border::rounded(999.0),
            ..Default::default()
        });

        let header = row![
            container(Space::with_width(0).height(0))
                .width(10)
                .height(10)
                .style(move |_| container::Style {
                    background: Some(Background::Color(ch_color)),
                    border: iced::border::rounded(5.0),
                    ..Default::default()
                }),
            text(channel_label(id)).size(28).color(text_primary),
        ]
        .spacing(12)
        .align_y(Vertical::Center);

        scrollable(
            column![
                header,
                Space::with_height(16),
                spatial_card,
                Space::with_height(16),
                eq_card,
                Space::with_height(16),
                dynamics_card,
                Space::with_height(12),
                dsp_note,
            ]
            .padding(24)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    /// Dedicated Microphone Voice & Noise Control screen — NO equalizer!
    fn view_mic(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let text_primary = ic(t.text_primary);
        let text_muted = ic(t.text_muted);
        let card_bg = ic(t.bg_card);
        let pill_bg = ic(t.bg_subtle);
        let card_radius = t.radius_card as f32;
        let (sec_container, on_sec_container) = self.pill_colors();
        let mic = &self.config.mic_dsp;
        let ch_color = channel_glyph(ChannelId::Mic);

        let mut presets_row = Row::new().spacing(8);
        for p in MicPreset::builtins() {
            let active = mic == &p.config;
            let pid = p.id.clone();
            let fg = if active {
                on_sec_container
            } else {
                text_primary
            };
            presets_row = presets_row.push(
                button(text(p.name).size(12.5).color(fg))
                    .padding(Padding::from([9, 16]))
                    .style(move |_, _| button::Style {
                        background: Some(Background::Color(if active {
                            sec_container
                        } else {
                            pill_bg
                        })),
                        border: iced::border::rounded(if active { 14.0 } else { 999.0 }),
                        ..Default::default()
                    })
                    .on_press(Message::ApplyMicPreset(pid)),
            );
        }

        let noise_card = container(
            column![
                text("Noise Control").size(18).color(text_primary),
                row![
                    column![
                        row![
                            text("Noise Cancellation").size(15).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(mic.noise_cancellation.enabled)
                                .label(if mic.noise_cancellation.enabled {
                                    "On"
                                } else {
                                    "Off"
                                })
                                .on_toggle(Message::ToggleMicNoiseCancel),
                        ]
                        .align_y(Vertical::Center),
                        text(format!(
                            "Intensity · {:.0}%",
                            mic.noise_cancellation.intensity * 100.0
                        ))
                        .size(12.5)
                        .color(text_muted),
                        slider(
                            0.0..=1.0,
                            mic.noise_cancellation.intensity,
                            Message::SetMicNoiseCancelIntensity,
                        )
                        .step(0.02),
                    ]
                    .spacing(8)
                    .width(Length::FillPortion(1)),
                    column![
                        row![
                            text("Background Reduction").size(15).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(mic.background_reduction.enabled)
                                .label(if mic.background_reduction.enabled {
                                    "On"
                                } else {
                                    "Off"
                                })
                                .on_toggle(Message::ToggleMicBgReduction),
                        ]
                        .align_y(Vertical::Center),
                        text(format!(
                            "Amount · {:.0}%",
                            mic.background_reduction.amount * 100.0
                        ))
                        .size(12.5)
                        .color(text_muted),
                        slider(
                            0.0..=1.0,
                            mic.background_reduction.amount,
                            Message::SetMicBgReductionAmount,
                        )
                        .step(0.02),
                    ]
                    .spacing(8)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(24),
                column![
                    row![
                        text("Impact & Click Reduction")
                            .size(15)
                            .color(text_primary),
                        Space::with_width(Length::Fill),
                        toggler(mic.impact_reduction.enabled)
                            .label(if mic.impact_reduction.enabled {
                                "On"
                            } else {
                                "Off"
                            })
                            .on_toggle(Message::ToggleMicImpactReduction),
                    ]
                    .align_y(Vertical::Center),
                    row![
                        column![
                            text(format!(
                                "Amount · {:.0}%",
                                mic.impact_reduction.amount * 100.0
                            ))
                            .size(12.5)
                            .color(text_muted),
                            slider(
                                0.0..=1.0,
                                mic.impact_reduction.amount,
                                Message::SetMicImpactReductionAmount,
                            )
                            .step(0.02),
                        ]
                        .spacing(6)
                        .width(Length::FillPortion(1)),
                        column![
                            text(format!(
                                "Sensitivity · {:.0}%",
                                mic.impact_reduction.sensitivity * 100.0
                            ))
                            .size(12.5)
                            .color(text_muted),
                            slider(
                                0.0..=1.0,
                                mic.impact_reduction.sensitivity,
                                Message::SetMicImpactSensitivity,
                            )
                            .step(0.02),
                        ]
                        .spacing(6)
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(24),
                ]
                .spacing(8),
            ]
            .spacing(20),
        )
        .width(Length::Fill)
        .padding(22)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: iced::border::rounded(card_radius),
            ..Default::default()
        });

        let dynamics_card = container(
            column![
                text("Voice Dynamics").size(18).color(text_primary),
                column![
                    text(format!("Input Gain · {:+.1} dB", mic.input_gain_db))
                        .size(13)
                        .color(text_muted),
                    slider(-24.0..=24.0, mic.input_gain_db, Message::SetMicInputGain).step(0.5),
                ]
                .spacing(6),
                row![
                    column![
                        row![
                            text("Noise Gate").size(15).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(mic.noise_gate.auto_threshold)
                                .label("Auto")
                                .on_toggle(Message::ToggleMicGateAuto),
                            toggler(mic.noise_gate.enabled)
                                .label(if mic.noise_gate.enabled { "On" } else { "Off" })
                                .on_toggle(Message::ToggleMicGate),
                        ]
                        .spacing(12)
                        .align_y(Vertical::Center),
                        text(format!(
                            "Threshold · {:.0} dBFS",
                            mic.noise_gate.threshold_db
                        ))
                        .size(12.5)
                        .color(text_muted),
                        slider(
                            -80.0..=0.0,
                            mic.noise_gate.threshold_db,
                            Message::SetMicGateThreshold,
                        )
                        .step(1.0),
                        text(format!("Range · {:.0} dB", mic.noise_gate.range_db))
                            .size(12.5)
                            .color(text_muted),
                        slider(
                            -96.0..=0.0,
                            mic.noise_gate.range_db,
                            Message::SetMicGateRange
                        )
                        .step(1.0),
                    ]
                    .spacing(8)
                    .width(Length::FillPortion(1)),
                    column![
                        row![
                            text("Voice Compressor").size(15).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(mic.compressor.enabled)
                                .label(if mic.compressor.enabled { "On" } else { "Off" })
                                .on_toggle(Message::ToggleMicCompressor),
                        ]
                        .align_y(Vertical::Center),
                        text(format!(
                            "Threshold · {:.0} dBFS  ·  Ratio {:.1}:1",
                            mic.compressor.threshold_db, mic.compressor.ratio
                        ))
                        .size(12.5)
                        .color(text_muted),
                        slider(
                            -60.0..=0.0,
                            mic.compressor.threshold_db,
                            Message::SetMicCompThreshold,
                        )
                        .step(1.0),
                        slider(1.0..=20.0, mic.compressor.ratio, Message::SetMicCompRatio)
                            .step(0.5),
                        text(format!(
                            "Makeup Gain · {:+.1} dB",
                            mic.compressor.makeup_gain_db
                        ))
                        .size(12.5)
                        .color(text_muted),
                        slider(
                            -12.0..=24.0,
                            mic.compressor.makeup_gain_db,
                            Message::SetMicCompMakeup,
                        )
                        .step(0.5),
                    ]
                    .spacing(8)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(24),
            ]
            .spacing(18),
        )
        .width(Length::Fill)
        .padding(22)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: iced::border::rounded(card_radius),
            ..Default::default()
        });

        let header = row![
            container(Space::with_width(0).height(0))
                .width(10)
                .height(10)
                .style(move |_| container::Style {
                    background: Some(Background::Color(ch_color)),
                    border: iced::border::rounded(5.0),
                    ..Default::default()
                }),
            text("Mic · Voice Processing").size(28).color(text_primary),
        ]
        .spacing(12)
        .align_y(Vertical::Center);

        scrollable(
            column![
                header,
                Space::with_height(10),
                text("Noise cancellation, background suppression, transient reduction, gate & compressor — no EQ on Mic.")
                    .size(13)
                    .color(text_muted),
                Space::with_height(16),
                presets_row,
                Space::with_height(16),
                noise_card,
                Space::with_height(16),
                dynamics_card,
            ]
            .padding(24)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    pub(super) fn view_settings(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let text_primary = ic(t.text_primary);
        let text_muted = ic(t.text_muted);
        let card_bg = ic(t.bg_card);
        let pill_bg = ic(t.bg_subtle);
        let high_bg = ic(t.bg_surface_high);
        let accent = ic(t.accent);
        let danger = ic(t.danger);
        let card_radius = t.radius_card as f32;
        let (sec_container, on_sec_container) = self.pill_colors();

        let back_bar = |title: &'static str| -> Element<'_, Message> {
            row![
                button(text("← Back").size(13).color(text_primary))
                    .padding(Padding::from([8, 16]))
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(
                            if matches!(status, button::Status::Hovered) {
                                high_bg
                            } else {
                                pill_bg
                            },
                        )),
                        border: iced::border::rounded(999.0),
                        ..Default::default()
                    })
                    .on_press(Message::OpenSettingsCategory(SettingsCategory::Home)),
                text(title).size(26).color(text_primary),
            ]
            .spacing(16)
            .align_y(Vertical::Center)
            .into()
        };

        let content: Element<'_, Message> = match self.settings_category {
            SettingsCategory::Home => {
                let cat_tile = |title: &'static str,
                                subtitle: &'static str,
                                glyph: NavGlyph,
                                cat: SettingsCategory|
                 -> Element<'_, Message> {
                    let icon = Canvas::new(NavIconProgram {
                        glyph,
                        color: on_sec_container,
                    })
                    .width(20)
                    .height(20);
                    let icon_badge = container(icon)
                        .width(44)
                        .height(44)
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(sec_container)),
                            border: iced::border::rounded(14.0),
                            ..Default::default()
                        });
                    button(
                        row![
                            icon_badge,
                            column![
                                text(title).size(16).color(text_primary),
                                text(subtitle).size(12.5).color(text_muted),
                            ]
                            .spacing(3),
                            Space::with_width(Length::Fill),
                            text("›").size(22).color(text_muted),
                        ]
                        .spacing(16)
                        .align_y(Vertical::Center),
                    )
                    .width(Length::Fill)
                    .padding(Padding::from([18, 22]))
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(
                            if matches!(status, button::Status::Hovered) {
                                high_bg
                            } else {
                                card_bg
                            },
                        )),
                        border: iced::border::rounded(card_radius),
                        ..Default::default()
                    })
                    .on_press(Message::OpenSettingsCategory(cat))
                    .into()
                };

                column![
                    text("Settings").size(28).color(text_primary),
                    Space::with_height(18),
                    cat_tile(
                        "Appearance & Themes",
                        "Dark/light mode, Material 3 Expressive, custom CSS token editor",
                        NavGlyph::Settings,
                        SettingsCategory::Appearance,
                    ),
                    cat_tile(
                        "Audio & Devices",
                        "Playback & capture endpoints, per-channel assignments",
                        NavGlyph::Mixer,
                        SettingsCategory::Audio,
                    ),
                    cat_tile(
                        "System & Startup",
                        "Startup behavior, system tray, update channel",
                        NavGlyph::Aux,
                        SettingsCategory::System,
                    ),
                    cat_tile(
                        "About RustMix",
                        "Version, pure Rust Iced + Material 3 Expressive stack",
                        NavGlyph::Chat,
                        SettingsCategory::About,
                    ),
                ]
                .spacing(12)
                .into()
            }
            SettingsCategory::Appearance => {
                let theme_pill = |label: &'static str, id: &'static str| -> Element<'_, Message> {
                    let active = self.config.theme_id == id;
                    let fg = if active {
                        on_sec_container
                    } else {
                        text_primary
                    };
                    button(text(label).size(13).color(fg))
                        .padding(Padding::from([10, 20]))
                        .style(move |_, _| button::Style {
                            background: Some(Background::Color(if active {
                                sec_container
                            } else {
                                pill_bg
                            })),
                            border: iced::border::rounded(if active { 14.0 } else { 999.0 }),
                            ..Default::default()
                        })
                        .on_press(Message::SelectTheme(id.to_string()))
                        .into()
                };

                let mut custom_list = Row::new().spacing(8);
                let names = theme::list_custom_themes();
                if names.is_empty() {
                    custom_list = custom_list.push(
                        text("No saved custom .css themes yet")
                            .size(12.5)
                            .color(text_muted),
                    );
                } else {
                    for name in names {
                        let active = self.config.theme_id == name;
                        let apply_name = name.clone();
                        let del_name = name.clone();
                        let fg = if active {
                            on_sec_container
                        } else {
                            text_primary
                        };
                        custom_list = custom_list.push(
                            row![
                                button(text(format!("{name}.css")).size(12.5).color(fg))
                                    .padding(Padding::from([7, 14]))
                                    .style(move |_, _| button::Style {
                                        background: Some(Background::Color(if active {
                                            sec_container
                                        } else {
                                            pill_bg
                                        })),
                                        border: iced::border::rounded(999.0),
                                        ..Default::default()
                                    })
                                    .on_press(Message::SelectTheme(apply_name)),
                                button(text("×").size(13).color(danger))
                                    .padding(Padding::from([6, 10]))
                                    .style(move |_, _| button::Style {
                                        background: Some(Background::Color(Color {
                                            a: 0.14,
                                            ..danger
                                        })),
                                        border: iced::border::rounded(999.0),
                                        ..Default::default()
                                    })
                                    .on_press(Message::DeleteCssTheme(del_name)),
                            ]
                            .spacing(4)
                            .align_y(Vertical::Center),
                        );
                    }
                }

                let errors_block: Element<'_, Message> = if self.theme_errors.is_empty() {
                    Space::with_height(0).into()
                } else {
                    let mut col = Column::new().spacing(4);
                    for err in &self.theme_errors {
                        col = col.push(
                            text(format!("Line {}: {}", err.line, err.message))
                                .size(12)
                                .color(danger),
                        );
                    }
                    container(col)
                        .padding(12)
                        .width(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(Color { a: 0.12, ..danger })),
                            border: iced::border::rounded(14.0),
                            ..Default::default()
                        })
                        .into()
                };

                let status_block: Element<'_, Message> = self.theme_status.as_ref().map_or_else(
                    || Space::with_height(0).into(),
                    |msg| text(msg.clone()).size(12.5).color(accent).into(),
                );

                let card = container(
                    column![
                        row![
                            text("Color & Theme").size(18).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(self.config.dark_mode)
                                .label(if self.config.dark_mode { "Dark" } else { "Light" })
                                .on_toggle(Message::ToggleDarkMode),
                        ]
                        .align_y(Vertical::Center),
                        row![
                            theme_pill(
                                "Material 3 Expressive",
                                theme::BuiltinTheme::Material3Expressive.id(),
                            ),
                            theme_pill("Fluent (fallback)", theme::BuiltinTheme::Fluent.id()),
                            Space::with_width(Length::Fill),
                            button(text("Open themes folder").size(12.5).color(text_primary))
                                .padding(Padding::from([8, 16]))
                                .style(move |_, _| button::Style {
                                    background: Some(Background::Color(pill_bg)),
                                    border: iced::border::rounded(999.0),
                                    ..Default::default()
                                })
                                .on_press(Message::OpenThemesFolder),
                        ]
                        .spacing(10)
                        .align_y(Vertical::Center),
                        custom_list,
                        row![
                            text_input("theme-name", &self.theme_name_input)
                                .on_input(Message::SetThemeName)
                                .width(220)
                                .padding(Padding::from([9, 14])),
                            button(text("Preview").size(12.5).color(text_primary))
                                .padding(Padding::from([9, 16]))
                                .style(move |_, _| button::Style {
                                    background: Some(Background::Color(pill_bg)),
                                    border: iced::border::rounded(999.0),
                                    ..Default::default()
                                })
                                .on_press(Message::PreviewCss),
                            button(text("Save theme").size(12.5).color(on_sec_container))
                                .padding(Padding::from([9, 18]))
                                .style(move |_, _| button::Style {
                                    background: Some(Background::Color(sec_container)),
                                    border: iced::border::rounded(999.0),
                                    ..Default::default()
                                })
                                .on_press(Message::SaveCssTheme),
                            button(text("Reset to M3").size(12.5).color(text_primary))
                                .padding(Padding::from([9, 16]))
                                .style(move |_, _| button::Style {
                                    background: Some(Background::Color(pill_bg)),
                                    border: iced::border::rounded(999.0),
                                    ..Default::default()
                                })
                                .on_press(Message::ResetCssToM3),
                        ]
                        .spacing(10)
                        .align_y(Vertical::Center),
                        text("CSS-subset editor (:root --rmx-* tokens + .rmx-card, .rmx-control, .rmx-slider, .rmx-meter)")
                            .size(12)
                            .color(text_muted),
                        text_editor(&self.css_editor)
                            .on_action(Message::CssEditorAction)
                            .height(270),
                        status_block,
                        errors_block,
                    ]
                    .spacing(14),
                )
                .width(Length::Fill)
                .padding(22)
                .style(move |_| container::Style {
                    background: Some(Background::Color(card_bg)),
                    border: iced::border::rounded(card_radius),
                    ..Default::default()
                });

                column![
                    back_bar("Appearance & Themes"),
                    Space::with_height(16),
                    card
                ]
                .into()
            }
            SettingsCategory::Audio => {
                let mut assignments = Column::new().spacing(10);
                for &ch in &APP_CHANNELS {
                    let list = if ch == ChannelId::Mic {
                        &self.capture_devices
                    } else {
                        &self.devices
                    };
                    let name = self
                        .config
                        .selected_devices
                        .get(&ch)
                        .and_then(|sid| list.iter().find(|d| &d.id == sid))
                        .map_or_else(
                            || "System default".to_string(),
                            |d| compact_device_name(&d.name),
                        );
                    assignments = assignments.push(
                        row![
                            text(channel_label(ch)).size(14).color(text_primary),
                            Space::with_width(Length::Fill),
                            text(name).size(13).color(text_muted),
                        ]
                        .align_y(Vertical::Center),
                    );
                }

                let card = container(
                    column![
                        row![
                            text(format!(
                                "{} playback · {} capture endpoints detected",
                                self.devices.len(),
                                self.capture_devices.len()
                            ))
                            .size(14)
                            .color(text_primary),
                            Space::with_width(Length::Fill),
                            button(text("Refresh devices").size(12.5).color(text_primary))
                                .padding(Padding::from([9, 16]))
                                .style(move |_, _| button::Style {
                                    background: Some(Background::Color(pill_bg)),
                                    border: iced::border::rounded(999.0),
                                    ..Default::default()
                                })
                                .on_press(Message::RefreshAudio),
                        ]
                        .align_y(Vertical::Center),
                        Space::with_height(6),
                        assignments,
                    ]
                    .spacing(12),
                )
                .width(Length::Fill)
                .padding(22)
                .style(move |_| container::Style {
                    background: Some(Background::Color(card_bg)),
                    border: iced::border::rounded(card_radius),
                    ..Default::default()
                });

                column![back_bar("Audio & Devices"), Space::with_height(16), card].into()
            }
            SettingsCategory::System => {
                let mut ch_row = Row::new().spacing(8);
                for ch in UpdateChannel::ALL {
                    let active = self.config.update_channel == ch;
                    let fg = if active {
                        on_sec_container
                    } else {
                        text_primary
                    };
                    ch_row = ch_row.push(
                        button(text(ch.label()).size(12.5).color(fg))
                            .padding(Padding::from([9, 18]))
                            .style(move |_, _| button::Style {
                                background: Some(Background::Color(if active {
                                    sec_container
                                } else {
                                    pill_bg
                                })),
                                border: iced::border::rounded(if active { 14.0 } else { 999.0 }),
                                ..Default::default()
                            })
                            .on_press(Message::SetUpdateChannel(ch)),
                    );
                }

                let card = container(
                    column![
                        row![
                            column![
                                text("Launch at startup").size(15).color(text_primary),
                                text("Start RustMix automatically when signing in")
                                    .size(12.5)
                                    .color(text_muted),
                            ]
                            .spacing(2),
                            Space::with_width(Length::Fill),
                            toggler(self.config.launch_at_startup)
                                .on_toggle(Message::ToggleLaunchAtStartup),
                        ]
                        .align_y(Vertical::Center),
                        row![
                            column![
                                text("Minimize to tray").size(15).color(text_primary),
                                text("Keep running in the background when closing the window")
                                    .size(12.5)
                                    .color(text_muted),
                            ]
                            .spacing(2),
                            Space::with_width(Length::Fill),
                            toggler(self.config.minimize_to_tray)
                                .on_toggle(Message::ToggleMinimizeToTray),
                        ]
                        .align_y(Vertical::Center),
                        Space::with_height(4),
                        text("Update channel").size(15).color(text_primary),
                        ch_row,
                    ]
                    .spacing(18),
                )
                .width(Length::Fill)
                .padding(22)
                .style(move |_| container::Style {
                    background: Some(Background::Color(card_bg)),
                    border: iced::border::rounded(card_radius),
                    ..Default::default()
                });

                column![back_bar("System & Startup"), Space::with_height(16), card].into()
            }
            SettingsCategory::About => {
                let card = container(
                    column![
                        text("RustMix").size(22).color(text_primary),
                        text(format!("Version v{}", env!("CARGO_PKG_VERSION")))
                            .size(13)
                            .color(accent),
                        text("Pure Rust desktop audio mixer built on Iced with Google Material 3 Expressive design tokens.")
                            .size(13)
                            .color(text_muted),
                        text(format!(
                            "Themes folder: {}",
                            theme::themes_dir().display()
                        ))
                        .size(12)
                        .color(text_muted),
                        text("Copyright © Nynele · MIT License")
                            .size(12)
                            .color(text_muted),
                    ]
                    .spacing(10),
                )
                .width(Length::Fill)
                .padding(22)
                .style(move |_| container::Style {
                    background: Some(Background::Color(card_bg)),
                    border: iced::border::rounded(card_radius),
                    ..Default::default()
                });

                column![back_bar("About RustMix"), Space::with_height(16), card].into()
            }
        };

        scrollable(container(content).padding(24).width(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}
