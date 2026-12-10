use thiserror::Error;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("cannot decode: {0}")]
    Decode(#[from] symphonia::core::errors::Error),
    #[error("the file has no playable audio track")]
    NoAudioTrack,
    #[error("no audio output device available")]
    NoOutputDevice,
    #[error("audio output error: {0}")]
    Output(#[from] cpal::Error),
    #[error("unsupported output sample format {0}")]
    UnsupportedSampleFormat(cpal::SampleFormat),
    #[error("resampler error: {0}")]
    Resampler(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("the stream ended before any audio arrived")]
    EmptyStream,
}
