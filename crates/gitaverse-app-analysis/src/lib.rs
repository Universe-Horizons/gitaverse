//! Gitaverse "Analyse with Claude" (layer L3, Rust addition; ADR-0007): boards B (impact map),
//! C (gained / lost ledger) and D (review tour) for a commit or the working copy.
//!
//! Trust model: the deterministic evidence of `gitaverse-code-evidence` is the truth; the model
//! only names, groups and explains it, and every claim must cite evidence ids of the request,
//! of the kind the claim needs ([`validate`](validate::validate)). The hunks no tour step covers
//! and the public symbols the change removed are listed from the evidence, never by the model.
//!
//! Backends: the Claude Code CLI with the user's own login (`analysis.backend` `claude-code`,
//! the default) or the Messages API with a key (`api-key`); both are a `LanguageModelPort` the
//! host wires, and the cache and consent keep them apart.
//!
//! Privacy: nothing is sent before the user confirms (`run` after `prepare`, with consent asked
//! the first time per repository and again when the spend changes). Binary, ignored,
//! secret-looking and submodule files are never sent; the whole rendered prompt passes one
//! secret scan, and a hit outside the excluded files blocks the send ([`prompt::scan`]). The
//! diff is untrusted data: it goes inside a fence with a random id, and every repository text
//! outside the hunk bodies is JSON-escaped.
//!
//! Pieces:
//!
//! - [`collect`]: the change with fixed diff options, the exclusions and the texts for the
//!   extractor.
//! - [`evidence`]: extraction on the blocking pool, the dependent search, pruning with stable
//!   ids.
//! - [`prompt`]: the stable system blocks, the fenced data, the secret choke point.
//! - [`validate`]: tolerant parsing and the kind rules.
//! - [`cache`]: the bounded results cache, pointers and marks; [`consent`]: consent records.
//! - [`cost`]: estimates and prices; [`secrets`]: the credential rules.
//! - [`AnalysisService`]: prepare, preview, run, cache lookups, key and marks.
//! - [`ModelGateway`]: the backends, the key lookup and the CLI error mapping, which
//!   [`AnalysisService`] and other features that send a request to a language model share
//!   ([`AnalysisService::gateway`]).
//!
//! Items other crates need besides the service: [`ModelGateway`], the versioned consent
//! functions ([`consent::need_with_version`], [`consent::SendFacts::record_with_version`],
//! [`consent::consent_document`]) and [`sha256_hex`], for the flows of
//! `gitaverse-app-architecture` (ADR-0009, "Flows with Claude"), which must not copy them.

pub mod cache;
pub mod collect;
pub mod consent;
pub mod cost;
pub mod errors;
pub mod evidence;
mod gateway;
pub mod model;
pub mod prompt;
pub mod secrets;
mod service;
mod sha256;
pub mod validate;

pub use errors::analysis_reason;
pub use evidence::{BlockingPool, InlinePool};
pub use gateway::{KEY_ACCOUNT, KEY_ENV, KEY_SERVICE, ModelGateway};
pub use model::*;
pub use service::{
    AnalysisDeps, AnalysisService, AnalysisSettings, AnalysisSettingsSource, BUDGET_HEADROOM,
    PrepareRequest, RepoResolver, SCHEMA, UNKNOWN_PRICE_BUDGET_USD, budget_usd, repo_key,
};
pub use sha256::sha256_hex;
