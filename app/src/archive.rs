//! The Internet Archive's audio: concerts of the Live Music Archive, netlabel releases,
//! audiobooks and old radio, through the Archive's public search and metadata APIs.
//!
//! Search answers come 50 at a time ("More results" lists the next 50) and are cached for
//! ten minutes, an item's file list for a day; nothing is fetched ahead.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::Duration;

use ampli_core::{Location, Origin, Track};
use ampli_net::{Client, NetError, encode_component, url_with_query};
use serde::Deserialize;
use serde_json::Value;

use crate::browser::{About, Command, Content, Done, Item, Listing, Source};

const SERVER: &str = "https://archive.org";
const ROWS: usize = 50;
const SEARCH_AGE: Duration = Duration::from_secs(10 * 60);
const ITEM_AGE: Duration = Duration::from_secs(24 * 3600);

/// Starting points: (title, detail, collection).
const COLLECTIONS: [(&str, &str, &str); 5] = [
    (
        "Live Music Archive",
        "Concerts, recorded and shared with the bands' permission",
        "etree",
    ),
    (
        "Grateful Dead",
        "The band's concerts in the Live Music Archive",
        "GratefulDead",
    ),
    (
        "Netlabels",
        "Albums released free by netlabels",
        "netlabels",
    ),
    (
        "LibriVox audiobooks",
        "Public domain books, read by volunteers",
        "librivoxaudio",
    ),
    (
        "Old time radio",
        "Radio shows of the 1930s to 1960s",
        "oldtimeradio",
    ),
];

pub struct Archive {
    /// The Archive, or a test server.
    server: String,
}

impl Default for Archive {
    fn default() -> Self {
        Archive {
            server: SERVER.into(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SearchAnswer {
    response: SearchResponse,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SearchResponse {
    num_found: usize,
    docs: Vec<Doc>,
}

/// One item found. The Archive gives some fields as a list or a string, as it pleases.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Doc {
    identifier: String,
    title: Value,
    creator: Value,
    date: Value,
    downloads: Option<u64>,
    mediatype: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ItemAnswer {
    metadata: HashMap<String, Value>,
    files: Vec<File>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct File {
    name: String,
    source: String,
    format: String,
    original: Option<String>,
    title: Option<String>,
    creator: Option<String>,
    album: Option<String>,
    length: Option<String>,
}

/// The first text of a field that is a string or a list of them.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.trim().to_owned()).filter(|s| !s.is_empty()),
        Value::Array(list) => list.iter().find_map(text),
        _ => None,
    }
}

/// How much a file format is wanted as a track's audio: FLAC, then Ogg Vorbis, then MP3s.
/// `None` for what isn't audio ampli plays (Shorten, images, checksums...).
fn rank(format: &str) -> Option<u8> {
    match format {
        "Flac" | "24bit Flac" => Some(0),
        "Ogg Vorbis" => Some(1),
        "VBR MP3" => Some(2),
        f if f.ends_with(" MP3") || f == "MP3" => Some(3),
        "WAVE" => Some(4),
        _ => None,
    }
}

/// A length as the Archive writes it: seconds ("323.81") or "MM:SS" / "H:MM:SS".
fn parse_length(s: &str) -> Option<Duration> {
    let s = s.trim();
    if !s.contains(':') {
        let secs: f64 = s.parse().ok()?;
        return (secs.is_finite() && secs > 0.0).then(|| Duration::from_secs_f64(secs));
    }
    let mut total = 0u64;
    for part in s.split(':') {
        total = total * 60 + part.parse::<u64>().ok()?;
    }
    (total > 0).then(|| Duration::from_secs(total))
}

/// Orders names with their numbers by value ("t2" before "t10").
fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let na = a.iter().take_while(|c| c.is_ascii_digit()).count();
                let nb = b.iter().take_while(|c| c.is_ascii_digit()).count();
                let (da, db) = (&a[..na], &b[..nb]);
                let trim = |d: &[u8]| -> usize { d.iter().take_while(|&&c| c == b'0').count() };
                let (da, db) = (&da[trim(da)..], &db[trim(db)..]);
                let order = da.len().cmp(&db.len()).then_with(|| da.cmp(db));
                if order != Ordering::Equal {
                    return order;
                }
                a = &a[na..];
                b = &b[nb..];
            }
            (Some(x), Some(y)) => {
                let order = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a = &a[1..];
                b = &b[1..];
            }
        }
    }
}

/// "1.2M", "530k", "999".
fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}k", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// The item's tracks: one per recorded piece, in the best format there is of it. The Archive
/// keeps each upload (`source` "original") and copies it makes in other formats (with
/// `original` naming the file they come from), so files are grouped by the upload they go
/// back to.
fn tracks(server: &str, id: &str, answer: &ItemAnswer) -> Vec<Track> {
    let by_name: HashMap<&str, &File> = answer.files.iter().map(|f| (f.name.as_str(), f)).collect();
    // The upload a file goes back to (copies of copies too; a broken chain stops).
    let root = |file: &File| -> String {
        let mut name = file.name.as_str();
        for _ in 0..8 {
            match by_name.get(name).and_then(|f| f.original.as_deref()) {
                Some(original) if original != name => name = original,
                _ => break,
            }
        }
        name.to_owned()
    };
    let mut groups: HashMap<String, Vec<&File>> = HashMap::new();
    for file in &answer.files {
        if file.source == "metadata" {
            continue;
        }
        groups.entry(root(file)).or_default().push(file);
    }
    let item_creator = answer.metadata.get("creator").and_then(text);
    let item_title = answer.metadata.get("title").and_then(text);
    let mut found: Vec<(String, Track)> = groups
        .into_iter()
        .filter_map(|(root, files)| {
            let best = files
                .iter()
                .filter_map(|f| Some((rank(&f.format)?, *f)))
                .min_by_key(|(r, _)| *r)?
                .1;
            let pick = |get: fn(&File) -> Option<&String>| {
                files
                    .iter()
                    .find_map(|f| get(f).filter(|s| !s.trim().is_empty()))
                    .cloned()
            };
            let mut track = Track::new(Location::Url(format!(
                "{server}/download/{}/{}",
                encode_component(id),
                best.name
                    .split('/')
                    .map(encode_component)
                    .collect::<Vec<_>>()
                    .join("/")
            )));
            let stem = best.name.rsplit('/').next().unwrap_or(&best.name);
            let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
            track.title = Some(pick(|f| f.title.as_ref()).unwrap_or_else(|| stem.to_owned()));
            track.artist = pick(|f| f.creator.as_ref()).or_else(|| item_creator.clone());
            track.album = pick(|f| f.album.as_ref()).or_else(|| item_title.clone());
            track.duration = files
                .iter()
                .find_map(|f| f.length.as_deref().and_then(parse_length));
            track.origin = Some(Origin::Archive {
                item: id.to_owned(),
            });
            Some((root, track))
        })
        .collect();
    found.sort_by(|(a, _), (b, _)| natural(a, b));
    found.into_iter().map(|(_, t)| t).collect()
}

/// The item's license or rights statement, if it gives one.
fn license(metadata: &HashMap<String, Value>) -> Option<String> {
    metadata
        .get("licenseurl")
        .and_then(text)
        .or_else(|| metadata.get("rights").and_then(text))
        .map(|s| {
            let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
            if s.chars().count() > 200 {
                format!("{}...", s.chars().take(200).collect::<String>())
            } else {
                s
            }
        })
}

impl Archive {
    fn metadata_url(&self, id: &str) -> String {
        format!("{}/metadata/{}", self.server, encode_component(id))
    }

    fn item(&self, client: &Client, id: &str) -> Result<ItemAnswer, NetError> {
        let answer: ItemAnswer = client.get_json(&self.metadata_url(id), Some(ITEM_AGE))?;
        if answer.files.is_empty() && answer.metadata.is_empty() {
            return Err(NetError::Parse(format!("no item called {id}")));
        }
        Ok(answer)
    }

    /// The license of an item seen before, from the cache only (doesn't block on the network).
    pub fn cached_license(client: &Client, id: &str) -> Option<String> {
        let url = Archive::default().metadata_url(id);
        let text = client.cache()?.get(&url, None)?;
        let answer: ItemAnswer = serde_json::from_str(&text).ok()?;
        license(&answer.metadata)
    }

    /// Items matching `query` (the Archive's own query syntax), most downloaded first;
    /// `page` counts from 1. `heading` names the list.
    fn find(
        &self,
        client: &Client,
        query: &str,
        page: usize,
        heading: &str,
    ) -> Result<Listing, NetError> {
        let page_text = page.to_string();
        let rows = ROWS.to_string();
        let url = url_with_query(
            &format!("{}/advancedsearch.php", self.server),
            &[
                ("q", query),
                ("fl[]", "identifier"),
                ("fl[]", "title"),
                ("fl[]", "creator"),
                ("fl[]", "date"),
                ("fl[]", "downloads"),
                ("fl[]", "mediatype"),
                ("sort[]", "downloads desc"),
                ("rows", &rows),
                ("page", &page_text),
                ("output", "json"),
            ],
        );
        let answer: SearchAnswer = client.get_json(&url, Some(SEARCH_AGE))?;
        let found = answer.response.num_found;
        let mut items: Vec<Item> = answer
            .response
            .docs
            .into_iter()
            .filter(|d| !d.identifier.trim().is_empty())
            .map(|doc| {
                let id = doc.identifier.trim();
                // A band's or label's collection lists its own items.
                let collection = text(&doc.mediatype).as_deref() == Some("collection");
                let year = text(&doc.date).map(|d| d.chars().take(4).collect::<String>());
                let detail = [
                    if collection {
                        Some("Collection".to_owned())
                    } else {
                        text(&doc.creator)
                    },
                    year.filter(|_| !collection),
                    doc.downloads.map(|n| format!("{} plays", count(n))),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("  ");
                Item {
                    title: text(&doc.title).unwrap_or_else(|| doc.identifier.clone()),
                    detail,
                    content: Content::Folder(if collection {
                        format!("find:1:collection:({id})")
                    } else {
                        format!("item:{id}")
                    }),
                }
            })
            .collect();
        let shown = (page - 1) * ROWS + items.len();
        if shown < found && !items.is_empty() {
            items.push(Item {
                title: "More results...".into(),
                detail: format!("{} to {} of {found}", shown + 1, (shown + ROWS).min(found)),
                content: Content::Folder(format!("find:{}:{query}", page + 1)),
            });
        }
        let heading = if items.is_empty() {
            format!("Nothing found for {heading}")
        } else if page > 1 {
            format!("{heading} (page {page})")
        } else {
            format!("{heading} ({found} found)")
        };
        Ok(Listing { heading, items })
    }

    fn open_item(&self, client: &Client, id: &str) -> Result<Listing, NetError> {
        let answer = self.item(client, id)?;
        let items: Vec<Item> = tracks(&self.server, id, &answer)
            .into_iter()
            .map(|track| Item {
                title: track.title.clone().unwrap_or_default(),
                detail: [
                    track.artist.clone(),
                    track.duration.map(ampli_core::format_time),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("  "),
                content: Content::Tracks(vec![track]),
            })
            .collect();
        let title = answer
            .metadata
            .get("title")
            .and_then(text)
            .unwrap_or_else(|| id.to_owned());
        let heading = match license(&answer.metadata) {
            _ if items.is_empty() => format!("{title}: no audio ampli can play"),
            Some(license) => format!("{title}  ({license})"),
            None => title,
        };
        Ok(Listing { heading, items })
    }
}

/// The item a line or track belongs to.
fn item_of(item: &Item) -> Option<&str> {
    match &item.content {
        Content::Folder(key) => key.strip_prefix("item:"),
        Content::Tracks(tracks) => match &tracks.first()?.origin {
            Some(Origin::Archive { item }) => Some(item),
            _ => None,
        },
    }
}

impl Source for Archive {
    fn name(&self) -> &str {
        "Archive"
    }

    fn hint(&self) -> &str {
        "Search the Internet Archive"
    }

    fn start(&self, _client: &Client) -> Result<Listing, NetError> {
        Ok(Listing {
            heading: "Internet Archive".into(),
            items: COLLECTIONS
                .iter()
                .map(|(title, detail, collection)| Item {
                    title: (*title).into(),
                    detail: (*detail).into(),
                    content: Content::Folder(format!("find:1:collection:({collection})")),
                })
                .collect(),
        })
    }

    fn search(&self, client: &Client, query: &str) -> Result<Listing, NetError> {
        let query = query.trim();
        if query.is_empty() {
            return self.start(client);
        }
        // Audio only: concerts are their own media type.
        let q = format!("({query}) AND mediatype:(audio OR etree)");
        self.find(client, &q, 1, &format!("\"{query}\""))
    }

    fn open(&self, client: &Client, folder: &str) -> Result<Listing, NetError> {
        if let Some(id) = folder.strip_prefix("item:") {
            return self.open_item(client, id);
        }
        let rest = folder
            .strip_prefix("find:")
            .ok_or_else(|| NetError::Parse(format!("unknown folder {folder}")))?;
        let (page, query) = rest
            .split_once(':')
            .and_then(|(p, q)| Some((p.parse::<usize>().ok()?.max(1), q)))
            .ok_or_else(|| NetError::Parse(format!("unknown folder {folder}")))?;
        let heading = COLLECTIONS
            .iter()
            .find(|(_, _, c)| query == format!("collection:({c})"))
            .map(|(title, _, _)| (*title).to_owned())
            .or_else(|| {
                let c = query.strip_prefix("collection:(")?.strip_suffix(')')?;
                Some(format!("Collection {c}"))
            })
            .unwrap_or_else(|| "Search".to_owned());
        self.find(client, query, page, &heading)
    }

    fn commands(&self, item: &Item) -> Vec<Command> {
        if item_of(item).is_some() {
            vec![Command::new("Open item page", "open-page")]
        } else {
            Vec::new()
        }
    }

    fn run(&self, _client: &Client, command: &str, item: &Item) -> Result<Done, NetError> {
        let id = item_of(item).ok_or_else(|| NetError::Parse("not an Archive item".into()))?;
        if command != "open-page" {
            return Err(NetError::Parse(format!("unknown command {command}")));
        }
        let page = format!("{SERVER}/details/{}", encode_component(id));
        crate::open_externally(&page)
            .map_err(|e| NetError::Network(format!("cannot open {page}: {e}")))?;
        Ok(Done {
            message: format!("Opened {page}"),
            refresh: false,
        })
    }

    /// The item's title, picture and page, for the Discord status.
    fn played(&self, client: &Client, track: &Track) -> Option<About> {
        let Some(Origin::Archive { item }) = &track.origin else {
            return None;
        };
        let answer = self.item(client, item).ok()?;
        let id = encode_component(item);
        Some(About {
            name: answer.metadata.get("title").and_then(text)?,
            image: Some(format!("{SERVER}/services/img/{id}")),
            homepage: Some(format!("{SERVER}/details/{id}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// Answers requests on a local port: the search for paths with "advancedsearch", the
    /// metadata otherwise. Returns the base URL and the requested paths.
    fn serve(search: &'static str, metadata: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&paths);
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { return };
                let mut request = [0u8; 4096];
                let n = socket.read(&mut request).unwrap_or(0);
                let line = String::from_utf8_lossy(&request[..n]);
                let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
                let body = if path.contains("advancedsearch") {
                    search
                } else {
                    metadata
                };
                seen.lock().unwrap().push(path);
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (base, paths)
    }

    const SEARCH: &str = r#"{"response":{"numFound":120,"start":0,"docs":[
        {"identifier":"gd77","title":"Live at Barton Hall","creator":["Grateful Dead","x"],"date":"1977-05-08T00:00:00Z","downloads":1250000},
        {"identifier":"tape2","title":["Second"],"downloads":512},
        {"identifier":"PhishCollection","title":"Phish","creator":"Phish","mediatype":"collection","downloads":9000},
        {"identifier":"  "}
    ]}}"#;

    const ITEM: &str = r#"{"metadata":{"identifier":"gd77","title":"Live at Barton Hall","creator":"Grateful Dead",
        "licenseurl":"http://creativecommons.org/licenses/by-nc-sa/4.0/"},
      "files":[
        {"name":"gd77d02t01.shn","source":"original","format":"Shorten"},
        {"name":"gd77d02t01.flac","source":"derivative","format":"Flac","original":"gd77d02t01.shn"},
        {"name":"gd77d02t01.mp3","source":"derivative","format":"VBR MP3","original":"gd77d02t01.flac","title":"Scarlet Begonias","length":"10:12"},
        {"name":"gd77d01t10.ogg","source":"derivative","format":"Ogg Vorbis","original":"gd77d01t10.wav"},
        {"name":"gd77d01t10.wav","source":"original","format":"WAVE","title":"Morning Dew","length":"612.5"},
        {"name":"gd77d01t02.mp3","source":"original","format":"VBR MP3","title":"Loser","creator":"GD","album":"Cornell"},
        {"name":"gd77d01t02.png","source":"derivative","format":"PNG","original":"gd77d01t02.mp3"},
        {"name":"notes/info sheet.txt","source":"original","format":"Text"},
        {"name":"gd77_files.xml","source":"metadata","format":"Metadata"}
      ]}"#;

    #[test]
    fn searches_list_items_and_pages() {
        let (base, paths) = serve(SEARCH, "{}");
        let archive = Archive { server: base };
        let client = Client::new(None);
        let found = archive.search(&client, "dead 1977").unwrap();
        assert_eq!(found.heading, "\"dead 1977\" (120 found)");
        assert_eq!(found.items.len(), 4, "three items and More results");
        assert_eq!(found.items[0].title, "Live at Barton Hall");
        assert_eq!(found.items[0].detail, "Grateful Dead  1977  1.2M plays");
        assert_eq!(found.items[0].content, Content::Folder("item:gd77".into()));
        assert_eq!(found.items[1].detail, "512 plays");
        assert_eq!(found.items[2].detail, "Collection  9k plays");
        assert_eq!(
            found.items[2].content,
            Content::Folder("find:1:collection:(PhishCollection)".into())
        );
        assert_eq!(
            archive
                .open(&client, "find:1:collection:(PhishCollection)")
                .unwrap()
                .heading,
            "Collection PhishCollection (120 found)"
        );
        assert_eq!(found.items[3].detail, "4 to 53 of 120");
        let path = paths.lock().unwrap()[0].clone();
        assert!(
            path.contains("q=%28dead%201977%29%20AND%20mediatype%3A%28audio%20OR%20etree%29"),
            "{path}"
        );
        assert!(
            path.contains("rows=50") && path.contains("page=1"),
            "{path}"
        );

        // The next page, from the More results line.
        let Content::Folder(more) = &found.items[3].content else {
            panic!()
        };
        let next = archive.open(&client, more).unwrap();
        assert_eq!(next.heading, "Search (page 2)");
        assert!(paths.lock().unwrap()[2].contains("page=2"));

        // A collection opens as its most downloaded items.
        let start = archive.start(&client).unwrap();
        let Content::Folder(lma) = &start.items[0].content else {
            panic!()
        };
        assert_eq!(
            archive.open(&client, lma).unwrap().heading,
            "Live Music Archive (120 found)"
        );
        assert!(paths.lock().unwrap()[3].contains("q=collection%3A%28etree%29"));
    }

    #[test]
    fn items_become_tracks_in_the_best_format() {
        let (base, _) = serve("{}", ITEM);
        let archive = Archive {
            server: base.clone(),
        };
        let client = Client::new(None);
        let listing = archive.open(&client, "item:gd77").unwrap();
        assert_eq!(
            listing.heading,
            "Live at Barton Hall  (http://creativecommons.org/licenses/by-nc-sa/4.0/)"
        );
        let tracks: Vec<&Track> = listing
            .items
            .iter()
            .map(|i| match &i.content {
                Content::Tracks(t) => &t[0],
                Content::Folder(_) => panic!(),
            })
            .collect();
        let shown: Vec<(&str, &str)> = tracks
            .iter()
            .map(|t| {
                let Location::Url(url) = &t.location else {
                    panic!()
                };
                (t.title.as_deref().unwrap(), url.rsplit('/').next().unwrap())
            })
            .collect();
        // Disc 1 before disc 2, track 2 before track 10; FLAC over MP3, Ogg over WAVE; the
        // Shorten upload is played through its FLAC copy, and copies of copies join it.
        assert_eq!(
            shown,
            [
                ("Loser", "gd77d01t02.mp3"),
                ("Morning Dew", "gd77d01t10.ogg"),
                ("Scarlet Begonias", "gd77d02t01.flac"),
            ]
        );
        assert_eq!(tracks[0].artist.as_deref(), Some("GD"));
        assert_eq!(tracks[0].album.as_deref(), Some("Cornell"));
        assert_eq!(tracks[1].artist.as_deref(), Some("Grateful Dead"));
        assert_eq!(tracks[1].album.as_deref(), Some("Live at Barton Hall"));
        assert_eq!(tracks[1].duration, Some(Duration::from_millis(612_500)));
        assert_eq!(tracks[2].duration, Some(Duration::from_secs(612)));
        assert_eq!(
            tracks[2].location,
            Location::Url(format!("{base}/download/gd77/gd77d02t01.flac"))
        );
        assert_eq!(
            tracks[2].origin,
            Some(Origin::Archive {
                item: "gd77".into()
            })
        );
        assert_eq!(listing.items[1].detail, "Grateful Dead  10:12");

        assert_eq!(archive.commands(&listing.items[0])[0].id, "open-page");
        assert_eq!(item_of(&listing.items[0]), Some("gd77"));
    }

    #[test]
    fn helpers() {
        assert_eq!(parse_length("1:02:03"), Some(Duration::from_secs(3723)));
        assert_eq!(parse_length("0"), None);
        assert_eq!(parse_length("x"), None);
        assert_eq!(natural("t2", "t10"), Ordering::Less);
        assert_eq!(natural("d02t01", "d01t10"), Ordering::Greater);
        assert_eq!(natural("a007", "a7"), Ordering::Equal);
        assert_eq!(count(999), "999");
        assert_eq!(count(530_368), "530k");
        assert_eq!(rank("128Kbps MP3"), Some(3));
        assert_eq!(rank("Flac FingerPrint"), None);
        assert_eq!(rank("Shorten"), None);
        let long = HashMap::from([("rights".to_owned(), Value::String("x ".repeat(300)))]);
        assert!(license(&long).unwrap().ends_with("..."));
    }

    /// The real Archive: a search and the Cornell 1977 concert.
    #[test]
    #[ignore = "needs the internet"]
    fn live_archive() {
        let archive = Archive::default();
        let client = Client::new(None);
        let found = archive
            .search(&client, "grateful dead cornell 1977")
            .unwrap();
        eprintln!("{}", found.heading);
        for item in found.items.iter().take(3) {
            eprintln!("  {} | {}", item.title, item.detail);
        }
        for (title, _, collection) in COLLECTIONS {
            let listing = archive
                .open(&client, &format!("find:1:collection:({collection})"))
                .unwrap();
            eprintln!("{title}: {}", listing.heading);
        }
        let item = archive
            .open(&client, "item:gd1977-05-08.shure57.stevenson.29303.flac16")
            .unwrap();
        eprintln!("{} ({} tracks)", item.heading, item.items.len());
        for line in item.items.iter().take(4) {
            let Content::Tracks(t) = &line.content else {
                panic!()
            };
            eprintln!("  {} | {} | {:?}", line.title, line.detail, t[0].location);
        }
    }
}
