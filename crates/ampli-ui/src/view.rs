//! What the application shows (the [`View`]) and what the user asks for (an [`Action`]).

use std::rc::Rc;
use std::time::Duration;

use ampli_core::{EntryId, EqSettings};

/// Playback state as the UI shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Transport {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// One playlist line.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistRow {
    pub id: EntryId,
    pub title: String,
    pub duration: Option<Duration>,
}

/// The playlist as displayed. `rows` is shared so building a [`View`] each frame is cheap:
/// the application only rebuilds it when the playlist changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlaylistView {
    pub rows: Rc<[PlaylistRow]>,
    /// The entry that is playing (or would play next).
    pub current: Option<EntryId>,
}

/// Everything the windows display, provided by the application each frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub transport: Transport,
    pub position: Duration,
    pub duration: Option<Duration>,
    /// Marquee text, e.g. "3. Artist - Title (3:45)".
    pub title: String,
    pub kbps: Option<u32>,
    pub khz: Option<u32>,
    pub channels: Option<usize>,
    /// 0.0 ..= 1.0
    pub volume: f32,
    /// -1.0 (left) ..= 1.0 (right)
    pub balance: f32,
    pub shuffle: bool,
    pub repeat: bool,
    pub eq: EqSettings,
    pub eq_auto: bool,
    pub playlist: PlaylistView,
}

/// Popup menus. Their items come from [`crate::Controller::menu`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    /// The main window's options button.
    Options,
    EqPresets,
    PlaylistSort,
    PlaylistRemoveMisc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Title,
    FileName,
    Path,
}

/// What a user interaction asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    // Playback.
    Previous,
    Play,
    Pause,
    Stop,
    Next,
    /// Open files and play them.
    Eject,
    /// Seek to a fraction (0.0 ..= 1.0) of the track.
    Seek(f32),
    /// Seek relative to the current position, in seconds.
    SeekBy(f32),
    SetVolume(f32),
    VolumeBy(f32),
    SetBalance(f32),
    ToggleShuffle,
    ToggleRepeat,

    // Equalizer.
    SetEqBand(usize, f32),
    SetPreamp(f32),
    ToggleEqEnabled,
    ToggleEqAuto,
    /// Index into the preset list the controller put in the presets menu.
    ApplyPreset(usize),
    ImportPresets,
    ExportPreset,

    // Playlist.
    PlayEntry(EntryId),
    RemoveEntries(Vec<EntryId>),
    /// Keep only these entries.
    CropEntries(Vec<EntryId>),
    ClearPlaylist,
    RemoveMissing,
    RemoveDuplicates,
    /// Move entries by a number of rows.
    MoveEntries(Vec<EntryId>, isize),
    AddFiles,
    AddFolder,
    AddUrl,
    Sort(SortKey),
    ReversePlaylist,
    RandomizePlaylist,
    FileInfo(Vec<EntryId>),
    NewPlaylist,
    SavePlaylist,
    LoadPlaylist,

    // Skins.
    LoadSkin,
    BuiltinSkin,

    // Handled by the windowing layer itself:
    Close,
    Minimize,
    /// Toggle windowshade mode of the window the action came from.
    ToggleShade,
    ToggleDoubleSize,
    ToggleEqualizer,
    TogglePlaylist,
    /// Start moving the window the action came from (with docking).
    DragWindow,
    /// Start resizing the window the action came from.
    ResizeWindow,
    OpenMenu(MenuKind),
}

/// A pointer event in skin pixels, with what a list needs to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pointer {
    pub x: i32,
    pub y: i32,
    /// 2 for the second press of a double click.
    pub clicks: u8,
    pub ctrl: bool,
    pub shift: bool,
}

impl Pointer {
    pub fn at(x: i32, y: i32) -> Self {
        Pointer {
            x,
            y,
            clicks: 1,
            ..Default::default()
        }
    }
}

/// Keys a window may handle itself (lists, mostly).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Delete,
    SelectAll,
}

/// A window model: rendering and input in skin pixels, independent of the window system.
pub trait Pane {
    /// Size in skin pixels.
    fn size(&self) -> (i32, i32);
    fn set_focused(&mut self, focused: bool);
    /// Advances animations.
    fn tick(&mut self, _dt: Duration) {}
    fn pointer_down(&mut self, p: Pointer, view: &View) -> Option<Action>;
    fn pointer_move(&mut self, p: Pointer, view: &View) -> Option<Action>;
    fn pointer_up(&mut self, p: Pointer, view: &View) -> Option<Action>;
    /// Mouse wheel, in lines (positive = away from the user).
    fn wheel(&mut self, lines: f32, _view: &View) -> Option<Action> {
        Some(Action::VolumeBy(lines * 0.02))
    }
    /// A key the window may handle; `None` lets the global shortcuts have it.
    fn key(&mut self, _key: Key, _shift: bool, _view: &View) -> Option<Option<Action>> {
        None
    }
    fn render(&self, skin: &ampli_skin::Skin, view: &View, canvas: &mut ampli_skin::Bitmap);
}
