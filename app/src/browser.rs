//! The model behind the browser window: the online sources, their result lists, and the
//! requests running in the background.
//!
//! Each source is a tab with its own stack of lists (a search result, then a folder opened
//! from it, ...). Requests run on [`Jobs`] threads; [`Browser::poll`] collects the answers
//! once per frame, so the UI never waits on the network.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use ampli_core::{Location, Track};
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

/// Something a source can do with one of its items, offered in the item's right-click menu
/// (e.g. "Add to favorites").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub label: String,
    /// Passed back to [`Source::run`].
    pub id: String,
}

impl Command {
    pub fn new(label: impl Into<String>, id: impl Into<String>) -> Self {
        Command {
            label: label.into(),
            id: id.into(),
        }
    }
}

/// The result of a [`Command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// Shown in the status line.
    pub message: String,
    /// The shown list changed (e.g. a favorite was removed): load it again.
    pub refresh: bool,
}

/// An online service the browser can show. Methods other than [`Source::name`],
/// [`Source::hint`] and [`Source::commands`] run on background threads and may block.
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
    /// Commands for an item's right-click menu. Called on the UI thread: must not block.
    fn commands(&self, _item: &Item) -> Vec<Command> {
        Vec::new()
    }
    /// Carries out a command from [`Source::commands`].
    fn run(&self, _client: &Client, command: &str, _item: &Item) -> Result<Done, NetError> {
        Err(NetError::Parse(format!("unknown command {command}")))
    }
    /// A track started playing; sources recognize their own by its origin (e.g. to count a
    /// station's listeners), and may tell more about it.
    fn played(&self, _client: &Client, _track: &Track) -> Option<About> {
        None
    }
}

/// What a source knows about a track of its own beyond the playlist entry: a station's name,
/// logo and website, shown with the Discord status.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct About {
    pub name: String,
    /// An https image address.
    pub image: Option<String>,
    pub homepage: Option<String>,
}

/// What the browser asks the playlist to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Add these and play the first.
    Play(Vec<Track>),
    /// Append these.
    Add(Vec<Track>),
}

/// How a list was made, so it can be made again.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Query {
    Start,
    Search(String),
    Open(String),
}

impl Query {
    fn run(&self, source: &dyn Source, client: &Client) -> Result<Listing, NetError> {
        match self {
            Query::Start => source.start(client),
            Query::Search(q) => source.search(client, q),
            Query::Open(key) => source.open(client, key),
        }
    }
}

/// What a finished request is for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    /// Replaces the tab's lists (a start page or search).
    Replace(Query),
    /// An opened folder, shown on top of the current list.
    Push(Query),
    /// The shown list, loaded again.
    Refresh,
    /// A folder's tracks, for "play" or "add".
    Resolve { play: bool },
    /// A command's result.
    Command,
}

enum Reply {
    List(Listing),
    Done(Done),
}

struct Tab {
    source: Arc<dyn Source>,
    /// Lists from the first (start page or search) to the folder shown now, with how each
    /// was made.
    stack: Vec<(Query, Listing)>,
    /// The request whose answer the tab waits for; answers to older ones are dropped.
    pending: Option<JobId>,
    status: String,
    /// The start page was requested.
    started: bool,
}

type Answer = (usize, Purpose, Result<Reply, NetError>);

pub struct Browser {
    client: Client,
    tabs: Vec<Tab>,
    active: usize,
    jobs: Jobs<Answer>,
    /// Folders being resolved and commands running: their answers count even if the tab
    /// has moved on.
    background: HashSet<JobId>,
    /// Bumped whenever the shown list changes.
    revision: u64,
    rows: Option<(u64, Rc<[BrowserRow]>)>,
    names: Rc<[String]>,
    /// What the sources told about the track that started last, by its location.
    about: Option<(Location, About)>,
    about_sender: Sender<(Location, About)>,
    about_answers: Receiver<(Location, About)>,
}

impl Browser {
    pub fn new(client: Client, sources: Vec<Arc<dyn Source>>) -> Self {
        let names = sources.iter().map(|s| s.name().to_owned()).collect();
        let (about_sender, about_answers) = mpsc::channel();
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
            background: HashSet::new(),
            revision: 0,
            rows: None,
            names,
            about: None,
            about_sender,
            about_answers,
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
            self.request(active, Purpose::Replace(Query::Start), "Loading...");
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
        let query = query.trim();
        let active = self.active;
        if query.is_empty() {
            self.request(active, Purpose::Replace(Query::Start), "Loading...");
        } else {
            let query = Query::Search(query.to_owned());
            self.request(active, Purpose::Replace(query), "Searching...");
        }
    }

    /// Opens a folder row, or plays a playable one.
    pub fn open(&mut self, row: usize) -> Option<Outcome> {
        match &self.item(row)?.content {
            Content::Tracks(tracks) => Some(Outcome::Play(tracks.clone())),
            Content::Folder(key) => {
                let query = Query::Open(key.clone());
                let active = self.active;
                self.request(active, Purpose::Push(query), "Opening...");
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
            let purpose = Purpose::Resolve {
                play: play_folders && i == 0,
            };
            self.background(purpose, move |source, client| {
                source.open(client, &key).map(Reply::List)
            });
        }
        if tracks.is_empty() {
            None
        } else if play {
            Some(Outcome::Play(tracks))
        } else {
            Some(Outcome::Add(tracks))
        }
    }

    /// Commands for the right-click menu of the selected rows (one row only).
    pub fn commands(&self, rows: &[usize]) -> Vec<Command> {
        match rows {
            [row] => self
                .item(*row)
                .map(|item| self.tabs[self.active].source.commands(item))
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Runs a command on a row, in the background.
    pub fn command(&mut self, row: usize, command: &str) {
        let Some(item) = self.item(row).cloned() else {
            return;
        };
        let command = command.to_owned();
        self.background(Purpose::Command, move |source, client| {
            source.run(client, &command, &item).map(Reply::Done)
        });
    }

    /// Tells the sources a track started playing (in the background; errors are ignored).
    pub fn played(&self, track: &Track) {
        if track.origin.is_none() || self.tabs.is_empty() {
            return;
        }
        let sources: Vec<Arc<dyn Source>> =
            self.tabs.iter().map(|t| Arc::clone(&t.source)).collect();
        let (client, track) = (self.client.clone(), track.clone());
        let about = self.about_sender.clone();
        std::thread::spawn(move || {
            for source in sources {
                if let Some(answer) = source.played(&client, &track) {
                    let _ = about.send((track.location.clone(), answer));
                }
            }
        });
    }

    /// The shown tab's source name, e.g. "Podcasts".
    pub fn active_source(&self) -> Option<&str> {
        self.tabs.get(self.active).map(|t| t.source.name())
    }

    /// Loads the shown list again (its contents changed outside the browser), with `status`
    /// in the status line.
    pub fn refresh(&mut self, status: &str) {
        self.request(self.active, Purpose::Refresh, status);
    }

    /// What the sources told about `track`, if it is the one that started last.
    pub fn about(&self, track: &Track) -> Option<&About> {
        self.about
            .as_ref()
            .filter(|(location, _)| *location == track.location)
            .map(|(_, about)| about)
    }

    /// Back to the list before the last opened folder.
    pub fn back(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if tab.stack.len() > 1 {
            tab.stack.pop();
            tab.pending = None;
            tab.status = status_for(tab.stack.last().map(|(_, l)| l));
            self.revision += 1;
        }
    }

    /// Collects finished requests. Returns what resolved folders asked for.
    pub fn poll(&mut self) -> Vec<Outcome> {
        while let Ok(about) = self.about_answers.try_recv() {
            self.about = Some(about);
        }
        let mut outcomes = Vec::new();
        for (id, (index, purpose, result)) in self.jobs.poll() {
            if self.background.remove(&id) {
                if let Some(outcome) = self.finish_background(index, purpose, result) {
                    outcomes.push(outcome);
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
                Ok(Reply::List(listing)) => {
                    // A refresh keeps the message of the command that caused it.
                    if purpose != Purpose::Refresh {
                        tab.status = status_for(Some(&listing));
                    }
                    match purpose {
                        Purpose::Push(query) => tab.stack.push((query, listing)),
                        Purpose::Replace(query) => tab.stack = vec![(query, listing)],
                        Purpose::Refresh => match tab.stack.last_mut() {
                            Some(top) => top.1 = listing,
                            None => tab.stack.push((Query::Start, listing)),
                        },
                        Purpose::Resolve { .. } | Purpose::Command => {}
                    }
                }
                Ok(Reply::Done(_)) => {}
                Err(e) => tab.status = e.to_string(),
            }
            if index == self.active {
                self.revision += 1;
            }
        }
        outcomes
    }

    fn finish_background(
        &mut self,
        index: usize,
        purpose: Purpose,
        result: Result<Reply, NetError>,
    ) -> Option<Outcome> {
        let tab = self.tabs.get_mut(index)?;
        match (purpose, result) {
            (Purpose::Resolve { play }, Ok(Reply::List(listing))) => {
                let tracks: Vec<Track> = listing
                    .items
                    .into_iter()
                    .filter_map(|item| match item.content {
                        Content::Tracks(t) => Some(t),
                        Content::Folder(_) => None,
                    })
                    .flatten()
                    .collect();
                if tracks.is_empty() {
                    None
                } else if play {
                    Some(Outcome::Play(tracks))
                } else {
                    Some(Outcome::Add(tracks))
                }
            }
            (Purpose::Command, Ok(Reply::Done(done))) => {
                tab.status = done.message.clone();
                if done.refresh {
                    self.request(index, Purpose::Refresh, &done.message);
                }
                None
            }
            (_, Err(e)) => {
                tab.status = e.to_string();
                None
            }
            _ => None,
        }
    }

    /// What the browser window shows.
    pub fn view(&mut self) -> BrowserView {
        let Some(tab) = self.tabs.get(self.active) else {
            return BrowserView::default();
        };
        let listing = tab.stack.last().map(|(_, l)| l);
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
            busy: tab.pending.is_some() || !self.background.is_empty(),
            status: tab.status.clone(),
            hint: tab.source.hint().to_owned(),
            can_go_back: tab.stack.len() > 1,
        }
    }

    fn item(&self, row: usize) -> Option<&Item> {
        self.tabs.get(self.active)?.stack.last()?.1.items.get(row)
    }

    /// Starts a list request for tab `index`, replacing any it was waiting for. A refresh
    /// loads the tab's top list again.
    fn request(&mut self, index: usize, purpose: Purpose, status: &str) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let query = match &purpose {
            Purpose::Replace(q) | Purpose::Push(q) => q.clone(),
            Purpose::Refresh => tab.stack.last().map_or(Query::Start, |(q, _)| q.clone()),
            Purpose::Resolve { .. } | Purpose::Command => return,
        };
        let source = Arc::clone(&tab.source);
        let client = self.client.clone();
        let id = self.jobs.spawn(move || {
            let result = query.run(source.as_ref(), &client).map(Reply::List);
            (index, purpose, result)
        });
        tab.pending = Some(id);
        tab.status = status.to_owned();
    }

    /// Starts work for the active tab whose answer is kept even if the tab moves on.
    fn background(
        &mut self,
        purpose: Purpose,
        work: impl FnOnce(&dyn Source, &Client) -> Result<Reply, NetError> + Send + 'static,
    ) {
        let index = self.active;
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let source = Arc::clone(&tab.source);
        let client = self.client.clone();
        let id = self
            .jobs
            .spawn(move || (index, purpose, work(source.as_ref(), &client)));
        self.background.insert(id);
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    static PLAYED: AtomicUsize = AtomicUsize::new(0);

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
        fn commands(&self, item: &Item) -> Vec<Command> {
            vec![Command::new(format!("Like {}", item.title), "like")]
        }
        fn run(&self, _client: &Client, command: &str, item: &Item) -> Result<Done, NetError> {
            Ok(Done {
                message: format!("{command}d {}", item.title),
                refresh: true,
            })
        }
        fn played(&self, _client: &Client, track: &Track) -> Option<About> {
            track.origin.as_ref()?;
            PLAYED.fetch_add(1, Ordering::SeqCst);
            Some(About {
                name: "Fake FM".into(),
                ..About::default()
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

    #[test]
    fn commands_run_and_refresh_the_list() {
        let mut b = browser();
        b.shown();
        settle(&mut b);
        assert_eq!(b.commands(&[0]), vec![Command::new("Like one", "like")]);
        assert!(b.commands(&[0, 1]).is_empty(), "one row at a time");
        let before = b.view().revision;
        b.command(0, "like");
        settle(&mut b);
        let view = b.view();
        assert_ne!(view.revision, before, "the list was loaded again");
        assert_eq!(view.heading, "Start");
        assert_eq!(view.status, "liked one", "the message outlives the refresh");
    }

    #[test]
    fn played_reaches_the_sources_for_service_tracks_only() {
        let mut b = browser();
        let before = PLAYED.load(Ordering::SeqCst);
        b.played(&track("plain"));
        let mut radio = track("radio");
        radio.origin = Some(ampli_core::Origin::Radio {
            station: "x".into(),
        });
        b.played(&radio);
        let deadline = Instant::now() + Duration::from_secs(5);
        // Two tabs, both fake: each is told once.
        while PLAYED.load(Ordering::SeqCst) < before + 2 {
            assert!(Instant::now() < deadline, "played was never called");
            std::thread::sleep(Duration::from_millis(2));
        }
        // What they told is kept for that track.
        while b.about(&radio).is_none() {
            assert!(Instant::now() < deadline, "no answer");
            b.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(b.about(&radio).unwrap().name, "Fake FM");
        assert_eq!(b.about(&track("plain")), None);
    }
}
