//! Loopback redirect listener port (RFC 8252 §7.3) for the OAuth authorization-code flow.
//!
//! Moved here in the wave 2 port consolidation (rust-port-plan.md §3) from
//! `packages/application/src/integrations/ports.ts` (copied verbatim by the hosting adapters
//! in TypeScript).

use std::collections::BTreeMap;

use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use serde::{Deserialize, Serialize};

/// How the OAuth round trip ended, as shown in the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LoopbackOutcome {
    /// Authorised.
    Success,
    /// Refused or failed.
    Failure,
}

/// The page the loopback listener shows in the browser after the redirect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopbackPage {
    /// The outcome.
    pub outcome: LoopbackOutcome,
    /// Plain text, HTML-escaped by the adapter.
    pub message: String,
}

/// One request that reached the redirect path.
pub trait LoopbackCallback: Send + Sync {
    /// Decoded query parameters (first value of each).
    fn query(&self) -> &BTreeMap<String, String>;

    /// Answers the browser; only the first call has an effect.
    fn respond(&self, page: LoopbackPage);
}

/// A listening redirect endpoint on `127.0.0.1`. Dropping it closes the listener (TS
/// `release()`).
pub trait LoopbackListener: Send + Sync {
    /// `http://127.0.0.1:<port><path>`.
    fn redirect_uri(&self) -> &str;

    /// The next request to the redirect path (requests to other paths get a 404 from the
    /// adapter).
    ///
    /// # Errors
    ///
    /// `Cancelled` / `Timeout` from `opts`, `Io` when the listener closed.
    fn next<'a>(
        &'a self,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Box<dyn LoopbackCallback>>>;
}

/// Opens loopback redirect listeners.
pub trait LoopbackListenerPort: Send + Sync {
    /// Listens on `127.0.0.1` on an ephemeral port, serving the redirect `path` (`/callback`).
    ///
    /// # Errors
    ///
    /// `Io` when no port could be bound, `Cancelled` / `Timeout` from `opts`.
    fn listen<'a>(
        &'a self,
        path: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Box<dyn LoopbackListener>>>;
}
