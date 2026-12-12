//! The mel filter bank Whisper's spectrogram uses: librosa's `filters.mel(sr=16000,
//! n_fft=400, n_mels=80)`, Slaney-style mel scale and area normalization.

const SAMPLE_RATE: f64 = 16_000.0;
const N_FFT: usize = 400;

/// Hz to mel on the Slaney scale: linear below 1 kHz, logarithmic above.
fn hz_to_mel(hz: f64) -> f64 {
    let (f_sp, min_log_hz, min_log_mel) = (200.0 / 3.0, 1000.0, 15.0);
    let log_step = 6.4f64.ln() / 27.0;
    if hz >= min_log_hz {
        min_log_mel + (hz / min_log_hz).ln() / log_step
    } else {
        hz / f_sp
    }
}

fn mel_to_hz(mel: f64) -> f64 {
    let (f_sp, min_log_hz, min_log_mel) = (200.0 / 3.0, 1000.0, 15.0);
    let log_step = 6.4f64.ln() / 27.0;
    if mel >= min_log_mel {
        min_log_hz * (log_step * (mel - min_log_mel)).exp()
    } else {
        mel * f_sp
    }
}

/// `n_mels` rows of `N_FFT / 2 + 1` weights, row after row.
pub fn filters(n_mels: usize) -> Vec<f32> {
    let n_freqs = N_FFT / 2 + 1;
    let fft_freqs: Vec<f64> = (0..n_freqs)
        .map(|i| i as f64 * SAMPLE_RATE / N_FFT as f64)
        .collect();
    let (low, high) = (hz_to_mel(0.0), hz_to_mel(SAMPLE_RATE / 2.0));
    let mel_freqs: Vec<f64> = (0..n_mels + 2)
        .map(|i| mel_to_hz(low + (high - low) * i as f64 / (n_mels + 1) as f64))
        .collect();
    let mut weights = vec![0f32; n_mels * n_freqs];
    for m in 0..n_mels {
        let (left, center, right) = (mel_freqs[m], mel_freqs[m + 1], mel_freqs[m + 2]);
        let norm = 2.0 / (right - left);
        for (k, &f) in fft_freqs.iter().enumerate() {
            let rising = (f - left) / (center - left);
            let falling = (right - f) / (right - center);
            weights[m * n_freqs + k] = (rising.min(falling).max(0.0) * norm) as f32;
        }
    }
    weights
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_turns_logarithmic_at_one_kilohertz() {
        assert!((hz_to_mel(1000.0) - 15.0).abs() < 1e-9);
        for hz in [0.0, 440.0, 1000.0, 3000.0, 8000.0] {
            assert!((mel_to_hz(hz_to_mel(hz)) - hz).abs() < 1e-6);
        }
    }

    #[test]
    fn filters_are_triangles_covering_the_spectrum() {
        let f = filters(80);
        assert_eq!(f.len(), 80 * 201);
        // Every filter has some weight, and every bin but DC and Nyquist belongs to one.
        for m in 0..80 {
            assert!(
                f[m * 201..(m + 1) * 201].iter().any(|&w| w > 0.0),
                "filter {m}"
            );
        }
        for k in 1..200 {
            assert!((0..80).any(|m| f[m * 201 + k] > 0.0), "bin {k}");
        }
        // librosa gives the first filter 0.024862595 at bin 1 (40 Hz).
        assert!((f[1] - 0.024_862_595).abs() < 1e-8, "{}", f[1]);
    }
}
