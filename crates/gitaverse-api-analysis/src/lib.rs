//! Gitaverse `analysis` method group (layer L5; Rust addition, ADR-0007): "Analyse with Claude"
//! over `AnalysisService` of the application layer.
//!
//! | Method | Does |
//! |---|---|
//! | `analysis.prepare` | collects the change, its exclusions, the prompt and the estimate (local) |
//! | `analysis.preview` | the exact prompt text (local) |
//! | `analysis.run` | sends a prepared plan after consent; `analysis.progress` events follow its phases |
//! | `analysis.cached.commit`, `analysis.cached.wip` | cached results, without git work |
//! | `analysis.key.status`, `.set`, `.clear` | the API key (keychain); the key is never echoed |
//! | `analysis.marks.set`, `.get` | reviewer marks |
//! | `analysis.cache.count`, `.clear` | the results cache; `analysis.cacheOffer` follows a switch-off |
//!
//! Failures keep the application's `AppError`, whose `analysis` detail names the reason
//! (`consent_required`, `already_running`, `disabled`, `no_key`, `cut_off`, `refused`,
//! `too_large`, `secret_in_prompt`, ...); a timeout carries `maybeCharged`.
//!
//! The key of `analysis.key.set` is deserialised straight into a `Secret` ([`ApiKeyParam`]):
//! `Debug` prints `***`, a malformed value produces a fixed message, and the server never logs
//! parameters.
//!
//! Rules: rust-coding-standards.md §14. The group depends only on `gitaverse-api` and the
//! application layer.

pub mod events;
mod group;
pub mod methods;
mod schemas;

pub use group::{ANALYSIS_EVENT_NAMES, ANALYSIS_METHOD_NAMES, AnalysisApiDeps, analysis_methods};
pub use schemas::*;
