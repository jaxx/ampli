//! Audio pipeline for ampli: decode thread, DSP chain (resampling, EQ), lock-free ring buffer
//! and the real-time output callback.

mod decoder;
mod eq;
mod error;
mod output;
mod player;
mod resample;

pub use decoder::{ChunkSpec, Decoder, TrackInfo, probe};
pub use eq::Equalizer;
pub use error::AudioError;
pub use player::{Event, PlayState, Player, QueuedTrack, Status};
pub use resample::StreamResampler;

/// File extensions the decoder is expected to handle.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "mp3", "mp2", "mp1", "flac", "ogg", "oga", "opus", "wav", "wave", "aif", "aiff", "aifc", "caf",
    "m4a", "m4b", "mp4", "aac", "alac", "mka", "mkv", "webm",
];
