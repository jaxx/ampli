//! System media controls: the keyboard's media keys (also while another application has the
//! focus) and the operating system's "now playing" overlay. Windows SMTC, MPRIS on Linux and
//! the MediaPlayer framework on macOS, through souvlaki.

use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use ampli_ui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};

/// What the user asked for through the system controls.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaCommand {
    Play,
    Pause,
    Toggle,
    Stop,
    Next,
    Previous,
    SeekBy(f32),
    SeekTo(Duration),
    Volume(f32),
    Open(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaState {
    Stopped,
    Playing,
    Paused,
}

pub struct MediaKeys {
    controls: MediaControls,
    events: Receiver<MediaControlEvent>,
    shown: Option<(String, Option<Duration>)>,
    state: Option<MediaState>,
}

impl std::fmt::Debug for MediaKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaKeys").finish_non_exhaustive()
    }
}

/// The native handle souvlaki needs on Windows.
pub fn native_handle(window: &dyn HasWindowHandle) -> Option<*mut c_void> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut c_void),
        _ => None,
    }
}

impl MediaKeys {
    pub fn new(hwnd: Option<*mut c_void>) -> Result<Self, String> {
        if cfg!(windows) && hwnd.is_none() {
            return Err("no window handle".into());
        }
        let config = PlatformConfig {
            display_name: "ampli",
            dbus_name: "ampli",
            hwnd,
        };
        let mut controls = MediaControls::new(config).map_err(|e| format!("{e:?}"))?;
        let (tx, events) = mpsc::channel();
        controls
            .attach(move |event| {
                let _ = tx.send(event);
            })
            .map_err(|e| format!("{e:?}"))?;
        Ok(MediaKeys {
            controls,
            events,
            shown: None,
            state: None,
        })
    }

    /// Requests since the last call.
    pub fn poll(&self) -> Vec<MediaCommand> {
        use souvlaki::SeekDirection::{Backward, Forward};
        self.events
            .try_iter()
            .filter_map(|event| {
                Some(match event {
                    MediaControlEvent::Play => MediaCommand::Play,
                    MediaControlEvent::Pause => MediaCommand::Pause,
                    MediaControlEvent::Toggle => MediaCommand::Toggle,
                    MediaControlEvent::Stop => MediaCommand::Stop,
                    MediaControlEvent::Next => MediaCommand::Next,
                    MediaControlEvent::Previous => MediaCommand::Previous,
                    MediaControlEvent::Seek(Forward) => MediaCommand::SeekBy(5.0),
                    MediaControlEvent::Seek(Backward) => MediaCommand::SeekBy(-5.0),
                    MediaControlEvent::SeekBy(Forward, d) => MediaCommand::SeekBy(d.as_secs_f32()),
                    MediaControlEvent::SeekBy(Backward, d) => {
                        MediaCommand::SeekBy(-d.as_secs_f32())
                    }
                    MediaControlEvent::SetPosition(p) => MediaCommand::SeekTo(p.0),
                    MediaControlEvent::SetVolume(v) => MediaCommand::Volume(v as f32),
                    MediaControlEvent::OpenUri(uri) => MediaCommand::Open(uri),
                    _ => return None,
                })
            })
            .collect()
    }

    /// Tells the system what is playing. Only changes are sent.
    pub fn update(&mut self, title: &str, duration: Option<Duration>, state: MediaState) {
        let shown = (title.to_owned(), duration);
        if self.shown.as_ref() != Some(&shown) {
            let _ = self.controls.set_metadata(MediaMetadata {
                title: Some(title),
                duration,
                ..Default::default()
            });
            self.shown = Some(shown);
        }
        if self.state != Some(state) {
            let playback = match state {
                MediaState::Stopped => MediaPlayback::Stopped,
                MediaState::Playing => MediaPlayback::Playing { progress: None },
                MediaState::Paused => MediaPlayback::Paused { progress: None },
            };
            let _ = self.controls.set_playback(playback);
            self.state = Some(state);
        }
    }
}
