//! Rust additions: the banner bridge used on its own (TS `bridgeBanner(deps, sink)`), with its
//! run loop, release and restart rules.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_api::{EventEmitter, EventScope, EventSink, Payload};
use gitaverse_api_rewrite::{
    BannerBridge, OperationChangedPayload, RewriteApiServices, RewriteSessions, bridge_banner,
};
use gitaverse_application_testing::{TestSessionOptions, create_test_session};
use gitaverse_kernel::CancellationToken;
use gitaverse_testing::read_model::{ScenarioBuilder, ScenarioBuilderOptions, files};
use support::fake_services::{FakeRewriteServices, rebase_banner};
use support::{eventually, run};

/// An emitted event: its name, its scope's repository and the typed payload.
type Emitted = (String, Option<String>, Option<OperationChangedPayload>);

#[derive(Default)]
struct Recorder(Mutex<Vec<Emitted>>);

impl EventEmitter for Recorder {
    fn emit_payload(&self, event: &str, payload: Payload, scope: EventScope) {
        let typed = payload.downcast::<OperationChangedPayload>().ok();
        self.0
            .lock()
            .unwrap()
            .push((event.to_owned(), scope.repo_id, typed));
    }
}

#[test]
fn a_bridge_on_its_own_watches_emits_runs_and_releases() {
    run(|spawn| async move {
        let data = ScenarioBuilder::with_options(ScenarioBuilderOptions {
            path: Some("/repo".to_owned()),
            ..ScenarioBuilderOptions::default()
        })
        .commit("a", files(&[("a.txt", "a\n")]))
        .build();
        let s = create_test_session(TestSessionOptions {
            read_model: Some(data.into()),
            ..TestSessionOptions::default()
        })
        .await
        .expect("session");
        let fake = FakeRewriteServices::new();
        let recorder = Arc::new(Recorder::default());
        let services: Arc<dyn RewriteApiServices> = Arc::new(fake.clone());
        let sessions: Arc<dyn RewriteSessions> = Arc::clone(&s.registry) as _;
        let bridge = bridge_banner(
            services,
            sessions,
            EventSink::new(Arc::clone(&recorder) as Arc<dyn EventEmitter>),
        );
        // The session open now is watched, once; a second start is a no-op.
        assert_eq!(bridge.watching(), 1);
        bridge.start(EventSink::discard());
        assert_eq!(fake.watching(), 1);
        assert!(format!("{bridge:?}").contains("BannerBridge"));

        // The run loop drives the watches until the bridge is released.
        let runner = bridge.clone();
        let done = Arc::new(Mutex::new(false));
        let finished = Arc::clone(&done);
        spawn(Box::pin(async move {
            runner.run(CancellationToken::new()).await;
            *finished.lock().unwrap() = true;
        }));
        support::flush().await;

        fake.push_banner(None, &rebase_banner());
        let emitted = recorder.0.lock().unwrap().clone();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].0, "operation.changed");
        assert_eq!(emitted[0].1.as_deref(), Some(s.session.id.as_str()));
        assert_eq!(
            emitted[0].2.as_ref().unwrap().repo_id,
            s.session.id.as_str()
        );

        bridge.release();
        bridge.release();
        assert_eq!(fake.watching(), 0);
        assert_eq!(bridge.watching(), 0);
        eventually(|| *done.lock().unwrap()).await;
        // Released bridges stay stopped.
        bridge.start(EventSink::discard());
        assert_eq!(fake.watching(), 0);
        bridge.run(CancellationToken::new()).await;
        s.dispose().await;
    });
}

#[test]
fn a_cancelled_run_returns_and_an_unstarted_bridge_watches_nothing() {
    run(|_spawn| async move {
        let data = ScenarioBuilder::with_options(ScenarioBuilderOptions {
            path: Some("/repo".to_owned()),
            ..ScenarioBuilderOptions::default()
        })
        .commit("a", files(&[("a.txt", "a\n")]))
        .build();
        let s = create_test_session(TestSessionOptions {
            read_model: Some(data.into()),
            ..TestSessionOptions::default()
        })
        .await
        .expect("session");
        let fake = FakeRewriteServices::new();
        let bridge = BannerBridge::new(Arc::new(fake.clone()), Arc::clone(&s.registry) as _);
        assert_eq!(bridge.watching(), 0);
        let cancel = CancellationToken::new();
        cancel.cancel();
        bridge.run(cancel).await;
        // Released before it started: start does nothing.
        bridge.release();
        bridge.start(EventSink::discard());
        assert_eq!(fake.watching(), 0);
        s.dispose().await;
    });
}
