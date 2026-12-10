//! Line-based command-line frontend (`ampli --cli`).

use std::io::BufRead;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use ampli_audio::{PlayState, Status};
use ampli_core::{Advance, EQ_BANDS_HZ, RepeatMode, format_time};

use crate::session::{Notice, Session};

pub const HELP: &str = "\
Commands (type one, then Enter):
  z  previous    x  play/restart   c  pause/resume   v  stop   b  next
  [  back 5s     ]  forward 5s     g <m:ss>  go to position
  +  volume up   -  volume down    bal <-100..100>  balance
  s  toggle shuffle                r  cycle repeat (off/all/one)
  l  list playlist                 p <n>  play entry n
  eq            show equalizer     eq on|off
  eq pre <dB>   set preamp         eq <band 1-10> <dB>  set a band
  i  now playing                   h  help          q  quit";

pub fn run(mut session: Session) {
    let (rate, channels) = session.player.output_format();
    println!(
        "ampli {}: {} tracks, output {rate} Hz / {channels} ch. Type h for help.",
        ampli_core::VERSION,
        session.playlist.len()
    );
    if let Some(first) = session.playlist.advance(Advance::Manual) {
        session.play_entry(first);
    }

    let lines = spawn_stdin_reader();
    let mut stdin_open = true;
    loop {
        if stdin_open {
            match lines.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => {
                    if !command(&mut session, line.trim()) {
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
        for notice in session.poll() {
            print_notice(&session, notice);
        }
        if !stdin_open
            && !session.is_starting()
            && session.player.status().state == PlayState::Stopped
        {
            break;
        }
    }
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

fn print_notice(session: &Session, notice: Notice) {
    match notice {
        Notice::NowPlaying(status) => print_status(session, &status),
        Notice::Stopped => println!("Stopped."),
        Notice::Failed { title, error } => eprintln!("cannot play {title}: {error}"),
        Notice::NothingPlayable => eprintln!("nothing in the playlist can be played"),
        Notice::Output(error) => eprintln!("audio output: {error}"),
        Notice::StreamTitle(title) => println!("Now: {title}"),
    }
}

fn print_status(session: &Session, status: &Status) {
    let Some(id) = status.track else {
        println!("Stopped.");
        return;
    };
    let number = session.playlist.index_of(id).map_or(0, |i| i + 1);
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
        session.playlist.len(),
        session.title(id),
        format_time(status.position),
        duration.map_or("?".into(), format_time),
    );
}

/// Runs one command line. Returns `false` to quit.
fn command(session: &mut Session, line: &str) -> bool {
    let mut words = line.split_whitespace();
    let Some(cmd) = words.next() else {
        return true;
    };
    let args: Vec<&str> = words.collect();
    match cmd {
        "q" | "quit" => return false,
        "h" | "help" | "?" => println!("{HELP}"),
        "z" => session.previous(),
        "b" => {
            if !session.next() {
                println!("End of playlist.");
            }
        }
        "x" => session.play(),
        "c" => match session.toggle_pause() {
            Some(PlayState::Paused) => println!("Paused."),
            Some(_) => println!("Resumed."),
            None => {}
        },
        "v" => session.stop(),
        "[" => session.seek_by(-5.0),
        "]" => session.seek_by(5.0),
        "g" => match args.first().and_then(|a| parse_time(a)) {
            Some(to) => session.player.seek(to),
            None => println!("usage: g <m:ss>"),
        },
        "+" | "-" => {
            let step = if cmd == "+" { 0.05 } else { -0.05 };
            session.set_volume(session.volume() + step);
            println!("Volume {:.0}%", session.volume() * 100.0);
        }
        "bal" => match args.first().and_then(|a| a.parse::<f32>().ok()) {
            Some(b) => {
                session.player.set_balance(b / 100.0);
                println!("Balance {:+.0}", session.player.balance() * 100.0);
            }
            None => println!("usage: bal <-100..100>"),
        },
        "s" => {
            let enabled = session.toggle_shuffle();
            println!("Shuffle {}", if enabled { "on" } else { "off" });
        }
        "r" => {
            let next = match session.playlist.repeat() {
                RepeatMode::Off => RepeatMode::All,
                RepeatMode::All => RepeatMode::One,
                RepeatMode::One => RepeatMode::Off,
            };
            session.set_repeat(next);
            println!("Repeat {next:?}");
        }
        "l" => list(session),
        "p" => match args.first().and_then(|a| a.parse::<usize>().ok()) {
            Some(n) if (1..=session.playlist.len()).contains(&n) => {
                let id = session.playlist.entries()[n - 1].id;
                session.play_entry(id);
            }
            _ => println!("usage: p <1..{}>", session.playlist.len()),
        },
        "eq" => eq_command(session, &args),
        "i" => print_status(session, &session.player.status()),
        _ => println!("unknown command {cmd:?}; type h for help"),
    }
    true
}

fn list(session: &Session) {
    let current = session.playlist.current_id();
    for (i, entry) in session.playlist.entries().iter().enumerate() {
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

fn eq_command(session: &mut Session, args: &[&str]) {
    let mut eq = session.player.eq();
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
    session.player.set_eq(eq);
    let eq = session.player.eq();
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

/// Parses `m:ss`, `h:mm:ss` or plain seconds.
fn parse_time(s: &str) -> Option<Duration> {
    let mut secs = 0u64;
    for part in s.split(':') {
        secs = secs * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(secs))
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
