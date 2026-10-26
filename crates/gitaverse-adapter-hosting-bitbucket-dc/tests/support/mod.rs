//! Wires the provider to a [`FakeDcServer`] with a fake clock (port of `__fixtures__/harness.ts`).
//! TS passed a `RecordingLogger` in the context; Rust providers log through `tracing`, so tests
//! that read logs install a `RecordingLogger` for the test thread.

#![allow(
    dead_code,
    unreachable_pub,
    unused_imports,
    reason = "each test binary uses a different part of the shared support module"
)]

pub mod fake_dc_server;

use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_adapter_hosting_bitbucket_dc::{RetryOptions, create_bitbucket_dc_provider};
use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use gitaverse_ports::{
    ClockPort, HostedRepoId, HostingProviderPort, HttpClientPort, ProviderContext, ProviderFactory,
    TokenSource,
};
use gitaverse_testing::FakeClock;

pub use fake_dc_server::{FakeBuild, FakeDcServer, FakeSide, Out, sha};

pub const HOST: &str = "bitbucket.example.test";
pub const TOKEN: &str = "fake-dc-token-0123";

/// A token that tests may switch between calls (`None`: anonymous).
pub struct SwitchToken(Mutex<Option<String>>);

impl SwitchToken {
    pub fn new(token: Option<&str>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(token.map(str::to_owned))))
    }

    pub fn set(&self, token: &str) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(token.to_owned());
    }
}

impl TokenSource for SwitchToken {
    fn token<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        let token = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let result = opts.cancel.check().map(|()| token.map(Secret::new));
        Box::pin(std::future::ready(result))
    }
}

pub struct Harness {
    pub server: Arc<FakeDcServer>,
    pub clock: Arc<FakeClock>,
}

pub fn harness() -> Harness {
    Harness {
        server: Arc::new(FakeDcServer::new()),
        clock: Arc::new(FakeClock::new()),
    }
}

impl Harness {
    pub fn ctx(&self, token: Option<&str>) -> ProviderContext {
        ProviderContext {
            http: Arc::clone(&self.server) as Arc<dyn HttpClientPort>,
            clock: Arc::clone(&self.clock) as Arc<dyn ClockPort>,
            host: HOST.to_owned(),
            base_url: Some(self.server.root()),
            token: SwitchToken::new(token),
        }
    }

    pub fn provider(&self, token: Option<&str>) -> Arc<dyn HostingProviderPort> {
        Self::provider_with(RetryOptions::default(), self.ctx(token))
    }

    pub fn provider_retry(
        &self,
        token: Option<&str>,
        retry: RetryOptions,
    ) -> Arc<dyn HostingProviderPort> {
        Self::provider_with(retry, self.ctx(token))
    }

    pub fn provider_with(
        retry: RetryOptions,
        ctx: ProviderContext,
    ) -> Arc<dyn HostingProviderPort> {
        create_bitbucket_dc_provider(retry).create(ctx)
    }
}

pub fn repo_id(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: HOST.to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

/// The standard world: user ann, project PRJ with repo app (open, declined and merged PR).
pub fn seed(server: &FakeDcServer) -> HostedRepoId {
    server.add_user("ann", TOKEN, "Ann Example");
    server.add_user("bob", "fake-bob-token", "Bob");
    server.add_repo_with("PRJ", "app", |r| {
        "The app".clone_into(&mut r.description);
        r.files.insert(
            "pull_request_template.md".to_owned(),
            "## Summary\r\n\r\nWhy?\r\n".to_owned(),
        );
    });
    server.add_pr_with("PRJ", "app", 1, |p| {
        "Add ü feature".clone_into(&mut p.title);
        "ann".clone_into(&mut p.author);
        p.from = FakeSide::new("PRJ/app", "feature", sha("b"));
        p.conflicted = Some(false);
    });
    server.add_pr_with("PRJ", "app", 2, |p| {
        "DECLINED".clone_into(&mut p.state);
        p.from = FakeSide::new("PRJ/app", "old", sha("c"));
        p.closed = Some(1_700_000_100_000);
    });
    server.add_pr_with("PRJ", "app", 3, |p| {
        "MERGED".clone_into(&mut p.state);
        p.from = FakeSide::new("PRJ/app", "done", sha("f"));
        p.closed = Some(1_700_000_200_000);
        p.merge_commit = Some(sha("9"));
    });
    server.with(|s| {
        s.builds.insert(
            sha("b"),
            vec![
                FakeBuild::new("SUCCESSFUL", "build", "Build", "https://ci.example.test/1"),
                FakeBuild::new("INPROGRESS", "lint", "Lint", "https://ci.example.test/2"),
            ],
        );
    });
    repo_id("PRJ", "app")
}
