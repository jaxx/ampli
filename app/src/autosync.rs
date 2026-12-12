//! Auto-sync: finds where a radio song started by listening to it. ampli recognizes the
//! sung words in 20-second windows of what is playing (Whisper, on this computer, through
//! `ampli-speech`), finds them in the lyrics and so the song's start (`LyricsAligner`). A
//! start two different lines agree on is shown at once; a second window confirms it.
//!
//! Off by default. Switched on, the speech model (290 MB) is downloaded into the config
//! folder's `models` folder; nothing else leaves the computer, and nothing is heard while
//! the lyrics window is closed or the song is not a stream with synced lyrics.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ampli_audio::StreamResampler;
use ampli_core::{Heard, LyricsAligner, SongStart};
use ampli_speech::{MODEL_FILES, Model, ModelFile, SAMPLE_RATE, Transcript};
use sha2::{Digest, Sha256};

use crate::lyrics::SyncTarget;

/// Audio recognized at a time.
const WINDOW: Duration = Duration::from_secs(20);
/// Windows heard for one song before giving up (a song with long instrumental parts, or
/// words Whisper doesn't catch).
const MAX_WINDOWS: usize = 6;
/// Whisper occasionally loops for a long time: what it found by then is used.
const TIME_LIMIT: Duration = Duration::from_secs(20);
/// How far before its announcement (the title change) an announced song may have started,
/// as its lyrics count: stations send titles late, and radio edits cut the intros the
/// lyrics are timed with. Heard on Heart 80s: 25 and 30 s.
const BEFORE_ANNOUNCED_MS: i64 = 90_000;
/// How far after: titles come early by about the 2 s the decoder reads ahead.
const AFTER_ANNOUNCED_MS: i64 = 15_000;
/// The model (about 300 MB of memory) is let go after this long unused.
const UNLOAD_AFTER: Duration = Duration::from_secs(300);
/// Played audio and the playback position may drift apart this much before the window is
/// started again (a pause in the frames, e.g. while a window is dragged).
const MAX_DRIFT_MS: i64 = 400;

/// What the GUI hands over each frame.
#[derive(Debug)]
pub struct Frame<'a> {
    /// The preference is on.
    pub enabled: bool,
    pub online: bool,
    pub target: Option<SyncTarget>,
    /// Mono audio just played, at `rate`, ending at `position`.
    pub played: &'a [f32],
    pub rate: u32,
    pub position: Duration,
}

/// What came of a frame.
#[derive(Debug, Default)]
pub struct Outcome {
    /// A song's start was heard (song key, start).
    pub heard: Option<(String, SongStart)>,
    /// Listening to the target song.
    pub listening: bool,
    /// For the main window's title.
    pub message: Option<String>,
    /// Turn the preference off (the model can't be had).
    pub disable: bool,
}

enum ModelState {
    /// Not looked for yet.
    Unknown,
    Missing,
    Downloading {
        events: Receiver<Download>,
        cancel: Arc<AtomicBool>,
    },
    Present,
}

enum Download {
    Progress(u64),
    Done(Result<(), String>),
}

/// The song being listened to.
struct Listening {
    key: String,
    aligner: LyricsAligner,
    windows: usize,
    reported: Option<SongStart>,
    /// The language of the first window whose words were found in the lyrics: Whisper
    /// guesses it anew for each window otherwise, and guesses wrong over music.
    language: Option<String>,
    done: bool,
}

/// A window's recognition result.
struct Recognized {
    key: String,
    start_ms: i64,
    result: Result<Transcript, String>,
}

pub struct AutoSync {
    dir: Option<PathBuf>,
    client: ampli_net::Client,
    state: ModelState,
    /// Loaded by the first window that needs it, on the worker thread.
    model: Arc<Mutex<Option<Model>>>,
    results: (Sender<Recognized>, Receiver<Recognized>),
    busy: bool,
    last_used: Instant,
    collector: Collector,
    song: Option<Listening>,
}

impl std::fmt::Debug for AutoSync {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutoSync").finish_non_exhaustive()
    }
}

impl AutoSync {
    pub fn new(client: ampli_net::Client, config_dir: Option<&Path>) -> Self {
        AutoSync {
            dir: config_dir.map(|d| d.join("models").join("whisper-base")),
            client,
            state: ModelState::Unknown,
            model: Arc::new(Mutex::new(None)),
            results: channel(),
            busy: false,
            last_used: Instant::now(),
            collector: Collector::default(),
            song: None,
        }
    }

    pub fn tick(&mut self, frame: Frame<'_>) -> Outcome {
        let mut out = Outcome::default();
        if !frame.enabled {
            self.stop();
            return out;
        }
        if !self.model_ready(frame.online, &mut out) {
            return out;
        }
        self.take_results(&mut out);
        self.follow(frame.target);
        let Some(song) = self.song.as_ref().filter(|s| !s.done) else {
            self.collector.clear();
            self.unload_when_idle();
            return out;
        };
        out.listening = true;
        let (key, language) = (song.key.clone(), song.language.clone());
        let position_ms = frame.position.as_millis() as i64;
        self.collector.push(frame.played, frame.rate, position_ms);
        if self.busy {
            // The next window waits for this one: keep its newest part.
            self.collector.keep_last(WINDOW);
        } else if let Some((start_ms, pcm)) = self.collector.take(WINDOW) {
            self.recognize(key, language, start_ms, pcm);
        }
        out
    }

    /// Whether the model is on disk; looks, downloads and reports as needed.
    fn model_ready(&mut self, online: bool, out: &mut Outcome) -> bool {
        let Some(dir) = self.dir.clone() else {
            out.message = Some("Auto-sync needs a settings folder for its speech model".into());
            out.disable = true;
            return false;
        };
        self.state = match std::mem::replace(&mut self.state, ModelState::Unknown) {
            ModelState::Unknown if model_present(&dir) => ModelState::Present,
            ModelState::Unknown => ModelState::Missing,
            state => state,
        };
        let total_mb = total_size() / 1_000_000;
        self.state = match std::mem::replace(&mut self.state, ModelState::Unknown) {
            ModelState::Missing if !online => {
                out.message =
                    Some("Auto-sync needs online services on to download its speech model".into());
                out.disable = true;
                ModelState::Missing
            }
            ModelState::Missing => {
                let (events, receiver) = channel();
                let cancel = Arc::new(AtomicBool::new(false));
                let (client, stop) = (self.client.clone(), Arc::clone(&cancel));
                spawn("model-download", move || {
                    let result = download_model(&client, &dir, &events, &stop);
                    let _ = events.send(Download::Done(result));
                });
                out.message = Some(format!(
                    "Downloading the speech model for auto-sync ({total_mb} MB)..."
                ));
                ModelState::Downloading {
                    events: receiver,
                    cancel,
                }
            }
            ModelState::Downloading { events, cancel } => loop {
                match events.try_recv() {
                    Ok(Download::Progress(bytes)) => {
                        out.message = Some(format!(
                            "Speech model: {} of {total_mb} MB",
                            bytes / 1_000_000
                        ));
                    }
                    Ok(Download::Done(Ok(()))) => {
                        out.message =
                            Some("Speech model ready: radio lyrics now sync by listening".into());
                        break ModelState::Present;
                    }
                    Ok(Download::Done(Err(e))) => {
                        out.message = Some(format!("Cannot download the speech model: {e}"));
                        out.disable = true;
                        break ModelState::Unknown;
                    }
                    Err(TryRecvError::Empty) => break ModelState::Downloading { events, cancel },
                    Err(TryRecvError::Disconnected) => break ModelState::Unknown,
                }
            },
            state => state,
        };
        matches!(self.state, ModelState::Present)
    }

    /// Picks up finished windows and decides.
    fn take_results(&mut self, out: &mut Outcome) {
        while let Ok(done) = self.results.1.try_recv() {
            self.busy = false;
            self.last_used = Instant::now();
            let Some(song) = self.song.as_mut().filter(|s| s.key == done.key) else {
                continue;
            };
            let transcript = match done.result {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("auto-sync: {e}");
                    out.message = Some(format!("Auto-sync: {e}"));
                    song.done = true;
                    continue;
                }
            };
            let heard: Vec<Heard> = transcript
                .segments
                .iter()
                .map(|s| Heard {
                    at_ms: done.start_ms + s.start.as_millis() as i64,
                    text: s.text.clone(),
                })
                .collect();
            if song.aligner.add_window(&heard) > 0 && song.language.is_none() {
                song.language = Some(transcript.language.clone());
            }
            song.windows += 1;
            let start = song.aligner.start();
            if start.is_some() && start != song.reported {
                song.reported = start;
                out.heard = start.map(|s| (song.key.clone(), s));
            }
            song.done = start.is_some_and(|s| s.confirmed) || song.windows >= MAX_WINDOWS;
        }
    }

    /// Starts listening to a new song (or stops when there is none).
    fn follow(&mut self, target: Option<SyncTarget>) {
        let Some(target) = target else {
            self.song = None;
            return;
        };
        if self.song.as_ref().is_some_and(|s| s.key == target.key) {
            return;
        }
        // Audio from before belongs to the previous song.
        self.collector.clear();
        self.song = Some(Listening {
            aligner: LyricsAligner::new(&target.lyrics, announced_range(target.around)),
            key: target.key,
            windows: 0,
            reported: None,
            language: None,
            done: false,
        });
    }

    fn recognize(&mut self, key: String, language: Option<String>, start_ms: i64, pcm: Vec<f32>) {
        let (model, dir, results) = (
            Arc::clone(&self.model),
            self.dir.clone().unwrap_or_default(),
            self.results.0.clone(),
        );
        self.busy = true;
        self.last_used = Instant::now();
        spawn("auto-sync", move || {
            let result = transcribe(&model, &dir, &pcm, language.as_deref());
            let _ = results.send(Recognized {
                key,
                start_ms,
                result,
            });
        });
    }

    fn unload_when_idle(&mut self) {
        if !self.busy
            && self.last_used.elapsed() > UNLOAD_AFTER
            && let Ok(mut model) = self.model.try_lock()
        {
            *model = None;
        }
    }

    /// Switched off: stops downloading and listening, and lets the model go.
    fn stop(&mut self) {
        if let ModelState::Downloading { cancel, .. } = &self.state {
            cancel.store(true, Ordering::Relaxed);
            self.state = ModelState::Unknown;
        }
        self.song = None;
        self.collector.clear();
        if !self.busy
            && let Ok(mut model) = self.model.try_lock()
        {
            *model = None;
        }
    }
}

/// Recognizes one window (on a worker thread), loading the model first if needed.
fn transcribe(
    model: &Mutex<Option<Model>>,
    dir: &Path,
    pcm: &[f32],
    language: Option<&str>,
) -> Result<Transcript, String> {
    let mut slot = model
        .lock()
        .map_err(|_| "the speech model failed earlier")?;
    if slot.is_none() {
        *slot = Some(Model::load(dir).map_err(|e| e.to_string())?);
    }
    let model = slot.as_mut().ok_or("no speech model")?;
    model
        .transcribe(pcm, language, TIME_LIMIT)
        .map_err(|e| e.to_string())
}

/// Played audio gathered into a window at Whisper's sample rate, with where in the stream it
/// starts.
#[derive(Default)]
struct Collector {
    resampler: Option<StreamResampler>,
    pcm: Vec<f32>,
    /// Stream position of the first sample, in milliseconds.
    start_ms: i64,
    /// Input frames fed since `start_ms`, at the input rate.
    fed: u64,
}

impl Collector {
    fn clear(&mut self) {
        self.resampler = None;
        self.pcm.clear();
        self.fed = 0;
    }

    /// Adds `played` (mono, at `rate`), which ends at `position_ms`.
    fn push(&mut self, played: &[f32], rate: u32, position_ms: i64) {
        if played.is_empty() || rate == 0 {
            return;
        }
        let played_ms = played.len() as i64 * 1000 / i64::from(rate);
        let expected = self.start_ms + (self.fed as i64 * 1000 / i64::from(rate)) + played_ms;
        let stale = self
            .resampler
            .as_ref()
            .is_none_or(|r| r.from_rate() != rate);
        if stale || (expected - position_ms).abs() > MAX_DRIFT_MS {
            self.clear();
            match StreamResampler::new(rate, SAMPLE_RATE, 1) {
                Ok(r) => self.resampler = Some(r),
                Err(e) => {
                    eprintln!("auto-sync: {e}");
                    return;
                }
            }
            self.start_ms = position_ms - played_ms;
        }
        if let Some(resampler) = &mut self.resampler {
            self.fed += played.len() as u64;
            if let Err(e) = resampler.process(played, &mut self.pcm) {
                eprintln!("auto-sync: {e}");
                self.clear();
            }
        }
    }

    fn window_len(window: Duration) -> usize {
        (window.as_secs_f64() * f64::from(SAMPLE_RATE)) as usize
    }

    /// A full window, if there is one, and where it started.
    fn take(&mut self, window: Duration) -> Option<(i64, Vec<f32>)> {
        let n = Self::window_len(window);
        if self.pcm.len() < n {
            return None;
        }
        let start = self.start_ms;
        let pcm: Vec<f32> = self.pcm.drain(..n).collect();
        self.advance(n);
        Some((start, pcm))
    }

    /// Drops all but the newest `window` of audio.
    fn keep_last(&mut self, window: Duration) {
        let excess = self.pcm.len().saturating_sub(Self::window_len(window));
        if excess > 0 {
            self.pcm.drain(..excess);
            self.advance(excess);
        }
    }

    /// `n` samples (at Whisper's rate) left the front.
    fn advance(&mut self, n: usize) {
        let Some(rate) = self.resampler.as_ref().map(StreamResampler::from_rate) else {
            return;
        };
        let ms = n as i64 * 1000 / i64::from(SAMPLE_RATE);
        self.start_ms += ms;
        let frames = (ms * i64::from(rate) / 1000) as u64;
        self.fed = self.fed.saturating_sub(frames);
    }
}

/// The starts allowed for a song announced at `around` (stream milliseconds).
fn announced_range(around: Option<i64>) -> Option<(i64, i64)> {
    around.map(|a| (a - BEFORE_ANNOUNCED_MS, a + AFTER_ANNOUNCED_MS))
}

fn total_size() -> u64 {
    MODEL_FILES.iter().map(|f| f.size).sum()
}

fn model_present(dir: &Path) -> bool {
    MODEL_FILES.iter().all(|f| file_present(dir, f))
}

fn file_present(dir: &Path, file: &ModelFile) -> bool {
    std::fs::metadata(dir.join(file.name)).is_ok_and(|m| m.len() == file.size)
}

/// Downloads the model files that are missing, checking each one's SHA-256.
fn download_model(
    client: &ampli_net::Client,
    dir: &Path,
    events: &Sender<Download>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let mut done = 0;
    for file in &MODEL_FILES {
        if !file_present(dir, file) {
            let part = dir.join(format!("{}.part", file.name));
            let result = download_file(client, file, &part, done, events, cancel);
            if result.is_err() {
                let _ = std::fs::remove_file(&part);
            }
            result?;
            std::fs::rename(&part, dir.join(file.name))
                .map_err(|e| format!("cannot save {}: {e}", file.name))?;
        }
        done += file.size;
    }
    Ok(())
}

fn download_file(
    client: &ampli_net::Client,
    file: &ModelFile,
    part: &Path,
    before: u64,
    events: &Sender<Download>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let out = std::fs::File::create(part).map_err(|e| format!("cannot save {}: {e}", file.name))?;
    let mut sink = Sink {
        out: std::io::BufWriter::new(out),
        hasher: Sha256::new(),
        written: 0,
        before,
        reported: 0,
        events,
        cancel,
    };
    client
        .download_to(file.url, &mut sink)
        .map_err(|e| e.to_string())?;
    sink.out
        .flush()
        .map_err(|e| format!("cannot save {}: {e}", file.name))?;
    let digest: String = sink
        .hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if digest != file.sha256 {
        return Err(format!("{} arrived damaged", file.name));
    }
    Ok(())
}

/// Writes a download to its file while hashing it, telling how far it is every 5 MB.
struct Sink<'a> {
    out: std::io::BufWriter<std::fs::File>,
    hasher: Sha256,
    written: u64,
    /// Bytes of the earlier files.
    before: u64,
    reported: u64,
    events: &'a Sender<Download>,
    cancel: &'a AtomicBool,
}

impl Write for Sink<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("cancelled"));
        }
        self.out.write_all(buf)?;
        self.hasher.update(buf);
        self.written += buf.len() as u64;
        if self.written - self.reported >= 5 << 20 {
            self.reported = self.written;
            let _ = self
                .events
                .send(Download::Progress(self.before + self.written));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        eprintln!("cannot start {name}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// `secs` of audio as the GUI would hand it over, a frame (33 ms) at a time, the
    /// position starting at `from_ms`.
    fn play(collector: &mut Collector, from_ms: i64, secs: f64) {
        let frame = (RATE as f64 * 0.033) as usize;
        let frames = (secs / 0.033) as usize;
        let samples = vec![0.1f32; frame];
        let mut fed = 0u64;
        for _ in 0..frames {
            fed += frame as u64;
            let position = from_ms + (fed * 1000 / u64::from(RATE)) as i64;
            collector.push(&samples, RATE, position);
        }
    }

    #[test]
    fn windows_know_where_in_the_stream_they_start() {
        let mut c = Collector::default();
        play(&mut c, 5_000, 21.0);
        let (start, pcm) = c.take(WINDOW).expect("a full window");
        assert_eq!(start, 5_000);
        assert_eq!(pcm.len(), 20 * 16_000);
        assert!(c.take(WINDOW).is_none());
        // The next window goes on from there.
        play(&mut c, 26_000 - 30, 20.0);
        let (start, _) = c.take(WINDOW).expect("a second window");
        assert!((start - 25_000).abs() < 50, "{start}");
    }

    #[test]
    fn a_jump_in_the_position_starts_the_window_again() {
        let mut c = Collector::default();
        play(&mut c, 0, 10.0);
        // The frames stalled for two seconds (audio dropped): what came before is useless.
        play(&mut c, 12_000, 15.0);
        assert!(c.take(WINDOW).is_none());
        play(&mut c, 27_000, 6.0);
        let (start, _) = c.take(WINDOW).expect("a window after the gap");
        assert!((start - 12_000).abs() < 50, "{start}");
    }

    #[test]
    fn while_busy_only_the_newest_window_is_kept() {
        let mut c = Collector::default();
        play(&mut c, 0, 30.0);
        c.keep_last(WINDOW);
        let (start, _) = c.take(WINDOW).expect("a window");
        assert!((start - 10_000).abs() < 100, "{start}");
    }

    #[test]
    fn an_announced_song_may_have_started_well_before_its_title() {
        // Heart 80s: "It's Raining Men" announced at 129.1 s, its lyrics put the start at
        // 99.4 s (the radio edit has no 30 s intro); "Don't Stop Believin'" 380.6 s and 355.3 s.
        for (announced, start) in [(129_060, 99_455), (380_590, 355_265)] {
            let (from, to) = announced_range(Some(announced)).unwrap();
            assert!((from..=to).contains(&start));
        }
        // Not a chorus a minute and a half on.
        let (_, to) = announced_range(Some(129_060)).unwrap();
        assert!(to < 129_060 + 30_000);
        assert_eq!(announced_range(None), None);
    }

    #[test]
    fn the_model_files_are_pinned_and_checked() {
        for file in &MODEL_FILES {
            assert!(
                file.url
                    .starts_with("https://huggingface.co/openai/whisper-base/resolve/")
            );
            assert!(file.url.ends_with(file.name));
            assert_eq!(file.sha256.len(), 64);
        }
        assert!(total_size() > 280_000_000);
    }

    /// Listens to a radio recording with the real model, as the GUI would. Run by hand:
    /// `AMPLI_SPEECH_MODEL=<model folder> AMPLI_SYNC_CLIP=<audio> AMPLI_SYNC_LRC=<lrc>
    /// cargo test --release -p ampli hears_a_recording -- --ignored --nocapture`. The clip is
    /// taken as tuned in at its start; prints the song start found, window by window.
    #[test]
    #[ignore = "needs the speech model and a recording"]
    fn hears_a_recording() {
        let var = |name| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        let model = PathBuf::from(var("AMPLI_SPEECH_MODEL"));
        let lyrics =
            ampli_core::Lyrics::parse(&std::fs::read_to_string(var("AMPLI_SYNC_LRC")).unwrap());
        let mut decoder = ampli_audio::Decoder::open(Path::new(&var("AMPLI_SYNC_CLIP"))).unwrap();
        let (mut chunk, mut mono, mut rate) = (Vec::new(), Vec::new(), 0);
        while let Some(spec) = decoder.next_chunk(&mut chunk).unwrap() {
            rate = spec.sample_rate;
            mono.extend(
                chunk
                    .chunks(spec.channels)
                    .map(|f| f.iter().sum::<f32>() / f.len() as f32),
            );
        }
        let slot = Mutex::new(None);
        let mut aligner = LyricsAligner::new(&lyrics, None);
        let mut collector = Collector::default();
        let frame = (rate as usize) / 30;
        for (i, played) in mono.chunks(frame).enumerate() {
            let position = ((i * frame + played.len()) as u64 * 1000 / u64::from(rate)) as i64;
            collector.push(played, rate, position);
            let Some((start_ms, pcm)) = collector.take(WINDOW) else {
                continue;
            };
            let started = Instant::now();
            let transcript = transcribe(&slot, &model, &pcm, None).unwrap();
            let heard: Vec<Heard> = transcript
                .segments
                .iter()
                .map(|s| Heard {
                    at_ms: start_ms + s.start.as_millis() as i64,
                    text: s.text.clone(),
                })
                .collect();
            aligner.add_window(&heard);
            println!(
                "window at {start_ms} ms ({:.1?}): {heard:?}",
                started.elapsed()
            );
            println!("  song start: {:?}", aligner.start());
        }
    }
}
