//! Port of `session/resource-governor.test.ts`.

use std::sync::atomic::{AtomicU64, Ordering};

use gitaverse_kernel::ByteConsumer;
use gitaverse_testing::FakeClock;

use super::*;
use crate::test_harness::ms;

/// A minimal governed session (visibility with events), as the registry's sessions behave.
struct FakeSession {
    id: RepoId,
    events: EventBus<RepoEvent>,
    visibility: Mutex<SessionVisibility>,
}

impl GovernedSession for FakeSession {
    fn id(&self) -> &RepoId {
        &self.id
    }

    fn visibility(&self) -> SessionVisibility {
        *lock(&self.visibility)
    }

    fn events(&self) -> &EventBus<RepoEvent> {
        &self.events
    }

    fn set_visibility(&self, visibility: SessionVisibility) {
        {
            let mut v = lock(&self.visibility);
            if *v == visibility {
                return;
            }
            *v = visibility;
        }
        self.events
            .emit(&RepoEvent::VisibilityChanged { visibility });
    }
}

fn fake_session(id: &str, visibility: SessionVisibility) -> Arc<dyn GovernedSession> {
    Arc::new(FakeSession {
        id: RepoId::parse(id).unwrap(),
        events: EventBus::new(),
        visibility: Mutex::new(visibility),
    })
}

fn visible(id: &str) -> Arc<dyn GovernedSession> {
    fake_session(id, SessionVisibility::Visible)
}

fn make(total_bytes: u64, max_cat_file_processes: usize) -> (FakeClock, ResourceGovernor) {
    let clock = FakeClock::new();
    let governor = ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes,
            max_cat_file_processes,
            background_after: ms(60_000),
        },
        Arc::new(clock.clone()),
    );
    (clock, governor)
}

// --- byte budget ------------------------------------------------------------------------------

#[test]
fn splits_the_budget_by_visibility_weight() {
    let (_, governor) = make(1100, 3);
    let _a = governor.register(&visible("a"));
    let _b = governor.register(&fake_session("b", SessionVisibility::Hidden));
    let _c = governor.register(&fake_session("c", SessionVisibility::Background));
    // Weights 8 : 2 : 1 of 1100 bytes.
    assert_eq!(governor.budget_for("a").limit(), 800);
    assert_eq!(governor.budget_for("b").limit(), 200);
    assert_eq!(governor.budget_for("c").limit(), 100);
}

#[test]
fn redistributes_bytes_when_visibility_changes() {
    let (_, governor) = make(1000, 3);
    let a = visible("a");
    let b = visible("b");
    let _ra = governor.register(&a);
    let _rb = governor.register(&b);
    assert_eq!(governor.budget_for("a").limit(), 500);
    a.set_visibility(SessionVisibility::Hidden);
    assert_eq!(governor.budget_for("a").limit(), 200);
    assert_eq!(governor.budget_for("b").limit(), 800);
    b.set_visibility(SessionVisibility::Hidden);
    a.set_visibility(SessionVisibility::Visible);
    assert_eq!(governor.budget_for("a").limit(), 800);
    assert_eq!(governor.budget_for("b").limit(), 200);
}

struct Held {
    slice: ByteBudgetSlice,
    bytes: AtomicU64,
}

impl ByteConsumer for Held {
    fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::SeqCst)
    }

    fn evict(&self) -> bool {
        let held = self.bytes.swap(0, Ordering::SeqCst);
        if held == 0 {
            return false;
        }
        self.slice.free(held);
        true
    }
}

#[test]
fn shrinking_a_slice_evicts_from_the_caches_attached_to_it() {
    let (_, governor) = make(1000, 3);
    let a = visible("a");
    let _ra = governor.register(&a);
    let _rb = governor.register(&visible("b"));
    let slice = governor.budget_for("a");
    let held = Arc::new(Held {
        slice: slice.clone(),
        bytes: AtomicU64::new(0),
    });
    let _attachment = slice.attach(&held);
    assert!(slice.acquire(400, None));
    held.bytes.store(400, Ordering::SeqCst);
    a.set_visibility(SessionVisibility::Hidden);
    assert!(slice.used() <= slice.limit());
    assert_eq!(held.bytes(), 0);
}

#[test]
fn releasing_a_session_gives_its_bytes_to_the_others() {
    let (_, governor) = make(1000, 3);
    let a = visible("a");
    let ra = governor.register(&a);
    let _rb = governor.register(&visible("b"));
    // `Release` is consumed by `release()`: a second release cannot happen.
    ra.release();
    assert_eq!(governor.budget_for("b").limit(), 1000);
    let ids: Vec<String> = governor
        .stats()
        .sessions
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, ["b"]);
    // Visibility changes of a released session are no longer tracked.
    a.set_visibility(SessionVisibility::Hidden);
    assert_eq!(governor.budget_for("b").limit(), 1000);
}

#[test]
fn budget_for_before_register_creates_a_visible_weight_slice() {
    let (_, governor) = make(900, 3);
    let slice = governor.budget_for("early");
    assert_eq!(
        slice.weight(),
        visibility_weight(SessionVisibility::Visible)
    );
    assert_eq!(slice.limit(), 900);
    assert_eq!(governor.budget_for("early"), slice);
}

#[test]
fn registering_the_same_session_again_keeps_one_subscription() {
    let (_, governor) = make(1000, 3);
    let a = visible("a");
    let _r1 = governor.register(&a);
    let _r2 = governor.register(&a);
    assert_eq!(a.events().len(), 1);
}

// --- background demotion ----------------------------------------------------------------------

#[test]
fn demotes_a_session_hidden_for_background_after_ms() {
    let (clock, governor) = make(1200, 3);
    let a = visible("a");
    let _r = governor.register(&a);
    a.set_visibility(SessionVisibility::Hidden);
    clock.advance(ms(59_999));
    assert_eq!(a.visibility(), SessionVisibility::Hidden);
    clock.advance(ms(1));
    assert_eq!(a.visibility(), SessionVisibility::Background);
    assert_eq!(
        governor.budget_for("a").weight(),
        visibility_weight(SessionVisibility::Background)
    );
}

#[test]
fn showing_the_session_again_cancels_the_demotion() {
    let (clock, governor) = make(1200, 3);
    let a = fake_session("a", SessionVisibility::Hidden);
    let _r = governor.register(&a);
    clock.advance(ms(30_000));
    a.set_visibility(SessionVisibility::Visible);
    clock.advance(ms(60_000));
    assert_eq!(a.visibility(), SessionVisibility::Visible);
}

#[test]
fn release_cancels_the_demotion_timer() {
    let (clock, governor) = make(1200, 3);
    let a = fake_session("a", SessionVisibility::Hidden);
    governor.register(&a).release();
    clock.advance(ms(120_000));
    assert_eq!(a.visibility(), SessionVisibility::Hidden);
    assert_eq!(clock.pending_timers(), 0);
}

// --- cat-file processes -----------------------------------------------------------------------

#[test]
fn caps_the_processes_across_sessions() {
    let (_, governor) = make(1000, 2);
    let _ra = governor.register(&visible("a"));
    let _rb = governor.register(&visible("b"));
    let t1 = governor.try_acquire_cat_file("a");
    let t2 = governor.try_acquire_cat_file("b");
    assert!(t1.is_some());
    assert!(t2.is_some());
    assert!(governor.try_acquire_cat_file("a").is_none());
    assert_eq!(
        governor.stats().cat_file,
        CatFileStats { in_use: 2, max: 2 }
    );
    drop(t1);
    assert_eq!(governor.stats().cat_file.in_use, 1);
    assert!(governor.try_acquire_cat_file("a").is_some());
}

#[test]
fn a_background_session_gets_at_most_one() {
    let (_, governor) = make(1000, 4);
    let _r = governor.register(&fake_session("bg", SessionVisibility::Background));
    let first = governor.try_acquire_cat_file("bg");
    assert!(first.is_some());
    assert!(governor.try_acquire_cat_file("bg").is_none());
}

#[test]
fn releasing_a_session_returns_its_tokens_late_token_releases_are_no_ops() {
    let (_, governor) = make(1000, 2);
    let r = governor.register(&visible("a"));
    let t = governor.try_acquire_cat_file("a");
    let t2 = governor.try_acquire_cat_file("a");
    r.release();
    assert_eq!(governor.stats().cat_file.in_use, 0);
    drop(t);
    drop(t2);
    assert_eq!(governor.stats().cat_file.in_use, 0);
}

#[test]
fn a_zero_cap_hands_out_nothing() {
    let (_, governor) = make(1000, 0);
    assert!(governor.try_acquire_cat_file("a").is_none());
}

// `rejects an invalid cap (a configuration defect)` is waived: `max_cat_file_processes` is a
// `usize`, so a fractional or negative cap cannot be expressed (PARITY.md).

#[test]
fn reports_stats_per_session() {
    let (_, governor) = make(1000, 2);
    let _r = governor.register(&visible("a"));
    let _t = governor.try_acquire_cat_file("a");
    assert_eq!(
        governor.stats(),
        ResourceGovernorStats {
            total_bytes: 1000,
            used_bytes: 0,
            cat_file: CatFileStats { in_use: 1, max: 2 },
            sessions: vec![GovernedSessionStats {
                id: "a".to_owned(),
                visibility: Some(SessionVisibility::Visible),
                weight: 8,
                limit_bytes: 1000,
                used_bytes: 0,
                cat_file_in_use: 1,
            }],
        }
    );
    assert!(format!("{governor:?}").contains("ResourceGovernor"));
}
