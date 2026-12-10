//! Internet radio: HTTP(S) streams with Shoutcast/Icecast ("ICY") metadata.
//!
//! A stream is connected, probed and decoded on its own thread, so a slow server never
//! blocks the engine. Decoded chunks arrive through a channel. The first few seconds are
//! collected before any of it is released, which gives the stream a cushion against network
//! hiccups.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, TryRecvError};
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};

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
}

/// The engine's end of a stream.
#[derive(Debug)]
pub(crate) struct Stream {
    rx: Receiver<StreamMessage>,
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
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = Arc::clone(&cancel);
        let url = url.to_owned();
        let spawned = thread::Builder::new()
            .name("ampli-stream".into())
            .spawn(move || {
                if let Err(e) = run(&url, &tx, &thread_cancel)
                    && !thread_cancel.load(Ordering::Relaxed)
                {
                    let _ = tx.send(StreamMessage::Failed(e.to_string()));
                }
            });
        let mut stream = Stream {
            rx,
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
fn run(url: &str, tx: &Sender<StreamMessage>, cancel: &Arc<AtomicBool>) -> Result<(), AudioError> {
    let connection = connect(url, 0)?;
    let reader = CancellableReader {
        inner: connection.reader,
        cancel: Arc::clone(cancel),
    };
    let reader: Box<dyn Read + Send> = match connection.metaint {
        Some(interval) => Box::new(IcyReader::new(reader, interval, tx.clone())),
        None => Box::new(reader),
    };
    // symphonia wants a Sync source; the reader only ever lives on this thread.
    let source = ReadOnlySource::new(SyncReader(Mutex::new(reader)));
    let mss = MediaSourceStream::new(Box::new(source), Default::default());
    let mut decoder = Decoder::from_source(mss, &connection.hint)?;
    let mut info = decoder.info().clone();
    info.title = connection.name.or(info.title);
    info.bitrate_kbps = connection.bitrate_kbps;
    info.duration = None;

    let mut started = false;
    let mut samples = Vec::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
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
        if tx.send(message).is_err() || end {
            return Ok(());
        }
    }
}

/// An open HTTP response carrying audio.
struct Connection {
    reader: Box<dyn Read + Send>,
    hint: Hint,
    /// Bytes of audio between ICY metadata blocks.
    metaint: Option<usize>,
    name: Option<String>,
    bitrate_kbps: Option<u32>,
}

/// ring is used rather than rustls' preferred aws-lc-rs, which needs extra build tools (CMake,
/// NASM) on some platforms. ring lacks only the post-quantum key exchange, which radio streams
/// don't need, hence the allowed deprecation.
#[allow(deprecated)]
fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .user_agent(concat!("ampli/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

fn connect(url: &str, depth: usize) -> Result<Connection, AudioError> {
    let network = |e: ureq::Error| AudioError::Network(e.to_string());
    let response = agent()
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
    Ok(Connection {
        reader: Box::new(response.into_body().into_reader()),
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

    /// Serves one ICY response on a local port: audio with a title block every 1000 bytes.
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
            let mut response = b"HTTP/1.0 200 OK\r\nContent-Type: audio/wav\r\nicy-name: Test FM\r\nicy-br: 128\r\nicy-metaint: 1000\r\n\r\n".to_vec();
            for (i, chunk) in body.chunks(1000).enumerate() {
                response.extend_from_slice(chunk);
                if chunk.len() == 1000 {
                    if i == 1 {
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
        let samples: Vec<i16> = (0..8000)
            .map(|i| ((i % 100) * 300 - 15000) as i16)
            .collect();
        let url = serve_once(wav(8000, &samples));
        let mut stream = Stream::open(&url);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let (mut info, mut frames, mut titles) = (None, 0, Vec::new());
        loop {
            assert!(std::time::Instant::now() < deadline, "timed out");
            match stream.poll() {
                None => thread::sleep(Duration::from_millis(5)),
                Some(StreamMessage::Started(i)) => info = Some(i),
                Some(StreamMessage::Chunk(spec, s)) => frames += s.len() / spec.channels,
                Some(StreamMessage::Title(t)) => titles.push(t),
                Some(StreamMessage::End) => break,
                Some(StreamMessage::Failed(e)) => panic!("stream failed: {e}"),
            }
        }
        let info = info.expect("started");
        assert_eq!(info.title.as_deref(), Some("Test FM"));
        assert_eq!(info.bitrate_kbps, Some(128));
        assert_eq!((info.sample_rate, info.channels), (8000, 1));
        assert_eq!(frames, 8000, "every sample, with the metadata removed");
        assert_eq!(titles, ["Live - Now"]);
    }

    #[test]
    fn prebuffering_holds_audio_back() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut stream = Stream {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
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
