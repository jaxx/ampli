//! Where each podcast episode was left, and which have been heard.
//!
//! Kept in the config folder's `podcast-progress.txt`, one episode per line:
//! `seconds <TAB> played (0 or 1) <TAB> feed <TAB> episode id`. Shared by the session (where
//! an episode starts), the window (what is being heard) and the Podcasts tab (what to show).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ampli_core::{Origin, Track};

use crate::settings::write_atomically;

/// Less than this heard is not worth resuming.
const MIN_RESUME: Duration = Duration::from_secs(15);
/// Within this of the end, an episode counts as heard (the end is often music or credits).
const END_ZONE: Duration = Duration::from_secs(45);
/// How often listening is written to disk.
const SAVE_EVERY: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EpisodeState {
    /// Where to resume; zero for the start.
    pub position: Duration,
    pub played: bool,
}

type Key = (String, String);

struct Inner {
    episodes: HashMap<Key, EpisodeState>,
    /// Changed since the last save.
    dirty: bool,
    saved_at: Instant,
}

#[derive(Clone)]
pub struct Progress {
    inner: Arc<Mutex<Inner>>,
    path: Option<Arc<PathBuf>>,
}

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Progress").finish_non_exhaustive()
    }
}

/// The feed and episode a track is, if it is a podcast episode.
pub fn episode_of(track: &Track) -> Option<(&str, &str)> {
    match &track.origin {
        Some(Origin::Podcast { feed, episode }) => Some((feed, episode)),
        _ => None,
    }
}

impl Progress {
    pub fn load(path: Option<PathBuf>) -> Self {
        let text = path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        let episodes = text
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let seconds: u64 = fields.next()?.parse().ok()?;
                let played = fields.next()? == "1";
                let feed = fields.next()?.to_owned();
                let episode = fields.next()?.to_owned();
                let state = EpisodeState {
                    position: Duration::from_secs(seconds),
                    played,
                };
                Some(((feed, episode), state))
            })
            .collect();
        Progress {
            inner: Arc::new(Mutex::new(Inner {
                episodes,
                dirty: false,
                saved_at: Instant::now(),
            })),
            path: path.map(Arc::new),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn get(&self, feed: &str, episode: &str) -> EpisodeState {
        self.lock()
            .episodes
            .get(&(feed.to_owned(), episode.to_owned()))
            .copied()
            .unwrap_or_default()
    }

    /// Where `track` should start: where it was left, or the start.
    pub fn resume_at(&self, track: &Track) -> Duration {
        episode_of(track).map_or(Duration::ZERO, |(feed, episode)| {
            self.get(feed, episode).position
        })
    }

    /// `track` is being heard at `position`. Call while it plays; the state is written to
    /// disk every few seconds.
    pub fn listened(&self, track: &Track, position: Duration, length: Option<Duration>) {
        let Some((feed, episode)) = episode_of(track) else {
            return;
        };
        let near_end = length.is_some_and(|l| position + END_ZONE >= l && l > END_ZONE);
        let key = (feed.to_owned(), episode.to_owned());
        let mut inner = self.lock();
        let old = inner.episodes.get(&key).copied().unwrap_or_default();
        let new = if near_end {
            EpisodeState {
                position: Duration::ZERO,
                played: true,
            }
        } else if position >= MIN_RESUME {
            // Heard again past its start: no longer done.
            EpisodeState {
                position: Duration::from_secs(position.as_secs()),
                played: false,
            }
        } else {
            old
        };
        if new != old {
            inner.episodes.insert(key, new);
            inner.dirty = true;
        }
        let due = inner.saved_at.elapsed() >= SAVE_EVERY || new.played != old.played;
        drop(inner);
        if due {
            self.save();
        }
    }

    /// The episodes heard to the end: (feed, episode).
    pub fn played(&self) -> Vec<(String, String)> {
        self.lock()
            .episodes
            .iter()
            .filter(|(_, s)| s.played)
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Marks an episode heard (or not): either way it starts from the beginning next time.
    pub fn set_played(&self, feed: &str, episode: &str, played: bool) {
        let state = EpisodeState {
            position: Duration::ZERO,
            played,
        };
        let mut inner = self.lock();
        inner
            .episodes
            .insert((feed.to_owned(), episode.to_owned()), state);
        inner.dirty = true;
        drop(inner);
        self.save();
    }

    /// Writes the state if it changed.
    pub fn save(&self) {
        let mut inner = self.lock();
        inner.saved_at = Instant::now();
        if !inner.dirty {
            return;
        }
        inner.dirty = false;
        let Some(path) = &self.path else {
            return;
        };
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        let mut lines: Vec<String> = inner
            .episodes
            .iter()
            .filter(|(_, s)| s.played || !s.position.is_zero())
            .map(|((feed, episode), s)| {
                format!(
                    "{}\t{}\t{}\t{}",
                    s.position.as_secs(),
                    u8::from(s.played),
                    clean(feed),
                    clean(episode)
                )
            })
            .collect();
        lines.sort();
        let mut text = lines.join("\n");
        text.push('\n');
        if let Err(e) = write_atomically(path, text.as_bytes()) {
            eprintln!("cannot save {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ampli_core::Location;

    fn episode(id: &str) -> Track {
        let mut track = Track::new(Location::Url(format!("https://cdn/{id}.mp3")));
        track.origin = Some(Origin::Podcast {
            feed: "https://feed".into(),
            episode: id.into(),
        });
        track
    }

    #[test]
    fn episodes_resume_and_get_marked_heard() {
        let dir = std::env::temp_dir().join(format!("ampli-progress-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("podcast-progress.txt");
        let _ = std::fs::remove_file(&path);
        let progress = Progress::load(Some(path.clone()));
        let one = episode("one");
        let hour = Some(Duration::from_secs(3600));

        // The first seconds are not worth remembering; later ones are.
        progress.listened(&one, Duration::from_secs(10), hour);
        assert_eq!(progress.resume_at(&one), Duration::ZERO);
        progress.listened(&one, Duration::from_millis(754_600), hour);
        assert_eq!(progress.resume_at(&one), Duration::from_secs(754));
        // Not episodes: nothing.
        let file = Track::new(Location::File("/m/a.mp3".into()));
        progress.listened(&file, Duration::from_secs(100), hour);
        assert_eq!(progress.resume_at(&file), Duration::ZERO);

        // Kept between runs.
        progress.save();
        let again = Progress::load(Some(path.clone()));
        assert_eq!(again.resume_at(&one), Duration::from_secs(754));

        // Near the end it counts as heard, and starts over next time.
        again.listened(&one, Duration::from_secs(3570), hour);
        let state = again.get("https://feed", "one");
        assert!(state.played);
        assert_eq!(state.position, Duration::ZERO);
        assert!(
            Progress::load(Some(path.clone()))
                .get("https://feed", "one")
                .played
        );

        // Heard again past the start: in progress again.
        again.listened(&one, Duration::from_secs(60), hour);
        assert!(!again.get("https://feed", "one").played);

        // By hand.
        again.set_played("https://feed", "two", true);
        assert!(
            Progress::load(Some(path.clone()))
                .get("https://feed", "two")
                .played
        );
        again.set_played("https://feed", "two", false);
        assert_eq!(
            Progress::load(Some(path)).get("https://feed", "two"),
            EpisodeState::default()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
