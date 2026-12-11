//! Audio device output: a cpal stream fed from a lock-free ring buffer.
//!
//! The callback runs on a real-time thread. It must not allocate, lock or block, so it talks
//! to the rest of the player only through the ring buffer and the atomics in [`Shared`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::AudioError;

/// How much decoded audio may sit between the decoder and the device. This is also the delay
/// before EQ changes are heard.
const BUFFER_SECONDS: f32 = 0.5;
/// How many played samples (mono) the visualization tap keeps when nobody reads them.
const VIS_SECONDS: f32 = 0.25;
/// How much played audio (stereo) waits for the cast server; more is dropped.
const CAST_SECONDS: f32 = 2.0;

/// State shared by the control side, the engine thread and the audio callback.
#[derive(Debug)]
pub(crate) struct Shared {
    /// Frames taken out of the ring buffer since the output was opened (played or flushed).
    pub consumed_frames: AtomicU64,
    pub paused: AtomicBool,
    /// Set by the engine to ask the callback to discard everything buffered; the callback
    /// clears it when done.
    pub flush_requested: AtomicBool,
    /// Casting: what is played goes to the cast feed, and the device plays silence.
    pub casting: AtomicBool,
    /// Linear gain, stored as `f32` bits.
    volume: AtomicU32,
    /// -1.0 (left) ..= 1.0 (right), stored as `f32` bits.
    balance: AtomicU32,
}

impl Shared {
    pub fn new() -> Self {
        Shared {
            consumed_frames: AtomicU64::new(0),
            paused: AtomicBool::new(false),
            flush_requested: AtomicBool::new(false),
            casting: AtomicBool::new(false),
            volume: AtomicU32::new(1.0f32.to_bits()),
            balance: AtomicU32::new(0.0f32.to_bits()),
        }
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, gain: f32) {
        self.volume.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub fn balance(&self) -> f32 {
        f32::from_bits(self.balance.load(Ordering::Relaxed))
    }

    pub fn set_balance(&self, balance: f32) {
        self.balance.store(balance.to_bits(), Ordering::Relaxed);
    }

    /// Per-channel gains for the first two channels.
    fn gains(&self) -> (f32, f32) {
        let volume = self.volume();
        let balance = self.balance();
        (
            volume * (1.0 - balance).min(1.0),
            volume * (1.0 + balance).min(1.0),
        )
    }
}

/// An open, running output stream. Dropping it stops playback.
pub(crate) struct Output {
    _stream: cpal::Stream,
    pub sample_rate: u32,
    pub channels: usize,
}

/// An open output: the device, where the player writes, and what the visualization and the cast
/// feed read.
pub(crate) type Opened = (Output, Producer<f32>, Consumer<f32>, Consumer<f32>);

/// Opens the default output device and starts its stream.
pub(crate) fn open(
    shared: Arc<Shared>,
    on_error: impl FnMut(String) + Send + 'static,
) -> Result<Opened, AudioError> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or(AudioError::NoOutputDevice)?;
    let supported = device.default_output_config()?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let sample_rate = config.sample_rate;
    let channels = usize::from(config.channels);
    let capacity = (sample_rate as f32 * BUFFER_SECONDS) as usize * channels;
    let (producer, consumer) = RingBuffer::<f32>::new(capacity);
    let (vis_producer, vis_consumer) =
        RingBuffer::<f32>::new((sample_rate as f32 * VIS_SECONDS) as usize);
    let (cast_producer, cast_consumer) =
        RingBuffer::<f32>::new((sample_rate as f32 * CAST_SECONDS) as usize * 2);

    macro_rules! build {
        ($t:ty) => {
            build_stream::<$t>(
                &device,
                config,
                consumer,
                vis_producer,
                cast_producer,
                shared,
                on_error,
            )?
        };
    }
    let stream = match format {
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I32 => build!(i32),
        SampleFormat::U16 => build!(u16),
        SampleFormat::U32 => build!(u32),
        SampleFormat::I8 => build!(i8),
        SampleFormat::U8 => build!(u8),
        other => return Err(AudioError::UnsupportedSampleFormat(other)),
    };
    stream.play()?;
    Ok((
        Output {
            _stream: stream,
            sample_rate,
            channels,
        },
        producer,
        vis_consumer,
        cast_consumer,
    ))
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut consumer: Consumer<f32>,
    mut vis: Producer<f32>,
    mut cast: Producer<f32>,
    shared: Arc<Shared>,
    mut on_error: impl FnMut(String) + Send + 'static,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let stream = device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            fill(data, channels, &mut consumer, &mut vis, &mut cast, &shared);
        },
        move |err| on_error(err.to_string()),
        None,
    )?;
    Ok(stream)
}

/// The real-time callback body. A mono mix of what is played (before volume) goes to `vis`;
/// it is dropped when the visualization does not keep up. While casting, the first two
/// channels (after volume and balance) go to `cast` instead of the device, which plays silence.
fn fill<T>(
    data: &mut [T],
    channels: usize,
    consumer: &mut Consumer<f32>,
    vis: &mut Producer<f32>,
    cast: &mut Producer<f32>,
    shared: &Shared,
) where
    T: Sample + FromSample<f32>,
{
    if shared.flush_requested.load(Ordering::Acquire) {
        let stale = consumer.slots();
        if let Ok(chunk) = consumer.read_chunk(stale) {
            chunk.commit_all();
        }
        shared
            .consumed_frames
            .fetch_add((stale / channels) as u64, Ordering::AcqRel);
        shared.flush_requested.store(false, Ordering::Release);
    }

    let mut written = 0;
    if !shared.paused.load(Ordering::Acquire) {
        let frames = (data.len() / channels).min(consumer.slots() / channels);
        if frames > 0
            && let Ok(chunk) = consumer.read_chunk(frames * channels)
        {
            let (left, right) = shared.gains();
            let mono = shared.volume();
            let (a, b) = chunk.as_slices();
            let mixed = channels.min(2);
            let (mut sum, mut n) = (0.0, 0);
            for &s in a.iter().chain(b) {
                if n < mixed {
                    sum += s;
                }
                n += 1;
                if n == channels {
                    let _ = vis.push(sum / mixed as f32);
                    (sum, n) = (0.0, 0);
                }
            }
            if shared.casting.load(Ordering::Acquire) {
                // Stereo for the cast device (mono doubled, channels past two dropped); the
                // local device gets the silence below. No allocation: this is the audio thread.
                let (mut l, mut n) = (0.0f32, 0);
                for &s in a.iter().chain(b) {
                    match n {
                        0 => l = s,
                        1 if cast.slots() >= 2 => {
                            let _ = cast.push((l * left).clamp(-1.0, 1.0));
                            let _ = cast.push((s * right).clamp(-1.0, 1.0));
                        }
                        _ => {}
                    }
                    n += 1;
                    if n == channels {
                        if channels == 1 && cast.slots() >= 2 {
                            let _ = cast.push((l * mono).clamp(-1.0, 1.0));
                            let _ = cast.push((l * mono).clamp(-1.0, 1.0));
                        }
                        n = 0;
                    }
                }
            } else {
                for (i, (out, &s)) in data.iter_mut().zip(a.iter().chain(b)).enumerate() {
                    let gain = match (channels, i % channels) {
                        (1, _) => mono,
                        (_, 0) => left,
                        (_, 1) => right,
                        _ => mono,
                    };
                    *out = T::from_sample((s * gain).clamp(-1.0, 1.0));
                }
                written = frames * channels;
            }
            chunk.commit_all();
            shared
                .consumed_frames
                .fetch_add(frames as u64, Ordering::AcqRel);
        }
    }
    for out in &mut data[written..] {
        *out = T::EQUILIBRIUM;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_applies_balance_and_pads_underrun_with_silence() {
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(16);
        for _ in 0..2 {
            producer.push(0.5).unwrap();
            producer.push(0.1).unwrap();
        }
        let (mut vis, mut played) = RingBuffer::<f32>::new(8);
        let shared = Shared::new();
        shared.set_balance(-1.0); // hard left
        let mut out = [1.0f32; 6];
        fill(
            &mut out,
            2,
            &mut consumer,
            &mut vis,
            &mut RingBuffer::new(8).0,
            &shared,
        );
        assert_eq!(out, [0.5, 0.0, 0.5, 0.0, 0.0, 0.0]);
        // The visualization gets the mono mix, before volume and balance.
        assert_eq!(played.slots(), 2);
        assert!((played.pop().unwrap() - 0.3).abs() < 1e-6);
        assert_eq!(shared.consumed_frames.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn casting_sends_stereo_after_volume_to_the_feed_and_silence_to_the_device() {
        // Three channels: the third is not cast.
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(16);
        for _ in 0..2 {
            for s in [0.5, -0.4, 0.9] {
                producer.push(s).unwrap();
            }
        }
        let (mut vis, _played) = RingBuffer::<f32>::new(8);
        let (mut cast, mut feed) = RingBuffer::<f32>::new(8);
        let shared = Shared::new();
        shared.set_volume(0.5);
        shared.casting.store(true, Ordering::Relaxed);
        let mut out = [1.0f32; 6];
        fill(&mut out, 3, &mut consumer, &mut vis, &mut cast, &shared);
        assert_eq!(out, [0.0; 6], "the device is silent");
        let sent: Vec<f32> = std::iter::from_fn(|| feed.pop().ok()).collect();
        assert_eq!(sent, [0.25, -0.2, 0.25, -0.2]);
        assert_eq!(
            shared.consumed_frames.load(Ordering::Relaxed),
            2,
            "time goes on"
        );

        // Mono is doubled.
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(4);
        producer.push(0.5).unwrap();
        shared.set_volume(1.0);
        let mut out = [1.0f32; 1];
        fill(&mut out, 1, &mut consumer, &mut vis, &mut cast, &shared);
        let sent: Vec<f32> = std::iter::from_fn(|| feed.pop().ok()).collect();
        assert_eq!(sent, [0.5, 0.5]);
    }

    #[test]
    fn fill_outputs_silence_when_paused_without_consuming() {
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(4);
        producer.push(0.5).unwrap();
        producer.push(0.5).unwrap();
        let shared = Shared::new();
        shared.paused.store(true, Ordering::Relaxed);
        let mut out = [1.0f32; 2];
        fill(
            &mut out,
            2,
            &mut consumer,
            &mut RingBuffer::new(8).0,
            &mut RingBuffer::new(8).0,
            &shared,
        );
        assert_eq!(out, [0.0, 0.0]);
        assert_eq!(consumer.slots(), 2);
    }

    #[test]
    fn flush_discards_and_counts_buffered_frames() {
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(8);
        for _ in 0..8 {
            producer.push(0.5).unwrap();
        }
        let shared = Shared::new();
        shared.flush_requested.store(true, Ordering::Relaxed);
        let mut out = [1.0f32; 2];
        fill(
            &mut out,
            2,
            &mut consumer,
            &mut RingBuffer::new(8).0,
            &mut RingBuffer::new(8).0,
            &shared,
        );
        assert_eq!(out, [0.0, 0.0]);
        assert!(!shared.flush_requested.load(Ordering::Relaxed));
        assert_eq!(shared.consumed_frames.load(Ordering::Relaxed), 4);
    }
}
