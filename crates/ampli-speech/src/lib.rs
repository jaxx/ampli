//! Recognizes sung words with OpenAI's Whisper (MIT), run on the CPU through candle. ampli
//! uses it to line up radio lyrics with the singing: the words and when they were sung
//! within a short window of audio are all it needs.
//!
//! The model is not bundled: [`MODEL_FILES`] lists what to download into a folder, which
//! [`Model::load`] then reads.

mod mel;
mod net;
mod tokens;

use std::fmt;
use std::path::Path;
use std::time::{Duration, Instant};

use candle_core::{Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as m, Config, audio};

use net::{Decoder, Encoder, State};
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
    encoder: Encoder,
    decoder: Decoder,
    config: Config,
    vocab: Vocab,
    /// Turns prompt text into tokens.
    tokenizer: tokenizers::Tokenizer,
    filters: Vec<f32>,
    /// Added to the logits: rules out tokens Whisper should never produce here.
    suppress: Vec<f32>,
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
/// The most prompt tokens used (OpenAI's limit: a little under half the text context).
pub const MAX_PROMPT_TOKENS: usize = 223;

impl Model {
    /// Reads the model from a folder holding the [`MODEL_FILES`].
    pub fn load(dir: &Path) -> Result<Model, SpeechError> {
        let read = |name: &str| {
            std::fs::read(dir.join(name))
                .map_err(|e| SpeechError::Model(format!("cannot read {name}: {e}")))
        };
        let config: Config = serde_json::from_slice(&read("config.json")?)
            .map_err(|e| SpeechError::Model(format!("config.json: {e}")))?;
        let tokenizer_json = read("tokenizer.json")?;
        let vocab = Vocab::parse(&tokenizer_json)?;
        let tokenizer = tokenizers::Tokenizer::from_bytes(&tokenizer_json)
            .map_err(|e| SpeechError::Model(format!("tokenizer.json: {e}")))?;
        let device = Device::Cpu;
        let weights = dir.join("model.safetensors");
        // SAFETY: the file is mapped only while the weights are copied out of it below; it is
        // ampli's own download in its config folder, not something changed meanwhile.
        #[allow(unsafe_code)]
        let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[weights], m::DTYPE, &device) }
            .map_err(|e| SpeechError::Model(format!("model.safetensors: {e}")))?;
        let weights_error =
            |e: candle_core::Error| SpeechError::Model(format!("model.safetensors: {e}"));
        let encoder = Encoder::load(vb.pp("model.encoder"), &config).map_err(weights_error)?;
        let decoder = Decoder::load(vb.pp("model.decoder"), &config).map_err(weights_error)?;
        let mut suppress = vec![0f32; config.vocab_size];
        for &id in &config.suppress_tokens {
            if let Some(s) = suppress.get_mut(id as usize) {
                *s = f32::NEG_INFINITY;
            }
        }
        if let Some(s) = suppress.get_mut(vocab.id(m::NO_TIMESTAMPS_TOKEN)? as usize) {
            *s = f32::NEG_INFINITY;
        }
        Ok(Model {
            filters: mel::filters(config.num_mel_bins),
            encoder,
            decoder,
            config,
            vocab,
            tokenizer,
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

    /// Encodes `pcm` (mono, [`SAMPLE_RATE`], at most [`MAX_WINDOW`] long) once, for any number
    /// of passes over it.
    pub fn encode(&self, pcm: &[f32]) -> Result<Audio, SpeechError> {
        let length = pcm.len().min(m::N_SAMPLES);
        let mut samples = pcm[..length].to_vec();
        samples.resize(m::N_SAMPLES, 0.0);
        let mel = audio::pcm_to_mel(&self.config, &samples, &self.filters);
        let bins = self.config.num_mel_bins;
        let frames = mel.len() / bins;
        let mel =
            Tensor::from_vec(mel, (1, bins, frames), &self.device)?.narrow(2, 0, m::N_FRAMES)?;
        let features = self.encoder.forward(&mel)?;
        Ok(Audio {
            state: self.decoder.start(&features)?,
            secs: length as f32 / SAMPLE_RATE as f32,
        })
    }

    /// Feeds `tokens` to the decoder and gives its scores for the token after them
    /// (suppressed tokens ruled out).
    fn feed(&self, state: &mut State, tokens: &[u32]) -> Result<Vec<f32>, SpeechError> {
        Ok(self.feed_rows(state, tokens, 1)?.pop().unwrap_or_default())
    }

    /// Like [`Model::feed`], with the scores after each of the last `rows` tokens.
    fn feed_rows(
        &self,
        state: &mut State,
        tokens: &[u32],
        rows: usize,
    ) -> Result<Vec<Vec<f32>>, SpeechError> {
        let mut rows = self
            .decoder
            .forward(state, tokens, rows)?
            .to_vec2::<f32>()?;
        for row in &mut rows {
            for (l, s) in row.iter_mut().zip(&self.suppress) {
                *l += s;
            }
        }
        Ok(rows)
    }

    /// The language token for `language`, or else the likeliest one given `logits` (the
    /// decoder's scores right after `<|startoftranscript|>`).
    fn language_token(&self, logits: &[f32], language: Option<&str>) -> Result<u32, SpeechError> {
        if let Some(code) = language {
            return self.vocab.id(&format!("<|{code}|>"));
        }
        let special = self.special()?;
        (special.sot + 1..special.translate)
            .filter(|&id| self.vocab.language(id).is_some())
            .max_by(|&a, &b| logits[a as usize].total_cmp(&logits[b as usize]))
            .ok_or_else(|| SpeechError::Model("no language tokens".into()))
    }

    /// Recognizes the words in the audio, giving up after `time_limit` with what was found by
    /// then. `language` (e.g. "en") is taken as given; without it, Whisper guesses it from the
    /// window (and the prompt). `prompt` is text that came before (Whisper's "previous
    /// text"), such as the song's lyrics: it steers the recognition towards those words, but
    /// Whisper then often leaves out the timestamps (see [`Model::align`]). Only the
    /// prompt's last [`MAX_PROMPT_TOKENS`] tokens are used.
    pub fn transcribe(
        &self,
        audio: &Audio,
        language: Option<&str>,
        prompt: Option<&str>,
        time_limit: Duration,
    ) -> Result<Transcript, SpeechError> {
        let started = Instant::now();
        let special = self.special()?;
        let mut state = audio.state.clone();
        let mut prefix = match prompt {
            Some(text) => self.prompt_tokens(text)?,
            None => Vec::new(),
        };
        prefix.push(special.sot);
        let logits = self.feed(&mut state, &prefix)?;
        let language = self.language_token(&logits, language)?;
        let mut logits = self.feed(&mut state, &[language, special.transcribe])?;
        let mut sampled = Vec::new();
        let last_timestamp = special.last_timestamp(audio);
        let mut looped = false;
        let mut finished = false;
        while sampled.len() < MAX_TOKENS {
            if started.elapsed() > time_limit || state.len() >= self.config.max_target_positions {
                break;
            }
            apply_timestamp_rules(&mut logits, &sampled, &special, last_timestamp);
            let next = argmax(&logits);
            if next == special.eot {
                finished = true;
                break;
            }
            sampled.push(next);
            looped = repeating(&sampled, &special);
            if looped {
                break;
            }
            // A phrase repeated within the text: keep it once, and stop.
            if let Some(cut) = looping_tail(&sampled) {
                sampled.truncate(cut);
                finished = true;
                break;
            }
            logits = self.feed(&mut state, &[next])?;
        }
        let mut segments = self.segments(&sampled, &special);
        if looped {
            // The loop is not what was sung.
            segments.truncate(segments.len().saturating_sub(3));
        } else if finished {
            // Text Whisper ended without a closing timestamp runs to the end of the window.
            if let Some(open) = self.unclosed(&sampled, &special) {
                segments.push(Segment {
                    end: Duration::from_secs_f32(audio.secs),
                    ..open
                });
            }
        }
        Ok(Transcript {
            language: self.vocab.language(language).unwrap_or_default().to_owned(),
            segments,
        })
    }

    /// Finds when each of `lines` (heard in this order) starts and ends in the audio, letting
    /// Whisper choose only the timestamps around them. Each line's `score` is the mean log
    /// probability of its words given the audio: low for words that weren't sung. Lines that
    /// don't fit before the end of the window, or past `time_limit`, are left out.
    pub fn align(
        &self,
        audio: &Audio,
        language: Option<&str>,
        lines: &[&str],
        time_limit: Duration,
    ) -> Result<Vec<Aligned>, SpeechError> {
        let started = Instant::now();
        let special = self.special()?;
        let mut state = audio.state.clone();
        let logits = self.feed(&mut state, &[special.sot])?;
        let language = self.language_token(&logits, language)?;
        let mut logits = self.feed(&mut state, &[language, special.transcribe])?;
        let last = special.last_timestamp(audio);
        let mut earliest = special.timestamp_begin;
        let mut aligned = Vec::new();
        for line in lines {
            let mut ids: Vec<u32> = self
                .tokenizer
                .encode(format!(" {}", line.trim()), false)
                .map_err(|e| SpeechError::Run(format!("align: {e}")))?
                .get_ids()
                .iter()
                .copied()
                .filter(|&id| id < special.eot)
                .collect();
            if ids.is_empty() {
                continue;
            }
            if started.elapsed() > time_limit
                || earliest >= last
                || state.len() + ids.len() + 2 >= self.config.max_target_positions
            {
                break;
            }
            let start = best_in(&logits, earliest, last);
            // The words are known: one step scores them all, and its last row gives the
            // closing timestamp.
            let count = ids.len();
            ids.insert(0, start);
            let rows = self.feed_rows(&mut state, &ids, count + 1)?;
            let sum: f32 = ids[1..]
                .iter()
                .zip(&rows)
                .map(|(&id, l)| log_prob(l, id))
                .sum();
            let end = best_in(&rows[count], (start + 1).min(last), last);
            logits = self.feed(&mut state, &[end])?;
            earliest = end;
            let time = |id: u32| {
                Duration::from_secs_f32((id - special.timestamp_begin) as f32 * TIMESTAMP_STEP)
            };
            aligned.push(Aligned {
                start: time(start),
                end: time(end),
                text: line.trim().to_owned(),
                score: sum / count as f32,
            });
        }
        Ok(aligned)
    }

    /// `<|startofprev|>` and the last [`MAX_PROMPT_TOKENS`] tokens of `text`.
    fn prompt_tokens(&self, text: &str) -> Result<Vec<u32>, SpeechError> {
        let encoding = self
            .tokenizer
            .encode(format!(" {}", text.trim()), false)
            .map_err(|e| SpeechError::Run(format!("prompt: {e}")))?;
        let ids = encoding.get_ids();
        let mut tokens = vec![self.vocab.id("<|startofprev|>")?];
        tokens.extend_from_slice(&ids[ids.len().saturating_sub(MAX_PROMPT_TOKENS)..]);
        Ok(tokens)
    }

    /// How many tokens `text` takes as a prompt (for choosing what fits).
    pub fn prompt_len(&self, text: &str) -> usize {
        self.tokenizer
            .encode(format!(" {}", text.trim()), false)
            .map_or(0, |e| e.get_ids().len())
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
        segments
    }

    /// The text after the last opening timestamp, when no closing one followed (its `end` is
    /// left at the start).
    fn unclosed(&self, sampled: &[u32], special: &Special) -> Option<Segment> {
        let timestamps: Vec<usize> = sampled
            .iter()
            .enumerate()
            .filter(|&(_, &id)| id >= special.timestamp_begin)
            .map(|(i, _)| i)
            .collect();
        // An odd count: the last one opened a segment that never closed.
        let &open = timestamps.last().filter(|_| timestamps.len() % 2 == 1)?;
        let words = self.vocab.decode(&sampled[open + 1..]);
        let start = Duration::from_secs_f32(
            (sampled[open] - special.timestamp_begin) as f32 * TIMESTAMP_STEP,
        );
        (!words.trim().is_empty()).then(|| Segment {
            start,
            end: start,
            text: words.trim().to_owned(),
        })
    }
}

/// A window of audio as Whisper sees it, ready for the decoder.
pub struct Audio {
    state: State,
    /// How long the audio is (the rest of the 30 s is silence).
    secs: f32,
}

impl fmt::Debug for Audio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Audio")
            .field("secs", &self.secs)
            .finish_non_exhaustive()
    }
}

/// A line placed in the audio by [`Model::align`].
#[derive(Debug, Clone, PartialEq)]
pub struct Aligned {
    pub start: Duration,
    pub end: Duration,
    pub text: String,
    /// Mean log probability of the line's words given the audio (0 is certain).
    pub score: f32,
}

impl Special {
    /// The timestamp at the end of the audio: later ones would only describe the padding.
    fn last_timestamp(&self, audio: &Audio) -> u32 {
        self.timestamp_begin + (audio.secs / TIMESTAMP_STEP) as u32
    }
}

/// The likeliest token among `from..=to` (timestamps).
fn best_in(logits: &[f32], from: u32, to: u32) -> u32 {
    let to = to.min(logits.len() as u32 - 1);
    (from..=to)
        .max_by(|&a, &b| logits[a as usize].total_cmp(&logits[b as usize]))
        .unwrap_or(from)
}

/// `id`'s log probability under `logits`.
fn log_prob(logits: &[f32], id: u32) -> f32 {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = logits.iter().map(|&l| (l - max).exp()).sum();
    logits[id as usize] - max - sum.ln()
}

/// Where to cut sampled tokens that end in the same run of 1 to 12 tokens three times over
/// (keeping the first), if they do.
fn looping_tail(sampled: &[u32]) -> Option<usize> {
    let n = sampled.len();
    (1..=12).find_map(|p| {
        let tail = |k: usize| &sampled[n - k * p..n - (k - 1) * p];
        (n >= 3 * p && tail(1) == tail(2) && tail(2) == tail(3)).then(|| n - 2 * p)
    })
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
    fn a_phrase_repeated_three_times_within_text_is_kept_once() {
        assert_eq!(looping_tail(&[1, 2, 3]), None);
        // "a b" three times after "x": cut after the first "a b".
        assert_eq!(looping_tail(&[9, 1, 2, 1, 2, 1, 2]), Some(3));
        assert_eq!(looping_tail(&[5, 5, 5]), Some(1));
        assert_eq!(looping_tail(&[1, 2, 1, 2, 3]), None);
    }

    #[test]
    fn log_probabilities_and_ranges() {
        let logits = [0.0f32, 1.0, f32::NEG_INFINITY, 2.0];
        let total: f32 = (0..4).map(|i| log_prob(&logits, i).exp()).sum();
        assert!((total - 1.0).abs() < 1e-5);
        assert_eq!(best_in(&logits, 0, 2), 1);
        assert_eq!(best_in(&logits, 1, 9), 3);
    }

    #[test]
    fn three_identical_segments_in_a_row_stop_decoding() {
        let s = special();
        assert!(!repeating(&[14, 1, 2, 15, 15, 1, 2, 16], &s));
        assert!(repeating(&[14, 1, 2, 15, 15, 1, 2, 16, 16, 1, 2, 17], &s));
        assert!(!repeating(&[14, 1, 2, 15, 15, 1, 2, 16, 16, 1, 3, 17], &s));
    }
}

/// Checks the cached decoder against candle's own Whisper, which decodes from scratch every
/// step. Run by hand: `AMPLI_SPEECH_MODEL=<model folder> cargo test --release -p ampli-speech
/// matches_candle -- --ignored`.
#[cfg(test)]
mod parity {
    use super::*;
    use candle_core::IndexOp;
    use candle_transformers::models::whisper::model::Whisper;

    #[test]
    #[ignore = "needs the speech model"]
    fn matches_candle() {
        let dir = std::path::PathBuf::from(std::env::var("AMPLI_SPEECH_MODEL").unwrap());
        let model = Model::load(&dir).unwrap();
        // SAFETY: as in `Model::load`.
        #[allow(unsafe_code)]
        let vb = unsafe {
            VarBuilder::from_mmaped_safetensors(
                &[dir.join("model.safetensors")],
                m::DTYPE,
                &model.device,
            )
        }
        .unwrap();
        let mut whisper = Whisper::load(&vb, model.config.clone()).unwrap();
        // A tone with a little noise, so the encoder has something to see.
        let pcm: Vec<f32> = (0..SAMPLE_RATE as usize * 5)
            .map(|i| (i as f32 * 0.07).sin() * 0.3 + ((i * 7919) % 101) as f32 / 1000.0)
            .collect();
        let mut samples = pcm.clone();
        samples.resize(m::N_SAMPLES, 0.0);
        let mel = audio::pcm_to_mel(&model.config, &samples, &model.filters);
        let bins = model.config.num_mel_bins;
        let mel = Tensor::from_vec(mel.clone(), (1, bins, mel.len() / bins), &model.device)
            .unwrap()
            .narrow(2, 0, m::N_FRAMES)
            .unwrap();
        let theirs = whisper.encoder.forward(&mel, true).unwrap();
        let ours = model.encoder.forward(&mel).unwrap();
        let diff = |a: &Tensor, b: &Tensor| -> f32 {
            (a - b)
                .unwrap()
                .abs()
                .unwrap()
                .max_all()
                .unwrap()
                .to_scalar()
                .unwrap()
        };
        assert!(
            diff(&theirs, &ours) < 1e-3,
            "encoder {}",
            diff(&theirs, &ours)
        );
        let s = model.special().unwrap();
        let tokens = [
            s.sot,
            model.vocab.id("<|et|>").unwrap(),
            s.transcribe,
            2000,
            3000,
            4000,
        ];
        let mut state = model.decoder.start(&ours).unwrap();
        let mut fed = 0;
        for chunk in [3, 1, 2] {
            let rows = model
                .decoder
                .forward(&mut state, &tokens[fed..fed + chunk], chunk)
                .unwrap();
            fed += chunk;
            let input = Tensor::new(&tokens[..fed], &model.device)
                .unwrap()
                .unsqueeze(0)
                .unwrap();
            let ys = whisper.decoder.forward(&input, &theirs, fed == 3).unwrap();
            let expected = whisper
                .decoder
                .final_linear(&ys.i((..1, fed - chunk..)).unwrap())
                .unwrap()
                .i(0)
                .unwrap();
            assert!(
                diff(&expected, &rows) < 1e-2,
                "decoder {}",
                diff(&expected, &rows)
            );
        }
    }
}
