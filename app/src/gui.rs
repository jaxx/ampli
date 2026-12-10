//! Connects the skinned windows to the playback session: builds the [`View`], carries out
//! actions, and asks the user for files through native dialogs.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use ampli_audio::{PlayState, SUPPORTED_EXTENSIONS};
use ampli_core::{
    EqPreset, Location, RepeatMode, builtin_presets, format_time, parse_eqf, write_eqf,
};
use ampli_ui::{
    Action, Controller, MenuItem, MenuKind, PlaylistRow, PlaylistView, SortKey, Transport, View,
};

use crate::session::{Notice, Reorder, Session};

pub struct Gui {
    pub session: Session,
    pub eq_auto: bool,
    /// Built-in presets, then any imported ones.
    pub presets: Vec<EqPreset>,
    /// Presets imported by the user, saved between runs.
    pub imported: Vec<EqPreset>,
    rows: Rc<[PlaylistRow]>,
    rows_revision: Option<u64>,
}

const PLAYLIST_EXTENSIONS: [&str; 3] = ["m3u", "m3u8", "pls"];

impl Gui {
    pub fn new(session: Session, eq_auto: bool, imported: Vec<EqPreset>) -> Self {
        let mut gui = Gui {
            session,
            eq_auto,
            presets: Vec::new(),
            imported,
            rows: Rc::from(Vec::new()),
            rows_revision: None,
        };
        gui.rebuild_presets();
        gui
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
        if let Some(d) = t.duration {
            text.push_str(&format!("\nLength: {}", format_time(d)));
        }
        if let Location::File(p) = &t.location
            && let Ok(meta) = std::fs::metadata(p)
        {
            text.push_str(&format!(
                "\nSize: {:.1} MB",
                meta.len() as f64 / 1_048_576.0
            ));
        }
        rfd::MessageDialog::new()
            .set_title("File info")
            .set_description(text)
            .set_level(rfd::MessageLevel::Info)
            .show();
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
                Notice::Failed { title, error } => eprintln!("cannot play {title}: {error}"),
                Notice::NothingPlayable => eprintln!("nothing in the playlist can be played"),
                Notice::Output(error) => eprintln!("audio output: {error}"),
                Notice::NowPlaying(_) | Notice::Stopped => {}
            }
        }
        let rows = self.rows();
        let session = &self.session;
        let status = session.player.status();
        let transport = match status.state {
            PlayState::Playing => Transport::Playing,
            PlayState::Paused => Transport::Paused,
            PlayState::Stopped => Transport::Stopped,
        };
        // Show the audible track, or the selected one when stopped.
        let entry_id = status.track.or_else(|| session.playlist.current_id());
        let title = match entry_id.and_then(|id| session.playlist.get(id).map(|e| (id, e))) {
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
        let info = status.info.as_deref();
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
            Action::AddUrl => {
                self.notify("Internet streams arrive in a later version.".into());
            }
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

            // Window actions are handled by the UI.
            Action::LoadSkin
            | Action::BuiltinSkin
            | Action::Close
            | Action::Minimize
            | Action::ToggleShade
            | Action::ToggleDoubleSize
            | Action::ToggleEqualizer
            | Action::TogglePlaylist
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
            MenuKind::Options => Vec::new(),
        }
    }

    fn choose_skin(&mut self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("Load skin")
            .add_filter("Skins", &["wsz", "zip"])
            .pick_file()
    }
}

/// Reads presets saved by an earlier run.
pub fn load_imported_presets(dir: &Path) -> Vec<EqPreset> {
    std::fs::read(dir.join("presets.eqf"))
        .ok()
        .and_then(|bytes| parse_eqf(&bytes).ok())
        .unwrap_or_default()
}
