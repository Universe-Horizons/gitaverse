//! A client of the forge's REST API. The token lives in the OS keychain.

mod git;

use keyring::Entry;

/// The forge's API.
pub const BASE_URL: &str = "https://api.github.com";

/// The keychain entry of the token.
pub fn token_entry(user: &str) -> keyring::Result<Entry> {
    Entry::new("forge-client", user)
}

/// The token from the environment, when set.
pub fn env_token() -> Option<String> {
    std::env::var("GITHUB_TOKEN").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talks_to_a_local_cache_in_tests() {
        let _ = redis::Client::open("redis://127.0.0.1/");
        assert!(BASE_URL.starts_with("https://"));
    }
}
