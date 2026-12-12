//! Lining up synced lyrics with words heard in the audio, to find where a song started (for a
//! radio song whose start is unknown or announced inexactly).
//!
//! Each heard phrase that reads like a lyric line says "the song started this long before
//! the phrase". Lines repeat (choruses), so a phrase may say several things; a start that
//! several *different* lines agree on, within [`AGREE_MS`], is the answer.

use crate::Lyrics;

/// Estimates closer than this agree. Whisper's segment starts are off by up to half a second
/// or so, and LRC times by a little more.
pub const AGREE_MS: i64 = 1500;
/// How alike a heard phrase and a lyric line must read (0 to 1) to count as the same.
const MIN_SIMILARITY: f64 = 0.65;
/// Phrases shorter than this (letters and digits) say too little ("oh yeah").
const MIN_CHARS: usize = 10;

/// A phrase heard in the stream, and where in the stream it started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub at_ms: i64,
    pub text: String,
}

/// Where the song started, as far as the heard phrases tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SongStart {
    /// Stream position of the song's start, in milliseconds (negative: before tuning in).
    pub start_ms: i64,
    /// Heard in more than one listening window: checked, not a one-off.
    pub confirmed: bool,
}

/// One reading of a heard phrase: as lyric line `line`, putting the song's start at `start_ms`.
#[derive(Debug, Clone, Copy)]
struct Estimate {
    start_ms: i64,
    /// Which heard phrase, and in which window.
    phrase: usize,
    window: usize,
    /// The line's text, by its first occurrence (identical lines count as one).
    text: usize,
}

/// Collects heard phrases for one song and decides where it started.
#[derive(Debug, Clone)]
pub struct LyricsAligner {
    /// Normalized line texts with their times, in milliseconds.
    lines: Vec<(String, i64)>,
    /// Starts allowed, when known roughly (e.g. from the station's announcement).
    range: Option<(i64, i64)>,
    estimates: Vec<Estimate>,
    phrases: usize,
    windows: usize,
}

impl LyricsAligner {
    /// For synced `lyrics`; `around`, when given, limits the answer to starts within
    /// `slack_ms` of it.
    pub fn new(lyrics: &Lyrics, around: Option<i64>, slack_ms: i64) -> Self {
        let lines = lyrics
            .lines
            .iter()
            .filter_map(|l| Some((normalize(&l.text), l.time?.as_millis() as i64)))
            .filter(|(text, _)| !text.is_empty())
            .collect();
        LyricsAligner {
            lines,
            range: around.map(|a| (a - slack_ms, a + slack_ms)),
            estimates: Vec::new(),
            phrases: 0,
            windows: 0,
        }
    }

    /// Adds what one listening window heard; returns how many phrases read like lyric lines.
    pub fn add_window(&mut self, heard: &[Heard]) -> usize {
        let window = self.windows;
        self.windows += 1;
        let mut matched = 0;
        for phrase in heard {
            let text = normalize(&phrase.text);
            if text.chars().filter(|c| *c != ' ').count() < MIN_CHARS {
                continue;
            }
            let id = self.phrases;
            self.phrases += 1;
            // The phrase may be one line, or run on into the next one.
            let mut readings: Vec<(f64, usize)> = Vec::new();
            for i in 0..self.lines.len() {
                let mut best = similarity(&text, &self.lines[i].0);
                if let Some((next, _)) = self.lines.get(i + 1) {
                    let joined = format!("{} {next}", self.lines[i].0);
                    best = best.max(similarity(&text, &joined));
                }
                readings.push((best, i));
            }
            let top = readings.iter().map(|r| r.0).fold(0.0, f64::max);
            if top < MIN_SIMILARITY {
                continue;
            }
            matched += 1;
            // Every line that reads as well as the best one (a repeated chorus line) is a
            // possible reading.
            for &(score, i) in &readings {
                if score >= top - 0.05 {
                    let start_ms = phrase.at_ms - self.lines[i].1;
                    if self
                        .range
                        .is_some_and(|(lo, hi)| start_ms < lo || start_ms > hi)
                    {
                        continue;
                    }
                    let text = self
                        .lines
                        .iter()
                        .position(|(t, _)| *t == self.lines[i].0)
                        .unwrap_or(i);
                    self.estimates.push(Estimate {
                        start_ms,
                        phrase: id,
                        window,
                        text,
                    });
                }
            }
        }
        matched
    }

    /// The song's start, once at least two different lines agree on it and no other start
    /// has as much support.
    pub fn start(&self) -> Option<SongStart> {
        // Every estimate is tried as the center of a group of agreeing ones.
        let groups: Vec<Support> = self
            .estimates
            .iter()
            .map(|e| self.support(e.start_ms))
            .collect();
        let best = groups
            .iter()
            .max_by_key(|s| (s.phrases, s.texts, std::cmp::Reverse(s.spread)))?;
        // A rival: a different start (no shared ground) with as many phrases.
        let rivalled = groups
            .iter()
            .any(|s| (s.mean - best.mean).abs() > 2 * AGREE_MS && s.phrases >= best.phrases);
        (best.texts >= 2 && !rivalled).then_some(SongStart {
            start_ms: best.mean,
            confirmed: best.windows >= 2,
        })
    }

    /// The phrases putting the start within [`AGREE_MS`] of `center` (each by its reading
    /// nearest to it): how many, of how many different lines and windows, and their mean.
    fn support(&self, center: i64) -> Support {
        let mut nearest: Vec<&Estimate> = Vec::new();
        for e in &self.estimates {
            let off = (e.start_ms - center).abs();
            if off > AGREE_MS {
                continue;
            }
            match nearest.iter_mut().find(|n| n.phrase == e.phrase) {
                Some(n) if (n.start_ms - center).abs() > off => *n = e,
                Some(_) => {}
                None => nearest.push(e),
            }
        }
        let count = |key: fn(&Estimate) -> usize| {
            let mut seen: Vec<usize> = nearest.iter().map(|e| key(e)).collect();
            seen.sort_unstable();
            seen.dedup();
            seen.len()
        };
        let starts = nearest.iter().map(|e| e.start_ms);
        Support {
            phrases: nearest.len(),
            texts: count(|e| e.text),
            windows: count(|e| e.window),
            mean: starts.clone().sum::<i64>() / nearest.len().max(1) as i64,
            spread: starts.clone().max().unwrap_or(0) - starts.min().unwrap_or(0),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Support {
    phrases: usize,
    texts: usize,
    windows: usize,
    mean: i64,
    /// Between the earliest and latest estimate: a tighter group is the likelier one.
    spread: i64,
}

/// Lowercase letters and digits, words separated by single spaces; apostrophes vanish
/// ("didn't" reads "didnt").
fn normalize(text: &str) -> String {
    let mut out = String::new();
    for word in text.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’')) {
        let word: String = word
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        if !word.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&word);
        }
    }
    out
}

/// 1 minus the edit distance (in characters) over the longer text's length.
fn similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let longer = a.len().max(b.len());
    if longer == 0 {
        return 0.0;
    }
    // A quick way out: lengths this far apart can't be alike enough.
    if (a.len().min(b.len()) as f64) < longer as f64 * MIN_SIMILARITY - 1.0 {
        return 0.0;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(ca != cb));
            diagonal = above;
        }
    }
    1.0 - row[b.len()] as f64 / longer as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pet Shop Boys, "Always On My Mind", as LRCLIB has it (the start).
    const LRC: &str = "\
[00:33.41] Maybe I didn't treat you quite as good as I should
[00:41.19] Maybe I didn't love you quite as often as I could
[00:48.81] Little things I should have said and done
[00:52.83] I never took the time
[00:56.37] You were always on my mind
[01:00.25] You were always on my mind
[01:04.32] Maybe I didn't hold you
[01:08.12] All those lonely lonely times
[01:11.98] And I guess I never told you
[01:15.69] I'm so happy that you're mine
[01:19.70] If I made you feel second best
[01:23.23] I'm so sorry I was blind
[01:27.26] You were always on my mind
[01:31.06] You were always on my mind
[01:34.49] Tell me, tell me that your sweet love hasn't died
[01:42.02] Give me one more chance to keep you satisfied, satisfied
[01:50.54]
[02:05.88] Little things I should have said and done
[02:09.78] I never took the time
[02:13.26] You were always on my mind
[02:17.23] You were always on my mind
[02:20.43] Tell me, tell me that your sweet love hasn't died";

    fn window(start_s: f64, phrases: &[(f64, &str)]) -> Vec<Heard> {
        phrases
            .iter()
            .map(|&(at, text)| Heard {
                at_ms: ((start_s + at) * 1000.0) as i64,
                text: text.into(),
            })
            .collect()
    }

    #[test]
    fn texts_compare_by_letters_and_digits() {
        assert_eq!(
            normalize("Maybe I didn't  love you,"),
            "maybe i didnt love you"
        );
        assert_eq!(normalize("Mä ei tea — 2 korda!"), "mä ei tea 2 korda");
        assert!(similarity("you are always on my mind", "you were always on my mind") > 0.85);
        assert!(similarity("baby i is in the cage of you", "maybe i didnt hold you") < 0.65);
        assert_eq!(similarity("", ""), 0.0);
    }

    /// What Whisper heard on the radio (2026-12-12), tuned in 41 s into the song.
    #[test]
    fn a_radio_recording_finds_the_start_and_a_second_window_confirms_it() {
        let lyrics = Lyrics::parse(LRC);
        let mut aligner = LyricsAligner::new(&lyrics, None, 0);
        let matched = aligner.add_window(&window(
            0.0,
            &[
                (0.0, "Maybe I don't love you, quite as often as I could."),
                (
                    8.0,
                    "Little things I should have said done, I never too tried.",
                ),
                (15.0, "You are always on my mind."),
            ],
        ));
        assert_eq!(matched, 3);
        let first = aligner.start().expect("two different lines agree");
        assert!((first.start_ms + 41_000).abs() < 800, "{first:?}");
        assert!(!first.confirmed);
        aligner.add_window(&window(
            20.0,
            &[
                (0.0, "You are always on my mind"),
                (4.0, "Baby I is in the cage of you"),
                (7.0, "All the slow memories lies"),
                (11.0, "I guess I never told you"),
                (15.0, "I'm so happy that you're mine"),
                (18.0, "If I may"),
            ],
        ));
        let second = aligner.start().unwrap();
        assert!(second.confirmed);
        assert!((second.start_ms + 41_000).abs() < 800, "{second:?}");
    }

    #[test]
    fn a_repeated_chorus_alone_decides_nothing() {
        let lyrics = Lyrics::parse(LRC);
        let mut aligner = LyricsAligner::new(&lyrics, None, 0);
        // The same line twice: one text, however many times.
        aligner.add_window(&window(
            100.0,
            &[
                (0.0, "You were always on my mind"),
                (4.0, "You were always on my mind"),
            ],
        ));
        assert_eq!(aligner.start(), None);
        // A block sung in both choruses fits two starts equally well.
        aligner.add_window(&window(
            120.0,
            &[
                (0.0, "Little things I should have said and done"),
                (4.0, "I never took the time"),
            ],
        ));
        assert_eq!(aligner.start(), None);
        // A verse line sung only once settles it: the first chorus (start 71.2 s).
        aligner.add_window(&window(
            130.0,
            &[(5.5, "Maybe I didn't hold you all those lonely")],
        ));
        let start = aligner.start().expect("settled");
        assert!((start.start_ms - 71_190).abs() < AGREE_MS, "{start:?}");
    }

    #[test]
    fn an_announced_start_limits_the_answer() {
        let lyrics = Lyrics::parse(LRC);
        // Announced at 70 s into the stream; the second chorus would mean a start at -5.9 s.
        let mut aligner = LyricsAligner::new(&lyrics, Some(70_000), 30_000);
        aligner.add_window(&window(
            120.0,
            &[
                (0.0, "Little things I should have said and done"),
                (4.0, "I never took the time"),
            ],
        ));
        let start = aligner.start().expect("only the first chorus is in range");
        assert!((start.start_ms - 71_190).abs() < AGREE_MS, "{start:?}");
    }

    #[test]
    fn talk_and_short_phrases_are_ignored() {
        let lyrics = Lyrics::parse(LRC);
        let mut aligner = LyricsAligner::new(&lyrics, None, 0);
        let matched = aligner.add_window(&window(
            0.0,
            &[
                (0.0, "Streaming from the 25th of December, only on HBO Max."),
                (5.0, "Oh yeah"),
                (8.0, "(upbeat music)"),
            ],
        ));
        assert_eq!(matched, 0);
        assert!(aligner.estimates.is_empty());
        assert_eq!(aligner.start(), None);
    }
}
