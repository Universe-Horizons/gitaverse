//! Gitaverse adapter for the Anthropic Messages API (layer L4): [`ClaudeClient`] implements
//! `LanguageModelPort` with raw HTTP through the host's `HttpClientPort` (Rust has no official
//! SDK). Rust addition for "Analyse with Claude" (ADR-0007); no TypeScript counterpart.
//!
//! - [`constants`]: the API facts (base URL, version, beta header, default model, the
//!   effort-scaled output caps).
//! - [`wire`]: request bodies and response parsing. The body has no sampling parameters, no
//!   `thinking` and no assistant prefill; effort is always explicit (`output_config.effort`);
//!   structured output goes through `output_config.format`; the refusal fallback is
//!   `"fallbacks": "default"` with its beta header.
//! - [`ClaudeClient`]: the request loop (no redirects, retries that cannot double-bill, the
//!   status mapping).
//!
//! The key arrives per call as a `Secret` and leaves only as the `x-api-key` header value.

mod client;
pub mod constants;
mod errors;
pub mod wire;

pub use client::{ClaudeClient, ClaudeOptions};
pub use constants::{API_BASE, API_VERSION, DEFAULT_MODEL, FALLBACK_BETA, max_tokens_for};
pub use errors::MAYBE_CHARGED;
