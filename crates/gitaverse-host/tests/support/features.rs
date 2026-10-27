//! Shared setup of the end-to-end flows (port of `__fixtures__/features.ts`): a real core
//! (`create_core` with real git, real files and real watchers) in the isolated git environment,
//! with the credential store replaced by an in-memory one (never the user's helpers or keychain)
//! and, for hosting, the mocked network of `hosting_sim`. Clients attach over either transport,
//! as the UI would: in process, or over the channel transport that replaces the TS
//! `MessagePort` variant.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_adapter_credentials::InMemorySessionStore;
use gitaverse_api::{
    ApiClient, ApiClientOptions, ChannelTransport, InProcessTransport, Spawner, Transport,
};
use gitaverse_host::methods::ReposOpen;
use gitaverse_host::test_support::{IsolatedParts, RealCore, RecordingSink, boot_real_core};
use gitaverse_host::{Core, CoreOptions};
use gitaverse_kernel::Release;
use gitaverse_test_support::git_env::IsolatedGitEnv;
use serde_json::json;

use super::{Events, call, ok, record};

/// The transports every flow runs through (TS `transportKinds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    /// Typed frames passed in process.
    InProcess,
    /// JSON text frames over channels (TS `message-port`).
    Channel,
}

/// Every transport kind.
pub const TRANSPORT_KINDS: [TransportKind; 2] = [TransportKind::InProcess, TransportKind::Channel];

/// The parts of `iso` a real core needs.
pub fn parts(iso: &IsolatedGitEnv) -> IsolatedParts<'_> {
    IsolatedParts {
        env: iso.env(),
        home: iso.home(),
        git: iso.git_program(),
    }
}

/// Attaches a new client to `core`'s server over `kind` (TS `attachClient`).
pub fn attach_client(core: &Core, kind: TransportKind) -> (ApiClient, Release) {
    let (client, server): (Arc<dyn Transport>, Arc<dyn Transport>) = match kind {
        TransportKind::InProcess => {
            let (c, s) = InProcessTransport::pair();
            (c, s)
        }
        TransportKind::Channel => {
            let (c, s) = ChannelTransport::pair();
            (c, s)
        }
    };
    let attachment = core.server.attach(server);
    let client = ApiClient::new(client, ApiClientOptions::new(Arc::clone(&core.deps.spawn)));
    (client, attachment)
}

/// A booted core plus a client and the events it received (TS `FeatureCore`).
pub struct FeatureCore {
    pub core: Core,
    pub client: ApiClient,
    pub events: Events,
    pub sink: Arc<RecordingSink>,
    pub app_data_dir: PathBuf,
    pub credentials: Arc<InMemorySessionStore>,
    keep_app_data: bool,
    _subscription: Release,
    _attachment: Release,
}

impl FeatureCore {
    /// Opens `path` through the API and returns its repository id.
    pub async fn open(&self, path: &Path) -> String {
        let opened =
            ok(call::<ReposOpen>(&self.client, json!({ "path": path.to_string_lossy() })).await);
        opened["repoId"].as_str().unwrap().to_owned()
    }

    /// Closes the client, disposes the core and removes the app data directory unless kept.
    pub async fn dispose(self) {
        self.client.dispose();
        self.core.dispose().await;
        if !self.keep_app_data {
            let _ = std::fs::remove_dir_all(&self.app_data_dir);
        }
    }
}

/// Options of [`boot_feature_core`].
#[derive(Default)]
pub struct BootOptions {
    /// Events the client records.
    pub events: Vec<&'static str>,
    /// Leave the app data directory in place on dispose (to start another core on it).
    pub keep_app_data: bool,
    /// The app data directory (default a fresh one).
    pub app_data_dir: Option<PathBuf>,
}

/// Boots a real core with the Round 2 features and a client recording `o.events` (TS
/// `bootFeatureCore`); `customize` adjusts the core options (TS `extra`).
pub async fn boot_feature_core(
    iso: &IsolatedGitEnv,
    kind: TransportKind,
    spawn: &Spawner,
    o: BootOptions,
    customize: impl FnOnce(&mut CoreOptions),
) -> FeatureCore {
    let credentials = Arc::new(InMemorySessionStore::new());
    let store = Arc::clone(&credentials);
    let app_data_dir = o.app_data_dir.clone();
    let RealCore {
        core,
        app_data_dir,
        sink,
    } = boot_real_core(parts(iso), Arc::clone(spawn), move |opts| {
        opts.overrides.features.credential_store = Some(store as _);
        if let Some(dir) = app_data_dir {
            opts.app_data_dir = Some(dir);
        }
        customize(opts);
    })
    .await;
    let (client, attachment) = attach_client(&core, kind);
    let (events, subscription) = record(&client, &o.events);
    FeatureCore {
        core,
        client,
        events,
        sink,
        app_data_dir,
        credentials,
        keep_app_data: o.keep_app_data,
        _subscription: subscription,
        _attachment: attachment,
    }
}
