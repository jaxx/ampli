//! Crossfading between tracks.
//!
//! The last few seconds of the current track are held back. When the next track starts,
//! its beginning is mixed into that held tail: the old track fades out while the new one
//! fades in, with equal-power curves.

use std::collections::VecDeque;
use std::f32::consts::FRAC_PI_2;

#[derive(Debug)]
pub(crate) struct Crossfader {
    channels: usize,
    /// Fade length in samples (frames × channels); 0 is off.
    length: usize,
    /// The most recent samples of the current track, not output yet.
    held: VecDeque<f32>,
    /// The previous track's tail while it fades out.
    fading: Vec<f32>,
    fade_pos: usize,
}

impl Crossfader {
    pub fn new(channels: usize) -> Self {
        Crossfader {
            channels: channels.max(1),
            length: 0,
            held: VecDeque::new(),
            fading: Vec::new(),
            fade_pos: 0,
        }
    }

    pub fn set_length(&mut self, frames: usize) {
        self.length = frames * self.channels;
    }

    pub fn is_enabled(&self) -> bool {
        self.length > 0
    }

    /// Takes samples of the current track and appends what can be played now to `out`.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        for &sample in input {
            let mixed = match self.fading.get(self.fade_pos) {
                Some(&old) => {
                    let (fade_in, fade_out) = self.gains();
                    self.fade_pos += 1;
                    sample * fade_in + old * fade_out
                }
                None => sample,
            };
            self.held.push_back(mixed);
        }
        if self.fade_pos >= self.fading.len() {
            self.fading.clear();
            self.fade_pos = 0;
        }
        let excess = self.held.len().saturating_sub(self.length);
        out.extend(self.held.drain(..excess));
    }

    /// The current track ended and the next one follows: start fading out what is held.
    pub fn begin_fade(&mut self) {
        self.finish_fade();
        self.fading.clear();
        self.fading.extend(self.held.drain(..));
        self.fade_pos = 0;
    }

    /// Playback ends here: appends everything still held to `out`.
    pub fn drain(&mut self, out: &mut Vec<f32>) {
        self.finish_fade();
        out.extend(self.held.drain(..));
    }

    /// Discards everything (stop, seek).
    pub fn clear(&mut self) {
        self.held.clear();
        self.fading.clear();
        self.fade_pos = 0;
    }

    /// The new track ended before the fade did: the rest of the old one fades out alone.
    fn finish_fade(&mut self) {
        while self.fade_pos < self.fading.len() {
            let (_, fade_out) = self.gains();
            self.held.push_back(self.fading[self.fade_pos] * fade_out);
            self.fade_pos += 1;
        }
        self.fading.clear();
        self.fade_pos = 0;
    }

    /// (fade in, fade out) at the current fade position.
    fn gains(&self) -> (f32, f32) {
        let frames = (self.fading.len() / self.channels).max(1);
        let frame = self.fade_pos / self.channels;
        let t = (frame as f32 + 0.5) / frames as f32;
        ((t * FRAC_PI_2).sin(), (t * FRAC_PI_2).cos())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_passes_everything_through() {
        let mut x = Crossfader::new(2);
        let mut out = Vec::new();
        x.push(&[1.0, 2.0, 3.0, 4.0], &mut out);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn holds_back_the_tail_and_mixes_the_next_track_into_it() {
        let mut x = Crossfader::new(1);
        x.set_length(4);
        let mut out = Vec::new();
        x.push(&[1.0; 10], &mut out);
        assert_eq!(out.len(), 6, "the last 4 samples are held");

        x.begin_fade();
        out.clear();
        x.push(&[0.0; 4], &mut out);
        // The fade itself is held back again, as the new track's tail.
        assert!(out.is_empty());
        x.push(&[0.0; 4], &mut out);
        assert_eq!(out.len(), 4);
        // Old track at full scale, new track silent: the fade-out curve.
        assert!(out.windows(2).all(|w| w[0] > w[1]), "{out:?}");
        assert!(out[0] > 0.9 && out[3] < 0.3);

        // Total sample count is preserved: 10 + 8 in, 10 + 8 out once drained, minus the
        // 4 overlapping samples.
        let mut rest = Vec::new();
        x.drain(&mut rest);
        assert_eq!(6 + out.len() + rest.len(), 10 + 8 - 4);
    }

    #[test]
    fn equal_power_keeps_a_steady_level_for_uncorrelated_signals() {
        let mut x = Crossfader::new(1);
        x.set_length(100);
        x.push(&[1.0; 100], &mut Vec::new());
        x.begin_fade();
        let (fade_in, fade_out) = {
            x.fade_pos = 50;
            x.gains()
        };
        assert!((fade_in * fade_in + fade_out * fade_out - 1.0).abs() < 1e-5);
    }

    #[test]
    fn a_short_next_track_still_lets_the_old_one_finish() {
        let mut x = Crossfader::new(1);
        x.set_length(8);
        x.push(&[1.0; 8], &mut Vec::new());
        x.begin_fade();
        x.push(&[0.0; 2], &mut Vec::new());
        // The short track ends; the one after it fades in over what's left.
        x.begin_fade();
        let mut out = Vec::new();
        x.drain(&mut out);
        assert_eq!(out.len(), 8, "2 mixed + 6 faded out alone");
    }
}
