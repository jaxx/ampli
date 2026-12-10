//! ReplayGain: per-track loudness correction from tags.

use crate::decoder::ReplayGainTags;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReplayGainMode {
    #[default]
    Off,
    /// Each track at the same loudness.
    Track,
    /// Albums keep their internal dynamics.
    Album,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ReplayGain {
    pub mode: ReplayGainMode,
    /// Added to the tagged gain. Tracks without tags play unchanged.
    pub preamp_db: f32,
}

impl ReplayGain {
    /// Linear gain for a track. With a peak value, the gain is limited so the track can't clip.
    pub fn gain(&self, tags: &ReplayGainTags) -> f32 {
        let (gain_db, peak) = match self.mode {
            ReplayGainMode::Off => return 1.0,
            ReplayGainMode::Track => (
                tags.track_gain_db.or(tags.album_gain_db),
                tags.track_peak.or(tags.album_peak),
            ),
            ReplayGainMode::Album => (
                tags.album_gain_db.or(tags.track_gain_db),
                tags.album_peak.or(tags.track_peak),
            ),
        };
        let Some(db) = gain_db else {
            return 1.0;
        };
        let gain = 10f32.powf((db + self.preamp_db) / 20.0);
        match peak.filter(|&p| p > 0.0) {
            Some(peak) => gain.min(1.0 / peak),
            None => gain,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAGS: ReplayGainTags = ReplayGainTags {
        track_gain_db: Some(-6.0),
        track_peak: Some(0.5),
        album_gain_db: Some(-8.0),
        album_peak: Some(0.9),
    };

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn modes_pick_their_values() {
        let mut rg = ReplayGain::default();
        assert_eq!(rg.gain(&TAGS), 1.0);
        rg.mode = ReplayGainMode::Track;
        assert!(close(rg.gain(&TAGS), 0.501));
        rg.mode = ReplayGainMode::Album;
        assert!(close(rg.gain(&TAGS), 0.398));
        assert_eq!(rg.gain(&ReplayGainTags::default()), 1.0, "untagged");
    }

    #[test]
    fn peak_prevents_clipping() {
        let rg = ReplayGain {
            mode: ReplayGainMode::Track,
            preamp_db: 18.0,
        };
        // -6 + 18 = +12 dB would be about 4.0, but a peak of 0.5 only allows 2.0.
        assert!(close(rg.gain(&TAGS), 2.0));
    }
}
