//! Skinned windows for ampli: the main, equalizer and playlist windows (rendering,
//! hit-testing, input), the browser, the lyrics window, popup menus, dialogs, docking, and the
//! native windows
//! that host them.

pub mod browser_window;
mod dialog;
mod dock;
pub mod eq_window;
pub mod lyrics_window;
pub mod main_window;
mod menu;
pub mod playlist_window;
mod render;
mod system_pointer;
mod view;
mod window;

pub use browser_window::BrowserWindow;
pub use dialog::{PrefsWindow, PromptWindow};
pub use eq_window::EqWindow;
pub use lyrics_window::LyricsWindow;
pub use main_window::MainWindow;
pub use menu::{Menu, MenuItem};
pub use playlist_window::PlaylistWindow;
pub use view::{
    Action, BrowserRow, BrowserView, GainMode, Key, LyricsView, MenuKind, Pane, PlaylistRow,
    PlaylistView, Pointer, Preferences, SortKey, Transport, View,
};
pub use window::{Controller, Layout, UiError, run};
/// For [`Controller::main_window_created`].
pub use winit::raw_window_handle;
