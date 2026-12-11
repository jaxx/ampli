//! Discord status: what is playing shows as "Listening to ..." in the user's Discord profile.
//!
//! Spoken over Discord's local IPC socket (a named pipe on Windows, a Unix socket elsewhere),
//! as Discord's RPC documentation describes it: frames of a little-endian `u32` opcode, a
//! `u32` length and that many bytes of JSON; a handshake with the application's id, then
//! `SET_ACTIVITY` commands. Nothing is sent over the network by ampli itself, and nothing at all
//! while Discord isn't running.
//!
//! The socket is used from a thread of its own, so a slow or missing Discord never holds up
//! the windows.

use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ampli_core::{Location, Track};

use crate::browser::About;
use serde_json::{Value, json};

/// ampli's application id at Discord, which names the status ("Listening to ampli"). Set at
/// build time with `AMPLI_DISCORD_CLIENT_ID` to use another application (a fork, say).
const CLIENT_ID: Option<&str> = match option_env!("AMPLI_DISCORD_CLIENT_ID") {
    Some(id) => Some(id),
    None => Some("1580967299232301181"),
};

/// ampli's logo. Discord shows images from any public https address.
const LOGO: &str = "https://raw.githubusercontent.com/jaxx/ampli/main/assets/icons/128x128@2x.png";
const HOMEPAGE: &str = env!("CARGO_PKG_REPOSITORY");
const NAME: &str = concat!("ampli ", env!("CARGO_PKG_VERSION"));

/// Discord lets a client change its status 5 times in 20 seconds.
const MIN_GAP: Duration = Duration::from_secs(4);
/// How often to look for Discord again while it isn't running.
const RETRY: Duration = Duration::from_secs(15);
/// A start time that moved less than this is the same song still playing (the clock and the
/// player's position drift apart a little); more is a seek.
const SAME_START_MS: i64 = 2_000;

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;
const OP_PING: u32 = 3;
const OP_PONG: u32 = 4;

/// What the status shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Activity {
    /// The song's title.
    pub details: String,
    /// Its artist, "Paused", or both.
    pub state: Option<String>,
    /// When the song started and will end, in Unix milliseconds: Discord counts the time
    /// from them. None while paused.
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    /// The station playing, as its directory describes it.
    pub station: Option<About>,
}

impl Activity {
    /// The status for `track` at `position`: None when nothing is playing.
    pub fn new(
        track: &Track,
        position: Duration,
        length: Option<Duration>,
        paused: bool,
        now: SystemTime,
        station: Option<&About>,
    ) -> Activity {
        let (artist, title) = match (&track.artist, &track.title) {
            (Some(artist), Some(title)) => (Some(artist.clone()), title.clone()),
            // Streams and untagged entries announce "Artist - Title".
            (None, Some(title)) => match title.split_once(" - ") {
                Some((artist, title)) if !artist.trim().is_empty() && !title.trim().is_empty() => {
                    (Some(artist.trim().into()), title.trim().into())
                }
                _ => (None, title.clone()),
            },
            _ => (None, track.display_title()),
        };
        let state = match (artist, paused) {
            (Some(artist), true) => Some(format!("{artist} (paused)")),
            (None, true) => Some("Paused".into()),
            (artist, false) => artist,
        };
        let now_ms = now
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let start_ms = (!paused).then(|| now_ms - position.as_millis() as i64);
        // A stream has no end: Discord shows the time listened.
        let length = length.filter(|_| !matches!(track.location, Location::Url(_)));
        Activity {
            details: title,
            state,
            start_ms,
            end_ms: start_ms
                .zip(length)
                .map(|(start, l)| start + l.as_millis() as i64),
            station: station.cloned(),
        }
    }

    /// Whether `other` shows the same thing: the same text, and times that moved less than a
    /// seek would move them.
    fn same_as(&self, other: &Activity) -> bool {
        let close = |a: Option<i64>, b: Option<i64>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() < SAME_START_MS,
            (a, b) => a == b,
        };
        self.details == other.details
            && self.state == other.state
            && close(self.start_ms, other.start_ms)
            && close(self.end_ms, other.end_ms)
            && self.station == other.station
    }

    /// The activity object of a `SET_ACTIVITY` command.
    fn to_json(&self) -> Value {
        let mut activity = json!({
            "type": 2, // Listening
            "status_display_type": 2, // "Listening to <details>" in the member list
            "details": text(&self.details),
        });
        let station = self.station.as_ref();
        // The station's logo with ampli's in the corner, or ampli's alone.
        activity["assets"] = match station.and_then(|s| Some((s, s.image.as_deref()?))) {
            Some((station, image)) => json!({
                "large_image": image,
                "large_text": text(&station.name),
                "small_image": LOGO,
                "small_text": NAME,
            }),
            None => json!({
                "large_image": LOGO,
                "large_text": station.map_or(NAME.into(), |s| text(&s.name)),
            }),
        };
        let mut buttons = Vec::new();
        if let Some(homepage) = station.and_then(|s| s.homepage.as_deref()) {
            buttons.push(json!({ "label": "Station website", "url": homepage }));
        }
        buttons.push(json!({ "label": "Get ampli", "url": HOMEPAGE }));
        activity["buttons"] = buttons.into();
        if let Some(state) = self.state.as_deref() {
            activity["state"] = text(state).into();
        }
        if let Some(start) = self.start_ms {
            activity["timestamps"] = json!({ "start": start });
            if let Some(end) = self.end_ms {
                activity["timestamps"]["end"] = end.into();
            }
        }
        activity
    }
}

/// `s` as Discord takes it: at most 128 characters, and at least 2 (it refuses shorter ones).
fn text(s: &str) -> String {
    let mut s: String = s.trim().chars().take(128).collect();
    if s.chars().count() < 2 {
        s.push_str("  ");
        s = s.chars().take(2).collect();
    }
    s
}

enum Message {
    Show(Option<Activity>),
    Quit,
}

/// The status while ampli runs. Dropping it clears the status.
pub struct DiscordStatus {
    to_worker: Sender<Message>,
    done: Receiver<()>,
    /// What was last handed to the worker.
    shown: Option<Option<Activity>>,
}

impl std::fmt::Debug for DiscordStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordStatus").finish_non_exhaustive()
    }
}

impl DiscordStatus {
    /// Starts looking for Discord. Fails only when ampli was built without an application id.
    pub fn new() -> Result<DiscordStatus, String> {
        let client_id = CLIENT_ID
            .filter(|id| !id.is_empty())
            .ok_or("this build of ampli has no Discord application id")?;
        let (to_worker, messages) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        thread::Builder::new()
            .name("discord".into())
            .spawn(move || {
                Worker::new(client_id, connect).run(&messages);
                let _ = finished.send(());
            })
            .map_err(|e| e.to_string())?;
        Ok(DiscordStatus {
            to_worker,
            done,
            shown: None,
        })
    }

    /// Shows `activity`, or clears the status for None. Called every frame: only changes
    /// reach Discord.
    pub fn update(&mut self, activity: Option<Activity>) {
        let same = match (&self.shown, &activity) {
            (Some(Some(shown)), Some(new)) => shown.same_as(new),
            (Some(None), None) => true,
            _ => false,
        };
        if !same {
            let _ = self.to_worker.send(Message::Show(activity.clone()));
            self.shown = Some(activity);
        }
    }
}

impl Drop for DiscordStatus {
    fn drop(&mut self) {
        // Closing the connection clears the status. Waits a moment for that, but never holds
        // up quitting for a Discord that doesn't answer.
        let _ = self.to_worker.send(Message::Quit);
        let _ = self.done.recv_timeout(Duration::from_millis(500));
    }
}

/// A connection to Discord's socket.
trait Conn: Read + Write + Send {}
impl<T: Read + Write + Send> Conn for T {}

type Connect = fn() -> io::Result<Box<dyn Conn>>;

/// Opens Discord's socket: `discord-ipc-0` to `-9`, as several Discord clients can run.
fn connect() -> io::Result<Box<dyn Conn>> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "Discord isn't running");
    for path in socket_paths() {
        match open(&path) {
            Ok(conn) => return Ok(conn),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(windows)]
fn socket_paths() -> Vec<std::path::PathBuf> {
    (0..10)
        .map(|i| format!(r"\\?\pipe\discord-ipc-{i}").into())
        .collect()
}

/// The folders Discord's documentation names, in its order, and the same folders as seen by
/// Discord running from a Flatpak or Snap package.
#[cfg(unix)]
fn socket_paths() -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(std::env::var_os)
        .map(Into::into)
        .collect();
    dirs.push("/tmp".into());
    let packaged = ["", "app/com.discordapp.Discord", "snap.discord"];
    (0..10)
        .flat_map(|i| {
            dirs.iter().flat_map(move |dir| {
                packaged
                    .iter()
                    .map(move |sub| dir.join(sub).join(format!("discord-ipc-{i}")))
            })
        })
        .collect()
}

#[cfg(windows)]
fn open(path: &std::path::Path) -> io::Result<Box<dyn Conn>> {
    let pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    Ok(Box::new(pipe))
}

#[cfg(unix)]
fn open(path: &std::path::Path) -> io::Result<Box<dyn Conn>> {
    let socket = std::os::unix::net::UnixStream::connect(path)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    Ok(Box::new(socket))
}

/// Keeps Discord showing what it was last asked to, through restarts of Discord.
struct Worker {
    client_id: &'static str,
    connect: Connect,
    conn: Option<Box<dyn Conn>>,
    /// The next attempt to reach Discord.
    retry_at: Instant,
    /// What Discord should show (None clears it), and whether it already does.
    wanted: Option<Activity>,
    sent: bool,
    last_sent: Option<Instant>,
    nonce: u64,
}

impl Worker {
    fn new(client_id: &'static str, connect: Connect) -> Worker {
        Worker {
            client_id,
            connect,
            conn: None,
            retry_at: Instant::now(),
            wanted: None,
            sent: true,
            last_sent: None,
            nonce: 0,
        }
    }

    fn run(mut self, messages: &Receiver<Message>) {
        loop {
            let wait = self.step(Instant::now());
            match messages.recv_timeout(wait) {
                Ok(Message::Show(activity)) => {
                    self.wanted = activity;
                    self.sent = false;
                }
                Ok(Message::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        if let Some(mut conn) = self.conn.take() {
            let _ = write_frame(&mut conn, OP_CLOSE, &json!({}));
        }
    }

    /// Sends what is due, and says how long to wait before the next step.
    fn step(&mut self, now: Instant) -> Duration {
        const IDLE: Duration = Duration::from_secs(3600);
        if self.sent {
            return IDLE;
        }
        if let Some(wait) = self
            .last_sent
            .map(|at| (at + MIN_GAP).saturating_duration_since(now))
            .filter(|w| !w.is_zero())
        {
            return wait;
        }
        if self.conn.is_none() {
            if self.wanted.is_none() {
                // Nothing to clear: a Discord that wasn't reachable shows nothing of ampli.
                self.sent = true;
                return IDLE;
            }
            if now < self.retry_at {
                return self.retry_at - now;
            }
            match (self.connect)().and_then(|mut conn| {
                handshake(&mut conn, self.client_id)?;
                Ok(conn)
            }) {
                Ok(conn) => self.conn = Some(conn),
                Err(e) => {
                    if e.kind() != io::ErrorKind::NotFound {
                        eprintln!("Discord status: {e}");
                    }
                    self.retry_at = now + RETRY;
                    return RETRY;
                }
            }
        }
        let Some(conn) = self.conn.as_mut() else {
            return RETRY;
        };
        self.nonce += 1;
        match set_activity(conn, self.wanted.as_ref(), self.nonce) {
            Ok(()) => {
                self.sent = true;
                self.last_sent = Some(now);
                IDLE
            }
            // Discord quit or restarted: look for it again.
            Err(_) => {
                self.conn = None;
                self.retry_at = now;
                Duration::ZERO
            }
        }
    }
}

fn write_frame(w: &mut impl Write, op: u32, payload: &Value) -> io::Result<()> {
    let body = payload.to_string();
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&op.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(body.as_bytes());
    w.write_all(&frame)?;
    w.flush()
}

fn read_frame(r: &mut impl Read) -> io::Result<(u32, Value)> {
    let mut header = [0; 8];
    r.read_exact(&mut header)?;
    let op = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > 1 << 20 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too long"));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    let value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    Ok((op, value))
}

/// Discord's answer to a command: its frame, after answering any pings. A CLOSE frame (an
/// unknown application id, say) is an error carrying Discord's message.
fn read_answer(conn: &mut impl ReadWrite) -> io::Result<Value> {
    loop {
        let (op, value) = read_frame(conn)?;
        match op {
            OP_FRAME => return Ok(value),
            OP_PING => write_frame(conn, OP_PONG, &value)?,
            OP_CLOSE => {
                let why = value["message"].as_str().unwrap_or("closed the connection");
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    format!("Discord {why}"),
                ));
            }
            _ => {}
        }
    }
}

trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

fn handshake(conn: &mut impl ReadWrite, client_id: &str) -> io::Result<()> {
    write_frame(
        conn,
        OP_HANDSHAKE,
        &json!({ "v": 1, "client_id": client_id }),
    )?;
    let ready = read_answer(conn)?;
    if ready["evt"] == "READY" {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "unexpected answer from Discord: {ready}"
        )))
    }
}

/// Shows `activity`, or clears the status for None.
fn set_activity(
    conn: &mut impl ReadWrite,
    activity: Option<&Activity>,
    nonce: u64,
) -> io::Result<()> {
    let command = json!({
        "cmd": "SET_ACTIVITY",
        "args": {
            "pid": std::process::id(),
            "activity": activity.map(Activity::to_json),
        },
        "nonce": nonce.to_string(),
    });
    write_frame(conn, OP_FRAME, &command)?;
    let answer = read_answer(conn)?;
    // Discord refused this activity (a field it doesn't take): the connection is fine.
    if answer["evt"] == "ERROR" {
        eprintln!("Discord status: {}", answer["data"]["message"]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    /// Discord's side of a connection: answers each frame it is sent.
    #[derive(Clone, Default)]
    struct FakeDiscord {
        /// Frames ampli sent, decoded.
        sent: Arc<Mutex<Vec<(u32, Value)>>>,
        incoming: Vec<u8>,
        outgoing: VecDeque<u8>,
        /// Fail every write, like a Discord that quit.
        gone: Arc<Mutex<bool>>,
    }

    impl Write for FakeDiscord {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if *self.gone.lock().unwrap() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.incoming.extend_from_slice(buf);
            while self.incoming.len() >= 8 {
                let len = 8 + u32::from_le_bytes(self.incoming[4..8].try_into().unwrap()) as usize;
                if self.incoming.len() < len {
                    break;
                }
                let (op, value) = read_frame(&mut &self.incoming[..len]).unwrap();
                self.incoming.drain(..len);
                let mut answer = Vec::new();
                match op {
                    OP_HANDSHAKE if value["client_id"] == "123" => {
                        write_frame(&mut answer, OP_PING, &json!({})).unwrap();
                        write_frame(
                            &mut answer,
                            OP_FRAME,
                            &json!({"cmd": "DISPATCH", "evt": "READY"}),
                        )
                        .unwrap();
                    }
                    OP_HANDSHAKE => {
                        write_frame(
                            &mut answer,
                            OP_CLOSE,
                            &json!({"code": 4000, "message": "Invalid Client ID"}),
                        )
                        .unwrap();
                    }
                    OP_FRAME => {
                        write_frame(
                            &mut answer,
                            OP_FRAME,
                            &json!({"cmd": value["cmd"], "nonce": value["nonce"]}),
                        )
                        .unwrap();
                    }
                    _ => {}
                }
                self.outgoing.extend(answer);
                self.sent.lock().unwrap().push((op, value));
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Read for FakeDiscord {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.outgoing.read(buf)
        }
    }

    fn song(paused: bool) -> Activity {
        let mut track = Track::new(Location::File("/m/x.flac".into()));
        track.artist = Some("Queen".into());
        track.title = Some("Bohemian Rhapsody".into());
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        Activity::new(
            &track,
            Duration::from_secs(10),
            Some(Duration::from_secs(355)),
            paused,
            now,
            None,
        )
    }

    #[test]
    fn activities_show_title_artist_and_times() {
        let a = song(false);
        assert_eq!(a.details, "Bohemian Rhapsody");
        assert_eq!(a.state.as_deref(), Some("Queen"));
        assert_eq!(a.start_ms, Some(990_000));
        assert_eq!(a.end_ms, Some(1_345_000));
        let json = a.to_json();
        assert_eq!(json["type"], 2);
        assert_eq!(json["timestamps"]["end"], 1_345_000);
        assert_eq!(json["assets"]["large_image"], LOGO);
        assert_eq!(json["buttons"][0]["label"], "Get ampli");
        assert_eq!(json["buttons"][0]["url"], "https://github.com/jaxx/ampli");

        let paused = song(true);
        assert_eq!(paused.state.as_deref(), Some("Queen (paused)"));
        assert_eq!(paused.to_json().get("timestamps"), None);

        // A stream: "Artist - Title" announced, no end.
        let mut radio = Track::new(Location::Url("http://radio/".into()));
        radio.title = Some("Daft Punk - One More Time".into());
        let a = Activity::new(
            &radio,
            Duration::from_secs(5),
            Some(Duration::from_secs(9)),
            false,
            UNIX_EPOCH,
            None,
        );
        assert_eq!(
            (a.details.as_str(), a.state.as_deref()),
            ("One More Time", Some("Daft Punk"))
        );
        assert_eq!(a.end_ms, None);

        // A station from the directory: its logo and name, ampli's logo in the corner, and a
        // link to its website.
        let mut station = About {
            name: "Jazz FM".into(),
            image: Some("https://x/logo.png".into()),
            homepage: Some("https://jazz.example".into()),
        };
        let with = |station: &About| {
            Activity::new(
                &radio,
                Duration::ZERO,
                None,
                false,
                UNIX_EPOCH,
                Some(station),
            )
            .to_json()
        };
        let json = with(&station);
        assert_eq!(json["assets"]["large_image"], "https://x/logo.png");
        assert_eq!(json["assets"]["large_text"], "Jazz FM");
        assert_eq!(json["assets"]["small_image"], LOGO);
        assert_eq!(json["buttons"][0]["url"], "https://jazz.example");
        assert_eq!(json["buttons"][1]["label"], "Get ampli");
        // Without a logo, ampli's stands in, still named for the station.
        station.image = None;
        let json = with(&station);
        assert_eq!(json["assets"]["large_image"], LOGO);
        assert_eq!(json["assets"]["large_text"], "Jazz FM");
        assert_eq!(json["assets"].get("small_image"), None);

        // Discord's limits on text.
        assert_eq!(text("x"), "x ");
        assert_eq!(text(&"a".repeat(300)).len(), 128);
    }

    #[test]
    fn small_clock_drift_is_the_same_song_a_seek_is_not() {
        let a = song(false);
        let mut b = a.clone();
        b.start_ms = b.start_ms.map(|s| s + 500);
        assert!(a.same_as(&b));
        b.start_ms = b.start_ms.map(|s| s + 30_000);
        assert!(!a.same_as(&b));
        assert!(!a.same_as(&song(true)));
    }

    #[test]
    fn handshake_then_activities_with_pings_answered() {
        let mut discord = FakeDiscord::default();
        handshake(&mut discord, "123").unwrap();
        set_activity(&mut discord, Some(&song(false)), 1).unwrap();
        set_activity(&mut discord, None, 2).unwrap();
        let sent = discord.sent.lock().unwrap();
        let ops: Vec<u32> = sent.iter().map(|(op, _)| *op).collect();
        assert_eq!(ops, [OP_HANDSHAKE, OP_PONG, OP_FRAME, OP_FRAME]);
        assert_eq!(sent[0].1, json!({"v": 1, "client_id": "123"}));
        assert_eq!(sent[2].1["cmd"], "SET_ACTIVITY");
        assert_eq!(
            sent[2].1["args"]["activity"]["details"],
            "Bohemian Rhapsody"
        );
        assert_eq!(
            sent[3].1["args"]["activity"],
            Value::Null,
            "None clears the status"
        );

        let err = handshake(&mut FakeDiscord::default(), "999").unwrap_err();
        assert!(err.to_string().contains("Invalid Client ID"), "{err}");
    }

    thread_local! {
        static DISCORD: std::cell::RefCell<Option<FakeDiscord>> = const { std::cell::RefCell::new(None) };
    }

    fn fake_connect() -> io::Result<Box<dyn Conn>> {
        DISCORD
            .with(|d| d.borrow().clone())
            .map(|d| Box::new(d) as Box<dyn Conn>)
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    #[test]
    fn the_worker_keeps_to_the_rate_limit_and_finds_discord_again() {
        let mut worker = Worker::new("123", fake_connect);
        let t0 = Instant::now();
        let show = |worker: &mut Worker, activity: Option<Activity>| {
            worker.wanted = activity;
            worker.sent = false;
        };

        // Discord isn't running: try again later.
        show(&mut worker, Some(song(false)));
        assert_eq!(worker.step(t0), RETRY);
        assert!(!worker.sent);

        // Discord started.
        let discord = FakeDiscord::default();
        DISCORD.with(|d| *d.borrow_mut() = Some(discord.clone()));
        assert_eq!(worker.step(t0 + RETRY), Duration::from_secs(3600));
        assert!(worker.sent);
        let frames = || {
            discord
                .sent
                .lock()
                .unwrap()
                .iter()
                .filter(|(op, _)| *op == OP_FRAME)
                .count()
        };
        assert_eq!(frames(), 1);

        // A change soon after waits out the rate limit.
        show(&mut worker, Some(song(true)));
        assert_eq!(
            worker.step(t0 + RETRY + Duration::from_secs(1)),
            Duration::from_secs(3)
        );
        assert_eq!(frames(), 1);
        worker.step(t0 + RETRY + MIN_GAP);
        assert_eq!(frames(), 2);

        // Discord quit: the change is shown once it is back.
        *discord.gone.lock().unwrap() = true;
        show(&mut worker, Some(song(false)));
        assert_eq!(worker.step(t0 + RETRY * 2), Duration::ZERO);
        assert!(worker.conn.is_none());
        *discord.gone.lock().unwrap() = false;
        worker.step(t0 + RETRY * 2);
        assert!(worker.sent);
        assert_eq!(frames(), 3);
        let handshakes = discord
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| *op == OP_HANDSHAKE)
            .count();
        assert_eq!(handshakes, 2);

        // Stopping clears the status; with Discord gone there is nothing to clear.
        worker.last_sent = None;
        show(&mut worker, None);
        worker.step(t0 + RETRY * 3);
        let last = discord.sent.lock().unwrap().last().unwrap().1.clone();
        assert_eq!(last["args"]["activity"], Value::Null);
        worker.conn = None;
        DISCORD.with(|d| *d.borrow_mut() = None);
        show(&mut worker, None);
        assert_eq!(worker.step(t0 + RETRY * 4), Duration::from_secs(3600));
        assert!(worker.sent);
    }

    /// ampli's own application id is known to Discord.
    #[test]
    #[ignore = "needs Discord running"]
    fn live_discord_knows_ampli() {
        let mut conn = connect().expect("Discord running");
        handshake(&mut conn, CLIENT_ID.unwrap()).unwrap();
        let _ = write_frame(&mut conn, OP_CLOSE, &json!({}));
    }

    /// Shows a test status for 15 s and prints Discord's answer.
    #[test]
    #[ignore = "shows a status on the Discord running here"]
    fn live_discord_shows_a_status() {
        let mut conn = connect().expect("Discord running");
        handshake(&mut conn, CLIENT_ID.unwrap()).unwrap();
        let mut track = Track::new(Location::File("/m/x.flac".into()));
        track.artist = Some("ampli".into());
        track.title = Some("Test".into());
        let activity = Activity::new(
            &track,
            Duration::ZERO,
            Some(Duration::from_secs(15)),
            false,
            SystemTime::now(),
            None,
        );
        let command = json!({"cmd": "SET_ACTIVITY", "args": {"pid": std::process::id(), "activity": activity.to_json()}, "nonce": "1"});
        write_frame(&mut conn, OP_FRAME, &command).unwrap();
        eprintln!("answer: {}", read_answer(&mut conn).unwrap());
        std::thread::sleep(Duration::from_secs(15));
        set_activity(&mut conn, None, 2).unwrap();
    }

    /// Against the Discord running on this computer, with an application id that doesn't
    /// exist: Discord refuses the handshake, so nothing is ever shown.
    #[test]
    #[ignore = "needs Discord running"]
    fn live_discord_refuses_an_unknown_application() {
        let mut conn = connect().expect("Discord running");
        let err = handshake(&mut conn, "1").unwrap_err();
        eprintln!("{err}");
        assert_eq!(err.kind(), io::ErrorKind::ConnectionAborted);
    }
}
