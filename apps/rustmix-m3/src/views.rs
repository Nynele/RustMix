//! Reworked Material 3 Expressive views for channel pages (clean EQ + Spatial Audio with
//! progressive disclosure), live Mic Audio Reactor + Voice/Noise Control (NO equalizer on Mic),
//! and categorized Settings.

#![allow(float_literal_f32_fallback)]

use iced::alignment::{Horizontal, Vertical};
use iced::mouse::Cursor;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path};
use iced::widget::{
    Column, Row, Space, button, column, container, row, scrollable, slider, text, text_editor,
    text_input, toggler,
};
use iced::{Background, Color, Element, Length, Padding, Point, Rectangle, Size, Theme};
use rustmix_core::{ChannelId, FilterKind, SpatialMode};
use rustmix_dsp::MicPreset;

use super::i18n::AppLanguage;
use super::mic_reactor::MicReactorSnapshot;
use super::{
    APP_CHANNELS, BrandMarkProgram, EqCurveProgram, Message, NavGlyph, NavIconProgram, RustMixM3,
    SettingsCategory, UpdateChannel, channel_glyph, channel_label, compact_device_name,
    filter_short_label, ic, theme,
};

const FILTER_KINDS: [(FilterKind, &str); 5] = [
    (FilterKind::LowShelf, "Low Shelf"),
    (FilterKind::Peaking, "Peaking"),
    (FilterKind::HighShelf, "High Shelf"),
    (FilterKind::HighPass, "High Pass"),
    (FilterKind::LowPass, "Low Pass"),
];

/// Invisible scrollbar helper: mouse-wheel & trackpad scroll smoothly, zero bar ever renders.
fn m3_hidden_scroll<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(0)
                .scroller_width(0)
                .margin(0),
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Material 3 Expressive horizontal slider style with crisp thick active/inactive
/// track lines and authentic disabled visuals when gated off.
fn m3_slider_style(
    accent: Color,
    track_bg: Color,
    text_muted: Color,
    enabled: bool,
) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |_, status| {
        let active = if enabled {
            accent
        } else {
            Color {
                a: 0.30,
                ..text_muted
            }
        };
        let inactive = if enabled {
            track_bg
        } else {
            Color {
                a: 0.14,
                ..text_muted
            }
        };
        let handle_w = if enabled && matches!(status, slider::Status::Dragged) {
            8.0
        } else {
            6.0
        };
        slider::Style {
            rail: slider::Rail {
                backgrounds: (Background::Color(active), Background::Color(inactive)),
                width: 8.0,
                border: iced::border::rounded(999.0),
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Rectangle {
                    width: handle_w as u16,
                    border_radius: 999.0.into(),
                },
                background: Background::Color(active),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            },
        }
    }
}

/// Live expressive M3 rounded-bar waveform reactor driven by real `MicDspChain` samples.
struct MicReactorProgram {
    snapshot: MicReactorSnapshot,
    active_color: Color,
    idle_color: Color,
    clip_color: Color,
    track_color: Color,
}

impl canvas::Program<Message> for MicReactorProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width.max(1.0);
        let h = bounds.height.max(1.0);
        let count = self.snapshot.bars.len().max(1);
        let gap = 4.0_f32;
        let bar_w = ((w - gap * (count as f32 - 1.0)) / count as f32).max(2.5);
        let mid_y = h * 0.5;
        let max_h = (h - 14.0).max(8.0);

        for (i, &amp) in self.snapshot.bars.iter().enumerate() {
            let x = i as f32 * (bar_w + gap);
            let bg_bar = Path::rounded_rectangle(
                Point::new(x, mid_y - 3.0),
                Size::new(bar_w, 6.0),
                (bar_w * 0.5).into(),
            );
            frame.fill(&bg_bar, self.track_color);

            let bh = (amp.clamp(0.0, 1.0) * max_h).max(6.0);
            if amp > 0.015 {
                let col = if amp > 0.94 {
                    self.clip_color
                } else if self.snapshot.gate_open {
                    self.active_color
                } else {
                    self.idle_color
                };
                let bar = Path::rounded_rectangle(
                    Point::new(x, mid_y - bh * 0.5),
                    Size::new(bar_w, bh),
                    (bar_w * 0.5).into(),
                );
                frame.fill(&bar, col);
            }
        }

        vec![frame.into_geometry()]
    }
}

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

        let eq_on = eq.enabled;
        let mut pills = Row::new().spacing(8);
        for (i, node) in eq.nodes.iter().enumerate() {
            let is_sel = i == sel_idx;
            let lbl = format!("{} · {}", i + 1, filter_short_label(node.kind));
            let fg = if !eq_on {
                Color {
                    a: 0.36,
                    ..text_muted
                }
            } else if is_sel {
                on_sec_container
            } else if node.enabled {
                text_primary
            } else {
                text_muted
            };
            let btn = button(
                text(lbl)
                    .size(12)
                    .align_x(Horizontal::Center)
                    .width(Length::Fill)
                    .color(fg),
            )
            .width(Length::FillPortion(1))
            .padding(Padding::from([9, 6]))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if !eq_on {
                    Color {
                        a: if is_sel { 0.22 } else { 0.12 },
                        ..text_muted
                    }
                } else if is_sel {
                    sec_container
                } else if matches!(status, button::Status::Hovered) {
                    high_bg
                } else {
                    pill_bg
                })),
                border: iced::border::rounded(if is_sel { 14.0 } else { 999.0 }),
                ..Default::default()
            });
            pills = pills.push(if eq_on {
                btn.on_press(Message::SelectEqNode(id, i))
            } else {
                btn
            });
        }

        // Clean default inspector: Frequency + Gain only (disabled & dimmed when EQ is Off).
        let eq_label_color = if eq_on {
            text_muted
        } else {
            Color {
                a: 0.38,
                ..text_muted
            }
        };
        let basic_sliders = row![
            column![
                text(format!("Frequency · {:.0} Hz", sel_node.freq_hz))
                    .size(12.5)
                    .color(eq_label_color),
                slider(
                    20.0_f64.ln()..=20_000.0_f64.ln(),
                    sel_node.freq_hz.ln(),
                    move |v| {
                        if eq_on {
                            Message::SetEqNodeFreq(id, sel_idx, v.exp())
                        } else {
                            Message::Noop
                        }
                    },
                )
                .style(m3_slider_style(accent, high_bg, text_muted, eq_on))
                .step(0.01),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
            column![
                text(format!("Gain · {:+.1} dB", sel_node.gain_db))
                    .size(12.5)
                    .color(eq_label_color),
                slider(-12.0..=12.0, sel_node.gain_db, move |v| {
                    if eq_on {
                        Message::SetEqNodeGain(id, sel_idx, v)
                    } else {
                        Message::Noop
                    }
                })
                .style(m3_slider_style(accent, high_bg, text_muted, eq_on))
                .step(0.5),
            ]
            .spacing(6)
            .width(Length::FillPortion(1)),
        ]
        .spacing(24);

        let eq_t = self.eq_adv_anim.value.clamp(0.0, 1.0);
        let advanced_eq_block: Element<'_, Message> = if eq_t > 0.01 {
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

            let add_btn = button(text("+ Add band").size(12).color(if can_add {
                text_primary
            } else {
                text_muted
            }))
            .padding(Padding::from([6, 12]))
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

            let delete_btn: Element<'_, Message> = if can_delete {
                button(text("Delete").size(12).color(danger))
                    .padding(Padding::from([6, 12]))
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

            column![
                row![
                    toggler(sel_node.enabled)
                        .label("Band enabled")
                        .on_toggle(move |on| Message::ToggleEqNodeEnabled(id, sel_idx, on)),
                    Space::with_width(Length::Fill),
                    kind_row,
                    add_btn,
                    delete_btn,
                ]
                .spacing(10)
                .align_y(Vertical::Center),
                row![
                    column![
                        text(format!("Q · {:.2}", sel_node.q))
                            .size(12)
                            .color(eq_label_color),
                        slider(0.1_f64.ln()..=18.0_f64.ln(), sel_node.q.ln(), move |v| {
                            if eq_on {
                                Message::SetEqNodeQ(id, sel_idx, v.exp())
                            } else {
                                Message::Noop
                            }
                        })
                        .style(m3_slider_style(accent, high_bg, text_muted, eq_on))
                        .step(0.02),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                    column![
                        text(format!("Preamp · {:+.1} dB", eq.preamp_db))
                            .size(12)
                            .color(eq_label_color),
                        slider(-12.0..=12.0, eq.preamp_db, move |v| {
                            if eq_on {
                                Message::SetEqPreamp(id, v)
                            } else {
                                Message::Noop
                            }
                        })
                        .style(m3_slider_style(accent, high_bg, text_muted, eq_on))
                        .step(0.5),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(24),
            ]
            .spacing(12)
            .into()
        } else {
            Space::with_height(0).into()
        };

        let eq_more_btn = button(
            text(if self.show_eq_advanced {
                "Fewer options"
            } else {
                "More options"
            })
            .size(12)
            .color(if self.show_eq_advanced {
                on_sec_container
            } else {
                text_muted
            }),
        )
        .padding(Padding::from([7, 14]))
        .style(move |_, _| button::Style {
            background: Some(Background::Color(if self.show_eq_advanced {
                sec_container
            } else {
                pill_bg
            })),
            border: iced::border::rounded(999.0),
            ..Default::default()
        })
        .on_press(Message::ToggleEqAdvanced);

        let eq_card = container(
            column![
                row![
                    text("Equalizer").size(18).color(text_primary),
                    Space::with_width(Length::Fill),
                    eq_more_btn,
                    toggler(eq.enabled)
                        .label(if eq.enabled { "On" } else { "Off" })
                        .on_toggle(move |on| Message::ToggleEqEnabled(id, on)),
                    button(text("Reset").size(12.5).color(text_primary))
                        .padding(Padding::from([7, 14]))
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
                basic_sliders,
                container(advanced_eq_block)
                    .height(if eq_t > 0.01 {
                        Length::Fixed(118.0 * eq_t)
                    } else {
                        Length::Fixed(0.0)
                    })
                    .clip(true),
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

        // Spatial Audio & Effects (clean essential view + progressive disclosure)
        let fx = self.effects_state(id);
        let sp = fx.spatial;
        let vb = fx.volume_boost;
        let sv = fx.smart_volume;

        let mode_btn = |label: &'static str, mode: SpatialMode| -> Element<'_, Message> {
            let active = sp.mode == mode;
            let spatial_on = sp.enabled;
            let fg = if !spatial_on {
                Color {
                    a: 0.38,
                    ..text_muted
                }
            } else if active {
                on_sec_container
            } else {
                text_primary
            };
            let btn = button(text(label).size(12.5).color(fg))
                .padding(Padding::from([8, 16]))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(if !spatial_on {
                        // Explicit sRGB dark recessed tone (avoids wgpu linear-alpha brightening)
                        if self.config.dark_mode {
                            Color::from_rgb8(
                                if active { 0x2E } else { 0x23 },
                                if active { 0x26 } else { 0x1D },
                                if active { 0x20 } else { 0x19 },
                            )
                        } else {
                            Color::from_rgb8(
                                if active { 0xDF } else { 0xEC },
                                if active { 0xD5 } else { 0xE3 },
                                if active { 0xCE } else { 0xDC },
                            )
                        }
                    } else if active {
                        sec_container
                    } else {
                        pill_bg
                    })),
                    border: iced::border::rounded(if active { 14.0 } else { 999.0 }),
                    ..Default::default()
                });
            if spatial_on {
                btn.on_press(Message::SetSpatialMode(id, mode)).into()
            } else {
                btn.into()
            }
        };

        let fx_more_btn = button(
            text(if self.show_fx_advanced {
                "Fewer effects"
            } else {
                "More effects"
            })
            .size(12)
            .color(if self.show_fx_advanced {
                on_sec_container
            } else {
                text_muted
            }),
        )
        .padding(Padding::from([7, 14]))
        .style(move |_, _| button::Style {
            background: Some(Background::Color(if self.show_fx_advanced {
                sec_container
            } else {
                pill_bg
            })),
            border: iced::border::rounded(999.0),
            ..Default::default()
        })
        .on_press(Message::ToggleFxAdvanced);

        let spatial_on = sp.enabled;
        let boost_on = vb.enabled;
        let smart_on = sv.enabled;
        let sp_lbl_col = if spatial_on {
            text_muted
        } else {
            Color {
                a: 0.38,
                ..text_muted
            }
        };
        let vb_lbl_col = if boost_on {
            text_muted
        } else {
            Color {
                a: 0.38,
                ..text_muted
            }
        };
        let smart_lbl_col = if smart_on {
            text_muted
        } else {
            Color {
                a: 0.38,
                ..text_muted
            }
        };

        let fx_t = self.fx_adv_anim.value.clamp(0.0, 1.0);
        let advanced_fx_block: Element<'_, Message> = if fx_t > 0.01 {
            column![
                column![
                    text(format!("Distance · {:.0}%", sp.distance * 100.0))
                        .size(12.5)
                        .color(sp_lbl_col),
                    slider(0.0..=1.0, sp.distance, move |v| {
                        if spatial_on {
                            Message::SetSpatialDistance(id, v)
                        } else {
                            Message::Noop
                        }
                    })
                    .style(m3_slider_style(accent, high_bg, text_muted, spatial_on))
                    .step(0.02),
                ]
                .spacing(6),
                row![
                    column![
                        row![
                            text("Volume Boost").size(15).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(vb.enabled)
                                .label(if vb.enabled { "On" } else { "Off" })
                                .on_toggle(move |on| Message::ToggleVolumeBoost(id, on)),
                        ]
                        .align_y(Vertical::Center),
                        text(format!("+{:.1} dB", vb.gain_db))
                            .size(12)
                            .color(vb_lbl_col),
                        slider(0.0..=12.0, vb.gain_db, move |v| {
                            if boost_on {
                                Message::SetVolumeBoostDb(id, v)
                            } else {
                                Message::Noop
                            }
                        })
                        .style(m3_slider_style(accent, high_bg, text_muted, boost_on))
                        .step(0.5),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                    column![
                        row![
                            text("Smart Volume").size(15).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(sv.enabled)
                                .label(if sv.enabled { "On" } else { "Off" })
                                .on_toggle(move |on| Message::ToggleSmartVolume(id, on)),
                        ]
                        .align_y(Vertical::Center),
                        text(format!(
                            "Amount {:.0}%  ·  Target {:.0} dBFS",
                            sv.amount * 100.0,
                            sv.normalize_db
                        ))
                        .size(12)
                        .color(smart_lbl_col),
                        slider(0.0..=1.0, sv.amount, move |v| {
                            if smart_on {
                                Message::SetSmartVolumeAmount(id, v)
                            } else {
                                Message::Noop
                            }
                        })
                        .style(m3_slider_style(accent, high_bg, text_muted, smart_on))
                        .step(0.05),
                        slider(-24.0..=0.0, sv.normalize_db, move |v| {
                            if smart_on {
                                Message::SetSmartVolumeTarget(id, v)
                            } else {
                                Message::Noop
                            }
                        })
                        .style(m3_slider_style(accent, high_bg, text_muted, smart_on))
                        .step(1.0),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(24),
            ]
            .spacing(16)
            .into()
        } else {
            Space::with_height(0).into()
        };

        let spatial_card = container(
            column![
                row![
                    text("Spatial Audio").size(18).color(text_primary),
                    Space::with_width(Length::Fill),
                    mode_btn("Headphone", SpatialMode::Headphone),
                    mode_btn("Speaker", SpatialMode::Speaker),
                    fx_more_btn,
                    toggler(sp.enabled)
                        .label(if sp.enabled { "On" } else { "Off" })
                        .on_toggle(move |on| Message::ToggleSpatialEnabled(id, on)),
                ]
                .spacing(10)
                .align_y(Vertical::Center),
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
                    .color(sp_lbl_col),
                    slider(-1.0..=1.0, sp.tuning, move |v| {
                        if spatial_on {
                            Message::SetSpatialTuning(id, v)
                        } else {
                            Message::Noop
                        }
                    })
                    .style(m3_slider_style(accent, high_bg, text_muted, spatial_on))
                    .step(0.05),
                ]
                .spacing(6),
                container(advanced_fx_block)
                    .height(if fx_t > 0.01 {
                        Length::Fixed(188.0 * fx_t)
                    } else {
                        Length::Fixed(0.0)
                    })
                    .clip(true),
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

        m3_hidden_scroll(
            column![
                header,
                Space::with_height(16),
                eq_card,
                Space::with_height(16),
                spatial_card,
            ]
            .padding(24)
            .width(Length::Fill),
        )
    }

    /// Dedicated Microphone screen with **LIVE Audio Reactor** and clean noise controls (NO EQ).
    fn view_mic(&self) -> Element<'_, Message> {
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
        let mic = &self.config.mic_dsp;
        let ch_color = channel_glyph(ChannelId::Mic);
        let snap = &self.mic_snapshot;

        // Live Audio Reactor card
        let gate_pill_bg = if snap.gate_open {
            sec_container
        } else {
            pill_bg
        };
        let gate_pill_text = if snap.gate_open {
            on_sec_container
        } else {
            text_muted
        };
        let reactor_canvas = Canvas::new(MicReactorProgram {
            snapshot: snap.clone(),
            active_color: accent,
            idle_color: Color {
                a: 0.45,
                ..text_muted
            },
            clip_color: danger,
            track_color: high_bg,
        })
        .width(Length::Fill)
        .height(104);

        let status_text = if let Some(err) = &snap.error {
            format!("Capture unavailable: {err}")
        } else if snap.active {
            format!(
                "In {:+.0} dB  ·  Out {:+.0} dB  ·  Floor {:.0} dB",
                snap.input_db.max(-60.0),
                snap.output_db.max(-60.0),
                snap.noise_floor_db.max(-60.0)
            )
        } else {
            "Starting live microphone reactor…".to_string()
        };

        let reactor_card = container(
            column![
                row![
                    text("Live Mic Reactor").size(16).color(text_primary),
                    Space::with_width(Length::Fill),
                    container(
                        text(if snap.gate_open {
                            "GATE OPEN"
                        } else {
                            "GATE CLOSED"
                        })
                        .size(11)
                        .color(gate_pill_text),
                    )
                    .padding(Padding::from([5, 12]))
                    .style(move |_| container::Style {
                        background: Some(Background::Color(gate_pill_bg)),
                        border: iced::border::rounded(999.0),
                        ..Default::default()
                    }),
                ]
                .align_y(Vertical::Center),
                reactor_canvas,
                text(status_text).size(12).color(text_muted),
            ]
            .spacing(12),
        )
        .width(Length::Fill)
        .padding(20)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: iced::border::rounded(card_radius),
            ..Default::default()
        });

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
                    .on_press(Message::ApplyMicPreset(pid)),
            );
        }

        let adv_btn = button(
            text(if self.show_mic_advanced {
                "Hide advanced"
            } else {
                "Advanced"
            })
            .size(12)
            .color(if self.show_mic_advanced {
                on_sec_container
            } else {
                text_muted
            }),
        )
        .padding(Padding::from([7, 14]))
        .style(move |_, _| button::Style {
            background: Some(Background::Color(if self.show_mic_advanced {
                sec_container
            } else {
                pill_bg
            })),
            border: iced::border::rounded(999.0),
            ..Default::default()
        })
        .on_press(Message::ToggleMicAdvanced);

        let nc_on = mic.noise_cancellation.enabled;
        let bg_on = mic.background_reduction.enabled;
        let imp_on = mic.impact_reduction.enabled;
        let comp_on = mic.compressor.enabled;
        let gate_on = mic.noise_gate.enabled;
        let gate_manual = gate_on && !mic.noise_gate.auto_threshold;
        let dim = Color {
            a: 0.38,
            ..text_muted
        };

        let mic_t = self.mic_adv_anim.value.clamp(0.0, 1.0);
        let advanced_mic_block: Element<'_, Message> = if mic_t > 0.01 {
            column![
                row![
                    column![
                        row![
                            text("Impact & Click Reduction")
                                .size(15)
                                .color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(imp_on)
                                .label(if imp_on { "On" } else { "Off" })
                                .on_toggle(Message::ToggleMicImpactReduction),
                        ]
                        .align_y(Vertical::Center),
                        text(format!(
                            "Amount {:.0}%  ·  Sensitivity {:.0}%",
                            mic.impact_reduction.amount * 100.0,
                            mic.impact_reduction.sensitivity * 100.0
                        ))
                        .size(12)
                        .color(if imp_on { text_muted } else { dim }),
                        slider(0.0..=1.0, mic.impact_reduction.amount, move |v| {
                            if imp_on {
                                Message::SetMicImpactReductionAmount(v)
                            } else {
                                Message::Noop
                            }
                        },)
                        .style(m3_slider_style(accent, high_bg, text_muted, imp_on))
                        .step(0.02),
                        slider(0.0..=1.0, mic.impact_reduction.sensitivity, move |v| {
                            if imp_on {
                                Message::SetMicImpactSensitivity(v)
                            } else {
                                Message::Noop
                            }
                        },)
                        .style(m3_slider_style(accent, high_bg, text_muted, imp_on))
                        .step(0.02),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                    column![
                        row![
                            text("Voice Compressor").size(15).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(comp_on)
                                .label(if comp_on { "On" } else { "Off" })
                                .on_toggle(Message::ToggleMicCompressor),
                        ]
                        .align_y(Vertical::Center),
                        text(format!(
                            "Threshold {:.0} dB · Ratio {:.1}:1 · Makeup {:+.1} dB",
                            mic.compressor.threshold_db,
                            mic.compressor.ratio,
                            mic.compressor.makeup_gain_db
                        ))
                        .size(12)
                        .color(if comp_on { text_muted } else { dim }),
                        slider(-60.0..=0.0, mic.compressor.threshold_db, move |v| {
                            if comp_on {
                                Message::SetMicCompThreshold(v)
                            } else {
                                Message::Noop
                            }
                        })
                        .style(m3_slider_style(accent, high_bg, text_muted, comp_on))
                        .step(1.0),
                        slider(1.0..=20.0, mic.compressor.ratio, move |v| {
                            if comp_on {
                                Message::SetMicCompRatio(v)
                            } else {
                                Message::Noop
                            }
                        })
                        .style(m3_slider_style(accent, high_bg, text_muted, comp_on))
                        .step(0.5),
                        slider(-12.0..=24.0, mic.compressor.makeup_gain_db, move |v| {
                            if comp_on {
                                Message::SetMicCompMakeup(v)
                            } else {
                                Message::Noop
                            }
                        })
                        .style(m3_slider_style(accent, high_bg, text_muted, comp_on))
                        .step(0.5),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(24),
                row![
                    toggler(mic.noise_gate.auto_threshold)
                        .label("Auto Gate Threshold")
                        .on_toggle(move |on| {
                            if gate_on {
                                Message::ToggleMicGateAuto(on)
                            } else {
                                Message::Noop
                            }
                        }),
                    Space::with_width(Length::Fill),
                    text(format!(
                        "Gate {:.0} dBFS  ·  Range {:.0} dB",
                        mic.noise_gate.threshold_db, mic.noise_gate.range_db
                    ))
                    .size(12)
                    .color(if gate_on { text_muted } else { dim }),
                ]
                .align_y(Vertical::Center),
                row![
                    slider(-80.0..=0.0, mic.noise_gate.threshold_db, move |v| {
                        if gate_manual {
                            Message::SetMicGateThreshold(v)
                        } else {
                            Message::Noop
                        }
                    })
                    .style(m3_slider_style(accent, high_bg, text_muted, gate_manual))
                    .step(1.0),
                    slider(-96.0..=0.0, mic.noise_gate.range_db, move |v| {
                        if gate_on {
                            Message::SetMicGateRange(v)
                        } else {
                            Message::Noop
                        }
                    })
                    .style(m3_slider_style(accent, high_bg, text_muted, gate_on))
                    .step(1.0),
                ]
                .spacing(24),
            ]
            .spacing(16)
            .into()
        } else {
            Space::with_height(0).into()
        };

        let controls_card = container(
            column![
                row![
                    text("Noise Control").size(18).color(text_primary),
                    Space::with_width(Length::Fill),
                    toggler(gate_on)
                        .label("Noise Gate")
                        .on_toggle(Message::ToggleMicGate),
                    adv_btn,
                ]
                .spacing(14)
                .align_y(Vertical::Center),
                row![
                    column![
                        row![
                            text("Noise Cancellation").size(15).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(nc_on)
                                .label(if nc_on { "On" } else { "Off" })
                                .on_toggle(Message::ToggleMicNoiseCancel),
                        ]
                        .align_y(Vertical::Center),
                        text(format!(
                            "Intensity · {:.0}%",
                            mic.noise_cancellation.intensity * 100.0
                        ))
                        .size(12)
                        .color(if nc_on { text_muted } else { dim }),
                        slider(0.0..=1.0, mic.noise_cancellation.intensity, move |v| {
                            if nc_on {
                                Message::SetMicNoiseCancelIntensity(v)
                            } else {
                                Message::Noop
                            }
                        },)
                        .style(m3_slider_style(accent, high_bg, text_muted, nc_on))
                        .step(0.02),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                    column![
                        row![
                            text("Background Reduction").size(15).color(text_primary),
                            Space::with_width(Length::Fill),
                            toggler(bg_on)
                                .label(if bg_on { "On" } else { "Off" })
                                .on_toggle(Message::ToggleMicBgReduction),
                        ]
                        .align_y(Vertical::Center),
                        text(format!(
                            "Amount · {:.0}%",
                            mic.background_reduction.amount * 100.0
                        ))
                        .size(12)
                        .color(if bg_on { text_muted } else { dim }),
                        slider(0.0..=1.0, mic.background_reduction.amount, move |v| {
                            if bg_on {
                                Message::SetMicBgReductionAmount(v)
                            } else {
                                Message::Noop
                            }
                        },)
                        .style(m3_slider_style(accent, high_bg, text_muted, bg_on))
                        .step(0.02),
                    ]
                    .spacing(6)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(24),
                column![
                    text(format!("Input Gain · {:+.1} dB", mic.input_gain_db))
                        .size(12.5)
                        .color(text_muted),
                    slider(-24.0..=24.0, mic.input_gain_db, Message::SetMicInputGain)
                        .style(m3_slider_style(accent, high_bg, text_muted, true))
                        .step(0.5),
                ]
                .spacing(6),
                container(advanced_mic_block)
                    .height(if mic_t > 0.01 {
                        Length::Fixed(242.0 * mic_t)
                    } else {
                        Length::Fixed(0.0)
                    })
                    .clip(true),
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
            text("Mic").size(28).color(text_primary),
        ]
        .spacing(12)
        .align_y(Vertical::Center);

        m3_hidden_scroll(
            column![
                header,
                Space::with_height(14),
                reactor_card,
                Space::with_height(14),
                presets_row,
                Space::with_height(14),
                controls_card,
            ]
            .padding(24)
            .width(Length::Fill),
        )
    }

    pub(super) fn view_settings(&self) -> Element<'_, Message> {
        let lang = self.config.language;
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
                button(
                    text(lang.tr("← Back", "← Volver"))
                        .size(13)
                        .color(text_primary)
                )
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
                    text(lang.tr("Settings", "Ajustes"))
                        .size(28)
                        .color(text_primary),
                    Space::with_height(18),
                    cat_tile(
                        lang.tr("Appearance & Themes", "Apariencia y temas"),
                        lang.tr(
                            "Dark/light mode, language, accent color, custom CSS editor",
                            "Modo oscuro/claro, idioma, color de acento, editor CSS",
                        ),
                        NavGlyph::Settings,
                        SettingsCategory::Appearance,
                    ),
                    cat_tile(
                        lang.tr("Device Manager", "Gestor de dispositivos"),
                        lang.tr(
                            "Per-channel device priority and exclusions",
                            "Prioridad de dispositivos y exclusiones por canal",
                        ),
                        NavGlyph::Mixer,
                        SettingsCategory::Audio,
                    ),
                    cat_tile(
                        lang.tr("System & Startup", "Sistema e inicio"),
                        lang.tr(
                            "Autostart, system tray, updates, what's new",
                            "Inicio automático, bandeja, actualizaciones, novedades",
                        ),
                        NavGlyph::Aux,
                        SettingsCategory::System,
                    ),
                    cat_tile(
                        lang.tr("About RustMix", "Acerca de RustMix"),
                        lang.tr(
                            "Branch, version, GPL-3.0 license, themes folder",
                            "Rama, versión, licencia GPL-3.0, carpeta de temas",
                        ),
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

                let mut lang_row = Row::new().spacing(8);
                for option in AppLanguage::ALL {
                    let active = self.config.language == option;
                    let fg = if active {
                        on_sec_container
                    } else {
                        text_primary
                    };
                    lang_row = lang_row.push(
                        button(text(option.label()).size(12.5).color(fg))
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
                            .on_press(Message::SetLanguage(option)),
                    );
                }

                let accent_presets: [[u8; 3]; 6] = [
                    [255, 122, 26],  // Orange (default)
                    [96, 165, 250],  // Blue
                    [74, 222, 128],  // Green
                    [192, 132, 252], // Purple
                    [244, 114, 182], // Pink
                    [45, 212, 191],  // Teal
                ];
                let mut accent_row = Row::new().spacing(10).align_y(Vertical::Center);
                for rgb in accent_presets {
                    let is_sel = self.config.accent_rgb == rgb;
                    let col = Color::from_rgb8(rgb[0], rgb[1], rgb[2]);
                    accent_row = accent_row.push(
                        button(Space::with_width(24).height(24))
                            .width(34)
                            .height(34)
                            .style(move |_, _| button::Style {
                                background: Some(Background::Color(col)),
                                border: iced::Border {
                                    radius: 999.0.into(),
                                    width: if is_sel { 3.0 } else { 0.0 },
                                    color: text_primary,
                                },
                                ..Default::default()
                            })
                            .on_press(Message::SetAccent(rgb)),
                    );
                }

                let prefs_card = container(
                    column![
                        row![
                            text(lang.tr("Language", "Idioma"))
                                .size(15)
                                .color(text_primary),
                            Space::with_width(Length::Fill),
                            lang_row,
                        ]
                        .align_y(Vertical::Center),
                        row![
                            text(lang.tr("Accent color", "Color de acento"))
                                .size(15)
                                .color(text_primary),
                            Space::with_width(Length::Fill),
                            accent_row,
                        ]
                        .align_y(Vertical::Center),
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

                column![
                    back_bar(lang.tr("Appearance & Themes", "Apariencia y temas")),
                    Space::with_height(16),
                    prefs_card,
                    Space::with_height(14),
                    card,
                ]
                .into()
            }
            SettingsCategory::Audio => {
                let active_ch = self.device_manager_channel;
                let mut ch_bar = Row::new().spacing(8);
                for &ch in &APP_CHANNELS {
                    let selected = ch == active_ch;
                    let fg = if selected {
                        on_sec_container
                    } else {
                        text_primary
                    };
                    let dot_col = channel_glyph(ch);
                    ch_bar = ch_bar.push(
                        button(
                            row![
                                container(Space::with_width(0).height(0))
                                    .width(8)
                                    .height(8)
                                    .style(move |_| container::Style {
                                        background: Some(Background::Color(dot_col)),
                                        border: iced::border::rounded(4.0),
                                        ..Default::default()
                                    }),
                                text(channel_label(ch)).size(12.5).color(fg),
                            ]
                            .spacing(7)
                            .align_y(Vertical::Center),
                        )
                        .padding(Padding::from([8, 14]))
                        .style(move |_, status| button::Style {
                            background: Some(Background::Color(if selected {
                                sec_container
                            } else if matches!(status, button::Status::Hovered) {
                                high_bg
                            } else {
                                pill_bg
                            })),
                            border: iced::border::rounded(if selected { 14.0 } else { 999.0 }),
                            ..Default::default()
                        })
                        .on_press(Message::SelectDeviceManagerChannel(ch)),
                    );
                }

                let ordered = self.ordered_devices_for(active_ch);
                let count = ordered.len();
                let mut rows = Column::new().spacing(10);
                if ordered.is_empty() {
                    rows = rows.push(
                        text("No hardware devices detected for this channel.")
                            .size(13)
                            .color(text_muted),
                    );
                }
                for (idx, dev) in ordered.into_iter().enumerate() {
                    let excluded = self.is_device_excluded_for(active_ch, &dev.id);
                    let id_up = dev.id.clone();
                    let id_down = dev.id.clone();
                    let id_toggle = dev.id.clone();
                    let priority_badge =
                        container(text(format!("#{}", idx + 1)).size(11.5).color(if excluded {
                            text_muted
                        } else {
                            on_sec_container
                        }))
                        .padding(Padding::from([5, 10]))
                        .style(move |_| container::Style {
                            background: Some(Background::Color(if excluded {
                                pill_bg
                            } else {
                                sec_container
                            })),
                            border: iced::border::rounded(999.0),
                            ..Default::default()
                        });

                    let up_icon = Canvas::new(NavIconProgram {
                        glyph: NavGlyph::ChevronUp,
                        color: if idx == 0 { text_muted } else { text_primary },
                    })
                    .width(12)
                    .height(12);
                    let up_btn =
                        button(up_icon)
                            .padding(Padding::from([8, 10]))
                            .style(move |_, _| button::Style {
                                background: Some(Background::Color(pill_bg)),
                                border: iced::border::rounded(999.0),
                                ..Default::default()
                            });
                    let up_btn = if idx > 0 {
                        up_btn.on_press(Message::MoveDevicePriority(active_ch, id_up, -1))
                    } else {
                        up_btn
                    };

                    let down_icon = Canvas::new(NavIconProgram {
                        glyph: NavGlyph::ChevronDown,
                        color: if idx + 1 >= count {
                            text_muted
                        } else {
                            text_primary
                        },
                    })
                    .width(12)
                    .height(12);
                    let down_btn =
                        button(down_icon)
                            .padding(Padding::from([8, 10]))
                            .style(move |_, _| button::Style {
                                background: Some(Background::Color(pill_bg)),
                                border: iced::border::rounded(999.0),
                                ..Default::default()
                            });
                    let down_btn = if idx + 1 < count {
                        down_btn.on_press(Message::MoveDevicePriority(active_ch, id_down, 1))
                    } else {
                        down_btn
                    };

                    let excl_btn = button(
                        text(if excluded { "Include" } else { "Exclude" })
                            .size(12)
                            .color(if excluded { on_sec_container } else { danger }),
                    )
                    .padding(Padding::from([6, 14]))
                    .style(move |_, _| button::Style {
                        background: Some(Background::Color(if excluded {
                            sec_container
                        } else {
                            Color { a: 0.14, ..danger }
                        })),
                        border: iced::border::rounded(999.0),
                        ..Default::default()
                    })
                    .on_press(Message::ToggleDeviceExcluded(active_ch, id_toggle));

                    let label_col = column![
                        text(compact_device_name(&dev.name))
                            .size(14)
                            .color(if excluded { text_muted } else { text_primary }),
                        text(if excluded {
                            "Excluded from this channel's dropdown"
                        } else {
                            dev.name.as_str()
                        })
                        .size(11.5)
                        .color(text_muted),
                    ]
                    .spacing(2)
                    .width(Length::Fill);

                    rows = rows.push(
                        row![priority_badge, label_col, up_btn, down_btn, excl_btn]
                            .spacing(10)
                            .align_y(Vertical::Center),
                    );
                }

                let list_card = container(
                    column![
                        text(format!(
                            "{} · {}",
                            channel_label(active_ch),
                            if active_ch == ChannelId::Mic {
                                "Capture devices"
                            } else {
                                "Playback devices"
                            }
                        ))
                        .size(16)
                        .color(text_primary),
                        rows,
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
                    row![
                        back_bar("Device Manager"),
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
                    Space::with_height(8),
                    text("Independent priority (#1 first) and exclusions for each channel. RustMix virtual endpoints are hidden automatically.")
                        .size(12.5)
                        .color(text_muted),
                    Space::with_height(14),
                    ch_bar,
                    Space::with_height(14),
                    list_card,
                ]
                .into()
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
                    let ch_label = match ch {
                        UpdateChannel::Stable => lang.tr("Stable", "Estable"),
                        UpdateChannel::Beta => "Beta",
                        UpdateChannel::Development => lang.tr("Development", "Desarrollo"),
                    };
                    ch_row = ch_row.push(
                        button(text(ch_label).size(12.5).color(fg))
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

                let update_status_el: Element<'_, Message> =
                    self.update_status.as_ref().map_or_else(
                        || Space::with_height(0).into(),
                        |s| text(s.clone()).size(12.5).color(accent).into(),
                    );

                let wn_t = self.whats_new_anim.value.clamp(0.0, 1.0);
                let whats_new_block: Element<'_, Message> = if wn_t > 0.01 {
                    container(
                        column![
                            text(format!(
                                "{} · {} v{}-dev",
                                lang.tr("What's new", "Novedades"),
                                env!("RUSTMIX_GIT_BRANCH"),
                                env!("CARGO_PKG_VERSION")
                            ))
                            .size(15)
                            .color(text_primary),
                            text(lang.tr(
                                "• Pure Rust Iced frontend with Google Material 3 Expressive theme.",
                                "• Frontend puro en Rust con Iced y diseño Google Material 3 Expressive.",
                            ))
                            .size(12.5)
                            .color(text_muted),
                            text(lang.tr(
                                "• Spring animations, custom rounded window, live WASAPI meters & Mic Reactor.",
                                "• Animaciones con muelles, ventana redondeada personalizada, medidores WASAPI y reactor de micro en vivo.",
                            ))
                            .size(12.5)
                            .color(text_muted),
                            text(lang.tr(
                                "• Per-channel Device Manager (priority + exclusions) & CSS custom themes.",
                                "• Gestor de dispositivos por canal (prioridad + exclusiones) y temas CSS.",
                            ))
                            .size(12.5)
                            .color(text_muted),
                        ]
                        .spacing(8),
                    )
                    .width(Length::Fill)
                    .padding(18)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(pill_bg)),
                        border: iced::border::rounded(16.0),
                        ..Default::default()
                    })
                    .into()
                } else {
                    Space::with_height(0).into()
                };

                let card = container(
                    column![
                        row![
                            column![
                                text(lang.tr("Launch at startup", "Iniciar con Windows"))
                                    .size(15)
                                    .color(text_primary),
                                text(lang.tr(
                                    "Start RustMix automatically when signing in",
                                    "Abre RustMix automáticamente al iniciar sesión",
                                ))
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
                                text(lang.tr("Minimize to tray", "Minimizar a la bandeja"))
                                    .size(15)
                                    .color(text_primary),
                                text(lang.tr(
                                    "Keep running in the background when closing the window",
                                    "Sigue ejecutándose en segundo plano al cerrar la ventana",
                                ))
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
                        text(lang.tr("Update channel", "Canal de actualizaciones"))
                            .size(15)
                            .color(text_primary),
                        ch_row,
                        row![
                            button(
                                text(lang.tr("Check for updates", "Buscar actualizaciones"))
                                    .size(12.5)
                                    .color(on_sec_container),
                            )
                            .padding(Padding::from([9, 18]))
                            .style(move |_, _| button::Style {
                                background: Some(Background::Color(sec_container)),
                                border: iced::border::rounded(999.0),
                                ..Default::default()
                            })
                            .on_press(Message::CheckForUpdates),
                            button(
                                text(lang.tr("What's new", "Novedades"))
                                    .size(12.5)
                                    .color(text_primary),
                            )
                            .padding(Padding::from([9, 18]))
                            .style(move |_, _| button::Style {
                                background: Some(Background::Color(pill_bg)),
                                border: iced::border::rounded(999.0),
                                ..Default::default()
                            })
                            .on_press(Message::ToggleWhatsNew),
                        ]
                        .spacing(10),
                        update_status_el,
                        whats_new_block,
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

                column![
                    back_bar(lang.tr("System & Startup", "Sistema e inicio")),
                    Space::with_height(16),
                    card,
                ]
                .into()
            }
            SettingsCategory::About => {
                let card = container(
                    column![
                        row![
                            Canvas::new(BrandMarkProgram { accent })
                                .width(64)
                                .height(64),
                            column![
                                text("RustMix").size(24).color(text_primary),
                                text(format!(
                                    "{} · v{}-dev",
                                    env!("RUSTMIX_GIT_BRANCH"),
                                    env!("CARGO_PKG_VERSION")
                                ))
                                .size(13)
                                .color(accent),
                            ]
                            .spacing(4),
                        ]
                        .spacing(16)
                        .align_y(Vertical::Center),
                        text(lang.tr(
                            "Pure Rust desktop audio mixer built on Iced with Google Material 3 Expressive design tokens.",
                            "Mezclador de audio en Rust puro sobre Iced con tokens de diseño Google Material 3 Expressive.",
                        ))
                        .size(13)
                        .color(text_muted),
                        text(format!(
                            "{}: {}",
                            lang.tr("Themes folder", "Carpeta de temas"),
                            theme::themes_dir().display()
                        ))
                        .size(12)
                        .color(text_muted),
                        text("Copyright © Nynele · GPL-3.0-only")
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

                column![
                    back_bar(lang.tr("About RustMix", "Acerca de RustMix")),
                    Space::with_height(16),
                    card,
                ]
                .into()
            }
        };

        m3_hidden_scroll(container(content).padding(24).width(Length::Fill))
    }
}
