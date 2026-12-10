//! Console hookup for Windows release builds.
//!
//! Release builds use the GUI subsystem (see `main.rs`), so they start with no
//! console and anything printed is lost. These functions connect one when it
//! is useful. They do nothing when output is redirected to a file or pipe,
//! when not on Windows, and in debug builds (which already have a console).

/// Prints to the terminal ampli was launched from, if any, so `--help`,
/// startup errors and skin warnings show up there. The shell has usually
/// already printed its prompt again, so this output appears after it.
pub fn attach_to_parent() {
    #[cfg(windows)]
    imp::attach_to_parent();
}

/// Lets go of the launching terminal before the player window opens.
/// Otherwise closing that terminal, or pressing Ctrl+C in it, would also
/// close the player.
pub fn detach() {
    #[cfg(windows)]
    imp::detach();
}

/// Opens a console window of ampli's own for `--cli`. The launching terminal
/// cannot be shared, because the shell keeps reading the same keystrokes.
pub fn open_for_cli() {
    #[cfg(windows)]
    imp::open_for_cli();
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, FreeConsole, GetStdHandle,
        STD_OUTPUT_HANDLE,
    };

    /// Whether stdout had no handle at startup, i.e. it was not redirected
    /// and the process had no console of its own.
    static UNREDIRECTED: AtomicBool = AtomicBool::new(false);

    pub fn attach_to_parent() {
        // SAFETY: GetStdHandle takes a constant and has no preconditions.
        let stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if stdout.is_null() {
            UNREDIRECTED.store(true, Ordering::Relaxed);
            // SAFETY: plain FFI call with no pointers. It fails harmlessly when
            // there is no parent console, e.g. when launched from Explorer.
            unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        }
    }

    pub fn detach() {
        if UNREDIRECTED.load(Ordering::Relaxed) {
            // SAFETY: plain FFI call; it fails harmlessly with no console.
            unsafe { FreeConsole() };
        }
    }

    pub fn open_for_cli() {
        if UNREDIRECTED.load(Ordering::Relaxed) {
            // SAFETY: plain FFI calls with no pointers. AllocConsole sets the
            // standard handles to the new console, and std looks them up on
            // every read and write.
            unsafe {
                FreeConsole();
                AllocConsole();
            }
        }
    }
}
