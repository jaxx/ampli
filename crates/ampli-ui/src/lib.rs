//! Skinned windows for ampli: the main window (rendering, hit-testing, input) and the native
//! window that hosts it.

pub mod main_window;
mod window;

pub use main_window::{Action, MainWindow, Transport, View};
pub use window::{Controller, UiError, run};
