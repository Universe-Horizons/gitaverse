//! The root items of `local-stack.ts` that need no repository: `real_clock` and
//! `visible_state` (TS covers them through the integration tests that use them).

#![allow(
    clippy::unwrap_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use std::collections::BTreeMap;
use std::time::Duration;

use gitaverse_application_testing::{real_clock, visible_state};
use gitaverse_git_fixtures::{HeadState, ObservableState};
use gitaverse_kernel::{TimerSource, deferred};
use gitaverse_ports::ClockPort;

#[test]
fn visible_state_drops_only_our_own_refs() {
    let s = ObservableState {
        head: HeadState::branch("refs/heads/main", "a".repeat(40)),
        refs: BTreeMap::from([
            ("refs/heads/main".to_owned(), "a".repeat(40)),
            ("refs/gitaverse/undo".to_owned(), "b".repeat(40)),
            ("refs/gitaversex".to_owned(), "c".repeat(40)),
        ]),
        index: Vec::new(),
        tracked_hashes: BTreeMap::new(),
    };
    let v = visible_state(s.clone());
    assert_eq!(
        v.refs.keys().collect::<Vec<_>>(),
        ["refs/gitaversex", "refs/heads/main"]
    );
    assert_eq!(v.head, s.head);
}

#[test]
fn real_clock_is_shared_and_runs_timers_in_real_time() {
    let clock = real_clock();
    let before = clock.monotonic();
    let (resolve, wait) = deferred::<()>();
    let _timer = TimerSource::set_timeout(
        &real_clock(),
        Duration::from_millis(5),
        Box::new(move || {
            resolve.resolve(());
        }),
    );
    smol::block_on(wait).unwrap();
    assert!(clock.monotonic() >= before + Duration::from_millis(5));
    assert!(clock.now() > Duration::ZERO);
}
