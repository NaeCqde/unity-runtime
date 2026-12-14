//! The heads-up display: score, clock and orbs-remaining as seven-segment digits on translucent panels, plus a full-screen tint for the win/loss state. Everything is blitted through [`UiDrawList::add_rect`] and [`UiDrawList::add_rect_outline`], so the HUD needs no texture atlas and no font file; the colour legend is printed to stderr when the window opens and documented in the README.

use unity_render_core::ui::UiDrawList;

use crate::game::GameState;

/// The segments that light for each digit, by name: a top, b top-right, c bottom-right, d bottom, e bottom-left, f top-left, g middle.
const SEG_FOR_DIGIT: [&str; 10] = [
    "abcdef", "bc", "abged", "abgcd", "fgbc", "afgcd", "afgedc", "abc", "abcdefg", "abcdfg",
];

/// The rectangle one named segment occupies inside a digit box of `dw x dh` pixels with stroke thickness `th`, in pixel coordinates relative to the box origin.
fn seg_rect(seg: char, dw: f32, dh: f32, th: f32) -> [f32; 4] {
    let half = dh * 0.5;
    match seg {
        'a' => [th, 0.0, dw - 2.0 * th, th],
        'b' => [dw - th, th, th, half - 2.0 * th],
        'c' => [dw - th, half + th, th, half - 2.0 * th],
        'd' => [th, dh - th, dw - 2.0 * th, th],
        'e' => [0.0, half + th, th, half - 2.0 * th],
        'f' => [0.0, th, th, half - 2.0 * th],
        _ => [th, half - th * 0.5, dw - 2.0 * th, th], // g middle bar
    }
}

/// Draw one seven-segment digit at `(x, y)` inside a `dw x dh` box tinted `color`.
pub fn draw_digit(
    ui: &mut UiDrawList,
    x: f32,
    y: f32,
    dw: f32,
    dh: f32,
    color: [f32; 4],
    digit: u8,
) {
    let segs = SEG_FOR_DIGIT[(digit % 10) as usize];
    for seg in segs.chars() {
        let [ox, oy, w, h] = seg_rect(seg, dw, dh, dw * 0.16);
        ui.add_rect(x + ox, y + oy, w.max(1.0), h.max(1.0), color);
    }
}

/// Draw a non-negative integer left-aligned at `(x, y)`, each digit in a `dw x dh` box with `gap` between them.
#[allow(clippy::too_many_arguments)]
pub fn draw_number(
    ui: &mut UiDrawList,
    x: f32,
    y: f32,
    dw: f32,
    dh: f32,
    gap: f32,
    color: [f32; 4],
    value: i64,
) {
    let text = value.to_string();
    let mut cursor = x;
    for ch in text.chars() {
        let d = ch.to_digit(10).unwrap_or(0) as u8;
        draw_digit(ui, cursor, y, dw, dh, color, d);
        cursor += dw + gap;
    }
}

/// The colour legend printed to stderr when the window opens.
pub fn legend() -> String {
    "HUD legend: cyan=score yellow=time gold=orbs left; green overlay win red overlay loss"
        .to_string()
}

/// Draw the whole HUD for `state` at screen size `(w, h)`: three readout rows on a panel top-left and a centred result overlay once the match ends.
pub fn draw_hud(ui: &mut UiDrawList, state: &GameState, w: f32, h: f32) {
    const MARKER_SCORE: [f32; 4] = [0.25, 0.75, 1.0, 1.0];
    const MARKER_TIME_HI: [f32; 4] = [1.0, 0.85, 0.25, 1.0];
    const MARKER_TIME_LO: [f32; 4] = [1.0, 0.3, 0.25, 1.0];
    const MARKER_ORBS: [f32; 4] = [1.0, 0.85, 0.25, 1.0];

    let dw = 16.0;
    let dh = 24.0;
    let gap = 5.0;
    let row_h = dh + 8.0;
    let panel_x = 16.0;
    let panel_y = 16.0;
    let panel_w = 44.0 + dw * 4.0 + gap * 3.0;
    let panel_h = 12.0 + row_h * 3.0;
    ui.add_rect(panel_x, panel_y, panel_w, panel_h, [0.0, 0.0, 0.0, 0.45]);
    ui.add_rect_outline(
        panel_x,
        panel_y,
        panel_w,
        panel_h,
        2.0,
        [1.0, 1.0, 1.0, 0.25],
    );

    let time_color = if state.time_left > 10.0 {
        MARKER_TIME_HI
    } else {
        MARKER_TIME_LO
    };
    draw_row(
        ui,
        panel_x + 28.0,
        panel_y + 6.0,
        state.score as i64,
        dw,
        dh,
        gap,
        MARKER_SCORE,
    );
    draw_row(
        ui,
        panel_x + 28.0,
        panel_y + 6.0 + row_h,
        state.time_left.ceil() as i64,
        dw,
        dh,
        gap,
        time_color,
    );
    draw_row(
        ui,
        panel_x + 28.0,
        panel_y + 6.0 + row_h * 2.0,
        state.orbs_left() as i64,
        dw,
        dh,
        gap,
        MARKER_ORBS,
    );

    if state.won || state.lost {
        let tint = if state.won {
            [0.1, 0.8, 0.3]
        } else {
            [0.9, 0.15, 0.15]
        };
        ui.add_rect(0.0, 0.0, w, h, [tint[0], tint[1], tint[2], 0.22]);
        let big_dw = dw * 2.5;
        let big_dh = dh * 2.5;
        let count = if state.won {
            0i64
        } else {
            state.orbs_left() as i64
        };
        let text = count.to_string();
        let total_w = text.len() as f32 * big_dw + (text.len() as f32 - 1.0) * gap * 2.5;
        let mut cx = (w - total_w) * 0.5;
        let cy = (h - big_dh) * 0.5;
        for ch in text.chars() {
            let d = ch.to_digit(10).unwrap_or(0) as u8;
            draw_digit(ui, cx, cy, big_dw, big_dh, [1.0, 1.0, 1.0, 1.0], d);
            cx += big_dw + gap * 2.5;
        }
    }
}

/// One HUD row: a coloured marker square followed by `value` in seven-segment digits at `(x, y)`.
#[allow(clippy::too_many_arguments)]
fn draw_row(
    ui: &mut UiDrawList,
    x: f32,
    y: f32,
    value: i64,
    dw: f32,
    dh: f32,
    gap: f32,
    marker: [f32; 4],
) {
    ui.add_rect(x - 18.0, y + dh * 0.2, 12.0, dh * 0.6, marker);
    draw_number(ui, x, y, dw, dh, gap, [1.0, 1.0, 1.0, 1.0], value);
}
