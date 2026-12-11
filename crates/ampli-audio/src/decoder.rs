//! File decoding with symphonia: probing, tags, packet decoding and seeking.

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, RawValue, StandardTag};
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
    /// Lyrics from the tags: LRC text when they are synced (an ID3 `SYLT` frame, or a lyrics
    /// tag holding LRC), plain text otherwise.
    pub lyrics: Option<String>,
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
    let mut synced = None;
    for tag in revision.media.tags.iter().chain(per_track) {
        if tag.raw.key == "SYLT"
            && synced.is_none()
            && let RawValue::Binary(data) = &tag.raw.value
        {
            synced = sylt_to_lrc(data);
            continue;
        }
        let (slot, value) = match &tag.std {
            Some(StandardTag::TrackTitle(v)) => (&mut info.title, v),
            Some(StandardTag::Artist(v)) => (&mut info.artist, v),
            Some(StandardTag::Album(v)) => (&mut info.album, v),
            Some(StandardTag::Lyrics(v)) => (&mut info.lyrics, v),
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
    // Synced lyrics win over plain ones.
    if synced.is_some() {
        info.lyrics = synced;
    }
}

/// Turns an ID3 `SYLT` (synchronised lyrics) frame into LRC text. Only frames timed in
/// milliseconds are used; MPEG-frame times would need the frame rate.
///
/// Layout: encoding (1 byte), language (3), time format (1; 2 = milliseconds), content
/// type (1), a descriptor string, then repeated text strings each followed by a 32-bit
/// big-endian time. Strings end with a 0 byte, or two for UTF-16.
fn sylt_to_lrc(data: &[u8]) -> Option<String> {
    let (&encoding, rest) = data.split_first()?;
    let rest = rest.get(3..)?;
    let (&time_format, rest) = rest.split_first()?;
    let rest = rest.get(1..)?;
    if time_format != 2 || encoding > 3 {
        return None;
    }
    let wide = encoding == 1 || encoding == 2;
    // UTF-16 strings after the first may skip the byte order mark and rely on the first.
    let big = std::cell::Cell::new(encoding == 2);
    // Splits one terminated string off the front.
    let take = |bytes: &[u8]| -> Option<(String, usize)> {
        let (end, skip) = if wide {
            let end = bytes.as_chunks::<2>().0.iter().position(|c| *c == [0, 0])? * 2;
            (end, 2)
        } else {
            (bytes.iter().position(|&b| b == 0)?, 1)
        };
        Some((decode_id3_text(&bytes[..end], encoding, &big), end + skip))
    };
    let (_, used) = take(rest)?;
    let mut rest = &rest[used..];
    let mut lines = Vec::new();
    while !rest.is_empty() {
        let (text, used) = take(rest)?;
        let time = rest.get(used..used + 4)?;
        let ms = u32::from_be_bytes([time[0], time[1], time[2], time[3]]);
        rest = &rest[used + 4..];
        lines.push(ampli_core::LyricLine {
            time: Some(Duration::from_millis(ms.into())),
            // Some taggers start every line with a line break.
            text: text.trim().to_owned(),
        });
    }
    let lyrics = ampli_core::Lyrics { lines };
    (!lyrics.is_empty()).then(|| lyrics.to_lrc())
}

/// Text in one of ID3's encodings: 0 Latin-1, 1 UTF-16 with byte order mark, 2 UTF-16
/// big-endian, 3 UTF-8.
fn decode_id3_text(bytes: &[u8], encoding: u8, big_endian: &std::cell::Cell<bool>) -> String {
    match encoding {
        0 => bytes.iter().map(|&b| char::from(b)).collect(),
        1 | 2 => {
            let (mut big, mut bytes) = (big_endian.get(), bytes);
            match bytes {
                [0xFF, 0xFE, rest @ ..] => (big, bytes) = (false, rest),
                [0xFE, 0xFF, rest @ ..] => (big, bytes) = (true, rest),
                // No byte order mark: as the string before (encoding 1), or big-endian (2).
                _ => {}
            }
            big_endian.set(big);
            let units = bytes.as_chunks::<2>().0.iter().map(|&c| {
                if big {
                    u16::from_be_bytes(c)
                } else {
                    u16::from_le_bytes(c)
                }
            });
            char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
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

    /// A `SYLT` frame body: millisecond times, the given encoding and strings.
    fn sylt(encoding: u8, strings: &[(&[u8], u32)]) -> Vec<u8> {
        let end: &[u8] = if matches!(encoding, 1 | 2) {
            &[0, 0]
        } else {
            &[0]
        };
        let mut data = vec![encoding, b'e', b'n', b'g', 2, 1];
        data.extend_from_slice(end); // empty descriptor
        for (text, ms) in strings {
            data.extend_from_slice(text);
            data.extend_from_slice(end);
            data.extend_from_slice(&ms.to_be_bytes());
        }
        data
    }

    #[test]
    fn sylt_frames_become_lrc() {
        let latin = sylt(0, &[(b"\nHello", 1500), (b"W\xF6rld", 62_340)]);
        assert_eq!(
            sylt_to_lrc(&latin).unwrap(),
            "[00:01.50]Hello\n[01:02.34]Wörld\n"
        );
        // UTF-16 with a byte order mark on the first line only.
        let utf16 = |s: &str, bom: bool| {
            let mut b = if bom { vec![0xFF, 0xFE] } else { Vec::new() };
            b.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
            b
        };
        let (a, b) = (utf16("Ω one", true), utf16("two", false));
        let wide = sylt(1, &[(&a, 0), (&b, 2000)]);
        assert_eq!(
            sylt_to_lrc(&wide).unwrap(),
            "[00:00.00]Ω one\n[00:02.00]two\n"
        );
        // MPEG-frame times, and truncated frames, are not used.
        let mut frames = latin.clone();
        frames[4] = 1;
        assert_eq!(sylt_to_lrc(&frames), None);
        assert_eq!(sylt_to_lrc(&latin[..latin.len() - 2]), None);
    }

    #[test]
    fn gain_tags_parse_leniently() {
        assert_eq!(parse_gain("-6.48 dB"), Some(-6.48));
        assert_eq!(parse_gain(" +1.5 dB "), Some(1.5));
        assert_eq!(parse_gain("0.988"), Some(0.988));
        assert_eq!(parse_gain("loud"), None);
        assert_eq!(parse_gain("NaN"), None);
    }
}
