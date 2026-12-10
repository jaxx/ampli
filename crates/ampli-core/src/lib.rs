//! Pure player logic for ampli: playlist model, player state machine and configuration.
//!
//! This crate does no I/O so it can be unit-tested in isolation.

/// The ampli version, taken from the workspace manifest.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_set() {
        assert!(!VERSION.is_empty());
    }
}
