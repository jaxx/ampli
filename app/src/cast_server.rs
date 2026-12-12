//! The stream a cast device plays: what ampli plays (after EQ, ReplayGain, crossfade, volume),
//! served on this computer as one endless WAV over HTTP. One stream for the whole session, so
//! tracks follow each other without gaps and no song is fetched by the device itself.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ampli_audio::CastFeed;

/// How often the stream is topped up.
const TICK: Duration = Duration::from_millis(20);
/// How long the player may give nothing before silence fills in. Shorter gaps are left to the
/// device's buffer: silence sent for them would stay in the stream and add to the delay.
const QUIET: Duration = Duration::from_millis(300);

#[derive(Clone)]
enum Source {
    Player(CastFeed),
    /// Silence at this rate (tests).
    #[cfg_attr(not(test), allow(dead_code))]
    Silence(u32),
}

impl Source {
    fn rate(&self) -> u32 {
        match self {
            Source::Player(feed) => feed.sample_rate,
            Source::Silence(rate) => *rate,
        }
    }

    fn read(&self, out: &mut Vec<f32>) {
        if let Source::Player(feed) = self {
            feed.read(out);
        }
    }
}

/// What the server and its stream share.
#[derive(Default)]
struct State {
    /// A device has asked for the stream.
    connected: AtomicBool,
    /// Bumped by each new connection, and set to `u64::MAX` by stopping: older streams end.
    generation: AtomicU64,
    /// The connection being served, to close it when stopping.
    current: Mutex<Option<TcpStream>>,
    /// Frames sent on the current connection.
    sent: AtomicU64,
    /// The device is paused: no silence, so nothing piles up in front of what comes next.
    paused: AtomicBool,
    requests: Mutex<Vec<String>>,
}

/// Serves the stream on a port of its own, to every address of this computer, until dropped.
pub struct CastServer {
    port: u16,
    rate: u32,
    state: Arc<State>,
}

impl std::fmt::Debug for CastServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CastServer")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl CastServer {
    pub fn start(feed: CastFeed) -> io::Result<CastServer> {
        Self::serve(Source::Player(feed))
    }

    #[cfg(test)]
    pub fn silence_for_tests() -> CastServer {
        Self::serve(Source::Silence(44_100)).expect("test server")
    }

    fn serve(source: Source) -> io::Result<CastServer> {
        // Every address: the device is on one of this computer's networks.
        let listener = TcpListener::bind(("0.0.0.0", 0))?;
        let server = CastServer {
            port: listener.local_addr()?.port(),
            rate: source.rate(),
            state: Arc::default(),
        };
        let state = Arc::clone(&server.state);
        thread::Builder::new()
            .name("cast-server".into())
            .spawn(move || {
                for socket in listener.incoming() {
                    let Ok(mut socket) = socket else { continue };
                    // Stopped: the listener goes with this thread.
                    if state.generation.load(Ordering::Acquire) == u64::MAX {
                        return;
                    }
                    let mut request = [0u8; 2048];
                    let n = socket.read(&mut request).unwrap_or(0);
                    let line = String::from_utf8_lossy(&request[..n])
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned();
                    lock(&state.requests).push(line.clone());
                    let mut words = line.split_whitespace();
                    let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
                    let format = Format::of(path);
                    match method {
                        "GET" => {}
                        // Renderers often look before they play: the headers, nothing else.
                        "HEAD" => {
                            let _ = socket.write_all(format.head(source.rate()).as_bytes());
                            continue;
                        }
                        _ => {
                            let _ = socket.write_all(
                                b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n",
                            );
                            continue;
                        }
                    }
                    // The newest connection wins (a device that reconnects).
                    let mine = state.generation.fetch_add(1, Ordering::AcqRel) + 1;
                    let old = match socket.try_clone() {
                        Ok(handle) => lock(&state.current).replace(handle),
                        Err(_) => lock(&state.current).take(),
                    };
                    if let Some(old) = old {
                        let _ = old.shutdown(Shutdown::Both);
                    }
                    state.sent.store(0, Ordering::Release);
                    state.connected.store(true, Ordering::Release);
                    let (state, source) = (Arc::clone(&state), source.clone());
                    let _ = thread::Builder::new()
                        .name("cast-stream".into())
                        .spawn(move || {
                            let _ = stream(socket, &source, &state, mine, format);
                        });
                }
            })?;
        Ok(server)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Samples per second (per channel) of the stream.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Whether a device has asked for the stream yet.
    pub fn connected(&self) -> bool {
        self.state.connected.load(Ordering::Acquire)
    }

    /// How much of the stream has been sent to the device, as playing time.
    pub fn sent(&self) -> Duration {
        Duration::from_secs_f64(
            self.state.sent.load(Ordering::Acquire) as f64 / f64::from(self.rate),
        )
    }

    /// Tells the stream whether the device is paused (no silence is sent then).
    pub fn set_paused(&self, paused: bool) {
        self.state.paused.store(paused, Ordering::Release);
    }

    #[cfg(test)]
    pub fn requests(&self) -> Vec<String> {
        lock(&self.state.requests).clone()
    }
}

impl Drop for CastServer {
    fn drop(&mut self) {
        self.state.generation.store(u64::MAX, Ordering::Release);
        if let Some(socket) = lock(&self.state.current).take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        // Wakes the listener so its thread ends.
        let _ =
            TcpStream::connect_timeout(&([127, 0, 0, 1], self.port).into(), Duration::from_secs(1));
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// How the stream is sent, by the address asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// `/ampli.wav`: an endless WAV file (Cast).
    Wav,
    /// `/ampli.l16`: raw 16-bit big-endian PCM with DLNA's headers (DLNA renderers).
    L16,
}

impl Format {
    fn of(path: &str) -> Format {
        if path.ends_with(".l16") {
            Format::L16
        } else {
            Format::Wav
        }
    }

    /// The answer's status line and headers.
    fn head(self, rate: u32) -> String {
        let kind = match self {
            Format::Wav => "Content-Type: audio/wav\r\n".to_owned(),
            Format::L16 => crate::dlna::stream_headers(rate),
        };
        format!("HTTP/1.1 200 OK\r\n{kind}Cache-Control: no-cache\r\nConnection: close\r\n\r\n")
    }
}

/// A WAV header for 16-bit stereo whose sizes say "as long as it goes".
pub fn wav_header(rate: u32) -> Vec<u8> {
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&u32::MAX.to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes()); // PCM
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&rate.to_le_bytes());
    h.extend_from_slice(&(rate * 4).to_le_bytes());
    h.extend_from_slice(&4u16.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&(u32::MAX - 36).to_le_bytes());
    h
}

/// Sends the stream until the device goes or a newer connection (generation) takes over.
/// When the player gives nothing for a while (stopped, or between stations), silence keeps the
/// device listening; not while the device is paused.
fn stream(
    mut socket: TcpStream,
    source: &Source,
    state: &State,
    mine: u64,
    format: Format,
) -> io::Result<()> {
    socket.set_nodelay(true)?;
    let rate = source.rate();
    let mut head = format.head(rate).into_bytes();
    if format == Format::Wav {
        head.extend_from_slice(&wav_header(rate));
    }
    socket.write_all(&head)?;
    let tick_frames = (f64::from(rate) * TICK.as_secs_f64()) as usize;
    let quiet_ticks = (QUIET.as_millis() / TICK.as_millis()) as u32;
    let (mut samples, mut bytes) = (Vec::new(), Vec::new());
    // Silence from the start: the device begins playing once its buffer fills.
    let mut empty = quiet_ticks;
    while state.generation.load(Ordering::Acquire) == mine {
        thread::sleep(TICK);
        samples.clear();
        source.read(&mut samples);
        bytes.clear();
        if samples.is_empty() {
            empty = empty.saturating_add(1);
            if empty < quiet_ticks || state.paused.load(Ordering::Acquire) {
                continue;
            }
            bytes.resize(tick_frames * 4, 0);
        } else {
            empty = 0;
            for &s in &samples {
                let s = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
                bytes.extend_from_slice(&match format {
                    Format::Wav => s.to_le_bytes(),
                    Format::L16 => s.to_be_bytes(),
                });
            }
        }
        socket.write_all(&bytes)?;
        state
            .sent
            .fetch_add((bytes.len() / 4) as u64, Ordering::AcqRel);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_an_endless_wav_and_the_newest_listener() {
        let server = CastServer::silence_for_tests();
        assert!(!server.connected());
        let open = || {
            let mut s = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
            s.write_all(b"GET /ampli.wav HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            s
        };
        let mut first = open();
        let mut got = vec![0u8; 1000];
        first.read_exact(&mut got).unwrap();
        let text = String::from_utf8_lossy(&got);
        assert!(
            text.starts_with("HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\n"),
            "{text}"
        );
        let body = text.find("\r\n\r\n").unwrap() + 4;
        assert_eq!(&got[body..body + 4], b"RIFF");
        assert_eq!(&got[body + 36..body + 40], b"data");
        assert!(
            got[body + 44..].iter().all(|&b| b == 0),
            "silence while nothing plays"
        );
        assert!(server.connected());
        // Counted just after the write that the read above may already have seen.
        let end = std::time::Instant::now() + Duration::from_secs(2);
        while server.sent() == Duration::ZERO && std::time::Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(server.sent() > Duration::ZERO, "counts what was sent");

        // While the device is paused, nothing is sent.
        server.set_paused(true);
        thread::sleep(TICK * 3);
        let paused_at = server.sent();
        thread::sleep(TICK * 5);
        assert_eq!(server.sent(), paused_at);
        server.set_paused(false);

        // A second listener takes over; the first is closed.
        let mut second = open();
        second.read_exact(&mut got).unwrap();
        let mut rest = Vec::new();
        let closed = first.read_to_end(&mut rest).is_ok();
        assert!(closed, "the first connection ends");
        assert_eq!(server.requests().len(), 2);
        drop(server);
        let mut rest = Vec::new();
        assert!(
            second.read_to_end(&mut rest).is_ok(),
            "stopping ends the stream"
        );
    }

    #[test]
    fn renderers_get_lpcm_and_may_look_first() {
        let server = CastServer::silence_for_tests();
        let ask = |request: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
            s.write_all(request.as_bytes()).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            s
        };
        // HEAD: the headers only, and it doesn't count as the device listening.
        let mut head = String::new();
        ask("HEAD /ampli.l16 HTTP/1.1\r\n\r\n")
            .read_to_string(&mut head)
            .unwrap();
        assert!(
            head.contains("Content-Type: audio/L16;rate=44100;channels=2\r\n"),
            "{head}"
        );
        assert!(head.contains("transferMode.dlna.org: Streaming\r\n"));
        assert!(head.ends_with("\r\n\r\n"));
        assert!(!server.connected());

        // GET: raw samples right after the headers, no WAV header.
        let mut stream = ask("GET /ampli.l16 HTTP/1.1\r\n\r\n");
        let mut got = vec![0u8; 600];
        stream.read_exact(&mut got).unwrap();
        let body = String::from_utf8_lossy(&got).find("\r\n\r\n").unwrap() + 4;
        assert!(
            got[body..].iter().all(|&b| b == 0),
            "silence, no RIFF header"
        );
        assert!(server.connected());
    }

    #[test]
    fn the_header_says_16_bit_stereo() {
        let h = wav_header(48_000);
        assert_eq!(h.len(), 44);
        assert_eq!(u16::from_le_bytes([h[22], h[23]]), 2);
        assert_eq!(u32::from_le_bytes([h[24], h[25], h[26], h[27]]), 48_000);
        assert_eq!(u16::from_le_bytes([h[34], h[35]]), 16);
    }
}
