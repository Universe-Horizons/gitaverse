//! Port of `src/__fixtures__/unit-rig.ts`: an `ApiServer` with the read group and the remote
//! group over fake services and an in-memory repository session, with clients over the
//! in-process transport.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    InProcessTransport, ReadDeps, ReadRegistry, ReposOpenParams, Transport, methods as read,
    read_methods,
};
use gitaverse_api_remote::{REMOTE_EVENT_NAMES, RemoteDeps, RemoteSessions, remote_methods};
use gitaverse_application_testing::{TestSession, TestSessionOptions, create_test_session};
use gitaverse_kernel::Release;
use gitaverse_testing::read_model::{ScenarioBuilder, files};
use serde_json::Value;

use super::Rt;
use super::fake_services::FakeRemoteServices;

/// One event a client received: its name and its payload as JSON.
pub(crate) type Received = Arc<Mutex<Vec<(String, Value)>>>;

/// The booted unit rig (TS `UnitRig`).
pub(crate) struct UnitRig {
    pub(crate) fake: Arc<FakeRemoteServices>,
    pub(crate) session: TestSession,
    pub(crate) server: ApiServer,
    pub(crate) client: ApiClient,
    pub(crate) repo_id: String,
    /// Remote events the first client received, in order.
    pub(crate) events: Received,
    rt: Rt,
    clients: Mutex<Vec<ApiClient>>,
    attachments: Mutex<Vec<Release>>,
    _subscriptions: Vec<Release>,
}

/// Records the remote events `client` receives.
pub(crate) fn record_events(client: &ApiClient) -> (Received, Release) {
    let events: Received = Arc::default();
    let sink = Arc::clone(&events);
    let release = client.on_any(move |e| {
        if REMOTE_EVENT_NAMES.contains(&e.name.as_str()) {
            let payload = e.payload.to_json().expect("an encodable payload");
            sink.lock().unwrap().push((e.name.clone(), payload));
        }
    });
    (events, release)
}

impl UnitRig {
    /// Another connection that did not open the repository.
    pub(crate) fn connect(&self) -> ApiClient {
        let (c, s) = InProcessTransport::pair();
        self.attachments
            .lock()
            .unwrap()
            .push(self.server.attach(s as Arc<dyn Transport>));
        let client = ApiClient::new(
            c as Arc<dyn Transport>,
            ApiClientOptions::new(Arc::clone(&self.rt.spawn)),
        );
        self.clients.lock().unwrap().push(client.clone());
        client
    }

    /// The events received so far.
    pub(crate) fn events(&self) -> Vec<(String, Value)> {
        self.events.lock().unwrap().clone()
    }

    /// Payloads of the events named `name`.
    pub(crate) fn payloads(&self, name: &str) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|(n, _)| n == name)
            .map(|(_, p)| p)
            .collect()
    }

    /// Tears everything down (TS `dispose`).
    pub(crate) async fn dispose(&self) {
        for c in self.clients.lock().unwrap().iter() {
            c.dispose();
        }
        self.fake.credentials.dispose();
        self.server.dispose().await;
        self.session.dispose().await;
    }
}

/// Options of [`boot_unit`].
#[derive(Default)]
pub(crate) struct UnitOptions {
    /// Throttle of `network.progress` events (default 100 ms).
    pub(crate) progress_throttle: Option<Duration>,
}

/// Boots the rig (TS `bootUnit`).
pub(crate) async fn boot_unit(rt: &Rt, o: UnitOptions) -> UnitRig {
    let data = ScenarioBuilder::new()
        .commit("a", files(&[("a.txt", "a\n")]))
        .build();
    let session = create_test_session(TestSessionOptions {
        read_model: Some(data.into()),
        ..TestSessionOptions::default()
    })
    .await
    .expect("test session");
    let clock = Arc::new(session.clock.clone());
    let fake = Arc::new(FakeRemoteServices::new(Arc::clone(&clock) as _));
    let mut limits = ApiLimits::default();
    if let Some(t) = o.progress_throttle {
        limits.progress_throttle = t;
    }
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(ReadDeps::new(
                Arc::clone(&session.registry) as Arc<dyn ReadRegistry>,
                Arc::clone(&clock) as _,
                "0.3.0-unit",
            )),
            remote_methods(RemoteDeps {
                services: Arc::clone(&fake) as _,
                sessions: Arc::clone(&session.registry) as Arc<dyn RemoteSessions>,
                clock: Arc::clone(&clock) as _,
            }),
        ],
        clock: clock as _,
        limits,
        spawn: Arc::clone(&rt.spawn),
    })
    .expect("server");
    let (c, s) = InProcessTransport::pair();
    let attachment = server.attach(s as Arc<dyn Transport>);
    let client = ApiClient::new(
        c as Arc<dyn Transport>,
        ApiClientOptions::new(Arc::clone(&rt.spawn)),
    );
    let (events, subscription) = record_events(&client);
    let opened = client
        .call::<read::ReposOpen>(
            ReposOpenParams {
                path: "/repo".into(),
                visibility: None,
            },
            &ApiCallOptions::default(),
        )
        .await
        .unwrap_or_else(|e| panic!("repos.open failed: {:?}", e.code));
    UnitRig {
        fake,
        session,
        server,
        client: client.clone(),
        repo_id: opened.repo_id,
        events,
        rt: rt.clone(),
        clients: Mutex::new(vec![client]),
        attachments: Mutex::new(vec![attachment]),
        _subscriptions: vec![subscription],
    }
}
