//! Gitaverse adapters for Claude (layer L4), the two backends of "Analyse with Claude"
//! (ADR-0007; Rust addition, no TypeScript counterpart):
//!
//! - [`ClaudeCodeCli`] (the default backend): `LanguageModelPort` over the Claude Code CLI in
//!   headless mode (`claude -p`) through the host's `ProcessSpawnerPort`, with the user's own
//!   Claude Code login.
//! - [`ClaudeClient`] (the `api-key` backend): `LanguageModelPort` over the Messages API with
//!   raw HTTP through the host's `HttpClientPort` (Rust has no official SDK).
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
//! The HTTP backend's key arrives per call as a `Secret` and leaves only as the `x-api-key`
//! header value; the CLI backend ignores it, and the Anthropic credentials never reach its
//! child process.

pub mod cli;
pub mod cli_errors;
mod client;
pub mod constants;
mod errors;
pub mod wire;

pub use cli::{COST_LABEL, ClaudeCodeCli, ClaudeCodeOptions, analysis_args, check_args};
pub use cli_errors::CLI_REASON;
pub use client::{ClaudeClient, ClaudeOptions};
pub use constants::{API_BASE, API_VERSION, DEFAULT_MODEL, FALLBACK_BETA, max_tokens_for};
pub use errors::MAYBE_CHARGED;
