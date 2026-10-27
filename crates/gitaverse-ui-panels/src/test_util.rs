//! Helpers of the unit tests: the demo state, and a store over the fake bridge with the
//! repository `shop` open (TS `AppReal.test.tsx` `openShop`).

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::test_support::{FakeBridge, ManualExecutor, snapshot};
use gitaverse_ui_model::{AppState, AppStore, GitBridge, RepoSnapshot, StoreDeps, initial_state};

/// The demo window's state (TS `initialState(false)`).
pub(crate) fn demo() -> AppState {
    initial_state(false)
}

/// A store, its executor and clock: the demo without a bridge, the start screen with one.
pub(crate) struct Fixture {
    pub(crate) store: Arc<AppStore>,
    pub(crate) ex: ManualExecutor,
    pub(crate) clock: FakeClock,
}

impl Fixture {
    pub(crate) fn new(bridge: Option<Arc<FakeBridge>>) -> Self {
        let clock = FakeClock::starting_at(
            Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
            Duration::ZERO,
        );
        let ex = ManualExecutor::new();
        let store = AppStore::new(StoreDeps {
            clock: Arc::new(clock.clone()),
            bridge: bridge.map(|b| b as Arc<dyn GitBridge>),
            spawn: ex.spawner(),
        });
        Self { store, ex, clock }
    }

    /// Advances the clock and runs what became ready.
    pub(crate) fn advance(&self, ms: u64) {
        self.clock.advance_ms(ms);
        self.ex.settle();
    }

    pub(crate) fn state(&self) -> Arc<AppState> {
        self.store.state()
    }
}

/// A window with the repository `shop` open (optionally another snapshot of it).
pub(crate) fn shop(snap: Option<RepoSnapshot>) -> Fixture {
    let bridge = FakeBridge::new();
    if let Some(snap) = snap {
        bridge.lock().snap = snap;
    }
    let f = Fixture::new(Some(bridge));
    f.ex.run(f.store.open_repository("/home/ana/code/shop"));
    f
}

/// The default `shop` snapshot.
pub(crate) fn shop_snapshot() -> RepoSnapshot {
    snapshot()
}
