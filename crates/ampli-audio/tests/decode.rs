//! Decoding real files end to end. WAV files are generated on the fly, so no binary fixtures
//! are needed; other codecs are covered by the corpus once it exists.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ampli_audio::{Decoder, probe};

/// Writes a 16-bit PCM WAV containing a sine wave.
fn write_wav(path: &Path, rate: u32, channels: u16, seconds: f32, freq: f32) {
    let frames = (rate as f32 * seconds) as u32;
    let data_len = frames * u32::from(channels) * 2;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    bytes.extend_from_slice(&(channels * 2).to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..frames {
        let s = (std::f32::consts::TAU * freq * i as f32 / rate as f32).sin() * 0.5;
        let s = (s * f32::from(i16::MAX)) as i16;
        for _ in 0..channels {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
    }
    std::fs::write(path, bytes).unwrap();
}

/// A unique temp file path for this test.
fn temp_wav(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("ampli-test-{}-{name}.wav", std::process::id()))
}

#[test]
fn decodes_wav_completely_with_correct_format() {
    let path = temp_wav("full");
    write_wav(&path, 44_100, 2, 1.0, 440.0);
    let mut decoder = Decoder::open(&path).unwrap();
    let info = decoder.info().clone();
    assert_eq!(info.sample_rate, 44_100);
    assert_eq!(info.channels, 2);
    assert_eq!(info.duration, Some(Duration::from_secs(1)));

    let mut chunk = Vec::new();
    let mut samples = 0;
    let mut peak = 0.0f32;
    while let Some(spec) = decoder.next_chunk(&mut chunk).unwrap() {
        assert_eq!((spec.sample_rate, spec.channels), (44_100, 2));
        samples += chunk.len();
        peak = chunk.iter().fold(peak, |p, s| p.max(s.abs()));
    }
    assert_eq!(samples, 44_100 * 2);
    assert!((peak - 0.5).abs() < 0.01, "peak {peak}");
    std::fs::remove_file(path).ok();
}

#[test]
fn seek_lands_near_target_and_decodes_the_rest() {
    let path = temp_wav("seek");
    write_wav(&path, 48_000, 1, 2.0, 1000.0);
    let mut decoder = Decoder::open(&path).unwrap();
    let landed = decoder.seek(Duration::from_millis(1500)).unwrap();
    assert!(
        landed.abs_diff(Duration::from_millis(1500)) < Duration::from_millis(50),
        "landed at {landed:?}"
    );
    let mut chunk = Vec::new();
    let mut frames = 0;
    while decoder.next_chunk(&mut chunk).unwrap().is_some() {
        frames += chunk.len();
    }
    let expected = 48_000 / 2;
    assert!(
        frames.abs_diff(expected) < 48_000 / 20,
        "{frames} frames after seek"
    );
    std::fs::remove_file(path).ok();
}

#[test]
fn probe_reports_missing_and_garbage_files_as_errors() {
    assert!(probe(Path::new("definitely/not/here.mp3")).is_err());
    let path = temp_wav("garbage");
    std::fs::write(&path, b"this is not audio").unwrap();
    assert!(probe(&path).is_err());
    std::fs::remove_file(path).ok();
}
