//! Equalizer presets: ampli's built-in set and the classic `.eqf` preset library format.
//!
//! `.eqf` layout (an interoperability format, documented publicly): a 31-byte header, then
//! entries of a 257-byte NUL-padded name followed by 11 bytes (10 bands, then the preamp).
//! Each value is 0..=63 where 0 is +12 dB and 63 is -12 dB.

use crate::eq::{EQ_MAX_DB, EqSettings};

const EQF_HEADER: &[u8; 31] = b"Winamp EQ library file v1.1\x1a!--";
const EQF_NAME_LEN: usize = 257;
const EQF_ENTRY_LEN: usize = EQF_NAME_LEN + 11;

#[derive(Debug, Clone, PartialEq)]
pub struct EqPreset {
    pub name: String,
    pub preamp_db: f32,
    pub bands_db: [f32; 10],
}

impl EqPreset {
    /// Applies the preset's gains, keeping the on/off state.
    pub fn apply(&self, eq: &mut EqSettings) {
        eq.preamp_db = self.preamp_db;
        eq.bands_db = self.bands_db;
        *eq = eq.clamped();
    }
}

/// ampli's own presets. Values were chosen by ear for this project.
pub fn builtin_presets() -> Vec<EqPreset> {
    let p = |name: &str, preamp_db: f32, bands_db: [f32; 10]| EqPreset {
        name: name.into(),
        preamp_db,
        bands_db,
    };
    vec![
        p("Flat", 0.0, [0.0; 10]),
        p(
            "Warm",
            -2.0,
            [3.0, 2.5, 1.5, 0.5, 0.0, -0.5, -1.0, -1.5, -2.0, -2.0],
        ),
        p(
            "Bright",
            -2.0,
            [-1.0, -1.0, -0.5, 0.0, 0.5, 1.5, 3.0, 4.0, 4.5, 4.5],
        ),
        p(
            "Low end",
            -4.0,
            [6.0, 5.0, 3.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        ),
        p(
            "Voices",
            -1.5,
            [-2.0, -1.5, 0.0, 2.0, 3.0, 2.5, 1.0, 0.0, -0.5, -1.0],
        ),
        p(
            "Smile",
            -3.5,
            [4.5, 3.0, 0.5, -1.5, -2.0, -1.0, 1.0, 3.0, 4.0, 4.5],
        ),
        p(
            "Small speakers",
            -3.0,
            [-4.0, 2.0, 3.0, 1.5, 0.0, 0.5, 1.5, 2.0, 1.0, 0.0],
        ),
        p(
            "Night",
            0.0,
            [-5.0, -3.0, -1.0, 0.0, 0.5, 0.5, 0.0, -1.0, -2.0, -3.0],
        ),
    ]
}

fn byte_to_db(b: u8) -> f32 {
    let t = f32::from(b.min(63)) / 63.0; // 0 = top
    EQ_MAX_DB - t * 2.0 * EQ_MAX_DB
}

fn db_to_byte(db: f32) -> u8 {
    let t = (EQ_MAX_DB - db.clamp(-EQ_MAX_DB, EQ_MAX_DB)) / (2.0 * EQ_MAX_DB);
    (t * 63.0).round() as u8
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EqfError {
    #[error("not an equalizer preset file")]
    BadHeader,
}

/// Reads every preset in a `.eqf` file. Trailing partial entries are ignored.
pub fn parse_eqf(bytes: &[u8]) -> Result<Vec<EqPreset>, EqfError> {
    // Accept any version digit; some tools write v1.0.
    if bytes.len() < EQF_HEADER.len() || !bytes.starts_with(&EQF_HEADER[..24]) {
        return Err(EqfError::BadHeader);
    }
    Ok(bytes[EQF_HEADER.len()..]
        .as_chunks::<EQF_ENTRY_LEN>()
        .0
        .iter()
        .map(|entry| {
            let (name, values) = entry.split_at(EQF_NAME_LEN);
            let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
            let mut bands_db = [0.0; 10];
            for (slot, &b) in bands_db.iter_mut().zip(values) {
                *slot = byte_to_db(b);
            }
            EqPreset {
                name: String::from_utf8_lossy(&name[..end]).into_owned(),
                preamp_db: byte_to_db(values[10]),
                bands_db,
            }
        })
        .collect())
}

/// Writes presets as a `.eqf` file.
pub fn write_eqf(presets: &[EqPreset]) -> Vec<u8> {
    let mut out = EQF_HEADER.to_vec();
    for preset in presets {
        let mut name = [0u8; EQF_NAME_LEN];
        let bytes = preset.name.as_bytes();
        let n = bytes.len().min(EQF_NAME_LEN - 1);
        name[..n].copy_from_slice(&bytes[..n]);
        out.extend_from_slice(&name);
        out.extend(preset.bands_db.iter().map(|&db| db_to_byte(db)));
        out.push(db_to_byte(preset.preamp_db));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eqf_round_trips_within_one_step() {
        let presets = builtin_presets();
        let parsed = parse_eqf(&write_eqf(&presets)).unwrap();
        assert_eq!(parsed.len(), presets.len());
        let step = 2.0 * EQ_MAX_DB / 63.0;
        for (a, b) in presets.iter().zip(&parsed) {
            assert_eq!(a.name, b.name);
            assert!((a.preamp_db - b.preamp_db).abs() <= step / 2.0 + 1e-4);
            for (x, y) in a.bands_db.iter().zip(b.bands_db) {
                assert!((x - y).abs() <= step / 2.0 + 1e-4);
            }
        }
    }

    #[test]
    fn eqf_extremes_and_bad_header() {
        assert_eq!(byte_to_db(0), EQ_MAX_DB);
        assert_eq!(byte_to_db(63), -EQ_MAX_DB);
        assert_eq!(db_to_byte(0.0), 32);
        assert_eq!(parse_eqf(b"hello"), Err(EqfError::BadHeader));
    }

    #[test]
    fn builtin_presets_are_in_range() {
        for p in builtin_presets() {
            let mut eq = EqSettings::default();
            p.apply(&mut eq);
            assert_eq!(eq.bands_db, p.bands_db, "{}", p.name);
        }
    }
}
