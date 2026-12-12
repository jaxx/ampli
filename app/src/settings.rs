//! Settings that persist between runs: window layout, volume, equalizer, and the playlist.
//!
//! Stored in the user's config folder (`%APPDATA%\ampli`, `~/Library/Application Support/
//! ampli` or `$XDG_CONFIG_HOME/ampli`), or in `$AMPLI_CONFIG_DIR` when set. `ampli.ini`
//! holds the settings, `playlist.m3u8` the playlist, `presets.eqf` imported EQ presets,
//! `radio-favorites.m3u8` favorite stations, `lyrics-offsets.txt` lyrics offsets, the `cache`
//! folder answers from online services, the `lyrics` folder lyrics found online, the `models`
//! folder the speech model for auto-sync, and the `skins` folder the skins offered in the skins
//! menu.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ampli_core::{EqSettings, RepeatMode};
use ampli_ui::{GainMode, Layout, Preferences};
use ampli_vis::{Falloff, VisMode};

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub layout: Layout,
    pub volume: f32,
    pub balance: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub eq: EqSettings,
    pub eq_auto: bool,
    /// Index of the current playlist entry.
    pub current: Option<usize>,
    pub prefs: Preferences,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            layout: Layout {
                equalizer_open: true,
                playlist_open: true,
                ..Layout::default()
            },
            volume: 0.8,
            balance: 0.0,
            shuffle: false,
            repeat: RepeatMode::Off,
            eq: EqSettings::default(),
            eq_auto: false,
            current: None,
            prefs: Preferences::default(),
        }
    }
}

pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("AMPLI_CONFIG_DIR") {
        return Some(dir.into());
    }
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        env("APPDATA")?
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| Some(env("HOME")?.join(".config")))?
    };
    Some(base.join("ampli"))
}

fn pair(value: &str) -> Option<(i32, i32)> {
    let (a, b) = value.split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn boolean(value: &str) -> Option<bool> {
    match value {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

impl Settings {
    /// Parses `ampli.ini`. Unknown or malformed values keep their defaults.
    pub fn parse(text: &str) -> Self {
        let mut s = Settings::default();
        let mut values: HashMap<String, String> = HashMap::new();
        let mut section = String::new();
        for line in text.lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_ascii_lowercase();
            } else if let Some((k, v)) = line.split_once('=') {
                let key = format!("{section}.{}", k.trim().to_ascii_lowercase());
                values.insert(key, v.trim().to_owned());
            }
        }
        let get = |key: &str| values.get(key).map(String::as_str);
        let l = &mut s.layout;
        l.main_position = get("window.main").and_then(pair);
        l.equalizer_position = get("window.equalizer").and_then(pair);
        l.playlist_position = get("window.playlist").and_then(pair);
        l.browser_position = get("window.browser").and_then(pair);
        l.lyrics_position = get("window.lyrics").and_then(pair);
        let flag = |key: &str, slot: &mut bool| {
            if let Some(b) = get(key).and_then(boolean) {
                *slot = b;
            }
        };
        flag("window.equalizer_open", &mut l.equalizer_open);
        flag("window.playlist_open", &mut l.playlist_open);
        flag("window.browser_open", &mut l.browser_open);
        flag("window.lyrics_open", &mut l.lyrics_open);
        flag("window.main_shade", &mut l.main_shade);
        flag("window.equalizer_shade", &mut l.equalizer_shade);
        flag("window.playlist_shade", &mut l.playlist_shade);
        flag("window.browser_shade", &mut l.browser_shade);
        flag("window.lyrics_shade", &mut l.lyrics_shade);
        flag("window.double_size", &mut l.double_size);
        if let Some((w, h)) = get("window.playlist_size").and_then(pair) {
            l.playlist_size = (w.clamp(0, 100), h.clamp(0, 100));
        }
        if let Some((w, h)) = get("window.browser_size").and_then(pair) {
            l.browser_size = (w.clamp(0, 100), h.clamp(0, 100));
        }
        if let Some((w, h)) = get("window.lyrics_size").and_then(pair) {
            l.lyrics_size = (w.clamp(0, 100), h.clamp(0, 100));
        }
        l.skin = get("window.skin")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);

        let number = |key: &str| {
            get(key)
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| v.is_finite())
        };
        if let Some(v) = number("player.volume") {
            s.volume = v.clamp(0.0, 1.0);
        }
        if let Some(b) = number("player.balance") {
            s.balance = b.clamp(-1.0, 1.0);
        }
        flag("player.shuffle", &mut s.shuffle);
        s.repeat = match get("player.repeat") {
            Some("all") => RepeatMode::All,
            Some("one") => RepeatMode::One,
            _ => RepeatMode::Off,
        };
        s.current = get("player.current").and_then(|v| v.parse().ok());
        flag("equalizer.enabled", &mut s.eq.enabled);
        flag("equalizer.auto", &mut s.eq_auto);
        if let Some(p) = number("equalizer.preamp") {
            s.eq.preamp_db = p;
        }
        if let Some(bands) = get("equalizer.bands") {
            let parsed: Vec<f32> = bands
                .split(',')
                .filter_map(|b| b.trim().parse().ok())
                .collect();
            if let Ok(bands) = <[f32; 10]>::try_from(parsed) {
                s.eq.bands_db = bands;
            }
        }
        s.eq = s.eq.clamped();

        let p = &mut s.prefs;
        if let Some(secs) = get("preferences.crossfade").and_then(|v| v.parse::<u8>().ok()) {
            p.crossfade_secs = secs.min(30);
        }
        p.replay_gain = match get("preferences.replay_gain") {
            Some("track") => GainMode::Track,
            Some("album") => GainMode::Album,
            _ => GainMode::Off,
        };
        if let Some(db) = get("preferences.replay_gain_preamp").and_then(|v| v.parse::<i8>().ok()) {
            p.replay_gain_preamp_db = db.clamp(-15, 15);
        }
        flag("preferences.always_on_top", &mut p.always_on_top);
        flag("preferences.snap_windows", &mut p.snap_windows);
        flag(
            "preferences.system_media_controls",
            &mut p.system_media_controls,
        );
        flag("preferences.online_services", &mut p.online_services);
        flag("preferences.discord_status", &mut p.discord_status);
        flag("preferences.check_updates", &mut p.check_updates);
        flag("preferences.auto_sync_lyrics", &mut p.auto_sync_lyrics);
        if let Some(mode) = get("visualizer.mode") {
            p.vis.mode = match mode {
                "oscilloscope" => VisMode::Oscilloscope,
                "off" => VisMode::Off,
                _ => VisMode::Spectrum,
            };
        }
        flag("visualizer.thick_bars", &mut p.vis.thick_bars);
        flag("visualizer.peaks", &mut p.vis.peaks);
        if let Some(falloff) = get("visualizer.falloff") {
            p.vis.falloff = match falloff {
                "slow" => Falloff::Slow,
                "fast" => Falloff::Fast,
                _ => Falloff::Medium,
            };
        }
        s
    }

    pub fn to_ini(&self) -> String {
        let mut out = String::new();
        let l = &self.layout;
        let pos = |p: Option<(i32, i32)>| p.map(|(x, y)| format!("{x},{y}")).unwrap_or_default();
        let _ = writeln!(out, "[window]");
        let _ = writeln!(out, "main = {}", pos(l.main_position));
        let _ = writeln!(out, "equalizer = {}", pos(l.equalizer_position));
        let _ = writeln!(out, "playlist = {}", pos(l.playlist_position));
        let _ = writeln!(out, "browser = {}", pos(l.browser_position));
        let _ = writeln!(out, "lyrics = {}", pos(l.lyrics_position));
        let _ = writeln!(out, "equalizer_open = {}", l.equalizer_open);
        let _ = writeln!(out, "playlist_open = {}", l.playlist_open);
        let _ = writeln!(out, "browser_open = {}", l.browser_open);
        let _ = writeln!(out, "lyrics_open = {}", l.lyrics_open);
        let _ = writeln!(out, "main_shade = {}", l.main_shade);
        let _ = writeln!(out, "equalizer_shade = {}", l.equalizer_shade);
        let _ = writeln!(out, "playlist_shade = {}", l.playlist_shade);
        let _ = writeln!(out, "browser_shade = {}", l.browser_shade);
        let _ = writeln!(out, "lyrics_shade = {}", l.lyrics_shade);
        let _ = writeln!(out, "double_size = {}", l.double_size);
        let _ = writeln!(
            out,
            "playlist_size = {},{}",
            l.playlist_size.0, l.playlist_size.1
        );
        let _ = writeln!(
            out,
            "browser_size = {},{}",
            l.browser_size.0, l.browser_size.1
        );
        let _ = writeln!(out, "lyrics_size = {},{}", l.lyrics_size.0, l.lyrics_size.1);
        let skin = l.skin.as_ref().map(|p| p.display().to_string());
        let _ = writeln!(out, "skin = {}", skin.unwrap_or_default());
        let _ = writeln!(out, "\n[player]");
        let _ = writeln!(out, "volume = {:.3}", self.volume);
        let _ = writeln!(out, "balance = {:.3}", self.balance);
        let _ = writeln!(out, "shuffle = {}", self.shuffle);
        let repeat = match self.repeat {
            RepeatMode::Off => "off",
            RepeatMode::All => "all",
            RepeatMode::One => "one",
        };
        let _ = writeln!(out, "repeat = {repeat}");
        if let Some(c) = self.current {
            let _ = writeln!(out, "current = {c}");
        }
        let _ = writeln!(out, "\n[equalizer]");
        let _ = writeln!(out, "enabled = {}", self.eq.enabled);
        let _ = writeln!(out, "auto = {}", self.eq_auto);
        let _ = writeln!(out, "preamp = {:.1}", self.eq.preamp_db);
        let bands: Vec<String> = self.eq.bands_db.iter().map(|b| format!("{b:.1}")).collect();
        let _ = writeln!(out, "bands = {}", bands.join(","));
        let p = &self.prefs;
        let _ = writeln!(out, "\n[preferences]");
        let _ = writeln!(out, "crossfade = {}", p.crossfade_secs);
        let gain = match p.replay_gain {
            GainMode::Off => "off",
            GainMode::Track => "track",
            GainMode::Album => "album",
        };
        let _ = writeln!(out, "replay_gain = {gain}");
        let _ = writeln!(out, "replay_gain_preamp = {}", p.replay_gain_preamp_db);
        let _ = writeln!(out, "always_on_top = {}", p.always_on_top);
        let _ = writeln!(out, "snap_windows = {}", p.snap_windows);
        let _ = writeln!(out, "system_media_controls = {}", p.system_media_controls);
        let _ = writeln!(out, "online_services = {}", p.online_services);
        let _ = writeln!(out, "discord_status = {}", p.discord_status);
        let _ = writeln!(out, "check_updates = {}", p.check_updates);
        let _ = writeln!(out, "auto_sync_lyrics = {}", p.auto_sync_lyrics);
        let _ = writeln!(out, "\n[visualizer]");
        let mode = match p.vis.mode {
            VisMode::Spectrum => "spectrum",
            VisMode::Oscilloscope => "oscilloscope",
            VisMode::Off => "off",
        };
        let _ = writeln!(out, "mode = {mode}");
        let _ = writeln!(out, "thick_bars = {}", p.vis.thick_bars);
        let _ = writeln!(out, "peaks = {}", p.vis.peaks);
        let falloff = match p.vis.falloff {
            Falloff::Slow => "slow",
            Falloff::Medium => "medium",
            Falloff::Fast => "fast",
        };
        let _ = writeln!(out, "falloff = {falloff}");
        out
    }

    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join("ampli.ini"))
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        write_atomically(&dir.join("ampli.ini"), self.to_ini().as_bytes())
    }
}

/// Writes via a temporary file so a crash never leaves a half-written file.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let mut s = Settings::default();
        s.layout.main_position = Some((10, -20));
        s.layout.playlist_size = (3, 4);
        s.layout.browser_position = Some((300, 40));
        s.layout.browser_open = true;
        s.layout.browser_shade = true;
        s.layout.browser_size = (2, 5);
        s.layout.lyrics_position = Some((300, 300));
        s.layout.lyrics_open = true;
        s.layout.lyrics_shade = true;
        s.layout.lyrics_size = (1, 4);
        s.prefs.online_services = false;
        s.layout.skin = Some(PathBuf::from("C:/skins/a b.wsz"));
        s.layout.double_size = true;
        s.volume = 0.5;
        s.balance = -0.25;
        s.repeat = RepeatMode::All;
        s.eq.enabled = true;
        s.eq.bands_db[3] = 4.5;
        s.current = Some(7);
        s.prefs.crossfade_secs = 4;
        s.prefs.replay_gain = GainMode::Album;
        s.prefs.replay_gain_preamp_db = -3;
        s.prefs.always_on_top = true;
        s.prefs.system_media_controls = false;
        s.prefs.vis.mode = VisMode::Oscilloscope;
        s.prefs.vis.falloff = Falloff::Fast;
        s.prefs.vis.peaks = false;
        assert_eq!(Settings::parse(&s.to_ini()), s);
    }

    #[test]
    fn garbage_keeps_defaults() {
        let s = Settings::parse(
            "[player]\nvolume = loud\n[equalizer]\nbands = 1,2,3\npreamp = 99\n[window]\nmain = x",
        );
        assert_eq!(s.volume, Settings::default().volume);
        assert_eq!(s.eq.bands_db, [0.0; 10]);
        assert_eq!(s.eq.preamp_db, 12.0, "clamped");
        assert_eq!(s.layout.main_position, None);
    }
}
