//! Port of `src/__fixtures__/unit-rig.ts`: an `ApiServer` with the read group and the rewrite
//! group over fake services and an in-memory repository session, with clients over the
//! in-process transport.

use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    InProcessTransport, ReadDeps, ReadRegistry, ReposOpenParams, Spawner, Transport, methods,
    read_methods,
};
use gitaverse_api_rewrite::events::OperationChanged;
use gitaverse_api_rewrite::{OperationChangedPayload, RewriteDeps, rewrite_methods};
use gitaverse_application_testing::{TestSession, TestSessionOptions, create_test_session};
use gitaverse_kernel::Release;
use gitaverse_testing::read_model::{ScenarioBuilder, ScenarioBuilderOptions, files};

use super::fake_services::FakeRewriteServices;

/// The booted unit rig (TS `UnitRig`).
pub struct UnitRig {
    /// The fake services and what they recorded.
    pub fake: FakeRewriteServices,
    /// The in-memory session.
    pub session: TestSession,
    /// The server.
    pub server: ApiServer,
    /// The first client (it opened the repository).
    pub client: ApiClient,
    /// The repository id.
    pub repo_id: String,
    /// `operation.changed` payloads the first client received, in order.
    pub events: Arc<Mutex<Vec<OperationChangedPayload>>>,
    spawn: Spawner,
    clients: Mutex<Vec<ApiClient>>,
    attachments: Mutex<Vec<Release>>,
}

fn connect(
    server: &ApiServer,
    spawn: &Spawner,
    attachments: &Mutex<Vec<Release>>,
    clients: &Mutex<Vec<ApiClient>>,
) -> ApiClient {
    let (c, s) = InProcessTransport::pair();
    attachments
        .lock()
        .unwrap()
        .push(server.attach(s as Arc<dyn Transport>));
    let client = ApiClient::new(
        c as Arc<dyn Transport>,
        ApiClientOptions::new(Arc::clone(spawn)),
    );
    clients.lock().unwrap().push(client.clone());
    client
}

impl UnitRig {
    /// Another connection that did not open the repository (TS `connect`).
    pub fn connect(&self) -> ApiClient {
        connect(&self.server, &self.spawn, &self.attachments, &self.clients)
    }

    /// The events received so far.
    pub fn events(&self) -> Vec<OperationChangedPayload> {
        self.events.lock().unwrap().clone()
    }

    /// Tears everything down.
    pub async fn dispose(&self) {
        for c in self.clients.lock().unwrap().iter() {
            c.dispose();
        }
        self.server.dispose().await;
        self.session.dispose().await;
    }
}

/// Boots the rig (TS `bootUnit`).
pub async fn boot_unit(spawn: &Spawner) -> UnitRig {
    let data = ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("/repo".to_owned()),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", files(&[("a.txt", "a\n")]))
    .build();
    let session = create_test_session(TestSessionOptions {
        read_model: Some(data.into()),
        ..TestSessionOptions::default()
    })
    .await
    .expect("test session");
    let fake = FakeRewriteServices::new();
    let clock = Arc::new(session.clock.clone());
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(ReadDeps::new(
                Arc::clone(&session.registry) as Arc<dyn ReadRegistry>,
                Arc::clone(&clock) as _,
                "0.4.0-unit",
            )),
            rewrite_methods(RewriteDeps {
                services: Arc::new(fake.clone()),
                sessions: Arc::clone(&session.registry) as _,
            }),
        ],
        clock: clock as _,
        limits: ApiLimits::default(),
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    let attachments = Mutex::new(Vec::new());
    let clients = Mutex::new(Vec::new());
    let client = connect(&server, spawn, &attachments, &clients);
    let events: Arc<Mutex<Vec<OperationChangedPayload>>> = Arc::default();
    let into = Arc::clone(&events);
    client
        .on::<OperationChanged>(move |p| into.lock().unwrap().push(p.clone()))
        .detach();
    let opened = client
        .call::<methods::ReposOpen>(
            ReposOpenParams {
                path: "/repo".to_owned(),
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
        client,
        repo_id: opened.repo_id,
        events,
        spawn: Arc::clone(spawn),
        clients,
        attachments,
    }
}
