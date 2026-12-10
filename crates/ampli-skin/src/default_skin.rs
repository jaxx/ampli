//! ampli's built-in skin, drawn in code. Original artwork in the classic sprite layout, so any
//! classic skin can replace any part of it.

use crate::bitmap::{Bitmap, Rect, mix, rgb};
use crate::config::VisColors;
use crate::font::{draw_char, draw_text, text_width};
use crate::sprites::{self, Sheet};

// Palette
const BODY_TOP: u32 = rgb(0x2C, 0x31, 0x3C);
const BODY_BOTTOM: u32 = rgb(0x1A, 0x1D, 0x24);
const EDGE_LIGHT: u32 = rgb(0x4E, 0x57, 0x68);
const EDGE_DARK: u32 = rgb(0x0B, 0x0D, 0x11);
const LCD: u32 = rgb(0x06, 0x0A, 0x0D);
const ACCENT: u32 = rgb(0x3F, 0xD0, 0xC9);
const ACCENT_DIM: u32 = rgb(0x1E, 0x5E, 0x5B);
const GHOST: u32 = rgb(0x0E, 0x1E, 0x1F);
const WARM: u32 = rgb(0xF2, 0xA2, 0x3C);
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
