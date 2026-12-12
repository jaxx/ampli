//! Network groundwork for ampli's online services (station directories, podcasts, lyrics):
//! a shared HTTP client with a small on-disk response cache, an "online services" switch, URL
//! helpers, and background jobs whose results the UI thread polls.
//!
//! Nothing here blocks the UI: requests run on [`Jobs`] threads and report back by message.

mod cache;
mod client;
mod jobs;
mod url;

pub use cache::Cache;
pub use client::{Client, NetError, agent};
pub use jobs::{JobId, Jobs};
/// The HTTP client underneath, for callers that need more than [`Client`] (e.g. SOAP requests).
pub use ureq;
pub use url::{encode_component, url_with_query};

/// The `User-Agent` ampli sends with every request: name, version and homepage, as the
/// services ask (e.g. "ampli/0.1.0 (https://github.com/...)").
pub const USER_AGENT: &str = concat!(
    "ampli/",
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("CARGO_PKG_REPOSITORY"),
    ")"
);
