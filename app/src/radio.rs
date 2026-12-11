//! The "Radio" tab: the open Radio Browser directory (radio-browser.info), plus favorite
//! stations kept in the config folder.
//!
//! The directory runs on several community servers. The list of them comes from
//! `all.api.radio-browser.info/json/servers` (the documented way for clients that cannot do
//! reverse DNS lookups); requests go to one at random and move on to the next when a server
//! is down. Following the directory's etiquette, ampli identifies itself in the User-Agent
//! and reports a "click" each time a station starts playing.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ampli_core::{Location, Origin, Track, parse_m3u, write_m3u};
use ampli_net::{Client, NetError, encode_component, url_with_query};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

use crate::browser::{About, Command, Content, Done, Item, Listing, Source};
use crate::settings::write_atomically;

const SERVER_LIST: &str = "https://all.api.radio-browser.info/json/servers";
/// Used when the server list cannot be fetched. The directory asks clients not to rely on
/// one fixed server, so these only stand in for the list.
const FALLBACK_SERVERS: [&str; 2] = ["de1.api.radio-browser.info", "nl1.api.radio-browser.info"];
/// Stations per list.
const LIMIT: &str = "300";
const SEARCH_LIMIT: usize = 200;

const DAY: Duration = Duration::from_secs(24 * 3600);
const STATIONS_MAX_AGE: Duration = Duration::from_secs(30 * 60);
const SEARCH_MAX_AGE: Duration = Duration::from_secs(10 * 60);

/// Folders of the start page: key, title.
const START: [(&str, &str); 7] = [
    ("top:votes", "Top voted"),
    ("top:clicks", "Most played today"),
    ("top:trend", "Trending"),
    ("top:changed", "Recently added or changed"),
    ("genres", "Genres"),
    ("countries", "Countries"),
    ("languages", "Languages"),
];

pub struct RadioBrowser {
    /// Base URLs of the directory's servers, the one to try first at the front. Empty until
    /// first needed.
    servers: Mutex<Vec<String>>,
    favorites: Mutex<Vec<Track>>,
    /// Where favorites are kept, if there is a config folder.
    favorites_path: Option<PathBuf>,
}

/// A station as the directory describes it. Numbers sometimes arrive as strings.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Station {
    stationuuid: String,
    name: String,
    url: String,
    favicon: String,
    homepage: String,
    url_resolved: String,
    countrycode: String,
    codec: String,
    #[serde(deserialize_with = "number")]
    bitrate: u64,
    #[serde(deserialize_with = "number")]
    hls: u64,
    #[serde(deserialize_with = "number")]
    votes: u64,
}

/// A genre, country or language with its number of stations.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Category {
    name: String,
    /// Countries only: the two-letter code.
    iso_3166_1: Option<String>,
    #[serde(deserialize_with = "number")]
    stationcount: u64,
}

#[derive(Debug, Deserialize)]
struct Server {
    name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct VoteAnswer {
    ok: bool,
    message: String,
}

/// Accepts a JSON number, a numeric string, or null (0).
fn number<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f.max(0.0) as u64))
            .unwrap_or(0),
        serde_json::Value::String(s) => s.trim().parse().unwrap_or(0),
        serde_json::Value::Bool(b) => u64::from(b),
        _ => 0,
    })
}

impl Station {
    /// The station as a browser line, or `None` if ampli cannot play it (no address, or
    /// HLS, which the stream player does not support).
    fn item(&self) -> Option<Item> {
        let name = self.name.trim();
        let url = [&self.url_resolved, &self.url]
            .into_iter()
            .map(|u| u.trim())
            .find(|u| u.starts_with("http://") || u.starts_with("https://"))?;
        if name.is_empty() || self.hls != 0 {
            return None;
        }
        let mut track = Track::new(Location::Url(url.to_owned()));
        track.title = Some(name.to_owned());
        track.origin = Some(Origin::Radio {
            station: self.stationuuid.clone(),
        });
        Some(Item {
            title: name.to_owned(),
            detail: self.detail(),
            content: Content::Tracks(vec![track]),
        })
    }

    /// The station's name, logo and website, for the Discord status. Discord shows images
    /// from https addresses only, and not icons in the .ico or .svg formats.
    fn about(&self) -> About {
        let https = |s: &str| {
            let s = s.trim();
            s.starts_with("https://").then(|| s.to_owned())
        };
        let image = https(&self.favicon).filter(|url| {
            let path = url
                .split(['?', '#'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            !path.ends_with(".ico") && !path.ends_with(".svg")
        });
        let homepage = self.homepage.trim();
        About {
            name: self.name.trim().to_owned(),
            image,
            homepage: (homepage.starts_with("http://") || homepage.starts_with("https://"))
                .then(|| homepage.to_owned()),
        }
    }

    /// "128k MP3 - DE"
    fn detail(&self) -> String {
        let codec = self.codec.trim();
        let codec = if codec.eq_ignore_ascii_case("unknown") {
            ""
        } else {
            codec
        };
        let format = match (self.bitrate, codec) {
            (0, c) => c.to_uppercase(),
            (b, "") => format!("{b}k"),
            (b, c) => format!("{b}k {}", c.to_uppercase()),
        };
        [format, self.countrycode.trim().to_uppercase()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" - ")
    }
}

/// The stations as browser lines, in the given order. The directory has many stations
/// listed more than once under different ids; only the first of each is kept (the lists
/// come best first). Two entries are the same station if they play the same address
/// (http or https), or have the same name in the same country.
fn stations_listing(heading: impl Into<String>, stations: &[Station]) -> Listing {
    let mut seen = std::collections::HashSet::new();
    let items = stations
        .iter()
        .filter_map(|station| Some((station, station.item()?)))
        .filter(|(station, item)| {
            let address = station_track(item).and_then(|t| match &t.location {
                Location::Url(url) => Some(url.split_once("://").map_or(url.as_str(), |(_, a)| a)),
                Location::File(_) => None,
            });
            let address = address
                .unwrap_or_default()
                .trim_end_matches('/')
                .to_lowercase();
            let name = item
                .title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            let country = station.countrycode.trim().to_uppercase();
            // A copy matches either key; both are recorded either way.
            let new_address = seen.insert(format!("url {address}"));
            let new_name = seen.insert(format!("name {country} {name}"));
            new_address && new_name
        })
        .map(|(_, item)| item)
        .collect();
    Listing {
        heading: heading.into(),
        items,
    }
}

fn plural(n: u64) -> String {
    if n == 1 {
        "1 station".into()
    } else {
        format!("{n} stations")
    }
}

/// Stations in a category, most voted first.
fn category_query() -> [(&'static str, &'static str); 4] {
    [
        ("order", "votes"),
        ("reverse", "true"),
        ("limit", LIMIT),
        ("hidebroken", "true"),
    ]
}

/// Categories, biggest first.
fn categories_query() -> [(&'static str, &'static str); 4] {
    [
        ("order", "stationcount"),
        ("reverse", "true"),
        ("limit", LIMIT),
        ("hidebroken", "true"),
    ]
}

impl RadioBrowser {
    /// Loads favorites from `favorites_path` if it exists.
    pub fn new(favorites_path: Option<PathBuf>) -> Self {
        let favorites = favorites_path
            .as_deref()
            .and_then(|p| std::fs::read(p).ok())
            .map(|bytes| {
                let text = ampli_core::decode_text(&bytes);
                parse_m3u(&text, std::path::Path::new("."))
            })
            .unwrap_or_default();
        RadioBrowser {
            servers: Mutex::new(Vec::new()),
            favorites: Mutex::new(favorites),
            favorites_path,
        }
    }

    /// Uses these base URLs instead of discovering the servers (tests).
    #[cfg(test)]
    fn with_servers(servers: Vec<String>) -> Self {
        let radio = RadioBrowser::new(None);
        *radio.servers.lock().unwrap() = servers;
        radio
    }

    /// The servers to try, in order. Discovered on first use.
    fn servers(&self, client: &Client) -> Result<Vec<String>, NetError> {
        let known = lock(&self.servers).clone();
        if !known.is_empty() {
            return Ok(known);
        }
        let names: Vec<String> = match client.get_json::<Vec<Server>>(SERVER_LIST, Some(DAY)) {
            Ok(list) => list.into_iter().map(|s| s.name).collect(),
            Err(NetError::Offline) => return Err(NetError::Offline),
            Err(e) => {
                eprintln!("Radio Browser server list unavailable ({e}); using known servers");
                Vec::new()
            }
        };
        let mut servers: Vec<String> = Vec::new();
        let names: Vec<&str> = if names.is_empty() {
            FALLBACK_SERVERS.to_vec()
        } else {
            names.iter().map(String::as_str).collect()
        };
        for name in names {
            let name = name.trim().trim_end_matches('.');
            let url = format!("https://{name}");
            if !name.is_empty() && !servers.contains(&url) {
                servers.push(url);
            }
        }
        if servers.is_empty() {
            servers = FALLBACK_SERVERS
                .iter()
                .map(|n| format!("https://{n}"))
                .collect();
        }
        // Spread clients over the servers, as the directory asks.
        let start = (seed() % servers.len() as u64) as usize;
        servers.rotate_left(start);
        *lock(&self.servers) = servers.clone();
        Ok(servers)
    }

    /// Fetches `path` (with its query) from the first server that answers. A server that is
    /// down moves to the back of the list.
    fn get<T: DeserializeOwned>(
        &self,
        client: &Client,
        path: &str,
        max_age: Option<Duration>,
    ) -> Result<T, NetError> {
        let servers = self.servers(client)?;
        let mut last = NetError::Network("no Radio Browser server is reachable".into());
        for server in servers {
            match client.get_json(&format!("{server}{path}"), max_age) {
                Ok(value) => return Ok(value),
                Err(e @ (NetError::Network(_) | NetError::Status(500..))) => {
                    let mut known = lock(&self.servers);
                    if let Some(i) = known.iter().position(|s| *s == server) {
                        let down = known.remove(i);
                        known.push(down);
                    }
                    last = e;
                }
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }

    fn stations(
        &self,
        client: &Client,
        path: &str,
        query: &[(&str, &str)],
        max_age: Duration,
    ) -> Result<Vec<Station>, NetError> {
        self.get(client, &url_with_query(path, query), Some(max_age))
    }

    fn categories(
        &self,
        client: &Client,
        path: &str,
        heading: &str,
        key: impl Fn(&Category) -> Option<String>,
    ) -> Result<Listing, NetError> {
        let list: Vec<Category> = self.get(
            client,
            &url_with_query(path, &categories_query()),
            Some(DAY),
        )?;
        let items = list
            .iter()
            .filter(|c| !c.name.trim().is_empty() && c.stationcount > 0)
            .filter_map(|c| {
                Some(Item {
                    title: c.name.trim().to_owned(),
                    detail: plural(c.stationcount),
                    content: Content::Folder(key(c)?),
                })
            })
            .collect();
        Ok(Listing {
            heading: heading.into(),
            items,
        })
    }

    fn favorites_listing(&self) -> Listing {
        let items = lock(&self.favorites)
            .iter()
            .map(|track| Item {
                title: track.display_title(),
                detail: String::new(),
                content: Content::Tracks(vec![track.clone()]),
            })
            .collect();
        Listing {
            heading: "Favorites".into(),
            items,
        }
    }

    fn is_favorite(&self, station: &str) -> bool {
        lock(&self.favorites)
            .iter()
            .any(|t| station_of(t) == Some(station))
    }

    fn save_favorites(&self) -> Result<(), NetError> {
        let Some(path) = &self.favorites_path else {
            return Ok(());
        };
        let text = write_m3u(lock(&self.favorites).iter());
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        write_atomically(path, text.as_bytes())
            .map_err(|e| NetError::Network(format!("cannot save favorites: {e}")))
    }
}

/// The directory's id of a station track.
fn station_of(track: &Track) -> Option<&str> {
    match &track.origin {
        Some(Origin::Radio { station }) if !station.is_empty() => Some(station),
        _ => None,
    }
}

/// The station track of an item, if it is one.
fn station_track(item: &Item) -> Option<&Track> {
    match &item.content {
        Content::Tracks(tracks) => tracks.first().filter(|t| station_of(t).is_some()),
        Content::Folder(_) => None,
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos().into())
}

impl Source for RadioBrowser {
    fn name(&self) -> &str {
        "Radio"
    }

    fn hint(&self) -> &str {
        "Station name or genre"
    }

    /// Folders only, so it shows at once and works offline (favorites).
    fn start(&self, _client: &Client) -> Result<Listing, NetError> {
        let favorites = lock(&self.favorites).len() as u64;
        let mut items = vec![Item {
            title: "Favorites".into(),
            detail: plural(favorites),
            content: Content::Folder("favorites".into()),
        }];
        items.extend(START.iter().map(|&(key, title)| Item {
            title: title.into(),
            detail: String::new(),
            content: Content::Folder(key.into()),
        }));
        Ok(Listing {
            heading: "Radio Browser".into(),
            items,
        })
    }

    /// Stations whose name or genre contains the query, most voted first.
    fn search(&self, client: &Client, query: &str) -> Result<Listing, NetError> {
        let limit = SEARCH_LIMIT.to_string();
        let common = [
            ("order", "votes"),
            ("reverse", "true"),
            ("limit", limit.as_str()),
            ("hidebroken", "true"),
        ];
        let by = |field: &str| {
            let mut q = vec![(field, query)];
            q.extend(common);
            self.stations(client, "/json/stations/search", &q, SEARCH_MAX_AGE)
        };
        let mut stations = by("name")?;
        // A failed genre search still leaves the name matches.
        if let Ok(tagged) = by("tag") {
            for station in tagged {
                if !stations
                    .iter()
                    .any(|s| s.stationuuid == station.stationuuid)
                {
                    stations.push(station);
                }
            }
        }
        stations.sort_by_key(|s| std::cmp::Reverse(s.votes));
        stations.truncate(SEARCH_LIMIT);
        Ok(stations_listing(format!("Search: {query}"), &stations))
    }

    fn open(&self, client: &Client, folder: &str) -> Result<Listing, NetError> {
        let hide = [("hidebroken", "true")];
        let (kind, value) = folder.split_once(':').unwrap_or((folder, ""));
        let encoded = encode_component(value);
        match (kind, value) {
            ("favorites", _) => Ok(self.favorites_listing()),
            ("top", "votes") => Ok(stations_listing(
                "Top voted",
                &self.stations(
                    client,
                    "/json/stations/topvote/100",
                    &hide,
                    STATIONS_MAX_AGE,
                )?,
            )),
            ("top", "clicks") => Ok(stations_listing(
                "Most played today",
                &self.stations(
                    client,
                    "/json/stations/topclick/100",
                    &hide,
                    STATIONS_MAX_AGE,
                )?,
            )),
            ("top", "trend") => {
                let query = [
                    ("order", "clicktrend"),
                    ("reverse", "true"),
                    ("limit", "100"),
                    ("hidebroken", "true"),
                ];
                Ok(stations_listing(
                    "Trending",
                    &self.stations(client, "/json/stations/search", &query, STATIONS_MAX_AGE)?,
                ))
            }
            ("top", "changed") => Ok(stations_listing(
                "Recently added or changed",
                &self.stations(
                    client,
                    "/json/stations/lastchange/100",
                    &hide,
                    STATIONS_MAX_AGE,
                )?,
            )),
            ("genres", _) => self.categories(client, "/json/tags", "Genres", |c| {
                Some(format!("genre:{}", c.name.trim()))
            }),
            ("countries", _) => {
                self.categories(client, "/json/countries", "Countries", |c| {
                    match c.iso_3166_1.as_deref().map(str::trim) {
                        Some(code) if !code.is_empty() => Some(format!("country:{code}")),
                        _ => Some(format!("countryname:{}", c.name.trim())),
                    }
                })
            }
            ("languages", _) => self.categories(client, "/json/languages", "Languages", |c| {
                Some(format!("language:{}", c.name.trim()))
            }),
            ("genre", tag) => Ok(stations_listing(
                format!("Genre: {tag}"),
                &self.stations(
                    client,
                    &format!("/json/stations/bytagexact/{encoded}"),
                    &category_query(),
                    STATIONS_MAX_AGE,
                )?,
            )),
            ("country", code) => Ok(stations_listing(
                format!("Country: {code}"),
                &self.stations(
                    client,
                    &format!("/json/stations/bycountrycodeexact/{encoded}"),
                    &category_query(),
                    STATIONS_MAX_AGE,
                )?,
            )),
            ("countryname", name) => Ok(stations_listing(
                format!("Country: {name}"),
                &self.stations(
                    client,
                    &format!("/json/stations/bycountryexact/{encoded}"),
                    &category_query(),
                    STATIONS_MAX_AGE,
                )?,
            )),
            ("language", language) => Ok(stations_listing(
                format!("Language: {language}"),
                &self.stations(
                    client,
                    &format!("/json/stations/bylanguageexact/{encoded}"),
                    &category_query(),
                    STATIONS_MAX_AGE,
                )?,
            )),
            _ => Err(NetError::Parse(format!("unknown folder {folder}"))),
        }
    }

    fn commands(&self, item: &Item) -> Vec<Command> {
        let Some(station) = station_track(item).and_then(station_of) else {
            return Vec::new();
        };
        let favorite = if self.is_favorite(station) {
            Command::new("Remove from favorites", "favorite:remove")
        } else {
            Command::new("Add to favorites", "favorite:add")
        };
        vec![favorite, Command::new("Vote for this station", "vote")]
    }

    fn run(&self, client: &Client, command: &str, item: &Item) -> Result<Done, NetError> {
        let track = station_track(item)
            .ok_or_else(|| NetError::Parse("not a station".into()))?
            .clone();
        let station = station_of(&track).unwrap_or_default().to_owned();
        let name = track.display_title();
        match command {
            "favorite:add" => {
                {
                    let mut favorites = lock(&self.favorites);
                    if !favorites.iter().any(|t| station_of(t) == Some(&station)) {
                        favorites.push(track);
                    }
                }
                self.save_favorites()?;
                Ok(Done {
                    message: format!("Added {name} to favorites"),
                    refresh: false,
                })
            }
            "favorite:remove" => {
                lock(&self.favorites).retain(|t| station_of(t) != Some(&station));
                self.save_favorites()?;
                Ok(Done {
                    message: format!("Removed {name} from favorites"),
                    refresh: true,
                })
            }
            "vote" => {
                let path = format!("/json/vote/{}", encode_component(&station));
                let answer: VoteAnswer = self.get(client, &path, None)?;
                let message = if answer.ok {
                    format!("Voted for {name}")
                } else if answer.message.is_empty() {
                    "The vote was not counted".into()
                } else {
                    // E.g. one vote per station every 10 minutes.
                    answer.message
                };
                Ok(Done {
                    message,
                    refresh: false,
                })
            }
            other => Err(NetError::Parse(format!("unknown command {other}"))),
        }
    }

    /// Counts a listener for the directory's "most played" lists, and looks up the station's
    /// name, logo and website.
    fn played(&self, client: &Client, track: &Track) -> Option<About> {
        let station = encode_component(station_of(track)?);
        let _ = self.get::<serde_json::Value>(client, &format!("/json/url/{station}"), None);
        let path = format!("/json/stations/byuuid/{station}");
        let found: Vec<Station> = self.get(client, &path, Some(DAY)).ok()?;
        found.first().map(Station::about)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    const STATIONS: &str = r#"[
        {"stationuuid":"a1","name":" Jazz FM ","url":"http://x/jazz.pls","favicon":"https://x/jazz.png?v=2","homepage":"https://jazz.example","url_resolved":"https://x/jazz",
         "countrycode":"gb","codec":"MP3","bitrate":128,"hls":0,"votes":"42","lastcheckok":1},
        {"stationuuid":"b2","name":"HLS Only","url":"https://x/live.m3u8","url_resolved":"https://x/live.m3u8",
         "codec":"AAC","bitrate":64,"hls":1,"votes":10},
        {"stationuuid":"c3","name":"No Codec","url":"http://x/c","url_resolved":"",
         "countrycode":"","codec":"UNKNOWN","bitrate":0,"hls":0,"votes":null},
        {"stationuuid":"d4","name":"","url":"http://x/d","hls":0}
    ]"#;

    #[test]
    fn stations_become_playable_items() {
        let stations: Vec<Station> = serde_json::from_str(STATIONS).unwrap();
        assert_eq!(stations[0].votes, 42, "numbers may come as strings");
        let listing = stations_listing("Test", &stations);
        assert_eq!(
            listing.items.len(),
            2,
            "HLS and nameless stations are left out"
        );
        let jazz = &listing.items[0];
        assert_eq!(jazz.title, "Jazz FM");
        assert_eq!(jazz.detail, "128k MP3 - GB");
        let track = station_track(jazz).unwrap();
        assert_eq!(track.location, Location::Url("https://x/jazz".into()));
        assert_eq!(station_of(track), Some("a1"));
        assert_eq!(
            listing.items[1].detail, "",
            "unknown codec, no bitrate or country"
        );
        let Content::Tracks(t) = &listing.items[1].content else {
            panic!("playable");
        };
        assert_eq!(t[0].location, Location::Url("http://x/c".into()));
    }

    #[test]
    fn copies_of_a_station_are_listed_once() {
        let stations: Vec<Station> = serde_json::from_str(
            r#"[
            {"stationuuid":"1","name":"Sky Plus","url":"https://a/SKYPLUS","countrycode":"EE","votes":983},
            {"stationuuid":"2","name":"Sky Plus","url":"https://b/SKYPLUS","countrycode":"EE","votes":145},
            {"stationuuid":"3","name":"Vikerraadio","url":"http://e/viker.mp3","countrycode":"EE"},
            {"stationuuid":"4","name":"VIKERRAADIO ","url":"http://e/korge.mp3","countrycode":"EE"},
            {"stationuuid":"5","name":"Viker (Opus)","url":"https://e/viker.mp3/","countrycode":"EE"},
            {"stationuuid":"6","name":"Sky Plus","url":"https://c/sky","countrycode":"LV"}
        ]"#,
        )
        .unwrap();
        let listing = stations_listing("Test", &stations);
        let ids: Vec<&str> = listing
            .items
            .iter()
            .map(|i| station_of(station_track(i).unwrap()).unwrap())
            .collect();
        // Same name and country, or the same address: the first is kept. Another
        // country's station of the same name stays.
        assert_eq!(ids, ["1", "3", "6"]);
    }

    #[test]
    fn categories_accept_string_counts() {
        let list: Vec<Category> = serde_json::from_str(
            r#"[{"name":"Austria","iso_3166_1":"AT","stationcount":"361"},{"name":"jazz","stationcount":12}]"#,
        )
        .unwrap();
        assert_eq!(list[0].stationcount, 361);
        assert_eq!(list[0].iso_3166_1.as_deref(), Some("AT"));
        assert_eq!(list[1].iso_3166_1, None);
    }

    /// Answers every request on a local port with `body`; returns the base URL and a
    /// counter of the paths requested.
    fn serve(body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&paths);
        std::thread::spawn(move || {
            for mut socket in listener.incoming().flatten() {
                let mut request = [0u8; 4096];
                let n = socket.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).into_owned();
                let path = request.split(' ').nth(1).unwrap_or("").to_owned();
                seen.lock().unwrap().push(path);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes());
            }
        });
        (base, paths)
    }

    fn dead_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    }

    #[test]
    fn a_dead_server_is_skipped_and_moved_back() {
        let (live, paths) = serve(STATIONS);
        let dead = dead_server();
        let radio = RadioBrowser::with_servers(vec![dead.clone(), live.clone()]);
        let client = Client::new(None);
        let listing = radio.open(&client, "top:votes").unwrap();
        assert_eq!(listing.items.len(), 2);
        assert_eq!(*lock(&radio.servers), vec![live, dead]);
        assert_eq!(
            paths.lock().unwrap().as_slice(),
            ["/json/stations/topvote/100?hidebroken=true"]
        );
    }

    #[test]
    fn search_merges_name_and_genre_matches() {
        let (live, paths) = serve(STATIONS);
        let radio = RadioBrowser::with_servers(vec![live]);
        let listing = radio.search(&Client::new(None), "jazz fm").unwrap();
        assert_eq!(listing.heading, "Search: jazz fm");
        assert_eq!(
            listing.items.len(),
            2,
            "duplicates from both searches merge"
        );
        let paths = paths.lock().unwrap();
        assert!(paths[0].starts_with("/json/stations/search?name=jazz%20fm&order=votes"));
        assert!(paths[1].starts_with("/json/stations/search?tag=jazz%20fm&order=votes"));
    }

    #[test]
    fn folders_map_to_endpoints() {
        let (live, paths) = serve("[]");
        let radio = RadioBrowser::with_servers(vec![live]);
        let client = Client::new(None);
        for folder in ["genre:rock & roll", "country:EE", "language:estonian"] {
            radio.open(&client, folder).unwrap();
        }
        let paths = paths.lock().unwrap();
        assert!(paths[0].starts_with("/json/stations/bytagexact/rock%20%26%20roll?order=votes"));
        assert!(paths[1].starts_with("/json/stations/bycountrycodeexact/EE?"));
        assert!(paths[2].starts_with("/json/stations/bylanguageexact/estonian?"));
        assert!(radio.open(&client, "nonsense").is_err());
    }

    #[test]
    fn favorites_are_kept_between_runs() {
        let dir = std::env::temp_dir().join(format!("ampli-radio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("radio-favorites.m3u8");
        let stations: Vec<Station> = serde_json::from_str(STATIONS).unwrap();
        let jazz = stations[0].item().unwrap();
        let client = Client::new(None);

        let radio = RadioBrowser::new(Some(path.clone()));
        assert_eq!(radio.commands(&jazz)[0].id, "favorite:add");
        let done = radio.run(&client, "favorite:add", &jazz).unwrap();
        assert_eq!(done.message, "Added Jazz FM to favorites");
        radio.run(&client, "favorite:add", &jazz).unwrap();

        let again = RadioBrowser::new(Some(path.clone()));
        let favorites = again.open(&client, "favorites").unwrap();
        assert_eq!(favorites.items.len(), 1, "added once");
        assert_eq!(
            favorites.items[0],
            Item {
                detail: String::new(),
                ..jazz.clone()
            }
        );
        assert_eq!(again.commands(&jazz)[0].id, "favorite:remove");
        assert_eq!(again.start(&client).unwrap().items[0].detail, "1 station");
        let done = again.run(&client, "favorite:remove", &jazz).unwrap();
        assert!(done.refresh);
        assert!(
            RadioBrowser::new(Some(path))
                .favorites_listing()
                .items
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn playing_a_station_counts_a_click_and_tells_about_it() {
        let (live, paths) = serve(STATIONS);
        let radio = RadioBrowser::with_servers(vec![live]);
        let client = Client::new(None);
        let mut plain = Track::new(Location::Url("http://x/".into()));
        assert_eq!(radio.played(&client, &plain), None);
        plain.origin = Some(Origin::Radio {
            station: "a1".into(),
        });
        let about = radio.played(&client, &plain).unwrap();
        assert_eq!(
            paths.lock().unwrap().as_slice(),
            ["/json/url/a1", "/json/stations/byuuid/a1"]
        );
        assert_eq!(
            about,
            About {
                name: "Jazz FM".into(),
                image: Some("https://x/jazz.png?v=2".into()),
                homepage: Some("https://jazz.example".into()),
            }
        );

        // Discord shows only https images, and not .ico or .svg ones.
        let mut station = Station::default();
        for (favicon, shown) in [
            ("http://x/a.png", false),
            ("https://x/favicon.ICO", false),
            ("https://x/a.svg?x=1", false),
            ("https://x/a.webp", true),
        ] {
            station.favicon = favicon.into();
            assert_eq!(station.about().image.is_some(), shown, "{favicon}");
        }
    }

    #[test]
    fn offline_is_reported_without_requests() {
        let radio = RadioBrowser::new(None);
        let client = Client::new(None);
        client.set_online(false);
        assert_eq!(
            radio.open(&client, "top:votes").unwrap_err(),
            NetError::Offline
        );
        assert!(lock(&radio.servers).is_empty(), "nothing was discovered");
        // The start page and favorites need no network.
        assert_eq!(radio.start(&client).unwrap().items.len(), 8);
        assert!(radio.open(&client, "favorites").is_ok());
    }

    /// Talks to the real directory. Run by hand: `cargo test -p ampli live_directory -- --ignored`.
    #[test]
    #[ignore = "needs the internet"]
    fn live_directory() {
        let radio = RadioBrowser::new(None);
        let client = Client::new(None);
        let top = radio.open(&client, "top:votes").unwrap();
        assert!(top.items.len() > 50, "{} top stations", top.items.len());
        println!("top: {} - {}", top.items[0].title, top.items[0].detail);
        let jazz = radio.search(&client, "jazz").unwrap();
        assert!(!jazz.items.is_empty());
        println!(
            "jazz: {} results, first {}",
            jazz.items.len(),
            jazz.items[0].title
        );
        for (folder, sub) in [("genres", 0), ("countries", 0), ("languages", 0)] {
            let list = radio.open(&client, folder).unwrap();
            let Content::Folder(key) = &list.items[sub].content else {
                panic!("{folder} lists folders");
            };
            let stations = radio.open(&client, key).unwrap();
            println!(
                "{folder}: {} entries; {} has {} playable stations",
                list.items.len(),
                list.items[sub].title,
                stations.items.len()
            );
            assert!(!stations.items.is_empty());
        }
        println!("servers: {:?}", lock(&radio.servers));
    }
}
