//! Playlist model: ordered entries, the current entry, shuffle and repeat.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Stable identity of a playlist entry. It survives reordering and removal of other entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryId(u64);

/// Where a track's audio comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Location {
    File(PathBuf),
    Url(String),
}

impl Location {
    /// Interprets a playlist line or command-line argument.
    ///
    /// `scheme://` strings other than `file://` become URLs. Everything else is a path, resolved
    /// against `base_dir` when it is relative.
    pub fn parse(s: &str, base_dir: Option<&Path>) -> Location {
        let s = s.trim();
        if let Some(rest) = s.strip_prefix("file://") {
            return Location::File(PathBuf::from(file_url_path(rest)));
        }
        if let Some((scheme, _)) = s.split_once("://")
            && !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            return Location::Url(s.to_owned());
        }
        let path = PathBuf::from(s);
        match base_dir {
            Some(base) if path.is_relative() => Location::File(base.join(path)),
            _ => Location::File(path),
        }
    }
}

/// Turns the part of a `file://` URL after the scheme into a path string.
fn file_url_path(rest: &str) -> String {
    // Skip an optional host ("localhost").
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let decoded = percent_decode(rest);
    // "/C:/Music" -> "C:/Music"
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        decoded[1..].to_owned()
    } else {
        decoded
    }
}

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where an entry was found, for entries that came from an online service. It lets later
/// features find the entry's page again (a station's votes, a podcast episode's position).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Origin {
    /// A station of the Radio Browser directory, by its station id.
    Radio { station: String },
    /// A podcast episode: the feed's address and the episode's id in it.
    Podcast { feed: String, episode: String },
    /// A file of an Internet Archive item, by the item's identifier.
    Archive { item: String },
}

/// A playable item as stored in a playlist.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Track {
    pub location: Location,
    /// Title from the playlist file, tags or the service it came from, if known. Without an
    /// `artist`, it may already read "Artist - Title".
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<Duration>,
    /// The online service the entry came from; `None` for files and addresses added by hand.
    pub origin: Option<Origin>,
}

impl Default for Location {
    fn default() -> Self {
        Location::File(PathBuf::new())
    }
}

impl Track {
    pub fn new(location: Location) -> Self {
        Track {
            location,
            ..Track::default()
        }
    }

    /// Whether the entry plays from the network rather than a file.
    pub fn is_remote(&self) -> bool {
        matches!(self.location, Location::Url(_))
    }

    /// The title to show: "Artist - Title" or the known title, else the file name without
    /// extension, else the URL.
    pub fn display_title(&self) -> String {
        match (&self.artist, &self.title) {
            (Some(artist), Some(title)) => return format!("{artist} - {title}"),
            (None, Some(title)) => return title.clone(),
            _ => {}
        }
        match &self.location {
            Location::File(path) => path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            Location::Url(url) => url.clone(),
        }
    }
}

/// What happens when the playlist reaches its end, or a track ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    /// Wrap around to the start of the playlist.
    All,
    /// Repeat the current track when it ends on its own. Manual "next" still moves on.
    One,
}

/// Why the playlist is moving to another entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    /// The current track finished playing.
    Auto,
    /// The user pressed next/previous.
    Manual,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: EntryId,
    pub track: Track,
}

/// Small deterministic RNG (SplitMix64), so shuffle is reproducible from a seed in tests.
#[derive(Debug, Clone)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value in `0..n`. `n` must be non-zero. The modulo bias is irrelevant at playlist sizes.
    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

#[derive(Debug, Clone)]
struct Shuffle {
    /// Play order: a permutation of all entry ids.
    order: Vec<EntryId>,
    rng: SplitMix64,
}

/// An ordered list of tracks with a current entry, shuffle and repeat.
///
/// With shuffle on, playback follows a fixed random permutation (the "play order"). The
/// permutation is rebuilt only when shuffle is switched on, so "previous" retraces it.
#[derive(Debug, Clone, Default)]
pub struct Playlist {
    entries: Vec<Entry>,
    next_id: u64,
    current: Option<EntryId>,
    repeat: RepeatMode,
    shuffle: Option<Shuffle>,
}

impl Playlist {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a track. With shuffle on, it is placed at a random point after the current entry
    /// in the play order, so it will still be played.
    pub fn push(&mut self, track: Track) -> EntryId {
        let id = EntryId(self.next_id);
        self.next_id += 1;
        self.entries.push(Entry { id, track });
        let current_pos = self.current.and_then(|c| self.order_pos(c));
        if let Some(shuffle) = &mut self.shuffle {
            let first = current_pos.map_or(0, |p| p + 1);
            let slot = first + shuffle.rng.below(shuffle.order.len() - first + 1);
            shuffle.order.insert(slot, id);
        }
        id
    }

    /// Removes an entry. Removing the current entry leaves no current entry.
    pub fn remove(&mut self, id: EntryId) -> Option<Track> {
        let index = self.index_of(id)?;
        if let Some(shuffle) = &mut self.shuffle {
            shuffle.order.retain(|&e| e != id);
        }
        if self.current == Some(id) {
            self.current = None;
        }
        Some(self.entries.remove(index).track)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.current = None;
        if let Some(shuffle) = &mut self.shuffle {
            shuffle.order.clear();
        }
    }

    /// Entries in display order (not play order).
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: EntryId) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: EntryId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.id == id)
    }

    /// Position in display order.
    pub fn index_of(&self, id: EntryId) -> Option<usize> {
        self.entries.iter().position(|e| e.id == id)
    }

    pub fn current(&self) -> Option<&Entry> {
        self.current.and_then(|id| self.get(id))
    }

    pub fn current_id(&self) -> Option<EntryId> {
        self.current
    }

    /// Makes `id` the current entry. Returns `false` (and changes nothing) if it doesn't exist.
    pub fn set_current(&mut self, id: EntryId) -> bool {
        let exists = self.index_of(id).is_some();
        if exists {
            self.current = Some(id);
        }
        exists
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn set_repeat(&mut self, repeat: RepeatMode) {
        self.repeat = repeat;
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle.is_some()
    }

    /// Turns shuffle on or off. Turning it on builds a new random play order from `seed`, with
    /// the current entry (if any) first, so playback continues from it.
    pub fn set_shuffle(&mut self, enabled: bool, seed: u64) {
        if !enabled {
            self.shuffle = None;
            return;
        }
        let mut rng = SplitMix64(seed);
        let mut order: Vec<EntryId> = self.entries.iter().map(|e| e.id).collect();
        // Fisher-Yates
        for i in (1..order.len()).rev() {
            let j = rng.below(i + 1);
            order.swap(i, j);
        }
        if let Some(pos) = self
            .current
            .and_then(|c| order.iter().position(|&e| e == c))
        {
            order[..=pos].rotate_right(1);
        }
        self.shuffle = Some(Shuffle { order, rng });
    }

    /// The entry that would play after the current one, without moving.
    pub fn peek_next(&self, advance: Advance) -> Option<EntryId> {
        let len = self.order_len();
        if len == 0 {
            return None;
        }
        let Some(current) = self.current else {
            return Some(self.order_at(0));
        };
        if advance == Advance::Auto && self.repeat == RepeatMode::One {
            return Some(current);
        }
        let pos = self.order_pos(current)?;
        if pos + 1 < len {
            Some(self.order_at(pos + 1))
        } else if self.repeat != RepeatMode::Off {
            Some(self.order_at(0))
        } else {
            None
        }
    }

    /// The entry before the current one in play order, without moving. At the start, wraps
    /// only when repeat is on.
    pub fn peek_previous(&self) -> Option<EntryId> {
        let len = self.order_len();
        let pos = self.order_pos(self.current?)?;
        if pos > 0 {
            Some(self.order_at(pos - 1))
        } else if self.repeat != RepeatMode::Off {
            Some(self.order_at(len - 1))
        } else {
            None
        }
    }

    /// Moves to the next entry and returns it, or returns `None` (and stays) at the end.
    pub fn advance(&mut self, advance: Advance) -> Option<EntryId> {
        let next = self.peek_next(advance)?;
        self.current = Some(next);
        Some(next)
    }

    /// Moves to the previous entry and returns it, or returns `None` (and stays) at the start.
    pub fn previous(&mut self) -> Option<EntryId> {
        let prev = self.peek_previous()?;
        self.current = Some(prev);
        Some(prev)
    }

    /// Removes every entry whose id is in `ids`. Returns how many were removed.
    pub fn remove_many(&mut self, ids: &[EntryId]) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| !ids.contains(&e.id));
        if let Some(shuffle) = &mut self.shuffle {
            shuffle.order.retain(|id| !ids.contains(id));
        }
        if self.current.is_some_and(|c| ids.contains(&c)) {
            self.current = None;
        }
        before - self.entries.len()
    }

    /// Keeps only the entries whose id is in `ids`.
    pub fn crop(&mut self, ids: &[EntryId]) {
        let remove: Vec<EntryId> = self
            .entries
            .iter()
            .map(|e| e.id)
            .filter(|id| !ids.contains(id))
            .collect();
        self.remove_many(&remove);
    }

    /// Sorts the display order by a key (stable). The play order with shuffle is unchanged.
    pub fn sort_by_key<K: Ord>(&mut self, mut key: impl FnMut(&Track) -> K) {
        self.entries.sort_by_cached_key(|e| key(&e.track));
    }

    pub fn reverse(&mut self) {
        self.entries.reverse();
    }

    /// Shuffles the display order (not the same as shuffle play).
    pub fn randomize(&mut self, seed: u64) {
        let mut rng = SplitMix64(seed);
        for i in (1..self.entries.len()).rev() {
            let j = rng.below(i + 1);
            self.entries.swap(i, j);
        }
    }

    /// Moves the entries in `ids` by `delta` places in display order, keeping their relative
    /// order. The block stops at either end of the list. Returns the distance moved.
    pub fn move_entries(&mut self, ids: &[EntryId], delta: isize) -> isize {
        let positions: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| ids.contains(&e.id))
            .map(|(i, _)| i)
            .collect();
        let (Some(&first), Some(&last)) = (positions.first(), positions.last()) else {
            return 0;
        };
        let max_down = (self.entries.len() - 1 - last) as isize;
        let delta = delta.clamp(-(first as isize), max_down);
        if delta == 0 {
            return 0;
        }
        let (moved, mut rest): (Vec<Entry>, Vec<Entry>) =
            self.entries.drain(..).partition(|e| ids.contains(&e.id));
        // Each moved entry keeps its offset to the others; insert in order at shifted indices.
        for (entry, pos) in moved.into_iter().zip(positions) {
            let target = (pos as isize + delta) as usize;
            rest.insert(target.min(rest.len()), entry);
        }
        self.entries = rest;
        delta
    }

    fn order_len(&self) -> usize {
        match &self.shuffle {
            Some(s) => s.order.len(),
            None => self.entries.len(),
        }
    }

    fn order_at(&self, pos: usize) -> EntryId {
        match &self.shuffle {
            Some(s) => s.order[pos],
            None => self.entries[pos].id,
        }
    }

    fn order_pos(&self, id: EntryId) -> Option<usize> {
        match &self.shuffle {
            Some(s) => s.order.iter().position(|&e| e == id),
            None => self.index_of(id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist(n: usize) -> (Playlist, Vec<EntryId>) {
        let mut pl = Playlist::new();
        let ids = (0..n)
            .map(|i| pl.push(Track::new(Location::File(format!("{i}.mp3").into()))))
            .collect();
        (pl, ids)
    }

    #[test]
    fn sequential_advance_stops_at_end_without_repeat() {
        let (mut pl, ids) = playlist(3);
        assert_eq!(pl.advance(Advance::Manual), Some(ids[0]));
        assert_eq!(pl.advance(Advance::Auto), Some(ids[1]));
        assert_eq!(pl.advance(Advance::Auto), Some(ids[2]));
        assert_eq!(pl.advance(Advance::Auto), None);
        assert_eq!(pl.current_id(), Some(ids[2]));
    }

    #[test]
    fn repeat_all_wraps_both_ways() {
        let (mut pl, ids) = playlist(3);
        pl.set_repeat(RepeatMode::All);
        pl.set_current(ids[2]);
        assert_eq!(pl.peek_next(Advance::Auto), Some(ids[0]));
        pl.set_current(ids[0]);
        assert_eq!(pl.peek_previous(), Some(ids[2]));
    }

    #[test]
    fn previous_at_start_without_repeat_is_none() {
        let (mut pl, ids) = playlist(2);
        pl.set_current(ids[0]);
        assert_eq!(pl.previous(), None);
        assert_eq!(pl.current_id(), Some(ids[0]));
    }

    #[test]
    fn repeat_one_repeats_on_auto_but_not_manual() {
        let (mut pl, ids) = playlist(3);
        pl.set_repeat(RepeatMode::One);
        pl.set_current(ids[1]);
        assert_eq!(pl.peek_next(Advance::Auto), Some(ids[1]));
        assert_eq!(pl.peek_next(Advance::Manual), Some(ids[2]));
    }

    #[test]
    fn shuffle_visits_every_entry_once_starting_with_current() {
        let (mut pl, ids) = playlist(20);
        pl.set_current(ids[7]);
        pl.set_shuffle(true, 42);
        let mut seen = vec![ids[7]];
        while let Some(id) = pl.advance(Advance::Auto) {
            seen.push(id);
        }
        let mut sorted = seen.clone();
        sorted.sort();
        assert_eq!(sorted, ids);
        assert_ne!(seen, ids, "seed 42 should not produce the identity order");
    }

    #[test]
    fn shuffle_previous_retraces_play_order() {
        let (mut pl, _) = playlist(10);
        pl.set_shuffle(true, 7);
        let a = pl.advance(Advance::Manual).unwrap();
        let b = pl.advance(Advance::Manual).unwrap();
        assert_ne!(a, b);
        assert_eq!(pl.previous(), Some(a));
    }

    #[test]
    fn push_during_shuffle_lands_after_current() {
        let (mut pl, ids) = playlist(5);
        pl.set_shuffle(true, 1);
        pl.set_current(ids[3]);
        let new = pl.push(Track::new(Location::File("new.mp3".into())));
        let mut upcoming = Vec::new();
        while let Some(id) = pl.advance(Advance::Auto) {
            upcoming.push(id);
        }
        assert!(upcoming.contains(&new));
    }

    #[test]
    fn removing_current_clears_it() {
        let (mut pl, ids) = playlist(3);
        pl.set_current(ids[1]);
        assert!(pl.remove(ids[1]).is_some());
        assert_eq!(pl.current_id(), None);
        assert_eq!(pl.len(), 2);
        assert_eq!(pl.peek_next(Advance::Auto), Some(ids[0]));
    }

    #[test]
    fn location_parsing() {
        let base = Path::new("/music");
        assert_eq!(
            Location::parse("http://radio.example/stream", Some(base)),
            Location::Url("http://radio.example/stream".into())
        );
        assert_eq!(
            Location::parse("a/b.mp3", Some(base)),
            Location::File(base.join("a/b.mp3"))
        );
        assert_eq!(
            Location::parse("file:///C:/My%20Music/x.mp3", None),
            Location::File("C:/My Music/x.mp3".into())
        );
        assert_eq!(
            Location::parse("file:///home/u/x.ogg", None),
            Location::File("/home/u/x.ogg".into())
        );
    }

    #[test]
    fn display_title_falls_back_to_file_stem() {
        let mut t = Track::new(Location::File("/m/Song Name.flac".into()));
        assert_eq!(t.display_title(), "Song Name");
        t.title = Some("Real Title".into());
        assert_eq!(t.display_title(), "Real Title");
        t.artist = Some("Band".into());
        assert_eq!(t.display_title(), "Band - Real Title");
    }
}

#[cfg(test)]
mod editing_tests {
    use super::*;

    fn named(names: &[&str]) -> (Playlist, Vec<EntryId>) {
        let mut pl = Playlist::new();
        let ids = names
            .iter()
            .map(|n| pl.push(Track::new(Location::File(format!("{n}.mp3").into()))))
            .collect();
        (pl, ids)
    }

    fn order(pl: &Playlist) -> String {
        pl.entries()
            .iter()
            .map(|e| e.track.display_title())
            .collect::<Vec<_>>()
            .join("")
    }

    #[test]
    fn move_entries_keeps_block_shape_and_stops_at_ends() {
        let (mut pl, ids) = named(&["a", "b", "c", "d", "e"]);
        assert_eq!(pl.move_entries(&[ids[1], ids[3]], 1), 1);
        assert_eq!(order(&pl), "acbed");
        assert_eq!(
            pl.move_entries(&[ids[1], ids[3]], 10),
            0,
            "already at the end"
        );
        assert_eq!(pl.move_entries(&[ids[1], ids[3]], -10), -2);
        assert_eq!(order(&pl), "badce");
    }

    #[test]
    fn remove_crop_sort_reverse() {
        let (mut pl, ids) = named(&["c", "a", "d", "b"]);
        pl.set_current(ids[0]);
        pl.sort_by_key(|t| t.display_title());
        assert_eq!(order(&pl), "abcd");
        pl.reverse();
        assert_eq!(order(&pl), "dcba");
        assert_eq!(pl.remove_many(&[ids[0], ids[1]]), 2);
        assert_eq!(pl.current_id(), None);
        assert_eq!(order(&pl), "db");
        pl.crop(&[ids[3]]);
        assert_eq!(order(&pl), "b");
    }

    #[test]
    fn randomize_is_a_permutation() {
        let (mut pl, _) = named(&["a", "b", "c", "d", "e", "f"]);
        pl.randomize(42);
        let mut letters: Vec<char> = order(&pl).chars().collect();
        letters.sort_unstable();
        assert_eq!(letters.into_iter().collect::<String>(), "abcdef");
    }
}
