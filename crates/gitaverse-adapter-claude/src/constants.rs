//! The Messages API facts this adapter depends on (checked against Anthropic's reference on
//! 2026-10-31; ADR-0007 records the check).

use std::time::Duration;

use gitaverse_ports::Effort;

/// The only host the production client talks to. No setting or environment variable changes it
/// (`ANTHROPIC_BASE_URL` is ignored on purpose): a redirected base URL would carry the key.
pub const API_BASE: &str = "https://api.anthropic.com";

/// `anthropic-version`.
pub const API_VERSION: &str = "2026-10-21";

/// `anthropic-beta` of the server-side refusal fallback (`"fallbacks": "default"`).
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

/// The default model (exact id, no date suffix).
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";

/// The Messages endpoint.
pub const MESSAGES_PATH: &str = "/v1/messages";

/// The token-counting endpoint.
pub const COUNT_TOKENS_PATH: &str = "/v1/messages/count_tokens";

/// Deadline of one non-streaming request: a high-effort answer can take minutes.
pub const TIMEOUT: Duration = Duration::from_secs(600);

/// Largest response body read.
pub const MAX_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;

/// Attempts of one request (retries of 429, 5xx and connections refused before sending).
pub const MAX_ATTEMPTS: u32 = 4;

/// The first backoff; doubles per attempt up to [`MAX_BACKOFF`].
pub const BASE_BACKOFF: Duration = Duration::from_secs(1);

/// The longest backoff between attempts.
pub const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// The longest `retry-after` honoured.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// The output cap for `effort`. Thinking counts toward it, so deeper effort gets more room;
/// 32 000 stays within what a non-streaming request may ask for.
pub const fn max_tokens_for(effort: Effort) -> u32 {
    match effort {
        Effort::Low => 8_000,
        Effort::Medium => 16_000,
        Effort::High => 24_000,
        Effort::XHigh | Effort::Max => 32_000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_grow_with_effort_and_stay_non_streaming() {
        let caps: Vec<u32> = Effort::ALL.iter().map(|e| max_tokens_for(*e)).collect();
        assert_eq!(caps, [8_000, 16_000, 24_000, 32_000, 32_000]);
        assert!(API_BASE.starts_with("https://"));
        assert_eq!(DEFAULT_MODEL, "claude-opus-5-5");
    }
}
