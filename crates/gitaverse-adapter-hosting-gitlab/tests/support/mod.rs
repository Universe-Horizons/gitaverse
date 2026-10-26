//! Shared helpers of the integration tests: recorded payloads read in place from the TypeScript
//! package (TS `__fixtures__/load.ts`), the recorded-shape GitLab router for `FakeHttpClient`
//! (TS `__fixtures__/recorded-gitlab.ts`, a `MockAgent` there) and the stateful local GitLab API
//! (TS `__fixtures__/fake-gitlab-server.ts`).

#![allow(dead_code, unreachable_pub)]

pub mod fake_server;
pub mod recorded;

use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use gitaverse_ports::TokenSource;
use serde_json::Value;

fn payloads_dir() -> PathBuf {
    gitaverse_test_support::ts_package_dir("adapter-hosting-gitlab")
        .join("src")
        .join("__fixtures__")
        .join("payloads")
}

/// The raw text of `payloads/<name>.json`.
pub fn payload_text(name: &str) -> String {
    let path = payloads_dir().join(format!("{name}.json"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Parsed `payloads/<name>.json` (a fresh copy).
pub fn payload(name: &str) -> Value {
    serde_json::from_str(&payload_text(name)).unwrap()
}

/// A fixed token (or none).
pub struct StaticToken(pub Option<String>);

impl TokenSource for StaticToken {
    fn token<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        let out = opts
            .cancel
            .check()
            .map(|()| self.0.as_deref().map(Secret::new));
        Box::pin(std::future::ready(out))
    }
}

/// A token source for `token`.
pub fn token(token: Option<&str>) -> Arc<dyn TokenSource> {
    Arc::new(StaticToken(token.map(str::to_owned)))
}
