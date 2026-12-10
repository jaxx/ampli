//! A small in-place radix-2 FFT, enough for a spectrum display.

use std::f32::consts::PI;

/// Precomputed tables for one transform size.
#[derive(Debug, Clone)]
pub struct Fft {
    n: usize,
    /// `cos` and `sin` of `-2πk/n` for `k < n/2`.
    twiddles: Vec<(f32, f32)>,
    /// Bit-reversed index of each position.
    reversed: Vec<usize>,
}

impl Fft {
    /// `n` must be a power of two.
    pub fn new(n: usize) -> Self {
        assert!(
            n.is_power_of_two() && n >= 2,
            "FFT size must be a power of two"
        );
        let bits = n.trailing_zeros();
        let twiddles = (0..n / 2)
            .map(|k| {
                let angle = -2.0 * PI * k as f32 / n as f32;
                (angle.cos(), angle.sin())
            })
            .collect();
        let reversed = (0..n)
            .map(|i| i.reverse_bits() >> (usize::BITS - bits))
            .collect();
        Fft {
            n,
            twiddles,
            reversed,
        }
    }

    /// Transforms `re`/`im` (both of length `n`) in place.
    pub fn transform(&self, re: &mut [f32], im: &mut [f32]) {
        assert!(re.len() == self.n && im.len() == self.n);
        for i in 0..self.n {
            let j = self.reversed[i];
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut size = 2;
        while size <= self.n {
            let half = size / 2;
            let step = self.n / size;
            for start in (0..self.n).step_by(size) {
                for k in 0..half {
                    let (wr, wi) = self.twiddles[k * step];
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            size *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_direct_dft() {
        let n = 16;
        let input: Vec<f32> = (0..n).map(|i| ((i * 7 % 5) as f32 - 2.0) * 0.3).collect();
        let (mut re, mut im) = (input.clone(), vec![0.0; n]);
        Fft::new(n).transform(&mut re, &mut im);
        for k in 0..n {
            let (mut er, mut ei) = (0.0f32, 0.0f32);
            for (t, x) in input.iter().enumerate() {
                let angle = -2.0 * PI * (k * t) as f32 / n as f32;
                er += x * angle.cos();
                ei += x * angle.sin();
            }
            assert!(
                (re[k] - er).abs() < 1e-4 && (im[k] - ei).abs() < 1e-4,
                "bin {k}"
            );
        }
    }

    #[test]
    fn a_sine_lands_in_its_bin() {
        let n = 256;
        let mut re: Vec<f32> = (0..n)
            .map(|i| (2.0 * PI * 10.0 * i as f32 / n as f32).sin())
            .collect();
        let mut im = vec![0.0; n];
        Fft::new(n).transform(&mut re, &mut im);
        let magnitude = |k: usize| (re[k] * re[k] + im[k] * im[k]).sqrt();
        let loudest = (0..n / 2)
            .max_by(|&a, &b| magnitude(a).total_cmp(&magnitude(b)))
            .unwrap();
        assert_eq!(loudest, 10);
        assert!((magnitude(10) - n as f32 / 2.0).abs() < 1e-2);
    }
}
