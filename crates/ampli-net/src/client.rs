//! The shared HTTP client: one agent configuration, the response cache and the online switch.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::de::DeserializeOwned;

use crate::cache::Cache;

/// Largest response body read into memory (podcast feeds can be several megabytes).
const BODY_LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NetError {
    #[error("online services are switched off (see Preferences)")]
    Offline,
    #[error("the server answered with status {0}")]
    Status(u16),
    #[error("{0}")]
    Network(String),
    #[error("unexpected answer from the server: {0}")]
    Parse(String),
}

/// An HTTP agent with ampli's settings: rustls with the ring provider, the ampli
/// `User-Agent`, and connect/response timeouts (no total timeout, so streams can run).
///
/// ring is used rather than rustls' preferred aws-lc-rs, which needs extra build tools (CMake,
/// NASM) on some platforms. ring lacks only the post-quantum key exchange, which ampli's
/// requests don't need, hence the allowed deprecation.
#[allow(deprecated)]
pub fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .user_agent(crate::USER_AGENT)
        .build()
        .new_agent()
}

/// The client every online service uses. Cheap to clone; clones share the cache and the
/// online switch, so they can be handed to background jobs.
#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    cache: Option<Cache>,
    online: Arc<AtomicBool>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("cache", &self.cache)
            .field("online", &self.is_online())
            .finish_non_exhaustive()
    }
}

impl Client {
    /// A client that caches responses in `cache`, if given.
    pub fn new(cache: Option<Cache>) -> Self {
        Client {
            agent: agent(),
            cache,
            online: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn is_online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }

    /// Switches all online services on or off. While off, every request fails with
    /// [`NetError::Offline`] without touching the network.
    pub fn set_online(&self, online: bool) {
        self.online.store(online, Ordering::Relaxed);
    }

    pub fn cache(&self) -> Option<&Cache> {
        self.cache.as_ref()
    }

    /// Fetches `url` as text.
    ///
    /// With `max_age`, a cached answer younger than that is used instead of a request, and a
    /// successful answer is cached. If the request fails because the network or server is
    /// down, an older cached answer is returned instead of the error. Without `max_age` the
    /// cache is not involved.
    pub fn get_text(&self, url: &str, max_age: Option<Duration>) -> Result<String, NetError> {
        self.get_parsed(url, max_age, |text| Ok(text.to_owned()))
    }

    /// Fetches and parses a JSON answer, with caching as for [`Client::get_text`]. Answers
    /// that do not parse are not cached.
    pub fn get_json<T: DeserializeOwned>(
        &self,
        url: &str,
        max_age: Option<Duration>,
    ) -> Result<T, NetError> {
        self.get_parsed(url, max_age, |text| {
            serde_json::from_str(text).map_err(|e| NetError::Parse(e.to_string()))
        })
    }

    /// Fetches `url` and turns the body into `T` with `parse`; only bodies that parse are
    /// cached.
    pub fn get_parsed<T>(
        &self,
        url: &str,
        max_age: Option<Duration>,
        parse: impl Fn(&str) -> Result<T, NetError>,
    ) -> Result<T, NetError> {
        if !self.is_online() {
            return Err(NetError::Offline);
        }
        let cache = self.cache.as_ref().filter(|_| max_age.is_some());
        if let Some(cache) = cache
            && let Some(text) = cache.get(url, max_age)
            && let Ok(value) = parse(&text)
        {
            return Ok(value);
        }
        match self.fetch(url) {
            Ok(text) => {
                let value = parse(&text)?;
                if let Some(cache) = cache {
                    cache.put(url, &text);
                }
                Ok(value)
            }
            Err(NetError::Network(error)) => cache
                .and_then(|c| c.get(url, None))
                .and_then(|text| parse(&text).ok())
                .ok_or(NetError::Network(error)),
            Err(e) => Err(e),
        }
    }

    /// Copies the body of `url`, of any size, into `out` (e.g. a podcast episode to keep).
    /// Not cached. Returns the number of bytes copied.
    pub fn download_to(&self, url: &str, out: &mut impl std::io::Write) -> Result<u64, NetError> {
        if !self.is_online() {
            return Err(NetError::Offline);
        }
        let response = self.agent.get(url).call().map_err(error)?;
        let mut body = response
            .into_body()
            .into_with_config()
            .limit(u64::MAX)
            .reader();
        std::io::copy(&mut body, out).map_err(|e| NetError::Network(e.to_string()))
    }

    fn fetch(&self, url: &str) -> Result<String, NetError> {
        let mut response = self.agent.get(url).call().map_err(error)?;
        response
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_string()
            .map_err(error)
    }
}

fn error(e: ureq::Error) -> NetError {
    match e {
        ureq::Error::StatusCode(code) => NetError::Status(code),
        other => NetError::Network(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    /// Serves the given responses, one per connection, then stops listening.
    fn serve(responses: Vec<(&'static str, &'static str)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for (status, body) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = [0u8; 2048];
                let n = socket.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..n]).to_ascii_lowercase();
                assert!(request.contains("user-agent: ampli/"), "{request}");
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes());
            }
        });
        format!("http://{address}")
    }

    fn temp_cache(name: &str) -> Cache {
        let dir = std::env::temp_dir().join(format!("ampli-client-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Cache::new(dir)
    }

    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Station {
        name: String,
    }

    #[test]
    fn json_is_fetched_then_served_from_the_cache() {
        let base = serve(vec![("200 OK", r#"[{"name":"Test FM","extra":1}]"#)]);
        let cache = temp_cache("json");
        let client = Client::new(Some(cache.clone()));
        let url = format!("{base}/stations");
        let hour = Some(Duration::from_secs(3600));
        let first: Vec<Station> = client.get_json(&url, hour).unwrap();
        assert_eq!(
            first,
            vec![Station {
                name: "Test FM".into()
            }]
        );
        // The server is gone now: the second answer must come from the cache.
        let second: Vec<Station> = client.get_json(&url, hour).unwrap();
        assert_eq!(first, second);
        let _ = std::fs::remove_dir_all(cache.dir());
    }

    #[test]
    fn errors_are_reported_and_bad_answers_not_cached() {
        let base = serve(vec![("404 Not Found", "{}"), ("200 OK", "not json")]);
        let cache = temp_cache("errors");
        let client = Client::new(Some(cache.clone()));
        let hour = Some(Duration::from_secs(3600));
        let missing = client.get_text(&format!("{base}/missing"), hour);
        assert_eq!(missing, Err(NetError::Status(404)));
        let url = format!("{base}/bad");
        let bad: Result<Vec<Station>, _> = client.get_json(&url, hour);
        assert!(matches!(bad, Err(NetError::Parse(_))), "{bad:?}");
        assert_eq!(cache.get(&url, None), None);
        let _ = std::fs::remove_dir_all(cache.dir());
    }

    #[test]
    fn a_stale_answer_stands_in_when_the_server_is_down() {
        let cache = temp_cache("stale");
        // Nothing listens on this port once the listener is dropped.
        let url = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}/list", listener.local_addr().unwrap())
        };
        cache.put(&url, "old answer");
        let client = Client::new(Some(cache.clone()));
        let text = client.get_text(&url, Some(Duration::ZERO)).unwrap();
        assert_eq!(text, "old answer");
        let _ = std::fs::remove_dir_all(cache.dir());
    }

    #[test]
    fn offline_makes_no_requests() {
        let client = Client::new(None);
        client.set_online(false);
        let clone = client.clone();
        assert!(!clone.is_online(), "clones share the switch");
        assert_eq!(
            clone.get_text("http://127.0.0.1:9/", None),
            Err(NetError::Offline)
        );
    }
}
