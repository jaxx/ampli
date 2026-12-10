//! Reading and writing M3U/M3U8 and PLS playlists. Pure text in, text out: callers do the I/O.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use crate::playlist::{Location, Track};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistFormat {
    M3u,
    Pls,
}

impl PlaylistFormat {
    /// Detects the format from the file extension (`.m3u`, `.m3u8`, `.pls`).
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "m3u" | "m3u8" => Some(Self::M3u),
            "pls" => Some(Self::Pls),
            _ => None,
        }
    }

    /// Parses playlist text. Relative paths resolve against `base_dir`, usually the playlist's
    /// own directory.
    pub fn parse(self, text: &str, base_dir: &Path) -> Vec<Track> {
        match self {
            Self::M3u => parse_m3u(text, base_dir),
            Self::Pls => parse_pls(text, base_dir),
        }
    }

    pub fn write<'a>(self, tracks: impl IntoIterator<Item = &'a Track>) -> String {
        match self {
            Self::M3u => write_m3u(tracks),
            Self::Pls => write_pls(tracks),
        }
    }
}

/// Decodes playlist bytes: UTF-8 (BOM stripped) if valid, otherwise Latin-1, which is what
/// legacy `.m3u` files written by Windows players usually are.
pub fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

/// Parses `-1`-means-unknown second counts used by both formats.
fn parse_seconds(s: &str) -> Option<Duration> {
    let secs: i64 = s.trim().parse().ok()?;
    (secs >= 0).then(|| Duration::from_secs(secs as u64))
}

pub fn parse_m3u(text: &str, base_dir: &Path) -> Vec<Track> {
    let mut tracks = Vec::new();
    let mut pending_info: Option<(Option<Duration>, Option<String>)> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            let (secs, title) = info.split_once(',').unwrap_or((info, ""));
            let title = title.trim();
            pending_info = Some((
                parse_seconds(secs),
                (!title.is_empty()).then(|| title.to_owned()),
            ));
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let mut track = Track::new(Location::parse(line, Some(base_dir)));
        if let Some((duration, title)) = pending_info.take() {
            track.duration = duration;
            track.title = title;
        }
        tracks.push(track);
    }
    tracks
}

pub fn parse_pls(text: &str, base_dir: &Path) -> Vec<Track> {
    #[derive(Default)]
    struct Item {
        file: Option<String>,
        title: Option<String>,
        length: Option<Duration>,
    }
    let mut items: BTreeMap<u32, Item> = BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        let split = key.find(|c: char| c.is_ascii_digit()).unwrap_or(key.len());
        let (name, number) = key.split_at(split);
        let Ok(number) = number.parse::<u32>() else {
            continue;
        };
        let item = items.entry(number).or_default();
        match name {
            "file" => item.file = Some(value.to_owned()),
            "title" if !value.is_empty() => item.title = Some(value.to_owned()),
            "length" => item.length = parse_seconds(value),
            _ => {}
        }
    }
    items
        .into_values()
        .filter_map(|item| {
            let mut track = Track::new(Location::parse(&item.file?, Some(base_dir)));
            track.title = item.title;
            track.duration = item.length;
            Some(track)
        })
        .collect()
}

fn location_string(location: &Location) -> String {
    match location {
        Location::File(path) => path.display().to_string(),
        Location::Url(url) => url.clone(),
    }
}

fn seconds_or_unknown(duration: Option<Duration>) -> i64 {
    duration.map_or(-1, |d| d.as_secs() as i64)
}

/// Writes extended M3U. Save it as UTF-8 with an `.m3u8` extension for non-ASCII paths.
pub fn write_m3u<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> String {
    let mut out = String::from("#EXTM3U\n");
    for track in tracks {
        let _ = writeln!(
            out,
            "#EXTINF:{},{}",
            seconds_or_unknown(track.duration),
            track.display_title()
        );
        let _ = writeln!(out, "{}", location_string(&track.location));
    }
    out
}

pub fn write_pls<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> String {
    let mut out = String::from("[playlist]\n");
    let mut count = 0;
    for (i, track) in tracks.into_iter().enumerate() {
        let n = i + 1;
        count = n;
        let _ = writeln!(out, "File{n}={}", location_string(&track.location));
        let _ = writeln!(out, "Title{n}={}", track.display_title());
        let _ = writeln!(out, "Length{n}={}", seconds_or_unknown(track.duration));
    }
    let _ = writeln!(out, "NumberOfEntries={count}\nVersion=2");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "/music";

    #[test]
    fn m3u_extended_and_plain_lines() {
        let text = "#EXTM3U\n#EXTINF:215,Artist - Song\nsong.mp3\n\n# comment\nother.flac\nhttp://radio/x\n";
        let tracks = parse_m3u(text, Path::new(BASE));
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks[0].title.as_deref(), Some("Artist - Song"));
        assert_eq!(tracks[0].duration, Some(Duration::from_secs(215)));
        assert_eq!(
            tracks[0].location,
            Location::File(Path::new(BASE).join("song.mp3"))
        );
        assert_eq!(tracks[1].title, None);
        assert_eq!(tracks[2].location, Location::Url("http://radio/x".into()));
    }

    #[test]
    fn m3u_unknown_length() {
        let tracks = parse_m3u("#EXTINF:-1,Live\nhttp://s/", Path::new(BASE));
        assert_eq!(tracks[0].duration, None);
        assert_eq!(tracks[0].title.as_deref(), Some("Live"));
    }

    #[test]
    fn pls_is_case_insensitive_and_ordered_by_number() {
        let text = "[playlist]\nFile2=b.ogg\nfile1=a.mp3\nTitle1=First\nLength1=60\nLength2=-1\nNumberOfEntries=2\n";
        let tracks = parse_pls(text, Path::new(BASE));
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title.as_deref(), Some("First"));
        assert_eq!(tracks[0].duration, Some(Duration::from_secs(60)));
        assert_eq!(
            tracks[1].location,
            Location::File(Path::new(BASE).join("b.ogg"))
        );
        assert_eq!(tracks[1].duration, None);
    }

    #[test]
    fn round_trips() {
        let mut a = Track::new(Location::File("/music/a.mp3".into()));
        a.title = Some("A".into());
        a.duration = Some(Duration::from_secs(90));
        let b = Track::new(Location::Url("http://radio/b".into()));
        let tracks = vec![a, b];
        for format in [PlaylistFormat::M3u, PlaylistFormat::Pls] {
            let text = format.write(&tracks);
            let parsed = format.parse(&text, Path::new("/elsewhere"));
            assert_eq!(parsed[0], tracks[0], "{format:?}");
            assert_eq!(parsed[1].location, tracks[1].location, "{format:?}");
        }
    }

    #[test]
    fn decode_text_handles_bom_and_latin1() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFabc"), "abc");
        assert_eq!(decode_text(b"caf\xE9"), "café");
    }

    #[test]
    fn format_detection() {
        assert_eq!(
            PlaylistFormat::from_path(Path::new("x.M3U8")),
            Some(PlaylistFormat::M3u)
        );
        assert_eq!(
            PlaylistFormat::from_path(Path::new("x.pls")),
            Some(PlaylistFormat::Pls)
        );
        assert_eq!(PlaylistFormat::from_path(Path::new("x.mp3")), None);
    }
}
