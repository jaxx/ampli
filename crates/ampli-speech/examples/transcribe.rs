//! Prints what Whisper hears in an audio file, window by window, and how long it took.
//!
//! `cargo run --release -p ampli-speech --example transcribe -- <model folder> <audio file> [window seconds] [language]`

use std::path::Path;
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let [_, model, file, ..] = args.as_slice() else {
        return Err(
            "usage: transcribe <model folder> <audio file> [window seconds] [language]".into(),
        );
    };
    let window: f32 = args.get(3).map_or(Ok(20.0), |s| s.parse())?;
    let language = args.get(4).map(String::as_str);
    let pcm = decode(Path::new(file))?;
    let model = ampli_speech::Model::load(Path::new(model))?;
    let rate = ampli_speech::SAMPLE_RATE as f32;
    let step = (window * rate) as usize;
    for (i, chunk) in pcm.chunks(step).enumerate() {
        let started = Instant::now();
        let audio = model.encode(chunk)?;
        let heard = model.transcribe(&audio, language, None, Duration::from_secs(30))?;
        let from = i as f32 * window;
        println!(
            "== {from:.0}-{:.0} s, {}, {:.1?}",
            from + chunk.len() as f32 / rate,
            heard.language,
            started.elapsed()
        );
        for s in heard.segments {
            println!(
                "  {:6.2} {:6.2}  {}",
                from + s.start.as_secs_f32(),
                from + s.end.as_secs_f32(),
                s.text
            );
        }
    }
    Ok(())
}

/// The file as mono audio at Whisper's sample rate.
fn decode(path: &Path) -> Result<Vec<f32>, Box<dyn std::error::Error>> {
    let mut decoder = ampli_audio::Decoder::open(path)?;
    let (mut chunk, mut mono, mut rate) = (Vec::new(), Vec::new(), 0);
    while let Some(spec) = decoder.next_chunk(&mut chunk)? {
        rate = spec.sample_rate;
        mono.extend(
            chunk
                .chunks(spec.channels)
                .map(|f| f.iter().sum::<f32>() / f.len() as f32),
        );
    }
    let mut resampler = ampli_audio::StreamResampler::new(rate, ampli_speech::SAMPLE_RATE, 1)?;
    let mut out = Vec::new();
    resampler.process(&mono, &mut out)?;
    resampler.finish(&mut out)?;
    Ok(out)
}
