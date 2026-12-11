//! Internet radio: HTTP(S) streams with Shoutcast/Icecast ("ICY") metadata.
//!
//! A stream is connected, probed and decoded on its own thread, so a slow server never
//! blocks the engine. Decoded chunks arrive through a channel. The first few seconds are
//! collected before any of it is released, which gives the stream a cushion against network
//! hiccups.

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, TryRecvError};
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::{MediaSource, MediaSourceStream, ReadOnlySource};
use ureq::ResponseExt;

use crate::AudioError;
use crate::decoder::{ChunkSpec, Decoder, TrackInfo};

/// Audio collected before playback starts.
const PREBUFFER_SECONDS: f64 = 2.0;
/// Decoded chunks the channel holds (about half a minute of MP3).
const CHANNEL_CHUNKS: usize = 1024;
/// Largest playlist file (.pls/.m3u) fetched while resolving a stream address.
const MAX_PLAYLIST_BYTES: u64 = 256 * 1024;
/// How many playlist files may point to further playlist files.
const MAX_PLAYLIST_DEPTH: usize = 3;
/// Longest ICY metadata block is 255 × 16 bytes.
const ICY_BLOCK: usize = 16;

/// What the stream thread reports, in order.
#[derive(Debug)]
pub(crate) enum StreamMessage {
    /// Connected and decoding; the format is known.
    Started(TrackInfo),
    Chunk(ChunkSpec, Vec<f32>),
    /// The station announced a new title.
    Title(String),
    End,
    Failed(String),
    /// A seek was carried out: the audio that follows starts here.
    Seeked(Duration),
}

/// The engine's end of a stream.
#[derive(Debug)]
pub(crate) struct Stream {
    rx: Receiver<StreamMessage>,
    /// Seek requests for the thread.
    seeks: Sender<Duration>,
    /// Seeks asked for and not carried out yet: until then, what arrives is from before them.
    pending_seeks: usize,
    cancel: Arc<AtomicBool>,
    /// Messages collected while buffering.
    ready: VecDeque<StreamMessage>,
    buffering: bool,
    buffered_seconds: f64,
}

impl Stream {
    /// Starts connecting to `url` in the background.
    pub fn open(url: &str) -> Stream {
        let (tx, rx) = crossbeam_channel::bounded(CHANNEL_CHUNKS);
        let (seeks, seek_requests) = crossbeam_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = Arc::clone(&cancel);
        let url = url.to_owned();
        let spawned = thread::Builder::new()
            .name("ampli-stream".into())
            .spawn(move || {
                if let Err(e) = run(&url, &tx, &seek_requests, &thread_cancel)
                    && !thread_cancel.load(Ordering::Relaxed)
                {
                    let _ = tx.send(StreamMessage::Failed(e.to_string()));
                }
            });
        let mut stream = Stream {
            rx,
            seeks,
            pending_seeks: 0,
            cancel,
            ready: VecDeque::new(),
            buffering: true,
            buffered_seconds: 0.0,
        };
        if let Err(e) = spawned {
            stream
                .ready
                .push_back(StreamMessage::Failed(format!("cannot start a thread: {e}")));
            stream.buffering = false;
        }
        stream
    }

    /// Asks the thread to seek to `to` (a stream that turns out not to be seekable stays
    /// where it is). What was received before is dropped, and the stream buffers again;
    /// [`StreamMessage::Seeked`] says where the audio after it starts.
    pub fn seek(&mut self, to: Duration) {
        if self.seeks.send(to).is_ok() {
            self.pending_seeks += 1;
            self.ready
                .retain(|m| matches!(m, StreamMessage::Started(_) | StreamMessage::Failed(_)));
            self.buffering = true;
            self.buffered_seconds = 0.0;
        }
    }

    /// The next message, or `None` if there is nothing to do yet.
    pub fn poll(&mut self) -> Option<StreamMessage> {
        loop {
            if !self.buffering
                && let Some(message) = self.ready.pop_front()
            {
                return Some(message);
            }
            let message = match self.rx.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    // The thread ended without saying so; treat it as the end.
                    self.buffering = false;
                    if self.ready.is_empty() {
                        return Some(StreamMessage::End);
                    }
                    continue;
                }
            };
            if self.pending_seeks > 0 {
                match message {
                    StreamMessage::Seeked(_) => {
                        self.pending_seeks -= 1;
                        if self.pending_seeks > 0 {
                            continue;
                        }
                    }
                    // Still true after the seek.
                    StreamMessage::Started(_) | StreamMessage::Failed(_) => {}
                    // Audio and titles from before the seek.
                    _ => continue,
                }
            }
            if !self.buffering {
                return Some(message);
            }
            match &message {
                StreamMessage::Chunk(spec, samples)
                    if spec.channels > 0 && spec.sample_rate > 0 =>
                {
                    let frames = samples.len() / spec.channels;
                    self.buffered_seconds += frames as f64 / f64::from(spec.sample_rate);
                    if self.buffered_seconds >= PREBUFFER_SECONDS {
                        self.buffering = false;
                    }
                }
                StreamMessage::End | StreamMessage::Failed(_) => self.buffering = false,
                _ => {}
            }
            self.ready.push_back(message);
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // The thread notices on its next read or send.
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The stream thread: connect, probe, decode until the end or until cancelled.
fn run(
    url: &str,
    tx: &Sender<StreamMessage>,
    seeks: &Receiver<Duration>,
    cancel: &Arc<AtomicBool>,
) -> Result<(), AudioError> {
    let connection = connect(url, 0)?;
    let seekable = connection.length.is_some();
    let source: Box<dyn MediaSource> = match connection.length {
        // A file on a server that serves parts of it: read like a local file.
        Some(length) => Box::new(RangeSource::new(
            connection.url,
            length,
            connection.reader,
            Arc::clone(cancel),
        )),
        None => {
            let reader = CancellableReader {
                inner: connection.reader,
                cancel: Arc::clone(cancel),
            };
            let reader: Box<dyn Read + Send> = match connection.metaint {
                Some(interval) => Box::new(IcyReader::new(reader, interval, tx.clone())),
                None => Box::new(reader),
            };
            // symphonia wants a Sync source; the reader only ever lives on this thread.
            Box::new(ReadOnlySource::new(SyncReader(Mutex::new(reader))))
        }
    };
    let mss = MediaSourceStream::new(source, Default::default());
    let mut decoder = Decoder::from_source(mss, &connection.hint)?;
    let mut info = decoder.info().clone();
    info.title = connection.name.or(info.title);
    info.bitrate_kbps = connection.bitrate_kbps.or(info.bitrate_kbps);
    if !seekable {
        info.duration = None;
    }

    let mut started = false;
    let mut samples = Vec::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        // Only the latest of several seeks matters.
        if let Some(to) = seeks.try_iter().last() {
            let at = if seekable {
                match decoder.seek(to) {
                    Ok(at) => at,
                    // Past the end: the stream ends (the engine reads the closed channel as
                    // the end).
                    Err(_) => return Ok(()),
                }
            } else {
                Duration::ZERO
            };
            if tx.send(StreamMessage::Seeked(at)).is_err() {
                return Ok(());
            }
        }
        let message = match decoder.next_chunk(&mut samples)? {
            Some(spec) => {
                if !started {
                    started = true;
                    info.sample_rate = spec.sample_rate;
                    info.channels = spec.channels;
                    if tx.send(StreamMessage::Started(info.clone())).is_err() {
                        return Ok(());
                    }
                }
                StreamMessage::Chunk(spec, std::mem::take(&mut samples))
            }
            None if started => StreamMessage::End,
            None => return Err(AudioError::EmptyStream),
        };
        let end = matches!(message, StreamMessage::End);
        if tx.send(message).is_err() || end && !seekable {
            return Ok(());
        }
        // A file decoded to its end may still be sought back into (all of it is buffered
        // near the end): wait for that until the stream is dropped.
        if end {
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                match seeks.recv_timeout(Duration::from_millis(100)) {
                    Ok(to) => {
                        let to = seeks.try_iter().last().unwrap_or(to);
                        let Ok(at) = decoder.seek(to) else {
                            // Past the end: it stays ended.
                            if tx.send(StreamMessage::Seeked(to)).is_err()
                                || tx.send(StreamMessage::End).is_err()
                            {
                                return Ok(());
                            }
                            continue;
                        };
                        if tx.send(StreamMessage::Seeked(at)).is_err() {
                            return Ok(());
                        }
                        break;
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return Ok(()),
                }
            }
        }
    }
}

/// An open HTTP response carrying audio.
struct Connection {
    reader: Box<dyn Read + Send>,
    /// Where the audio came from, after redirects.
    url: String,
    /// The file's length, when the server serves parts of it (so it can seek).
    length: Option<u64>,
    hint: Hint,
    /// Bytes of audio between ICY metadata blocks.
    metaint: Option<usize>,
    name: Option<String>,
    bitrate_kbps: Option<u32>,
}

fn connect(url: &str, depth: usize) -> Result<Connection, AudioError> {
    let network = |e: ureq::Error| AudioError::Network(e.to_string());
    let response = ampli_net::agent()
        .get(url)
        .header("Icy-MetaData", "1")
        .call()
        .map_err(network)?;
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let content_type = header("content-type")
        .map(|t| {
            t.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default();

    if let Some(format) = playlist_format(&content_type, url) {
        if depth >= MAX_PLAYLIST_DEPTH {
            return Err(AudioError::Network("too many nested playlists".into()));
        }
        let text = response
            .into_body()
            .with_config()
            .limit(MAX_PLAYLIST_BYTES)
            .lossy_utf8(true)
            .read_to_string()
            .map_err(network)?;
        let target = format
            .parse(&text, std::path::Path::new(""))
            .into_iter()
            .find_map(|t| match t.location {
                ampli_core::Location::Url(u) => Some(u),
                ampli_core::Location::File(_) => None,
            })
            .ok_or_else(|| AudioError::Network("the playlist has no stream address".into()))?;
        return connect(&target, depth + 1);
    }

    let mut hint = Hint::new();
    if let Some(ext) = extension_for(&content_type).or_else(|| url_extension(url)) {
        hint.with_extension(ext);
    }
    if !content_type.is_empty() {
        hint.mime_type(&content_type);
    }
    let metaint = header("icy-metaint")
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0);
    let name = header("icy-name");
    let bitrate_kbps =
        header("icy-br").and_then(|v| v.split(',').next().and_then(|n| n.trim().parse().ok()));
    // A file rather than a live stream: no ICY metadata, a known length, and parts served.
    let length = header("content-length")
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&n| n > 0 && metaint.is_none())
        .filter(|_| header("accept-ranges").is_some_and(|v| v.eq_ignore_ascii_case("bytes")));
    let final_url = response.get_uri().to_string();
    Ok(Connection {
        reader: Box::new(response.into_body().into_reader()),
        url: final_url,
        length,
        hint,
        metaint,
        name,
        bitrate_kbps,
    })
}

/// A playlist file instead of audio: `.pls` or `.m3u` (but not HLS, which is unsupported).
fn playlist_format(content_type: &str, url: &str) -> Option<ampli_core::PlaylistFormat> {
    use ampli_core::PlaylistFormat;
    match content_type {
        "audio/x-scpls" | "audio/scpls" => return Some(PlaylistFormat::Pls),
        "audio/x-mpegurl" | "audio/mpegurl" => return Some(PlaylistFormat::M3u),
        "application/vnd.apple.mpegurl" | "application/x-mpegurl" => return None,
        _ => {}
    }
    if content_type.starts_with("audio/") || content_type == "application/ogg" {
        return None;
    }
    match url_extension(url) {
        Some("pls") => Some(PlaylistFormat::Pls),
        Some("m3u") => Some(PlaylistFormat::M3u),
        _ => None,
    }
}

fn extension_for(content_type: &str) -> Option<&'static str> {
    Some(match content_type {
        "audio/mpeg" | "audio/mp3" | "audio/mpeg3" => "mp3",
        "audio/aac" | "audio/aacp" | "audio/x-aac" => "aac",
        "audio/ogg" | "application/ogg" | "audio/vorbis" => "ogg",
        "audio/opus" => "opus",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        _ => return None,
    })
}

/// The lowercase extension of the URL's path, if it is a short alphanumeric one.
fn url_extension(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next()?;
    let last = path.rsplit('/').next()?;
    let (_, ext) = last.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    ["mp3", "aac", "ogg", "opus", "flac", "wav", "pls", "m3u"]
        .into_iter()
        .find(|&known| known == ext)
}

/// Stops reading as soon as the stream is cancelled.
struct CancellableReader {
    inner: Box<dyn Read + Send>,
    cancel: Arc<AtomicBool>,
}

impl Read for CancellableReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("stopped"));
        }
        self.inner.read(buf)
    }
}

/// A file on a web server, read like a local one: a seek opens the file again from there
/// with an HTTP `Range` request. Lives on the stream thread, so waiting never holds up the
/// engine.
///
/// Each request costs a connection (most of a second to a far server), and decoders jump
/// around while they look at a file: Ogg's reads the last page for the length and goes back
/// to the start, more than once. So the start of the file is kept as it is read, the end is
/// fetched once when wanted, and short jumps forward read through instead of reconnecting.
struct RangeSource {
    url: String,
    length: u64,
    /// Where the decoder reads next.
    position: u64,
    agent: ureq::Agent,
    /// The open response and the file position it reads next.
    reader: Mutex<Option<(Box<dyn Read + Send>, u64)>>,
    /// The file's first bytes, as read through `reader` from the start.
    head: Vec<u8>,
    /// The file's last bytes, from the position given, once something asked for them.
    tail: Option<(u64, Vec<u8>)>,
    cancel: Arc<AtomicBool>,
}

/// How much of the start of a file is kept.
const RANGE_HEAD: usize = 512 * 1024;
/// How much of the end is fetched at once.
const RANGE_TAIL: u64 = 256 * 1024;
/// How far ahead a seek still reads through the open response.
const RANGE_SKIP: u64 = 256 * 1024;

impl RangeSource {
    fn new(
        url: String,
        length: u64,
        reader: Box<dyn Read + Send>,
        cancel: Arc<AtomicBool>,
    ) -> Self {
        RangeSource {
            url,
            length,
            position: 0,
            agent: ampli_net::agent(),
            reader: Mutex::new(Some((reader, 0))),
            head: Vec::new(),
            tail: None,
            cancel,
        }
    }

    fn open_at(&self, position: u64) -> io::Result<Box<dyn Read + Send>> {
        let response = self
            .agent
            .get(&self.url)
            .header("Range", format!("bytes={position}-"))
            .call()
            .map_err(io::Error::other)?;
        // 206 is the part asked for; a server that sends the whole file can't seek.
        if response.status().as_u16() != 206 && position > 0 {
            return Err(io::Error::other(
                "the server doesn't serve parts of the file",
            ));
        }
        Ok(Box::new(response.into_body().into_reader()))
    }

    /// Reads from the open response, keeping what belongs to the head.
    fn read_response(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let slot = self.reader.get_mut().unwrap_or_else(|p| p.into_inner());
        let Some((reader, at)) = slot.as_mut() else {
            return Ok(0);
        };
        let n = reader.read(buf)?;
        if *at == self.head.len() as u64 && self.head.len() < RANGE_HEAD {
            let keep = n.min(RANGE_HEAD - self.head.len());
            self.head.extend_from_slice(&buf[..keep]);
        }
        *at += n as u64;
        Ok(n)
    }

    /// Makes the open response read from `position`: reading through a short distance, or
    /// opening the file there.
    fn reach(&mut self, position: u64) -> io::Result<()> {
        let at = self
            .reader
            .get_mut()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|(_, at)| *at);
        if let Some(at) = at
            && position >= at
            && position - at <= RANGE_SKIP
        {
            let mut scratch = [0u8; 16 * 1024];
            let mut left = position - at;
            while left > 0 {
                let want = scratch.len().min(left as usize);
                let n = self.read_response(&mut scratch[..want])?;
                if n == 0 {
                    break;
                }
                left -= n as u64;
            }
            if left == 0 {
                return Ok(());
            }
        }
        let reader = self.open_at(position)?;
        *self.reader.get_mut().unwrap_or_else(|p| p.into_inner()) = Some((reader, position));
        Ok(())
    }
}

/// Copies from `data` (which starts at file position `start`) at `position`.
fn copy_from(data: &[u8], start: u64, position: u64, buf: &mut [u8]) -> usize {
    let from = (position - start) as usize;
    let n = buf.len().min(data.len().saturating_sub(from));
    buf[..n].copy_from_slice(&data[from..from + n]);
    n
}

impl Read for RangeSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("stopped"));
        }
        if self.position >= self.length || buf.is_empty() {
            return Ok(0);
        }
        let position = self.position;
        let reader_at = self
            .reader
            .get_mut()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|(_, at)| *at);
        let n = if position < self.head.len() as u64 && reader_at != Some(position) {
            copy_from(&self.head, 0, position, buf)
        } else if let Some((start, data)) = &self.tail
            && position >= *start
        {
            copy_from(data, *start, position, buf)
        } else if reader_at != Some(position)
            && position >= self.length.saturating_sub(RANGE_TAIL)
            && reader_at.is_none_or(|at| position < at || position - at > RANGE_SKIP)
        {
            // The end of the file, wanted from elsewhere: fetch it all once.
            let start = self
                .length
                .saturating_sub(RANGE_TAIL)
                .max(self.head.len() as u64);
            let mut data = Vec::new();
            self.open_at(start)?
                .take(self.length - start)
                .read_to_end(&mut data)?;
            let n = copy_from(&data, start, position, buf);
            self.tail = Some((start, data));
            n
        } else {
            if reader_at != Some(position) {
                self.reach(position)?;
            }
            self.read_response(buf)?
        };
        self.position += n as u64;
        Ok(n)
    }
}

impl Seek for RangeSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.length.checked_add_signed(d),
            SeekFrom::Current(d) => self.position.checked_add_signed(d),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        // The open response stays: reading may come back to where it is.
        self.position = target;
        Ok(target)
    }
}

impl MediaSource for RangeSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.length)
    }
}

struct SyncReader(Mutex<Box<dyn Read + Send>>);

impl Read for SyncReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .read(buf)
    }
}

/// Removes ICY metadata blocks from the audio and reports stream titles.
///
/// Every `interval` bytes of audio, the server inserts one length byte `n` followed by
/// `n × 16` bytes of text such as `StreamTitle='Artist - Title';`.
struct IcyReader<R> {
    inner: R,
    interval: usize,
    /// Audio bytes left before the next metadata block.
    remaining: usize,
    titles: Sender<StreamMessage>,
    last_title: Option<String>,
}

impl<R: Read> IcyReader<R> {
    fn new(inner: R, interval: usize, titles: Sender<StreamMessage>) -> Self {
        IcyReader {
            inner,
            interval,
            remaining: interval,
            titles,
            last_title: None,
        }
    }

    fn read_metadata(&mut self) -> io::Result<()> {
        let mut length = [0u8; 1];
        self.inner.read_exact(&mut length)?;
        let mut block = vec![0u8; usize::from(length[0]) * ICY_BLOCK];
        self.inner.read_exact(&mut block)?;
        if let Some(title) = stream_title(&block)
            && self.last_title.as_ref() != Some(&title)
        {
            self.last_title = Some(title.clone());
            let _ = self.titles.try_send(StreamMessage::Title(title));
        }
        self.remaining = self.interval;
        Ok(())
    }
}

impl<R: Read> Read for IcyReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            self.read_metadata()?;
        }
        let n = buf.len().min(self.remaining);
        let read = self.inner.read(&mut buf[..n])?;
        self.remaining -= read;
        Ok(read)
    }
}

/// The `StreamTitle` value of an ICY metadata block, if it is not empty.
fn stream_title(block: &[u8]) -> Option<String> {
    let text = ampli_core::decode_text(block);
    let text = text.trim_end_matches('\0');
    let start = text.find("StreamTitle='")? + "StreamTitle='".len();
    let rest = &text[start..];
    // Titles may contain quotes; the value ends at the last "';" before the next field.
    let end = rest
        .find("';StreamUrl=")
        .or_else(|| rest.rfind("';"))
        .or_else(|| rest.rfind('\''))
        .unwrap_or(rest.len());
    let title = rest[..end].trim();
    (!title.is_empty()).then(|| title.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icy_block(text: &str) -> Vec<u8> {
        let blocks = text.len().div_ceil(ICY_BLOCK);
        let mut out = vec![blocks as u8];
        out.extend_from_slice(text.as_bytes());
        out.resize(1 + blocks * ICY_BLOCK, 0);
        out
    }

    #[test]
    fn metadata_is_removed_and_titles_reported() {
        let mut data = b"abcd".to_vec();
        data.extend(icy_block("StreamTitle='It's Me - Song';StreamUrl='';"));
        data.extend_from_slice(b"efgh");
        data.push(0); // an empty block: no change
        data.extend_from_slice(b"ij");
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut reader = IcyReader::new(&data[..], 4, tx);
        let mut audio = Vec::new();
        reader.read_to_end(&mut audio).unwrap();
        assert_eq!(audio, b"abcdefghij");
        let titles: Vec<String> = rx
            .try_iter()
            .filter_map(|m| match m {
                StreamMessage::Title(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(titles, ["It's Me - Song"]);
    }

    #[test]
    fn titles_parse_leniently() {
        assert_eq!(
            stream_title(b"StreamTitle='A - B';\0\0\0").as_deref(),
            Some("A - B")
        );
        assert_eq!(stream_title(b"StreamTitle='';"), None);
        assert_eq!(stream_title(b"garbage"), None);
    }

    #[test]
    fn content_types_and_urls_are_recognized() {
        use ampli_core::PlaylistFormat;
        assert_eq!(extension_for("audio/aacp"), Some("aac"));
        assert_eq!(
            playlist_format("audio/x-scpls", "http://x/listen"),
            Some(PlaylistFormat::Pls)
        );
        assert_eq!(
            playlist_format("text/plain", "http://x/radio.M3U?id=3"),
            Some(PlaylistFormat::M3u)
        );
        assert_eq!(playlist_format("audio/mpeg", "http://x/radio.pls"), None);
        assert_eq!(url_extension("https://x/a.b/stream"), None);
        assert_eq!(url_extension("https://x/live.ogg#t"), Some("ogg"));
    }

    /// A 16-bit mono WAV file.
    fn wav(rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    /// Serves `body` as a file on a local port, also in parts (`Range: bytes=N-`), to any
    /// number of requests. Returns the address and where each request started.
    fn serve_file(body: Vec<u8>) -> (String, Arc<Mutex<Vec<usize>>>) {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let asked = Arc::clone(&ranges);
        let body = Arc::new(body);
        thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { return };
                // A connection each, as real servers do: one left unread mustn't hold up the next.
                let (asked, body) = (Arc::clone(&asked), Arc::clone(&body));
                thread::spawn(move || {
                    let mut request = [0u8; 2048];
                    let n = socket.read(&mut request).unwrap_or(0);
                    let request = String::from_utf8_lossy(&request[..n]).to_ascii_lowercase();
                    let from = request
                        .lines()
                        .find_map(|l| l.strip_prefix("range: bytes="))
                        .and_then(|r| r.trim().trim_end_matches('-').parse::<usize>().ok());
                    asked.lock().unwrap().push(from.unwrap_or(0));
                    let len = body.len();
                    let head = match from {
                        Some(from) => format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/wav\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {from}-{}/{len}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            len - 1,
                            len - from
                        ),
                        None => format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nAccept-Ranges: bytes\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                        ),
                    };
                    let _ = socket.write_all(head.as_bytes());
                    let _ = socket.write_all(&body[from.unwrap_or(0).min(len)..]);
                });
            }
        });
        (format!("http://{address}/episode.wav"), ranges)
    }

    #[test]
    fn a_web_file_starts_where_asked_and_seeks() {
        // Five seconds at 8 kHz; every sample of second n is n * 1000.
        let rate = 8000u32;
        let samples: Vec<i16> = (0..5 * rate).map(|i| (i / rate) as i16 * 1000).collect();
        let (url, ranges) = serve_file(wav(rate, &samples));
        let mut stream = Stream::open(&url);
        // Asked before it connected: where to start.
        stream.seek(Duration::from_secs(3));

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let second_of = |s: &[f32]| (s[0] * 32768.0 / 1000.0).round() as i32;
        let next = |stream: &mut Stream| loop {
            assert!(std::time::Instant::now() < deadline, "timed out");
            match stream.poll() {
                None => thread::sleep(Duration::from_millis(5)),
                Some(StreamMessage::Failed(e)) => panic!("failed: {e}"),
                Some(message) => return message,
            }
        };
        let (mut info, mut seeked) = (None, None);
        let first = loop {
            match next(&mut stream) {
                StreamMessage::Started(i) => info = Some(i),
                StreamMessage::Seeked(at) => seeked = Some(at),
                StreamMessage::Chunk(_, s) => break second_of(&s),
                other => panic!("unexpected {other:?}"),
            }
        };
        let duration = info
            .expect("started")
            .duration
            .expect("a file has a length");
        assert!((duration.as_secs_f64() - 5.0).abs() < 0.01, "{duration:?}");
        // Coarse: at a packet boundary just before, and the audio is from there.
        let at = seeked.expect("seeked").as_secs_f64();
        assert!((2.7..=3.0).contains(&at), "{at}");
        assert_eq!(first, at.floor() as i32, "the audio starts where it says");

        // Back to second 1 while playing: what was buffered from second 3 on is dropped.
        stream.seek(Duration::from_secs(1));
        let (mut at, mut first, mut frames) = (None, None, 0);
        loop {
            match next(&mut stream) {
                StreamMessage::Seeked(t) => at = Some(t),
                StreamMessage::Chunk(_, s) => {
                    first.get_or_insert(second_of(&s));
                    frames += s.len();
                }
                StreamMessage::End => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        let at = at.expect("seeked").as_secs_f64();
        assert!((0.7..=1.0).contains(&at), "{at}");
        assert_eq!(first, Some(at.floor() as i32));
        let heard = frames as f64 / f64::from(rate);
        assert!(
            (heard - (5.0 - at)).abs() < 0.01,
            "from {at} to the end: {heard}"
        );
        // The whole file first; this small file is kept as it is read, so the seeks need no
        // more requests.
        let ranges = ranges.lock().unwrap();
        assert_eq!(*ranges, [0]);
    }

    #[test]
    fn a_web_file_is_read_with_few_requests() {
        let body: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let (url, ranges) = serve_file(body.clone());
        let response = ampli_net::agent().get(&url).call().unwrap();
        let reader: Box<dyn Read + Send> = Box::new(response.into_body().into_reader());
        let mut source = RangeSource::new(url, body.len() as u64, reader, Arc::default());
        let read_at = |source: &mut RangeSource, at: u64, len: usize| {
            source.seek(SeekFrom::Start(at)).unwrap();
            let mut got = vec![0u8; len];
            source.read_exact(&mut got).unwrap();
            assert_eq!(got, body[at as usize..at as usize + len], "at {at}");
        };
        // What the Ogg reader does: the start, the last page, the start again, the end again,
        // then on from just after the headers.
        read_at(&mut source, 0, 40_000);
        read_at(&mut source, 2_999_840, 160);
        read_at(&mut source, 0, 1_000);
        read_at(&mut source, 2_934_000, 60_000);
        read_at(&mut source, 4_428, 100_000);
        assert_eq!(*ranges.lock().unwrap(), [0, 3_000_000 - 256 * 1024]);
        // A short jump ahead reads through; a long one, or back past the kept start, asks.
        read_at(&mut source, 200_000, 1_000);
        assert_eq!(ranges.lock().unwrap().len(), 2);
        read_at(&mut source, 1_500_000, 1_000);
        read_at(&mut source, 600_000, 1_000);
        assert_eq!(ranges.lock().unwrap()[2..], [1_500_000, 600_000]);
        // Reading to the end.
        source.seek(SeekFrom::Start(2_999_990)).unwrap();
        let mut rest = Vec::new();
        source.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, body[2_999_990..]);
    }

    /// Serves one ICY response on a local port: audio with a metadata block every 16000 bytes
    /// (as stations commonly do), the title in the third.
    fn serve_once(body: Vec<u8>) -> String {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0u8; 2048];
            let n = socket.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..n]).to_ascii_lowercase();
            assert!(request.contains("icy-metadata: 1"), "{request}");
            let mut response = b"HTTP/1.0 200 OK\r\nContent-Type: audio/wav\r\nicy-name: Test FM\r\nicy-br: 128\r\nicy-metaint: 16000\r\n\r\n".to_vec();
            for (i, chunk) in body.chunks(16000).enumerate() {
                response.extend_from_slice(chunk);
                if chunk.len() == 16000 {
                    if i == 2 {
                        response.extend(icy_block("StreamTitle='Live - Now';"));
                    } else {
                        response.push(0);
                    }
                }
            }
            let _ = socket.write_all(&response);
        });
        format!("http://{address}/live")
    }

    #[test]
    fn a_local_icy_stream_plays_to_the_end() {
        let samples: Vec<i16> = (0..32000)
            .map(|i| ((i % 100) * 300 - 15000) as i16)
            .collect();
        let url = serve_once(wav(8000, &samples));
        let mut stream = Stream::open(&url);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let (mut info, mut frames, mut titles) = (None, 0, Vec::new());
        let mut frames_before_title = None;
        loop {
            assert!(std::time::Instant::now() < deadline, "timed out");
            match stream.poll() {
                None => thread::sleep(std::time::Duration::from_millis(5)),
                Some(StreamMessage::Started(i)) => info = Some(i),
                Some(StreamMessage::Chunk(spec, s)) => frames += s.len() / spec.channels,
                Some(StreamMessage::Title(t)) => {
                    frames_before_title.get_or_insert(frames);
                    titles.push(t);
                }
                Some(StreamMessage::End) => break,
                Some(StreamMessage::Failed(e)) => panic!("stream failed: {e}"),
                Some(StreamMessage::Seeked(_)) => {}
            }
        }
        let info = info.expect("started");
        assert_eq!(info.title.as_deref(), Some("Test FM"));
        assert_eq!(info.bitrate_kbps, Some(128));
        assert_eq!((info.sample_rate, info.channels), (8000, 1));
        assert_eq!(frames, 32000, "every sample, with the metadata removed");
        assert_eq!(titles, ["Live - Now"]);
        // The title follows the 23978 frames before it (48000 bytes less the 44-byte header),
        // early by at most the packet that spans the metadata block (1152 frames for WAV,
        // 26 ms for MP3): the reader only reads past a block once the decoder has used up
        // the audio before it. Synced lyrics of streams are timed by it.
        let before = frames_before_title.unwrap();
        assert!(
            (23978 - 1300..=23978).contains(&before),
            "title after {before} frames"
        );
    }

    #[test]
    fn prebuffering_holds_audio_back() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut stream = Stream {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            seeks: crossbeam_channel::unbounded().0,
            pending_seeks: 0,
            ready: VecDeque::new(),
            buffering: true,
            buffered_seconds: 0.0,
        };
        let spec = ChunkSpec {
            sample_rate: 1000,
            channels: 1,
        };
        tx.send(StreamMessage::Started(TrackInfo::default()))
            .unwrap();
        tx.send(StreamMessage::Chunk(spec, vec![0.0; 1500]))
            .unwrap();
        assert!(stream.poll().is_none(), "1.5 s is not enough");
        tx.send(StreamMessage::Chunk(spec, vec![0.0; 1000]))
            .unwrap();
        assert!(matches!(stream.poll(), Some(StreamMessage::Started(_))));
        assert!(matches!(stream.poll(), Some(StreamMessage::Chunk(..))));
        assert!(matches!(stream.poll(), Some(StreamMessage::Chunk(..))));
        assert!(stream.poll().is_none());
        drop(tx);
        assert!(matches!(stream.poll(), Some(StreamMessage::End)));
    }
}
