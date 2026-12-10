//! 10-band graphic equalizer: one peaking biquad per band and channel, plus a preamp.

use ampli_core::{EQ_BANDS_HZ, EqSettings};

/// Bandwidth of each band. The classic bands are roughly an octave apart.
const BAND_Q: f64 = 1.2;

/// Biquad in transposed direct form II. Coefficients are normalized by `a0`.
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    /// Sets peaking-EQ coefficients (RBJ Audio EQ Cookbook), keeping the filter state.
    fn set_peaking(&mut self, sample_rate: f64, freq: f64, q: f64, gain_db: f64) {
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = std::f64::consts::TAU * freq / sample_rate;
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha / a;
        self.b0 = (1.0 + alpha * a) / a0;
        self.b1 = -2.0 * cos / a0;
        self.b2 = (1.0 - alpha * a) / a0;
        self.a1 = -2.0 * cos / a0;
        self.a2 = (1.0 - alpha / a) / a0;
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// Equalizer for interleaved `f32` audio at a fixed sample rate and channel count.
#[derive(Debug, Clone)]
pub struct Equalizer {
    sample_rate: f64,
    channels: usize,
    settings: EqSettings,
    preamp: f64,
    /// Which bands are processed: non-zero gain and below the Nyquist limit.
    active: [bool; 10],
    /// `filters[channel][band]`
    filters: Vec<[Biquad; 10]>,
}

impl Equalizer {
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        let mut eq = Equalizer {
            sample_rate: f64::from(sample_rate),
            channels,
            settings: EqSettings::default(),
            preamp: 1.0,
            active: [false; 10],
            filters: vec![[Biquad::default(); 10]; channels],
        };
        eq.set_settings(EqSettings::default());
        eq
    }

    pub fn settings(&self) -> EqSettings {
        self.settings
    }

    /// Applies new gains. Filter state is kept, so changes while playing don't click.
    pub fn set_settings(&mut self, settings: EqSettings) {
        let settings = settings.clamped();
        self.settings = settings;
        self.preamp = 10f64.powf(f64::from(settings.preamp_db) / 20.0);
        let nyquist_limit = self.sample_rate * 0.45;
        for (band, (&freq, &gain)) in EQ_BANDS_HZ.iter().zip(&settings.bands_db).enumerate() {
            let freq = f64::from(freq);
            let active = settings.enabled && gain != 0.0 && freq < nyquist_limit;
            if !active && self.active[band] {
                self.filters.iter_mut().for_each(|f| f[band].reset());
            }
            self.active[band] = active;
            if active {
                for filters in &mut self.filters {
                    filters[band].set_peaking(self.sample_rate, freq, BAND_Q, f64::from(gain));
                }
            }
        }
    }

    /// Clears filter state, e.g. after a seek, so old audio doesn't ring into new audio.
    pub fn reset(&mut self) {
        self.filters.iter_mut().flatten().for_each(Biquad::reset);
    }

    /// Processes interleaved samples in place.
    pub fn process(&mut self, samples: &mut [f32]) {
        if !self.settings.enabled {
            return;
        }
        for frame in samples.chunks_exact_mut(self.channels) {
            for (sample, filters) in frame.iter_mut().zip(&mut self.filters) {
                let mut x = f64::from(*sample) * self.preamp;
                for (filter, _) in filters.iter_mut().zip(self.active).filter(|(_, a)| *a) {
                    x = filter.process(x);
                }
                *sample = x as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn sine(freq: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let s = (std::f32::consts::TAU * freq * i as f32 / RATE as f32).sin() * 0.1;
                [s, s]
            })
            .collect()
    }

    /// RMS of the left channel, skipping the filter's settling time.
    fn rms(samples: &[f32]) -> f32 {
        let left: Vec<f32> = samples
            .iter()
            .step_by(2)
            .skip(RATE as usize / 10)
            .copied()
            .collect();
        (left.iter().map(|s| s * s).sum::<f32>() / left.len() as f32).sqrt()
    }

    fn gain_db(eq: &mut Equalizer, freq: f32) -> f32 {
        let input = sine(freq, RATE as usize / 2);
        let mut output = input.clone();
        eq.reset();
        eq.process(&mut output);
        20.0 * (rms(&output) / rms(&input)).log10()
    }

    #[test]
    fn disabled_eq_is_bit_exact_passthrough() {
        let mut eq = Equalizer::new(RATE, 2);
        eq.set_settings(EqSettings {
            enabled: false,
            preamp_db: 6.0,
            bands_db: [12.0; 10],
        });
        let input = sine(1000.0, 1000);
        let mut output = input.clone();
        eq.process(&mut output);
        assert_eq!(input, output);
    }

    #[test]
    fn boosted_band_raises_its_frequency_and_spares_distant_ones() {
        let mut eq = Equalizer::new(RATE, 2);
        let mut bands = [0.0; 10];
        bands[4] = 12.0; // 1 kHz
        eq.set_settings(EqSettings {
            enabled: true,
            preamp_db: 0.0,
            bands_db: bands,
        });
        let at_band = gain_db(&mut eq, 1000.0);
        let far_away = gain_db(&mut eq, 60.0);
        assert!(
            (at_band - 12.0).abs() < 0.5,
            "gain at 1 kHz was {at_band} dB"
        );
        assert!(far_away.abs() < 0.5, "gain at 60 Hz was {far_away} dB");
    }

    #[test]
    fn preamp_scales_everything() {
        let mut eq = Equalizer::new(RATE, 2);
        eq.set_settings(EqSettings {
            enabled: true,
            preamp_db: -6.0,
            bands_db: [0.0; 10],
        });
        let gain = gain_db(&mut eq, 440.0);
        assert!((gain + 6.0).abs() < 0.1, "preamp gain was {gain} dB");
    }

    #[test]
    fn bands_above_nyquist_are_skipped() {
        let mut eq = Equalizer::new(22_050, 1);
        eq.set_settings(EqSettings {
            enabled: true,
            preamp_db: 0.0,
            bands_db: [12.0; 10],
        });
        assert!(!eq.active[9], "16 kHz is above Nyquist at 22.05 kHz");
        let mut samples = vec![0.5; 512];
        eq.process(&mut samples);
        assert!(samples.iter().all(|s| s.is_finite()));
    }
}
