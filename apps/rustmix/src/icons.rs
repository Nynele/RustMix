//! Crisp monochrome vector icons styled after Windows Segoe Fluent Icons.
//! Drawn with `egui::Painter` so no glyphs ever render as missing boxes.

use eframe::egui;

#[derive(Debug, Clone, Copy)]
pub enum FluentIcon {
    Hamburger,
    Mixer,
    Game,
    Chat,
    Media,
    Aux,
    Mic,
    Settings,
}

#[allow(clippy::too_many_lines)]
pub fn draw_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    icon: FluentIcon,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(1.4_f32, color);
    let cx = center.x;
    let cy = center.y;

    match icon {
        FluentIcon::Hamburger => {
            for dy in [-4.5_f32, 0.0, 4.5] {
                painter.line_segment(
                    [egui::pos2(cx - 6.0, cy + dy), egui::pos2(cx + 6.0, cy + dy)],
                    stroke,
                );
            }
        }
        FluentIcon::Mixer => {
            let bars: [(f32, f32); 3] = [(-4.5, -2.0), (0.0, 2.5), (4.5, -1.0)];
            for (dx, knob_dy) in bars {
                painter.line_segment(
                    [egui::pos2(cx + dx, cy - 6.0), egui::pos2(cx + dx, cy + 6.0)],
                    stroke,
                );
                painter.circle_filled(egui::pos2(cx + dx, cy + knob_dy), 2.1, color);
            }
        }
        FluentIcon::Game => {
            let body = egui::Rect::from_center_size(center, egui::vec2(14.0, 9.0));
            painter.rect_stroke(body, 3.5, stroke);
            painter.line_segment([egui::pos2(cx - 4.5, cy), egui::pos2(cx - 1.5, cy)], stroke);
            painter.line_segment(
                [
                    egui::pos2(cx - 3.0, cy - 1.5),
                    egui::pos2(cx - 3.0, cy + 1.5),
                ],
                stroke,
            );
            painter.circle_filled(egui::pos2(cx + 3.0, cy - 1.2), 1.0, color);
            painter.circle_filled(egui::pos2(cx + 4.5, cy + 1.2), 1.0, color);
        }
        FluentIcon::Chat => {
            let bubble =
                egui::Rect::from_center_size(egui::pos2(cx, cy - 1.0), egui::vec2(13.0, 9.5));
            painter.rect_stroke(bubble, 2.5, stroke);
            painter.line_segment(
                [
                    egui::pos2(cx - 3.5, cy + 3.5),
                    egui::pos2(cx - 5.0, cy + 6.5),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(cx - 5.0, cy + 6.5),
                    egui::pos2(cx - 0.5, cy + 3.5),
                ],
                stroke,
            );
        }
        FluentIcon::Media => {
            let pts = vec![
                egui::pos2(cx - 3.5, cy - 5.5),
                egui::pos2(cx + 5.0, cy),
                egui::pos2(cx - 3.5, cy + 5.5),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        FluentIcon::Aux => {
            let pts = vec![
                egui::pos2(cx - 6.5, cy),
                egui::pos2(cx - 3.5, cy),
                egui::pos2(cx - 1.5, cy - 5.0),
                egui::pos2(cx + 1.5, cy + 5.0),
                egui::pos2(cx + 3.5, cy),
                egui::pos2(cx + 6.5, cy),
            ];
            painter.add(egui::Shape::line(pts, stroke));
        }
        FluentIcon::Mic => {
            let cap = egui::Rect::from_center_size(egui::pos2(cx, cy - 2.0), egui::vec2(5.5, 8.5));
            painter.rect_stroke(cap, 2.8, stroke);
            painter.line_segment([egui::pos2(cx, cy + 4.0), egui::pos2(cx, cy + 6.5)], stroke);
            painter.line_segment(
                [
                    egui::pos2(cx - 3.5, cy + 6.5),
                    egui::pos2(cx + 3.5, cy + 6.5),
                ],
                stroke,
            );
        }
        FluentIcon::Settings => {
            painter.circle_stroke(center, 5.5, stroke);
            painter.circle_stroke(center, 2.2, stroke);
            for i in 0..4 {
                #[allow(clippy::cast_precision_loss)]
                let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
                let (s, c) = angle.sin_cos();
                painter.line_segment(
                    [
                        egui::pos2(c.mul_add(-7.0, cx), s.mul_add(-7.0, cy)),
                        egui::pos2(c.mul_add(-5.2, cx), s.mul_add(-5.2, cy)),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        egui::pos2(c.mul_add(5.2, cx), s.mul_add(5.2, cy)),
                        egui::pos2(c.mul_add(7.0, cx), s.mul_add(7.0, cy)),
                    ],
                    stroke,
                );
            }
        }
    }
}
