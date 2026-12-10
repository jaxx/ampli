//! Connects the skinned main window to the playback session.

use std::path::PathBuf;

use ampli_audio::PlayState;
use ampli_core::{RepeatMode, format_time};
use ampli_ui::{Action, Controller, Transport, View};

use crate::session::{Notice, Session};

pub struct Gui {
    session: Session,
}

impl Gui {
    pub fn new(session: Session) -> Self {
        Gui { session }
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
            equalizer_open: false,
            playlist_open: false,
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
            Action::Eject => eprintln!("drop files or folders on the window to play them"),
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
            // Equalizer and playlist windows arrive in phase 3.
            Action::ToggleEqualizer | Action::TogglePlaylist => {}
            Action::Close
            | Action::Minimize
            | Action::ToggleShade
            | Action::ToggleDoubleSize
            | Action::DragWindow => {}
        }
    }

    fn open(&mut self, paths: Vec<PathBuf>) {
        self.session.replace_and_play(&paths);
    }
}
