//! `DocumentSlot`: one versioned JSON document over `DocumentStorePort` with optimistic
//! concurrency, corrupt-document quarantine and external-change reload. It is the persistence
//! building block of every settings document (the same rules as `AppStateService`). Port of
//! `settings/internal/doc-slot.ts`.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Poll, Waker};

use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Message, Release, Result,
};
use gitaverse_ports::{ClockPort, DocumentStorePort};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::errors::{fail, invalid, millis};

/// Optimistic-concurrency retries before a write gives up with `Stale`.
const MAX_WRITE_ATTEMPTS: usize = 6;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A document type a slot stores: serde gives the structure (the zod object), `issue` the
/// rules beyond it (lengths, ranges, refinements).
pub(crate) trait SlotDoc:
    Clone + PartialEq + Serialize + DeserializeOwned + Send + Sync + 'static
{
    /// The first rule the document breaks, worded as zod words it.
    fn issue(&self) -> Option<String>;
}

/// Construction options of [`DocumentSlot`].
pub(crate) struct SlotOptions<T> {
    pub(crate) store: Arc<dyn DocumentStorePort>,
    pub(crate) clock: Arc<dyn ClockPort>,
    /// Store document name (see `DocumentStorePort` naming rules).
    pub(crate) name: &'static str,
    /// Short label used in messages (`keybindings`, `profiles`).
    pub(crate) label: &'static str,
    /// The empty document (defaults), also used after a quarantine.
    pub(crate) empty: fn() -> T,
    /// The `schemaVersion` this build writes; newer stored documents are left untouched.
    pub(crate) current_version: u64,
}

struct SlotState<T> {
    value: T,
    /// The stored version the value corresponds to (`None`: not stored).
    version: Option<u64>,
    /// The next read must not trust `version` (TS stored `-1` for this after a `Stale`).
    forced: bool,
    /// Why the stored document must not be overwritten.
    blocked: Option<AppError>,
}

/// Store changes reported by the watchers of several slots and not yet reloaded. The watch
/// callbacks only record the slot and wake the service's `run` (libraries do not spawn).
#[derive(Default)]
pub(crate) struct Pending {
    inner: Mutex<PendingInner>,
}

#[derive(Default)]
struct PendingInner {
    ids: Vec<usize>,
    wakers: Vec<Waker>,
    closed: bool,
}

impl Pending {
    fn mark(&self, id: usize) {
        let wakers = {
            let mut p = lock(&self.inner);
            if p.closed {
                return;
            }
            if !p.ids.contains(&id) {
                p.ids.push(id);
            }
            std::mem::take(&mut p.wakers)
        };
        wakers.into_iter().for_each(Waker::wake);
    }

    /// The next slot to reload, oldest report first.
    pub(crate) fn next(&self) -> Option<usize> {
        let mut p = lock(&self.inner);
        (!p.ids.is_empty()).then(|| p.ids.remove(0))
    }

    /// Ends [`wait`](Self::wait) for good and forgets the reports.
    pub(crate) fn close(&self) {
        let wakers = {
            let mut p = lock(&self.inner);
            p.closed = true;
            p.ids.clear();
            std::mem::take(&mut p.wakers)
        };
        wakers.into_iter().for_each(Waker::wake);
    }

    fn wait(&self) -> impl Future<Output = ()> + Send + '_ {
        futures_lite::future::poll_fn(move |cx| {
            let mut p = lock(&self.inner);
            if p.closed || !p.ids.is_empty() {
                return Poll::Ready(());
            }
            if !p.wakers.iter().any(|w| w.will_wake(cx.waker())) {
                p.wakers.push(cx.waker().clone());
            }
            Poll::Pending
        })
    }

    /// Waits for a report; `false` when `cancel` fired or the set was closed.
    pub(crate) async fn wait_until(&self, cancel: &CancellationToken) -> bool {
        let woke = futures_lite::future::or(
            async {
                self.wait().await;
                true
            },
            async {
                cancel.cancelled().await;
                false
            },
        )
        .await;
        woke && !lock(&self.inner).closed
    }
}

/// One versioned document.
///
/// - Writes are serialised per slot; the in-memory copy is replaced only after a successful
///   write.
/// - On `Stale` the document is re-read (another instance won) and the mutation re-applied.
/// - A document that fails validation is copied to `<name>.corrupt-<time>` and the slot falls
///   back to defaults; the failure is reported once by [`load`](Self::load) as `ParseError`.
/// - A document with a newer `schemaVersion`, or one the store cannot parse as JSON, blocks
///   writes (`Unsupported` / `ParseError`) so it is never overwritten.
pub(crate) struct DocumentSlot<T> {
    o: SlotOptions<T>,
    state: Mutex<SlotState<T>>,
    /// Serialises loads, updates and reloads (the TS promise queue).
    queue: async_lock::Mutex<()>,
    watch: Mutex<Option<Release>>,
    disposed: AtomicBool,
}

impl<T: SlotDoc> DocumentSlot<T> {
    pub(crate) fn new(o: SlotOptions<T>) -> Self {
        let value = (o.empty)();
        Self {
            o,
            state: Mutex::new(SlotState {
                value,
                version: None,
                forced: false,
                blocked: None,
            }),
            queue: async_lock::Mutex::new(()),
            watch: Mutex::new(None),
            disposed: AtomicBool::new(false),
        }
    }

    /// A copy of the current in-memory document.
    pub(crate) fn value(&self) -> T {
        lock(&self.state).value.clone()
    }

    /// Reads the current in-memory document.
    pub(crate) fn with_value<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        f(&lock(&self.state).value)
    }

    /// Reads the document from the store; whether the in-memory value changed.
    ///
    /// Errors: `Io` (or another store code) on read failures, `ParseError` / `Unsupported`
    /// when the stored document was unusable (the slot then holds defaults).
    pub(crate) async fn load(&self, opts: &CallOptions) -> Result<bool> {
        let _queue = self.queue.lock().await;
        self.read(opts).await
    }

    /// Reports store changes of this document (also by other processes) to `pending` as `id`;
    /// the owner then calls [`reload`](Self::reload). Idempotent.
    pub(crate) fn watch(&self, pending: &Arc<Pending>, id: usize) {
        let mut watch = lock(&self.watch);
        if watch.is_some() || self.disposed.load(Ordering::SeqCst) {
            return;
        }
        let pending = Arc::clone(pending);
        *watch = Some(
            self.o
                .store
                .watch(self.o.name, Box::new(move || pending.mark(id))),
        );
    }

    /// Re-reads after a store change: `None` once disposed, else whether the value changed
    /// (`Err` for a failed reload, as TS passed it to the watcher).
    pub(crate) async fn reload(&self) -> Option<Result<bool>> {
        if self.disposed.load(Ordering::SeqCst) {
            return None;
        }
        let _queue = self.queue.lock().await;
        let r = self.read(&CallOptions::default()).await;
        if self.disposed.load(Ordering::SeqCst) {
            return None;
        }
        Some(r)
    }

    /// Stops watching. Idempotent.
    pub(crate) fn dispose(&self) {
        self.disposed.store(true, Ordering::SeqCst);
        let watch = lock(&self.watch).take();
        drop(watch);
    }

    /// Applies `f` to the current document and stores the result; whether anything changed.
    ///
    /// Errors: those of `f`; `InvalidArgument` when the result breaks the schema; `Stale` after
    /// repeated write conflicts; `Cancelled`; the blocking error; the store's write errors.
    pub(crate) async fn update(
        &self,
        mut f: impl FnMut(&T) -> Result<T> + Send,
        opts: &CallOptions,
    ) -> Result<bool> {
        let _queue = self.queue.lock().await;
        for attempt in 0..MAX_WRITE_ATTEMPTS {
            opts.cancel.check()?;
            let (current, version) = {
                let s = lock(&self.state);
                if let Some(blocked) = &s.blocked {
                    return Err(blocked.clone());
                }
                (s.value.clone(), s.version)
            };
            let proposed = f(&current)?;
            if proposed == current {
                return Ok(false);
            }
            let value = match proposed.issue() {
                Some(reason) => Err(reason),
                None => serde_json::to_value(&proposed).map_err(|e| e.to_string()),
            }
            .map_err(|reason| self.invalid_document(&reason))?;
            match self.o.store.write(self.o.name, &value, version, opts).await {
                Ok(v) => {
                    let mut s = lock(&self.state);
                    s.value = proposed;
                    s.version = Some(v);
                    s.forced = false;
                    return Ok(true);
                }
                Err(e) if e.code() != ErrorCode::Stale => return Err(e),
                Err(_) => {}
            }
            tracing::debug!(
                module = "settings",
                document = self.o.label,
                attempt,
                "settings write stale; reloading"
            );
            // Force the re-read to take the stored document.
            lock(&self.state).forced = true;
            self.read(opts).await?;
        }
        Err(fail(
            ErrorCode::Stale,
            Message::new(
                "error.settings.stale",
                "The saved {label} keeps changing; try again.",
            )
            .with_param("label", self.o.label),
        ))
    }

    fn invalid_document(&self, reason: &str) -> AppError {
        invalid(
            Message::new(
                "error.settings.invalid-document",
                "The {label} document is not valid: {reason}",
            )
            .with_param("label", self.o.label)
            .with_param("reason", reason),
        )
    }

    /// Structure (serde) and rules (`issue`) of a stored document.
    pub(crate) fn parse(value: &Value) -> std::result::Result<T, String> {
        let doc: T = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        match doc.issue() {
            Some(reason) => Err(reason),
            None => Ok(doc),
        }
    }

    async fn read(&self, opts: &CallOptions) -> Result<bool> {
        let SlotOptions {
            store,
            name,
            label,
            current_version,
            empty,
            ..
        } = &self.o;
        let stored = match store.read(name, opts).await {
            Ok(stored) => stored,
            Err(e) => {
                if e.code() == ErrorCode::ParseError {
                    lock(&self.state).blocked = Some(e.clone());
                }
                return Err(e);
            }
        };
        let Some(stored) = stored else {
            let mut s = lock(&self.state);
            let empty = empty();
            let changed = s.blocked.is_some() || s.value != empty;
            s.blocked = None;
            s.value = empty;
            s.version = None;
            s.forced = false;
            return Ok(changed);
        };
        {
            let mut s = lock(&self.state);
            if !s.forced && s.version == Some(stored.version) && s.blocked.is_none() {
                return Ok(false);
            }
            s.blocked = None;
        }
        if is_newer(&stored.doc, *current_version) {
            let error = fail(
                ErrorCode::Unsupported,
                Message::new(
                    "error.settings.newer-document",
                    "The saved {label} was written by a newer version of the application.",
                )
                .with_param("label", *label),
            );
            lock(&self.state).blocked = Some(error.clone());
            return Err(error);
        }
        match Self::parse(&stored.doc) {
            Ok(doc) => {
                let mut s = lock(&self.state);
                let changed = s.value != doc;
                s.value = doc;
                s.version = Some(stored.version);
                s.forced = false;
                Ok(changed)
            }
            Err(reason) => {
                let error = fail(
                    ErrorCode::ParseError,
                    Message::new(
                        "error.settings.corrupt-document",
                        "The saved {label} is invalid: {reason}",
                    )
                    .with_param("label", *label)
                    .with_param("reason", reason),
                );
                let backup = format!("{name}.corrupt-{}", millis(self.o.clock.now()));
                match store.write(&backup, &stored.doc, None, opts).await {
                    Ok(_) => tracing::warn!(
                        module = "settings",
                        document = *label,
                        backup = backup.as_str(),
                        "settings document corrupt; using defaults"
                    ),
                    Err(e) => tracing::warn!(
                        module = "settings",
                        document = *label,
                        backupFailed = e.code().as_str(),
                        "settings document corrupt; using defaults"
                    ),
                }
                let mut s = lock(&self.state);
                s.value = empty();
                s.version = Some(stored.version);
                s.forced = false;
                Err(error)
            }
        }
    }
}

/// Whether the document's top-level numeric `schemaVersion` is above `current`.
fn is_newer(doc: &Value, current: u64) -> bool {
    let Some(v) = doc
        .as_object()
        .and_then(|m| m.get("schemaVersion"))
        .and_then(Value::as_f64)
    else {
        return false;
    };
    v > u32::try_from(current).map_or(f64::MAX, f64::from)
}

#[cfg(test)]
#[path = "doc_slot_tests.rs"]
mod tests;
