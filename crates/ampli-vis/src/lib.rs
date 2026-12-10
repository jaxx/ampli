//! Visualization analysis for ampli: a spectrum analyzer (FFT) with falling bars and peaks,
//! and oscilloscope data, sized for the classic 76×16 pixel display.
//!
//! The UI feeds the [`Analyzer`] with the samples that were just played and asks it for a
//! [`VisFrame`] once per frame. The frame holds pixel heights, so drawing it is trivial.

mod fft;

use std::time::Duration;

pub use fft::Fft;

/// Columns in the display.
pub const WIDTH: usize = 75;
/// Rows in the display.
pub const HEIGHT: u8 = 16;
/// Bars in "thick" mode: 3 pixels wide with a 1 pixel gap.
pub const THICK_BANDS: usize = 19;

/// Samples per transform: about 43 ms at 48 kHz, 23 Hz per bin.
const FFT_SIZE: usize = 2048;
/// Lowest and highest frequency shown.
const F_MIN: f32 = 30.0;
const F_MAX: f32 = 16_000.0;
/// Levels (in dB, after the tilt) that map to an empty and a full bar.
const DB_FLOOR: f32 = -66.0;
const DB_CEIL: f32 = -6.0;
/// Spectrum tilt in dB per octave around 1 kHz. Music has much more energy in the bass than
/// in the treble; the tilt makes both sides of the display move.
const TILT_DB_PER_OCTAVE: f32 = 3.0;
/// How long a peak marker stays put before it falls, and how fast it speeds up.
const PEAK_HOLD: f32 = 0.35;
const PEAK_GRAVITY: f32 = 3.0;
/// Time span of the oscilloscope.
const SCOPE_SECONDS: f32 = 0.0075;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VisMode {
    #[default]
    Spectrum,
    Oscilloscope,
    Off,
}

/// How fast the spectrum bars fall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Falloff {
    Slow,
    #[default]
    Medium,
    Fast,
}

impl Falloff {
    /// Bar heights per second.
    fn rate(self) -> f32 {
        match self {
            Falloff::Slow => 0.9,
            Falloff::Medium => 1.8,
            Falloff::Fast => 3.6,
        }
    }
}

/// User settings for the visualizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisSettings {
    pub mode: VisMode,
    /// 19 wide bars instead of 75 thin ones.
    pub thick_bars: bool,
    pub peaks: bool,
    pub falloff: Falloff,
}

impl Default for VisSettings {
    fn default() -> Self {
        VisSettings {
            mode: VisMode::Spectrum,
            thick_bars: true,
            peaks: true,
            falloff: Falloff::Medium,
        }
    }
}

impl VisSettings {
    /// The next mode, as a click on the display does: spectrum, oscilloscope, off.
    pub fn cycled(self) -> Self {
        let mode = match self.mode {
            VisMode::Spectrum => VisMode::Oscilloscope,
            VisMode::Oscilloscope => VisMode::Off,
            VisMode::Off => VisMode::Spectrum,
        };
        VisSettings { mode, ..self }
    }
}

/// What to draw, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisFrame {
    pub mode: VisMode,
    /// Bars in use: [`THICK_BANDS`] or [`WIDTH`].
    pub bands: usize,
    /// Bar heights, 0 ..= [`HEIGHT`].
    pub bars: [u8; WIDTH],
    /// Peak marker heights, 0 (none) ..= [`HEIGHT`].
    pub peaks: [u8; WIDTH],
    /// Oscilloscope row per column, 0 (top) ..< [`HEIGHT`].
    pub scope: [u8; WIDTH],
}

impl Default for VisFrame {
    fn default() -> Self {
        VisFrame {
            mode: VisMode::Off,
            bands: 0,
            bars: [0; WIDTH],
            peaks: [0; WIDTH],
            scope: [HEIGHT / 2; WIDTH],
        }
    }
}

/// Turns played samples into display frames.
#[derive(Debug, Clone)]
pub struct Analyzer {
    rate: u32,
    fft: Fft,
    window: Vec<f32>,
    /// The last [`FFT_SIZE`] samples, as a ring.
    history: Vec<f32>,
    write: usize,
    /// Samples pushed since the last update.
    fresh: usize,
    re: Vec<f32>,
    im: Vec<f32>,
    /// Band edges in FFT bins and tilt in dB, for the current band count.
    layout: Vec<(f32, f32, f32)>,
    levels: [f32; WIDTH],
    peaks: [f32; WIDTH],
    peak_hold: [f32; WIDTH],
    peak_speed: [f32; WIDTH],
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Self {
        let window = (0..FFT_SIZE)
            .map(|i| {
                let x = i as f32 / (FFT_SIZE - 1) as f32;
                0.5 - 0.5 * (2.0 * std::f32::consts::PI * x).cos()
            })
            .collect();
        Analyzer {
            rate: sample_rate.max(1),
            fft: Fft::new(FFT_SIZE),
            window,
            history: vec![0.0; FFT_SIZE],
            write: 0,
            fresh: 0,
            re: vec![0.0; FFT_SIZE],
            im: vec![0.0; FFT_SIZE],
            layout: Vec::new(),
            levels: [0.0; WIDTH],
            peaks: [0.0; WIDTH],
            peak_hold: [0.0; WIDTH],
            peak_speed: [0.0; WIDTH],
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    /// Adds mono samples that were just played.
    pub fn push(&mut self, samples: &[f32]) {
        for &s in samples {
            self.history[self.write] = s;
            self.write = (self.write + 1) % FFT_SIZE;
        }
        self.fresh += samples.len();
    }

    /// Forgets everything (on stop).
    pub fn clear(&mut self) {
        self.history.fill(0.0);
        self.fresh = 0;
        self.levels = [0.0; WIDTH];
        self.peaks = [0.0; WIDTH];
        self.peak_hold = [0.0; WIDTH];
        self.peak_speed = [0.0; WIDTH];
    }

    /// Advances by `dt` and returns what to draw. Without fresh samples (paused), the bars
    /// fall.
    pub fn update(&mut self, dt: Duration, settings: &VisSettings) -> VisFrame {
        let dt = dt.as_secs_f32().min(0.25);
        let bands = if settings.thick_bars {
            THICK_BANDS
        } else {
            WIDTH
        };
        if self.layout.len() != bands {
            self.layout = band_layout(bands, self.rate);
            self.levels = [0.0; WIDTH];
            self.peaks = [0.0; WIDTH];
        }
        let fresh = std::mem::take(&mut self.fresh) > 0;
        let mut targets = [0.0f32; WIDTH];
        if fresh && settings.mode == VisMode::Spectrum {
            self.spectrum(&mut targets[..bands]);
        }
        let fall = settings.falloff.rate() * dt;
        for (i, &target) in targets[..bands].iter().enumerate() {
            let level = &mut self.levels[i];
            *level = target.max(*level - fall).max(0.0);
            if *level >= self.peaks[i] {
                self.peaks[i] = *level;
                self.peak_hold[i] = PEAK_HOLD;
                self.peak_speed[i] = 0.0;
            } else if self.peak_hold[i] > 0.0 {
                self.peak_hold[i] -= dt;
            } else {
                self.peak_speed[i] += PEAK_GRAVITY * dt;
                self.peaks[i] = (self.peaks[i] - self.peak_speed[i] * dt).max(0.0);
            }
        }

        let mut frame = VisFrame {
            mode: settings.mode,
            bands,
            ..VisFrame::default()
        };
        let to_px = |v: f32| {
            (v * f32::from(HEIGHT))
                .round()
                .clamp(0.0, f32::from(HEIGHT)) as u8
        };
        for i in 0..bands {
            frame.bars[i] = to_px(self.levels[i]);
            if settings.peaks {
                frame.peaks[i] = to_px(self.peaks[i]);
            }
        }
        if fresh && settings.mode == VisMode::Oscilloscope {
            self.scope(&mut frame.scope);
        }
        frame
    }

    /// Bar targets (0..1) for each band from the latest samples.
    fn spectrum(&mut self, out: &mut [f32]) {
        for i in 0..FFT_SIZE {
            let s = self.history[(self.write + i) % FFT_SIZE];
            self.re[i] = s * self.window[i];
            self.im[i] = 0.0;
        }
        self.fft.transform(&mut self.re, &mut self.im);
        // A full-scale sine peaks at N/4 after the Hann window: normalize that to 1.
        let norm = 4.0 / FFT_SIZE as f32;
        let bins = FFT_SIZE / 2;
        let magnitude = |re: &[f32], im: &[f32], k: usize| {
            let k = k.min(bins - 1);
            (re[k] * re[k] + im[k] * im[k]).sqrt() * norm
        };
        for (slot, &(lo, hi, tilt)) in out.iter_mut().zip(&self.layout) {
            let amplitude = if hi - lo < 1.0 {
                // Narrower than a bin: interpolate at the band center.
                let center = (lo + hi) / 2.0;
                let k = center.floor() as usize;
                let t = center - k as f32;
                magnitude(&self.re, &self.im, k) * (1.0 - t)
                    + magnitude(&self.re, &self.im, k + 1) * t
            } else {
                (lo.ceil() as usize..=(hi.floor() as usize).min(bins - 1))
                    .map(|k| magnitude(&self.re, &self.im, k))
                    .fold(0.0, f32::max)
            };
            let db = 20.0 * amplitude.max(1e-9).log10() + tilt;
            *slot = ((db - DB_FLOOR) / (DB_CEIL - DB_FLOOR)).clamp(0.0, 1.0);
        }
    }

    /// Oscilloscope rows from the most recent samples.
    fn scope(&self, out: &mut [u8; WIDTH]) {
        let span = ((self.rate as f32 * SCOPE_SECONDS) as usize).clamp(WIDTH, FFT_SIZE);
        let per_column = span as f32 / WIDTH as f32;
        let start = (self.write + FFT_SIZE - span) % FFT_SIZE;
        let center = f32::from(HEIGHT) / 2.0;
        for (x, row) in out.iter_mut().enumerate() {
            let from = (x as f32 * per_column) as usize;
            let to = (((x + 1) as f32 * per_column) as usize).max(from + 1);
            let sum: f32 = (from..to)
                .map(|i| self.history[(start + i) % FFT_SIZE])
                .sum();
            let value = sum / (to - from) as f32;
            *row = (center - value * center)
                .floor()
                .clamp(0.0, f32::from(HEIGHT - 1)) as u8;
        }
    }
}

/// Band edges in FFT bins plus the tilt for each band. Frequencies follow a squared curve:
/// a few bands for the bass, most of them for the mids and treble where detail is.
fn band_layout(bands: usize, rate: u32) -> Vec<(f32, f32, f32)> {
    let top = F_MAX.min(rate as f32 * 0.45);
    let freq = |x: f32| F_MIN + (top - F_MIN) * x * x;
    let bin = |f: f32| f * FFT_SIZE as f32 / rate as f32;
    (0..bands)
        .map(|i| {
            let lo = freq(i as f32 / bands as f32);
            let hi = freq((i + 1) as f32 / bands as f32);
            let center = (lo * hi).sqrt();
            let tilt = TILT_DB_PER_OCTAVE * (center / 1000.0).log2();
            (bin(lo), bin(hi), tilt)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, freq: f32, amplitude: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| amplitude * (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    fn thin() -> VisSettings {
        VisSettings {
            thick_bars: false,
            ..VisSettings::default()
        }
    }

    #[test]
    fn a_tone_lights_one_region_of_the_spectrum() {
        let mut low = Analyzer::new(48_000);
        low.push(&sine(48_000, 200.0, 0.8, 4096));
        let low = low.update(Duration::from_millis(33), &thin());
        let mut high = Analyzer::new(48_000);
        high.push(&sine(48_000, 6000.0, 0.8, 4096));
        let high = high.update(Duration::from_millis(33), &thin());

        let loudest = |f: &VisFrame| (0..WIDTH).max_by_key(|&i| f.bars[i]).unwrap();
        assert!(loudest(&low) < loudest(&high));
        assert!(low.bars[loudest(&low)] >= 12, "{:?}", low.bars);
        // Far from the tone the bars stay low.
        assert!(low.bars[WIDTH - 1] <= 2);
    }

    #[test]
    fn bars_fall_without_new_samples_and_peaks_hold_then_fall() {
        let mut a = Analyzer::new(44_100);
        a.push(&sine(44_100, 1000.0, 1.0, 4096));
        let settings = VisSettings::default();
        let first = a.update(Duration::from_millis(33), &settings);
        let band = (0..THICK_BANDS).max_by_key(|&i| first.bars[i]).unwrap();
        let after = a.update(Duration::from_millis(200), &settings);
        assert!(after.bars[band] < first.bars[band]);
        assert_eq!(after.peaks[band], first.peaks[band], "peak holds");
        let mut last = after;
        for _ in 0..30 {
            last = a.update(Duration::from_millis(100), &settings);
        }
        assert_eq!(last.bars[band], 0);
        assert_eq!(last.peaks[band], 0);
    }

    #[test]
    fn silence_is_empty_and_scope_follows_the_wave() {
        let mut a = Analyzer::new(44_100);
        a.push(&[0.0; 4096]);
        let spectrum = a.update(Duration::from_millis(33), &VisSettings::default());
        assert!(spectrum.bars.iter().all(|&b| b == 0));

        let scope = VisSettings {
            mode: VisMode::Oscilloscope,
            ..VisSettings::default()
        };
        a.push(&[0.0; 4096]);
        let flat = a.update(Duration::from_millis(33), &scope);
        assert!(flat.scope.iter().all(|&r| r == HEIGHT / 2));
        a.push(&[1.0; 4096]);
        let top = a.update(Duration::from_millis(33), &scope);
        assert!(top.scope.iter().all(|&r| r == 0));
    }

    #[test]
    fn clicking_cycles_modes() {
        let s = VisSettings::default();
        assert_eq!(s.cycled().mode, VisMode::Oscilloscope);
        assert_eq!(s.cycled().cycled().mode, VisMode::Off);
        assert_eq!(s.cycled().cycled().cycled(), s);
    }
}
