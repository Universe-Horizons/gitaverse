//! Port of `queries/published-state-service.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; one-letter names as in the TS suites"
)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gitaverse_app_queries::PublishedStateService;
use gitaverse_application_testing::queries::{QueryTestSession, branchy, changed, session_of};
use gitaverse_domain::{ChangeArea, Oid};
use gitaverse_kernel::ErrorCode;
use gitaverse_testing::read_model::{ReadModelMethod, ScenarioBuilder};
use serde_json::json;
use support::{cancelled, code, o, run};

async fn open() -> (QueryTestSession, ScenarioBuilder) {
    let b = branchy();
    let s = session_of(b.build(), None).await;
    (s, b)
}

#[test]
fn a_commit_contained_in_a_remote_tracking_branch_is_published() {
    run(async {
        let (s, b) = open().await;
        let published = PublishedStateService::default();
        let r = published
            .is_published(
                &s,
                &[b.oid("m"), b.oid("a"), b.oid("b"), b.oid("f1"), b.oid("a")],
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(
            r,
            [
                (b.oid("m"), false),
                (b.oid("a"), true),
                (b.oid("b"), true),
                (b.oid("f1"), false)
            ]
        );
        let calls = s.calls_of("log.containingRefs");
        assert_eq!(calls.len(), 4);
        assert!(calls.iter().all(|c| c.args[1] == json!("remote")));
        s.dispose().await;
    });
}

#[test]
fn caches_answers_per_refs_generation_and_keeps_the_input_order() {
    run(async {
        let (s, b) = open().await;
        let published = PublishedStateService::default();
        published
            .is_published(&s, &[b.oid("a")], &o())
            .await
            .unwrap();
        let r = published
            .is_published(&s, &[b.oid("f2"), b.oid("a")], &o())
            .await
            .unwrap();
        let keys: Vec<Oid> = r.iter().map(|(oid, _)| oid.clone()).collect();
        assert_eq!(keys, [b.oid("f2"), b.oid("a")]);
        assert_eq!(s.call_count(ReadModelMethod::LogContainingRefs), 2);
        changed(&s, &[ChangeArea::Refs]);
        published
            .is_published(&s, &[b.oid("a")], &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::LogContainingRefs), 3);
        assert_eq!(published.is_published(&s, &[], &o()).await.unwrap(), []);
        s.dispose().await;
    });
}

#[test]
fn does_not_cache_answers_computed_while_refs_moved() {
    run(async {
        let (s, b) = open().await;
        let race = Arc::new(AtomicBool::new(true));
        let core = s.core().clone();
        s.recorder.before("log.containingRefs", move |_| {
            if race.swap(false, Ordering::SeqCst) {
                core.generations.bump(&[ChangeArea::Refs]);
            }
            async {}
        });
        let published = PublishedStateService::default();
        published
            .is_published(&s, &[b.oid("a")], &o())
            .await
            .unwrap();
        published
            .is_published(&s, &[b.oid("a")], &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::LogContainingRefs), 2);
        s.dispose().await;
    });
}

#[test]
fn propagates_errors_and_cancellation() {
    run(async {
        let (s, b) = open().await;
        let published = PublishedStateService::default();
        s.model
            .fail_next(ReadModelMethod::LogContainingRefs, ErrorCode::GitFailed);
        assert_eq!(
            code(
                published
                    .is_published(&s, &[b.oid("a"), b.oid("b")], &o())
                    .await
            ),
            ErrorCode::GitFailed
        );
        assert_eq!(
            code(
                published
                    .is_published(&s, &[b.oid("a")], &cancelled())
                    .await
            ),
            ErrorCode::Cancelled
        );
        s.dispose().await;
    });
}

#[test]
fn bounds_its_cache() {
    run(async {
        let (s, _) = open().await;
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        s.recorder.hook(
            "log.containingRefs",
            Arc::new(move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Some(Ok(json!([]))) })
            }),
        );
        let published = PublishedStateService::default();
        let many: Vec<Oid> = (0..10_001_u32)
            .map(|i| Oid::parse(&format!("{i:040x}")).unwrap())
            .collect();
        let mut input = many.clone();
        input.extend(many.iter().take(5).cloned());
        let r = published.is_published(&s, &input, &o()).await.unwrap();
        assert_eq!(r.len(), 10_001);
        assert_eq!(calls.load(Ordering::SeqCst), 10_001);
        published
            .is_published(&s, &[Oid::parse(&"f".repeat(40)).unwrap()], &o())
            .await
            .unwrap();
        // The cache was emptied to make room: an earlier answer is computed again.
        published
            .is_published(&s, &[many[0].clone()], &o())
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 10_003);
        s.dispose().await;
    });
}

// Rust-only: answers known before the cache is emptied are still reported (TS read them after
// `clear()` and reported `false`; PARITY.md, deviations).
#[test]
fn known_answers_survive_the_cache_being_emptied() {
    run(async {
        let (s, b) = open().await;
        let published = PublishedStateService::default();
        let a = b.oid("a");
        assert_eq!(
            published
                .is_published(&s, std::slice::from_ref(&a), &o())
                .await
                .unwrap(),
            [(a.clone(), true)]
        );
        s.recorder.hook(
            "log.containingRefs",
            Arc::new(|_| Box::pin(async { Some(Ok(json!([]))) })),
        );
        let mut input = vec![a.clone()];
        input.extend((0..10_000_u32).map(|i| Oid::parse(&format!("{i:040x}")).unwrap()));
        let r = published.is_published(&s, &input, &o()).await.unwrap();
        assert_eq!(r[0], (a, true));
        assert!(r[1..].iter().all(|(_, p)| !p));
        s.dispose().await;
    });
}

// Rust-only: a concurrent call that replaces the cache entry (refs moved) while another call
// awaits the engine does not lose the answers the first call already knew (TS keeps the map it
// captured at the start).
#[test]
fn a_concurrent_replacement_of_the_cache_keeps_the_answers_already_known() {
    run(async {
        let (s, b) = open().await;
        let published = Arc::new(PublishedStateService::default());
        let a = b.oid("a");
        published
            .is_published(&s, std::slice::from_ref(&a), &o())
            .await
            .unwrap();
        let race = Arc::new(AtomicBool::new(true));
        let core = s.core().clone();
        let other = Arc::clone(&published);
        let m = b.oid("m");
        s.recorder.before("log.containingRefs", move |_| {
            let first = race.swap(false, Ordering::SeqCst);
            let core = core.clone();
            let other = Arc::clone(&other);
            let m = m.clone();
            async move {
                if first {
                    core.generations.bump(&[ChangeArea::Refs]);
                    other.is_published(&core, &[m], &o()).await.unwrap();
                }
            }
        });
        let r = published
            .is_published(&s, &[a.clone(), b.oid("f1")], &o())
            .await
            .unwrap();
        assert_eq!(r, [(a, true), (b.oid("f1"), false)]);
        s.dispose().await;
    });
}
