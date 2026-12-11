//! Song lyrics: the LRC format (lines with `[mm:ss.xx]` times) and plain text.

use std::time::Duration;

/// One line of lyrics. `time` is when it is sung; `None` for unsynced lyrics.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LyricLine {
    pub time: Option<Duration>,
    pub text: String,
}

/// Lyrics of one song: synced (every line has a time, in order) or plain text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
}

impl Lyrics {
    /// Reads LRC text, or plain text if it has no line times.
    ///
    /// LRC lines may carry several times (`[00:12.00][01:30.00]chorus`); `[offset:+250]`
    /// (milliseconds, positive shows the lyrics earlier) is applied, other `[tag:value]`
    /// lines (artist, title, ...) are dropped, and word times (`<00:12.50>`) are removed.
    pub fn parse(text: &str) -> Lyrics {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut offset_ms: i64 = 0;
        let mut timed = Vec::new();
        for line in text.lines() {
            let (times, rest) = leading_times(line);
            if times.is_empty() {
                if let Some(value) = tag_value(line.trim(), "offset") {
                    offset_ms = value.trim().parse().unwrap_or(0);
                }
                continue;
            }
            let text = strip_word_times(rest).trim().to_owned();
            for ms in times {
                timed.push((ms, text.clone()));
            }
        }
        if timed.is_empty() {
            return Lyrics::plain(text);
        }
        // Stable: lines with the same time keep their order.
        timed.sort_by_key(|&(ms, _)| ms);
        let lines = timed
            .into_iter()
            .map(|(ms, text)| LyricLine {
                time: Some(Duration::from_millis((ms - offset_ms).max(0) as u64)),
                text,
            })
            .collect();
        Lyrics { lines }
    }

    /// Plain text, one line per line; blank lines at the ends are dropped and runs of blank
    /// lines kept to one.
    pub fn plain(text: &str) -> Lyrics {
        let mut lines: Vec<LyricLine> = Vec::new();
        for line in text.lines() {
            let line = line.trim_end();
            let blank = line.trim().is_empty();
            if blank && lines.last().is_none_or(|l| l.text.is_empty()) {
                continue;
            }
            lines.push(LyricLine {
                time: None,
                text: if blank { String::new() } else { line.into() },
            });
        }
        while lines.last().is_some_and(|l| l.text.is_empty()) {
            lines.pop();
        }
        Lyrics { lines }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.text.trim().is_empty())
    }

    /// Whether the lines have times.
    pub fn synced(&self) -> bool {
        self.lines.first().is_some_and(|l| l.time.is_some())
    }

    /// The line being sung at `position`: the last one that has started.
    pub fn line_at(&self, position: Duration) -> Option<usize> {
        if !self.synced() {
            return None;
        }
        let started = self
            .lines
            .partition_point(|l| l.time.is_some_and(|t| t <= position));
        started.checked_sub(1)
    }

    /// The same lyrics without times (e.g. for a stream, where the song's start is unknown).
    pub fn unsynced(&self) -> Lyrics {
        let text: Vec<&str> = self.lines.iter().map(|l| l.text.as_str()).collect();
        // Synced lyrics mark pauses with empty lines; they read fine as stanza breaks.
        Lyrics::plain(&text.join("\n"))
    }

    /// LRC text for these lyrics (plain lines without times).
    pub fn to_lrc(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            if let Some(t) = line.time {
                let cs = t.as_millis() / 10;
                out.push_str(&format!(
                    "[{:02}:{:02}.{:02}]",
                    cs / 6000,
                    cs / 100 % 60,
                    cs % 100
                ));
            }
            out.push_str(&line.text);
            out.push('\n');
        }
        out
    }
}

/// The `[mm:ss.xx]` times at the start of a line (in milliseconds) and the rest of it.
fn leading_times(line: &str) -> (Vec<i64>, &str) {
    let mut rest = line.trim_start();
    let mut times = Vec::new();
    while let Some(inner) = rest.strip_prefix('[') {
        let Some(end) = inner.find(']') else {
            break;
        };
        let Some(ms) = parse_time(&inner[..end]) else {
            break;
        };
        times.push(ms);
        rest = &inner[end + 1..];
    }
    (times, rest)
}

/// `mm:ss`, `mm:ss.x`, `mm:ss.xx`, `mm:ss.xxx` or `mm:ss:xx`, in milliseconds.
fn parse_time(s: &str) -> Option<i64> {
    let (min, rest) = s.trim().split_once(':')?;
    let (sec, frac) = match rest.split_once(['.', ':']) {
        Some((sec, frac)) => (sec, frac),
        None => (rest, ""),
    };
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    if !digits(min) || !digits(sec) || !(frac.is_empty() || digits(frac)) || frac.len() > 3 {
        return None;
    }
    let min: i64 = min.parse().ok()?;
    let sec: i64 = sec.parse().ok()?;
    let frac_ms = match frac.len() {
        0 => 0,
        1 => frac.parse::<i64>().ok()? * 100,
        2 => frac.parse::<i64>().ok()? * 10,
        _ => frac.parse::<i64>().ok()?,
    };
    Some(min * 60_000 + sec * 1000 + frac_ms)
}

/// The value of an `[name:value]` line.
fn tag_value<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let (key, value) = inner.split_once(':')?;
    key.trim().eq_ignore_ascii_case(name).then_some(value)
}

/// Removes enhanced-LRC word times like `<00:12.50>`.
fn strip_word_times(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        match after.find('>') {
            Some(end) if parse_time(&after[..end]).is_some() => {
                out.push_str(&rest[..start]);
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[..=start]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    // Word times leave double spaces behind.
    out.split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Option<Duration> {
        Some(Duration::from_millis(n))
    }

    #[test]
    fn lrc_lines_times_and_tags() {
        let lyrics = Lyrics::parse(
            "\u{feff}[ar:Someone]\n[ti:A Song]\n[00:12.00]First line\n\
             [00:15.5]Second\n[01:02.345][00:20.00]Chorus\n[00:25:50]\n\nnot timed\n",
        );
        let lines: Vec<_> = lyrics
            .lines
            .iter()
            .map(|l| (l.time, l.text.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (ms(12_000), "First line"),
                (ms(15_500), "Second"),
                (ms(20_000), "Chorus"),
                (ms(25_500), ""),
                (ms(62_345), "Chorus"),
            ]
        );
        assert!(lyrics.synced());
        assert!(!lyrics.is_empty());
    }

    #[test]
    fn offset_and_word_times() {
        let lyrics =
            Lyrics::parse("[offset:+500]\n[00:01.00]<00:01.00>Hello <00:01.40>world\n[00:00.20]x");
        assert_eq!(lyrics.lines[0].time, ms(0), "clamped at zero");
        assert_eq!(lyrics.lines[1].time, ms(500));
        assert_eq!(lyrics.lines[1].text, "Hello world");
        let later = Lyrics::parse("[offset:-250]\n[00:01.00]x");
        assert_eq!(later.lines[0].time, ms(1250));
    }

    #[test]
    fn plain_text_is_unsynced() {
        let lyrics = Lyrics::parse("\n\nVerse one\n[not a time] still text\n\n\n\nVerse two  \n\n");
        let texts: Vec<_> = lyrics.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(
            texts,
            ["Verse one", "[not a time] still text", "", "Verse two"]
        );
        assert!(!lyrics.synced());
        assert_eq!(lyrics.line_at(Duration::from_secs(5)), None);
        assert!(Lyrics::parse(" \n\n").is_empty());
    }

    #[test]
    fn current_line() {
        let lyrics = Lyrics::parse("[00:10.00]a\n[00:20.00]b\n[00:30.00]c");
        let at = |s| lyrics.line_at(Duration::from_secs(s));
        assert_eq!(at(5), None);
        assert_eq!(at(10), Some(0));
        assert_eq!(at(29), Some(1));
        assert_eq!(at(300), Some(2));
    }

    #[test]
    fn unsynced_copy_and_lrc_round_trip() {
        let lyrics = Lyrics::parse("[00:01.00]a\n[00:02.00]\n[00:03.00]\n[00:04.50]b");
        let plain: Vec<_> = lyrics
            .unsynced()
            .lines
            .into_iter()
            .map(|l| l.text)
            .collect();
        assert_eq!(plain, ["a", "", "b"]);
        assert_eq!(Lyrics::parse(&lyrics.to_lrc()), lyrics);
        assert_eq!(
            lyrics.to_lrc(),
            "[00:01.00]a\n[00:02.00]\n[00:03.00]\n[00:04.50]b\n"
        );
    }
}
