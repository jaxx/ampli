//! Parsers for the text files in a skin: `viscolor.txt`, `pledit.txt` and `region.txt`.
//!
//! Skins in the wild are sloppy: wrong case, odd separators, comments everywhere. Parsers are
//! lenient and fall back to defaults instead of failing.

use std::collections::HashMap;

use crate::bitmap::rgb;

/// The 24 visualizer colors: 0 = background, 1 = dots, 2..=17 = spectrum bars from top (peak)
/// to bottom, 18..=22 = oscilloscope, 23 = analyzer peak markers.
pub type VisColors = [u32; 24];

pub fn parse_viscolor(text: &str, defaults: &VisColors) -> VisColors {
    let mut colors = *defaults;
    let lines = text
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .filter(|l| l.chars().any(|c| c.is_ascii_digit()));
    for (slot, line) in colors.iter_mut().zip(lines) {
        let parts: Vec<u8> = line
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .take(3)
            .filter_map(|s| s.parse::<u32>().ok().map(|v| v.min(255) as u8))
            .collect();
        if let [r, g, b] = parts[..] {
            *slot = rgb(r, g, b);
        }
    }
    colors
}

/// Playlist editor colors and font from `pledit.txt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistStyle {
    pub normal: u32,
    pub current: u32,
    pub normal_bg: u32,
    pub selected_bg: u32,
    pub font: String,
}

impl Default for PlaylistStyle {
    fn default() -> Self {
        PlaylistStyle {
            normal: rgb(0x9C, 0xD8, 0xD2),
            current: rgb(0xFF, 0xFF, 0xFF),
            normal_bg: rgb(0x10, 0x13, 0x18),
            selected_bg: rgb(0x2A, 0x4E, 0x5C),
            font: "Arial".into(),
        }
    }
}

/// Parses `#RRGGBB` (the `#` is optional; many skins omit it).
fn parse_hex_color(value: &str) -> Option<u32> {
    let hex = value.trim().trim_start_matches('#');
    let hex = hex.get(..6)?;
    u32::from_str_radix(hex, 16).ok()
}

/// A minimal INI reader: lowercase section -> lowercase key -> raw value.
fn parse_ini(text: &str) -> HashMap<String, HashMap<String, String>> {
    let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut current = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with("//") {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
            current = name.trim().to_ascii_lowercase();
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            sections
                .entry(current.clone())
                .or_default()
                .insert(key.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    sections
}

pub fn parse_pledit(text: &str) -> PlaylistStyle {
    let mut style = PlaylistStyle::default();
    let ini = parse_ini(text);
    let Some(section) = ini.get("text") else {
        return style;
    };
    let color = |key: &str, slot: &mut u32| {
        if let Some(c) = section.get(key).and_then(|v| parse_hex_color(v)) {
            *slot = c;
        }
    };
    color("normal", &mut style.normal);
    color("current", &mut style.current);
    color("normalbg", &mut style.normal_bg);
    color("selectedbg", &mut style.selected_bg);
    if let Some(font) = section.get("font").filter(|f| !f.is_empty()) {
        style.font = font.clone();
    }
    style
}

pub type Polygon = Vec<(i32, i32)>;

/// Window shapes from `region.txt`. An empty list means "rectangular".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Regions {
    pub main: Vec<Polygon>,
    pub main_shade: Vec<Polygon>,
    pub equalizer: Vec<Polygon>,
    pub equalizer_shade: Vec<Polygon>,
}

pub fn parse_region(text: &str) -> Regions {
    let ini = parse_ini(text);
    let numbers = |s: &str| -> Vec<i32> {
        s.split(|c: char| !(c.is_ascii_digit() || c == '-'))
            .filter_map(|n| n.parse().ok())
            .collect()
    };
    let polygons = |name: &str| -> Vec<Polygon> {
        let Some(section) = ini.get(name) else {
            return Vec::new();
        };
        let counts = section
            .get("numpoints")
            .map(|v| numbers(v))
            .unwrap_or_default();
        let coords = section
            .get("pointlist")
            .map(|v| numbers(v))
            .unwrap_or_default();
        let mut points = coords.as_chunks::<2>().0.iter().map(|&[x, y]| (x, y));
        counts
            .iter()
            .map(|&n| points.by_ref().take(n.max(0) as usize).collect::<Polygon>())
            .filter(|p| p.len() >= 3)
            .collect()
    };
    Regions {
        main: polygons("normal"),
        main_shade: polygons("windowshade"),
        equalizer: polygons("equalizer"),
        equalizer_shade: polygons("equalizerws"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viscolor_tolerates_comments_and_spacing() {
        let defaults = [0; 24];
        let text = "0,0,0, // background\n 24, 33, 41,\n255 ,  0,0 // red\n";
        let colors = parse_viscolor(text, &defaults);
        assert_eq!(colors[0], rgb(0, 0, 0));
        assert_eq!(colors[1], rgb(24, 33, 41));
        assert_eq!(colors[2], rgb(255, 0, 0));
        assert_eq!(colors[3], 0, "missing lines keep defaults");
    }

    #[test]
    fn pledit_parses_with_and_without_hash() {
        let text = "[Text]\r\nNormal=#00FF00\r\ncurrent=FFFFFF\r\nNormalBG=#000000\r\nSelectedBG=#0000C6\r\nFont=Arial\r\n";
        let style = parse_pledit(text);
        assert_eq!(style.normal, rgb(0, 255, 0));
        assert_eq!(style.current, rgb(255, 255, 255));
        assert_eq!(style.selected_bg, rgb(0, 0, 0xC6));
        assert_eq!(style.font, "Arial");
    }

    #[test]
    fn pledit_garbage_keeps_defaults() {
        assert_eq!(parse_pledit("nonsense"), PlaylistStyle::default());
    }

    #[test]
    fn region_splits_point_list_by_counts() {
        let text =
            "[Normal]\nNumPoints=4, 3\nPointList=0,0, 275,0, 275,116, 0,116  10,10 20,10 15,20\n";
        let regions = parse_region(text);
        assert_eq!(regions.main.len(), 2);
        assert_eq!(regions.main[0][2], (275, 116));
        assert_eq!(regions.main[1], vec![(10, 10), (20, 10), (15, 20)]);
        assert!(regions.equalizer.is_empty());
    }
}
