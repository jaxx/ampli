//! File decoding with symphonia: probing, tags, packet decoding and seeking.

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, StandardTag};
use symphonia::core::units::{Time, TimeBase, Timestamp};

use crate::AudioError;

/// What is known about a track once it has been opened.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<Duration>,
    pub sample_rate: u32,
    pub channels: usize,
    /// Nominal bitrate, when the source says (internet streams do).
    pub bitrate_kbps: Option<u32>,
    pub replay_gain: ReplayGainTags,
}

/// ReplayGain values from the track's tags.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ReplayGainTags {
    pub track_gain_db: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub album_peak: Option<f32>,
}

impl TrackInfo {
    /// "Artist - Title", or just the title, or `None` if the file has no title tag.
    pub fn display_title(&self) -> Option<String> {
        match (&self.artist, &self.title) {
            (Some(artist), Some(title)) => Some(format!("{artist} - {title}")),
            (None, Some(title)) => Some(title.clone()),
            _ => None,
        }
    }
}

/// Format of the most recently decoded chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkSpec {
    pub sample_rate: u32,
    pub channels: usize,
}

/// An open audio file producing interleaved `f32` chunks.
pub struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    info: TrackInfo,
}

impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoder")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    pub fn open(path: &Path) -> Result<Self, AudioError> {
        let file = File::open(path)?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        Self::from_source(mss, &hint)
    }

    /// Opens any source; `hint` helps the format probe (file extension or MIME type).
    pub fn from_source(mss: MediaSourceStream<'static>, hint: &Hint) -> Result<Self, AudioError> {
        let mut format = symphonia::default::get_probe().probe(
            hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or(AudioError::NoAudioTrack)?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or(AudioError::NoAudioTrack)?
            .clone();
        let track_id = track.id;
        let time_base = track.time_base;
        let sample_rate = params.sample_rate.unwrap_or(0);
        let duration = match (track.num_frames, sample_rate) {
            (Some(frames), rate) if rate > 0 => {
                Some(Duration::from_secs_f64(frames as f64 / f64::from(rate)))
            }
            _ => track
                .duration
                .zip(time_base)
                .and_then(|(d, tb)| tb.calc_time(Timestamp::new(d.get() as i64)))
                .map(time_to_duration),
        };
        let channels = params.channels.as_ref().map_or(0, |c| c.count());
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())?;

        let mut info = TrackInfo {
            duration,
            sample_rate,
            channels,
            ..Default::default()
        };
        read_tags(format.as_mut(), &mut info);
        Ok(Decoder {
            format,
            decoder,
            track_id,
            time_base,
            info,
        })
    }

    pub fn info(&self) -> &TrackInfo {
        &self.info
    }

    /// Decodes the next packet into `out` (cleared first) as interleaved `f32`.
    ///
    /// Returns `Ok(None)` at the end of the stream. Corrupt packets are skipped.
    pub fn next_chunk(&mut self, out: &mut Vec<f32>) -> Result<Option<ChunkSpec>, AudioError> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(None),
                // A truncated file usually ends with an I/O error: treat it as the end.
                Err(SymError::IoError(_)) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let buffer = match self.decoder.decode(&packet) {
                Ok(buffer) => buffer,
                Err(SymError::DecodeError(_) | SymError::IoError(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            let spec = ChunkSpec {
                sample_rate: buffer.spec().rate(),
                channels: buffer.spec().channels().count(),
            };
            out.clear();
            out.resize(buffer.samples_interleaved(), 0.0);
            buffer.copy_to_slice_interleaved(&mut out[..]);
            return Ok(Some(spec));
        }
    }

    /// Seeks to roughly `to` (the nearest packet boundary) and returns where it landed.
    pub fn seek(&mut self, to: Duration) -> Result<Duration, AudioError> {
        let time = Time::try_from_secs_f64(to.as_secs_f64()).unwrap_or(Time::from_nanos(0));
        let seeked = self.format.seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time,
                track_id: Some(self.track_id),
            },
        )?;
        self.decoder.reset();
        Ok(self
            .time_base
            .and_then(|tb| tb.calc_time(seeked.actual_ts))
            .map_or(to, time_to_duration))
    }
}

fn time_to_duration(t: Time) -> Duration {
    Duration::from_secs_f64(t.as_secs_f64().max(0.0))
}

fn read_tags(format: &mut dyn FormatReader, info: &mut TrackInfo) {
    let mut metadata = format.metadata();
    let Some(revision) = metadata.skip_to_latest() else {
        return;
    };
    let per_track = revision.per_track.iter().flat_map(|t| &t.metadata.tags);
    for tag in revision.media.tags.iter().chain(per_track) {
        let (slot, value) = match &tag.std {
            Some(StandardTag::TrackTitle(v)) => (&mut info.title, v),
            Some(StandardTag::Artist(v)) => (&mut info.artist, v),
            Some(StandardTag::Album(v)) => (&mut info.album, v),
            Some(StandardTag::ReplayGainTrackGain(v)) => {
                set_number(&mut info.replay_gain.track_gain_db, v);
                continue;
            }
            Some(StandardTag::ReplayGainTrackPeak(v)) => {
                set_number(&mut info.replay_gain.track_peak, v);
                continue;
            }
            Some(StandardTag::ReplayGainAlbumGain(v)) => {
                set_number(&mut info.replay_gain.album_gain_db, v);
                continue;
            }
            Some(StandardTag::ReplayGainAlbumPeak(v)) => {
                set_number(&mut info.replay_gain.album_peak, v);
                continue;
            }
            _ => continue,
        };
        if slot.is_none() && !value.trim().is_empty() {
            *slot = Some(value.trim().to_owned());
        }
    }
}

/// Parses tag values like "-6.48 dB" or "0.988". Keeps the first valid value.
fn set_number(slot: &mut Option<f32>, text: &str) {
    if slot.is_none() {
        *slot = parse_gain(text);
    }
}

fn parse_gain(text: &str) -> Option<f32> {
    let number = text.trim();
    let number = number
        .strip_suffix("dB")
        .or_else(|| number.strip_suffix("db"))
        .or_else(|| number.strip_suffix("DB"))
        .unwrap_or(number)
        .trim();
    let number = number.strip_prefix('+').unwrap_or(number);
    number.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// Opens a file only to read its tags and duration.
pub fn probe(path: &Path) -> Result<TrackInfo, AudioError> {
    Decoder::open(path).map(|d| d.info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_tags_parse_leniently() {
        assert_eq!(parse_gain("-6.48 dB"), Some(-6.48));
        assert_eq!(parse_gain(" +1.5 dB "), Some(1.5));
        assert_eq!(parse_gain("0.988"), Some(0.988));
        assert_eq!(parse_gain("loud"), None);
        assert_eq!(parse_gain("NaN"), None);
    }
}
