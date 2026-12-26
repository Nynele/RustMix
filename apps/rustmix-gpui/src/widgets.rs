use gpui_kit::{
    Bounds, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder,
    Pixels, Point, Styled as _, canvas, div, point, px, relative, size, svg,
};

use crate::config::EqBandConfig;
use crate::eq_graph::{
    EQ_MAX_DB, EQ_MIN_DB, db_to_norm_y, eval_eq_response_db, format_db, format_freq, freq_to_norm,
};
use crate::theme::{CARD_RADIUS, CONTROL_RADIUS, Palette, with_alpha};

/// Renders a crisp Lucide SVG icon bundled with `gpui-kit-assets`.
pub fn lucide_icon(path: &'static str, size_px: f32, color: Hsla) -> impl IntoElement {
    svg()
        .path(path)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .text_color(color)
}

/// Visual horizontal slider track (0.0..=1.0) painted with the single active accent.
#[allow(dead_code)]
pub fn h_slider_track(value_norm: f32, enabled: bool, palette: Palette) -> impl IntoElement {
    let clamped = value_norm.clamp(0.0, 1.0);
    let fill_color = if enabled {
        palette.accent
    } else {
        with_alpha(palette.text_muted, 0.40)
    };
    let knob_bg = if enabled {
        gpui_kit::white()
    } else {
        palette.control_bg
    };

    canvas(
        |bounds, _, _| bounds,
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let track_h = 5.0_f32;
            let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
            let ox = f32::from(bounds.origin.x);
            let w = f32::from(bounds.size.width).max(1.0);
            window.paint_quad(
                gpui_kit::fill(
                    Bounds {
                        origin: point(px(ox), px(cy - track_h * 0.5)),
                        size: size(px(w), px(track_h)),
                    },
                    palette.meter_track,
                )
                .corner_radii(px(track_h * 0.5)),
            );
            let fill_w = w * clamped;
            if fill_w > 1.0 {
                window.paint_quad(
                    gpui_kit::fill(
                        Bounds {
                            origin: point(px(ox), px(cy - track_h * 0.5)),
                            size: size(px(fill_w), px(track_h)),
                        },
                        fill_color,
                    )
                    .corner_radii(px(track_h * 0.5)),
                );
            }
            let r = 7.0_f32;
            let kx = (ox + fill_w).clamp(ox + r, ox + w - r);
            window.paint_quad(
                gpui_kit::fill(
                    Bounds {
                        origin: point(px(kx - r), px(cy - r)),
                        size: size(px(r * 2.0), px(r * 2.0)),
                    },
                    knob_bg,
                )
                .corner_radii(px(r))
                .border_widths(px(2.0))
                .border_color(fill_color),
            );
        },
    )
    .w_full()
    .h(px(20.0))
}

/// Reusable Fluent-style card container with consistent corner radius and border.
pub fn card(palette: Palette) -> Div {
    div()
        .rounded(px(CARD_RADIUS))
        .bg(palette.card_bg)
        .border_1()
        .border_color(palette.border_subtle)
        .p(px(16.0))
}

/// Reusable Fluent-style pill button.
pub fn pill_button(
    id: impl Into<gpui_kit::ElementId>,
    label: &str,
    active: bool,
    palette: Palette,
) -> gpui_kit::Stateful<Div> {
    let bg = if active {
        palette.accent
    } else {
        palette.control_bg
    };
    let fg = if active {
        gpui_kit::white()
    } else {
        palette.text_primary
    };
    let border = if active {
        palette.accent
    } else {
        palette.border
    };
    div()
        .id(id)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(CONTROL_RADIUS))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_sm()
        .text_color(fg)
        .cursor_pointer()
        .hover(|s| {
            s.bg(if active {
                palette.accent_hover
            } else {
                palette.control_hover
            })
        })
        .child(label.to_owned())
}

/// Reusable Fluent-style toggle switch using the single active accent.
pub fn toggle_switch(
    id: impl Into<gpui_kit::ElementId>,
    checked: bool,
    palette: Palette,
) -> gpui_kit::Stateful<Div> {
    let track_bg = if checked {
        palette.accent
    } else {
        palette.control_bg
    };
    let border_col = if checked {
        palette.accent
    } else {
        palette.border
    };
    let knob_bg = if checked {
        gpui_kit::white()
    } else {
        palette.text_secondary
    };
    div()
        .id(id)
        .w(px(40.0))
        .h(px(22.0))
        .rounded(px(11.0))
        .bg(track_bg)
        .border_1()
        .border_color(border_col)
        .relative()
        .cursor_pointer()
        .flex()
        .items_center()
        .child(
            div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(knob_bg)
                .absolute()
                .left(px(if checked { 21.0 } else { 2.0 })),
        )
}

/// Interactive parametric EQ curve canvas with real biquad magnitude response, filled area,
/// grid lines, and draggable band nodes.
pub fn eq_curve_graph(
    bands: [EqBandConfig; 5],
    enabled: bool,
    active_drag: Option<usize>,
    palette: Palette,
) -> impl IntoElement {
    let accent = if enabled {
        palette.accent
    } else {
        with_alpha(palette.text_muted, 0.55)
    };
    let fill_col = with_alpha(accent, if palette.dark { 0.22 } else { 0.16 });
    let grid_col = with_alpha(palette.border, 0.55);
    let zero_col = with_alpha(palette.text_secondary, 0.42);
    let text_col = palette.text_muted;

    canvas(
        |bounds, _, _| bounds,
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width).max(1.0);
            let h = f32::from(bounds.size.height).max(1.0);
            let pad_l = 12.0_f32;
            let pad_r = 12.0_f32;
            let pad_t = 12.0_f32;
            let pad_b = 18.0_f32;
            let plot_w = (w - pad_l - pad_r).max(1.0);
            let plot_h = (h - pad_t - pad_b).max(1.0);
            let plot_x = ox + pad_l;
            let plot_y = oy + pad_t;

            // Horizontal dB grid lines (-12, -6, 0, +6, +12)
            for db in [EQ_MIN_DB, -6.0, 0.0, 6.0, EQ_MAX_DB] {
                let y = db_to_norm_y(db).mul_add(plot_h, plot_y);
                let line_col = if db.abs() < 0.01 { zero_col } else { grid_col };
                window.paint_quad(gpui_kit::fill(
                    Bounds {
                        origin: point(px(plot_x), px(y)),
                        size: size(px(plot_w), px(if db.abs() < 0.01 { 1.5 } else { 1.0 })),
                    },
                    line_col,
                ));
            }

            // Vertical log-frequency grid lines
            for f in [
                50.0_f32, 100.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
            ] {
                let x = freq_to_norm(f).mul_add(plot_w, plot_x);
                window.paint_quad(gpui_kit::fill(
                    Bounds {
                        origin: point(px(x), px(plot_y)),
                        size: size(px(1.0), px(plot_h)),
                    },
                    grid_col,
                ));
            }

            // Compute curve points
            let steps = 96_usize;
            let zero_y = db_to_norm_y(0.0).mul_add(plot_h, plot_y);
            let mut curve_pts: Vec<Point<Pixels>> = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let freq = crate::eq_graph::norm_to_freq(t);
                let db = eval_eq_response_db(&bands, freq);
                let x = t.mul_add(plot_w, plot_x);
                let y = db_to_norm_y(db).mul_add(plot_h, plot_y);
                curve_pts.push(point(px(x), px(y)));
            }

            // Filled area between curve and 0 dB line
            let mut fill_builder = PathBuilder::fill();
            fill_builder.move_to(point(px(plot_x), px(zero_y)));
            for pt in &curve_pts {
                fill_builder.line_to(*pt);
            }
            fill_builder.line_to(point(px(plot_x + plot_w), px(zero_y)));
            fill_builder.close();
            if let Ok(path) = fill_builder.build() {
                window.paint_path(path, fill_col);
            }

            // Connected curve stroke
            let mut stroke_builder = PathBuilder::stroke(px(2.5));
            if let Some(first) = curve_pts.first() {
                stroke_builder.move_to(*first);
                for pt in curve_pts.iter().skip(1) {
                    stroke_builder.line_to(*pt);
                }
            }
            if let Ok(path) = stroke_builder.build() {
                window.paint_path(path, accent);
            }

            // Draggable control point nodes
            for (idx, band) in bands.iter().enumerate() {
                let bx = freq_to_norm(band.freq_hz).mul_add(plot_w, plot_x);
                let by = db_to_norm_y(band.gain_db).mul_add(plot_h, plot_y);
                let is_active = active_drag == Some(idx);
                let r = if is_active { 8.5_f32 } else { 6.5_f32 };
                if is_active {
                    let halo_r = 14.0_f32;
                    window.paint_quad(
                        gpui_kit::fill(
                            Bounds {
                                origin: point(px(bx - halo_r), px(by - halo_r)),
                                size: size(px(halo_r * 2.0), px(halo_r * 2.0)),
                            },
                            with_alpha(accent, 0.28),
                        )
                        .corner_radii(px(halo_r)),
                    );
                }
                window.paint_quad(
                    gpui_kit::fill(
                        Bounds {
                            origin: point(px(bx - r), px(by - r)),
                            size: size(px(r * 2.0), px(r * 2.0)),
                        },
                        if enabled {
                            gpui_kit::white()
                        } else {
                            palette.control_bg
                        },
                    )
                    .corner_radii(px(r))
                    .border_widths(px(2.0))
                    .border_color(accent),
                );
            }

            let _ = (format_db, format_freq, text_col, relative);
        },
    )
    .size_full()
}

/// Radial 7-node Spatial Audio speaker ring painted cleanly with GPUI canvas.
pub fn spatial_ring(enabled: bool, distance: f32, palette: Palette) -> impl IntoElement {
    let color = if enabled {
        palette.accent
    } else {
        with_alpha(palette.text_muted, 0.45)
    };
    let ring_bg = with_alpha(color, 0.10);

    canvas(
        |bounds, _, _| bounds,
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let cx = f32::mul_add(
                f32::from(bounds.size.width),
                0.5,
                f32::from(bounds.origin.x),
            );
            let cy = f32::mul_add(
                f32::from(bounds.size.height),
                0.5,
                f32::from(bounds.origin.y),
            );
            let min_dim = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
            let ring_r = (min_dim * 0.40) * (distance / 100.0).clamp(0.45, 1.0);

            // Outer ring
            window.paint_quad(
                gpui_kit::fill(
                    Bounds {
                        origin: point(px(cx - ring_r), px(cy - ring_r)),
                        size: size(px(ring_r * 2.0), px(ring_r * 2.0)),
                    },
                    ring_bg,
                )
                .corner_radii(px(ring_r))
                .border_widths(px(1.5))
                .border_color(color),
            );

            // Center listener dot
            let lr = 6.0_f32;
            window.paint_quad(
                gpui_kit::fill(
                    Bounds {
                        origin: point(px(cx - lr), px(cy - lr)),
                        size: size(px(lr * 2.0), px(lr * 2.0)),
                    },
                    color,
                )
                .corner_radii(px(lr)),
            );

            // 7 virtual speaker nodes
            for i in 0..7_u32 {
                let angle =
                    (i as f32 / 7.0).mul_add(std::f32::consts::TAU, -std::f32::consts::FRAC_PI_2);
                let px_x = ring_r.mul_add(angle.cos(), cx);
                let px_y = ring_r.mul_add(angle.sin(), cy);
                let sr = 4.0_f32;
                window.paint_quad(
                    gpui_kit::fill(
                        Bounds {
                            origin: point(px(px_x - sr), px(px_y - sr)),
                            size: size(px(sr * 2.0), px(sr * 2.0)),
                        },
                        color,
                    )
                    .corner_radii(px(sr)),
                );
            }
        },
    )
    .w(px(116.0))
    .h(px(116.0))
}
