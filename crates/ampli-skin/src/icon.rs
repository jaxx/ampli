//! ampli's application icon, drawn in code in the built-in skin's colors: a dark beveled tile
//! with a small spectrum display (teal bars, warm peak marks).
//!
//! The shapes are described in a unit square and supersampled, so any size renders cleanly.
//! The icon files used for packaging (`assets/icons/`) are written from this by
//! `cargo run -p ampli-skin --example write_icons`.

use crate::default_skin::{
    ACCENT, ACCENT_DIM, BODY_BOTTOM, BODY_TOP, EDGE_DARK, EDGE_LIGHT, LCD, WARM,
};
use crate::mix;

/// Subsamples per pixel along each axis.
const SUPERSAMPLE: u32 = 6;

/// The tile's rounded square, and the width of its beveled rim.
const TILE: Shape = Shape::new(0.03, 0.03, 0.97, 0.97, 0.22);
const RIM: f32 = 0.035;
/// The dark display inside the tile.
const DISPLAY: Shape = Shape::new(0.17, 0.19, 0.83, 0.81, 0.07);
/// The analyzer bars, centered across the display: width, gap, baseline, tallest height.
const BAR_WIDTH: f32 = 0.0925;
const BAR_GAP: f32 = 0.05;
const BARS_BOTTOM: f32 = 0.74;
const BARS_MAX: f32 = 0.47;
const BAR_LEVELS: [f32; 4] = [0.5, 0.85, 0.65, 0.35];
/// Peak marks: gap above the bar, and their thickness.
const PEAK_GAP: f32 = 0.03;
const PEAK_HEIGHT: f32 = 0.06;

/// Renders the icon at `size`×`size` as straight (not premultiplied) RGBA, row by row.
pub fn app_icon(size: u32) -> Vec<u8> {
    let bars = bars(size);
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let samples = (SUPERSAMPLE * SUPERSAMPLE) as f32;
    for py in 0..size {
        for px in 0..size {
            let (mut r, mut g, mut b, mut covered) = (0.0, 0.0, 0.0, 0.0);
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let u = (px as f32 + (sx as f32 + 0.5) / SUPERSAMPLE as f32) / size as f32;
                    let v = (py as f32 + (sy as f32 + 0.5) / SUPERSAMPLE as f32) / size as f32;
                    if let Some(c) = color_at(u, v, &bars) {
                        r += ((c >> 16) & 0xFF) as f32;
                        g += ((c >> 8) & 0xFF) as f32;
                        b += (c & 0xFF) as f32;
                        covered += 1.0;
                    }
                }
            }
            if covered == 0.0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let avg = |sum: f32| (sum / covered).round() as u8;
                let alpha = (covered / samples * 255.0).round() as u8;
                out.extend_from_slice(&[avg(r), avg(g), avg(b), alpha]);
            }
        }
    }
    out
}

/// One analyzer bar and its peak mark, in the unit square.
struct Bar {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    peak_top: f32,
    peak_bottom: f32,
}

/// Lays the bars out on whole pixels of a `size` icon, at least one pixel wide, apart and tall,
/// so they stay crisp and separate down to 16 px.
fn bars(size: u32) -> Vec<Bar> {
    let px = |x: f32| (x * size as f32).round().max(1.0);
    let width = px(BAR_WIDTH);
    let step = width + px(BAR_GAP);
    let total = step * (BAR_LEVELS.len() - 1) as f32 + width;
    let first = ((size as f32 - total) / 2.0).floor();
    let bottom = (BARS_BOTTOM * size as f32).round();
    let unit = |p: f32| p / size as f32;
    BAR_LEVELS
        .iter()
        .enumerate()
        .map(|(i, level)| {
            let left = first + i as f32 * step;
            let top = bottom - px(BARS_MAX * level);
            let peak_bottom = top - px(PEAK_GAP);
            Bar {
                left: unit(left),
                right: unit(left + width),
                top: unit(top),
                bottom: unit(bottom),
                peak_top: unit(peak_bottom - px(PEAK_HEIGHT)),
                peak_bottom: unit(peak_bottom),
            }
        })
        .collect()
}

/// The color at a point of the unit square, or `None` outside the tile.
fn color_at(u: f32, v: f32, bars: &[Bar]) -> Option<u32> {
    let tile = TILE.distance(u, v);
    if tile > 0.0 {
        return None;
    }
    for bar in bars {
        if (bar.left..bar.right).contains(&u) {
            if (bar.top..bar.bottom).contains(&v) {
                // Brighter towards the top of the display.
                let t = (bar.bottom - v) / BARS_MAX;
                return Some(mix(ACCENT_DIM, ACCENT, 0.35 + 0.65 * t));
            }
            if (bar.peak_top..bar.peak_bottom).contains(&v) {
                return Some(WARM);
            }
        }
    }
    if DISPLAY.distance(u, v) <= 0.0 {
        return Some(LCD);
    }
    if tile > -RIM {
        // Lit from above: the rim fades from light to dark.
        return Some(mix(EDGE_LIGHT, EDGE_DARK, v));
    }
    Some(mix(BODY_TOP, BODY_BOTTOM, v))
}

/// A rounded rectangle in the unit square.
struct Shape {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
}

impl Shape {
    const fn new(left: f32, top: f32, right: f32, bottom: f32, radius: f32) -> Self {
        Shape {
            left,
            top,
            right,
            bottom,
            radius,
        }
    }

    /// Signed distance from the edge: negative inside, positive outside.
    fn distance(&self, u: f32, v: f32) -> f32 {
        let (cx, cy) = (
            (self.left + self.right) / 2.0,
            (self.top + self.bottom) / 2.0,
        );
        let (hw, hh) = (
            (self.right - self.left) / 2.0 - self.radius,
            (self.bottom - self.top) / 2.0 - self.radius,
        );
        let dx = (u - cx).abs() - hw;
        let dy = (v - cy).abs() - hh;
        let outside = dx.max(0.0).hypot(dy.max(0.0));
        outside + dx.max(dy).min(0.0) - self.radius
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_are_transparent_and_the_middle_is_opaque() {
        let size = 32;
        let icon = app_icon(size);
        assert_eq!(icon.len(), (size * size * 4) as usize);
        let alpha = |x: u32, y: u32| icon[((y * size + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(size - 1, size - 1), 0);
        assert_eq!(alpha(size / 2, size / 2), 255);
    }

    #[test]
    fn the_bars_and_peaks_are_visible_at_small_sizes() {
        let size = 16;
        let icon = app_icon(size);
        // Some opaque pixel is within a loose distance of the color (small sizes blend edges).
        let has = |target: u32| {
            icon.chunks(4).any(|p| {
                let target = [(target >> 16) as u8, (target >> 8) as u8, target as u8];
                p[3] == 255 && (0..3).all(|i| p[i].abs_diff(target[i]) < 60)
            })
        };
        assert!(has(ACCENT));
        assert!(has(WARM));
    }
}

#[cfg(test)]
mod committed_files {
    /// The packaged icons are generated files; regenerate them when the drawing changes.
    #[test]
    fn assets_icon_png_matches_the_drawing() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icons/icon.png");
        let committed = image::open(path).expect("assets/icons/icon.png").to_rgba8();
        assert!(
            committed.as_raw() == &super::app_icon(512),
            "assets/icons is out of date: run `cargo run -p ampli-skin --example write_icons`"
        );
    }
}
