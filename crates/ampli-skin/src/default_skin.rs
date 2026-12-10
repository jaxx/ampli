//! ampli's built-in skin, drawn in code. Original artwork in the classic sprite layout, so any
//! classic skin can replace any part of it.

use crate::bitmap::{Bitmap, Rect, mix, rgb};
use crate::config::VisColors;
use crate::font::{draw_char, draw_text, text_width};
use crate::sprites::{self, Sheet};

// Palette
pub(crate) const BODY_TOP: u32 = rgb(0x2C, 0x31, 0x3C);
pub(crate) const BODY_BOTTOM: u32 = rgb(0x1A, 0x1D, 0x24);
pub(crate) const EDGE_LIGHT: u32 = rgb(0x4E, 0x57, 0x68);
pub(crate) const EDGE_DARK: u32 = rgb(0x0B, 0x0D, 0x11);
pub(crate) const LCD: u32 = rgb(0x06, 0x0A, 0x0D);
pub(crate) const ACCENT: u32 = rgb(0x3F, 0xD0, 0xC9);
pub(crate) const ACCENT_DIM: u32 = rgb(0x1E, 0x5E, 0x5B);
const GHOST: u32 = rgb(0x0E, 0x1E, 0x1F);
pub(crate) const WARM: u32 = rgb(0xF2, 0xA2, 0x3C);
const BUTTON_TOP: u32 = rgb(0x3A, 0x41, 0x4E);
const BUTTON_BOTTOM: u32 = rgb(0x24, 0x28, 0x31);
const ICON: u32 = rgb(0xC9, 0xD3, 0xDC);
const MUTED: u32 = rgb(0x6B, 0x75, 0x84);

pub fn sheet(sheet: Sheet) -> Bitmap {
    match sheet {
        Sheet::Main => main(),
        Sheet::CButtons => cbuttons(),
        Sheet::TitleBar => titlebar(),
        Sheet::Numbers => numbers(),
        // The default skin uses NUMBERS; this is only drawn if a skin's NUMS_EX is broken.
        Sheet::NumsEx => numbers_ex(),
        Sheet::PlayPaus => playpaus(),
        Sheet::MonoSter => monoster(),
        Sheet::PosBar => posbar(),
        Sheet::Volume => volume(),
        Sheet::Balance => balance(),
        Sheet::ShufRep => shufrep(),
        Sheet::Text => text(),
        Sheet::EqMain => eqmain(),
        Sheet::EqEx => eq_ex(),
        Sheet::PlEdit => pledit(),
    }
}

pub fn vis_colors() -> VisColors {
    let mut colors = [0; 24];
    colors[0] = LCD;
    colors[1] = GHOST;
    for (i, slot) in colors[2..18].iter_mut().enumerate() {
        *slot = mix(WARM, ACCENT, i as f32 / 15.0);
    }
    for (i, slot) in colors[18..23].iter_mut().enumerate() {
        *slot = mix(ACCENT, ACCENT_DIM, i as f32 / 4.0);
    }
    colors[23] = ICON;
    colors
}

/// An inset LCD panel.
fn lcd(bmp: &mut Bitmap, r: Rect) {
    bmp.fill(r, LCD);
    bmp.bevel(r, EDGE_DARK, EDGE_LIGHT);
}

/// A raised button face; `pressed` draws it pushed in.
fn button_face(bmp: &mut Bitmap, r: Rect, pressed: bool) {
    if pressed {
        bmp.vgradient(r, BUTTON_BOTTOM, BUTTON_TOP);
        bmp.bevel(r, EDGE_DARK, EDGE_LIGHT);
    } else {
        bmp.vgradient(r, BUTTON_TOP, BUTTON_BOTTOM);
        bmp.bevel(r, EDGE_LIGHT, EDGE_DARK);
    }
}

/// A triangle `h` pixels tall pointing right (or left), with its flat side at `x`.
fn triangle(bmp: &mut Bitmap, x: i32, y: i32, h: i32, right: bool, color: u32) {
    let half = h / 2;
    for row in 0..h {
        let width = half - (row - half).abs() + 1;
        for col in 0..width {
            let px = if right { x + col } else { x - col };
            bmp.set(px, y + row, color);
        }
    }
}

fn main() -> Bitmap {
    let mut bmp = Bitmap::new(275, 116, BODY_BOTTOM);
    bmp.vgradient(Rect::new(0, 0, 275, 116), BODY_TOP, BODY_BOTTOM);
    bmp.bevel(Rect::new(0, 0, 275, 116), EDGE_LIGHT, EDGE_DARK);
    // Left display: play state, time and visualizer.
    lcd(&mut bmp, Rect::new(20, 22, 84, 40));
    // Colon between minutes and seconds of the time display.
    bmp.fill(Rect::new(72, 29, 2, 2), ACCENT);
    bmp.fill(Rect::new(72, 34, 2, 2), ACCENT);
    // Right display: title, bitrate, sample rate, channels.
    lcd(&mut bmp, Rect::new(108, 22, 163, 33));
    draw_text(&mut bmp, 129, 43, "kbps", ACCENT_DIM);
    draw_text(&mut bmp, 168, 43, "khz", ACCENT_DIM);
    // Slider area and button tray.
    bmp.bevel(Rect::new(14, 70, 252, 14), EDGE_DARK, EDGE_LIGHT);
    bmp.fill(Rect::new(12, 86, 251, 1), EDGE_DARK);
    bmp.fill(Rect::new(12, 87, 251, 1), EDGE_LIGHT);
    // Logo.
    let logo = Rect::new(253, 91, 13, 15);
    bmp.fill(logo, LCD);
    bmp.bevel(logo, EDGE_DARK, EDGE_LIGHT);
    draw_char(&mut bmp, 257, 96, 'a', ACCENT);
    bmp
}

fn titlebar() -> Bitmap {
    let mut bmp = Bitmap::new(344, 87, BODY_BOTTOM);

    // Title bars, active and inactive.
    for (y, stripe, label) in [(0, ACCENT_DIM, ACCENT), (15, EDGE_LIGHT, MUTED)] {
        let r = Rect::new(27, y, 275, 14);
        bmp.vgradient(r, BODY_TOP, BODY_BOTTOM);
        bmp.bevel(r, EDGE_LIGHT, EDGE_DARK);
        let title = "AMPLI";
        let tw = text_width(title);
        let tx = 27 + (275 - tw) / 2;
        // Stripes between the options button (left) and the window buttons (right).
        let (left_start, right_end) = (27 + 20, 27 + 238);
        for sy in [y + 4, y + 6, y + 8] {
            bmp.fill(Rect::new(left_start, sy, tx - 5 - left_start, 1), stripe);
            bmp.fill(
                Rect::new(tx + tw + 5, sy, right_end - (tx + tw + 5), 1),
                stripe,
            );
        }
        draw_text(&mut bmp, tx, y + 4, title, label);
    }

    // Windowshade bars, active and inactive, with small transport icons drawn in.
    for (y, color) in [(29, ACCENT), (42, MUTED)] {
        let r = Rect::new(27, y, 275, 14);
        bmp.vgradient(r, BODY_TOP, BODY_BOTTOM);
        bmp.bevel(r, EDGE_LIGHT, EDGE_DARK);
        // Behind the time text drawn at window x 127..152.
        lcd(&mut bmp, Rect::new(27 + 125, y + 2, 29, 10));
        let icon_y = y + 4;
        let x = 27;
        bmp.fill(Rect::new(x + 170, icon_y, 1, 5), color);
        triangle(&mut bmp, x + 175, icon_y, 5, false, color);
        triangle(&mut bmp, x + 179, icon_y, 5, true, color);
        bmp.fill(Rect::new(x + 188, icon_y, 2, 5), color);
        bmp.fill(Rect::new(x + 191, icon_y, 2, 5), color);
        bmp.fill(Rect::new(x + 197, icon_y, 5, 5), color);
        triangle(&mut bmp, x + 206, icon_y, 5, true, color);
        bmp.fill(Rect::new(x + 210, icon_y, 1, 5), color);
        // Eject: an upward triangle over a bar.
        for row in 0..3 {
            bmp.fill(
                Rect::new(x + 219 - row, icon_y + row, row * 2 + 1, 1),
                color,
            );
        }
        bmp.fill(Rect::new(x + 217, icon_y + 4, 5, 1), color);
    }

    // Small title-bar buttons (9x9): normal at row 0, pressed at row 9.
    for pressed in [false, true] {
        let y = if pressed { 9 } else { 0 };
        let off = i32::from(pressed);
        for x in [0, 9, 18] {
            button_face(&mut bmp, Rect::new(x, y, 9, 9), pressed);
        }
        bmp.fill(Rect::new(3 + off, y + 3 + off, 3, 3), ICON); // options
        bmp.fill(Rect::new(9 + 2 + off, y + 6 + off, 5, 1), ICON); // minimize
        for i in 0..5 {
            // close: an X
            bmp.set(18 + 2 + i + off, y + 2 + i + off, ICON);
            bmp.set(18 + 6 - i + off, y + 2 + i + off, ICON);
        }
    }
    // Shade toggle: normal mode (row 18) and windowshade mode (row 27).
    for (y, bar_y) in [(18, 2), (27, 6)] {
        for (x, pressed) in [(0, false), (9, true)] {
            button_face(&mut bmp, Rect::new(x, y, 9, 9), pressed);
            let off = i32::from(pressed);
            bmp.fill(Rect::new(x + 2 + off, y + bar_y + off, 5, 1), ICON);
        }
    }
    // Clutter bar: normal, disabled, and a lit "D".
    for (x, color) in [(304, MUTED), (312, EDGE_LIGHT)] {
        let r = Rect::new(x, 0, 8, 43);
        bmp.fill(r, BODY_BOTTOM);
        bmp.bevel(r, EDGE_DARK, EDGE_LIGHT);
        for (c, cy) in [('O', 3), ('A', 11), ('I', 18), ('D', 26), ('V', 33)] {
            draw_char(&mut bmp, x + 2, cy, c, color);
        }
    }
    bmp.fill(Rect::new(328, 69, 8, 8), BODY_BOTTOM);
    draw_char(&mut bmp, 330, 70, 'D', ACCENT);
    // Windowshade position bar and its thumbs.
    lcd(&mut bmp, Rect::new(0, 36, 17, 7));
    for x in [17, 20, 23] {
        bmp.fill(Rect::new(x, 37, 3, 5), ACCENT);
    }
    bmp
}

fn cbuttons() -> Bitmap {
    let mut bmp = Bitmap::new(136, 36, BODY_BOTTOM);
    for pressed in [false, true] {
        let off = i32::from(pressed);
        let y = if pressed { 18 } else { 0 };
        for (x, w) in [(0, 23), (23, 23), (46, 23), (69, 23), (92, 22)] {
            button_face(&mut bmp, Rect::new(x, y, w, 18), pressed);
        }
        let icon_y = y + 5 + off;
        let color = if pressed { ACCENT } else { ICON };
        // Previous: bar + two left-pointing triangles.
        bmp.fill(Rect::new(6 + off, icon_y, 2, 8), color);
        triangle(&mut bmp, 12 + off, icon_y, 8, false, color);
        triangle(&mut bmp, 17 + off, icon_y, 8, false, color);
        // Play.
        triangle(&mut bmp, 32 + off, icon_y - 1, 10, true, color);
        // Pause.
        bmp.fill(Rect::new(53 + off, icon_y, 3, 8), color);
        bmp.fill(Rect::new(59 + off, icon_y, 3, 8), color);
        // Stop.
        bmp.fill(Rect::new(76 + off, icon_y, 8, 8), color);
        // Next: two right-pointing triangles + bar.
        triangle(&mut bmp, 97 + off, icon_y, 8, true, color);
        triangle(&mut bmp, 102 + off, icon_y, 8, true, color);
        bmp.fill(Rect::new(107 + off, icon_y, 2, 8), color);
        // Eject (22x16).
        let ey = if pressed { 16 } else { 0 };
        button_face(&mut bmp, Rect::new(114, ey, 22, 16), pressed);
        for row in 0..4 {
            bmp.fill(
                Rect::new(125 - row + off - 1, ey + 4 + row + off, row * 2 + 2, 1),
                color,
            );
        }
        bmp.fill(Rect::new(120 + off, ey + 10 + off, 10, 2), color);
    }
    bmp
}

/// Seven-segment digit `n` with its cell's top-left at (`x`, 0). Unlit segments are ghosted.
fn seven_segment(bmp: &mut Bitmap, x: i32, n: u8) {
    // Segments: a (top), b (top right), c (bottom right), d (bottom), e (bottom left),
    // f (top left), g (middle).
    const ON: [[bool; 7]; 10] = [
        [true, true, true, true, true, true, false],
        [false, true, true, false, false, false, false],
        [true, true, false, true, true, false, true],
        [true, true, true, true, false, false, true],
        [false, true, true, false, false, true, true],
        [true, false, true, true, false, true, true],
        [true, false, true, true, true, true, true],
        [true, true, true, false, false, false, false],
        [true, true, true, true, true, true, true],
        [true, true, true, true, false, true, true],
    ];
    let x0 = x + 1;
    let segments = [
        Rect::new(x0 + 1, 0, 5, 1),
        Rect::new(x0 + 6, 1, 1, 5),
        Rect::new(x0 + 6, 7, 1, 5),
        Rect::new(x0 + 1, 12, 5, 1),
        Rect::new(x0, 7, 1, 5),
        Rect::new(x0, 1, 1, 5),
        Rect::new(x0 + 1, 6, 5, 1),
    ];
    for (segment, on) in segments.iter().zip(ON[usize::from(n)]) {
        bmp.fill(*segment, if on { ACCENT } else { GHOST });
    }
}

fn numbers() -> Bitmap {
    let mut bmp = Bitmap::new(99, 13, LCD);
    for n in 0..10 {
        seven_segment(&mut bmp, i32::from(n) * 9, n);
    }
    bmp
}

fn numbers_ex() -> Bitmap {
    let mut bmp = Bitmap::new(108, 13, LCD);
    for n in 0..10 {
        seven_segment(&mut bmp, i32::from(n) * 9, n);
    }
    bmp.fill(Rect::new(92, 6, 5, 1), GHOST);
    bmp.fill(Rect::new(101, 6, 5, 1), ACCENT);
    bmp
}

fn playpaus() -> Bitmap {
    let mut bmp = Bitmap::new(42, 9, LCD);
    triangle(&mut bmp, 2, 0, 9, true, ACCENT);
    bmp.fill(Rect::new(11, 1, 2, 7), WARM);
    bmp.fill(Rect::new(15, 1, 2, 7), WARM);
    bmp.fill(Rect::new(20, 1, 6, 7), MUTED);
    bmp.fill(Rect::new(40, 1, 1, 7), ACCENT);
    bmp
}

fn monoster() -> Bitmap {
    let mut bmp = Bitmap::new(56, 24, LCD);
    for (y, color) in [(0, ACCENT), (12, GHOST)] {
        draw_text(&mut bmp, 0, y + 3, "STEREO", color);
        draw_text(&mut bmp, 33, y + 3, "MONO", color);
    }
    bmp
}

fn posbar() -> Bitmap {
    let mut bmp = Bitmap::new(307, 10, BODY_BOTTOM);
    let groove = Rect::new(0, 0, 248, 10);
    bmp.fill(groove, BODY_BOTTOM);
    lcd(&mut bmp, Rect::new(0, 3, 248, 4));
    for (x, pressed) in [(248, false), (278, true)] {
        let r = Rect::new(x, 0, 29, 10);
        button_face(&mut bmp, r, pressed);
        let grip = if pressed { ACCENT } else { ACCENT_DIM };
        for gx in [x + 11, x + 14, x + 17] {
            bmp.fill(Rect::new(gx, 3, 1, 4), grip);
        }
    }
    bmp
}

/// Slider thumbs at the bottom of VOLUME/BALANCE: pressed at x 0, normal at x 15.
fn slider_thumbs(bmp: &mut Bitmap) {
    for (x, pressed) in [(15, false), (0, true)] {
        let r = Rect::new(x, 422, 14, 11);
        button_face(bmp, r, pressed);
        bmp.fill(
            Rect::new(x + 6, 425, 2, 5),
            if pressed { ACCENT } else { ACCENT_DIM },
        );
    }
}

fn volume() -> Bitmap {
    let mut bmp = Bitmap::new(68, 433, BODY_BOTTOM);
    for frame in 0..sprites::SLIDER_FRAMES {
        let y = frame * sprites::SLIDER_FRAME_STRIDE;
        let t = frame as f32 / (sprites::SLIDER_FRAMES - 1) as f32;
        lcd(&mut bmp, Rect::new(0, y + 4, 68, 5));
        let filled = (t * 64.0).round() as i32;
        bmp.fill(Rect::new(2, y + 5, filled, 3), mix(ACCENT_DIM, ACCENT, t));
    }
    slider_thumbs(&mut bmp);
    bmp
}

fn balance() -> Bitmap {
    let mut bmp = Bitmap::new(47, 433, BODY_BOTTOM);
    for frame in 0..sprites::SLIDER_FRAMES {
        let y = frame * sprites::SLIDER_FRAME_STRIDE;
        let t = frame as f32 / (sprites::SLIDER_FRAMES - 1) as f32;
        lcd(&mut bmp, Rect::new(9, y + 4, 38, 5));
        let half = (t * 17.0).round() as i32;
        bmp.fill(
            Rect::new(9 + 19 - half, y + 5, half * 2, 3),
            mix(ACCENT_DIM, WARM, t),
        );
        bmp.fill(Rect::new(9 + 18, y + 5, 2, 3), ACCENT);
    }
    slider_thumbs(&mut bmp);
    bmp
}

fn shufrep() -> Bitmap {
    let mut bmp = Bitmap::new(92, 85, BODY_BOTTOM);
    // Rows: off, off pressed, on, on pressed.
    for (row, (on, pressed)) in [(false, false), (false, true), (true, false), (true, true)]
        .into_iter()
        .enumerate()
    {
        let y = row as i32 * 15;
        let off = i32::from(pressed);
        let color = if on { ACCENT } else { MUTED };
        // Repeat: a loop arrow.
        button_face(&mut bmp, Rect::new(0, y, 28, 15), pressed);
        let r = Rect::new(8 + off, y + 4 + off, 12, 7);
        bmp.frame(r, color);
        bmp.set(r.x + r.w - 1, r.y + r.h - 1, BUTTON_BOTTOM);
        triangle(&mut bmp, r.x + 9, r.y + r.h - 3, 5, true, color);
        // Shuffle: label.
        button_face(&mut bmp, Rect::new(28, y, 47, 15), pressed);
        draw_text(&mut bmp, 34 + off, y + 5 + off, "SHUFFLE", color);
    }
    // EQ and PL toggles (23x12): off at y 61, on at y 73; pressed copies 46 pixels right.
    for (y, on) in [(61, false), (73, true)] {
        for (x, label) in [(0, "EQ"), (23, "PL")] {
            for (dx, pressed) in [(0, false), (46, true)] {
                let off = i32::from(pressed);
                button_face(&mut bmp, Rect::new(x + dx, y, 23, 12), pressed);
                let color = if on { ACCENT } else { MUTED };
                draw_text(&mut bmp, x + dx + 7 + off, y + 3 + off, label, color);
            }
        }
    }
    bmp
}

fn text() -> Bitmap {
    let mut bmp = Bitmap::new(155, 18, LCD);
    let all = "abcdefghijklmnopqrstuvwxyz\"@0123456789….:()-'!_+\\/[]^&%,=$#ÅÖÄ?*";
    for c in all.chars() {
        let (col, row) = sprites::glyph_cell(c);
        draw_char(&mut bmp, col * 5, row * 6, c, ACCENT);
    }
    bmp
}

/// A title bar: body gradient, stripes either side of a centered label, and room for the
/// small buttons at the right (from `buttons_x`).
fn title_bar(bmp: &mut Bitmap, r: Rect, label: &str, active: bool, buttons_x: i32) {
    let (stripe, ink) = if active {
        (ACCENT_DIM, ACCENT)
    } else {
        (EDGE_LIGHT, MUTED)
    };
    bmp.vgradient(r, BODY_TOP, BODY_BOTTOM);
    bmp.bevel(r, EDGE_LIGHT, EDGE_DARK);
    let tw = text_width(label);
    let tx = r.x + (r.w - tw) / 2;
    let ty = r.y + (r.h - 5) / 2;
    let (left_start, right_end) = (r.x + 6, buttons_x - 3);
    for dy in [-1, 1, 3] {
        let sy = ty + dy + 1;
        bmp.fill(Rect::new(left_start, sy, tx - 5 - left_start, 1), stripe);
        bmp.fill(
            Rect::new(tx + tw + 5, sy, right_end - (tx + tw + 5), 1),
            stripe,
        );
    }
    draw_text(bmp, tx, ty, label, ink);
}

/// A 9x9 title-bar button: `icon` 0 = close, 1 = shade (bar at top), 2 = unshade (bar low).
fn small_button(bmp: &mut Bitmap, x: i32, y: i32, icon: u8, pressed: bool) {
    button_face(bmp, Rect::new(x, y, 9, 9), pressed);
    let off = i32::from(pressed);
    match icon {
        0 => {
            for i in 0..5 {
                bmp.set(x + 2 + i + off, y + 2 + i + off, ICON);
                bmp.set(x + 6 - i + off, y + 2 + i + off, ICON);
            }
        }
        1 => bmp.fill(Rect::new(x + 2 + off, y + 2 + off, 5, 1), ICON),
        _ => bmp.fill(Rect::new(x + 2 + off, y + 6 + off, 5, 1), ICON),
    }
}

/// A labelled push button with an optional indicator light.
fn labelled_button(bmp: &mut Bitmap, r: Rect, label: &str, pressed: bool, light: Option<bool>) {
    button_face(bmp, r, pressed);
    let off = i32::from(pressed);
    let mut tx = r.x + (r.w - text_width(label)) / 2 + off;
    if let Some(on) = light {
        bmp.fill(
            Rect::new(r.x + 4 + off, r.y + (r.h - 3) / 2 + off, 3, 3),
            if on { ACCENT } else { GHOST },
        );
        tx += 3;
    }
    draw_text(bmp, tx, r.y + (r.h - 5) / 2 + off, label, ICON);
}

pub(crate) const EQ_BAND_LABELS: [&str; 10] = [
    "60", "170", "310", "600", "1K", "3K", "6K", "12K", "14K", "16K",
];

fn eqmain() -> Bitmap {
    let mut bmp = Bitmap::new(275, 315, BODY_BOTTOM);
    let body = Rect::new(0, 0, 275, 116);
    bmp.vgradient(body, BODY_TOP, BODY_BOTTOM);
    bmp.bevel(body, EDGE_LIGHT, EDGE_DARK);
    lcd(&mut bmp, Rect::new(85, 16, 115, 21)); // graph frame
    // Labels under the sliders, and the dB scale.
    let center = |bmp: &mut Bitmap, cx: i32, y: i32, s: &str| {
        draw_text(bmp, cx - text_width(s) / 2, y, s, MUTED);
    };
    center(&mut bmp, 21 + 7, 104, "PRE");
    for (i, label) in EQ_BAND_LABELS.iter().enumerate() {
        center(&mut bmp, 78 + 18 * i as i32 + 7, 104, label);
    }
    draw_text(&mut bmp, 49, 38, "+12", MUTED);
    draw_text(&mut bmp, 49, 67, " 0", MUTED);
    draw_text(&mut bmp, 49, 96, "-12", MUTED);
    bmp.fill(Rect::new(70, 38, 1, 63), EDGE_DARK);
    bmp.fill(Rect::new(71, 38, 1, 63), EDGE_LIGHT);

    // Title bars with the window buttons drawn in.
    for (y, active) in [(134, true), (149, false)] {
        title_bar(&mut bmp, Rect::new(0, y, 275, 14), "EQUALIZER", active, 254);
        small_button(&mut bmp, 254, y + 3, 1, false);
        small_button(&mut bmp, 264, y + 3, 0, false);
    }
    small_button(&mut bmp, 0, 116, 0, false);
    small_button(&mut bmp, 0, 125, 0, true);

    // On / auto toggles: off, on, off pressed, on pressed.
    for (i, (on, pressed)) in [(false, false), (true, false), (false, true), (true, true)]
        .into_iter()
        .enumerate()
    {
        let x = 10 + i as i32 * 59;
        labelled_button(&mut bmp, Rect::new(x, 119, 26, 12), "ON", pressed, Some(on));
        labelled_button(
            &mut bmp,
            Rect::new(x + 26, 119, 32, 12),
            "AUTO",
            pressed,
            Some(on),
        );
    }

    // Slider backgrounds: a groove filled from the bottom up to the value.
    for frame in 0..sprites::EQ_SLIDER_FRAMES {
        let s = sprites::eq_slider_frame(frame).rect;
        let t = frame as f32 / (sprites::EQ_SLIDER_FRAMES - 1) as f32;
        bmp.vgradient(s, BODY_TOP, BODY_BOTTOM);
        let groove = Rect::new(s.x + 5, s.y, 4, s.h);
        lcd(&mut bmp, groove);
        let level = (t * (s.h - 2) as f32).round() as i32;
        bmp.fill(
            Rect::new(groove.x + 1, groove.y + groove.h - 1 - level, 2, level),
            mix(ACCENT_DIM, WARM, t),
        );
        // Zero mark.
        bmp.fill(Rect::new(s.x, s.y + s.h / 2, 2, 1), MUTED);
        bmp.fill(Rect::new(s.x + 12, s.y + s.h / 2, 2, 1), MUTED);
    }
    for (y, pressed) in [(164, false), (176, true)] {
        let r = Rect::new(0, y, 11, 11);
        button_face(&mut bmp, r, pressed);
        bmp.fill(
            Rect::new(2, y + 5, 7, 1),
            if pressed { ACCENT } else { ACCENT_DIM },
        );
    }
    for (y, pressed) in [(164, false), (176, true)] {
        labelled_button(
            &mut bmp,
            Rect::new(224, y, 44, 12),
            "PRESETS",
            pressed,
            None,
        );
    }

    // Graph background, its line colors (top = +12 dB) and the preamp line.
    bmp.fill(Rect::new(0, 294, 113, 19), LCD);
    for x in (0..113).step_by(4) {
        bmp.set(x, 294 + 9, GHOST);
    }
    for row in 0..19 {
        let t = row as f32 / 18.0;
        let color = if t < 0.5 {
            mix(WARM, ACCENT, t * 2.0)
        } else {
            mix(ACCENT, ACCENT_DIM, (t - 0.5) * 2.0)
        };
        bmp.set(115, 294 + row, color);
    }
    bmp.fill(Rect::new(0, 314, 113, 1), MUTED);
    bmp
}

fn eq_ex() -> Bitmap {
    let mut bmp = Bitmap::new(275, 56, BODY_BOTTOM);
    for (y, active) in [(0, true), (15, false)] {
        let r = Rect::new(0, y, 275, 14);
        bmp.vgradient(r, BODY_TOP, BODY_BOTTOM);
        bmp.bevel(r, EDGE_LIGHT, EDGE_DARK);
        draw_text(
            &mut bmp,
            8,
            y + 5,
            "EQ",
            if active { ACCENT } else { MUTED },
        );
        lcd(&mut bmp, Rect::new(60, y + 3, 99, 8));
        lcd(&mut bmp, Rect::new(163, y + 3, 45, 8));
        small_button(&mut bmp, 254, y + 3, 2, false);
        small_button(&mut bmp, 264, y + 3, 0, false);
    }
    for x in [1, 4, 7, 11, 14, 17] {
        bmp.fill(Rect::new(x, 30, 3, 7), ACCENT);
    }
    small_button(&mut bmp, 1, 38, 1, true);
    small_button(&mut bmp, 1, 47, 2, true);
    small_button(&mut bmp, 11, 38, 0, false);
    small_button(&mut bmp, 11, 47, 0, true);
    bmp
}

/// The playlist editor's tiles. Pieces are designed to join seamlessly in any number.
fn pledit() -> Bitmap {
    let mut bmp = Bitmap::new(280, 186, BODY_BOTTOM);
    let top_base = |bmp: &mut Bitmap, r: Rect, active: bool, stripes: bool| {
        bmp.vgradient(r, BODY_TOP, BODY_BOTTOM);
        bmp.fill(Rect::new(r.x, r.y, r.w, 1), EDGE_LIGHT);
        if stripes {
            let color = if active { ACCENT_DIM } else { EDGE_LIGHT };
            for sy in [7, 9, 11] {
                bmp.fill(Rect::new(r.x, r.y + sy, r.w, 1), color);
            }
        }
    };
    for (y, active) in [(0, true), (21, false)] {
        // Left corner.
        let left = Rect::new(0, y, 25, 20);
        top_base(&mut bmp, left, active, true);
        bmp.fill(Rect::new(0, y, 1, 20), EDGE_LIGHT);
        bmp.fill(Rect::new(0, y + 7, 6, 5), BODY_TOP);
        // Title.
        let title = Rect::new(26, y, 100, 20);
        top_base(&mut bmp, title, active, true);
        let label = "PLAYLIST";
        let tx = 26 + (100 - text_width(label)) / 2;
        bmp.fill(Rect::new(tx - 4, y + 5, text_width(label) + 8, 9), BODY_TOP);
        draw_text(
            &mut bmp,
            tx,
            y + 7,
            label,
            if active { ACCENT } else { MUTED },
        );
        // Tile.
        top_base(&mut bmp, Rect::new(127, y, 25, 20), active, true);
        // Right corner with the shade and close buttons.
        let right = Rect::new(153, y, 25, 20);
        top_base(&mut bmp, right, active, false);
        bmp.fill(Rect::new(177, y, 1, 20), EDGE_DARK);
        small_button(&mut bmp, 153 + 4, y + 3, 1, false);
        small_button(&mut bmp, 153 + 14, y + 3, 0, false);
    }
    // Side tiles: the list sits between them.
    let side = |bmp: &mut Bitmap, r: Rect| {
        bmp.fill(r, BODY_BOTTOM);
    };
    side(&mut bmp, Rect::new(0, 42, 12, 29));
    bmp.fill(Rect::new(0, 42, 1, 29), EDGE_LIGHT);
    bmp.fill(Rect::new(11, 42, 1, 29), EDGE_DARK);
    side(&mut bmp, Rect::new(31, 42, 20, 29));
    bmp.fill(Rect::new(31, 42, 1, 29), EDGE_LIGHT);
    bmp.fill(Rect::new(36, 42, 8, 29), LCD); // scroll groove
    bmp.fill(Rect::new(50, 42, 1, 29), EDGE_DARK);
    // Scroll handles and pressed title buttons.
    for (x, pressed) in [(52, false), (61, true)] {
        let r = Rect::new(x, 53, 8, 18);
        button_face(&mut bmp, r, pressed);
        let grip = if pressed { ACCENT } else { ACCENT_DIM };
        for gy in [6, 8, 10] {
            bmp.fill(Rect::new(x + 2, 53 + gy, 4, 1), grip);
        }
    }
    small_button(&mut bmp, 52, 42, 0, true);
    small_button(&mut bmp, 62, 42, 1, true);
    small_button(&mut bmp, 150, 42, 2, true);
    // Windowshade pieces.
    for r in [Rect::new(72, 42, 25, 14), Rect::new(72, 57, 25, 14)] {
        bmp.vgradient(r, BODY_TOP, BODY_BOTTOM);
        bmp.fill(Rect::new(r.x, r.y, r.w, 1), EDGE_LIGHT);
        bmp.fill(Rect::new(r.x, r.y + 13, r.w, 1), EDGE_DARK);
    }
    bmp.fill(Rect::new(72, 42, 1, 14), EDGE_LIGHT);
    for (y, active) in [(57, false), (42, true)] {
        let r = Rect::new(99, y, 50, 14);
        bmp.vgradient(r, BODY_TOP, BODY_BOTTOM);
        bmp.bevel(r, EDGE_LIGHT, EDGE_DARK);
        bmp.fill(Rect::new(99, y, 1, 14), BODY_TOP);
        small_button(&mut bmp, 99 + 29, y + 3, 2, false);
        small_button(&mut bmp, 99 + 39, y + 3, 0, false);
        bmp.fill(
            Rect::new(99 + 39, y + 1, 9, 1),
            if active { ACCENT } else { EDGE_LIGHT },
        );
    }

    // Bottom bar: tile, left corner (menu buttons), right corner (time, mini transport,
    // list button, resize grip) and the visualizer box.
    let bottom_base = |bmp: &mut Bitmap, r: Rect| {
        bmp.vgradient(r, BODY_TOP, BODY_BOTTOM);
        bmp.fill(Rect::new(r.x, r.y, r.w, 1), EDGE_DARK);
        bmp.fill(Rect::new(r.x, r.y + 1, r.w, 1), EDGE_LIGHT);
        bmp.fill(Rect::new(r.x, r.y + r.h - 1, r.w, 1), EDGE_DARK);
    };
    bottom_base(&mut bmp, Rect::new(179, 0, 25, 38));
    bottom_base(&mut bmp, Rect::new(205, 0, 75, 38));
    lcd(&mut bmp, Rect::new(205 + 2, 11, 72, 22));
    let left = Rect::new(0, 72, 125, 38);
    bottom_base(&mut bmp, left);
    bmp.fill(Rect::new(0, 72, 1, 38), EDGE_LIGHT);
    for (x, label) in [(14, "ADD"), (43, "REM"), (72, "SEL"), (101, "MISC")] {
        labelled_button(&mut bmp, Rect::new(x, 72 + 8, 22, 18), label, false, None);
    }
    let right = Rect::new(126, 72, 150, 38);
    bottom_base(&mut bmp, right);
    bmp.fill(Rect::new(275, 72, 1, 38), EDGE_DARK);
    lcd(&mut bmp, Rect::new(126 + 5, 72 + 8, 96, 10)); // running time
    lcd(&mut bmp, Rect::new(126 + 64, 72 + 21, 40, 10)); // mini time
    // Mini transport: previous, play, pause, stop, next, eject (10x10 each).
    let mx = 126 + 3;
    let my = 72 + 24;
    bmp.fill(Rect::new(mx + 2, my, 1, 5), ICON);
    triangle(&mut bmp, mx + 6, my, 5, false, ICON);
    triangle(&mut bmp, mx + 13, my, 5, true, ICON);
    bmp.fill(Rect::new(mx + 22, my, 2, 5), ICON);
    bmp.fill(Rect::new(mx + 25, my, 2, 5), ICON);
    bmp.fill(Rect::new(mx + 32, my, 5, 5), ICON);
    triangle(&mut bmp, mx + 42, my, 5, true, ICON);
    bmp.fill(Rect::new(mx + 46, my, 1, 5), ICON);
    for row in 0..3 {
        bmp.fill(Rect::new(mx + 54 - row, my + row, row * 2 + 1, 1), ICON);
    }
    bmp.fill(Rect::new(mx + 52, my + 4, 5, 1), ICON);
    labelled_button(
        &mut bmp,
        Rect::new(126 + 106, 72 + 8, 22, 18),
        "LIST",
        false,
        None,
    );
    // Scroll arrows.
    for (y, up) in [(72 + 2, true), (72 + 8, false)] {
        for row in 0..3 {
            let w = if up { row * 2 + 1 } else { 5 - row * 2 };
            bmp.fill(
                Rect::new(126 + 135 + 4 - w / 2 - 1, y + 1 + row, w, 1),
                MUTED,
            );
        }
    }
    // Resize grip.
    for i in 0..4 {
        let d = 4 + i * 3;
        for j in 0..=d {
            bmp.set(
                126 + 148 - j,
                72 + 36 - d + j,
                if i % 2 == 0 { EDGE_LIGHT } else { EDGE_DARK },
            );
        }
    }

    // Menu items (normal, then hovered 23 pixels right) and the bars beside open menus.
    let menus: [(i32, i32, &[&str]); 5] = [
        (0, 48, &["URL", "DIR", "FILE"]),
        (54, 100, &["ALL", "CROP", "SEL", "MISC"]),
        (104, 150, &["INV", "NONE", "ALL"]),
        (154, 200, &["SORT", "INFO", "OPTS"]),
        (204, 250, &["NEW", "SAVE", "LOAD"]),
    ];
    for (x, bar_x, labels) in menus {
        for (i, label) in labels.iter().enumerate() {
            let y = 111 + i as i32 * 19;
            for (dx, hover) in [(0, false), (23, true)] {
                let r = Rect::new(x + dx, y, 22, 18);
                bmp.fill(r, if hover { ACCENT_DIM } else { BODY_TOP });
                bmp.frame(r, EDGE_DARK);
                draw_text(
                    &mut bmp,
                    r.x + (22 - text_width(label)) / 2,
                    y + 7,
                    label,
                    if hover { ICON } else { MUTED },
                );
            }
        }
        let bar = sprites::pl_menu_bar(bar_x, labels.len() as i32).rect;
        bmp.fill(bar, ACCENT_DIM);
    }
    bmp
}
