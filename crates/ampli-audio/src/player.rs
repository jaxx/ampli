//! The player: a control handle, a decode/DSP engine thread, and the output stream.
//!
//! ```text
//!  Player (UI thread) --commands--> Engine thread --ring buffer--> audio callback
//!        ^                              |                              |
//!        +------- Timeline (mutex) <----+       consumed_frames <------+
//! ```
//!
//! The engine decodes ahead of the device by up to the ring buffer's length. To report what
//! is *audible*, the engine records a [`Timeline`] of segments ("track X starts at output frame
//! N"). The status is then derived from how many frames the callback has consumed. This is
//! also how gapless transitions are reported at the right moment.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ampli_core::{EntryId, EqSettings, Location};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use rtrb::{Consumer, Producer};

use crate::AudioError;
use crate::crossfade::Crossfader;
use crate::decoder::{ChunkSpec, Decoder, TrackInfo};
use crate::eq::Equalizer;
use crate::gain::ReplayGain;
use crate::output::{self, Output, Shared};
use crate::resample::StreamResampler;
use crate::stream::{Stream, StreamMessage};

/// How long the engine sleeps waiting for commands when it has nothing to do.
const IDLE_WAIT: Duration = Duration::from_millis(5);
/// How long a flush waits for the audio callback before giving up.
const FLUSH_TIMEOUT: Duration = Duration::from_millis(300);

/// A track to play (a file or an internet stream), identified by its playlist entry.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedTrack {
    pub id: EntryId,
    pub location: Location,
    /// Where to start: zero for the beginning (a podcast episode resumes where it was left).
    pub start: Duration,
}

impl QueuedTrack {
    pub fn new(id: EntryId, location: Location) -> Self {
        QueuedTrack {
            id,
            location,
            start: Duration::ZERO,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

/// What is audible right now.
#[derive(Debug, Clone)]
pub struct Status {
    pub state: PlayState,
    pub track: Option<EntryId>,
    pub position: Duration,
    pub info: Option<Arc<TrackInfo>>,
}

/// Things the UI should react to, delivered through [`Player::events`].
#[derive(Debug, Clone)]
pub enum Event {
    /// A track could not be opened or decoded. Playback continues with the queued next track
    /// if there was one, otherwise it stops.
    TrackFailed { id: EntryId, error: String },
    /// The audio device reported an error (e.g. it was unplugged).
    OutputError(String),
    /// An internet stream announced a new title.
    StreamTitle { id: EntryId, title: String },
}

#[derive(Debug)]
enum Command {
    Play {
        track: QueuedTrack,
        next: Option<QueuedTrack>,
    },
    SetNext(Option<QueuedTrack>),
    Seek(Duration),
    Stop,
    SetEq(EqSettings),
    SetReplayGain(ReplayGain),
    SetCrossfade(Duration),
    Shutdown,
}

/// What the player plays while casting: interleaved stereo at `sample_rate`, after volume and
/// balance, at the pace of this computer's output device. Read it from any thread.
#[derive(Clone)]
pub struct CastFeed {
    samples: Arc<Mutex<Consumer<f32>>>,
    pub sample_rate: u32,
}

impl std::fmt::Debug for CastFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CastFeed")
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

impl CastFeed {
    /// Moves what was played since the last call to `out`.
    pub fn read(&self, out: &mut Vec<f32>) {
        let mut samples = lock(&self.samples);
        let n = samples.slots();
        if let Ok(chunk) = samples.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            out.extend_from_slice(a);
            out.extend_from_slice(b);
            chunk.commit_all();
        }
    }
}

/// Plays one track at a time on the default output device, with gapless transitions to a
/// queued next track.
pub struct Player {
    commands: Sender<Command>,
    events: Receiver<Event>,
    shared: Arc<Shared>,
    timeline: Arc<Mutex<Timeline>>,
    sample_rate: u32,
    channels: usize,
    engine: Option<JoinHandle<()>>,
    eq: Mutex<EqSettings>,
    /// Played samples for visualizations.
    vis: Mutex<Consumer<f32>>,
    /// Played audio for a cast device, while casting.
    cast: Arc<Mutex<Consumer<f32>>>,
    // Declared last so the engine thread is joined before the stream stops.
    _output: Output,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player")
            .field("sample_rate", &self.sample_rate)
            .field("channels", &self.channels)
            .finish_non_exhaustive()
    }
}

impl Player {
    /// Opens the default output device and starts the engine thread.
    pub fn new() -> Result<Self, AudioError> {
        let shared = Arc::new(Shared::new());
        let timeline = Arc::new(Mutex::new(Timeline::default()));
        let (command_tx, command_rx) = crossbeam_channel::unbounded();
        let (event_tx, event_rx) = crossbeam_channel::unbounded();

        let output_events = event_tx.clone();
        let (output, producer, vis, cast) = output::open(Arc::clone(&shared), move |error| {
            let _ = output_events.send(Event::OutputError(error));
        })?;

        let engine = Engine {
            commands: command_rx,
            events: event_tx,
            producer,
            shared: Arc::clone(&shared),
            timeline: Arc::clone(&timeline),
            rate: output.sample_rate,
            channels: output.channels,
            active: None,
            next: None,
            eq: Equalizer::new(output.sample_rate, output.channels),
            replay_gain: ReplayGain::default(),
            crossfader: Crossfader::new(output.channels),
            queued_frames: 0,
            pending: Vec::new(),
            pending_pos: 0,
            native: Vec::new(),
            mapped: Vec::new(),
            resampled: Vec::new(),
            mixed: Vec::new(),
            titles: VecDeque::new(),
        };
        let engine = thread::Builder::new()
            .name("ampli-engine".into())
            .spawn(move || engine.run())?;

        Ok(Player {
            commands: command_tx,
            events: event_rx,
            shared,
            timeline,
            sample_rate: output.sample_rate,
            channels: output.channels,
            engine: Some(engine),
            eq: Mutex::new(EqSettings::default()),
            vis: Mutex::new(vis),
            cast: Arc::new(Mutex::new(cast)),
            _output: output,
        })
    }

    /// Output device format: (sample rate, channels).
    pub fn output_format(&self) -> (u32, usize) {
        (self.sample_rate, self.channels)
    }

    /// Stops whatever is playing and starts `track`. `next` is played gaplessly after it.
    pub fn play(&self, track: QueuedTrack, next: Option<QueuedTrack>) {
        self.shared.paused.store(false, Ordering::Release);
        self.send(Command::Play { track, next });
    }

    /// Sets the track to play gaplessly after the current one (`None` = stop after it).
    pub fn set_next(&self, next: Option<QueuedTrack>) {
        self.send(Command::SetNext(next));
    }

    pub fn pause(&self) {
        self.shared.paused.store(true, Ordering::Release);
    }

    pub fn resume(&self) {
        self.shared.paused.store(false, Ordering::Release);
    }

    pub fn stop(&self) {
        self.shared.paused.store(false, Ordering::Release);
        self.send(Command::Stop);
    }

    /// Seeks within the audible track. Seeking past its end moves on to the next track.
    pub fn seek(&self, to: Duration) {
        self.send(Command::Seek(to));
    }

    /// Volume from 0.0 to 1.0. The gain follows a squared curve, which sounds closer to even
    /// steps than a linear one.
    pub fn set_volume(&self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        self.shared.set_volume(volume * volume);
    }

    pub fn volume(&self) -> f32 {
        self.shared.volume().sqrt()
    }

    /// Balance from -1.0 (left only) to 1.0 (right only).
    pub fn set_balance(&self, balance: f32) {
        self.shared.set_balance(balance.clamp(-1.0, 1.0));
    }

    pub fn balance(&self) -> f32 {
        self.shared.balance()
    }

    pub fn set_eq(&self, settings: EqSettings) {
        let settings = settings.clamped();
        *lock(&self.eq) = settings;
        self.send(Command::SetEq(settings));
    }

    pub fn eq(&self) -> EqSettings {
        *lock(&self.eq)
    }

    /// Takes effect from the next decoded audio, about half a second later.
    pub fn set_replay_gain(&self, settings: ReplayGain) {
        self.send(Command::SetReplayGain(settings));
    }

    /// Crossfade length for automatic track changes; zero turns it off.
    pub fn set_crossfade(&self, length: Duration) {
        self.send(Command::SetCrossfade(length));
    }

    /// Appends the (mono) samples played since the last call to `out`, for visualizations.
    /// At most a quarter second is kept between calls.
    pub fn take_played_samples(&self, out: &mut Vec<f32>) {
        let mut vis = lock(&self.vis);
        let n = vis.slots();
        if let Ok(chunk) = vis.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            out.extend_from_slice(a);
            out.extend_from_slice(b);
            chunk.commit_all();
        }
    }

    /// Where the audio goes while casting (see [`Player::set_casting`]).
    pub fn cast_feed(&self) -> CastFeed {
        CastFeed {
            samples: Arc::clone(&self.cast),
            sample_rate: self.sample_rate,
        }
    }

    /// Casting on: what is played goes to the cast feed and this computer's device plays
    /// silence; time, crossfade and the visualization go on as before. Off: plays here again.
    pub fn set_casting(&self, on: bool) {
        if on && !self.is_casting() {
            // Nothing left over from an earlier cast.
            self.cast_feed().read(&mut Vec::new());
        }
        self.shared.casting.store(on, Ordering::Release);
    }

    pub fn is_casting(&self) -> bool {
        self.shared.casting.load(Ordering::Acquire)
    }

    /// What is audible right now.
    pub fn status(&self) -> Status {
        let consumed = self.shared.consumed_frames.load(Ordering::Acquire);
        let mut timeline = lock(&self.timeline);
        let Some((start, track)) = timeline
            .current(consumed)
            .and_then(|seg| seg.track.as_ref().map(|t| (seg.start, t)))
        else {
            return Status {
                state: PlayState::Stopped,
                track: None,
                position: Duration::ZERO,
                info: None,
            };
        };
        let elapsed =
            Duration::from_secs_f64((consumed - start) as f64 / f64::from(self.sample_rate));
        let mut position = track.offset + elapsed;
        if let Some(duration) = track.info.duration {
            position = position.min(duration);
        }
        let state = if self.shared.paused.load(Ordering::Acquire) {
            PlayState::Paused
        } else {
            PlayState::Playing
        };
        Status {
            state,
            track: Some(track.id),
            position,
            info: Some(Arc::clone(&track.info)),
        }
    }

    /// Events since the last call. Never blocks.
    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.try_iter()
    }

    fn send(&self, command: Command) {
        // The engine only exits when we tell it to, so a send can't fail while `self` lives.
        let _ = self.commands.send(command);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        if let Some(engine) = self.engine.take() {
            let _ = engine.join();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Where tracks start in the output stream, in frames consumed by the device.
#[derive(Debug, Default)]
struct Timeline {
    segments: VecDeque<Segment>,
}

#[derive(Debug, Clone)]
struct Segment {
    /// Output frame (in `consumed_frames` terms) at which this segment becomes audible.
    start: u64,
    /// `None` marks the end of playback.
    track: Option<SegmentTrack>,
}

#[derive(Debug, Clone)]
struct SegmentTrack {
    id: EntryId,
    location: Location,
    /// Track position at `start`, non-zero after a seek.
    offset: Duration,
    info: Arc<TrackInfo>,
}

impl Timeline {
    fn push(&mut self, segment: Segment) {
        self.segments.push_back(segment);
    }

    fn clear(&mut self) {
        self.segments.clear();
    }

    /// The segment audible at `consumed`, dropping segments that are over.
    fn current(&mut self, consumed: u64) -> Option<&Segment> {
        while self.segments.len() >= 2 && self.segments[1].start <= consumed {
            self.segments.pop_front();
        }
        self.segments.front().filter(|s| s.start <= consumed)
    }
}

/// The track being decoded. With a gapless transition pending, this can be ahead of the
/// audible track.
struct Active {
    id: EntryId,
    location: Location,
    source: Source,
    resampler: Option<StreamResampler>,
    info: Arc<TrackInfo>,
    /// ReplayGain, linear.
    gain: f32,
    /// A stream: whether its audio arrived, and where it starts (after a seek before it
    /// started). Files have started.
    started: bool,
    stream_offset: Duration,
}

enum Source {
    File(Decoder),
    Stream(Stream),
}

/// What one decoding step produced.
enum Step {
    Chunk(ChunkSpec),
    End,
    Failed(String),
    StreamStarted(TrackInfo),
    StreamSeeked(Duration),
    StreamTitle(String),
    /// A stream has nothing yet.
    Waiting,
}

struct Engine {
    commands: Receiver<Command>,
    events: Sender<Event>,
    producer: Producer<f32>,
    shared: Arc<Shared>,
    timeline: Arc<Mutex<Timeline>>,
    rate: u32,
    channels: usize,
    active: Option<Active>,
    next: Option<QueuedTrack>,
    eq: Equalizer,
    replay_gain: ReplayGain,
    crossfader: Crossfader,
    /// Frames handed to the output so far (in the ring buffer or `pending`), in the same
    /// numbering as `Shared::consumed_frames`.
    queued_frames: u64,
    /// Processed samples waiting for room in the ring buffer.
    pending: Vec<f32>,
    pending_pos: usize,
    // Reused scratch buffers.
    native: Vec<f32>,
    mapped: Vec<f32>,
    resampled: Vec<f32>,
    mixed: Vec<f32>,
    /// Stream titles waiting for their audio to be heard: (output frame, entry, title).
    titles: VecDeque<(u64, EntryId, String)>,
}

impl Engine {
    fn run(mut self) {
        loop {
            self.release_titles();
            loop {
                match self.commands.try_recv() {
                    Ok(command) => {
                        if !self.handle(command) {
                            return;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if self.write_pending() && self.active.is_some() && self.decode_step() {
                continue;
            }
            match self.commands.recv_timeout(IDLE_WAIT) {
                Ok(command) => {
                    if !self.handle(command) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Returns `false` on shutdown.
    fn handle(&mut self, command: Command) -> bool {
        match command {
            Command::Play { track, next } => {
                self.flush();
                self.active = None;
                self.next = next;
                self.start_track(track);
            }
            Command::SetNext(next) => {
                self.next = next;
                // If decoding already ran out (e.g. the queued track failed to open) but the
                // end isn't audible yet, continue straight into the new track.
                if self.active.is_none()
                    && self.retract_pending_end()
                    && let Some(next) = self.next.take()
                {
                    self.start_track(next);
                }
            }
            Command::Seek(to) => self.seek(to),
            Command::Stop => {
                self.flush();
                self.active = None;
                self.next = None;
            }
            Command::SetEq(settings) => self.eq.set_settings(settings),
            Command::SetReplayGain(settings) => {
                self.replay_gain = settings;
                if let Some(active) = &mut self.active
                    && matches!(active.source, Source::File(_))
                {
                    active.gain = settings.gain(&active.info.replay_gain);
                }
            }
            Command::SetCrossfade(length) => {
                let frames = (length.as_secs_f64() * f64::from(self.rate)) as usize;
                self.crossfader.set_length(frames);
            }
            Command::Shutdown => return false,
        }
        true
    }

    /// Announces stream titles whose audio has reached the speakers.
    fn release_titles(&mut self) {
        let consumed = self.shared.consumed_frames.load(Ordering::Acquire);
        while self
            .titles
            .front()
            .is_some_and(|(at, _, _)| *at <= consumed)
        {
            if let Some((_, id, title)) = self.titles.pop_front() {
                let _ = self.events.send(Event::StreamTitle { id, title });
            }
        }
    }

    /// Discards all buffered audio and resynchronizes with the device.
    fn flush(&mut self) {
        self.pending.clear();
        self.titles.clear();
        self.pending_pos = 0;
        self.crossfader.clear();
        self.shared.flush_requested.store(true, Ordering::Release);
        let deadline = Instant::now() + FLUSH_TIMEOUT;
        while self.shared.flush_requested.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        // If the device stalled, don't let a late flush eat the next track's audio.
        self.shared.flush_requested.store(false, Ordering::Release);
        self.queued_frames = self.shared.consumed_frames.load(Ordering::Acquire);
        lock(&self.timeline).clear();
        self.eq.reset();
        if let Some(active) = &mut self.active {
            active.resampler = None;
        }
    }

    fn fail(&self, id: EntryId, error: impl ToString) {
        let _ = self.events.send(Event::TrackFailed {
            id,
            error: error.to_string(),
        });
    }

    fn push_segment(&self, track: Option<SegmentTrack>) {
        lock(&self.timeline).push(Segment {
            start: self.queued_frames,
            track,
        });
    }

    /// Removes a trailing end-of-playback marker that is not audible yet. Returns `true` if
    /// one was removed.
    fn retract_pending_end(&mut self) -> bool {
        let consumed = self.shared.consumed_frames.load(Ordering::Acquire);
        let mut timeline = lock(&self.timeline);
        let pending_end = timeline
            .segments
            .back()
            .is_some_and(|last| last.track.is_none() && last.start > consumed);
        if pending_end {
            timeline.segments.pop_back();
        }
        pending_end
    }

    /// Opens `track` to play after everything queued so far. On failure, playback ends there.
    ///
    /// A file is audible from here on. A stream connects in the background; its segment
    /// starts when its first audio arrives.
    fn start_track(&mut self, track: QueuedTrack) {
        let QueuedTrack {
            id,
            location,
            start,
        } = track;
        let mut offset = Duration::ZERO;
        let source = match &location {
            Location::File(path) => match Decoder::open(path) {
                Ok(mut decoder) => {
                    if !start.is_zero() {
                        offset = decoder.seek(start).unwrap_or(Duration::ZERO);
                    }
                    Source::File(decoder)
                }
                Err(error) => {
                    self.fail(id, error);
                    self.end_playback();
                    return;
                }
            },
            Location::Url(url) => {
                let mut stream = Stream::open(url);
                // Taken as where to start, before any audio arrives.
                if !start.is_zero() {
                    stream.seek(start);
                }
                Source::Stream(stream)
            }
        };
        let (info, gain) = match &source {
            Source::File(decoder) => {
                let info = Arc::new(decoder.info().clone());
                self.push_segment(Some(SegmentTrack {
                    id,
                    location: location.clone(),
                    offset,
                    info: Arc::clone(&info),
                }));
                let gain = self.replay_gain.gain(&info.replay_gain);
                (info, gain)
            }
            Source::Stream(_) => (Arc::new(TrackInfo::default()), 1.0),
        };
        let started = matches!(source, Source::File(_));
        self.active = Some(Active {
            id,
            location,
            source,
            resampler: None,
            info,
            gain,
            started,
            stream_offset: Duration::ZERO,
        });
    }

    /// Nothing follows: let everything held back play, then mark the end.
    fn end_playback(&mut self) {
        let mut tail = std::mem::take(&mut self.mixed);
        tail.clear();
        self.crossfader.drain(&mut tail);
        self.emit(&mut tail);
        self.mixed = tail;
        self.push_segment(None);
    }

    fn seek(&mut self, to: Duration) {
        let consumed = self.shared.consumed_frames.load(Ordering::Acquire);
        let audible = lock(&self.timeline)
            .current(consumed)
            .and_then(|s| s.track.clone());
        // A stream seeks on its own thread. One still connecting (nothing of it audible yet)
        // takes the seek as where to start: resuming an episode.
        if let Some(active) = &self.active
            && matches!(active.source, Source::Stream(_))
        {
            let playing = audible.as_ref().is_some_and(|a| a.id == active.id);
            let connecting = audible.is_none() && !active.started;
            if !(connecting || playing && active.info.duration.is_some()) {
                return;
            }
            if playing {
                self.flush();
                // While it buffers, it is still the track playing, at the new place; the
                // segment is replaced when the audio from there arrives.
                if let Some(active) = &self.active {
                    let track = SegmentTrack {
                        id: active.id,
                        location: active.location.clone(),
                        offset: to,
                        info: Arc::clone(&active.info),
                    };
                    self.push_segment(Some(track));
                }
            }
            if let Some(Active {
                source: Source::Stream(stream),
                ..
            }) = &mut self.active
            {
                stream.seek(to);
            }
            return;
        }
        let Some(audible) = audible else {
            return;
        };
        // Live streams can't seek.
        let Location::File(path) = &audible.location else {
            return;
        };
        if self.active.as_ref().map(|a| a.id) != Some(audible.id) {
            // The decoder already moved on to the queued track: put that back in the queue
            // and reopen the audible one.
            if let Some(active) = self.active.take() {
                self.next = Some(QueuedTrack::new(active.id, active.location));
            }
            match Decoder::open(path) {
                Ok(decoder) => {
                    self.active = Some(Active {
                        id: audible.id,
                        location: audible.location.clone(),
                        source: Source::File(decoder),
                        resampler: None,
                        gain: self.replay_gain.gain(&audible.info.replay_gain),
                        info: Arc::clone(&audible.info),
                        started: true,
                        stream_offset: Duration::ZERO,
                    });
                }
                Err(error) => {
                    self.fail(audible.id, error);
                    return;
                }
            }
        }
        self.flush();
        let Some(active) = &mut self.active else {
            return;
        };
        let Source::File(decoder) = &mut active.source else {
            return;
        };
        match decoder.seek(to) {
            Ok(offset) => {
                let track = SegmentTrack {
                    id: active.id,
                    location: active.location.clone(),
                    offset,
                    info: Arc::clone(&active.info),
                };
                self.push_segment(Some(track));
            }
            // Typically a seek past the end: move on as if the track had ended.
            Err(_) => self.finish_track(),
        }
    }

    /// Moves pending samples into the ring buffer. Returns `true` when nothing is pending.
    fn write_pending(&mut self) -> bool {
        let remaining = self.pending.len() - self.pending_pos;
        let n = remaining.min(self.producer.slots() / self.channels * self.channels);
        if n > 0
            && let Ok(mut chunk) = self.producer.write_chunk(n)
        {
            let (a, b) = chunk.as_mut_slices();
            let source = &self.pending[self.pending_pos..self.pending_pos + n];
            a.copy_from_slice(&source[..a.len()]);
            b.copy_from_slice(&source[a.len()..]);
            chunk.commit_all();
            self.pending_pos += n;
        }
        if self.pending_pos == self.pending.len() {
            self.pending.clear();
            self.pending_pos = 0;
            true
        } else {
            false
        }
    }

    /// Decodes a little. Returns `false` when there was nothing to do (a stream is waiting
    /// for the network).
    fn decode_step(&mut self) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        let id = active.id;
        let step = match &mut active.source {
            Source::File(decoder) => match decoder.next_chunk(&mut self.native) {
                Ok(Some(spec)) => Step::Chunk(spec),
                Ok(None) => Step::End,
                Err(error) => Step::Failed(error.to_string()),
            },
            Source::Stream(stream) => match stream.poll() {
                None => Step::Waiting,
                Some(StreamMessage::Started(info)) => Step::StreamStarted(info),
                Some(StreamMessage::Seeked(at)) => Step::StreamSeeked(at),
                Some(StreamMessage::Chunk(spec, samples)) => {
                    self.native = samples;
                    Step::Chunk(spec)
                }
                Some(StreamMessage::Title(title)) => Step::StreamTitle(title),
                Some(StreamMessage::End) => Step::End,
                Some(StreamMessage::Failed(error)) => Step::Failed(error),
            },
        };
        match step {
            Step::Chunk(spec) => self.process_chunk(spec),
            Step::End => self.finish_track(),
            Step::Failed(error) => {
                self.fail(id, error);
                self.finish_track();
            }
            Step::StreamStarted(info) => {
                let info = Arc::new(info);
                active.info = Arc::clone(&info);
                let track = SegmentTrack {
                    id,
                    location: active.location.clone(),
                    offset: active.stream_offset,
                    info,
                };
                active.started = true;
                self.push_segment(Some(track));
            }
            Step::StreamSeeked(at) => {
                active.stream_offset = at;
                // Playing already: its audio continues from here.
                if active.started {
                    let track = SegmentTrack {
                        id,
                        location: active.location.clone(),
                        offset: at,
                        info: Arc::clone(&active.info),
                    };
                    self.push_segment(Some(track));
                }
            }
            Step::StreamTitle(title) => self.titles.push_back((self.queued_frames, id, title)),
            Step::Waiting => return false,
        }
        true
    }

    /// Channel-maps and resamples the chunk in `self.native`, then queues it.
    fn process_chunk(&mut self, spec: ChunkSpec) {
        if spec.channels == 0 {
            return;
        }
        map_channels(&self.native, spec.channels, &mut self.mapped, self.channels);
        let mut out = std::mem::take(&mut self.resampled);
        out.clear();
        let mut gain = 1.0;
        if spec.sample_rate == self.rate {
            out.extend_from_slice(&self.mapped);
            gain = self.active.as_ref().map_or(1.0, |a| a.gain);
        } else if let Some(active) = &mut self.active {
            gain = active.gain;
            if active.resampler.as_ref().map(StreamResampler::from_rate) != Some(spec.sample_rate) {
                match StreamResampler::new(spec.sample_rate, self.rate, self.channels) {
                    Ok(resampler) => active.resampler = Some(resampler),
                    Err(error) => {
                        let id = active.id;
                        self.resampled = out;
                        self.fail(id, error);
                        self.active = None;
                        self.end_playback();
                        return;
                    }
                }
            }
            if let Some(resampler) = &mut active.resampler
                && let Err(error) = resampler.process(&self.mapped, &mut out)
            {
                let id = active.id;
                self.fail(id, error);
            }
        }
        self.enqueue(&mut out, gain);
        self.resampled = out;
    }

    /// Queues audio of the active track: ReplayGain, then the crossfader.
    fn enqueue(&mut self, samples: &mut [f32], gain: f32) {
        if gain != 1.0 {
            for s in samples.iter_mut() {
                *s *= gain;
            }
        }
        let mut out = std::mem::take(&mut self.mixed);
        out.clear();
        self.crossfader.push(samples, &mut out);
        self.emit(&mut out);
        self.mixed = out;
    }

    /// Equalizes final output and hands it to the device.
    fn emit(&mut self, samples: &mut [f32]) {
        if samples.is_empty() {
            return;
        }
        self.eq.process(samples);
        self.queued_frames += (samples.len() / self.channels) as u64;
        self.pending.extend_from_slice(samples);
    }

    /// The active track has no more audio: drain its resampler and continue with the next
    /// track (crossfading into it if enabled), or end playback.
    fn finish_track(&mut self) {
        if let Some(active) = self.active.take()
            && let Some(mut resampler) = active.resampler
        {
            let mut tail = std::mem::take(&mut self.resampled);
            tail.clear();
            if resampler.finish(&mut tail).is_ok() {
                self.enqueue(&mut tail, active.gain);
            }
            self.resampled = tail;
        }
        match self.next.take() {
            Some(next) => {
                // Streams take a moment to connect: no crossfade into them.
                if self.crossfader.is_enabled() && matches!(next.location, Location::File(_)) {
                    self.crossfader.begin_fade();
                } else {
                    let mut tail = std::mem::take(&mut self.mixed);
                    tail.clear();
                    self.crossfader.drain(&mut tail);
                    self.emit(&mut tail);
                    self.mixed = tail;
                }
                self.start_track(next);
            }
            None => self.end_playback(),
        }
    }
}

/// Converts interleaved audio from `in_ch` to `out_ch` channels.
///
/// Mono is copied to the front left and right; extra input channels are dropped. A proper
/// surround downmix is future work.
fn map_channels(input: &[f32], in_ch: usize, out: &mut Vec<f32>, out_ch: usize) {
    out.clear();
    if in_ch == out_ch {
        out.extend_from_slice(input);
        return;
    }
    out.reserve(input.len() / in_ch * out_ch);
    for frame in input.chunks_exact(in_ch) {
        if out_ch == 1 {
            let n = in_ch.min(2);
            out.push(frame[..n].iter().sum::<f32>() / n as f32);
        } else if in_ch == 1 {
            out.extend((0..out_ch).map(|c| if c < 2 { frame[0] } else { 0.0 }));
        } else {
            out.extend((0..out_ch).map(|c| frame.get(c).copied().unwrap_or(0.0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn channel_mapping() {
        let mut out = Vec::new();
        map_channels(&[0.1, 0.2], 1, &mut out, 2);
        assert_eq!(out, [0.1, 0.1, 0.2, 0.2]);
        map_channels(&[0.2, 0.4], 2, &mut out, 1);
        assert!((out[0] - 0.3).abs() < 1e-6);
        map_channels(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], 6, &mut out, 2);
        assert_eq!(out, [1.0, 2.0]);
        map_channels(&[1.0, 2.0], 2, &mut out, 4);
        assert_eq!(out, [1.0, 2.0, 0.0, 0.0]);
    }

    #[test]
    fn timeline_tracks_gapless_transitions() {
        let info = Arc::new(TrackInfo::default());
        let track = |n| SegmentTrack {
            id: test_id(n),
            location: Location::File(PathBuf::new()),
            offset: Duration::ZERO,
            info: Arc::clone(&info),
        };
        let mut timeline = Timeline::default();
        timeline.push(Segment {
            start: 100,
            track: Some(track(0)),
        });
        timeline.push(Segment {
            start: 500,
            track: Some(track(1)),
        });
        timeline.push(Segment {
            start: 900,
            track: None,
        });

        assert!(
            timeline.current(50).is_none(),
            "nothing audible before the first segment"
        );
        let id_at =
            |t: &mut Timeline, at| t.current(at).and_then(|s| s.track.as_ref().map(|t| t.id));
        assert_eq!(id_at(&mut timeline, 499), Some(test_id(0)));
        assert_eq!(id_at(&mut timeline, 500), Some(test_id(1)));
        assert_eq!(id_at(&mut timeline, 1000), None, "end marker means stopped");
    }

    /// Entry ids are opaque; get real ones from a playlist.
    fn test_id(n: usize) -> EntryId {
        use ampli_core::{Location, Playlist, Track};
        let mut playlist = Playlist::new();
        (0..=n)
            .map(|_| playlist.push(Track::new(Location::File(PathBuf::new()))))
            .last()
            .unwrap()
    }
}
