//! Recognizes sung words with OpenAI's Whisper (MIT), run on the CPU through candle. ampli
//! uses it to line up radio lyrics with the singing: the words and when they were sung
//! within a short window of audio are all it needs.
//!
//! The model is not bundled: [`MODEL_FILES`] lists what to download into a folder, which
//! [`Model::load`] then reads.

mod mel;
mod tokens;

use std::fmt;
use std::path::Path;
use std::time::{Duration, Instant};

use candle_core::{Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as m, Config, audio, model::Whisper};

use tokens::Vocab;

/// The sample rate [`Model::transcribe`] takes.
pub const SAMPLE_RATE: u32 = m::SAMPLE_RATE as u32;
/// The longest audio one call looks at.
pub const MAX_WINDOW: Duration = Duration::from_secs(m::CHUNK_LENGTH as u64);

/// One file of the model: its name in the model folder, where to get it and its SHA-256.
#[derive(Debug, Clone, Copy)]
pub struct ModelFile {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

/// Whisper "base" (multilingual), from OpenAI's own repository, pinned to one revision.
pub const MODEL_FILES: [ModelFile; 3] = [
    ModelFile {
        name: "config.json",
        url: "https://huggingface.co/openai/whisper-base/resolve/e37978b90ca9030d5170a5c07aadb050351a65bb/config.json",
        sha256: "a153c53883a6799b6f056b4a8d1a515c9926d03994682ba88a7616618d7da0c1",
        size: 1_983,
    },
    ModelFile {
        name: "tokenizer.json",
        url: "https://huggingface.co/openai/whisper-base/resolve/e37978b90ca9030d5170a5c07aadb050351a65bb/tokenizer.json",
        sha256: "27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566",
        size: 2_480_466,
    },
    ModelFile {
        name: "model.safetensors",
        url: "https://huggingface.co/openai/whisper-base/resolve/e37978b90ca9030d5170a5c07aadb050351a65bb/model.safetensors",
        sha256: "07cadb9f25677c8d50df603e66a98fbd842cce45047139baeb16e6219a1e807b",
        size: 290_403_936,
    },
];

#[derive(Debug)]
pub enum SpeechError {
    /// The model files are missing or unreadable.
    Model(String),
    /// Running the model failed.
    Run(String),
}

impl fmt::Display for SpeechError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpeechError::Model(e) => write!(f, "speech model: {e}"),
            SpeechError::Run(e) => write!(f, "speech recognition: {e}"),
        }
    }
}

impl std::error::Error for SpeechError {}

impl From<candle_core::Error> for SpeechError {
    fn from(e: candle_core::Error) -> Self {
        SpeechError::Run(e.to_string())
    }
}

/// Words heard together, with when they started and ended within the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start: Duration,
    pub end: Duration,
    pub text: String,
}

/// What was heard in a window of audio.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transcript {
    /// The language Whisper took the window for, e.g. "en".
    pub language: String,
    pub segments: Vec<Segment>,
}

/// A loaded Whisper model.
pub struct Model {
    whisper: Whisper,
    config: Config,
    vocab: Vocab,
    filters: Vec<f32>,
    /// Added to the logits: rules out tokens Whisper should never produce here.
    suppress: Tensor,
    device: Device,
}

impl fmt::Debug for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Model").finish_non_exhaustive()
    }
}

/// Token ids the decoder needs.
struct Special {
    sot: u32,
    eot: u32,
    transcribe: u32,
    translate: u32,
    no_timestamps: u32,
    /// The first timestamp token, `<|0.00|>`; each next one is 20 ms later.
    timestamp_begin: u32,
}

/// The most tokens one window may produce (Whisper's own limit is half its context).
const MAX_TOKENS: usize = 224;
/// Seconds per timestamp token.
const TIMESTAMP_STEP: f32 = 0.02;
/// The first timestamp may be at most this late (Whisper's `max_initial_timestamp`).
const MAX_INITIAL_TIMESTAMP: f32 = 1.0;

impl Model {
    /// Reads the model from a folder holding the [`MODEL_FILES`].
    pub fn load(dir: &Path) -> Result<Model, SpeechError> {
        let read = |name: &str| {
            std::fs::read(dir.join(name))
                .map_err(|e| SpeechError::Model(format!("cannot read {name}: {e}")))
        };
        let config: Config = serde_json::from_slice(&read("config.json")?)
            .map_err(|e| SpeechError::Model(format!("config.json: {e}")))?;
        let vocab = Vocab::parse(&read("tokenizer.json")?)?;
        let device = Device::Cpu;
        let weights = dir.join("model.safetensors");
        // SAFETY: the file is mapped only while the weights are copied out of it below; it is
        // ampli's own download in its config folder, not something changed meanwhile.
        #[allow(unsafe_code)]
        let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[weights], m::DTYPE, &device) }
            .map_err(|e| SpeechError::Model(format!("model.safetensors: {e}")))?;
        let whisper = Whisper::load(&vb, config.clone())
            .map_err(|e| SpeechError::Model(format!("model.safetensors: {e}")))?;
        let mut suppress = vec![0f32; config.vocab_size];
        for &id in &config.suppress_tokens {
            if let Some(s) = suppress.get_mut(id as usize) {
                *s = f32::NEG_INFINITY;
            }
        }
        if let Some(s) = suppress.get_mut(vocab.id(m::NO_TIMESTAMPS_TOKEN)? as usize) {
            *s = f32::NEG_INFINITY;
        }
        let suppress = Tensor::new(suppress.as_slice(), &device)?;
        Ok(Model {
            filters: mel::filters(config.num_mel_bins),
            whisper,
            config,
            vocab,
            suppress,
            device,
        })
    }

    fn special(&self) -> Result<Special, SpeechError> {
        let no_timestamps = self.vocab.id(m::NO_TIMESTAMPS_TOKEN)?;
        Ok(Special {
            sot: self.vocab.id(m::SOT_TOKEN)?,
            eot: self.vocab.id(m::EOT_TOKEN)?,
            transcribe: self.vocab.id(m::TRANSCRIBE_TOKEN)?,
            translate: self.vocab.id(m::TRANSLATE_TOKEN)?,
            no_timestamps,
            timestamp_begin: no_timestamps + 1,
        })
    }

    /// Recognizes the words in `pcm` (mono, [`SAMPLE_RATE`], at most [`MAX_WINDOW`] long),
    /// giving up after `time_limit` with what was found by then. `language` (e.g. "en") is
    /// taken as given; without it, Whisper guesses it from the window.
    pub fn transcribe(
        &mut self,
        pcm: &[f32],
        language: Option<&str>,
        time_limit: Duration,
    ) -> Result<Transcript, SpeechError> {
        let started = Instant::now();
        let special = self.special()?;
        let length = pcm.len().min(m::N_SAMPLES);
        let window_secs = length as f32 / SAMPLE_RATE as f32;
        let mut samples = pcm[..length].to_vec();
        samples.resize(m::N_SAMPLES, 0.0);
        let mel = audio::pcm_to_mel(&self.config, &samples, &self.filters);
        let bins = self.config.num_mel_bins;
        let mel = Tensor::from_vec(mel.clone(), (1, bins, mel.len() / bins), &self.device)?
            .narrow(2, 0, m::N_FRAMES)?;
        let features = self.whisper.encoder.forward(&mel, true)?;

        // The language: as given, or the likeliest language token after "start of transcript".
        let language = match language.map(|code| self.vocab.id(&format!("<|{code}|>"))) {
            Some(id) => id?,
            None => {
                let logits = self.next_logits(&[special.sot], &features, true)?;
                (special.sot + 1..special.translate)
                    .filter(|&id| self.vocab.language(id).is_some())
                    .max_by(|&a, &b| logits[a as usize].total_cmp(&logits[b as usize]))
                    .ok_or_else(|| SpeechError::Model("no language tokens".into()))?
            }
        };

        let mut tokens = vec![special.sot, language, special.transcribe];
        let prompt = tokens.len();
        // Timestamps past the end of the audio would only describe the padding.
        let last_timestamp = special.timestamp_begin + (window_secs / TIMESTAMP_STEP) as u32;
        let mut looped = false;
        for i in 0..MAX_TOKENS {
            if started.elapsed() > time_limit {
                break;
            }
            let mut logits = self.next_logits(&tokens, &features, i == 0)?;
            apply_timestamp_rules(&mut logits, &tokens[prompt..], &special, last_timestamp);
            let next = argmax(&logits);
            if next == special.eot {
                break;
            }
            tokens.push(next);
            looped = repeating(&tokens[prompt..], &special);
            if looped {
                break;
            }
        }
        let mut segments = self.segments(&tokens[prompt..], &special);
        if looped {
            // The loop is not what was sung.
            segments.truncate(segments.len().saturating_sub(3));
        }
        Ok(Transcript {
            language: self.vocab.language(language).unwrap_or_default().to_owned(),
            segments,
        })
    }

    /// The decoder's scores for the token after `tokens` (suppressed tokens ruled out).
    fn next_logits(
        &mut self,
        tokens: &[u32],
        features: &Tensor,
        first: bool,
    ) -> Result<Vec<f32>, SpeechError> {
        // candle's decoder caches only its view of the audio (`first` renews it), so it
        // gets all tokens every time.
        let input = Tensor::new(tokens, &self.device)?.unsqueeze(0)?;
        let ys = self.whisper.decoder.forward(&input, features, first)?;
        let (_, seq, _) = ys.dims3()?;
        let logits = self
            .whisper
            .decoder
            .final_linear(&ys.i((..1, seq - 1..))?)?
            .i(0)?
            .i(0)?;
        Ok((logits + &self.suppress)?.to_vec1()?)
    }

    /// Splits sampled tokens into segments at their timestamp pairs.
    fn segments(&self, sampled: &[u32], special: &Special) -> Vec<Segment> {
        let time = |id: u32| {
            Duration::from_secs_f32((id - special.timestamp_begin) as f32 * TIMESTAMP_STEP)
        };
        let mut segments = Vec::new();
        let mut start = None;
        let mut text = Vec::new();
        for &id in sampled {
            if id < special.timestamp_begin {
                text.push(id);
                continue;
            }
            match start {
                None => start = Some(time(id)),
                Some(from) => {
                    let words = self.vocab.decode(&text);
                    if !words.trim().is_empty() {
                        segments.push(Segment {
                            start: from,
                            end: time(id),
                            text: words.trim().to_owned(),
                        });
                    }
                    text.clear();
                    start = None;
                }
            }
        }
        // Words left without a closing timestamp were cut off by the limits: dropped.
        segments
    }
}

/// OpenAI's rules for where timestamps may go: they come in pairs around text, never go
/// back, and the first one is near the start. When timestamps are likelier than any text
/// token, one is taken.
fn apply_timestamp_rules(logits: &mut [f32], sampled: &[u32], s: &Special, last: u32) {
    let begin = s.timestamp_begin as usize;
    let is_ts = |id: &u32| *id >= s.timestamp_begin;
    let last_was_ts = sampled.last().is_some_and(is_ts);
    let penultimate_was_ts = sampled.len() < 2 || is_ts(&sampled[sampled.len() - 2]);
    if last_was_ts {
        if penultimate_was_ts {
            logits[begin..].fill(f32::NEG_INFINITY);
        } else {
            logits[..s.eot as usize].fill(f32::NEG_INFINITY);
        }
    }
    if sampled.is_empty() {
        logits[..begin].fill(f32::NEG_INFINITY);
        let max_initial = begin + (MAX_INITIAL_TIMESTAMP / TIMESTAMP_STEP) as usize;
        if let Some(later) = logits.get_mut(max_initial + 1..) {
            later.fill(f32::NEG_INFINITY);
        }
    }
    if let Some(&previous) = sampled.iter().rev().find(|id| is_ts(id)) {
        // A closing timestamp may repeat the opening one's time; later ones must move on.
        let from = if last_was_ts && !penultimate_was_ts {
            previous
        } else {
            previous + 1
        };
        let end = (from as usize).min(logits.len());
        logits[begin..end].fill(f32::NEG_INFINITY);
    }
    if let Some(after) = logits.get_mut(last as usize + 1..) {
        after.fill(f32::NEG_INFINITY);
    }
    logits[s.no_timestamps as usize] = f32::NEG_INFINITY;
    // Compare the timestamps' total probability with the best text token's.
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if max == f32::NEG_INFINITY {
        return;
    }
    let sum: f32 = logits.iter().map(|&l| (l - max).exp()).sum();
    let log_prob = |l: f32| l - max - sum.ln();
    let timestamps: f32 = logits[begin..].iter().map(|&l| (l - max).exp()).sum();
    let timestamp_log_prob = (timestamps / sum).ln();
    let best_text = logits[..begin]
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    if timestamp_log_prob > log_prob(best_text) {
        logits[..begin].fill(f32::NEG_INFINITY);
    }
}

fn argmax(logits: &[f32]) -> u32 {
    logits
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map_or(0, |(i, _)| i as u32)
}

/// Whisper sometimes loops on one phrase over music. True when the last three segments'
/// words are the same: decoding stops there.
fn repeating(sampled: &[u32], s: &Special) -> bool {
    if sampled.last().is_none_or(|&id| id < s.timestamp_begin) {
        return false;
    }
    let texts: Vec<&[u32]> = sampled
        .split(|&id| id >= s.timestamp_begin)
        .filter(|t| !t.is_empty())
        .collect();
    texts.len() >= 3 && {
        let n = texts.len();
        texts[n - 1] == texts[n - 2] && texts[n - 2] == texts[n - 3]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn special() -> Special {
        Special {
            sot: 10,
            eot: 9,
            transcribe: 11,
            translate: 12,
            no_timestamps: 13,
            timestamp_begin: 14,
        }
    }

    #[test]
    fn timestamps_open_and_close_text_and_never_go_back() {
        let s = special();
        // Text tokens far likelier than timestamps, so no timestamp is forced.
        let rules = |sampled: &[u32]| {
            let mut logits: Vec<f32> = (0..30).map(|i| if i < 14 { 5.0 } else { 0.0 }).collect();
            apply_timestamp_rules(&mut logits, sampled, &s, 25);
            (0..30)
                .filter(|&i| logits[i as usize] > f32::NEG_INFINITY)
                .collect::<Vec<u32>>()
        };
        // First a timestamp, within the first second (here all of 14..=25 fit), even though
        // text is likelier.
        assert_eq!(rules(&[]), (14..=25).collect::<Vec<_>>());
        // After an opening timestamp: text (or the end), no second timestamp.
        assert_eq!(rules(&[16]), (0..13).collect::<Vec<_>>());
        // After text: text, the end, or a closing timestamp later than the opening one.
        let after_text = rules(&[16, 1]);
        assert!(after_text.contains(&1) && after_text.contains(&9) && after_text.contains(&17));
        assert!(!after_text.contains(&16));
        // After a closing timestamp: the end or a new opening one, which may share its time.
        assert_eq!(
            rules(&[16, 1, 18]),
            [9, 10, 11, 12]
                .into_iter()
                .chain(18..=25)
                .collect::<Vec<_>>()
        );
        // Timestamps together likelier than the best text token: one is taken.
        let mut logits: Vec<f32> = (0..30).map(|i| if i < 14 { 0.0 } else { 1.0 }).collect();
        apply_timestamp_rules(&mut logits, &[16, 1], &s, 25);
        assert!(logits[..14].iter().all(|&l| l == f32::NEG_INFINITY));
    }

    #[test]
    fn three_identical_segments_in_a_row_stop_decoding() {
        let s = special();
        assert!(!repeating(&[14, 1, 2, 15, 15, 1, 2, 16], &s));
        assert!(repeating(&[14, 1, 2, 15, 15, 1, 2, 16, 16, 1, 2, 17], &s));
        assert!(!repeating(&[14, 1, 2, 15, 15, 1, 2, 16, 16, 1, 3, 17], &s));
    }
}
