//! Streaming sample-rate conversion on top of rubato's sinc resampler.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Indexing, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

use crate::AudioError;

/// Input frames per resampler call.
const CHUNK_FRAMES: usize = 1024;

/// Converts interleaved `f32` audio between two fixed rates, accepting input of any length.
///
/// Output is aligned with the input: the resampler's internal delay is trimmed from the start,
/// and [`StreamResampler::finish`] emits the tail.
pub struct StreamResampler {
    inner: Async<f32>,
    channels: usize,
    from_rate: u32,
    ratio: f64,
    /// Interleaved input not yet consumed by the resampler.
    input: Vec<f32>,
    scratch: Vec<f32>,
    /// Output frames still to drop to compensate the resampler's delay.
    skip_frames: usize,
    frames_in: u64,
    frames_out: u64,
}

impl std::fmt::Debug for StreamResampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamResampler")
            .field("from_rate", &self.from_rate)
            .field("ratio", &self.ratio)
            .field("channels", &self.channels)
            .finish_non_exhaustive()
    }
}

impl StreamResampler {
    pub fn new(from_rate: u32, to_rate: u32, channels: usize) -> Result<Self, AudioError> {
        let ratio = f64::from(to_rate) / f64::from(from_rate);
        let params = SincInterpolationParameters::new(128, WindowFunction::BlackmanHarris2)
            .oversampling_factor(256)
            .interpolation(SincInterpolationType::Quadratic);
        let inner = Async::<f32>::new_sinc(
            ratio,
            1.0,
            &params,
            CHUNK_FRAMES,
            channels,
            FixedAsync::Input,
        )
        .map_err(|e| AudioError::Resampler(e.to_string()))?;
        Ok(StreamResampler {
            skip_frames: inner.output_delay(),
            inner,
            channels,
            from_rate,
            ratio,
            input: Vec::new(),
            scratch: Vec::new(),
            frames_in: 0,
            frames_out: 0,
        })
    }

    pub fn from_rate(&self) -> u32 {
        self.from_rate
    }

    /// Feeds interleaved input and appends whatever output is ready to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), AudioError> {
        self.frames_in += (input.len() / self.channels) as u64;
        self.input.extend_from_slice(input);
        while self.input.len() / self.channels >= self.inner.input_frames_next() {
            self.run_chunk(None, out)?;
        }
        Ok(())
    }

    /// Flushes buffered input and the resampler's delay line into `out`.
    pub fn finish(&mut self, out: &mut Vec<f32>) -> Result<(), AudioError> {
        let expected = (self.frames_in as f64 * self.ratio).round() as u64;
        // Bounded: each call emits at least one chunk's worth of output.
        for _ in 0..16 {
            if self.frames_out >= expected {
                break;
            }
            let partial = self.input.len() / self.channels;
            let before = out.len();
            self.run_chunk(Some(partial), out)?;
            self.input.clear();
            let excess = (self.frames_out.saturating_sub(expected) as usize) * self.channels;
            if excess > 0 {
                out.truncate((out.len() - excess).max(before));
                self.frames_out = expected;
            }
        }
        Ok(())
    }

    fn run_chunk(&mut self, partial: Option<usize>, out: &mut Vec<f32>) -> Result<(), AudioError> {
        let ch = self.channels;
        let available = self.input.len() / ch;
        let out_frames = self.inner.output_frames_next();
        self.scratch.resize(out_frames * ch, 0.0);
        let indexing = Indexing {
            partial_len: partial,
            ..Default::default()
        };
        let err = |e: &dyn std::fmt::Display| AudioError::Resampler(e.to_string());
        let input_adapter =
            InterleavedSlice::new(&self.input[..], ch, available).map_err(|e| err(&e))?;
        let mut output_adapter = InterleavedSlice::new_mut(&mut self.scratch[..], ch, out_frames)
            .map_err(|e| err(&e))?;
        let (used, produced) = self
            .inner
            .process_into_buffer(&input_adapter, &mut output_adapter, Some(&indexing))
            .map_err(|e| err(&e))?;
        if partial.is_none() {
            self.input.drain(..used * ch);
        }
        let skip = self.skip_frames.min(produced);
        self.skip_frames -= skip;
        out.extend_from_slice(&self.scratch[skip * ch..produced * ch]);
        self.frames_out += (produced - skip) as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, rate: u32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let s = (std::f32::consts::TAU * freq * i as f32 / rate as f32).sin() * 0.5;
                [s, s]
            })
            .collect()
    }

    #[test]
    fn output_length_matches_ratio_with_odd_input_sizes() {
        let mut rs = StreamResampler::new(44_100, 48_000, 2).unwrap();
        let input = sine(440.0, 44_100, 44_100);
        let mut out = Vec::new();
        for piece in input.chunks(2 * 777) {
            rs.process(piece, &mut out).unwrap();
        }
        rs.finish(&mut out).unwrap();
        assert_eq!(out.len(), 48_000 * 2);
    }

    #[test]
    fn preserves_level_frequency_and_alignment() {
        // A 1 kHz sine at 44.1 kHz should come out as a 1 kHz sine at 48 kHz, at the same level
        // and aligned to within one sample. The sinc filter's delay has a fractional part that
        // can't be trimmed in whole frames, so a constant sub-sample shift is expected.
        let sine_at = |rate: u32, frames: usize, shift: f32| -> Vec<f32> {
            let w = std::f32::consts::TAU * 1000.0 / rate as f32;
            (0..frames)
                .map(|i| (w * (i as f32 + shift)).sin() * 0.5)
                .collect()
        };
        let mut rs = StreamResampler::new(44_100, 48_000, 1).unwrap();
        let mut out = Vec::new();
        rs.process(&sine_at(44_100, 44_100, 0.0), &mut out).unwrap();
        rs.finish(&mut out).unwrap();
        let middle = 10_000..40_000; // away from edge effects
        let max_err_at = |shift: f32| {
            let expected = sine_at(48_000, 48_000, shift);
            out[middle.clone()]
                .iter()
                .zip(&expected[middle.clone()])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max)
        };
        let (best_shift, best_err) = (-10..=10)
            .map(|tenths| tenths as f32 / 10.0)
            .map(|shift| (shift, max_err_at(shift)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        assert!(best_shift.abs() < 1.0, "misaligned by {best_shift} samples");
        assert!(
            best_err < 0.01,
            "max error {best_err} at shift {best_shift}"
        );
    }
}
