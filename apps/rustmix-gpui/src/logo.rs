use gpui_kit::{Div, Hsla, ParentElement as _, Styled as _, div, px, relative};

use crate::theme::{Palette, with_alpha};

/// Renders the signature `RustMix` 3-vertical-fader logo mark tinted by the single active accent.
pub fn logo_mark(size: f32, palette: Palette) -> Div {
    let track_w = (size * 0.13).clamp(2.5, 6.0);
    let cap_w = (size * 0.25).clamp(5.0, 12.0);
    let cap_h = (size * 0.15).clamp(3.0, 7.0);
    let track_bg: Hsla = if palette.dark {
        with_alpha(palette.text_primary, 0.20)
    } else {
        with_alpha(palette.text_primary, 0.16)
    };
    let cap_bg: Hsla = if palette.dark {
        palette.text_primary
    } else {
        palette.card_bg
    };

    // Normalized fill levels from bottom for the three vertical faders.
    let levels = [0.68_f32, 0.36_f32, 0.80_f32];
    let gap = (cap_w.mul_add(-3.0, size) / 2.0).max(1.0);

    let mut row = div()
        .w(px(size))
        .h(px(size))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(gap));

    for level in levels {
        let track_h = size * 0.84;
        let fill_h = (track_h * level).max(track_w);
        let cap_bottom = cap_h.mul_add(-0.5, fill_h).clamp(0.0, track_h - cap_h);
        row = row.child(
            div()
                .relative()
                .w(px(cap_w))
                .h(px(track_h))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(track_w))
                        .h(px(track_h))
                        .rounded(px(track_w * 0.5))
                        .bg(track_bg),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .w(px(track_w))
                        .h(px(fill_h))
                        .rounded(px(track_w * 0.5))
                        .bg(palette.accent),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(cap_bottom))
                        .w(px(cap_w))
                        .h(px(cap_h))
                        .rounded(px(cap_h * 0.45))
                        .bg(cap_bg)
                        .border_1()
                        .border_color(palette.accent),
                ),
        );
    }

    row
}

/// Generates an RGBA pixel buffer for the 3-fader logo mark used for the Windows tray and taskbar icons.
pub fn render_logo_rgba(size: u32, accent_rgb: [u8; 3]) -> Vec<u8> {
    let w = size as usize;
    let h = size as usize;
    let mut pixels = vec![0u8; w * h * 4];
    let s = size as f32;

    let set_px = |buf: &mut [u8], x: i32, y: i32, r: u8, g: u8, b: u8, a: u8| {
        if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
            return;
        }
        let idx = (y as usize * w + x as usize) * 4;
        let src_a = f32::from(a) / 255.0;
        let dst_a = f32::from(buf[idx + 3]) / 255.0;
        let out_a = f32::mul_add(dst_a, 1.0 - src_a, src_a);
        if out_a <= 0.001 {
            return;
        }
        for (c, &src) in [r, g, b].iter().enumerate() {
            let dst = f32::from(buf[idx + c]);
            let blended = f32::mul_add(dst * dst_a, 1.0 - src_a, f32::from(src) * src_a) / out_a;
            buf[idx + c] = blended.clamp(0.0, 255.0) as u8;
        }
        buf[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
    };

    let fill_rect = |buf: &mut [u8], x0: f32, y0: f32, x1: f32, y1: f32, col: [u8; 4]| {
        let ix0 = x0.floor() as i32;
        let iy0 = y0.floor() as i32;
        let ix1 = x1.ceil() as i32;
        let iy1 = y1.ceil() as i32;
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                set_px(buf, x, y, col[0], col[1], col[2], col[3]);
            }
        }
    };

    // Subtle dark rounded backing so the accent logo reads clearly on both light & dark taskbars.
    let pad = s * 0.06;
    fill_rect(&mut pixels, pad, pad, s - pad, s - pad, [22, 24, 29, 240]);

    let track_w = (s * 0.10).max(2.0);
    let cap_w = (s * 0.22).max(4.0);
    let cap_h = (s * 0.12).max(2.5);
    let top = s * 0.18;
    let bottom = s * 0.82;
    let track_h = bottom - top;

    for (x_frac, level) in [(0.24_f32, 0.68_f32), (0.50, 0.36), (0.76, 0.80)] {
        let cx = s * x_frac;
        let fill_top = track_h.mul_add(-level, bottom);
        // Track background
        fill_rect(
            &mut pixels,
            track_w.mul_add(-0.5, cx),
            top,
            track_w.mul_add(0.5, cx),
            bottom,
            [255, 255, 255, 70],
        );
        // Accent fill
        fill_rect(
            &mut pixels,
            track_w.mul_add(-0.5, cx),
            fill_top,
            track_w.mul_add(0.5, cx),
            bottom,
            [accent_rgb[0], accent_rgb[1], accent_rgb[2], 255],
        );
        // Cap outline in accent
        fill_rect(
            &mut pixels,
            cap_w.mul_add(-0.5, cx),
            cap_h.mul_add(-0.5, fill_top),
            cap_w.mul_add(0.5, cx),
            cap_h.mul_add(0.5, fill_top),
            [accent_rgb[0], accent_rgb[1], accent_rgb[2], 255],
        );
        // Cap inner highlight
        fill_rect(
            &mut pixels,
            cap_w.mul_add(-0.35, cx),
            cap_h.mul_add(-0.28, fill_top),
            cap_w.mul_add(0.35, cx),
            cap_h.mul_add(0.28, fill_top),
            [248, 249, 251, 255],
        );
    }

    let _ = relative;
    pixels
}
