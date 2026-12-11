//! What is heard when the sound plays later than ampli plays it (casting): the visualization's
//! samples and the track and position, held back by the delay.
//!
//! Time here is counted in the samples the player has played, not on the clock: while paused
//! neither ampli nor the device moves on, so a pause doesn't change what is heard.

use std::collections::VecDeque;
use std::time::Duration;

use ampli_core::EntryId;

/// The track and position at some point of the played audio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    pub track: Option<EntryId>,
    pub position: Duration,
}

#[derive(Debug)]
pub struct Delayed {
    rate: u32,
    /// Samples not yet heard; the first one is sample number `heard`.
    samples: VecDeque<f32>,
    heard: u64,
    /// Samples taken in so far.
    total: u64,
    /// Each moment as of the sample count it was taken at, oldest first.
    moments: VecDeque<(u64, Moment)>,
}

impl Delayed {
    /// `rate`: visualization samples per second (mono, the output rate).
    pub fn new(rate: u32) -> Delayed {
        Delayed {
            rate: rate.max(1),
            samples: VecDeque::new(),
            heard: 0,
            total: 0,
            moments: VecDeque::new(),
        }
    }

    /// Starts over, with nothing held back.
    pub fn clear(&mut self) {
        *self = Delayed::new(self.rate);
    }

    /// Takes in what ampli just played: its samples, then where it is now.
    pub fn push(&mut self, samples: &[f32], now: Moment) {
        self.samples.extend(samples);
        self.total += samples.len() as u64;
        match self.moments.back_mut() {
            // Nothing played since: just the newest word on where it is.
            Some((at, last)) if *at == self.total => *last = now,
            _ => self.moments.push_back((self.total, now)),
        }
    }

    /// What is heard `delay` behind: its samples go to `out`, and where it is comes back.
    pub fn heard(&mut self, delay: Duration, out: &mut Vec<f32>) -> Option<Moment> {
        let behind = (delay.as_secs_f64() * f64::from(self.rate)) as u64;
        let target = self.total.saturating_sub(behind);
        if target > self.heard {
            let n = (target - self.heard) as usize;
            out.extend(self.samples.drain(..n.min(self.samples.len())));
            self.heard = target;
        }
        // Moments older than the newest one at or before `target` are past.
        while self.moments.len() > 1 && self.moments[1].0 <= target {
            self.moments.pop_front();
        }
        let &(at, moment) = self.moments.front()?;
        let seconds = |n: u64| Duration::from_secs_f64(n as f64 / f64::from(self.rate));
        let position = if at <= target {
            moment.position + seconds(target - at)
        } else {
            // Before anything taken in was heard (just started casting).
            moment.position.saturating_sub(seconds(at - target))
        };
        Some(Moment { position, ..moment })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(track: usize, seconds: f64) -> Moment {
        // Entry ids from a playlist of two.
        let mut playlist = ampli_core::Playlist::new();
        let ids: Vec<EntryId> = (0..2)
            .map(|i| {
                playlist.push(ampli_core::Track::new(ampli_core::Location::Url(format!(
                    "http://x/{i}"
                ))))
            })
            .collect();
        Moment {
            track: Some(ids[track - 1]),
            position: Duration::from_secs_f64(seconds),
        }
    }

    fn close(a: Moment, b: Moment) -> bool {
        a.track == b.track && (a.position.as_secs_f64() - b.position.as_secs_f64()).abs() < 1e-6
    }

    #[test]
    fn samples_and_position_come_out_the_delay_later() {
        // 10 samples a second; a 1 s delay.
        let mut d = Delayed::new(10);
        let delay = Duration::from_secs(1);
        let mut out = Vec::new();
        d.push(&[0.1; 5], at(1, 10.5));
        let heard = d.heard(delay, &mut out).unwrap();
        assert!(out.is_empty(), "nothing heard yet");
        assert!(close(heard, at(1, 10.0)), "{heard:?}");

        d.push(&[0.2; 10], at(1, 11.5));
        let heard = d.heard(delay, &mut out).unwrap();
        assert_eq!(out, [0.1; 5]);
        assert!(close(heard, at(1, 10.5)), "{heard:?}");

        // The next track starts in ampli; it is heard a second later.
        d.push(&[0.3; 5], at(2, 0.5));
        out.clear();
        let heard = d.heard(delay, &mut out).unwrap();
        assert_eq!(out, [0.2; 5]);
        assert!(
            close(heard, at(1, 11.0)),
            "still the first track: {heard:?}"
        );
        d.push(&[0.3; 10], at(2, 1.5));
        out.clear();
        let heard = d.heard(delay, &mut out).unwrap();
        assert_eq!(out, [&[0.2; 5][..], &[0.3; 5]].concat());
        assert!(close(heard, at(2, 0.5)), "{heard:?}");
    }

    #[test]
    fn a_pause_holds_what_is_heard() {
        let mut d = Delayed::new(10);
        let delay = Duration::from_secs(1);
        let mut out = Vec::new();
        d.push(&[0.0; 20], at(1, 2.0));
        let before = d.heard(delay, &mut out).unwrap();
        for _ in 0..5 {
            // Paused: nothing played, the same position.
            d.push(&[], at(1, 2.0));
            assert_eq!(d.heard(delay, &mut out), Some(before));
        }
        assert!(close(before, at(1, 1.0)));
        d.clear();
        assert_eq!(d.heard(delay, &mut out), None);
    }
}
