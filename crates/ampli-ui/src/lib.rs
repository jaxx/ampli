//! Skinned windows for ampli: the main, equalizer and playlist windows (rendering,
//! hit-testing, input), popup menus, docking, and the native windows that host them.

mod dock;
pub mod eq_window;
pub mod main_window;
mod menu;
pub mod playlist_window;
mod render;
mod view;
mod window;

pub use eq_window::EqWindow;
pub use main_window::MainWindow;
pub use menu::{Menu, MenuItem};
pub use playlist_window::PlaylistWindow;
pub use view::{
    Action, Key, MenuKind, Pane, PlaylistRow, PlaylistView, Pointer, SortKey, Transport, View,
};
pub use window::{Controller, Layout, UiError, run};
