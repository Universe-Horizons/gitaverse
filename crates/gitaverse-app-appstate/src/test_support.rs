//! Shared test setup for the app-state tests (port of `appstate/__fixtures__/harness.ts`).

use std::sync::{Arc, Mutex};

use gitaverse_kernel::{BoxFuture, CallOptions, Release, Result};
use gitaverse_ports::{DocumentStorePort, VersionedDocument};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore};
use serde_json::Value;

use crate::{AppStateEvent, AppStateKey, AppStateService};

type Hook = Box<dyn Fn(&str) + Send + Sync>;

/// An [`InMemoryDocumentStore`] whose calls can be intercepted, the Rust form of the TS tests
/// that replace `store.read` / `store.write` on the instance.
pub(crate) struct HookedStore {
    pub(crate) inner: Arc<InMemoryDocumentStore>,
    /// Runs after every `read` (with the document name).
    after_read: Mutex<Option<Hook>>,
    /// Runs before every `write` (with the document name).
    before_write: Mutex<Option<Hook>>,
}

impl HookedStore {
    pub(crate) fn new(inner: Arc<InMemoryDocumentStore>) -> Self {
        Self {
            inner,
            after_read: Mutex::new(None),
            before_write: Mutex::new(None),
        }
    }

    pub(crate) fn set_after_read(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        *self.after_read.lock().unwrap() = Some(Box::new(hook));
    }

    pub(crate) fn set_before_write(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        *self.before_write.lock().unwrap() = Some(Box::new(hook));
    }
}

impl DocumentStorePort for HookedStore {
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<VersionedDocument>>> {
        Box::pin(async move {
            let r = self.inner.read(name, opts).await;
            if let Some(hook) = self.after_read.lock().unwrap().as_ref() {
                hook(name);
            }
            r
        })
    }

    fn write<'a>(
        &'a self,
        name: &'a str,
        doc: &'a Value,
        expected_version: Option<u64>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        Box::pin(async move {
            if let Some(hook) = self.before_write.lock().unwrap().as_ref() {
                hook(name);
            }
            self.inner.write(name, doc, expected_version, opts).await
        })
    }

    fn watch(&self, name: &str, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        self.inner.watch(name, callback)
    }

    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.append_line(name, line, opts)
    }

    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        self.inner.read_lines(name, opts)
    }
}

pub(crate) struct Harness {
    pub(crate) store: Arc<InMemoryDocumentStore>,
    pub(crate) hooks: Arc<HookedStore>,
    pub(crate) clock: Arc<FakeClock>,
    pub(crate) service: AppStateService,
}

/// A service over a fresh store and clock.
pub(crate) fn harness() -> Harness {
    harness_on(
        Arc::new(InMemoryDocumentStore::new()),
        Arc::new(FakeClock::new()),
    )
}

/// A service over `store` and `clock` (a second instance on the same store).
pub(crate) fn harness_on(store: Arc<InMemoryDocumentStore>, clock: Arc<FakeClock>) -> Harness {
    let hooks = Arc::new(HookedStore::new(Arc::clone(&store)));
    let service = AppStateService::new(
        Arc::clone(&hooks) as Arc<dyn DocumentStorePort>,
        Arc::clone(&clock) as Arc<dyn gitaverse_ports::ClockPort>,
    );
    Harness {
        store,
        hooks,
        clock,
        service,
    }
}

/// Default call options.
pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}

/// Options whose token is already cancelled.
pub(crate) fn cancelled() -> CallOptions {
    let opts = CallOptions::default();
    opts.cancel.cancel();
    opts
}

/// Processes the store notifications the service has seen (the TS `settle()`: TS reloaded in
/// queued microtasks).
pub(crate) fn settle(service: &AppStateService) {
    futures_lite::future::block_on(service.reload_pending());
}

/// Records the keys of every `appstate.changed` event.
pub(crate) struct Tracked {
    seen: Arc<Mutex<Vec<Vec<AppStateKey>>>>,
    _sub: Release,
}

impl Tracked {
    pub(crate) fn seen(&self) -> Vec<Vec<AppStateKey>> {
        self.seen.lock().unwrap().clone()
    }
}

pub(crate) fn track(service: &AppStateService) -> Tracked {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let sub = service.events().on(move |e| {
        let AppStateEvent::Changed { keys } = e;
        sink.lock().unwrap().push(keys.clone());
    });
    Tracked { seen, _sub: sub }
}

/// Reads a stored document's JSON.
pub(crate) fn stored(store: &InMemoryDocumentStore, name: &str) -> Option<Value> {
    futures_lite::future::block_on(store.read(name, &o()))
        .unwrap()
        .map(|d| d.doc)
}
