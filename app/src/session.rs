//! Playback session shared by the GUI and the CLI: the player, the playlist, and the logic
//! that connects them (queueing the next track, skipping broken files).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ampli_audio::{Event, PlayState, Player, QueuedTrack, SUPPORTED_EXTENSIONS, Status};

use crate::downloads::Downloads;
use crate::progress::Progress;
use ampli_core::{
    Advance, EntryId, Location, Playlist, PlaylistFormat, RepeatMode, Track, decode_text,
};

/// Something the frontend may want to tell the user about.
#[derive(Debug)]
pub enum Notice {
    NowPlaying(Status),
    Stopped,
    Failed {
        title: String,
        error: String,
    },
    /// An internet stream announced what it is playing.
    StreamTitle(String),
    NothingPlayable,
    Output(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reorder {
    Title,
    FileName,
    Path,
    Reverse,
    Randomize,
}

pub struct Session {
    pub player: Player,
    pub playlist: Playlist,
    /// The track last reported as playing, to detect changes.
    shown: Option<EntryId>,
    /// Consecutive tracks that failed to play, to stop when nothing in the playlist works.
    failures: usize,
    /// A track was requested but is not audible yet. `play` is asynchronous, so the player
    /// briefly reports Stopped after it.
    starting: bool,
    volume: f32,
    /// Average bitrate of the current track, from file size and duration.
    kbps: Option<u32>,
    /// Bumped whenever playlist contents, order or titles change.
    revision: u64,
    /// Where podcast episodes were left: they start there.
    progress: Option<Progress>,
    /// Podcast episodes kept on disk, played in place of their web address.
    downloads: Option<Downloads>,
}

impl Session {
    pub fn new(player: Player, playlist: Playlist) -> Self {
        let session = Session {
            player,
            playlist,
            shown: None,
            failures: 0,
            starting: false,
            volume: 0.8,
            kbps: None,
            revision: 0,
            progress: None,
            downloads: None,
        };
        session.player.set_volume(session.volume);
        session
    }

    pub fn is_starting(&self) -> bool {
        self.starting
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn kbps(&self) -> Option<u32> {
        self.kbps
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Call after changing the playlist: refreshes the display and the gapless queue.
    fn playlist_changed(&mut self) {
        self.revision += 1;
        if self.player.status().state != PlayState::Stopped {
            self.player.set_next(self.next_queued());
        }
    }

    /// Podcast episodes start where they were left.
    pub fn set_progress(&mut self, progress: Progress) {
        self.progress = Some(progress);
    }

    pub fn set_downloads(&mut self, downloads: Downloads) {
        self.downloads = Some(downloads);
    }

    fn queued(&self, id: EntryId) -> Option<QueuedTrack> {
        let track = &self.playlist.get(id)?.track;
        Some(QueuedTrack {
            id,
            location: self
                .downloads
                .as_ref()
                .and_then(|d| d.local(track))
                .map_or_else(|| track.location.clone(), Location::File),
            start: self
                .progress
                .as_ref()
                .map_or(Duration::ZERO, |p| p.resume_at(track)),
        })
    }

    fn next_queued(&self) -> Option<QueuedTrack> {
        self.playlist
            .peek_next(Advance::Auto)
            .and_then(|id| self.queued(id))
    }

    pub fn title(&self, id: EntryId) -> String {
        self.playlist
            .get(id)
            .map_or_else(|| "?".into(), |e| e.track.display_title())
    }

    pub fn play_entry(&mut self, id: EntryId) {
        self.playlist.set_current(id);
        if let Some(track) = self.queued(id) {
            self.starting = true;
            self.player.play(track, self.next_queued());
        }
    }

    /// Handles player events and detects track changes. Call regularly.
    pub fn poll(&mut self) -> Vec<Notice> {
        let mut notices = Vec::new();
        let events: Vec<Event> = self.player.events().collect();
        for event in events {
            match event {
                Event::TrackFailed { id, error } => self.skip_failed(id, error, &mut notices),
                Event::OutputError(error) => notices.push(Notice::Output(error)),
                Event::StreamTitle { id, title } => {
                    if let Some(entry) = self.playlist.get_mut(id) {
                        // The announcement reads "Artist - Title" already.
                        entry.track.title = Some(title.clone());
                        entry.track.artist = None;
                        self.revision += 1;
                    }
                    notices.push(Notice::StreamTitle(title));
                }
            }
        }

        let status = self.player.status();
        if status.track.is_some() {
            self.starting = false;
        }
        if status.track == self.shown {
            return notices;
        }
        match status.track {
            Some(id) => {
                self.failures = 0;
                self.playlist.set_current(id);
                self.kbps = None;
                if let (Some(info), Some(entry)) = (&status.info, self.playlist.get_mut(id)) {
                    // A stream may already have announced its song (the station name only
                    // fills in until it does), and what an online service said about an
                    // entry is usually better than the file's tags.
                    let track = &mut entry.track;
                    let keep =
                        track.title.is_some() && (track.is_remote() || track.origin.is_some());
                    if !keep && let Some(title) = &info.title {
                        track.title = Some(title.clone());
                        track.artist = info.artist.clone();
                    }
                    if track.album.is_none() {
                        track.album = info.album.clone();
                    }
                    entry.track.duration = info.duration.or(entry.track.duration);
                    self.revision += 1;
                    self.kbps = match (&entry.track.location, info.duration) {
                        (Location::File(path), Some(duration)) => estimate_kbps(path, duration),
                        _ => info.bitrate_kbps,
                    };
                }
                // Queue what follows, for a gapless transition.
                self.player.set_next(self.next_queued());
                notices.push(Notice::NowPlaying(status.clone()));
            }
            None if self.shown.is_some() => notices.push(Notice::Stopped),
            None => {}
        }
        self.shown = status.track;
        notices
    }

    fn skip_failed(&mut self, id: EntryId, error: String, notices: &mut Vec<Notice>) {
        notices.push(Notice::Failed {
            title: self.title(id),
            error,
        });
        self.failures += 1;
        if self.failures >= self.playlist.len() {
            notices.push(Notice::NothingPlayable);
            self.starting = false;
            self.player.stop();
            return;
        }
        self.playlist.set_current(id);
        let Some(next) = self.playlist.peek_next(Advance::Manual) else {
            self.starting = false;
            return;
        };
        if self.player.status().state == PlayState::Stopped {
            self.play_entry(next);
        } else {
            // The previous track is still audible: continue after it.
            self.player.set_next(self.queued(next));
        }
    }

    pub fn previous(&mut self) {
        match self.playlist.previous() {
            Some(id) => self.play_entry(id),
            None => self.player.seek(Duration::ZERO),
        }
    }

    /// Returns `false` at the end of the playlist.
    pub fn next(&mut self) -> bool {
        match self.playlist.advance(Advance::Manual) {
            Some(id) => {
                self.play_entry(id);
                true
            }
            None => false,
        }
    }

    /// Resumes if paused, otherwise (re)starts the current entry, or the first.
    pub fn play(&mut self) {
        if self.player.status().state == PlayState::Paused {
            self.player.resume();
        } else if let Some(id) = self
            .playlist
            .current_id()
            .or_else(|| self.playlist.advance(Advance::Manual))
        {
            self.play_entry(id);
        }
    }

    /// Pauses or resumes. Returns the new state, or `None` when stopped.
    pub fn toggle_pause(&mut self) -> Option<PlayState> {
        match self.player.status().state {
            PlayState::Playing => {
                self.player.pause();
                Some(PlayState::Paused)
            }
            PlayState::Paused => {
                self.player.resume();
                Some(PlayState::Playing)
            }
            PlayState::Stopped => None,
        }
    }

    pub fn stop(&mut self) {
        self.starting = false;
        self.player.stop();
    }

    pub fn seek_by(&mut self, seconds: f32) {
        let position = self.player.status().position.as_secs_f32();
        self.player
            .seek(Duration::from_secs_f32((position + seconds).max(0.0)));
    }

    pub fn seek_fraction(&mut self, fraction: f32) {
        let status = self.player.status();
        if let Some(duration) = status.info.and_then(|i| i.duration) {
            self.player.seek(duration.mul_f32(fraction.clamp(0.0, 1.0)));
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        self.player.set_volume(self.volume);
    }

    pub fn toggle_shuffle(&mut self) -> bool {
        let enabled = !self.playlist.shuffle();
        self.playlist.set_shuffle(enabled, seed());
        self.player.set_next(self.next_queued());
        enabled
    }

    pub fn set_repeat(&mut self, repeat: RepeatMode) {
        self.playlist.set_repeat(repeat);
        self.player.set_next(self.next_queued());
    }

    /// Replaces the playlist with `paths` (files, folders, playlists) and plays the first.
    pub fn replace_and_play(&mut self, paths: &[PathBuf]) {
        let mut playlist = Playlist::new();
        playlist.set_repeat(self.playlist.repeat());
        for path in paths {
            add_path(&mut playlist, &path.to_string_lossy());
        }
        if playlist.is_empty() {
            return;
        }
        if self.playlist.shuffle() {
            playlist.set_shuffle(true, seed());
        }
        self.playlist = playlist;
        self.failures = 0;
        self.revision += 1;
        if let Some(first) = self.playlist.advance(Advance::Manual) {
            self.play_entry(first);
        }
    }

    /// Adds an internet stream; with `play`, plays it right away.
    pub fn add_url(&mut self, url: &str, play: bool) {
        let id = self
            .playlist
            .push(Track::new(Location::Url(url.trim().to_owned())));
        self.playlist_changed();
        if play {
            self.failures = 0;
            self.play_entry(id);
        }
    }

    /// Appends tracks (from the browser); with `play`, plays the first of them.
    pub fn add_tracks(&mut self, tracks: Vec<Track>, play: bool) {
        let ids: Vec<EntryId> = tracks.into_iter().map(|t| self.playlist.push(t)).collect();
        self.playlist_changed();
        if play && let Some(&first) = ids.first() {
            self.failures = 0;
            self.play_entry(first);
        }
    }

    /// Whether `id` is an internet stream.
    pub fn is_stream(&self, id: EntryId) -> bool {
        self.playlist
            .get(id)
            .is_some_and(|e| matches!(e.track.location, Location::Url(_)))
    }

    /// Replaces the playlist with `paths` without starting playback.
    pub fn replace(&mut self, paths: &[PathBuf]) {
        let mut playlist = Playlist::new();
        playlist.set_repeat(self.playlist.repeat());
        for path in paths {
            add_path(&mut playlist, &path.to_string_lossy());
        }
        if self.playlist.shuffle() {
            playlist.set_shuffle(true, seed());
        }
        self.playlist = playlist;
        self.failures = 0;
        self.playlist_changed();
    }

    /// Appends files, folders or playlists.
    pub fn enqueue(&mut self, paths: &[PathBuf]) {
        for path in paths {
            add_path(&mut self.playlist, &path.to_string_lossy());
        }
        self.playlist_changed();
    }

    pub fn remove(&mut self, ids: &[EntryId]) {
        self.playlist.remove_many(ids);
        self.playlist_changed();
    }

    pub fn crop(&mut self, ids: &[EntryId]) {
        if !ids.is_empty() {
            self.playlist.crop(ids);
            self.playlist_changed();
        }
    }

    pub fn clear(&mut self) {
        self.playlist.clear();
        self.playlist_changed();
    }

    /// Removes entries whose files no longer exist.
    pub fn remove_missing(&mut self) -> usize {
        let missing: Vec<EntryId> = self
            .playlist
            .entries()
            .iter()
            .filter(|e| matches!(&e.track.location, Location::File(p) if !p.exists()))
            .map(|e| e.id)
            .collect();
        self.remove(&missing);
        missing.len()
    }

    /// Removes later entries that point at the same file as an earlier one.
    pub fn remove_duplicates(&mut self) -> usize {
        let mut seen = std::collections::HashSet::new();
        let duplicates: Vec<EntryId> = self
            .playlist
            .entries()
            .iter()
            .filter(|e| !seen.insert(e.track.location.clone()))
            .map(|e| e.id)
            .collect();
        self.remove(&duplicates);
        duplicates.len()
    }

    pub fn move_entries(&mut self, ids: &[EntryId], delta: isize) {
        if self.playlist.move_entries(ids, delta) != 0 {
            self.playlist_changed();
        }
    }

    /// Sorts, reverses or randomizes the display order.
    pub fn reorder(&mut self, how: Reorder) {
        match how {
            Reorder::Title => self
                .playlist
                .sort_by_key(|t| t.display_title().to_lowercase()),
            Reorder::FileName => self.playlist.sort_by_key(|t| match &t.location {
                Location::File(p) => p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default(),
                Location::Url(u) => u.to_lowercase(),
            }),
            Reorder::Path => self.playlist.sort_by_key(|t| match &t.location {
                Location::File(p) => p.to_string_lossy().to_lowercase(),
                Location::Url(u) => u.to_lowercase(),
            }),
            Reorder::Reverse => self.playlist.reverse(),
            Reorder::Randomize => self.playlist.randomize(seed()),
        }
        self.playlist_changed();
    }

    pub fn save_playlist(&self, path: &Path) -> std::io::Result<()> {
        let format = PlaylistFormat::from_path(path).unwrap_or(PlaylistFormat::M3u);
        let text = format.write(self.playlist.entries().iter().map(|e| &e.track));
        std::fs::write(path, text)
    }
}

fn estimate_kbps(path: &Path, duration: Duration) -> Option<u32> {
    let bytes = std::fs::metadata(path).ok()?.len();
    let secs = duration.as_secs_f64();
    (secs > 0.5).then(|| (bytes as f64 * 8.0 / secs / 1000.0).round() as u32)
}

pub fn seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

/// Adds a file, a folder (recursively) or a playlist file to the playlist.
pub fn add_path(playlist: &mut Playlist, arg: &str) {
    let path = match Location::parse(arg, None) {
        Location::File(path) => path,
        url @ Location::Url(_) => {
            playlist.push(Track::new(url));
            return;
        }
    };
    if path.is_dir() {
        let mut files = Vec::new();
        collect_audio_files(&path, &mut files);
        files.sort();
        for file in files {
            playlist.push(Track::new(Location::File(file)));
        }
    } else if let Some(format) = PlaylistFormat::from_path(&path) {
        let text = match std::fs::read(&path) {
            Ok(bytes) => decode_text(&bytes),
            Err(e) => {
                eprintln!("cannot read {}: {e}", path.display());
                return;
            }
        };
        let base = path.parent().unwrap_or(Path::new("."));
        for track in format.parse(&text, base) {
            playlist.push(track);
        }
    } else if path.is_file() {
        playlist.push(Track::new(Location::File(path)));
    } else {
        eprintln!("not found: {}", path.display());
    }
}

fn collect_audio_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_audio_files(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| SUPPORTED_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        {
            out.push(path);
        }
    }
}
