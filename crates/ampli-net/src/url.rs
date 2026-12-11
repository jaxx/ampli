//! Building request URLs.

use std::fmt::Write as _;

/// Percent-encodes a query value or path segment: everything except unreserved characters
/// (`A-Z a-z 0-9 - . _ ~`) is escaped.
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Appends `query` to `base` (which may already have a query string).
pub fn url_with_query(base: &str, query: &[(&str, &str)]) -> String {
    let mut url = base.to_owned();
    for (i, (key, value)) in query.iter().enumerate() {
        let sep = if i == 0 && !base.contains('?') {
            '?'
        } else {
            '&'
        };
        let _ = write!(
            url,
            "{sep}{}={}",
            encode_component(key),
            encode_component(value)
        );
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_reserved_and_non_ascii() {
        assert_eq!(encode_component("a b&c=d/é~"), "a%20b%26c%3Dd%2F%C3%A9~");
    }

    #[test]
    fn builds_query_strings() {
        assert_eq!(
            url_with_query("https://x/search", &[("name", "jazz fm"), ("limit", "50")]),
            "https://x/search?name=jazz%20fm&limit=50"
        );
        assert_eq!(
            url_with_query("https://x/s?a=1", &[("b", "2")]),
            "https://x/s?a=1&b=2"
        );
        assert_eq!(url_with_query("https://x/", &[]), "https://x/");
    }
}
