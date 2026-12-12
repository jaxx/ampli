//! Pure player logic for ampli: playlist model, playlist file formats, equalizer settings and
//! lyrics.
//!
//! This crate does no I/O so it can be unit-tested in isolation.

mod eq;
mod eq_preset;
mod lyrics;
mod lyrics_sync;
mod playlist;
mod playlist_file;

pub use eq::{EQ_BANDS_HZ, EQ_MAX_DB, EqSettings};
pub use eq_preset::{EqPreset, EqfError, builtin_presets, parse_eqf, write_eqf};
pub use lyrics::{LyricLine, Lyrics};
pub use lyrics_sync::{Heard, LyricsAligner, SongStart};
pub use playlist::{Advance, Entry, EntryId, Location, Origin, Playlist, RepeatMode, Track};
pub use playlist_file::{PlaylistFormat, decode_text, parse_m3u, parse_pls, write_m3u, write_pls};

/// The ampli version, taken from the workspace manifest.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Formats a duration as `m:ss`, or `h:mm:ss` from one hour up.
pub fn format_time(d: std::time::Duration) -> String {
    let secs = d.as_secs();
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn format_time_short_and_long() {
        assert_eq!(format_time(Duration::from_secs(5)), "0:05");
        assert_eq!(format_time(Duration::from_secs(125)), "2:05");
        assert_eq!(format_time(Duration::from_secs(3725)), "1:02:05");
    }
}
