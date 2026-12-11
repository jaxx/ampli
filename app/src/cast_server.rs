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

/// Serves the stream on a port of its own, to every address of this computer, until dropped.
pub struct CastServer {
    port: u16,
    /// A device has asked for the stream.
    connected: Arc<AtomicBool>,
    /// Bumped by each new listener connection and by stopping: older ones end.
    generation: Arc<AtomicU64>,
    /// The connection being served, to close it when stopping.
    current: Arc<Mutex<Option<TcpStream>>>,
    requests: Arc<Mutex<Vec<String>>>,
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
            connected: Arc::default(),
            generation: Arc::default(),
            current: Arc::default(),
            requests: Arc::default(),
        };
        let (connected, generation, current, requests) = (
            Arc::clone(&server.connected),
            Arc::clone(&server.generation),
            Arc::clone(&server.current),
            Arc::clone(&server.requests),
        );
        thread::Builder::new()
            .name("cast-server".into())
            .spawn(move || {
                for socket in listener.incoming() {
                    let Ok(mut socket) = socket else { continue };
                    // Stopped: the listener goes with this thread.
                    if generation.load(Ordering::Acquire) == u64::MAX {
                        return;
                    }
                    let mut request = [0u8; 2048];
                    let n = socket.read(&mut request).unwrap_or(0);
                    let line = String::from_utf8_lossy(&request[..n])
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned();
                    lock(&requests).push(line.clone());
                    if !line.starts_with("GET ") {
                        let _ = socket.write_all(
                            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n",
                        );
                        continue;
                    }
                    // The newest connection wins (a device that reconnects).
                    let mine = generation.fetch_add(1, Ordering::AcqRel) + 1;
                    let old = match socket.try_clone() {
                        Ok(handle) => lock(&current).replace(handle),
                        Err(_) => lock(&current).take(),
                    };
                    if let Some(old) = old {
                        let _ = old.shutdown(Shutdown::Both);
                    }
                    connected.store(true, Ordering::Release);
                    let (generation, source) = (Arc::clone(&generation), source.clone());
                    let _ = thread::Builder::new()
                        .name("cast-stream".into())
                        .spawn(move || {
                            let _ = stream(socket, &source, || {
                                generation.load(Ordering::Acquire) == mine
                            });
                        });
                }
            })?;
        Ok(server)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Whether a device has asked for the stream yet.
    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn requests(&self) -> Vec<String> {
        lock(&self.requests).clone()
    }
}

impl Drop for CastServer {
    fn drop(&mut self) {
        self.generation.store(u64::MAX, Ordering::Release);
        if let Some(socket) = lock(&self.current).take() {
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

/// Sends the stream until the device goes or `current()` says a newer connection took over.
/// When the player gives nothing (paused, stopped), silence keeps the device listening.
fn stream(mut socket: TcpStream, source: &Source, current: impl Fn() -> bool) -> io::Result<()> {
    socket.set_nodelay(true)?;
    let rate = source.rate();
    let mut head = b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n".to_vec();
    head.extend_from_slice(&wav_header(rate));
    socket.write_all(&head)?;
    let tick_frames = (f64::from(rate) * TICK.as_secs_f64()) as usize;
    let (mut samples, mut bytes) = (Vec::new(), Vec::new());
    while current() {
        thread::sleep(TICK);
        samples.clear();
        source.read(&mut samples);
        bytes.clear();
        if samples.is_empty() {
            bytes.resize(tick_frames * 4, 0);
        } else {
            for &s in &samples {
                bytes.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
        }
        socket.write_all(&bytes)?;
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
    fn the_header_says_16_bit_stereo() {
        let h = wav_header(48_000);
        assert_eq!(h.len(), 44);
        assert_eq!(u16::from_le_bytes([h[22], h[23]]), 2);
        assert_eq!(u32::from_le_bytes([h[24], h[25], h[26], h[27]]), 48_000);
        assert_eq!(u16::from_le_bytes([h[34], h[35]]), 16);
    }
}
