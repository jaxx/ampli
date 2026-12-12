//! Connects the skinned windows to the playback session: builds the [`View`], carries out
//! actions, and asks the user for files through native dialogs.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ampli_audio::{PlayState, ReplayGain, ReplayGainMode, SUPPORTED_EXTENSIONS};
use ampli_core::{
    EqPreset, Location, Origin, RepeatMode, builtin_presets, format_time, parse_eqf, write_eqf,
};
use ampli_ui::{
    Action, Controller, GainMode, MenuItem, MenuKind, PlaylistRow, PlaylistView, Preferences,
    SortKey, Transport, View,
};
use ampli_vis::{Analyzer, VisFrame};

use crate::archive::Archive;
use crate::autosync::{self, AutoSync};
use crate::browser::{Browser, Outcome, Source};
use crate::caster::Caster;
use crate::delayed::{Delayed, Moment};
use crate::discord::{Activity, DiscordStatus};
use crate::downloads::Downloads;
use crate::lyrics::LyricsFinder;
use crate::media::{MediaCommand, MediaKeys, MediaState};
use crate::podcasts::Podcasts;
use crate::progress::Progress;
use crate::radio::RadioBrowser;
use crate::session::{Notice, Reorder, Session};
use crate::update::{self, Updates};

/// How long a message replaces the title in the main window.
const MESSAGE_TIME: Duration = Duration::from_secs(5);
/// Cached answers from online services older than this are deleted at start.
const CACHE_LIFETIME: Duration = Duration::from_secs(30 * 24 * 3600);

pub struct Gui {
    pub session: Session,
    pub eq_auto: bool,
    /// Built-in presets, then any imported ones.
    pub presets: Vec<EqPreset>,
    /// Presets imported by the user, saved between runs.
    pub imported: Vec<EqPreset>,
    rows: Rc<[PlaylistRow]>,
    rows_revision: Option<u64>,
    pub prefs: Preferences,
    /// Where the skins menu looks for skins.
    skins_dir: Option<PathBuf>,
    analyzer: Analyzer,
    played: Vec<f32>,
    last_frame: Instant,
    /// A message shown instead of the title for a few seconds.
    message: Option<(String, Instant)>,
    /// The main window, for system media controls (Windows needs it).
    window: Option<*mut c_void>,
    media: Option<MediaKeys>,
    /// The Discord status, while switched on.
    discord: Option<DiscordStatus>,
    /// Where podcast episodes were left.
    pub progress: Progress,
    /// The Podcasts tab's source, for importing and exporting subscriptions.
    podcasts: Arc<Podcasts>,
    browser: Browser,
    lyrics: LyricsFinder,
    /// Syncing radio lyrics by listening.
    autosync: AutoSync,
    /// Looking for, downloading and holding a new version.
    updates: Updates,
    /// Close ampli (to install an update).
    quit: bool,
    /// "Cast to": devices and the cast session.
    caster: Caster,
    /// What is shown while casting, held back to when it is heard.
    delayed: Delayed,
    /// The position last shown (what is heard, while casting).
    shown_position: Duration,
}

/// The HTTP client for online services, caching in the config folder's `cache` folder.
fn online_client(config_dir: Option<&Path>) -> ampli_net::Client {
    let cache = config_dir.map(|d| ampli_net::Cache::new(d.join("cache")));
    if let Some(cache) = cache.clone() {
        // Old answers are cleaned up in the background.
        std::thread::spawn(move || cache.prune(CACHE_LIFETIME));
    }
    ampli_net::Client::new(cache)
}

/// The browser's tabs.
fn online_sources(config_dir: Option<&Path>, podcasts: &Arc<Podcasts>) -> Vec<Arc<dyn Source>> {
    let favorites = config_dir.map(|d| d.join("radio-favorites.m3u8"));
    vec![
        Arc::new(RadioBrowser::new(favorites)),
        Arc::clone(podcasts) as Arc<dyn Source>,
        Arc::new(Archive::default()),
    ]
}

const PLAYLIST_EXTENSIONS: [&str; 3] = ["m3u", "m3u8", "pls"];

impl Gui {
    pub fn new(
        mut session: Session,
        eq_auto: bool,
        imported: Vec<EqPreset>,
        prefs: Preferences,
        config_dir: Option<&Path>,
    ) -> Self {
        let rate = session.player.output_format().0;
        // One client: the online switch in the preferences covers both.
        let client = online_client(config_dir);
        let progress = Progress::load(config_dir.map(|d| d.join("podcast-progress.txt")));
        session.set_progress(progress.clone());
        // Downloaded episodes; those heard to the end go now, while none is playing.
        let downloads = Downloads::new(config_dir.map(|d| d.join("podcasts")));
        downloads.prune(&progress);
        session.set_downloads(downloads.clone());
        let podcasts = Arc::new(
            Podcasts::new(
                config_dir.map(|d| d.join("podcasts.opml")),
                progress.clone(),
            )
            .with_downloads(downloads),
        );
        let mut gui = Gui {
            session,
            eq_auto,
            presets: Vec::new(),
            imported,
            rows: Rc::from(Vec::new()),
            rows_revision: None,
            prefs,
            skins_dir: config_dir.map(|d| d.join("skins")),
            analyzer: Analyzer::new(rate),
            played: Vec::new(),
            last_frame: Instant::now(),
            message: None,
            window: None,
            media: None,
            discord: None,
            updates: Updates::new(client.clone(), config_dir),
            quit: false,
            browser: Browser::new(client.clone(), online_sources(config_dir, &podcasts)),
            podcasts,
            progress,
            autosync: AutoSync::new(client.clone(), config_dir),
            lyrics: LyricsFinder::new(client, config_dir),
            caster: Caster::default(),
            delayed: Delayed::new(rate),
            shown_position: Duration::ZERO,
        };
        gui.rebuild_presets();
        gui.apply_prefs();
        gui
    }

    /// Hands the audio preferences to the player and starts or stops the media controls.
    fn apply_prefs(&mut self) {
        let p = self.prefs;
        let player = &self.session.player;
        player.set_crossfade(Duration::from_secs(u64::from(p.crossfade_secs)));
        player.set_replay_gain(ReplayGain {
            mode: match p.replay_gain {
                GainMode::Off => ReplayGainMode::Off,
                GainMode::Track => ReplayGainMode::Track,
                GainMode::Album => ReplayGainMode::Album,
            },
            preamp_db: f32::from(p.replay_gain_preamp_db),
        });
        self.browser.client().set_online(p.online_services);
        match (p.system_media_controls, self.media.is_some()) {
            (true, false) if self.window.is_some() || !cfg!(windows) => {
                match MediaKeys::new(self.window) {
                    Ok(media) => self.media = Some(media),
                    Err(e) => {
                        eprintln!("system media controls unavailable: {e}");
                        self.prefs.system_media_controls = false;
                    }
                }
            }
            (false, true) => self.media = None,
            _ => {}
        }
        // Offline mode sends nothing anywhere, Discord included.
        match (
            p.discord_status && p.online_services,
            self.discord.is_some(),
        ) {
            (true, false) => match DiscordStatus::new() {
                Ok(discord) => self.discord = Some(discord),
                Err(e) => {
                    self.show_message(format!("Discord status unavailable: {e}"));
                    self.prefs.discord_status = false;
                }
            },
            (false, true) => self.discord = None,
            _ => {}
        }
    }

    fn show_message(&mut self, message: String) {
        eprintln!("{message}");
        self.message = Some((message, Instant::now()));
    }

    fn media_command(&mut self, command: MediaCommand) {
        let s = &mut self.session;
        match command {
            MediaCommand::Play => s.play(),
            MediaCommand::Pause => {
                if s.player.status().state == PlayState::Playing {
                    s.toggle_pause();
                }
            }
            MediaCommand::Toggle => {
                if s.toggle_pause().is_none() {
                    s.play();
                }
            }
            MediaCommand::Stop => s.stop(),
            MediaCommand::Next => {
                s.next();
            }
            MediaCommand::Previous => s.previous(),
            MediaCommand::SeekBy(seconds) => s.seek_by(seconds),
            MediaCommand::SeekTo(position) => s.player.seek(position),
            MediaCommand::Volume(v) => s.set_volume(v),
            MediaCommand::Open(uri) => {
                if uri.starts_with("http://") || uri.starts_with("https://") {
                    s.add_url(&uri, true);
                } else {
                    s.replace_and_play(&[PathBuf::from(uri)]);
                }
            }
        }
    }

    /// The update to install once ampli has saved everything and closed.
    pub fn take_update(&mut self) -> Option<update::Ready> {
        self.updates.take_ready()
    }

    fn about(&self) {
        let text = format!(
            "ampli {}\n\nA music player for classic skins.\n\nLicensed under MIT OR Apache-2.0.\n\
             Not affiliated with Winamp or Llama Group.",
            ampli_core::VERSION
        );
        show_info("About ampli", text);
    }

    fn open_skins_folder(&mut self) {
        let Some(dir) = self.skins_dir.clone() else {
            return;
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.show_message(format!("cannot create {}: {e}", dir.display()));
            return;
        }
        if let Err(e) = crate::open_externally(&dir) {
            self.show_message(format!("cannot open {}: {e}", dir.display()));
        }
    }

    fn rebuild_presets(&mut self) {
        self.presets = builtin_presets();
        self.presets.extend(self.imported.iter().cloned());
    }

    fn rows(&mut self) -> Rc<[PlaylistRow]> {
        let revision = self.session.revision();
        if self.rows_revision != Some(revision) {
            self.rows = self
                .session
                .playlist
                .entries()
                .iter()
                .map(|e| PlaylistRow {
                    id: e.id,
                    title: e.track.display_title(),
                    duration: e.track.duration,
                })
                .collect();
            self.rows_revision = Some(revision);
        }
        Rc::clone(&self.rows)
    }

    fn update_eq(&mut self, change: impl FnOnce(&mut ampli_core::EqSettings)) {
        let mut eq = self.session.player.eq();
        change(&mut eq);
        self.session.player.set_eq(eq.clamped());
    }

    fn audio_dialog(title: &str) -> rfd::FileDialog {
        let mut all: Vec<&str> = SUPPORTED_EXTENSIONS.to_vec();
        all.extend(PLAYLIST_EXTENSIONS);
        rfd::FileDialog::new()
            .set_title(title)
            .add_filter("Audio and playlists", &all)
            .add_filter("All files", &["*"])
    }

    fn file_info(&self, ids: &[ampli_core::EntryId]) {
        let Some(entry) = ids.first().and_then(|&id| self.session.playlist.get(id)) else {
            return;
        };
        let t = &entry.track;
        let location = match &t.location {
            Location::File(p) => p.display().to_string(),
            Location::Url(u) => u.clone(),
        };
        let mut text = format!("{}\n\n{location}", t.display_title());
        if let Some(artist) = &t.artist {
            text.push_str(&format!("\nArtist: {artist}"));
        }
        if let Some(album) = &t.album {
            text.push_str(&format!("\nAlbum: {album}"));
        }
        if let Some(d) = t.duration {
            text.push_str(&format!("\nLength: {}", format_time(d)));
        }
        match &t.origin {
            Some(Origin::Radio { .. }) => text.push_str("\nFrom: Radio Browser"),
            Some(Origin::Podcast { feed, .. }) => text.push_str(&format!("\nPodcast feed: {feed}")),
            Some(Origin::Archive { item }) => {
                text.push_str(&format!(
                    "\nFrom: Internet Archive (https://archive.org/details/{item})"
                ));
                if let Some(license) = Archive::cached_license(self.browser.client(), item) {
                    text.push_str(&format!("\nLicense: {license}"));
                }
            }
            None => {}
        }
        if let Location::File(p) = &t.location
            && let Ok(meta) = std::fs::metadata(p)
        {
            text.push_str(&format!(
                "\nSize: {:.1} MB",
                meta.len() as f64 / 1_048_576.0
            ));
        }
        show_info("File info", text);
    }

    /// Adds the subscriptions of another podcast app's OPML file.
    fn import_podcasts(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Import podcast subscriptions")
            .add_filter("OPML", &["opml", "xml"])
            .pick_file()
        else {
            return;
        };
        let result = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| self.podcasts.import(&text).map_err(|e| e.to_string()));
        let message = match result {
            Ok(0) => "No new podcasts in that file".to_owned(),
            Ok(1) => "Added 1 podcast".to_owned(),
            Ok(n) => format!("Added {n} podcasts"),
            Err(e) => format!("Cannot import {}: {e}", path.display()),
        };
        self.browser.refresh(&message);
    }

    /// Saves the subscriptions as OPML, for another podcast app.
    fn export_podcasts(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Export podcast subscriptions")
            .add_filter("OPML", &["opml"])
            .set_file_name("ampli-podcasts.opml")
            .save_file()
        else {
            return;
        };
        if let Err(e) = crate::settings::write_atomically(&path, self.podcasts.export().as_bytes())
        {
            self.notify(format!("cannot save {}: {e}", path.display()));
        }
    }

    fn import_presets(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Import equalizer presets")
            .add_filter("Equalizer presets", &["eqf", "q1"])
            .pick_file()
        else {
            return;
        };
        match std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| parse_eqf(&bytes).map_err(|e| e.to_string()))
        {
            Ok(presets) if presets.is_empty() => {
                self.notify(format!("no presets in {}", path.display()))
            }
            Ok(presets) => {
                // The first imported preset takes effect right away.
                if let Some(first) = presets.first() {
                    self.update_eq(|eq| first.apply(eq));
                }
                for p in presets {
                    self.imported.retain(|q| q.name != p.name);
                    self.imported.push(p);
                }
                self.rebuild_presets();
            }
            Err(e) => self.notify(format!("cannot import {}: {e}", path.display())),
        }
    }

    fn export_preset(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Save equalizer preset")
            .add_filter("Equalizer presets", &["eqf"])
            .set_file_name("preset.eqf")
            .save_file()
        else {
            return;
        };
        let eq = self.session.player.eq();
        let preset = EqPreset {
            name: path
                .file_stem()
                .map_or_else(|| "preset".into(), |s| s.to_string_lossy().into_owned()),
            preamp_db: eq.preamp_db,
            bands_db: eq.bands_db,
        };
        if let Err(e) = std::fs::write(&path, write_eqf(&[preset])) {
            self.notify(format!("cannot save {}: {e}", path.display()));
        }
    }

    fn browser_outcome(&mut self, outcome: Option<Outcome>) {
        match outcome {
            Some(Outcome::Play(tracks)) => self.session.add_tracks(tracks, true),
            Some(Outcome::Add(tracks)) => {
                let what = match tracks.len() {
                    1 => "1 entry".to_owned(),
                    n => format!("{n} entries"),
                };
                self.session.add_tracks(tracks, false);
                self.show_message(format!("Added {what} to the playlist"));
            }
            None => {}
        }
    }

    fn save_playlist(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Save playlist")
            .add_filter("M3U playlist", &["m3u8", "m3u"])
            .add_filter("PLS playlist", &["pls"])
            .set_file_name("playlist.m3u8")
            .save_file()
        else {
            return;
        };
        if let Err(e) = self.session.save_playlist(&path) {
            self.notify(format!("cannot save {}: {e}", path.display()));
        }
    }
}

impl Controller for Gui {
    fn view(&mut self) -> View {
        for notice in self.session.poll() {
            match notice {
                Notice::Failed { title, error } => {
                    self.show_message(format!("Cannot play {title}: {error}"));
                }
                Notice::NothingPlayable => {
                    self.show_message("Nothing in the playlist can be played".into());
                }
                Notice::Output(error) => self.show_message(format!("Audio output: {error}")),
                Notice::NowPlaying(status) => {
                    // Online sources count their listeners (Radio Browser "clicks").
                    if let Some(entry) = status.track.and_then(|id| self.session.playlist.get(id)) {
                        self.browser.played(&entry.track);
                    }
                }
                Notice::Stopped | Notice::StreamTitle(_) => {}
            }
        }
        self.updates
            .tick(self.prefs.check_updates && self.prefs.online_services);
        for notice in self.updates.poll() {
            match notice {
                update::Notice::Message(message) => self.show_message(message),
                update::Notice::Quit => self.quit = true,
            }
        }
        if let Some(message) = self.caster.tick(&self.session.player) {
            self.show_message(message);
        }
        let commands = self.media.as_ref().map(MediaKeys::poll).unwrap_or_default();
        for command in commands {
            self.media_command(command);
        }
        for outcome in self.browser.poll() {
            self.browser_outcome(Some(outcome));
        }
        let browser = self.browser.view();
        let rows = self.rows();
        let session = &self.session;
        let mut status = session.player.status();
        self.played.clear();
        session.player.take_played_samples(&mut self.played);
        // Casting: what is shown follows what the device plays, some seconds later.
        match self.caster.delay() {
            Some(delay) if status.state != PlayState::Stopped => {
                let now = Moment {
                    track: status.track,
                    position: status.position,
                };
                self.delayed.push(&self.played, now);
                self.played.clear();
                if let Some(heard) = self.delayed.heard(delay, &mut self.played) {
                    status.track = heard.track;
                    status.position = heard.position;
                }
            }
            _ => self.delayed.clear(),
        }
        self.shown_position = status.position;
        let transport = match status.state {
            PlayState::Playing => Transport::Playing,
            PlayState::Paused => Transport::Paused,
            PlayState::Stopped => Transport::Stopped,
        };
        // Show the audible track, or the selected one when stopped.
        let entry_id = status.track.or_else(|| session.playlist.current_id());
        self.lyrics.poll();
        self.lyrics.update(
            entry_id
                .and_then(|id| session.playlist.get(id))
                .map(|e| &e.track),
            status.position,
        );
        self.lyrics.set_auto_sync(self.prefs.auto_sync_lyrics);
        // Auto-sync listens to what is heard (on the device, while casting).
        let heard = self.autosync.tick(autosync::Frame {
            enabled: self.prefs.auto_sync_lyrics,
            online: self.prefs.online_services,
            target: self.lyrics.sync_target(),
            played: &self.played,
            rate: self.analyzer.sample_rate(),
            position: status.position,
        });
        if let Some((key, start)) = heard.heard {
            self.lyrics.heard_start(&key, start);
        }
        self.lyrics.set_listening(heard.listening);
        if let Some(message) = heard.message {
            eprintln!("{message}");
            self.message = Some((message, Instant::now()));
        }
        if heard.disable {
            self.prefs.auto_sync_lyrics = false;
        }
        let mut title = match entry_id.and_then(|id| session.playlist.get(id).map(|e| (id, e))) {
            Some((id, entry)) => {
                let number = session.playlist.index_of(id).map_or(0, |i| i + 1);
                let duration = entry
                    .track
                    .duration
                    .map(|d| format!(" ({})", format_time(d)));
                format!(
                    "{number}. {}{}",
                    entry.track.display_title(),
                    duration.unwrap_or_default()
                )
            }
            None => format!("ampli {}", ampli_core::VERSION),
        };
        let track_title = title.clone();
        if transport == Transport::Stopped
            && session.is_starting()
            && entry_id.is_some_and(|id| session.is_stream(id))
        {
            title = format!("Connecting... {title}");
        }
        if let Some((message, since)) = &self.message
            && since.elapsed() < MESSAGE_TIME
        {
            title = message.clone();
        }
        let info = status.info.as_deref();

        // Visualizer.
        let now = Instant::now();
        let dt = now - self.last_frame;
        self.last_frame = now;
        let vis = if transport == Transport::Stopped {
            self.analyzer.clear();
            VisFrame::default()
        } else {
            self.analyzer.push(&self.played);
            self.analyzer.update(dt, &self.prefs.vis)
        };
        if let Some(media) = &mut self.media {
            let state = match transport {
                Transport::Stopped => MediaState::Stopped,
                Transport::Playing => MediaState::Playing,
                Transport::Paused => MediaState::Paused,
            };
            media.update(&track_title, info.and_then(|i| i.duration), state);
        }
        // Podcast episodes remember where they were left.
        if transport == Transport::Playing
            && let Some(entry) = status.track.and_then(|id| session.playlist.get(id))
        {
            let length = info.and_then(|i| i.duration).or(entry.track.duration);
            self.progress
                .listened(&entry.track, status.position, length);
        }
        if let Some(discord) = &mut self.discord {
            let entry = entry_id
                .filter(|_| transport != Transport::Stopped)
                .and_then(|id| session.playlist.get(id));
            discord.update(entry.map(|entry| {
                Activity::new(
                    &entry.track,
                    status.position,
                    info.and_then(|i| i.duration).or(entry.track.duration),
                    transport == Transport::Paused,
                    std::time::SystemTime::now(),
                    self.browser.about(&entry.track),
                )
            }));
        }
        View {
            transport,
            position: status.position,
            duration: info.and_then(|i| i.duration),
            title,
            kbps: session.kbps(),
            khz: info.map(|i| (i.sample_rate + 500) / 1000),
            channels: info.map(|i| i.channels),
            volume: session.volume(),
            balance: session.player.balance(),
            shuffle: session.playlist.shuffle(),
            repeat: session.playlist.repeat() != RepeatMode::Off,
            eq: session.player.eq(),
            eq_auto: self.eq_auto,
            playlist: PlaylistView {
                rows,
                current: entry_id,
            },
            prefs: self.prefs,
            vis,
            media_keys_handled: self.media.is_some(),
            browser,
            lyrics: self.lyrics.view(),
        }
    }

    fn handle(&mut self, action: Action) {
        let s = &mut self.session;
        match action {
            Action::Previous => s.previous(),
            Action::Play => s.play(),
            Action::Pause => {
                s.toggle_pause();
            }
            Action::Stop => s.stop(),
            Action::Next => {
                s.next();
            }
            Action::Eject => {
                if let Some(paths) = Self::audio_dialog("Open").pick_files() {
                    self.session.replace_and_play(&paths);
                }
            }
            Action::Seek(fraction) => s.seek_fraction(fraction),
            Action::SeekBy(seconds) => s.seek_by(seconds),
            Action::SetVolume(v) => s.set_volume(v),
            Action::VolumeBy(dv) => s.set_volume(s.volume() + dv),
            Action::SetBalance(b) => s.player.set_balance(b),
            Action::ToggleShuffle => {
                s.toggle_shuffle();
            }
            Action::ToggleRepeat => {
                let next = if s.playlist.repeat() == RepeatMode::Off {
                    RepeatMode::All
                } else {
                    RepeatMode::Off
                };
                s.set_repeat(next);
            }

            Action::SetEqBand(band, db) => self.update_eq(|eq| eq.bands_db[band.min(9)] = db),
            Action::SetPreamp(db) => self.update_eq(|eq| eq.preamp_db = db),
            Action::ToggleEqEnabled => self.update_eq(|eq| eq.enabled = !eq.enabled),
            // Stored and shown; per-track presets are not implemented yet.
            Action::ToggleEqAuto => self.eq_auto = !self.eq_auto,
            Action::ApplyPreset(i) => {
                if let Some(preset) = self.presets.get(i).cloned() {
                    self.update_eq(|eq| preset.apply(eq));
                }
            }
            Action::ImportPresets => self.import_presets(),
            Action::ExportPreset => self.export_preset(),

            Action::PlayEntry(id) => s.play_entry(id),
            Action::RemoveEntries(ids) => s.remove(&ids),
            Action::CropEntries(ids) => s.crop(&ids),
            Action::ClearPlaylist | Action::NewPlaylist => s.clear(),
            Action::RemoveMissing => {
                s.remove_missing();
            }
            Action::RemoveDuplicates => {
                s.remove_duplicates();
            }
            Action::MoveEntries(ids, delta) => s.move_entries(&ids, delta),
            Action::AddFiles => {
                if let Some(paths) = Self::audio_dialog("Add files").pick_files() {
                    self.session.enqueue(&paths);
                }
            }
            Action::AddFolder => {
                if let Some(dir) = rfd::FileDialog::new().set_title("Add folder").pick_folder() {
                    self.session.enqueue(&[dir]);
                }
            }
            Action::UrlEntered { url, play } => self.session.add_url(&url, play),
            Action::Sort(key) => s.reorder(match key {
                SortKey::Title => Reorder::Title,
                SortKey::FileName => Reorder::FileName,
                SortKey::Path => Reorder::Path,
            }),
            Action::ReversePlaylist => s.reorder(Reorder::Reverse),
            Action::RandomizePlaylist => s.reorder(Reorder::Randomize),
            Action::FileInfo(ids) => self.file_info(&ids),
            Action::SavePlaylist => self.save_playlist(),
            Action::LoadPlaylist => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Load playlist")
                    .add_filter("Playlists", &PLAYLIST_EXTENSIONS)
                    .pick_file()
                {
                    self.session.replace(&[path]);
                }
            }

            Action::SetPreferences(prefs) => {
                self.prefs = prefs;
                self.apply_prefs();
            }
            Action::About => self.about(),
            Action::OpenSkinsFolder => self.open_skins_folder(),

            Action::BrowserSource(i) => self.browser.select(i),
            Action::BrowserSearch(query) => self.browser.search(&query),
            Action::BrowserOpen(row) => {
                let outcome = self.browser.open(row);
                self.browser_outcome(outcome);
            }
            Action::BrowserPlay(rows) => {
                let outcome = self.browser.take(&rows, true);
                self.browser_outcome(outcome);
            }
            Action::BrowserAdd(rows) => {
                let outcome = self.browser.take(&rows, false);
                self.browser_outcome(outcome);
            }
            Action::BrowserBack => self.browser.back(),
            Action::BrowserCommand { row, command } => self.browser.command(row, &command),
            Action::CastTo(index) => {
                let message = self.caster.cast_to(index, &self.session.player);
                self.show_message(message);
            }
            Action::StopCasting => {
                if let Some(name) = self.caster.stop(&self.session.player) {
                    self.show_message(format!("Stopped casting to {name}"));
                }
            }
            Action::FindCastDevices => self.caster.search(),
            Action::CheckForUpdates => self.updates.check(true),
            Action::BrowserListCommand(command) => match command.as_str() {
                "import-opml" => self.import_podcasts(),
                "export-opml" => self.export_podcasts(),
                _ => {}
            },
            Action::LyricsOffset(delta) => self.lyrics.adjust_offset(delta),
            Action::LyricsResetOffset => self.lyrics.adjust_offset(0),
            Action::LyricsSearchAgain => self.lyrics.search_again(),
            Action::LyricsSyncLine(line) => {
                // The line is clicked when heard: the position shown, not the player's.
                self.lyrics.sync_line(line, self.shown_position);
            }

            // Window actions are handled by the UI.
            Action::LoadSkin
            | Action::SelectSkin(_)
            | Action::AddUrl
            | Action::OpenUrlPrompt { .. }
            | Action::ShowPreferences
            | Action::CloseDialog
            | Action::Close
            | Action::Minimize
            | Action::ToggleShade
            | Action::ToggleDoubleSize
            | Action::ToggleEqualizer
            | Action::TogglePlaylist
            | Action::ToggleBrowser
            | Action::ToggleLyrics
            | Action::DragWindow
            | Action::ResizeWindow
            | Action::OpenMenu(_) => {}
        }
    }

    fn open(&mut self, paths: Vec<PathBuf>) {
        self.session.replace_and_play(&paths);
    }

    fn enqueue(&mut self, paths: Vec<PathBuf>) {
        self.session.enqueue(&paths);
    }

    fn menu(&mut self, kind: MenuKind) -> Vec<MenuItem> {
        match kind {
            MenuKind::Cast => self.caster.menu(),
            MenuKind::EqPresets => {
                let current = self.session.player.eq();
                let builtin = builtin_presets().len();
                let mut items: Vec<MenuItem> = Vec::new();
                for (i, p) in self.presets.iter().enumerate() {
                    if i == builtin {
                        items.push(MenuItem::Separator);
                    }
                    let active = p.bands_db == current.bands_db && p.preamp_db == current.preamp_db;
                    items.push(MenuItem::checked(&p.name, Action::ApplyPreset(i), active));
                }
                items.extend([
                    MenuItem::Separator,
                    MenuItem::new("Import presets (.eqf)...", Action::ImportPresets),
                    MenuItem::new("Save current as .eqf...", Action::ExportPreset),
                ]);
                items
            }
            MenuKind::PlaylistSort => vec![
                MenuItem::new("Sort by title", Action::Sort(SortKey::Title)),
                MenuItem::new("Sort by file name", Action::Sort(SortKey::FileName)),
                MenuItem::new("Sort by path", Action::Sort(SortKey::Path)),
                MenuItem::Separator,
                MenuItem::new("Reverse list", Action::ReversePlaylist),
                MenuItem::new("Randomize list", Action::RandomizePlaylist),
            ],
            MenuKind::PlaylistRemoveMisc => vec![
                MenuItem::new("Remove missing files", Action::RemoveMissing),
                MenuItem::new("Remove duplicates", Action::RemoveDuplicates),
            ],
            MenuKind::Options
            | MenuKind::Context
            | MenuKind::Visualizer
            | MenuKind::PlaylistItems
            | MenuKind::BrowserItems
            | MenuKind::Lyrics
            | MenuKind::Skins => Vec::new(),
        }
    }

    fn skins(&mut self) -> Vec<PathBuf> {
        let Some(dir) = &self.skins_dir else {
            return Vec::new();
        };
        let mut skins: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("wsz") || e.eq_ignore_ascii_case("zip"))
            })
            .collect();
        skins.sort_by_key(|p| p.to_string_lossy().to_lowercase());
        skins
    }

    fn main_window_created(&mut self, window: &dyn ampli_ui::raw_window_handle::HasWindowHandle) {
        self.window = crate::media::native_handle(window);
        self.apply_prefs();
    }

    fn wants_to_quit(&mut self) -> bool {
        self.quit
    }

    fn notify(&mut self, message: String) {
        self.show_message(message);
    }

    fn lyrics_shown(&mut self, open: bool) {
        self.lyrics.set_active(open);
    }

    fn browser_shown(&mut self) {
        self.browser.shown();
    }

    fn browser_commands(&mut self, rows: &[usize]) -> Vec<MenuItem> {
        let mut items: Vec<MenuItem> = match rows.first() {
            Some(&row) => self
                .browser
                .commands(rows)
                .into_iter()
                .map(|c| MenuItem::new(c.label, Action::BrowserCommand { row, command: c.id }))
                .collect(),
            None => Vec::new(),
        };
        // Subscriptions to and from other podcast apps.
        if self.browser.active_source() == Some(self.podcasts.name()) {
            if !items.is_empty() {
                items.push(MenuItem::Separator);
            }
            items.extend([
                MenuItem::new(
                    "Import subscriptions (OPML)...",
                    Action::BrowserListCommand("import-opml".into()),
                ),
                MenuItem::new(
                    "Export subscriptions (OPML)...",
                    Action::BrowserListCommand("export-opml".into()),
                ),
            ]);
        }
        items
    }

    fn choose_skin(&mut self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("Load skin")
            .add_filter("Skins", &["wsz", "zip"])
            .pick_file()
    }
}

/// Shows a message box. On Windows and Linux it gets a thread of its own: open on the windows'
/// thread, it would stop them (they freeze, and the mouse events of that time arrive all at
/// once when it closes) and could hide behind them. macOS wants dialogs on the main thread.
fn show_info(title: &'static str, text: String) {
    let show = move || {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(text)
            .set_level(rfd::MessageLevel::Info)
            .show();
    };
    if cfg!(target_os = "macos") {
        show();
    } else if let Err(e) = std::thread::Builder::new()
        .name("dialog".into())
        .spawn(show)
    {
        eprintln!("cannot show {title}: {e}");
    }
}

/// Reads presets saved by an earlier run.
pub fn load_imported_presets(dir: &Path) -> Vec<EqPreset> {
    std::fs::read(dir.join("presets.eqf"))
        .ok()
        .and_then(|bytes| parse_eqf(&bytes).ok())
        .unwrap_or_default()
}
