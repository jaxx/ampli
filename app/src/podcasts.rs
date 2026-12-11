//! Podcasts: subscribe to a podcast by its feed address and play its episodes.
//!
//! Feeds are RSS or Atom (read with `feed-rs`), with the iTunes extensions podcasts use for
//! durations and cover art. Subscriptions are kept in the config folder as OPML, the format
//! podcast apps exchange subscriptions in. Episodes play straight from the web; the player
//! seeks in them like in local files.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use ampli_core::{Location, Origin, Track};
use ampli_net::{Client, NetError, url_with_query};
use quick_xml::events::Event;
use serde::Deserialize;

use crate::browser::{About, Command, Content, Done, Item, Listing, Source};
use crate::downloads::Downloads;
use crate::progress::{Progress, episode_of};
use crate::settings::write_atomically;

/// How long a fetched feed is used before asking again (also on each start of the browser).
const FEED_AGE: Duration = Duration::from_secs(3600);
/// The folder of recent episodes not heard yet, across all subscriptions.
const NEW_EPISODES: &str = "ampli:new-episodes";
/// How far back "new" reaches.
const NEW_FOR: Duration = Duration::from_secs(30 * 24 * 3600);
/// Apple's podcast directory (the iTunes Search API): free, no key, and it gives each
/// podcast's public feed.
const DIRECTORY: &str = "https://itunes.apple.com";
const SEARCH_AGE: Duration = Duration::from_secs(10 * 60);
const DAY: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DirectoryAnswer {
    results: Vec<DirectoryEntry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct DirectoryEntry {
    collection_name: String,
    artist_name: String,
    feed_url: Option<String>,
    track_count: u64,
}

/// A subscribed podcast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    pub title: String,
    pub feed: String,
}

/// A podcast as its feed describes it.
#[derive(Debug, Clone, PartialEq, Default)]
struct Show {
    title: String,
    /// The cover, an https address.
    image: Option<String>,
    homepage: Option<String>,
    episodes: Vec<Episode>,
}

#[derive(Debug, Clone, PartialEq)]
struct Episode {
    /// The feed's id for it (its `guid`), or its address.
    id: String,
    title: String,
    url: String,
    /// "3 Dec 2026"
    date: Option<String>,
    /// When it was published, in Unix seconds.
    published: Option<i64>,
    duration: Option<Duration>,
    /// Its web page (show notes), if the feed gives one.
    link: Option<String>,
}

pub struct Podcasts {
    subscriptions: Mutex<Vec<Subscription>>,
    /// Where subscriptions are kept, if there is a config folder.
    path: Option<PathBuf>,
    progress: Progress,
    /// Apple's directory, or a test server.
    directory: String,
    downloads: Downloads,
}

impl Podcasts {
    pub fn new(path: Option<PathBuf>, progress: Progress) -> Self {
        let subscriptions = path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|text| parse_opml(&text))
            .unwrap_or_default();
        Podcasts {
            subscriptions: Mutex::new(subscriptions),
            path,
            progress,
            directory: DIRECTORY.into(),
            downloads: Downloads::new(None),
        }
    }

    /// An episode's own commands (see `commands`). Runs in the background: downloads take a
    /// while.
    fn run_episode(
        &self,
        client: &Client,
        command: &str,
        title: &str,
        track: &Track,
    ) -> Result<Done, NetError> {
        let (feed, episode) =
            episode_of(track).ok_or_else(|| NetError::Parse("not an episode".into()))?;
        let message = match command {
            "played" | "unplayed" => {
                let played = command == "played";
                self.progress.set_played(feed, episode, played);
                format!("{title}: {}", if played { "played" } else { "not played" })
            }
            "download" => {
                let size = self.downloads.download(client, track)?;
                format!("Downloaded {title} ({:.1} MB)", size as f64 / 1e6)
            }
            "delete-download" => {
                self.downloads.delete(feed, episode);
                format!("Deleted the download of {title}")
            }
            "open-page" => {
                // The episode's page, or else the podcast's website.
                let show = self.show(client, feed, FEED_AGE)?;
                let page = show
                    .episodes
                    .iter()
                    .find(|e| e.id == episode)
                    .and_then(|e| e.link.clone())
                    .or(show.homepage)
                    .ok_or_else(|| NetError::Parse("this episode has no web page".into()))?;
                crate::open_externally(&page)
                    .map_err(|e| NetError::Network(format!("cannot open {page}: {e}")))?;
                return Ok(Done {
                    message: format!("Opened {page}"),
                    refresh: false,
                });
            }
            other => return Err(NetError::Parse(format!("unknown command {other}"))),
        };
        Ok(Done {
            message,
            refresh: true,
        })
    }

    /// Keeps episodes downloaded with the Download command in `downloads`.
    pub fn with_downloads(mut self, downloads: Downloads) -> Self {
        self.downloads = downloads;
        self
    }

    /// Podcasts whose name or makers match `query`, as lines that open them.
    fn search_directory(&self, client: &Client, query: &str) -> Result<Listing, NetError> {
        let url = url_with_query(
            &format!("{}/search", self.directory),
            &[
                ("media", "podcast"),
                ("entity", "podcast"),
                ("term", query),
                ("limit", "50"),
            ],
        );
        let answer: DirectoryAnswer = client.get_json(&url, Some(SEARCH_AGE))?;
        let mut items: Vec<Item> = Vec::new();
        for entry in answer.results {
            let Some(feed) = entry
                .feed_url
                .map(|f| f.trim().to_owned())
                .filter(|f| is_address(f))
            else {
                continue;
            };
            let folder = Content::Folder(feed);
            if items.iter().any(|i| i.content == folder) {
                continue;
            }
            let episodes = match entry.track_count {
                0 => String::new(),
                1 => ", 1 episode".into(),
                n => format!(", {n} episodes"),
            };
            items.push(Item {
                title: entry.collection_name.trim().to_owned(),
                detail: format!("{}{episodes}", entry.artist_name.trim()),
                content: folder,
            });
        }
        let heading = if items.is_empty() {
            format!("Nothing found for \"{query}\"")
        } else {
            format!("Search: {query}")
        };
        Ok(Listing { heading, items })
    }

    /// Adds the podcasts of an OPML file (from another podcast app) not subscribed to yet.
    /// Returns how many were added.
    pub fn import(&self, opml: &str) -> Result<usize, NetError> {
        let found = parse_opml(opml);
        if found.is_empty() {
            return Err(NetError::Parse("no podcasts in this file".into()));
        }
        let added = {
            let mut subscriptions = lock(&self.subscriptions);
            let before = subscriptions.len();
            for s in found {
                if !subscriptions.iter().any(|known| known.feed == s.feed) {
                    subscriptions.push(s);
                }
            }
            subscriptions.len() - before
        };
        self.save()?;
        Ok(added)
    }

    /// The subscriptions as OPML, for another podcast app.
    pub fn export(&self) -> String {
        write_opml(&lock(&self.subscriptions))
    }

    fn subscribed(&self, feed: &str) -> bool {
        lock(&self.subscriptions).iter().any(|s| s.feed == feed)
    }

    fn save(&self) -> Result<(), NetError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let text = write_opml(&lock(&self.subscriptions));
        write_atomically(path, text.as_bytes())
            .map_err(|e| NetError::Network(format!("cannot save podcasts: {e}")))
    }

    fn show(&self, client: &Client, feed: &str, max_age: Duration) -> Result<Show, NetError> {
        client.get_parsed(feed, Some(max_age), parse_feed)
    }

    /// Every subscription with its feed, fetched again if older than an hour (several at
    /// once); None for a feed that can't be had.
    fn shows(&self, client: &Client) -> Result<Vec<(Subscription, Option<Show>)>, NetError> {
        if !client.is_online() {
            return Err(NetError::Offline);
        }
        let subscriptions = lock(&self.subscriptions).clone();
        let shows: Vec<Option<Show>> = std::thread::scope(|scope| {
            let fetches: Vec<_> = subscriptions
                .iter()
                .map(|s| scope.spawn(|| self.show(client, &s.feed, FEED_AGE).ok()))
                .collect();
            fetches
                .into_iter()
                .map(|f| f.join().ok().flatten())
                .collect()
        });
        Ok(subscriptions.into_iter().zip(shows).collect())
    }

    /// Episodes not heard yet from the last 30 days, newest first: (feed, show, episode).
    fn recent_unplayed<'a>(
        &self,
        shows: &'a [(Subscription, Option<Show>)],
        now: i64,
    ) -> Vec<(&'a str, &'a Show, &'a Episode)> {
        let since = now - NEW_FOR.as_secs() as i64;
        let mut found: Vec<_> = shows
            .iter()
            .filter_map(|(s, show)| Some((s.feed.as_str(), show.as_ref()?)))
            .flat_map(|(feed, show)| show.episodes.iter().map(move |e| (feed, show, e)))
            .filter(|(feed, _, e)| {
                e.published.is_some_and(|p| p >= since) && !self.progress.get(feed, &e.id).played
            })
            .collect();
        found.sort_by_key(|(_, _, e)| std::cmp::Reverse(e.published));
        found
    }

    fn new_episodes(&self, client: &Client) -> Result<Listing, NetError> {
        let shows = self.shows(client)?;
        let items = self
            .recent_unplayed(&shows, unix_now())
            .into_iter()
            .map(|(feed, show, episode)| {
                let downloaded = self.downloads.downloaded(feed);
                self.episode_item(feed, show, episode, true, &downloaded)
            })
            .collect();
        Ok(Listing {
            heading: "New episodes".into(),
            items,
        })
    }

    /// An episode as a playable line: "12:30 left  3 Dec 2026  45:12", or "Played  ...".
    /// With `show_name`, the podcast's name leads the details (in lists of several podcasts).
    fn episode_item(
        &self,
        feed: &str,
        show: &Show,
        episode: &Episode,
        show_name: bool,
        downloaded: &HashSet<String>,
    ) -> Item {
        let mut track = Track::new(Location::Url(episode.url.clone()));
        track.title = Some(episode.title.clone());
        track.artist = Some(show.title.clone());
        track.duration = episode.duration;
        track.origin = Some(Origin::Podcast {
            feed: feed.to_owned(),
            episode: episode.id.clone(),
        });
        let state = self.progress.get(feed, &episode.id);
        let heard = if state.played {
            Some("Played".to_owned())
        } else if !state.position.is_zero() {
            Some(match episode.duration {
                Some(length) => format!(
                    "{} left",
                    ampli_core::format_time(length.saturating_sub(state.position))
                ),
                None => format!("at {}", ampli_core::format_time(state.position)),
            })
        } else {
            None
        };
        let detail = [
            show_name.then(|| show.title.clone()),
            heard,
            downloaded
                .contains(&Downloads::key(&episode.id))
                .then(|| "Downloaded".to_owned()),
            episode.date.clone(),
            episode.duration.map(ampli_core::format_time),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("  ");
        Item {
            title: episode.title.clone(),
            detail,
            content: Content::Tracks(vec![track]),
        }
    }

    /// The podcast as a line that opens its episodes.
    fn show_item(feed: &str, show: Option<&Show>, title: &str) -> Item {
        let detail = match show {
            Some(show) => {
                let count = match show.episodes.len() {
                    1 => "1 episode".to_owned(),
                    n => format!("{n} episodes"),
                };
                match show.episodes.first().and_then(|e| e.date.as_deref()) {
                    Some(date) => format!("{count}, latest {date}"),
                    None => count,
                }
            }
            None => "not reachable".into(),
        };
        Item {
            title: show.map_or(title, |s| s.title.as_str()).to_owned(),
            detail,
            content: Content::Folder(feed.to_owned()),
        }
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The podcast id in an Apple Podcasts link ("https://podcasts.apple.com/ee/podcast/x/id123").
fn apple_podcast_id(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let (host, path) = rest.split_once('/')?;
    if host != "podcasts.apple.com" && host != "itunes.apple.com" {
        return None;
    }
    let path = path.split(['?', '#']).next()?;
    path.split('/')
        .filter_map(|part| part.strip_prefix("id"))
        .find(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

fn is_address(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

impl Source for Podcasts {
    fn name(&self) -> &str {
        "Podcasts"
    }

    fn hint(&self) -> &str {
        "Podcast name or feed address"
    }

    /// The subscriptions, each feed fetched again if it is older than an hour.
    fn start(&self, client: &Client) -> Result<Listing, NetError> {
        let subscriptions = lock(&self.subscriptions).clone();
        if subscriptions.is_empty() {
            return Ok(Listing {
                heading: "No podcasts yet: paste a feed address above".into(),
                items: Vec::new(),
            });
        }
        let shows = self.shows(client)?;
        let new = match self.recent_unplayed(&shows, unix_now()).len() {
            0 => "none".to_owned(),
            1 => "1 episode".to_owned(),
            n => format!("{n} episodes"),
        };
        let mut items = vec![Item {
            title: "New episodes".into(),
            detail: new,
            content: Content::Folder(NEW_EPISODES.into()),
        }];
        items.extend(
            shows
                .iter()
                .map(|(s, show)| Self::show_item(&s.feed, show.as_ref(), &s.title)),
        );
        Ok(Listing {
            heading: "Subscriptions".into(),
            items,
        })
    }

    /// A name searches Apple's podcast directory; a feed address (or an Apple Podcasts link)
    /// shows that podcast, ready to open or subscribe to.
    fn search(&self, client: &Client, query: &str) -> Result<Listing, NetError> {
        let query = query.trim();
        if !is_address(query) {
            return self.search_directory(client, query);
        }
        let feed = match apple_podcast_id(query) {
            Some(id) => {
                let url = url_with_query(
                    &format!("{}/lookup", self.directory),
                    &[("id", id), ("entity", "podcast")],
                );
                let answer: DirectoryAnswer = client.get_json(&url, Some(DAY))?;
                answer
                    .results
                    .into_iter()
                    .find_map(|r| r.feed_url)
                    .ok_or_else(|| NetError::Parse("this podcast has no public feed".into()))?
            }
            None => query.to_owned(),
        };
        let feed = feed.as_str();
        let show = self.show(client, feed, FEED_AGE)?;
        Ok(Listing {
            heading: format!("Feed: {}", show.title),
            items: vec![Self::show_item(feed, Some(&show), &show.title)],
        })
    }

    /// A podcast's episodes, newest first as the feed lists them.
    fn open(&self, client: &Client, feed: &str) -> Result<Listing, NetError> {
        if feed == NEW_EPISODES {
            return self.new_episodes(client);
        }
        let show = self.show(client, feed, FEED_AGE)?;
        let downloaded = self.downloads.downloaded(feed);
        let items = show
            .episodes
            .iter()
            .map(|episode| self.episode_item(feed, &show, episode, false, &downloaded))
            .collect();
        Ok(Listing {
            heading: show.title,
            items,
        })
    }

    fn commands(&self, item: &Item) -> Vec<Command> {
        let feed = match &item.content {
            Content::Folder(feed) if feed != NEW_EPISODES => feed,
            Content::Folder(_) => return Vec::new(),
            Content::Tracks(tracks) => {
                let Some((feed, episode)) = tracks.first().and_then(episode_of) else {
                    return Vec::new();
                };
                let played = if self.progress.get(feed, episode).played {
                    Command::new("Mark as not played", "unplayed")
                } else {
                    Command::new("Mark as played", "played")
                };
                let download = if self.downloads.file(feed, episode).is_some() {
                    Command::new("Delete download", "delete-download")
                } else {
                    Command::new("Download", "download")
                };
                return vec![
                    played,
                    download,
                    Command::new("Open episode page", "open-page"),
                ];
            }
        };
        let subscription = if self.subscribed(feed) {
            Command::new("Unsubscribe", "unsubscribe")
        } else {
            Command::new("Subscribe", "subscribe")
        };
        vec![
            subscription,
            Command::new("Check for new episodes", "refresh"),
        ]
    }

    fn run(&self, client: &Client, command: &str, item: &Item) -> Result<Done, NetError> {
        let feed = match &item.content {
            Content::Folder(feed) => feed,
            Content::Tracks(tracks) => {
                let track = tracks
                    .first()
                    .ok_or_else(|| NetError::Parse("not an episode".into()))?;
                return self.run_episode(client, command, &item.title, track);
            }
        };
        match command {
            "subscribe" => {
                {
                    let mut subscriptions = lock(&self.subscriptions);
                    if !subscriptions.iter().any(|s| s.feed == *feed) {
                        subscriptions.push(Subscription {
                            title: item.title.clone(),
                            feed: feed.clone(),
                        });
                    }
                }
                self.save()?;
                Ok(Done {
                    message: format!("Subscribed to {}", item.title),
                    refresh: false,
                })
            }
            "unsubscribe" => {
                lock(&self.subscriptions).retain(|s| s.feed != *feed);
                self.save()?;
                Ok(Done {
                    message: format!("Unsubscribed from {}", item.title),
                    refresh: true,
                })
            }
            "refresh" => {
                let show = self.show(client, feed, Duration::ZERO)?;
                Ok(Done {
                    message: format!("{}: {} episodes", show.title, show.episodes.len()),
                    refresh: true,
                })
            }
            other => Err(NetError::Parse(format!("unknown command {other}"))),
        }
    }

    /// The podcast's name, cover and website, for the Discord status.
    fn played(&self, client: &Client, track: &Track) -> Option<About> {
        let Some(Origin::Podcast { feed, .. }) = &track.origin else {
            return None;
        };
        let show = self.show(client, feed, FEED_AGE).ok()?;
        Some(About {
            name: show.title,
            image: show.image,
            homepage: show.homepage,
        })
    }
}

/// Reads an RSS or Atom feed. Entries without audio are left out.
fn parse_feed(text: &str) -> Result<Show, NetError> {
    let feed = feed_rs::parser::parse(drop_empty_elements(text).as_bytes())
        .map_err(|e| NetError::Parse(format!("not a podcast feed: {e}")))?;
    let title = feed
        .title
        .map(|t| t.content.trim().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Untitled podcast".into());
    let image = [feed.logo.as_ref(), feed.icon.as_ref()]
        .into_iter()
        .flatten()
        .map(|i| i.uri.trim())
        .find(|uri| uri.starts_with("https://"))
        .map(str::to_owned);
    let homepage = feed
        .links
        .iter()
        .map(|l| l.href.trim())
        .find(|href| is_address(href))
        .map(str::to_owned);
    // feed-rs reads "H:MM:SS" durations only; podcasts often write "MM:SS".
    let durations = itunes_durations(text);
    let durations = (durations.len() == feed.entries.len()).then_some(durations);
    let episodes = feed
        .entries
        .into_iter()
        .enumerate()
        .filter_map(|(i, entry)| {
            // feed-rs puts the enclosure and the iTunes duration in media objects of their own.
            let itunes_duration = durations
                .as_ref()
                .and_then(|d| d[i])
                .or_else(|| entry.media.iter().find_map(|m| m.duration));
            let (url, duration) = entry.media.iter().find_map(|media| {
                let content = media.content.iter().find(|c| {
                    c.url.is_some()
                        && c.content_type
                            .as_ref()
                            .is_none_or(|t| t.ty() == "audio" || t.to_string().contains("mpeg"))
                })?;
                Some((
                    content.url.as_ref()?.to_string(),
                    itunes_duration.or(media.duration).or(content.duration),
                ))
            })?;
            let when = entry.published.or(entry.updated);
            let published = when.as_ref().map(|d| d.timestamp().as_second());
            let date = when.map(|d| {
                const MONTHS: [&str; 12] = [
                    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov",
                    "Dec",
                ];
                let month = MONTHS[usize::from(d.month().clamp(1, 12) as u8) - 1];
                format!("{} {month} {}", d.day(), d.year())
            });
            let title = entry
                .title
                .map(|t| t.content.trim().to_owned())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| date.clone().unwrap_or_else(|| "Episode".into()));
            let id = Some(entry.id.trim().to_owned())
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| url.clone());
            let link = entry
                .links
                .iter()
                .map(|l| l.href.trim())
                .find(|href| is_address(href) && *href != url)
                .map(str::to_owned);
            Some(Episode {
                id,
                title,
                url,
                date,
                published,
                duration: duration.filter(|d| !d.is_zero()),
                link,
            })
        })
        .collect();
    Ok(Show {
        title,
        image,
        homepage,
        episodes,
    })
}

/// `text` without elements that have neither attributes nor content (`<a></a>`, `<a/>` is
/// kept): feed-rs refuses some of them, like an empty `<itunes:summary>`, which big feeds
/// have.
fn drop_empty_elements(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("></") {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("></") {
        let before = &rest[..at];
        let after = &rest[at + 3..];
        let empty = before.rfind('<').and_then(|open| {
            let name = &before[open + 1..];
            let bare = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, ':' | '_' | '-' | '.'));
            let closes = after.strip_prefix(name)?.starts_with('>');
            (bare && closes).then_some((open, name.len()))
        });
        match empty {
            Some((open, len)) => {
                out.push_str(&before[..open]);
                rest = &after[len + 1..];
            }
            None => {
                out.push_str(&rest[..at + 3]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.into()
}

/// Each `<item>`'s `<itunes:duration>`, in order: "H:MM:SS", "MM:SS" or seconds.
fn itunes_durations(text: &str) -> Vec<Option<Duration>> {
    let mut reader = quick_xml::Reader::from_str(text);
    let mut durations = Vec::new();
    let mut in_duration = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if e.local_name().as_ref() == "item" => durations.push(None),
            Ok(Event::Start(e)) => {
                in_duration = e.name().as_ref() == "itunes:duration" && !durations.is_empty();
            }
            Ok(Event::Text(t)) if in_duration => {
                if let Some(last) = durations.last_mut() {
                    *last = parse_duration(t.as_ref());
                }
                in_duration = false;
            }
            Ok(Event::End(_)) => in_duration = false,
            Ok(Event::Eof) | Err(_) => return durations,
            Ok(_) => {}
        }
    }
}

fn parse_duration(text: &str) -> Option<Duration> {
    let mut seconds = 0.0;
    for part in text.trim().split(':') {
        let value: f64 = part.trim().parse().ok()?;
        seconds = seconds * 60.0 + value;
    }
    (seconds.is_finite() && seconds > 0.0).then(|| Duration::from_secs_f64(seconds))
}

/// The podcasts listed in an OPML file (`<outline>` elements with an `xmlUrl`), in order,
/// each once. Anything that doesn't parse ends the list there.
fn parse_opml(text: &str) -> Vec<Subscription> {
    let mut reader = quick_xml::Reader::from_str(text);
    let mut found: Vec<Subscription> = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) if e.local_name().as_ref() == "outline" => {
                let attribute = |name: &str| {
                    e.attributes()
                        .flatten()
                        .find(|a| a.key.local_name().as_ref() == name)
                        .and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok())
                        .map(|v| v.trim().to_owned())
                        .filter(|v| !v.is_empty())
                };
                let Some(feed) = attribute("xmlUrl").filter(|f| is_address(f)) else {
                    continue;
                };
                if found.iter().any(|s| s.feed == feed) {
                    continue;
                }
                let title = attribute("title")
                    .or_else(|| attribute("text"))
                    .unwrap_or_else(|| feed.clone());
                found.push(Subscription { title, feed });
            }
            Ok(Event::Eof) | Err(_) => return found,
            Ok(_) => {}
        }
    }
}

fn write_opml(subscriptions: &[Subscription]) -> String {
    use quick_xml::escape::escape;
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n  <head>\n    <title>ampli podcasts</title>\n  </head>\n  <body>\n",
    );
    for s in subscriptions {
        let title = escape(s.title.as_str());
        out.push_str(&format!(
            "    <outline type=\"rss\" text=\"{title}\" title=\"{title}\" xmlUrl=\"{}\"/>\n",
            escape(s.feed.as_str())
        ));
    }
    out.push_str("  </body>\n</opml>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
  <channel>
    <title>Tea &amp; Tapes</title>
    <link>https://tea.example/</link>
    <itunes:image href="https://tea.example/cover.jpg"/>
    <item>
      <title>Two: Rõõm</title>
      <guid>ep-2</guid>
      <link>https://tea.example/two</link>
      <itunes:summary></itunes:summary>
      <pubDate>Thu, 03 Dec 2026 06:00:00 +0000</pubDate>
      <itunes:duration>45:12</itunes:duration>
      <enclosure url="https://cdn.example/2.mp3" length="1000" type="audio/mpeg"/>
    </item>
    <item>
      <title>Show notes only</title>
      <guid>post</guid>
    </item>
    <item>
      <title>One</title>
      <guid>ep-1</guid>
      <pubDate>Thu, 26 Nov 2026 06:00:00 +0000</pubDate>
      <itunes:duration>3600</itunes:duration>
      <enclosure url="https://cdn.example/1.mp3" length="1000" type="audio/mpeg"/>
    </item>
  </channel>
</rss>"#;

    #[test]
    fn feeds_become_shows_with_episodes() {
        let show = parse_feed(FEED).unwrap();
        assert_eq!(show.title, "Tea & Tapes");
        assert_eq!(show.image.as_deref(), Some("https://tea.example/cover.jpg"));
        assert_eq!(show.homepage.as_deref(), Some("https://tea.example/"));
        assert_eq!(
            show.episodes.len(),
            2,
            "the entry without audio is left out"
        );
        let two = &show.episodes[0];
        assert_eq!(two.title, "Two: Rõõm");
        assert_eq!(two.id, "ep-2");
        assert_eq!(two.url, "https://cdn.example/2.mp3");
        assert_eq!(two.date.as_deref(), Some("3 Dec 2026"));
        assert_eq!(two.duration, Some(Duration::from_secs(45 * 60 + 12)));
        assert_eq!(show.episodes[1].duration, Some(Duration::from_secs(3600)));

        assert!(parse_feed("<html>not a feed</html>").is_err());

        let secs = |s: u64| Some(Duration::from_secs(s));
        assert_eq!(parse_duration("1:02:03"), secs(3723));
        assert_eq!(parse_duration(" 45:12 "), secs(2712));
        assert_eq!(parse_duration("90"), secs(90));
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("soon"), None);

        assert_eq!(
            drop_empty_elements("<a><b></b><c x=\"1\"></c><d/>t</a></e>"),
            "<a><c x=\"1\"></c><d/>t</a></e>"
        );
    }

    #[test]
    fn subscriptions_survive_as_opml() {
        let subs = vec![
            Subscription {
                title: "Tea & \"Tapes\"".into(),
                feed: "https://tea.example/feed?a=1&b=2".into(),
            },
            Subscription {
                title: "Other".into(),
                feed: "http://other.example/rss".into(),
            },
        ];
        let text = write_opml(&subs);
        assert!(text.contains("&amp;b=2"), "{text}");
        assert_eq!(parse_opml(&text), subs);

        // Other apps' files: nested folders, `text` only, duplicates, non-feeds.
        let other = r#"<opml version="1.0"><body>
            <outline text="Folder">
              <outline text="Nested" type="rss" xmlUrl="https://n.example/rss"/>
              <outline text="Again" xmlUrl="https://n.example/rss"></outline>
            </outline>
            <outline text="A website" htmlUrl="https://w.example"/>
        </body></opml>"#;
        assert_eq!(
            parse_opml(other),
            [Subscription {
                title: "Nested".into(),
                feed: "https://n.example/rss".into()
            }]
        );
    }

    /// Serves `body` to every request on a local port.
    fn serve(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { return };
                let mut request = [0u8; 2048];
                let _ = socket.read(&mut request);
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://{address}/feed.xml")
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ampli-podcasts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn subscribe_list_open_and_unsubscribe() {
        let feed = serve(FEED);
        let dir = temp_dir("flow");
        let path = dir.join("podcasts.opml");
        let client = Client::new(None);
        let podcasts = Podcasts::new(Some(path.clone()), Progress::load(None));
        assert!(podcasts.start(&client).unwrap().items.is_empty());

        // A pasted address shows the podcast; subscribe to it from its menu.
        let found = podcasts.search(&client, &format!(" {feed} ")).unwrap();
        let show = &found.items[0];
        assert_eq!(show.title, "Tea & Tapes");
        assert_eq!(show.detail, "2 episodes, latest 3 Dec 2026");
        assert_eq!(podcasts.commands(show)[0].id, "subscribe");
        podcasts.run(&client, "subscribe", show).unwrap();
        assert_eq!(podcasts.commands(show)[0].id, "unsubscribe");

        // Kept between runs.
        let again = Podcasts::new(Some(path.clone()), Progress::load(None));
        let start = again.start(&client).unwrap();
        assert_eq!(start.items[0].title, "New episodes");
        assert_eq!(start.items[1..], *std::slice::from_ref(show));

        // Its episodes play from the web, tagged with the podcast.
        let episodes = again.open(&client, &feed).unwrap();
        assert_eq!(episodes.heading, "Tea & Tapes");
        assert_eq!(episodes.items[0].detail, "3 Dec 2026  45:12");
        let Content::Tracks(tracks) = &episodes.items[0].content else {
            panic!("not playable");
        };
        let track = &tracks[0];
        assert_eq!(
            track.location,
            Location::Url("https://cdn.example/2.mp3".into())
        );
        assert_eq!(track.artist.as_deref(), Some("Tea & Tapes"));
        assert_eq!(
            track.origin,
            Some(Origin::Podcast {
                feed: feed.clone(),
                episode: "ep-2".into()
            })
        );
        let about = again.played(&client, track).unwrap();
        assert_eq!(
            about.image.as_deref(),
            Some("https://tea.example/cover.jpg")
        );

        let done = again.run(&client, "unsubscribe", show).unwrap();
        assert!(done.refresh);
        assert!(
            Podcasts::new(Some(path), Progress::load(None))
                .start(&client)
                .unwrap()
                .items
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real feeds: a big public broadcaster's and an Estonian one.
    #[test]
    #[ignore = "needs the internet"]
    fn live_feeds() {
        let client = Client::new(None);
        let podcasts = Podcasts::new(None, Progress::load(None));
        for feed in std::env::var("FEEDS")
            .unwrap_or_default()
            .split_whitespace()
        {
            let show = match podcasts.search(&client, feed) {
                Ok(show) => show,
                Err(e) => {
                    eprintln!("{feed}: {e}");
                    continue;
                }
            };
            let episodes = podcasts.open(&client, feed).unwrap();
            eprintln!(
                "{} | {} | {} episodes",
                show.items[0].title,
                show.items[0].detail,
                episodes.items.len()
            );
            for e in episodes.items.iter().take(2) {
                eprintln!("  {} | {}", e.title, e.detail);
            }
        }
    }

    #[test]
    fn episodes_show_where_they_were_left_and_what_is_new() {
        let feed = serve(FEED);
        let client = Client::new(None);
        let progress = Progress::load(None);
        let podcasts = Podcasts::new(None, progress.clone());
        let episodes = podcasts.open(&client, &feed).unwrap();
        let first = episodes.items[0].clone();
        assert_eq!(first.detail, "3 Dec 2026  45:12");
        let Content::Tracks(tracks) = &first.content else {
            panic!("not playable");
        };

        // Heard to 12:34: the rest is shown, and it resumes there.
        progress.listened(&tracks[0], Duration::from_secs(754), tracks[0].duration);
        assert_eq!(progress.resume_at(&tracks[0]), Duration::from_secs(754));
        let episodes = podcasts.open(&client, &feed).unwrap();
        assert_eq!(episodes.items[0].detail, "32:38 left  3 Dec 2026  45:12");

        // Marked as played from its menu.
        assert_eq!(podcasts.commands(&first)[0].id, "played");
        assert!(podcasts.run(&client, "played", &first).unwrap().refresh);
        let episodes = podcasts.open(&client, &feed).unwrap();
        assert_eq!(episodes.items[0].detail, "Played  3 Dec 2026  45:12");
        assert_eq!(podcasts.commands(&first)[0].id, "unplayed");
        assert_eq!(progress.resume_at(&tracks[0]), Duration::ZERO);

        // New: not played, from the last 30 days, newest first. Episode one is a week older
        // than two (which is now played).
        let show = parse_feed(FEED).unwrap();
        let shows = vec![(
            Subscription {
                title: show.title.clone(),
                feed: feed.clone(),
            },
            Some(show.clone()),
        )];
        let two = show.episodes[0].published.unwrap();
        let ids = |now: i64| -> Vec<String> {
            podcasts
                .recent_unplayed(&shows, now)
                .iter()
                .map(|(_, _, e)| e.id.clone())
                .collect()
        };
        assert_eq!(ids(two + 3600), ["ep-1"]);
        podcasts.run(&client, "unplayed", &first).unwrap();
        assert_eq!(ids(two + 3600), ["ep-2", "ep-1"]);
        // A month after episode one, only two is still new.
        assert_eq!(ids(two + 25 * 24 * 3600), ["ep-2"]);
    }

    #[test]
    fn names_search_the_directory_and_apple_links_find_the_feed() {
        let feed = serve(FEED);
        // Apple's answer: one podcast twice, and one without a public feed.
        let answer = format!(
            r#"{{"resultCount":3,"results":[
                {{"collectionName":" Tea & Tapes ","artistName":"Tea Makers","feedUrl":"{feed}","trackCount":2}},
                {{"collectionName":"Tea & Tapes","artistName":"Tea Makers","feedUrl":"{feed}","trackCount":2}},
                {{"collectionName":"Spotify only","artistName":"Someone","trackCount":40}}
            ]}}"#
        );
        let directory = serve(Box::leak(answer.into_boxed_str()));
        let mut podcasts = Podcasts::new(None, Progress::load(None));
        podcasts.directory = directory.trim_end_matches("/feed.xml").to_owned();
        let client = Client::new(None);

        let found = podcasts.search(&client, "tea").unwrap();
        assert_eq!(found.heading, "Search: tea");
        assert_eq!(
            found.items,
            [Item {
                title: "Tea & Tapes".into(),
                detail: "Tea Makers, 2 episodes".into(),
                content: Content::Folder(feed.clone()),
            }]
        );
        // Subscribe straight from the results.
        assert_eq!(podcasts.commands(&found.items[0])[0].id, "subscribe");

        // An Apple Podcasts link is looked up, then shows the podcast like its feed would.
        let link = "https://podcasts.apple.com/ee/podcast/tea-tapes/id290783428?i=1000";
        let shown = podcasts.search(&client, link).unwrap();
        assert_eq!(shown.heading, "Feed: Tea & Tapes");
        assert_eq!(shown.items[0].content, Content::Folder(feed));

        assert_eq!(apple_podcast_id(link), Some("290783428"));
        assert_eq!(
            apple_podcast_id("https://itunes.apple.com/us/podcast/id12"),
            Some("12")
        );
        assert_eq!(apple_podcast_id("https://example.com/id12"), None);
        assert_eq!(
            apple_podcast_id("https://podcasts.apple.com/ee/podcast/no-id"),
            None
        );
    }

    /// Apple's real directory: searching by name finds podcasts with feeds.
    #[test]
    #[ignore = "needs the internet"]
    fn live_directory() {
        let client = Client::new(None);
        let podcasts = Podcasts::new(None, Progress::load(None));
        for query in [
            "planet money",
            "vikerraadio",
            "https://podcasts.apple.com/us/podcast/planet-money/id290783428",
        ] {
            let found = podcasts.search(&client, query).unwrap();
            eprintln!("{query}: {} ({} results)", found.heading, found.items.len());
            for item in found.items.iter().take(3) {
                eprintln!("  {} | {}", item.title, item.detail);
            }
        }
    }

    #[test]
    fn subscriptions_import_from_and_export_to_other_apps() {
        let dir = temp_dir("import");
        let path = dir.join("podcasts.opml");
        let podcasts = Podcasts::new(Some(path.clone()), Progress::load(None));
        let other_app = r#"<?xml version="1.0"?><opml version="2.0"><body>
            <outline text="One" type="rss" xmlUrl="https://one.example/rss"/>
            <outline text="Two" type="rss" xmlUrl="https://two.example/rss"/>
        </body></opml>"#;
        assert_eq!(podcasts.import(other_app).unwrap(), 2);
        // The same file again adds nothing.
        assert_eq!(podcasts.import(other_app).unwrap(), 0);
        assert!(podcasts.import("<opml><body/></opml>").is_err());
        assert!(podcasts.import("not xml at all").is_err());

        // Saved, and exported as the same list.
        let again = Podcasts::new(Some(path), Progress::load(None));
        let exported = parse_opml(&again.export());
        let feeds: Vec<&str> = exported.iter().map(|s| s.feed.as_str()).collect();
        assert_eq!(
            feeds,
            ["https://one.example/rss", "https://two.example/rss"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn episodes_download_mark_their_line_and_delete() {
        let audio = serve(Box::leak("not really audio ".repeat(500).into_boxed_str()));
        let feed = FEED.replace("https://cdn.example/2.mp3", &audio);
        let feed = serve(Box::leak(feed.into_boxed_str()));
        let dir = temp_dir("downloads");
        let downloads = Downloads::new(Some(dir.clone()));
        let podcasts = Podcasts::new(None, Progress::load(None)).with_downloads(downloads.clone());
        let client = Client::new(None);

        // The episode's page comes from its <link>.
        let show = podcasts.show(&client, &feed, FEED_AGE).unwrap();
        assert_eq!(
            show.episodes[0].link.as_deref(),
            Some("https://tea.example/two")
        );
        assert_eq!(show.episodes[1].link, None);

        let episode = || podcasts.open(&client, &feed).unwrap().items.remove(0);
        let ids = |item: &Item| -> Vec<String> {
            podcasts.commands(item).into_iter().map(|c| c.id).collect()
        };
        let item = episode();
        assert_eq!(ids(&item), ["played", "download", "open-page"]);
        assert!(!item.detail.contains("Downloaded"));

        let done = podcasts.run(&client, "download", &item).unwrap();
        assert_eq!(done.message, "Downloaded Two: Rõõm (0.0 MB)");
        assert!(done.refresh);
        let item = episode();
        assert!(item.detail.starts_with("Downloaded  "), "{}", item.detail);
        assert_eq!(ids(&item), ["played", "delete-download", "open-page"]);
        let Content::Tracks(tracks) = &item.content else {
            panic!()
        };
        let file = downloads.local(&tracks[0]).expect("plays from disk");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "not really audio ".repeat(500)
        );

        podcasts.run(&client, "delete-download", &item).unwrap();
        assert!(downloads.local(&tracks[0]).is_none());
        assert!(!episode().detail.contains("Downloaded"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A real episode downloads; prints where, to play it (`ampli --cli <file>`).
    #[test]
    #[ignore = "needs the internet"]
    fn live_download() {
        let feed = "https://feeds.npr.org/510289/podcast.xml";
        let downloads = Downloads::new(Some(std::env::temp_dir().join("ampli-live-download")));
        let podcasts = Podcasts::new(None, Progress::load(None)).with_downloads(downloads.clone());
        let client = Client::new(None);
        let item = podcasts.open(&client, feed).unwrap().items.remove(0);
        let done = podcasts.run(&client, "download", &item).unwrap();
        let Content::Tracks(tracks) = &item.content else {
            panic!()
        };
        let file = downloads.local(&tracks[0]).unwrap();
        eprintln!("{}\n{}", done.message, file.display());
    }

    #[test]
    fn offline_is_reported() {
        let dir = temp_dir("offline");
        let path = dir.join("podcasts.opml");
        std::fs::write(
            &path,
            write_opml(&[Subscription {
                title: "T".into(),
                feed: "https://x/rss".into(),
            }]),
        )
        .unwrap();
        let client = Client::new(None);
        client.set_online(false);
        let podcasts = Arc::new(Podcasts::new(Some(path), Progress::load(None)));
        assert!(matches!(podcasts.start(&client), Err(NetError::Offline)));
        assert!(matches!(
            podcasts.open(&client, "https://x/rss"),
            Err(NetError::Offline)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
