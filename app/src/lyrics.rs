//! Finding the playing song's lyrics, for the lyrics window.
//!
//! Lookup order: an `.lrc` file next to the audio file, then the file's tags, then
//! [LRCLIB](https://lrclib.net), an open lyrics database (no account or key), matched on
//! artist, title, album and duration. What LRCLIB returns is kept in the `lyrics` folder of
//! the config folder, for this computer only, so a song is looked up once.
//!
//! For internet streams only the station's "Artist - Title" announcement is known. A song
//! announced while listening is taken to start at the announcement; the song playing when
//! the stream was tuned in has an unknown start, so its lyrics are shown unsynced. Either way
//! a click on the line being sung syncs them, and auto-sync (`autosync.rs`) can find the start
//! by listening.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use ampli_core::{Location, LyricLine, Lyrics, SongStart, Track, decode_text};
use ampli_net::{Cache, Client, JobId, Jobs, NetError, url_with_query};
use ampli_ui::LyricsView;
use serde::Deserialize;

use crate::settings::write_atomically;

const LRCLIB: &str = "https://lrclib.net";
/// "Not found" answers are asked again after this long: LRCLIB keeps growing.
const RETRY_NOT_FOUND: Duration = Duration::from_secs(7 * 24 * 3600);
/// LRCLIB matches a song's duration within about 2 seconds.
const DURATION_SLACK: f64 = 3.0;
/// A stream title announced this soon after tuning in belongs to a song already playing.
const STREAM_SETTLE: Duration = Duration::from_secs(10);

/// The song the lyrics are for.
#[derive(Debug, Clone, PartialEq)]
struct Song {
    /// Identifies it: the file, or the stream and what it announced.
    key: String,
    file: Option<PathBuf>,
    stream: bool,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration: Option<Duration>,
    /// For the window's heading.
    display: String,
    /// Where the offset is kept: the file, or the station (its delay is the same for every
    /// song).
    offset_key: String,
    /// For a stream: where in it the song started, in milliseconds, when that is known.
    /// Negative for a song that started before tuning in (synced by a click).
    started: Option<i64>,
    /// The start was found by listening (and whether a second listen confirmed it).
    by_ear: Option<ByEar>,
    /// Synced by a click or confirmed by listening: auto-sync leaves it alone.
    settled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ByEar {
    Checking,
    Confirmed,
}

/// A song for auto-sync to listen to: a stream's song with synced lyrics whose start is not
/// settled yet.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncTarget {
    /// Changes with the song.
    pub key: String,
    pub lyrics: Lyrics,
    /// Where in the stream the song is thought to start (its announcement, with the
    /// station's offset), in milliseconds; `None` when it started before tuning in.
    pub around: Option<i64>,
}

impl Song {
    fn of(track: &Track) -> Song {
        let (key, offset_key, file, stream) = match &track.location {
            Location::File(path) => {
                let key = path.display().to_string();
                (key.clone(), key, Some(path.clone()), false)
            }
            Location::Url(url) => (
                format!("{url}\n{}", track.title.as_deref().unwrap_or_default()),
                url.clone(),
                None,
                true,
            ),
        };
        Song {
            key,
            file,
            stream,
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration: track.duration,
            display: track.display_title(),
            offset_key,
            started: None,
            by_ear: None,
            settled: false,
        }
    }

    /// Artist and title to search for. A stream's announcement reads "Artist - Title".
    fn artist_and_title(&self) -> Option<(String, String)> {
        let clean = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
        match (&self.artist, &self.title) {
            (Some(artist), Some(title)) => Some((clean(artist)?, clean(title)?)),
            (None, Some(title)) => {
                let (artist, title) = title.split_once(" - ")?;
                Some((clean(artist)?, clean(title)?))
            }
            _ => None,
        }
    }
}

/// The outcome of a lookup.
#[derive(Debug, Clone, PartialEq)]
enum Lookup {
    Lyrics {
        lyrics: Lyrics,
        source: String,
    },
    Instrumental,
    NotFound,
    /// Nothing to search with (e.g. a stream that has not named the song yet).
    Unknown(String),
    Failed(String),
}

/// A song as LRCLIB describes it.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Record {
    duration: f64,
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

impl Record {
    fn found(&self) -> Lookup {
        if self.instrumental {
            return Lookup::Instrumental;
        }
        for text in [&self.synced_lyrics, &self.plain_lyrics]
            .into_iter()
            .flatten()
        {
            let lyrics = Lyrics::parse(text);
            if !lyrics.is_empty() {
                return Lookup::Lyrics {
                    lyrics,
                    source: "Lyrics: LRCLIB".into(),
                };
            }
        }
        Lookup::NotFound
    }
}

/// Looks up lyrics for the playing song while the lyrics window is open, and builds what
/// the window shows.
pub struct LyricsFinder {
    client: Client,
    /// LRCLIB answers, kept for good.
    store: Option<Cache>,
    offsets: Offsets,
    jobs: Jobs<Lookup>,
    pending: Option<JobId>,
    active: bool,
    song: Option<Song>,
    found: Option<Lookup>,
    /// Auto-sync is listening to the song.
    listening: bool,
    /// Auto-sync is switched on (the status then says when it can't help).
    auto_sync: bool,
    view: LyricsView,
}

impl LyricsFinder {
    pub fn new(client: Client, config_dir: Option<&Path>) -> Self {
        LyricsFinder {
            client,
            store: config_dir.map(|d| Cache::new(d.join("lyrics"))),
            offsets: Offsets::load(config_dir.map(|d| d.join("lyrics-offsets.txt"))),
            jobs: Jobs::new(),
            pending: None,
            active: false,
            song: None,
            found: None,
            listening: false,
            auto_sync: false,
            view: LyricsView::default(),
        }
    }

    /// The lyrics window opened or closed. Nothing is looked up while it is closed.
    pub fn set_active(&mut self, active: bool) {
        self.active = active;
        if !active {
            // Title changes go unseen while closed: a stream's next song can't be timed.
            self.song = None;
        }
    }

    /// The song that is playing (or selected), and the playback position; looks up the
    /// song's lyrics when it changed.
    pub fn update(&mut self, track: Option<&Track>, position: Duration) {
        if !self.active {
            return;
        }
        let song = track.map(Song::of);
        if song.as_ref().map(|s| &s.key) == self.song.as_ref().map(|s| &s.key) {
            // The same song; its title may have arrived from the tags meanwhile.
            if let (Some(new), Some(old)) = (&song, &mut self.song)
                && new.display != old.display
            {
                old.display.clone_from(&new.display);
                self.rebuild();
            }
            return;
        }
        let mut song = song;
        // A stream announced a new song while playing: it starts about now (the player
        // announces titles as their audio is heard). The first title after tuning in
        // belongs to a song already under way.
        if let (Some(new), Some(old)) = (&mut song, &self.song)
            && new.stream
            && new.offset_key == old.offset_key
            && position >= STREAM_SETTLE
        {
            new.started = Some(position.as_millis() as i64);
        }
        self.song = song;
        self.lookup(false);
    }

    /// Looks the song up again, skipping LRCLIB answers kept from before.
    pub fn search_again(&mut self) {
        self.lookup(true);
    }

    fn lookup(&mut self, fresh: bool) {
        self.found = None;
        self.pending = None;
        if let Some(song) = self.song.clone() {
            let client = self.client.clone();
            let store = self.store.clone();
            self.pending = Some(
                self.jobs
                    .spawn(move || find(&client, store.as_ref(), &song, fresh)),
            );
        }
        self.rebuild();
    }

    /// Picks up finished lookups. Call regularly.
    pub fn poll(&mut self) {
        for (id, found) in self.jobs.poll() {
            if Some(id) == self.pending {
                self.pending = None;
                self.found = Some(found);
                self.rebuild();
            }
        }
    }

    /// Moves the current song's lyrics by `delta_ms` (positive: later); 0 resets.
    pub fn adjust_offset(&mut self, delta_ms: i32) {
        let Some(song) = &self.song else {
            return;
        };
        let offset = if delta_ms == 0 {
            0
        } else {
            (self.offsets.get(&song.offset_key) + delta_ms).clamp(-60_000, 60_000)
        };
        self.offsets.set(&song.offset_key, offset);
        self.rebuild();
    }

    /// On a stream: line `line` of the shown lyrics is being sung at `position`. Syncs the
    /// lyrics to it: a song whose start was unknown gets one; otherwise the station's offset
    /// changes.
    pub fn sync_line(&mut self, line: usize, position: Duration) {
        let (Some(song), Some(Lookup::Lyrics { lyrics, .. })) = (&mut self.song, &self.found)
        else {
            return;
        };
        let Some(time) = lyrics.lines.get(line).and_then(|l| l.time) else {
            return;
        };
        if !song.stream {
            return;
        }
        let ms = |d: Duration| d.as_millis() as i64;
        let offset = i64::from(self.offsets.get(&song.offset_key));
        song.settled = true;
        match (song.started, song.by_ear) {
            // Started at its announcement: the station announces early or late, so its
            // offset changes.
            (Some(start), None) => {
                let delta = ms(position) - (start + ms(time) + offset);
                let new = (offset + delta).clamp(-60_000, 60_000) as i32;
                self.offsets.set(&song.offset_key, new);
            }
            // An unknown start, or one found by listening (which says nothing about the
            // station): the song gets its start. The station's offset still applies, so
            // the line lands where clicked.
            _ => {
                song.started = Some(ms(position) - ms(time) - offset);
                song.by_ear = None;
            }
        }
        self.rebuild();
    }

    /// The song auto-sync should listen to, if any.
    pub fn sync_target(&self) -> Option<SyncTarget> {
        let song = self.song.as_ref().filter(|s| s.stream && !s.settled)?;
        let Some(Lookup::Lyrics { lyrics, .. }) = &self.found else {
            return None;
        };
        if !lyrics.synced() {
            return None;
        }
        let offset = i64::from(self.offsets.get(&song.offset_key));
        Some(SyncTarget {
            key: song.key.clone(),
            lyrics: lyrics.clone(),
            around: song
                .started
                .filter(|_| song.by_ear.is_none())
                .map(|s| s + offset),
        })
    }

    /// Auto-sync was switched on or off.
    pub fn set_auto_sync(&mut self, on: bool) {
        if on != self.auto_sync {
            self.auto_sync = on;
            self.rebuild();
        }
    }

    /// Auto-sync started or stopped listening to the song.
    pub fn set_listening(&mut self, listening: bool) {
        if listening != self.listening {
            self.listening = listening;
            self.rebuild();
        }
    }

    /// Auto-sync heard song `key` start at `start` (a stream position, which already
    /// includes any station delay).
    pub fn heard_start(&mut self, key: &str, start: SongStart) {
        let Some(song) = self.song.as_mut().filter(|s| s.key == key && !s.settled) else {
            return;
        };
        let offset = i64::from(self.offsets.get(&song.offset_key));
        song.started = Some(start.start_ms - offset);
        song.by_ear = Some(if start.confirmed {
            ByEar::Confirmed
        } else {
            ByEar::Checking
        });
        song.settled = start.confirmed;
        self.rebuild();
    }

    pub fn view(&self) -> LyricsView {
        self.view.clone()
    }

    /// Rebuilds the window's view after anything changed.
    fn rebuild(&mut self) {
        let song = self.song.as_ref();
        let offset_ms = song.map_or(0, |s| self.offsets.get(&s.offset_key));
        let (lines, status): (Rc<[LyricLine]>, String) = match (&self.found, song) {
            (_, None) => (Rc::new([]), "Nothing is playing".into()),
            (None, Some(_)) if self.pending.is_some() => (Rc::new([]), "Searching...".into()),
            (None, Some(_)) => (Rc::new([]), String::new()),
            (Some(found), Some(song)) => match found {
                Lookup::Lyrics { lyrics, source } => match (song.stream, song.started) {
                    (false, _) => (shifted(lyrics, 0, offset_ms), source.clone()),
                    (true, Some(start)) if lyrics.synced() => {
                        let how = match (song.by_ear, self.listening) {
                            (Some(ByEar::Confirmed), _) => "synced by listening",
                            (Some(ByEar::Checking), _) => "synced by listening, checking...",
                            (None, true) if !song.settled => {
                                "listening to sync, or click the line you hear"
                            }
                            // Stations announce songs a little early or late: say how to
                            // fix it.
                            (None, _) => "click the line you hear to sync",
                        };
                        (
                            shifted(lyrics, start, offset_ms),
                            format!("{source} - {how}"),
                        )
                    }
                    // Line for line (pauses kept), so a click names the right line to sync.
                    (true, None) if lyrics.synced() => {
                        let how = if self.listening {
                            "listening to sync, or click the line you hear"
                        } else {
                            "click the line you hear to sync"
                        };
                        (
                            untimed(lyrics),
                            format!("{source} - tuned in mid-song: {how}"),
                        )
                    }
                    // Plain lyrics: nothing to line the singing up with.
                    (true, _) if self.auto_sync => (
                        shifted(lyrics, 0, 0),
                        format!("{source} - no line times, so auto-sync can't follow them"),
                    ),
                    (true, _) => (shifted(lyrics, 0, 0), source.clone()),
                },
                Lookup::Instrumental => (Rc::new([]), "Instrumental".into()),
                Lookup::NotFound => (Rc::new([]), "No lyrics found".into()),
                Lookup::Unknown(why) | Lookup::Failed(why) => (Rc::new([]), why.clone()),
            },
        };
        self.view = LyricsView {
            lines,
            revision: self.view.revision + 1,
            title: song.map(|s| s.display.clone()).unwrap_or_default(),
            status,
            offset_ms,
        };
    }
}

/// The lines without their times.
fn untimed(lyrics: &Lyrics) -> Rc<[LyricLine]> {
    lyrics
        .lines
        .iter()
        .map(|l| LyricLine {
            time: None,
            text: l.text.clone(),
        })
        .collect()
}

/// The lines with `start_ms` and `offset_ms` added to their times.
fn shifted(lyrics: &Lyrics, start_ms: i64, offset_ms: i32) -> Rc<[LyricLine]> {
    lyrics
        .lines
        .iter()
        .map(|l| LyricLine {
            time: l.time.map(|t| {
                let ms = start_ms + t.as_millis() as i64 + i64::from(offset_ms);
                Duration::from_millis(ms.max(0) as u64)
            }),
            text: l.text.clone(),
        })
        .collect()
}

/// Runs the lookup chain (on a worker thread).
fn find(client: &Client, store: Option<&Cache>, song: &Song, fresh: bool) -> Lookup {
    let mut song = song.clone();
    if let Some(path) = song.file.clone() {
        if let Some(lyrics) = lrc_beside(&path) {
            return Lookup::Lyrics {
                lyrics,
                source: "Lyrics: .lrc file".into(),
            };
        }
        if let Ok(info) = ampli_audio::probe(&path) {
            if let Some(lyrics) = info.lyrics.as_deref().map(Lyrics::parse)
                && !lyrics.is_empty()
            {
                return Lookup::Lyrics {
                    lyrics,
                    source: "Lyrics: tags".into(),
                };
            }
            // The tags know the song better than a title made from the file name.
            song.title = info.title.or(song.title);
            song.artist = info.artist.or(song.artist);
            song.album = info.album.or(song.album);
            song.duration = info.duration.or(song.duration);
        }
        // Untagged files are often named "Artist - Title.mp3".
        if song.artist_and_title().is_none()
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            song.artist = None;
            song.title = Some(stem.to_owned());
        }
    }
    let Some((artist, title)) = song.artist_and_title() else {
        return Lookup::Unknown(if song.stream {
            "Waiting for the station to name the song".into()
        } else {
            "No artist and title to search for".into()
        });
    };
    // A stream's song started some time ago, so its length says nothing.
    let duration = (!song.stream).then_some(song.duration).flatten();
    let album = song.album.as_deref();
    lrclib(
        client,
        store,
        LRCLIB,
        (&artist, &title, album),
        duration,
        fresh,
    )
}

/// `song.lrc` (or `.LRC`) next to `song.mp3`.
fn lrc_beside(path: &Path) -> Option<Lyrics> {
    ["lrc", "LRC", "Lrc"].iter().find_map(|ext| {
        let bytes = std::fs::read(path.with_extension(ext)).ok()?;
        Some(Lyrics::parse(&decode_text(&bytes))).filter(|l| !l.is_empty())
    })
}

/// Asks LRCLIB (at `base`) about (artist, title, album), or uses its answer kept from before.
fn lrclib(
    client: &Client,
    store: Option<&Cache>,
    base: &str,
    (artist, title, album): (&str, &str, Option<&str>),
    duration: Option<Duration>,
    fresh: bool,
) -> Lookup {
    let secs = duration.map(|d| d.as_secs_f64().round() as u64);
    // The store keeps its key on one line: build it like a URL.
    let (artist_key, title_key) = (artist.to_lowercase(), title.to_lowercase());
    let album_key = album.unwrap_or_default().to_lowercase();
    let secs_key = secs.map(|s| s.to_string()).unwrap_or_default();
    let key = url_with_query(
        "lrclib:",
        &[
            ("artist", &artist_key),
            ("title", &title_key),
            ("album", &album_key),
            ("duration", &secs_key),
        ],
    );
    if !fresh && let Some(found) = store.and_then(|s| stored(s, &key)) {
        return found;
    }
    if !client.is_online() {
        return Lookup::Failed("Online services are off".into());
    }
    let found = match lrclib_fetch(client, base, (artist, title, album), secs) {
        Ok(found) => found,
        Err(NetError::Offline) => return Lookup::Failed("Online services are off".into()),
        Err(e) => return Lookup::Failed(format!("Lyrics lookup failed: {e}")),
    };
    if let Some(store) = store {
        let body = match &found {
            Lookup::Lyrics { lyrics, .. } => format!("lyrics\n{}", lyrics.to_lrc()),
            Lookup::Instrumental => "instrumental".into(),
            _ => "none".into(),
        };
        store.put(&key, &body);
    }
    found
}

/// A kept answer; "not found" ones only for a while.
fn stored(store: &Cache, key: &str) -> Option<Lookup> {
    let body = store.get(key, None)?;
    match body
        .split_once('\n')
        .map_or((body.as_str(), ""), |(k, v)| (k, v))
    {
        ("lyrics", text) => Some(Lookup::Lyrics {
            lyrics: Lyrics::parse(text),
            source: "Lyrics: LRCLIB".into(),
        }),
        ("instrumental", _) => Some(Lookup::Instrumental),
        ("none", _) => store
            .get(key, Some(RETRY_NOT_FOUND))
            .map(|_| Lookup::NotFound),
        _ => None,
    }
}

/// The exact match first (artist, title, album, duration); failing that, the best search
/// result.
fn lrclib_fetch(
    client: &Client,
    base: &str,
    (artist, title, album): (&str, &str, Option<&str>),
    secs: Option<u64>,
) -> Result<Lookup, NetError> {
    let secs_text = secs.map(|s| s.to_string());
    let mut query = vec![("artist_name", artist), ("track_name", title)];
    if let Some(album) = album.filter(|a| !a.trim().is_empty()) {
        query.push(("album_name", album));
    }
    if let Some(s) = &secs_text {
        query.push(("duration", s));
    }
    let parse = |text: &str| {
        serde_json::from_str::<Record>(text).map_err(|e| NetError::Parse(e.to_string()))
    };
    match client.get_parsed(
        &url_with_query(&format!("{base}/api/get"), &query),
        None,
        parse,
    ) {
        Ok(record) => {
            let found = record.found();
            if found != Lookup::NotFound {
                return Ok(found);
            }
        }
        Err(NetError::Status(404)) => {}
        Err(e) => return Err(e),
    }
    let search = [("artist_name", artist), ("track_name", title)];
    let records: Vec<Record> = client.get_parsed(
        &url_with_query(&format!("{base}/api/search"), &search),
        None,
        |text| serde_json::from_str(text).map_err(|e| NetError::Parse(e.to_string())),
    )?;
    Ok(best_match(&records, secs))
}

/// The search result to use: one of about the right length, synced lyrics preferred, then
/// the closest length.
fn best_match(records: &[Record], secs: Option<u64>) -> Lookup {
    let off = |r: &Record| secs.map_or(0.0, |s| (r.duration - s as f64).abs());
    records
        .iter()
        .filter(|r| off(r) <= DURATION_SLACK)
        .filter(|r| r.found() != Lookup::NotFound)
        .min_by(|a, b| {
            let unsynced = |r: &Record| r.synced_lyrics.as_deref().is_none_or(str::is_empty);
            (unsynced(a), off(a))
                .partial_cmp(&(unsynced(b), off(b)))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map_or(Lookup::NotFound, Record::found)
}

/// Per-song lyrics offsets, kept in a text file: one "milliseconds<TAB>song" per line.
struct Offsets {
    path: Option<PathBuf>,
    map: HashMap<String, i32>,
}

impl Offsets {
    fn load(path: Option<PathBuf>) -> Offsets {
        let map = path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|text| {
                text.lines()
                    .filter_map(|line| {
                        let (ms, key) = line.split_once('\t')?;
                        Some((unescape(key), ms.trim().parse().ok()?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Offsets { path, map }
    }

    fn get(&self, key: &str) -> i32 {
        self.map.get(key).copied().unwrap_or(0)
    }

    fn set(&mut self, key: &str, offset_ms: i32) {
        if offset_ms == 0 {
            self.map.remove(key);
        } else {
            self.map.insert(key.to_owned(), offset_ms);
        }
        let Some(path) = &self.path else {
            return;
        };
        let mut lines: Vec<String> = self
            .map
            .iter()
            .map(|(key, ms)| format!("{ms}\t{}", escape(key)))
            .collect();
        lines.sort();
        let mut text = lines.join("\n");
        text.push('\n');
        if let Err(e) = write_atomically(path, text.as_bytes()) {
            eprintln!("cannot save {}: {e}", path.display());
        }
    }
}

/// Song keys of streams hold a line break.
fn escape(key: &str) -> String {
    key.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            },
            (c, false) => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ampli-lyrics-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait(finder: &mut LyricsFinder) {
        for _ in 0..500 {
            finder.poll();
            if finder.pending.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("lookup did not finish");
    }

    fn file_track(path: &Path) -> Track {
        Track::new(Location::File(path.to_owned()))
    }

    #[test]
    fn an_lrc_file_beside_the_song_wins() {
        let dir = temp_dir("lrc");
        let song = dir.join("song.mp3");
        std::fs::write(&song, b"not really audio").unwrap();
        std::fs::write(dir.join("song.lrc"), "[00:01.00]Hello\n[00:02.00]World").unwrap();
        let client = Client::new(None);
        client.set_online(false);
        let mut finder = LyricsFinder::new(client, Some(&dir));
        finder.update(Some(&file_track(&song)), Duration::ZERO);
        assert!(
            finder.view().lines.is_empty(),
            "nothing while the window is closed"
        );
        finder.set_active(true);
        finder.update(Some(&file_track(&song)), Duration::ZERO);
        assert_eq!(finder.view().status, "Searching...");
        wait(&mut finder);
        let view = finder.view();
        assert_eq!(view.lines.len(), 2);
        assert_eq!(view.status, "Lyrics: .lrc file");
        assert_eq!(view.lines[0].time, Some(Duration::from_secs(1)));

        // Offsets move the lines and are kept between runs.
        finder.adjust_offset(100);
        finder.adjust_offset(100);
        assert_eq!(
            finder.view().lines[0].time,
            Some(Duration::from_millis(1200))
        );
        assert_eq!(finder.view().offset_ms, 200);
        let again = Offsets::load(Some(dir.join("lyrics-offsets.txt")));
        assert_eq!(again.get(&song.display().to_string()), 200);
        finder.adjust_offset(0);
        assert_eq!(finder.view().offset_ms, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_names_and_offline() {
        let dir = temp_dir("offline");
        let client = Client::new(None);
        client.set_online(false);
        let mut finder = LyricsFinder::new(client, Some(&dir));
        finder.set_active(true);

        let mut stream = Track::new(Location::Url("http://radio/".into()));
        stream.title = Some("Radio One".into());
        finder.update(Some(&stream), Duration::ZERO);
        wait(&mut finder);
        assert_eq!(
            finder.view().status,
            "Waiting for the station to name the song"
        );

        stream.title = Some("Some Artist - Some Song".into());
        finder.update(Some(&stream), Duration::ZERO);
        wait(&mut finder);
        assert_eq!(finder.view().status, "Online services are off");

        // An untagged file: the name says who and what, if it reads "Artist - Title".
        for (name, status) in [
            ("Some Artist - Some Song.wav", "Online services are off"),
            ("track01.wav", "No artist and title to search for"),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, b"not audio").unwrap();
            finder.update(Some(&file_track(&path)), Duration::ZERO);
            wait(&mut finder);
            assert_eq!(finder.view().status, status, "{name}");
        }

        finder.update(None, Duration::ZERO);
        assert_eq!(finder.view().status, "Nothing is playing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Answers requests on a local port: 404 for `/api/get`, `search` for `/api/search`.
    fn serve(search: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&paths);
        std::thread::spawn(move || {
            for mut socket in listener.incoming().flatten() {
                let mut request = [0u8; 4096];
                let n = socket.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).into_owned();
                let path = request.split(' ').nth(1).unwrap_or("").to_owned();
                let (status, body) = if path.starts_with("/api/get") {
                    ("404 Not Lookup", r#"{"name":"TrackNotFound"}"#)
                } else {
                    ("200 OK", search)
                };
                seen.lock().unwrap().push(path);
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes());
            }
        });
        (base, paths)
    }

    #[test]
    fn search_results_prefer_synced_lyrics_of_the_right_length() {
        let records: Vec<Record> = serde_json::from_str(
            r#"[
            {"duration":200.0,"instrumental":false,"plainLyrics":"wrong length","syncedLyrics":"[00:01.00]x"},
            {"duration":181.0,"instrumental":false,"plainLyrics":"plain only","syncedLyrics":null},
            {"duration":183.0,"instrumental":false,"plainLyrics":"a","syncedLyrics":"[00:01.00]synced"},
            {"duration":180.0,"instrumental":true,"plainLyrics":null,"syncedLyrics":null}
        ]"#,
        )
        .unwrap();
        let Lookup::Lyrics { lyrics, .. } = best_match(&records, Some(180)) else {
            panic!("found");
        };
        assert_eq!(lyrics.lines[0].text, "synced");
        assert_eq!(best_match(&records, Some(300)), Lookup::NotFound);
        assert_eq!(best_match(&records[3..], Some(180)), Lookup::Instrumental);
    }

    #[test]
    fn lrclib_answers_are_kept() {
        let (base, paths) = serve(
            r#"[{"duration":181.0,"instrumental":false,"plainLyrics":"Hello","syncedLyrics":"[00:03.00]Hello"}]"#,
        );
        let dir = temp_dir("store");
        let store = Cache::new(dir.join("lyrics"));
        let client = Client::new(None);
        let found = lrclib_at(&base, &client, &store, false);
        assert!(matches!(found, Lookup::Lyrics { .. }), "{found:?}");
        {
            let paths = paths.lock().unwrap();
            assert_eq!(paths.len(), 2);
            assert!(paths[0].starts_with(
                "/api/get?artist_name=Some%20Artist&track_name=Song&album_name=Album&duration=180"
            ));
            assert!(paths[1].starts_with("/api/search?artist_name=Some%20Artist&track_name=Song"));
        }
        // Kept: no requests the second time, unless searching again.
        assert_eq!(lrclib_at(&base, &client, &store, false), found);
        assert_eq!(paths.lock().unwrap().len(), 2);
        lrclib_at(&base, &client, &store, true);
        assert_eq!(paths.lock().unwrap().len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real lookup, against a local server.
    fn lrclib_at(base: &str, client: &Client, store: &Cache, fresh: bool) -> Lookup {
        let song = ("Some Artist", "Song", Some("Album"));
        let duration = Some(Duration::from_secs(180));
        lrclib(client, Some(store), base, song, duration, fresh)
    }

    #[test]
    fn radio_songs_announced_while_listening_are_synced() {
        let dir = temp_dir("radio");
        let client = Client::new(None);
        client.set_online(false);
        let mut finder = LyricsFinder::new(client, Some(&dir));
        finder.set_active(true);
        let found = Lookup::Lyrics {
            lyrics: Lyrics::parse("[00:01.00]one\n[00:05.00]two"),
            source: "Lyrics: LRCLIB".into(),
        };
        let mut stream = Track::new(Location::Url("http://radio/".into()));
        let mut play = |finder: &mut LyricsFinder, title: &str, at: u64| {
            stream.title = Some(title.into());
            finder.update(Some(&stream), Duration::from_secs(at));
            wait(finder);
            // Pretend LRCLIB answered.
            finder.found = Some(found.clone());
            finder.rebuild();
            finder.view()
        };

        // Tuned in: the first song is under way, its start unknown.
        let view = play(&mut finder, "A - First", 2);
        assert_eq!(view.lines[0].time, None);
        assert!(view.status.contains("tuned in mid-song"), "{}", view.status);
        assert!(
            view.status.contains("click the line you hear"),
            "{}",
            view.status
        );

        // The next song starts when the station announces it.
        let view = play(&mut finder, "B - Second", 200);
        assert_eq!(view.lines[0].time, Some(Duration::from_secs(201)));
        assert_eq!(view.lines[1].time, Some(Duration::from_secs(205)));
        assert_eq!(
            view.status,
            "Lyrics: LRCLIB - click the line you hear to sync"
        );

        // The offset belongs to the station, so it carries over to the next song.
        finder.adjust_offset(-500);
        let view = play(&mut finder, "C - Third", 400);
        assert_eq!(view.offset_ms, -500);
        assert_eq!(view.lines[0].time, Some(Duration::from_millis(400_500)));

        // Closing the window misses title changes: reopened, the song is mid-way again.
        finder.set_active(false);
        finder.set_active(true);
        let view = play(&mut finder, "D - Fourth", 600);
        assert_eq!(view.lines[0].time, None);

        // Clicking the line being sung gives the song its start (the station's -0.5 s still
        // applies): "two" (5 s into the song) is heard at 650 s.
        finder.sync_line(1, Duration::from_secs(650));
        let view = finder.view();
        assert_eq!(view.lines[1].time, Some(Duration::from_secs(650)));
        assert_eq!(view.lines[0].time, Some(Duration::from_secs(646)));
        assert_eq!(view.offset_ms, -500, "the station's offset is kept");

        // Once synced, a click moves the station's offset: "one" is heard at 647.2 s.
        finder.sync_line(0, Duration::from_millis(647_200));
        let view = finder.view();
        assert_eq!(view.lines[0].time, Some(Duration::from_millis(647_200)));
        assert_eq!(view.offset_ms, 700);
        // Out of range lines and files are left alone.
        finder.sync_line(9, Duration::from_secs(1));
        assert_eq!(finder.view().offset_ms, 700);

        // Tuned in a few seconds ago, mid-way through a song: it started before tuning in.
        finder.set_active(false);
        finder.set_active(true);
        let view = play(&mut finder, "E - Fifth", 3);
        assert_eq!(view.lines[0].time, None);
        finder.sync_line(1, Duration::from_secs(4));
        let view = finder.view();
        assert_eq!(view.lines[1].time, Some(Duration::from_secs(4)));
        assert_eq!(
            view.lines[0].time,
            Some(Duration::ZERO),
            "sung before tuning in"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_sync_listens_until_confirmed_and_a_click_corrects_it() {
        let dir = temp_dir("autosync");
        let client = Client::new(None);
        client.set_online(false);
        let mut finder = LyricsFinder::new(client, Some(&dir));
        finder.set_active(true);
        let mut stream = Track::new(Location::Url("http://radio/".into()));
        stream.title = Some("A - First".into());
        finder.update(Some(&stream), Duration::from_secs(3));
        wait(&mut finder);
        assert_eq!(finder.sync_target(), None, "no lyrics yet");
        finder.found = Some(Lookup::Lyrics {
            lyrics: Lyrics::parse("[00:01.00]one\n[00:05.00]two"),
            source: "Lyrics: LRCLIB".into(),
        });
        finder.adjust_offset(-500);

        // Tuned in mid-song: no idea where it started.
        let target = finder.sync_target().expect("a stream with synced lyrics");
        assert_eq!(target.around, None);
        finder.set_listening(true);
        let view = finder.view();
        assert_eq!(view.lines[0].time, None);
        assert!(view.status.contains("listening to sync"), "{}", view.status);

        // Heard: the song started 40 s before tuning in. The station's offset is part of
        // what was heard, so the lines land there exactly.
        let key = target.key.clone();
        finder.heard_start(
            &key,
            SongStart {
                start_ms: -40_000,
                confirmed: false,
            },
        );
        let view = finder.view();
        assert_eq!(view.lines[1].time, Some(Duration::ZERO), "-35 s shows as 0");
        assert!(
            view.status.ends_with("synced by listening, checking..."),
            "{}",
            view.status
        );
        assert!(finder.sync_target().is_some(), "still listening to confirm");
        finder.heard_start(
            &key,
            SongStart {
                start_ms: 10_000,
                confirmed: true,
            },
        );
        let view = finder.view();
        assert_eq!(view.lines[0].time, Some(Duration::from_secs(11)));
        assert!(
            view.status.ends_with("synced by listening"),
            "{}",
            view.status
        );
        assert_eq!(finder.sync_target(), None, "settled");
        // A late answer for another song changes nothing.
        finder.heard_start(
            "other",
            SongStart {
                start_ms: 0,
                confirmed: true,
            },
        );
        assert_eq!(finder.view().lines[0].time, Some(Duration::from_secs(11)));

        // A click corrects the heard start, not the station's offset: "two" heard at 20 s.
        finder.sync_line(1, Duration::from_secs(20));
        let view = finder.view();
        assert_eq!(view.lines[1].time, Some(Duration::from_secs(20)));
        assert_eq!(view.offset_ms, -500);
        assert!(
            view.status.ends_with("click the line you hear to sync"),
            "{}",
            view.status
        );

        // The next announced song is looked for near its announcement (with the offset).
        stream.title = Some("B - Second".into());
        finder.update(Some(&stream), Duration::from_secs(200));
        wait(&mut finder);
        finder.found = Some(Lookup::Lyrics {
            lyrics: Lyrics::parse("[00:01.00]one"),
            source: "Lyrics: LRCLIB".into(),
        });
        assert_eq!(finder.sync_target().unwrap().around, Some(199_500));
        // Plain lyrics (common for Estonian songs on LRCLIB) can't be synced: say so.
        finder.found = Some(Lookup::Lyrics {
            lyrics: Lyrics::plain("Carmen tantsib klubides"),
            source: "Lyrics: LRCLIB".into(),
        });
        finder.rebuild();
        assert_eq!(finder.sync_target(), None);
        assert_eq!(finder.view().status, "Lyrics: LRCLIB");
        finder.set_auto_sync(true);
        assert!(
            finder.view().status.contains("auto-sync can't"),
            "{}",
            finder.view().status
        );
        // Files are never listened to.
        finder.update(
            Some(&Track::new(Location::File("a.mp3".into()))),
            Duration::ZERO,
        );
        assert_eq!(finder.sync_target(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stream_lyrics_are_unsynced_and_keys_escape() {
        let lyrics = Lyrics::parse("[00:01.00]a\n[00:02.00]b");
        assert!(!lyrics.unsynced().synced());
        let key = "http://x/\nArtist - Song \\ live";
        assert_eq!(unescape(&escape(key)), key);
        assert!(!escape(key).contains('\n'));
        let mut track = Track::new(Location::Url("http://x/".into()));
        track.title = Some("Artist - Song - Live".into());
        assert_eq!(
            Song::of(&track).artist_and_title(),
            Some(("Artist".into(), "Song - Live".into()))
        );
    }

    /// Asks the real LRCLIB. Run by hand: `cargo test -p ampli live_lrclib -- --ignored`.
    #[test]
    #[ignore = "needs the internet"]
    fn live_lrclib() {
        let client = Client::new(None);
        for (song, secs) in [
            (
                ("Queen", "Bohemian Rhapsody", Some("A Night at the Opera")),
                Some(355),
            ),
            (("Daft Punk", "Get Lucky", None), None),
            (("Nobody Ever", "No Such Song Here 12345", None), Some(100)),
        ] {
            let duration = secs.map(Duration::from_secs);
            let found = lrclib(&client, None, LRCLIB, song, duration, true);
            match &found {
                Lookup::Lyrics { lyrics, .. } => println!(
                    "{song:?}: {} lines, synced {}, first {:?}",
                    lyrics.lines.len(),
                    lyrics.synced(),
                    lyrics.lines.first().map(|l| (&l.time, &l.text))
                ),
                other => println!("{song:?}: {other:?}"),
            }
        }
    }
}
