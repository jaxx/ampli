//! Audio pipeline for ampli: decode thread, DSP chain (resampling, ReplayGain, crossfade, EQ),
//! internet streams, a lock-free ring buffer and the real-time output callback.

mod crossfade;
mod decoder;
mod eq;
mod error;
mod gain;
mod output;
mod player;
mod resample;
mod stream;

pub use decoder::{ChunkSpec, Decoder, ReplayGainTags, TrackInfo, probe};
pub use eq::Equalizer;
pub use error::AudioError;
pub use gain::{ReplayGain, ReplayGainMode};
pub use player::{CastFeed, Event, PlayState, Player, QueuedTrack, Status};
pub use resample::StreamResampler;

/// File extensions the decoder is expected to handle.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "mp3", "mp2", "mp1", "flac", "ogg", "oga", "opus", "wav", "wave", "aif", "aiff", "aifc", "caf",
    "m4a", "m4b", "mp4", "aac", "alac", "mka", "mkv", "webm",
];
