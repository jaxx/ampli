//! ampli: a classic-skin-compatible music player.
//!
//! Phase 1 frontend: a line-based command-line player. The skinned UI replaces it in phase 2.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ampli_audio::{Event, PlayState, Player, QueuedTrack, SUPPORTED_EXTENSIONS, Status};
use ampli_core::{
    Advance, EQ_BANDS_HZ, EntryId, Location, Playlist, PlaylistFormat, RepeatMode, Track,
    decode_text, format_time,
};
use anyhow::{Context, Result, bail};

const HELP: &str = "\
Commands (type one, then Enter):
  z  previous    x  play/restart   c  pause/resume   v  stop   b  next
  [  back 5s     ]  forward 5s     g <m:ss>  go to position
  +  volume up   -  volume down    bal <-100..100>  balance
  s  toggle shuffle                r  cycle repeat (off/all/one)
  l  list playlist                 p <n>  play entry n
  eq            show equalizer     eq on|off
  eq pre <dB>   set preamp         eq <band 1-10> <dB>  set a band
  i  now playing                   h  help          q  quit";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "ampli {}\n\nUsage: ampli <files, folders or playlists>...\n\n{HELP}",
            ampli_core::VERSION
        );
        return Ok(());
    }

    let mut playlist = Playlist::new();
    for arg in &args {
        add_argument(&mut playlist, arg);
    }
    if playlist.is_empty() {
        bail!("nothing playable found");
    }

    let player = Player::new().context("cannot open the audio output")?;
    let (rate, channels) = player.output_format();
    println!(
        "ampli {}: {} tracks, output {rate} Hz / {channels} ch. Type h for help.",
        ampli_core::VERSION,
        playlist.len()
    );
    let mut app = App {
        player,
        playlist,
        shown: None,
        failures: 0,
        starting: false,
        volume: 0.8,
    };
    app.player.set_volume(app.volume);
    if let Some(first) = app.playlist.advance(Advance::Manual) {
        app.play_entry(first);
    }

    let lines = spawn_stdin_reader();
    let mut stdin_open = true;
    loop {
        if stdin_open {
            match lines.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => {
                    if !app.command(line.trim()) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                // No interactive input (e.g. piped): just play to the end.
                Err(RecvTimeoutError::Disconnected) => stdin_open = false,
            }
        } else {
            std::thread::sleep(Duration::from_millis(100));
        }
        app.poll();
        if !stdin_open && !app.starting && app.player.status().state == PlayState::Stopped {
            break;
        }
    }
    Ok(())
}

fn spawn_stdin_reader() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

/// Adds a file, a folder (recursively) or a playlist file to the playlist.
fn add_argument(playlist: &mut Playlist, arg: &str) {
    let path = match Location::parse(arg, None) {
        Location::File(path) => path,
        Location::Url(url) => {
            eprintln!("skipping {url}: internet streams arrive in a later version");
            return;
        }
    };
    if path.is_dir() {
        let mut files = Vec::new();
        collect_audio_files(&path, &mut files);
        files.sort();
        for file in files {
            playlist.push(Track::new(Location::File(file)));
        }
    } else if let Some(format) = PlaylistFormat::from_path(&path) {
        let text = match std::fs::read(&path) {
            Ok(bytes) => decode_text(&bytes),
            Err(e) => {
                eprintln!("cannot read {}: {e}", path.display());
                return;
            }
        };
        let base = path.parent().unwrap_or(Path::new("."));
        let mut skipped_streams = 0;
        for track in format.parse(&text, base) {
            match track.location {
                Location::File(_) => {
                    playlist.push(track);
                }
                Location::Url(_) => skipped_streams += 1,
            }
        }
        if skipped_streams > 0 {
            eprintln!(
                "skipped {skipped_streams} internet streams in {}",
                path.display()
            );
        }
    } else if path.is_file() {
        playlist.push(Track::new(Location::File(path)));
    } else {
        eprintln!("not found: {}", path.display());
    }
}

fn collect_audio_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_audio_files(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| SUPPORTED_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        {
            out.push(path);
        }
    }
}

struct App {
    player: Player,
    playlist: Playlist,
    /// The track last reported as playing, to detect changes.
    shown: Option<EntryId>,
    /// Consecutive tracks that failed to play, to stop when nothing in the playlist works.
    failures: usize,
    /// A track was requested but is not audible yet. `play` is asynchronous, so the player
    /// briefly reports Stopped after it.
    starting: bool,
    volume: f32,
}

impl App {
    fn queued(&self, id: EntryId) -> Option<QueuedTrack> {
        match &self.playlist.get(id)?.track.location {
            Location::File(path) => Some((id, path.clone())),
            Location::Url(_) => None,
        }
    }

    fn next_queued(&self) -> Option<QueuedTrack> {
        self.playlist
            .peek_next(Advance::Auto)
            .and_then(|id| self.queued(id))
    }

    fn play_entry(&mut self, id: EntryId) {
        self.playlist.set_current(id);
        if let Some(track) = self.queued(id) {
            self.starting = true;
            self.player.play(track, self.next_queued());
        }
    }

    fn title(&self, id: EntryId) -> String {
        self.playlist
            .get(id)
            .map_or_else(|| "?".into(), |e| e.track.display_title())
    }

    /// Handles player events and reports track changes. Call regularly.
    fn poll(&mut self) {
        let events: Vec<Event> = self.player.events().collect();
        for event in events {
            match event {
                Event::TrackFailed { id, error } => self.skip_failed(id, &error),
                Event::OutputError(error) => eprintln!("audio output: {error}"),
            }
        }

        let status = self.player.status();
        if status.track.is_some() {
            self.starting = false;
        }
        if status.track == self.shown {
            return;
        }
        match status.track {
            Some(id) => {
                self.failures = 0;
                self.playlist.set_current(id);
                if let (Some(info), Some(entry)) = (&status.info, self.playlist.get_mut(id)) {
                    if let Some(title) = info.display_title() {
                        entry.track.title = Some(title);
                    }
                    entry.track.duration = info.duration.or(entry.track.duration);
                }
                self.print_status(&status);
                // Queue what follows, for a gapless transition.
                self.player.set_next(self.next_queued());
            }
            None if self.shown.is_some() => println!("Stopped."),
            None => {}
        }
        self.shown = status.track;
    }

    fn skip_failed(&mut self, id: EntryId, error: &str) {
        eprintln!("cannot play {}: {error}", self.title(id));
        self.failures += 1;
        if self.failures >= self.playlist.len() {
            eprintln!("nothing in the playlist can be played");
            self.starting = false;
            self.player.stop();
            return;
        }
        self.playlist.set_current(id);
        let Some(next) = self.playlist.peek_next(Advance::Manual) else {
            self.starting = false;
            return;
        };
        if self.player.status().state == PlayState::Stopped {
            self.playlist.set_current(next);
            self.play_entry(next);
        } else {
            // The previous track is still audible: continue after it.
            self.player.set_next(self.queued(next));
        }
    }

    fn print_status(&self, status: &Status) {
        let Some(id) = status.track else {
            println!("Stopped.");
            return;
        };
        let number = self.playlist.index_of(id).map_or(0, |i| i + 1);
        let duration = status.info.as_ref().and_then(|i| i.duration);
        let format = status.info.as_ref().map_or(String::new(), |i| {
            format!(
                "  {:.1} kHz, {} ch",
                f64::from(i.sample_rate) / 1000.0,
                i.channels
            )
        });
        let state = match status.state {
            PlayState::Playing => "Playing",
            PlayState::Paused => "Paused",
            PlayState::Stopped => "Stopped",
        };
        println!(
            "{state} [{number}/{}] {}  {}/{}{format}",
            self.playlist.len(),
            self.title(id),
            format_time(status.position),
            duration.map_or("?".into(), format_time),
        );
    }

    /// Runs one command line. Returns `false` to quit.
    fn command(&mut self, line: &str) -> bool {
        let mut words = line.split_whitespace();
        let Some(cmd) = words.next() else {
            return true;
        };
        let args: Vec<&str> = words.collect();
        match cmd {
            "q" | "quit" => return false,
            "h" | "help" | "?" => println!("{HELP}"),
            "z" => match self.playlist.previous() {
                Some(id) => self.play_entry(id),
                None => self.player.seek(Duration::ZERO),
            },
            "b" => match self.playlist.advance(Advance::Manual) {
                Some(id) => self.play_entry(id),
                None => println!("End of playlist."),
            },
            "x" => {
                if self.player.status().state == PlayState::Paused {
                    self.player.resume();
                } else if let Some(id) = self
                    .playlist
                    .current_id()
                    .or_else(|| self.playlist.advance(Advance::Manual))
                {
                    self.play_entry(id);
                }
            }
            "c" => match self.player.status().state {
                PlayState::Playing => {
                    self.player.pause();
                    println!("Paused.");
                }
                PlayState::Paused => {
                    self.player.resume();
                    println!("Resumed.");
                }
                PlayState::Stopped => {}
            },
            "v" => self.player.stop(),
            "[" | "]" => {
                let position = self.player.status().position;
                let step = Duration::from_secs(5);
                let to = if cmd == "]" {
                    position + step
                } else {
                    position.saturating_sub(step)
                };
                self.player.seek(to);
            }
            "g" => match args.first().and_then(|a| parse_time(a)) {
                Some(to) => self.player.seek(to),
                None => println!("usage: g <m:ss>"),
            },
            "+" | "-" => {
                let step = if cmd == "+" { 0.05 } else { -0.05 };
                self.volume = (self.volume + step).clamp(0.0, 1.0);
                self.player.set_volume(self.volume);
                println!("Volume {:.0}%", self.volume * 100.0);
            }
            "bal" => match args.first().and_then(|a| a.parse::<f32>().ok()) {
                Some(b) => {
                    self.player.set_balance(b / 100.0);
                    println!("Balance {:+.0}", self.player.balance() * 100.0);
                }
                None => println!("usage: bal <-100..100>"),
            },
            "s" => {
                let enabled = !self.playlist.shuffle();
                self.playlist.set_shuffle(enabled, seed());
                println!("Shuffle {}", if enabled { "on" } else { "off" });
                self.player.set_next(self.next_queued());
            }
            "r" => {
                let next = match self.playlist.repeat() {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::Off,
                };
                self.playlist.set_repeat(next);
                println!("Repeat {next:?}");
                self.player.set_next(self.next_queued());
            }
            "l" => self.list(),
            "p" => match args.first().and_then(|a| a.parse::<usize>().ok()) {
                Some(n) if (1..=self.playlist.len()).contains(&n) => {
                    let id = self.playlist.entries()[n - 1].id;
                    self.play_entry(id);
                }
                _ => println!("usage: p <1..{}>", self.playlist.len()),
            },
            "eq" => self.eq_command(&args),
            "i" => self.print_status(&self.player.status()),
            _ => println!("unknown command {cmd:?}; type h for help"),
        }
        true
    }

    fn list(&self) {
        let current = self.playlist.current_id();
        for (i, entry) in self.playlist.entries().iter().enumerate() {
            let marker = if Some(entry.id) == current { '>' } else { ' ' };
            let duration = entry
                .track
                .duration
                .map_or(String::new(), |d| format!("  {}", format_time(d)));
            println!(
                "{marker}{:>4}. {}{duration}",
                i + 1,
                entry.track.display_title()
            );
        }
    }

    fn eq_command(&mut self, args: &[&str]) {
        let mut eq = self.player.eq();
        match args {
            [] => {}
            ["on"] => eq.enabled = true,
            ["off"] => eq.enabled = false,
            ["pre", db] => match db.parse() {
                Ok(db) => eq.preamp_db = db,
                Err(_) => return println!("usage: eq pre <dB>"),
            },
            [band, db] => match (band.parse::<usize>(), db.parse::<f32>()) {
                (Ok(band @ 1..=10), Ok(db)) => {
                    eq.bands_db[band - 1] = db;
                    eq.enabled = true;
                }
                _ => return println!("usage: eq <band 1-10> <dB>"),
            },
            _ => return println!("usage: eq [on|off|pre <dB>|<band> <dB>]"),
        }
        self.player.set_eq(eq);
        let eq = self.player.eq();
        let bands: Vec<String> = EQ_BANDS_HZ
            .iter()
            .zip(eq.bands_db)
            .enumerate()
            .map(|(i, (hz, db))| {
                let label = if *hz >= 1000.0 {
                    format!("{}k", hz / 1000.0)
                } else {
                    format!("{hz}")
                };
                format!("{}:{label}={db:+.0}", i + 1)
            })
            .collect();
        println!(
            "EQ {}  preamp {:+.0} dB  {}",
            if eq.enabled { "on" } else { "off" },
            eq.preamp_db,
            bands.join(" ")
        );
    }
}

/// Parses `m:ss`, `h:mm:ss` or plain seconds.
fn parse_time(s: &str) -> Option<Duration> {
    let mut secs = 0u64;
    for part in s.split(':') {
        secs = secs * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(secs))
}

fn seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_time_formats() {
        assert_eq!(parse_time("90"), Some(Duration::from_secs(90)));
        assert_eq!(parse_time("1:30"), Some(Duration::from_secs(90)));
        assert_eq!(parse_time("1:00:05"), Some(Duration::from_secs(3605)));
        assert_eq!(parse_time("x"), None);
    }
}
