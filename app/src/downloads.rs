//! Podcast episodes downloaded for listening offline.
//!
//! Kept in the config folder's `podcasts` folder: a folder per podcast, a file per episode,
//! both named by a hash of the feed address and the episode's id. A file being downloaded
//! ends in `.part` until it is complete, so a broken download is never played.

use std::collections::HashSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use ampli_core::{Location, Track};
use ampli_net::{Client, NetError};

use crate::progress::{Progress, episode_of};

#[derive(Debug, Clone)]
pub struct Downloads {
    dir: Option<PathBuf>,
}

/// FNV-1a: a short, stable file name for any text.
fn hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The audio file extension of `url`, for the decoder's benefit.
fn extension(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let ext = path
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    ["mp3", "m4a", "aac", "ogg", "opus", "flac", "wav"]
        .into_iter()
        .find(|known| *known == ext)
        .unwrap_or("mp3")
}

impl Downloads {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Downloads { dir }
    }

    fn folder(&self, feed: &str) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join(hash(feed)))
    }

    /// How an episode is known among the downloads (see [`Downloads::downloaded`]).
    pub fn key(episode: &str) -> String {
        hash(episode)
    }

    /// The keys of a podcast's downloaded episodes, read in one go for a whole list.
    pub fn downloaded(&self, feed: &str) -> HashSet<String> {
        let Some(Ok(files)) = self.folder(feed).map(std::fs::read_dir) else {
            return HashSet::new();
        };
        files
            .flatten()
            .map(|f| f.path())
            .filter(|p| p.extension().is_some_and(|e| e != "part"))
            .filter_map(|p| Some(p.file_stem()?.to_str()?.to_owned()))
            .collect()
    }

    /// The downloaded file of an episode, if there is one.
    pub fn file(&self, feed: &str, episode: &str) -> Option<PathBuf> {
        let stem = hash(episode);
        std::fs::read_dir(self.folder(feed)?)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_stem().and_then(|s| s.to_str()) == Some(&stem)
                    && p.extension().is_some_and(|e| e != "part")
            })
    }

    /// `track` as it should play: from its downloaded file, if it is a downloaded episode.
    pub fn local(&self, track: &Track) -> Option<PathBuf> {
        let (feed, episode) = episode_of(track)?;
        self.file(feed, episode)
    }

    /// Downloads an episode (blocking; run it in the background). Returns the file's size.
    pub fn download(&self, client: &Client, track: &Track) -> Result<u64, NetError> {
        let (feed, episode) =
            episode_of(track).ok_or_else(|| NetError::Parse("not an episode".into()))?;
        let Location::Url(url) = &track.location else {
            return Err(NetError::Parse("already downloaded".into()));
        };
        let folder = self
            .folder(feed)
            .ok_or_else(|| NetError::Parse("no settings folder to download into".into()))?;
        let io_error = |e: io::Error| NetError::Network(format!("cannot save the episode: {e}"));
        std::fs::create_dir_all(&folder).map_err(io_error)?;
        let name = format!("{}.{}", hash(episode), extension(url));
        let part = folder.join(format!("{name}.part"));
        let mut file = std::fs::File::create(&part).map_err(io_error)?;
        let size = client
            .download_to(url, &mut file)
            .and_then(|size| file.flush().map(|()| size).map_err(io_error));
        drop(file);
        let size = size.inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })?;
        std::fs::rename(&part, folder.join(name)).map_err(io_error)?;
        Ok(size)
    }

    /// Deletes an episode's download. Returns whether there was one.
    pub fn delete(&self, feed: &str, episode: &str) -> bool {
        match self.file(feed, episode) {
            Some(file) => std::fs::remove_file(file).is_ok(),
            None => false,
        }
    }

    /// Deletes the downloads of episodes heard to the end, and unfinished `.part` files
    /// (called at start, when none is playing). Returns how many files went.
    pub fn prune(&self, progress: &Progress) -> usize {
        let mut removed = 0;
        for (feed, episode) in progress.played() {
            if self.delete(&feed, &episode) {
                removed += 1;
            }
        }
        if let Some(dir) = &self.dir {
            removed += remove_parts(dir);
        }
        removed
    }
}

fn remove_parts(dir: &Path) -> usize {
    let Ok(folders) = std::fs::read_dir(dir) else {
        return 0;
    };
    folders
        .flatten()
        .filter_map(|f| std::fs::read_dir(f.path()).ok())
        .flat_map(|files| files.flatten())
        .filter(|f| f.path().extension().is_some_and(|e| e == "part"))
        .filter(|f| std::fs::remove_file(f.path()).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ampli_core::Origin;
    use std::io::Read;
    use std::net::TcpListener;
    use std::time::Duration;

    #[test]
    fn names_are_stable_and_extensions_known() {
        assert_eq!(hash("a"), hash("a"));
        assert_ne!(hash("a"), hash("b"));
        assert_eq!(hash(""), "cbf29ce484222325");
        assert_eq!(extension("https://x/e/1.M4A?t=1"), "m4a");
        assert_eq!(extension("https://x/play/episode"), "mp3");
        assert_eq!(extension("https://x/a.php"), "mp3");
    }

    #[test]
    fn episodes_download_play_from_disk_and_go_when_heard() {
        let body = b"ID3 not really audio, but bytes all the same".repeat(1000);
        let len = body.len();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { return };
                let _ = socket.read(&mut [0u8; 2048]);
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(&body);
            }
        });
        let dir = std::env::temp_dir().join(format!("ampli-downloads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let downloads = Downloads::new(Some(dir.clone()));
        let mut track = Track::new(Location::Url(format!("http://{address}/ep/1.mp3?x=1")));
        track.origin = Some(Origin::Podcast {
            feed: "https://feed".into(),
            episode: "ep-1".into(),
        });
        assert_eq!(downloads.local(&track), None);

        let client = Client::new(None);
        assert_eq!(downloads.download(&client, &track).unwrap(), len as u64);
        let file = downloads.local(&track).expect("downloaded");
        assert_eq!(file.extension().unwrap(), "mp3");
        assert_eq!(std::fs::metadata(&file).unwrap().len(), len as u64);

        // A leftover partial download is never taken for the episode, and goes at start.
        std::fs::write(file.with_extension("mp3.part"), b"half").unwrap();
        assert_eq!(downloads.local(&track), Some(file.clone()));

        // Heard to the end: pruned at start, with the leftover.
        let progress = Progress::load(None);
        assert_eq!(downloads.prune(&progress), 1, "only the .part");
        assert_eq!(downloads.local(&track), Some(file));
        progress.listened(
            &track,
            Duration::from_secs(3590),
            Some(Duration::from_secs(3600)),
        );
        assert_eq!(downloads.prune(&progress), 1);
        assert_eq!(downloads.local(&track), None);

        // Offline: nothing is fetched.
        client.set_online(false);
        assert!(matches!(
            downloads.download(&client, &track),
            Err(NetError::Offline)
        ));
        assert!(!downloads.delete("https://feed", "ep-1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
