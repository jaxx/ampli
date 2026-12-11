//! The model behind the browser window: the online sources, their result lists, and the
//! requests running in the background.
//!
//! Each source is a tab with its own stack of lists (a search result, then a folder opened
//! from it, ...). Requests run on [`Jobs`] threads; [`Browser::poll`] collects the answers
//! once per frame, so the UI never waits on the network.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use ampli_core::Track;
use ampli_net::{Client, JobId, Jobs, NetError};
use ampli_ui::{BrowserRow, BrowserView};

/// One line of a result list: something to play, or a folder to open.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub title: String,
    /// Shown dimmed on the right, e.g. "128k MP3 - Germany".
    pub detail: String,
    pub content: Content,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "built by the online sources, the first arrives in phase 7.1"
    )
)]
pub enum Content {
    /// Ready to play.
    Tracks(Vec<Track>),
    /// Listed by [`Source::open`] with this key (a feed address, an item id).
    Folder(String),
}

/// A result list.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Listing {
    /// What the list shows, e.g. "Top stations" or "Search: jazz".
    pub heading: String,
    pub items: Vec<Item>,
}

/// An online service the browser can show. Methods run on background threads and may block.
pub trait Source: Send + Sync {
    /// The tab's name.
    fn name(&self) -> &str;
    /// Shown in the empty search field.
    fn hint(&self) -> &str;
    /// The list shown before any search.
    fn start(&self, client: &Client) -> Result<Listing, NetError>;
    fn search(&self, client: &Client, query: &str) -> Result<Listing, NetError>;
    /// Lists a folder from one of this source's lists.
    fn open(&self, client: &Client, folder: &str) -> Result<Listing, NetError>;
}

/// What the browser asks the playlist to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Add these and play the first.
    Play(Vec<Track>),
    /// Append these.
    Add(Vec<Track>),
}

/// What a finished request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// Replaces the tab's lists (a start page or search).
    Replace,
    /// An opened folder, shown on top of the current list.
    Push,
    /// A folder's tracks, for "play" or "add".
    Resolve { play: bool },
}

struct Tab {
    source: Arc<dyn Source>,
    /// Lists from the first (start page or search) to the folder shown now.
    stack: Vec<Listing>,
    /// The request whose answer the tab waits for; answers to older ones are dropped.
    pending: Option<JobId>,
    status: String,
    /// The start page was requested.
    started: bool,
}

type Answer = (usize, Purpose, Result<Listing, NetError>);

pub struct Browser {
    client: Client,
    tabs: Vec<Tab>,
    active: usize,
    jobs: Jobs<Answer>,
    /// Folders being resolved for play/add: their answers are kept even if the tab moves on.
    resolving: HashSet<JobId>,
    /// Bumped whenever the shown list changes.
    revision: u64,
    rows: Option<(u64, Rc<[BrowserRow]>)>,
    names: Rc<[String]>,
}

impl Browser {
    pub fn new(client: Client, sources: Vec<Arc<dyn Source>>) -> Self {
        let names = sources.iter().map(|s| s.name().to_owned()).collect();
        Browser {
            client,
            tabs: sources
                .into_iter()
                .map(|source| Tab {
                    source,
                    stack: Vec::new(),
                    pending: None,
                    status: String::new(),
                    started: false,
                })
                .collect(),
            active: 0,
            jobs: Jobs::new(),
            resolving: HashSet::new(),
            revision: 0,
            rows: None,
            names,
        }
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Loads the active tab's start page, the first time the tab is seen.
    pub fn shown(&mut self) {
        let active = self.active;
        if let Some(tab) = self.tabs.get_mut(active)
            && !tab.started
        {
            tab.started = true;
            self.request(active, Purpose::Replace, "Loading...", |source, client| {
                source.start(client)
            });
        }
    }

    /// Shows another tab.
    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() && index != self.active {
            self.active = index;
            self.revision += 1;
            self.shown();
        }
    }

    /// Searches the active tab; an empty query shows its start page again.
    pub fn search(&mut self, query: &str) {
        let query = query.trim().to_owned();
        let active = self.active;
        if query.is_empty() {
            self.request(active, Purpose::Replace, "Loading...", |source, client| {
                source.start(client)
            });
        } else {
            self.request(
                active,
                Purpose::Replace,
                "Searching...",
                move |source, client| source.search(client, &query),
            );
        }
    }

    /// Opens a folder row, or plays a playable one.
    pub fn open(&mut self, row: usize) -> Option<Outcome> {
        match &self.item(row)?.content {
            Content::Tracks(tracks) => Some(Outcome::Play(tracks.clone())),
            Content::Folder(key) => {
                let key = key.clone();
                let active = self.active;
                self.request(
                    active,
                    Purpose::Push,
                    "Opening...",
                    move |source, client| source.open(client, &key),
                );
                None
            }
        }
    }

    /// Plays (`play`) or queues the rows' tracks. Folders among them are listed first, in
    /// the background; their tracks follow when the answer arrives.
    pub fn take(&mut self, rows: &[usize], play: bool) -> Option<Outcome> {
        let mut tracks = Vec::new();
        let mut folders = Vec::new();
        for &row in rows {
            match self.item(row).map(|i| &i.content) {
                Some(Content::Tracks(t)) => tracks.extend(t.iter().cloned()),
                Some(Content::Folder(key)) => folders.push(key.clone()),
                None => {}
            }
        }
        // Folders follow the ready tracks; only the first batch starts playback.
        let play_folders = play && tracks.is_empty();
        for (i, key) in folders.into_iter().enumerate() {
            let source = Arc::clone(&self.tabs[self.active].source);
            let client = self.client.clone();
            let tab = self.active;
            let purpose = Purpose::Resolve {
                play: play_folders && i == 0,
            };
            let id = self
                .jobs
                .spawn(move || (tab, purpose, source.open(&client, &key)));
            self.resolving.insert(id);
        }
        if tracks.is_empty() {
            None
        } else if play {
            Some(Outcome::Play(tracks))
        } else {
            Some(Outcome::Add(tracks))
        }
    }

    /// Back to the list before the last opened folder.
    pub fn back(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if tab.stack.len() > 1 {
            tab.stack.pop();
            tab.pending = None;
            tab.status = status_for(tab.stack.last());
            self.revision += 1;
        }
    }

    /// Collects finished requests. Returns what resolved folders asked for.
    pub fn poll(&mut self) -> Vec<Outcome> {
        let mut outcomes = Vec::new();
        for (id, (index, purpose, result)) in self.jobs.poll() {
            if let Purpose::Resolve { play } = purpose {
                self.resolving.remove(&id);
                match result {
                    Ok(listing) => {
                        let tracks: Vec<Track> = listing
                            .items
                            .into_iter()
                            .filter_map(|item| match item.content {
                                Content::Tracks(t) => Some(t),
                                Content::Folder(_) => None,
                            })
                            .flatten()
                            .collect();
                        if !tracks.is_empty() {
                            outcomes.push(if play {
                                Outcome::Play(tracks)
                            } else {
                                Outcome::Add(tracks)
                            });
                        }
                    }
                    Err(e) => self.tabs[index].status = e.to_string(),
                }
                continue;
            }
            let Some(tab) = self.tabs.get_mut(index) else {
                continue;
            };
            if tab.pending != Some(id) {
                continue;
            }
            tab.pending = None;
            match result {
                Ok(listing) => {
                    tab.status = status_for(Some(&listing));
                    match purpose {
                        Purpose::Push => tab.stack.push(listing),
                        _ => tab.stack = vec![listing],
                    }
                }
                Err(e) => tab.status = e.to_string(),
            }
            if index == self.active {
                self.revision += 1;
            }
        }
        outcomes
    }

    /// What the browser window shows.
    pub fn view(&mut self) -> BrowserView {
        let Some(tab) = self.tabs.get(self.active) else {
            return BrowserView::default();
        };
        let listing = tab.stack.last();
        let rows = match &self.rows {
            Some((revision, rows)) if *revision == self.revision => Rc::clone(rows),
            _ => {
                let rows: Rc<[BrowserRow]> = listing
                    .map(|l| {
                        l.items
                            .iter()
                            .map(|item| BrowserRow {
                                title: item.title.clone(),
                                detail: item.detail.clone(),
                                folder: matches!(item.content, Content::Folder(_)),
                            })
                            .collect()
                    })
                    .unwrap_or_else(|| Rc::from(Vec::new()));
                self.rows = Some((self.revision, Rc::clone(&rows)));
                rows
            }
        };
        BrowserView {
            sources: Rc::clone(&self.names),
            source: self.active,
            heading: listing.map(|l| l.heading.clone()).unwrap_or_default(),
            rows,
            revision: self.revision,
            busy: tab.pending.is_some() || !self.resolving.is_empty(),
            status: tab.status.clone(),
            hint: tab.source.hint().to_owned(),
            can_go_back: tab.stack.len() > 1,
        }
    }

    fn item(&self, row: usize) -> Option<&Item> {
        self.tabs.get(self.active)?.stack.last()?.items.get(row)
    }

    /// Starts a request for tab `index`, replacing any it was waiting for.
    fn request(
        &mut self,
        index: usize,
        purpose: Purpose,
        status: &str,
        work: impl FnOnce(&dyn Source, &Client) -> Result<Listing, NetError> + Send + 'static,
    ) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let source = Arc::clone(&tab.source);
        let client = self.client.clone();
        let id = self
            .jobs
            .spawn(move || (index, purpose, work(source.as_ref(), &client)));
        tab.pending = Some(id);
        tab.status = status.to_owned();
    }
}

fn status_for(listing: Option<&Listing>) -> String {
    match listing.map_or(0, |l| l.items.len()) {
        0 => "Nothing found".into(),
        1 => "1 result".into(),
        n => format!("{n} results"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ampli_core::Location;
    use std::time::{Duration, Instant};

    /// A source with made-up content: two stations and a folder of two episodes.
    struct Fake;

    fn track(name: &str) -> Track {
        let mut t = Track::new(Location::Url(format!("https://example.com/{name}")));
        t.title = Some(name.into());
        t
    }

    fn playable(name: &str) -> Item {
        Item {
            title: name.into(),
            detail: "128k".into(),
            content: Content::Tracks(vec![track(name)]),
        }
    }

    impl Source for Fake {
        fn name(&self) -> &str {
            "Fake"
        }
        fn hint(&self) -> &str {
            "Anything"
        }
        fn start(&self, _client: &Client) -> Result<Listing, NetError> {
            Ok(Listing {
                heading: "Start".into(),
                items: vec![
                    playable("one"),
                    playable("two"),
                    Item {
                        title: "Show".into(),
                        detail: String::new(),
                        content: Content::Folder("show".into()),
                    },
                ],
            })
        }
        fn search(&self, _client: &Client, query: &str) -> Result<Listing, NetError> {
            if query == "fail" {
                return Err(NetError::Status(503));
            }
            Ok(Listing {
                heading: format!("Search: {query}"),
                items: vec![playable(query)],
            })
        }
        fn open(&self, _client: &Client, folder: &str) -> Result<Listing, NetError> {
            Ok(Listing {
                heading: folder.into(),
                items: vec![playable("ep1"), playable("ep2")],
            })
        }
    }

    fn browser() -> Browser {
        Browser::new(Client::new(None), vec![Arc::new(Fake), Arc::new(Fake)])
    }

    /// Polls until the browser is idle; returns the outcomes collected.
    fn settle(b: &mut Browser) -> Vec<Outcome> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut outcomes = Vec::new();
        loop {
            outcomes.extend(b.poll());
            if !b.view().busy {
                return outcomes;
            }
            assert!(Instant::now() < deadline, "the browser never settled");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn start_page_search_and_errors() {
        let mut b = browser();
        assert!(
            b.view().rows.is_empty(),
            "nothing is fetched before the window shows"
        );
        b.shown();
        assert!(b.view().busy);
        settle(&mut b);
        let view = b.view();
        assert_eq!(view.heading, "Start");
        assert_eq!(view.rows.len(), 3);
        assert!(view.rows[2].folder);
        assert_eq!(view.status, "3 results");

        b.search("jazz");
        settle(&mut b);
        assert_eq!(b.view().heading, "Search: jazz");
        assert_eq!(b.view().status, "1 result");

        b.search("fail");
        settle(&mut b);
        let view = b.view();
        assert_eq!(view.heading, "Search: jazz", "the old list stays");
        assert!(view.status.contains("503"), "{}", view.status);
    }

    #[test]
    fn folders_open_and_go_back() {
        let mut b = browser();
        b.shown();
        settle(&mut b);
        let before = b.view().revision;
        assert_eq!(b.open(2), None);
        settle(&mut b);
        let view = b.view();
        assert_eq!(view.heading, "show");
        assert!(view.can_go_back);
        assert_ne!(view.revision, before);
        assert_eq!(
            b.open(0),
            Some(Outcome::Play(vec![track("ep1")])),
            "a playable row plays"
        );
        b.back();
        assert_eq!(b.view().heading, "Start");
        assert!(!b.view().can_go_back);
    }

    #[test]
    fn play_and_add_resolve_folders() {
        let mut b = browser();
        b.shown();
        settle(&mut b);
        assert_eq!(
            b.take(&[0, 1], false),
            Some(Outcome::Add(vec![track("one"), track("two")]))
        );
        // A folder alone: its episodes arrive later and play.
        assert_eq!(b.take(&[2], true), None);
        assert_eq!(
            settle(&mut b),
            vec![Outcome::Play(vec![track("ep1"), track("ep2")])]
        );
        // Ready tracks play now; the folder's are queued behind them.
        assert_eq!(
            b.take(&[0, 2], true),
            Some(Outcome::Play(vec![track("one")]))
        );
        assert_eq!(
            settle(&mut b),
            vec![Outcome::Add(vec![track("ep1"), track("ep2")])]
        );
    }

    #[test]
    fn tabs_keep_their_own_lists() {
        let mut b = browser();
        b.shown();
        settle(&mut b);
        b.search("first");
        settle(&mut b);
        b.select(1);
        settle(&mut b);
        assert_eq!(b.view().source, 1);
        assert_eq!(b.view().heading, "Start");
        b.select(0);
        assert_eq!(b.view().heading, "Search: first");
    }

    #[test]
    fn a_newer_request_wins() {
        let mut b = browser();
        b.search("old");
        b.search("new");
        settle(&mut b);
        assert_eq!(b.view().heading, "Search: new");
    }

    #[test]
    fn offline_shows_the_reason() {
        let client = Client::new(None);
        client.set_online(false);
        struct Online;
        impl Source for Online {
            fn name(&self) -> &str {
                "Online"
            }
            fn hint(&self) -> &str {
                ""
            }
            fn start(&self, client: &Client) -> Result<Listing, NetError> {
                client.get_text("http://127.0.0.1:9/", None)?;
                Ok(Listing::default())
            }
            fn search(&self, client: &Client, _q: &str) -> Result<Listing, NetError> {
                self.start(client)
            }
            fn open(&self, client: &Client, _f: &str) -> Result<Listing, NetError> {
                self.start(client)
            }
        }
        let mut b = Browser::new(client, vec![Arc::new(Online)]);
        b.shown();
        settle(&mut b);
        assert_eq!(b.view().status, NetError::Offline.to_string());
    }

    #[test]
    fn no_sources_is_an_empty_view() {
        let mut b = Browser::new(Client::new(None), Vec::new());
        b.shown();
        b.search("x");
        assert_eq!(b.open(0), None);
        assert_eq!(b.view(), BrowserView::default());
    }
}
