//! Equalizer settings: the data model shared by the UI and the audio DSP.

/// Center frequencies of the classic 10-band equalizer, in Hz.
pub const EQ_BANDS_HZ: [f32; 10] = [
    60.0, 170.0, 310.0, 600.0, 1_000.0, 3_000.0, 6_000.0, 12_000.0, 14_000.0, 16_000.0,
];

/// Maximum boost or cut for the preamp and each band, in dB.
pub const EQ_MAX_DB: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqSettings {
    pub enabled: bool,
    pub preamp_db: f32,
    pub bands_db: [f32; 10],
}

impl Default for EqSettings {
    fn default() -> Self {
        EqSettings {
            enabled: false,
            preamp_db: 0.0,
            bands_db: [0.0; 10],
        }
    }
}

impl EqSettings {
    /// Returns a copy with every gain limited to `±EQ_MAX_DB` (NaN becomes 0).
    pub fn clamped(mut self) -> Self {
        let clamp = |db: f32| {
            if db.is_nan() {
                0.0
            } else {
                db.clamp(-EQ_MAX_DB, EQ_MAX_DB)
            }
        };
        self.preamp_db = clamp(self.preamp_db);
        for band in &mut self.bands_db {
            *band = clamp(*band);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamped_limits_gains() {
        let eq = EqSettings {
            enabled: true,
            preamp_db: 20.0,
            bands_db: [-30.0; 10],
        }
        .clamped();
        assert_eq!(eq.preamp_db, EQ_MAX_DB);
        assert!(eq.bands_db.iter().all(|&b| b == -EQ_MAX_DB));
        let nan = EqSettings {
            preamp_db: f32::NAN,
            ..Default::default()
        }
        .clamped();
        assert_eq!(nan.preamp_db, 0.0);
    }
}
