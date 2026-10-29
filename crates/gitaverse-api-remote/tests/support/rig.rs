//! Port of `src/__fixtures__/rig.ts`: the full remote stack on a real temporary repository
//! (`open_remote_stack` of `gitaverse-application-testing`: the real git CLI engine and command
//! pipeline, the real remote engine, `create_remote_services` with every remote handler
//! registered) served through an `ApiServer` with the read and remote groups, with a client
//! over each transport. Remotes are local bare repositories (file paths and `file://` URLs)
//! and, for credentials, a local smart-HTTP server on 127.0.0.1.
//!
//! Differences from TypeScript: the transports are the in-process pair and the channel
//! transport (TS `MessagePortTransport`); the host-style background task that drives
//! auto-fetch (`AutoFetchScheduler::run`) runs on the test's executor, as a host spawns it.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git fixtures: git runs in the fixture environment"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    ChannelTransport, InProcessTransport, ReadDeps, ReadRegistry, ReposOpenParams, Transport,
    methods as read, read_methods,
};
use gitaverse_api_remote::{RemoteDeps, RemoteSessions, remote_methods};
use gitaverse_application::RemoteServices;
use gitaverse_application_testing::LocalStack;
use gitaverse_application_testing::real_clock;
use gitaverse_application_testing::remote::{RemoteStackOptions, open_remote_stack};
use gitaverse_git_fixtures::{GitCallOptions, RepoFixtureBuilder};
use gitaverse_kernel::{CancellationToken, Release};
use gitaverse_ports::{AskpassStarterPort, StallTimeout};

use super::Rt;
use super::unit_rig::{Received, record_events};

/// The transports every flow runs through (TS `transportKinds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportKind {
    /// Typed frames passed by reference.
    InProcess,
    /// JSON text frames over channels (TS `message-port`).
    Channel,
}

/// Every transport kind.
pub(crate) const TRANSPORT_KINDS: [TransportKind; 2] =
    [TransportKind::InProcess, TransportKind::Channel];

fn pair(kind: TransportKind) -> (Arc<dyn Transport>, Arc<dyn Transport>) {
    match kind {
        TransportKind::InProcess => {
            let (c, s) = InProcessTransport::pair();
            (c, s)
        }
        TransportKind::Channel => {
            let (c, s) = ChannelTransport::pair();
            (c, s)
        }
    }
}

/// Options of [`boot_remote`] (TS `RemoteRigOptions`).
#[derive(Default, Clone)]
pub(crate) struct RemoteRigOptions {
    pub(crate) credential_timeout: Option<Duration>,
    pub(crate) stall_timeout: Option<Duration>,
    pub(crate) askpass: Option<Arc<dyn AskpassStarterPort>>,
}

/// The booted stack (TS `RemoteRig`).
pub(crate) struct RemoteRig {
    pub(crate) stack: LocalStack,
    pub(crate) services: Arc<RemoteServices>,
    pub(crate) server: ApiServer,
    pub(crate) client: ApiClient,
    pub(crate) repo_id: String,
    /// Remote events the first client received, in order.
    pub(crate) events: Received,
    stop: CancellationToken,
    _attachment: Release,
    _subscription: Release,
}

impl RemoteRig {
    /// `git` in the fixture environment (default cwd: the repository); trimmed stdout. Panics
    /// when git fails.
    pub(crate) fn git(&self, args: &[&str], cwd: Option<&Path>) -> String {
        let o = cwd.map_or_else(GitCallOptions::default, GitCallOptions::cwd);
        let r = self
            .stack
            .repo
            .git_with(args, &o)
            .unwrap_or_else(|e| panic!("git {args:?}: {}", e.message().fallback));
        String::from_utf8_lossy(&r.stdout).trim().to_owned()
    }

    /// `git rev-parse --verify -q <rev>` in `cwd`, or an empty string.
    pub(crate) fn rev(&self, rev: &str, cwd: Option<&Path>) -> String {
        let mut o = GitCallOptions::expect_fail();
        if let Some(dir) = cwd {
            o.cwd = Some(dir.to_path_buf());
        }
        let r = self
            .stack
            .repo
            .git_with(&["rev-parse", "--verify", "-q", rev], &o)
            .unwrap_or_else(|e| panic!("git rev-parse: {}", e.message().fallback));
        if r.code == 0 {
            String::from_utf8_lossy(&r.stdout).trim().to_owned()
        } else {
            String::new()
        }
    }

    /// The bare `origin` of the fixture repository.
    pub(crate) fn bare(&self) -> PathBuf {
        self.stack
            .repo
            .remotes()
            .get("origin")
            .cloned()
            .expect("the fixture has an origin")
    }

    /// The repository's parent directory (where tests put clones).
    pub(crate) fn root(&self) -> PathBuf {
        self.stack
            .repo
            .path()
            .parent()
            .expect("a parent directory")
            .to_path_buf()
    }

    /// The events received so far.
    pub(crate) fn events(&self) -> Vec<(String, serde_json::Value)> {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Tears everything down (TS `dispose`).
    pub(crate) async fn dispose(self) {
        self.client.dispose();
        self.server.dispose().await;
        self.stop.cancel();
        self.services.dispose();
        self.stack.dispose().await;
    }
}

/// `file://` URL of an absolute path (TS `pathToFileURL(path).href`).
pub(crate) fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !text.starts_with('/') {
        out.push('/');
    }
    for c in text.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            c => out.push(c),
        }
    }
    out
}

/// Boots the stack on the repository of `builder` (TS `bootRemote`).
pub(crate) async fn boot_remote(
    rt: &Rt,
    builder: RepoFixtureBuilder,
    kind: TransportKind,
    o: RemoteRigOptions,
) -> RemoteRig {
    let remote_stack = open_remote_stack(
        builder,
        RemoteStackOptions {
            credential_timeout: o.credential_timeout,
            stall_timeout: o
                .stall_timeout
                .map_or(StallTimeout::EngineDefault, StallTimeout::After),
            askpass: o.askpass,
            ..RemoteStackOptions::default()
        },
    )
    .await;
    let gitaverse_application_testing::remote::RemoteStack {
        local: stack,
        remote: services,
        ..
    } = remote_stack;
    let services = Arc::new(services);
    // The host spawns the auto-fetch loop (rust-coding-standards.md §14.8).
    let stop = CancellationToken::new();
    {
        let services = Arc::clone(&services);
        let stop = stop.clone();
        (rt.spawn)(Box::pin(async move { services.auto_fetch.run(stop).await }));
    }
    let clock = Arc::new(real_clock());
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(ReadDeps::new(
                Arc::clone(&stack.sessions) as Arc<dyn ReadRegistry>,
                Arc::clone(&clock) as _,
                "0.3.0-test",
            )),
            remote_methods(RemoteDeps {
                services: Arc::clone(&services) as _,
                sessions: Arc::clone(&stack.sessions) as Arc<dyn RemoteSessions>,
                clock: Arc::clone(&clock) as _,
            }),
        ],
        clock: clock as _,
        limits: ApiLimits::default(),
        spawn: Arc::clone(&rt.spawn),
    })
    .expect("server");
    let (c, s) = pair(kind);
    let attachment = server.attach(s);
    let client = ApiClient::new(c, ApiClientOptions::new(Arc::clone(&rt.spawn)));
    let (events, subscription) = record_events(&client);
    let opened = client
        .call::<read::ReposOpen>(
            ReposOpenParams {
                path: stack.repo.path().to_string_lossy().into_owned(),
                visibility: None,
            },
            &ApiCallOptions::default(),
        )
        .await
        .unwrap_or_else(|e| panic!("repos.open: {:?} {}", e.code, e.message.fallback));
    RemoteRig {
        stack,
        services,
        server,
        client,
        repo_id: opened.repo_id,
        events,
        stop,
        _attachment: attachment,
        _subscription: subscription,
    }
}
