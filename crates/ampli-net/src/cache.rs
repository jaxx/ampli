//! A small on-disk cache of response bodies, so browsing back and forth or restarting ampli
//! does not repeat requests, and a service that is down can still show what it last returned.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Cached bodies, one file per URL, in a folder of their own. Freshness comes from the file's
/// modification time.
#[derive(Debug, Clone)]
pub struct Cache {
    dir: PathBuf,
}

/// Marks the start of a cache file, before the URL it belongs to.
const MAGIC: &str = "ampli-cache 1\n";

impl Cache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Cache { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, url: &str) -> PathBuf {
        self.dir
            .join(format!("{:016x}.cache", fnv1a(url.as_bytes())))
    }

    /// The body stored for `url`, if it is younger than `max_age` (any age with `None`).
    pub fn get(&self, url: &str, max_age: Option<Duration>) -> Option<String> {
        let path = self.path(url);
        if let Some(max_age) = max_age {
            let modified = fs::metadata(&path).and_then(|m| m.modified()).ok()?;
            let age = SystemTime::now()
                .duration_since(modified)
                .unwrap_or_default();
            if age > max_age {
                return None;
            }
        }
        let text = fs::read_to_string(&path).ok()?;
        let rest = text.strip_prefix(MAGIC)?;
        let (stored_url, body) = rest.split_once('\n')?;
        // Two URLs with the same hash: the file belongs to the other one.
        (stored_url == url).then(|| body.to_owned())
    }

    /// Stores a body. Failures are ignored: the cache is only an optimization.
    pub fn put(&self, url: &str, body: &str) {
        if url.contains('\n') || fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let path = self.path(url);
        let tmp = path.with_extension("tmp");
        let content = format!("{MAGIC}{url}\n{body}");
        if fs::write(&tmp, content).is_ok() && fs::rename(&tmp, &path).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    }

    /// Deletes entries older than `max_age`. Returns how many were removed.
    pub fn prune(&self, max_age: Duration) -> usize {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return 0;
        };
        let now = SystemTime::now();
        let mut removed = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let ours = path.extension().is_some_and(|e| e == "cache" || e == "tmp");
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| now.duration_since(t).unwrap_or_default() > max_age);
            if ours && old && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        removed
    }
}

/// FNV-1a, 64 bit: a stable hash for file names (std's hasher may change between releases).
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ampli-net-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn stores_and_expires() {
        let dir = temp_dir("cache");
        let cache = Cache::new(&dir);
        assert_eq!(cache.get("https://a/1", None), None);
        cache.put("https://a/1", "body\nwith lines");
        assert_eq!(
            cache
                .get("https://a/1", Some(Duration::from_secs(60)))
                .as_deref(),
            Some("body\nwith lines")
        );
        assert_eq!(cache.get("https://a/2", None), None);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(cache.get("https://a/1", Some(Duration::ZERO)), None);
        assert!(
            cache.get("https://a/1", None).is_some(),
            "stale is still there"
        );
        assert_eq!(cache.prune(Duration::ZERO), 1);
        assert_eq!(cache.get("https://a/1", None), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_for_another_url_is_not_used() {
        let dir = temp_dir("collision");
        let cache = Cache::new(&dir);
        cache.put("https://a/1", "one");
        // Simulate a hash collision: the file for /2 holds /1's entry.
        fs::rename(cache.path("https://a/1"), cache.path("https://a/2")).unwrap();
        assert_eq!(cache.get("https://a/2", None), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_is_stable() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
