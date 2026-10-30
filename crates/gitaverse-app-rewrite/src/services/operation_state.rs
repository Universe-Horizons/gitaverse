//! `OperationStateService` (F-090): the data of the in-progress banner (which operation, where
//! it stopped, the conflicted paths, branch-named sides and which of Continue / Skip / Abort
//! apply), a watch that reports changes, and the three actions. Port of
//! `rewrite/services/operation-state.ts`.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use futures_lite::future;

use gitaverse_app_commands::{CommandResult, OperationKind, RunOptions};
use gitaverse_app_session::{RepoEvent, RepositorySession};
use gitaverse_domain::{ChangeArea, Oid, RepositoryOperationState};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Release, Result};
use gitaverse_ports::{ConflictEntry, SequencerState};
use serde::Serialize;

use super::facade::{RewriteFacade, RewriteServiceDeps};
use super::notify::Notify;
use crate::internal::sides::{ConflictSides, read_sides};
use crate::types::{AbortResult, RewriteOperation, SequenceResult, SequencerParams};

/// Which banner actions apply (TS `BannerActions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct BannerActions {
    /// Something is in progress and nothing is conflicted (TS `continue`).
    #[serde(rename = "continue")]
    pub continue_operation: bool,
    /// A rebase, cherry-pick or revert is in progress (a merge cannot skip).
    pub skip: bool,
    /// Something is in progress.
    pub abort: bool,
}

/// Rebase progress (`current` of `total`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct BannerProgress {
    /// The step being applied (1-based).
    pub current: u32,
    /// The number of steps.
    pub total: u32,
}

/// The in-progress banner (TS `OperationBanner`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationBanner {
    /// The operation state.
    pub operation: RepositoryOperationState,
    /// Its kind (`none` when nothing is in progress).
    pub kind: RewriteOperation,
    /// The conflicted paths.
    pub conflicts: Vec<ConflictEntry>,
    /// Where a rebase stopped (`edit`, `break`, a failed pick).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<Oid>,
    /// Rebase progress when git reports it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<BannerProgress>,
    /// Remaining todo lines of an interactive rebase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining: Option<u32>,
    /// The side names.
    pub sides: ConflictSides,
    /// The actions that apply.
    pub actions: BannerActions,
}

/// The banner of a sequencer state (pure; TS `bannerOf`).
pub fn banner_of(state: &SequencerState, sides: &ConflictSides) -> OperationBanner {
    let op = &state.operation;
    let kind = RewriteOperation::of(op);
    let active = !matches!(kind, RewriteOperation::None | RewriteOperation::Bisect);
    let progress = match op {
        RepositoryOperationState::Rebase {
            current: Some(current),
            total: Some(total),
            ..
        } => Some(BannerProgress {
            current: *current,
            total: *total,
        }),
        _ => None,
    };
    OperationBanner {
        operation: op.clone(),
        kind,
        conflicts: state.conflicts.clone(),
        stopped_at: state.stopped_at.clone(),
        progress,
        remaining: state.remaining,
        sides: sides.clone(),
        actions: BannerActions {
            continue_operation: active && state.conflicts.is_empty(),
            skip: matches!(
                kind,
                RewriteOperation::Rebase | RewriteOperation::CherryPick | RewriteOperation::Revert
            ),
            abort: active,
        },
    }
}

/// True when two banners show the same thing (TS `sameBanner`).
pub fn same_banner(a: &OperationBanner, b: &OperationBanner) -> bool {
    a == b
}

/// Areas whose change may change the banner.
const BANNER_AREAS: [ChangeArea; 5] = [
    ChangeArea::OpState,
    ChangeArea::Index,
    ChangeArea::Head,
    ChangeArea::Refs,
    ChangeArea::Worktree,
];

/// Areas the side names depend on: HEAD, the refs naming it and the operation.
const SIDES_AREAS: [ChangeArea; 3] = [ChangeArea::Head, ChangeArea::Refs, ChangeArea::OpState];

/// The side names a watch read last, with what they were read for: the counters of
/// [`SIDES_AREAS`] before the read and the operation (Rust addition: TS read HEAD and every ref
/// again for each change, including a file saved in an editor).
struct SidesCache {
    generations: [u64; 3],
    operation: RepositoryOperationState,
    sides: ConflictSides,
}

/// Called with each distinct banner.
pub type BannerListener = Arc<dyn Fn(&OperationBanner) + Send + Sync>;

struct WatchShared {
    notify: Notify,
    cancel: Mutex<CancellationToken>,
    subscription: Mutex<Option<Release>>,
}

/// A banner watch (TS `watch` returned a `Release` and read in the background): the host
/// runs [`run`](Self::run) (libraries never spawn, rust-coding-standards.md §13.2) and calls
/// [`release`](Self::release) to stop; dropping the watch stops it too.
pub struct BannerWatch {
    service: OperationStateService,
    session: Arc<RepositorySession>,
    listener: BannerListener,
    shared: Arc<WatchShared>,
}

impl fmt::Debug for BannerWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BannerWatch")
            .field("stopped", &self.shared.notify.is_closed())
            .finish_non_exhaustive()
    }
}

impl BannerWatch {
    /// Reads the banner now and after every `repo.changed` of a relevant area, calling the
    /// listener once per distinct banner. Reads are serialised: changes during a read trigger
    /// one more. Read failures are logged and skipped; a panicking listener is logged
    /// (`banner listener threw`) and the watch goes on.
    ///
    /// Returns once released, or when `cancel` is cancelled (a read in flight is dropped; the
    /// watch stays subscribed and can be run again).
    pub async fn run(&self, cancel: CancellationToken) {
        if cancel.is_cancelled() {
            return;
        }
        future::or(self.watch_loop(), async {
            cancel.cancelled().await;
        })
        .await;
    }

    async fn watch_loop(&self) {
        let mut last: Option<OperationBanner> = None;
        let mut sides: Option<SidesCache> = None;
        while self.shared.notify.wait().await {
            let token = self
                .shared
                .cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let r = self
                .service
                .read(&self.session, &CallOptions::with_cancel(token), &mut sides)
                .await;
            if self.shared.notify.is_closed() {
                return;
            }
            match r {
                Err(e) => {
                    if e.code() != ErrorCode::Cancelled {
                        tracing::debug!(code = e.code().as_str(), "banner read failed");
                    }
                }
                Ok(banner) => {
                    if last.as_ref().is_none_or(|l| !same_banner(l, &banner)) {
                        // A listener boundary (rust-coding-standards.md §5.6): TS catches a
                        // throwing listener and logs it.
                        if catch_unwind(AssertUnwindSafe(|| (self.listener)(&banner))).is_err() {
                            tracing::error!("banner listener threw");
                        }
                        last = Some(banner);
                    }
                }
            }
        }
    }

    /// Stops watching (idempotent): an ongoing read is cancelled and [`run`](Self::run)
    /// returns.
    pub fn release(&self) {
        stop(&self.shared);
    }
}

fn stop(shared: &WatchShared) {
    if shared.notify.is_closed() {
        return;
    }
    shared.notify.close();
    shared
        .cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .cancel();
    let sub = shared
        .subscription
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    drop(sub);
}

impl Drop for BannerWatch {
    fn drop(&mut self) {
        stop(&self.shared);
    }
}

/// The operation in progress and its actions.
#[derive(Debug, Clone)]
pub struct OperationStateService {
    facade: RewriteFacade,
}

impl OperationStateService {
    /// A service over `deps`.
    pub fn new(deps: &RewriteServiceDeps) -> Self {
        Self {
            facade: RewriteFacade::new(deps),
        }
    }

    /// The banner now (`kind: none` when nothing is in progress).
    ///
    /// # Errors
    ///
    /// `Unsupported` without rewrite ports; the engine's errors.
    pub async fn get(
        &self,
        session: &Arc<RepositorySession>,
        o: &CallOptions,
    ) -> Result<OperationBanner> {
        self.read(session, o, &mut None).await
    }

    /// [`get`](Self::get), reusing the side names of `cache` while HEAD, the refs and the
    /// operation are as they were when it was read; a fresh read is stored in it.
    async fn read(
        &self,
        session: &Arc<RepositorySession>,
        o: &CallOptions,
        cache: &mut Option<SidesCache>,
    ) -> Result<OperationBanner> {
        let ports = self.facade.ports(session)?;
        // Before the reads: a change while they run makes the next read start over.
        let seen = session.generations.current();
        let generations = SIDES_AREAS.map(|a| seen.get(a));
        let state = ports.sequencer.state(&session.info, o).await?;
        let kept = cache
            .as_ref()
            .filter(|c| c.generations == generations && c.operation == state.operation);
        if let Some(c) = kept {
            return Ok(banner_of(&state, &c.sides));
        }
        let sides = read_sides(session, &state.operation, o).await?;
        let banner = banner_of(&state, &sides);
        *cache = Some(SidesCache {
            generations,
            operation: state.operation,
            sides,
        });
        Ok(banner)
    }

    /// A watch that calls `listener` with the banner now and whenever it changes after a
    /// `repo.changed` of the session; the host runs [`BannerWatch::run`].
    pub fn watch(
        &self,
        session: &Arc<RepositorySession>,
        listener: impl Fn(&OperationBanner) + Send + Sync + 'static,
    ) -> BannerWatch {
        let shared = Arc::new(WatchShared {
            notify: Notify::pending(),
            cancel: Mutex::new(CancellationToken::new()),
            subscription: Mutex::new(None),
        });
        let weak = Arc::downgrade(&shared);
        let off = session.events.on(move |e| {
            if let RepoEvent::Changed(c) = e
                && c.areas.iter().any(|a| BANNER_AREAS.contains(a))
                && let Some(shared) = weak.upgrade()
            {
                shared.notify.notify();
            }
        });
        *shared
            .subscription
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(off);
        BannerWatch {
            service: self.clone(),
            session: Arc::clone(session),
            listener: Arc::new(listener),
            shared,
        }
    }

    async fn sequencer_command<R: serde::de::DeserializeOwned>(
        &self,
        session: &Arc<RepositorySession>,
        command_type: &str,
        expect: Option<OperationKind>,
        o: &RunOptions,
    ) -> Result<CommandResult<R>> {
        self.facade
            .command(session, command_type, &SequencerParams { expect }, o)
            .await
    }

    /// Continues the operation in progress (`expect`: the kind the banner showed). TS
    /// `continue`.
    ///
    /// # Errors
    ///
    /// The `rewrite.continue` command's errors (`Stale` when another operation is in
    /// progress than `expect`).
    pub async fn continue_operation(
        &self,
        session: &Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &RunOptions,
    ) -> Result<CommandResult<SequenceResult>> {
        self.sequencer_command(session, "rewrite.continue", expect, o)
            .await
    }

    /// Skips the commit the operation stopped at.
    ///
    /// # Errors
    ///
    /// The `rewrite.skip` command's errors.
    pub async fn skip(
        &self,
        session: &Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &RunOptions,
    ) -> Result<CommandResult<SequenceResult>> {
        self.sequencer_command(session, "rewrite.skip", expect, o)
            .await
    }

    /// Aborts the operation in progress (the state before it comes back).
    ///
    /// # Errors
    ///
    /// The `rewrite.abort` command's errors.
    pub async fn abort(
        &self,
        session: &Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &RunOptions,
    ) -> Result<CommandResult<AbortResult>> {
        self.sequencer_command(session, "rewrite.abort", expect, o)
            .await
    }
}
