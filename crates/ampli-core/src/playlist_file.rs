//! Reading and writing M3U/M3U8 and PLS playlists. Pure text in, text out: callers do the I/O.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use crate::playlist::{Location, Origin, Track, percent_decode};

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

/// Writes an origin as `kind?key=value&...` for the `#AMPLI-ORIGIN:` line.
fn origin_to_string(origin: &Origin) -> String {
    let (kind, fields): (&str, Vec<(&str, &str)>) = match origin {
        Origin::Radio { station } => ("radio", vec![("station", station)]),
        Origin::Podcast { feed, episode } => {
            ("podcast", vec![("feed", feed), ("episode", episode)])
        }
        Origin::Archive { item } => ("archive", vec![("item", item)]),
    };
    let query: Vec<String> = fields
        .into_iter()
        .map(|(k, v)| format!("{k}={}", percent_encode(v)))
        .collect();
    format!("{kind}?{}", query.join("&"))
}

fn origin_from_str(s: &str) -> Option<Origin> {
    let (kind, query) = s.trim().split_once('?')?;
    let fields: BTreeMap<&str, String> = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k, percent_decode(v)))
        .collect();
    let field = |name: &str| fields.get(name).filter(|v| !v.is_empty()).cloned();
    match kind {
        "radio" => Some(Origin::Radio {
            station: field("station")?,
        }),
        "podcast" => Some(Origin::Podcast {
            feed: field("feed")?,
            episode: field("episode")?,
        }),
        "archive" => Some(Origin::Archive {
            item: field("item")?,
        }),
        _ => None,
    }
}

/// Escapes what would break an `#AMPLI-ORIGIN:` line: `%`, `&`, `=`, `?`, controls and spaces.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() || " %&=?#".contains(c) {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                let _ = write!(out, "%{b:02X}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn non_empty(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

/// Reads extended M3U: `#EXTINF` (length and title), `#EXTART` (artist), `#EXTALB` (album)
/// and ampli's own `#AMPLI-ORIGIN` lines. Other players skip the lines they don't know.
pub fn parse_m3u(text: &str, base_dir: &Path) -> Vec<Track> {
    let mut tracks = Vec::new();
    let mut pending = Track::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            let (secs, title) = info.split_once(',').unwrap_or((info, ""));
            pending.duration = parse_seconds(secs);
            pending.title = non_empty(title);
            continue;
        }
        if let Some(artist) = line.strip_prefix("#EXTART:") {
            pending.artist = non_empty(artist);
            continue;
        }
        if let Some(album) = line.strip_prefix("#EXTALB:") {
            pending.album = non_empty(album);
            continue;
        }
        if let Some(origin) = line.strip_prefix("#AMPLI-ORIGIN:") {
            pending.origin = origin_from_str(origin);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let mut track = std::mem::take(&mut pending);
        track.location = Location::parse(line, Some(base_dir));
        // `#EXTINF` holds "Artist - Title" for other players; keep the title on its own.
        if let (Some(artist), Some(title)) = (&track.artist, &track.title)
            && let Some(rest) = title.strip_prefix(&format!("{artist} - "))
        {
            track.title = Some(rest.to_owned());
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

/// Text from online services may contain line breaks, which would end a playlist line.
fn one_line(s: &str) -> String {
    s.split(['\r', '\n'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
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
            one_line(&track.display_title())
        );
        if let Some(artist) = &track.artist {
            let _ = writeln!(out, "#EXTART:{}", one_line(artist));
        }
        if let Some(album) = &track.album {
            let _ = writeln!(out, "#EXTALB:{}", one_line(album));
        }
        if let Some(origin) = &track.origin {
            let _ = writeln!(out, "#AMPLI-ORIGIN:{}", origin_to_string(origin));
        }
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
    fn m3u_keeps_artist_album_and_origin() {
        let mut radio = Track::new(Location::Url("https://stream.example/jazz".into()));
        radio.title = Some("Jazz FM".into());
        radio.origin = Some(Origin::Radio {
            station: "9617a958-0601-11e8-ae97-52543be04c81".into(),
        });
        let mut episode = Track::new(Location::Url("https://cdn.example/ep1.mp3".into()));
        episode.title = Some("Episode 1:\nPilot".into());
        episode.artist = Some("The Show".into());
        episode.album = Some("The Show Feed".into());
        episode.duration = Some(Duration::from_secs(3600));
        episode.origin = Some(Origin::Podcast {
            feed: "https://feeds.example/show?format=rss&x=1".into(),
            episode: "tag:example.com,2026:ep 1%".into(),
        });
        let mut archive = Track::new(Location::Url(
            "https://archive.org/download/x/1.flac".into(),
        ));
        archive.title = Some("Scarlet Begonias".into());
        archive.origin = Some(Origin::Archive {
            item: "gd1977-05-08".into(),
        });
        let tracks = vec![radio, episode, archive];
        let text = write_m3u(&tracks);
        assert!(
            text.contains("#EXTINF:3600,The Show - Episode 1: Pilot\n"),
            "other players see one line with the artist: {text}"
        );
        let parsed = parse_m3u(&text, Path::new(BASE));
        assert_eq!(parsed[0], tracks[0]);
        let mut expected = tracks[1].clone();
        expected.title = Some("Episode 1: Pilot".into());
        assert_eq!(parsed[1], expected);
        assert_eq!(parsed[2], tracks[2]);
    }

    #[test]
    fn unknown_origins_are_ignored() {
        let text = "#AMPLI-ORIGIN:future?x=1\nhttp://a/\n#AMPLI-ORIGIN:radio?station=\nhttp://b/\n";
        let parsed = parse_m3u(text, Path::new(BASE));
        assert_eq!(parsed.len(), 2);
        assert!(parsed.iter().all(|t| t.origin.is_none()));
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
