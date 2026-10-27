//! The GPUI side of the store (TS `src/state/context.tsx`: `StoreProvider`, `useStore`,
//! `useAppState`).

use std::sync::Arc;

use gitaverse_kernel::Release;
use gitaverse_ui_model::{AppState, AppStore};
use gpui::{Context, Task};

/// An entity that wraps the shared [`AppStore`] and notifies its observers after every store
/// change (rust-coding-standards.md §15.2).
///
/// The store may change on any thread (its async work runs on the background executor), so its
/// listener only sends a wake-up over a channel; a foreground task drains the channel and calls
/// `cx.notify()` once per burst. Views hold an `Entity<StoreHandle>`, observe it
/// (`cx.observe(&store, |_, _, cx| cx.notify())`) and render from [`StoreHandle::state`].
pub struct StoreHandle {
    store: Arc<AppStore>,
    _subscription: Release,
    _forward: Task<()>,
}

impl StoreHandle {
    /// Wraps `store`; build it with `cx.new(|cx| StoreHandle::new(store, cx))`.
    pub fn new(store: Arc<AppStore>, cx: &mut Context<'_, Self>) -> Self {
        let (wake, woken) = async_channel::unbounded::<()>();
        let subscription = store.subscribe(move || {
            // Only fails once the handle (and its receiver) is gone.
            let _ = wake.try_send(());
        });
        let forward = cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                while woken.try_recv().is_ok() {}
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            store,
            _subscription: subscription,
            _forward: forward,
        }
    }

    /// The store, for actions.
    pub fn store(&self) -> &Arc<AppStore> {
        &self.store
    }

    /// The current state (TS `useAppState`).
    pub fn state(&self) -> Arc<AppState> {
        self.store.state()
    }
}

impl std::fmt::Debug for StoreHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreHandle").finish_non_exhaustive()
    }
}
