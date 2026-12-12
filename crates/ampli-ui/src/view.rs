//! What the application shows (the [`View`]) and what the user asks for (an [`Action`]).

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use ampli_core::{EntryId, EqSettings, LyricLine};
use ampli_vis::{VisFrame, VisSettings};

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

/// How ReplayGain is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GainMode {
    #[default]
    Off,
    Track,
    Album,
}

/// User preferences. The application stores them; the windows show and change them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preferences {
    /// Crossfade between tracks in seconds; 0 is off.
    pub crossfade_secs: u8,
    pub replay_gain: GainMode,
    /// Added to tagged ReplayGain values.
    pub replay_gain_preamp_db: i8,
    pub always_on_top: bool,
    pub snap_windows: bool,
    /// Play/pause/next from the keyboard's media keys and the system's media overlay, also
    /// while another application has the focus.
    pub system_media_controls: bool,
    /// Online services (station directories, podcast search, lyrics lookups). Off is
    /// "offline mode": nothing is fetched except streams the user plays.
    pub online_services: bool,
    /// Show what is playing as the Discord status. Off by default: it tells others what the
    /// user listens to. Needs online services on.
    pub discord_status: bool,
    /// Look for a new ampli once a day (needs online services on). On by default: the check
    /// sends nothing but the request itself.
    pub check_updates: bool,
    /// Sync radio lyrics by listening to the singing, with a speech model run on this
    /// computer. Off by default: switching it on downloads the model (290 MB).
    pub auto_sync_lyrics: bool,
    pub vis: VisSettings,
}

impl Default for Preferences {
    fn default() -> Self {
        Preferences {
            crossfade_secs: 0,
            replay_gain: GainMode::Off,
            replay_gain_preamp_db: 0,
            always_on_top: false,
            snap_windows: true,
            system_media_controls: true,
            online_services: true,
            discord_status: false,
            check_updates: true,
            auto_sync_lyrics: false,
            vis: VisSettings::default(),
        }
    }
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
    pub prefs: Preferences,
    /// The visualizer, ready to draw.
    pub vis: VisFrame,
    /// The system media controls are active, so media keys reach the application through
    /// them: the windows ignore media keys of their own.
    pub media_keys_handled: bool,
    pub browser: BrowserView,
    pub lyrics: LyricsView,
}

/// One line of the browser's result list.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BrowserRow {
    pub title: String,
    /// Shown dimmed on the right, e.g. "128k MP3 - Germany".
    pub detail: String,
    /// Opening the row lists what it contains (a podcast, an Archive item) rather than
    /// playing it.
    pub folder: bool,
}

/// What the browser window shows. Rows are addressed by their index; `revision` changes
/// whenever the list is replaced, so the window can reset its selection and scrolling.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BrowserView {
    /// Names of the sources, one tab each. Empty when there is nothing to browse.
    pub sources: Rc<[String]>,
    pub source: usize,
    /// What the list shows, e.g. "Top stations" or "Search: jazz".
    pub heading: String,
    pub rows: Rc<[BrowserRow]>,
    pub revision: u64,
    /// A request is running.
    pub busy: bool,
    /// The last result or error, for the status line.
    pub status: String,
    /// Shown in the empty search field, e.g. "Station name or genre".
    pub hint: String,
    pub can_go_back: bool,
}

/// What the lyrics window shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LyricsView {
    /// The lyrics, with the offset already applied to synced times. Empty while searching
    /// or when there are none.
    pub lines: Rc<[LyricLine]>,
    /// Changes whenever `lines` are replaced (another song, or another offset).
    pub revision: u64,
    /// The song, e.g. "Artist - Title".
    pub title: String,
    /// Where the lyrics came from, or why there are none ("Searching...", "No lyrics found").
    pub status: String,
    /// The offset applied to the lines, in milliseconds; positive shows them later.
    pub offset_ms: i32,
}

impl LyricsView {
    /// Whether the lines have times to follow.
    pub fn synced(&self) -> bool {
        self.lines.first().is_some_and(|l| l.time.is_some())
    }
}

/// Popup menus. Their items come from [`crate::Controller::menu`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    /// The main window's options button.
    Options,
    EqPresets,
    PlaylistSort,
    PlaylistRemoveMisc,
    /// Right click on a window.
    Context,
    /// Right click on the visualizer.
    Visualizer,
    /// Right click on playlist entries.
    PlaylistItems,
    /// Skins found in the skins folder.
    Skins,
    /// Right click on browser results.
    BrowserItems,
    /// Right click on the lyrics window.
    Lyrics,
    /// Devices to cast to (from the controller).
    Cast,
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
    /// A skin file, or `None` for the built-in skin.
    SelectSkin(Option<PathBuf>),
    OpenSkinsFolder,

    // Application.
    SetPreferences(Preferences),
    /// The text of the URL box, to add (or play, with `play`).
    UrlEntered {
        url: String,
        play: bool,
    },
    About,
    /// "Check for updates...": look for a newer ampli now.
    CheckForUpdates,

    // Browser (rows are indices into `BrowserView::rows`).
    /// Show another source's tab.
    BrowserSource(usize),
    /// Search the current source; an empty query shows its start page.
    BrowserSearch(String),
    /// Open a folder row, or play a playable one.
    BrowserOpen(usize),
    /// Add rows to the playlist and play the first.
    BrowserPlay(Vec<usize>),
    /// Append rows to the playlist.
    BrowserAdd(Vec<usize>),
    /// Back to the list before the last opened folder.
    BrowserBack,
    /// A source's own command on a row (e.g. "add to favorites"), from
    /// [`crate::Controller::browser_commands`].
    BrowserCommand {
        row: usize,
        command: String,
    },
    // Casting.
    /// Plays on the cast device with this index in the Cast menu.
    CastTo(usize),
    StopCasting,
    /// Looks for cast devices again.
    FindCastDevices,

    /// A command for the shown list as a whole (e.g. importing podcasts), from
    /// [`crate::Controller::browser_commands`] with no rows.
    BrowserListCommand(String),

    // Lyrics.
    /// Moves the lyrics of the playing song by this many milliseconds (positive: later).
    LyricsOffset(i32),
    LyricsResetOffset,
    /// A stream's line (an index into `LyricsView::lines`) is being sung now: sync the lyrics
    /// to it.
    LyricsSyncLine(usize),
    /// Looks the lyrics up again, bypassing what was found or cached before.
    LyricsSearchAgain,

    // Handled by the windowing layer itself:
    Close,
    Minimize,
    /// Toggle windowshade mode of the window the action came from.
    ToggleShade,
    ToggleDoubleSize,
    ToggleEqualizer,
    TogglePlaylist,
    ToggleBrowser,
    ToggleLyrics,
    /// Start moving the window the action came from (with docking).
    DragWindow,
    /// Start resizing the window the action came from.
    ResizeWindow,
    OpenMenu(MenuKind),
    /// Ask for an internet stream address.
    OpenUrlPrompt {
        play: bool,
    },
    ShowPreferences,
    /// Close a dialog window (preferences, URL box).
    CloseDialog,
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
    Left,
    Right,
    Backspace,
    Escape,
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
    /// Whether typed characters go to the window (it has a text field) instead of the
    /// keyboard shortcuts.
    fn takes_text(&self) -> bool {
        false
    }
    /// Typed text (dialogs with a text field).
    fn text(&mut self, _text: &str) -> Option<Action> {
        None
    }
    /// Right button pressed.
    fn context_menu(&mut self, _p: Pointer, _view: &View) -> Option<Action> {
        Some(Action::OpenMenu(MenuKind::Context))
    }
    fn render(&self, skin: &ampli_skin::Skin, view: &View, canvas: &mut ampli_skin::Bitmap);
}
