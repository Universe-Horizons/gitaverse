//! `UndoJournal`: the per-worktree JSONL journal of undoable commands, and undo/redo on top of
//! it (architecture.md §13; port of `commands/journal.ts`).
//!
//! Storage (through `DocumentStorePort`, names relative to the store):
//! - `undo-journal/<identity>/<worktree>/head`: `{ v: 1, segment: n }`, the current segment;
//! - `undo-journal/<identity>/<worktree>/<n>.jsonl`: a header line, then entry and marker
//!   lines.
//!
//! Appends are durable line appends. `prune` writes the kept lines to a new segment and moves
//! the `head` document compare-and-swap; the old segment is left behind (the port has no
//! delete).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_app_session::{RepoWriteOptions, RepositorySession};
use gitaverse_domain::{ChangeArea, Oid, RefName};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{ClockPort, DocumentStorePort, FileSystemPort};
use serde_json::{Value, json};

use crate::handler::{CommandContext, PreparedCommand};
use crate::internal::identity::{pin_identity, read_identity, worktree_key};
use crate::internal::refs_blob::{RefsContent, RefsMode};
use crate::internal::state::{RefScope, TransitionOptions, read_state, transition, verify_at};
use crate::internal::step::{StepBody, StepKind, StepOutcome, StepRunner, StepSpec};
use crate::internal::support::command_error;
use crate::journal_schema::{EntryLine, JournalLine, parse_journal, replay_journal};
use crate::snapshot_store::{SnapshotRefs, SnapshotSpec};
use crate::types::{
    CommandResult, EntryStatus, JournalEntry, RecordedHead, RecordedMessage, RecordedState,
    RepoSnapshot, Warning,
};

const DAY_MS: f64 = 86_400_000.0;

/// What `prune` keeps: the newest `count` entries, optionally only those at most `days` old.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JournalKeep {
    /// How many entries.
    pub count: usize,
    /// Maximum age in days (fractions allowed).
    pub days: Option<f64>,
}

#[derive(Debug, Clone)]
struct Location {
    identity: String,
    worktree: String,
    head: String,
}

struct Loaded {
    segment: u64,
    head_version: Option<u64>,
    entries: Vec<JournalEntry>,
    /// The segment has a header line.
    has_header: bool,
}

struct Cached {
    loc: Location,
    entries: Vec<JournalEntry>,
}

/// Cache key of a session's journal: its id and its git dir. Linked worktrees share the
/// repository id, and an id freed by a closed session is reused by the next worktree opened, so
/// the id alone could hand one worktree another's journal.
fn cache_key(session: &RepositorySession) -> String {
    format!("{}\0{}", session.id, session.info.git_dir)
}

fn segment_name(loc: &Location, n: u64) -> String {
    format!("undo-journal/{}/{}/{n}.jsonl", loc.identity, loc.worktree)
}

/// Areas an undo or redo of `entry` may change.
fn step_touches(entry: &JournalEntry) -> Vec<ChangeArea> {
    let mut out: Vec<ChangeArea> = Vec::new();
    for a in entry
        .touches
        .iter()
        .copied()
        .chain([ChangeArea::Refs, ChangeArea::Head])
    {
        if !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// The ref scope a snapshot was taken with.
fn scope_of(content: &RefsContent) -> Result<SnapshotRefs> {
    if content.mode == RefsMode::All {
        return Ok(SnapshotRefs::All);
    }
    let names = content
        .refs
        .keys()
        .map(|n| RefName::parse(n))
        .collect::<Result<Vec<_>>>()?;
    Ok(SnapshotRefs::Names(names))
}

fn ref_scope(refs: &SnapshotRefs) -> RefScope {
    match refs {
        SnapshotRefs::All => RefScope::All,
        SnapshotRefs::Names(names) => {
            RefScope::Names(names.iter().map(|n| n.as_str().to_owned()).collect())
        }
    }
}

/// The pre-command state recorded by a snapshot, restricted like `after`.
fn before_state(
    snap: &RepoSnapshot,
    refs: &BTreeMap<String, Option<Oid>>,
    after: &RecordedState,
) -> RecordedState {
    // A list-mode snapshot records exactly the refs the command declared; HEAD may have moved
    // to another branch whose ref is then in neither state, which `transition` leaves alone.
    let mut merged: BTreeMap<String, Option<String>> = refs
        .iter()
        .map(|(k, v)| (k.clone(), v.as_ref().map(|o| o.as_str().to_owned())))
        .collect();
    if snap.refs_mode == RefsMode::All {
        for name in after.refs.keys() {
            merged.entry(name.clone()).or_insert(None);
        }
    }
    RecordedState {
        head: RecordedHead::of(&snap.head),
        refs: merged,
        index_tree: snap.index_tree.as_ref().map(|t| t.as_str().to_owned()),
    }
}

fn entry_line(e: &JournalEntry) -> JournalLine {
    JournalLine::Entry(Box::new(EntryLine {
        id: e.id.clone(),
        at: e.at,
        entry_type: e.entry_type.clone(),
        params: e.params.clone(),
        description: e.description.clone(),
        touches: e.touches.clone(),
        snapshot: e.snapshot.clone(),
        snapshot_commit: e.snapshot_commit.clone(),
        result: e.result.clone(),
        after: e.after.clone(),
    }))
}

fn json_line(line: &JournalLine) -> Result<String> {
    serde_json::to_string(line).map_err(|e| {
        command_error(
            ErrorCode::Internal,
            "commands.internal",
            "An unexpected error occurred while running the command.",
        )
        .with_cause(&e)
    })
}

/// The CAS data an entry needs to be undone or redone.
fn undoable(e: &JournalEntry) -> Result<(RecordedState, String)> {
    match (&e.after, &e.snapshot) {
        (Some(after), Some(snapshot)) => Ok((after.clone(), snapshot.clone())),
        _ => Err(AppError::new(
            ErrorCode::PreconditionFailed,
            Message::new(
                "commands.journal.notUndoable",
                "This entry was recorded without the data needed to undo it safely.",
            ),
        )
        .with_detail("entry", e.id.as_str())),
    }
}

fn invalid_stored(e: &JournalEntry) -> AppError {
    command_error(
        ErrorCode::PreconditionFailed,
        "commands.journal.invalidParams",
        "The recorded command parameters are no longer valid.",
    )
    .with_detail("entry", e.id.as_str())
}

fn now_ms(clock: &dyn ClockPort) -> u64 {
    u64::try_from(clock.now().as_millis()).unwrap_or(u64::MAX)
}

/// The undo journal. One instance serves every session; entries are cached per session and
/// re-read from the store before every change, so several instances (or processes) sharing a
/// store see each other's appends. Logging goes to `tracing` (TS `UndoJournalOptions.logger`).
pub struct UndoJournal {
    store: Arc<dyn DocumentStorePort>,
    clock: Arc<dyn ClockPort>,
    fs: Arc<dyn FileSystemPort>,
    cache: Mutex<HashMap<String, Cached>>,
}

impl fmt::Debug for UndoJournal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UndoJournal")
            .field("cached", &self.cache().len())
            .finish_non_exhaustive()
    }
}

impl UndoJournal {
    /// A journal over `store`. `fs` reads the repository identity (`realpath`,
    /// `.git/gitaverse/id`).
    pub fn new(
        store: Arc<dyn DocumentStorePort>,
        clock: Arc<dyn ClockPort>,
        fs: Arc<dyn FileSystemPort>,
    ) -> Self {
        Self {
            store,
            clock,
            fs,
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn cache(&self) -> MutexGuard<'_, HashMap<String, Cached>> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Entries of the session's worktree, oldest first, as last loaded (empty before `load`).
    pub fn entries(&self, session: &RepositorySession) -> Vec<JournalEntry> {
        self.cache()
            .get(&cache_key(session))
            .map(|c| c.entries.clone())
            .unwrap_or_default()
    }

    /// (Re)reads the session's journal from the store.
    ///
    /// # Errors
    ///
    /// `ParseError` for a journal written by a newer version or an unreadable head, the store's
    /// and file system's errors.
    pub async fn load(
        &self,
        session: &RepositorySession,
        opts: &CallOptions,
    ) -> Result<Vec<JournalEntry>> {
        let loc = self.location(session, opts).await?;
        let loaded = self.read(&loc, opts).await?;
        self.set_cache(session, loc, loaded.entries.clone());
        Ok(loaded.entries)
    }

    /// Repository identity: the id pinned in `.git/gitaverse/id` when present, else derived
    /// from `realpath(commonDir)`. Never writes.
    ///
    /// # Errors
    ///
    /// `Cancelled`/`Timeout`.
    pub async fn repo_identity(
        &self,
        session: &RepositorySession,
        opts: &CallOptions,
    ) -> Result<String> {
        read_identity(&*self.fs, &session.info, opts).await
    }

    /// Appends `e` (a `Done` entry) durably. The first append pins the repository identity in
    /// `.git/gitaverse/id`. Discards the redo branch (every `Undone` entry).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an entry that is not `Done`, `ParseError` when the journal was
    /// written by a newer version, `Io`/`Stale` from the store.
    pub async fn append(
        &self,
        session: &RepositorySession,
        e: &JournalEntry,
        opts: &CallOptions,
    ) -> Result<()> {
        if e.status != EntryStatus::Done {
            return Err(command_error(
                ErrorCode::InvalidArgument,
                "commands.journal.notDone",
                "Only done entries can be appended.",
            ));
        }
        let loc = self.location(session, opts).await?;
        if let Err(err) = pin_identity(&*self.fs, &session.info, &loc.identity, opts).await {
            tracing::warn!(
                code = err.code().as_str(),
                "could not pin repository identity"
            );
        }
        let loaded = self.read(&loc, opts).await?;
        self.append_lines(session, &loc, &loaded, &[entry_line(e)], opts)
            .await
    }

    /// Undoes the newest `Done` entry through `executor` (lock, events, refresh): the
    /// handler's `undo`, or by default the snapshot state restored compare-and-swap (refs,
    /// HEAD, index when captured, backed-up worktree files).
    ///
    /// # Errors
    ///
    /// `NotFound` when there is nothing to undo or its snapshot was pruned,
    /// `PreconditionFailed` for an entry without CAS data (schema 1), `UndoConflict` when the
    /// repository changed since the command (nothing is changed), `Stale` when another process
    /// changed the journal meanwhile.
    pub async fn undo<S: StepRunner>(
        &self,
        session: &Arc<RepositorySession>,
        executor: &S,
        opts: &CallOptions,
    ) -> Result<CommandResult<JournalEntry>> {
        let loaded = self.load(session, opts).await?;
        let Some(target) = loaded
            .iter()
            .rev()
            .find(|x| x.status == EntryStatus::Done)
            .cloned()
        else {
            return Err(command_error(
                ErrorCode::NotFound,
                "commands.journal.nothingToUndo",
                "There is nothing to undo.",
            ));
        };
        undoable(&target)?;
        let description = Message::new(
            "commands.undo.step",
            format!("Undo: {}", target.description.fallback),
        )
        .with_param("entry", target.id.clone());
        let touches = step_touches(&target);
        let run: StepBody<'_, JournalEntry> = Box::new(move |ctx: CommandContext| {
            Box::pin(async move {
                self.in_step(
                    &ctx,
                    session,
                    &target,
                    EntryStatus::Done,
                    |current, after, id| self.undo_body(&ctx, executor, current, after, id),
                )
                .await
            })
        });
        executor
            .run_step(
                session,
                StepSpec {
                    kind: StepKind::Undo,
                    description,
                    touches,
                    run,
                },
                opts,
            )
            .await
    }

    async fn undo_body<S: StepRunner>(
        &self,
        ctx: &CommandContext,
        executor: &S,
        current: JournalEntry,
        after: RecordedState,
        snapshot_id: String,
    ) -> Result<Vec<JournalLine>> {
        let none = CallOptions::default();
        let snap = executor
            .snapshots()
            .read(ctx, &snapshot_id, current.snapshot_commit.as_deref(), &none)
            .await?;
        match executor.registry().get(&current.entry_type) {
            Some(handler) if handler.has_undo() => {
                let prepared = handler
                    .prepare(&current.params)
                    .map_err(|_| invalid_stored(&current))?;
                prepared.undo(ctx, &snap, &current.result).await?;
            }
            _ => {
                let refs = executor.snapshots().refs_of(ctx, &snap, &none).await?;
                let before = before_state(&snap, &refs.refs, &after);
                transition(
                    ctx,
                    &after,
                    &before,
                    &TransitionOptions {
                        index: snap.index_captured && current.touches.contains(&ChangeArea::Index),
                        worktree_from: snap.backup.clone().map(|b| (b, snap.backup_paths.clone())),
                        reason: format!("gitaverse: undo {}", current.entry_type),
                    },
                )
                .await?;
            }
        }
        Ok(vec![JournalLine::Undone {
            id: current.id,
            at: now_ms(&*self.clock),
        }])
    }

    /// Redoes the oldest `Undone` entry: the handler's `redo`; for commands that discard
    /// worktree data, the handler's `execute` again (after checking the repository is still at
    /// the pre-command state, with a fresh snapshot and backup); otherwise the recorded
    /// post-command state restored compare-and-swap.
    ///
    /// # Errors
    ///
    /// `NotFound` when there is nothing to redo, `UndoConflict` when the repository changed
    /// since the undo, the handler's precondition error when the command is re-executed.
    pub async fn redo<S: StepRunner>(
        &self,
        session: &Arc<RepositorySession>,
        executor: &S,
        opts: &CallOptions,
    ) -> Result<CommandResult<JournalEntry>> {
        let loaded = self.load(session, opts).await?;
        let Some(target) = loaded
            .iter()
            .find(|x| x.status == EntryStatus::Undone)
            .cloned()
        else {
            return Err(command_error(
                ErrorCode::NotFound,
                "commands.journal.nothingToRedo",
                "There is nothing to redo.",
            ));
        };
        undoable(&target)?;
        let description = Message::new(
            "commands.redo.step",
            format!("Redo: {}", target.description.fallback),
        )
        .with_param("entry", target.id.clone());
        let touches = step_touches(&target);
        let run: StepBody<'_, JournalEntry> = Box::new(move |ctx: CommandContext| {
            Box::pin(async move {
                self.in_step(
                    &ctx,
                    session,
                    &target,
                    EntryStatus::Undone,
                    |current, after, id| self.redo_body(&ctx, executor, current, after, id),
                )
                .await
            })
        });
        executor
            .run_step(
                session,
                StepSpec {
                    kind: StepKind::Redo,
                    description,
                    touches,
                    run,
                },
                opts,
            )
            .await
    }

    async fn redo_body<S: StepRunner>(
        &self,
        ctx: &CommandContext,
        executor: &S,
        current: JournalEntry,
        after: RecordedState,
        snapshot_id: String,
    ) -> Result<Vec<JournalLine>> {
        let none = CallOptions::default();
        let snap = executor
            .snapshots()
            .read(ctx, &snapshot_id, current.snapshot_commit.as_deref(), &none)
            .await?;
        let refs = executor.snapshots().refs_of(ctx, &snap, &none).await?;
        let before = before_state(&snap, &refs.refs, &after);
        let index = snap.index_captured && current.touches.contains(&ChangeArea::Index);
        let handler = executor.registry().get(&current.entry_type);
        let prepared: Option<Arc<dyn PreparedCommand>> = match &handler {
            Some(h) => Some(
                Arc::clone(h)
                    .prepare(&current.params)
                    .map_err(|_| invalid_stored(&current))?,
            ),
            None => None,
        };
        let redone = |at: u64| JournalLine::Redone {
            id: current.id.clone(),
            at,
            after: None,
            snapshot: None,
            snapshot_commit: None,
        };
        if let (Some(h), Some(p)) = (&handler, &prepared)
            && h.has_redo()
        {
            p.redo(ctx, &snap, &current.result).await?;
            return Ok(vec![redone(now_ms(&*self.clock))]);
        }
        if let Some(p) = &prepared
            && p.discards_worktree().is_some()
        {
            let scope = scope_of(&refs)?;
            return self
                .reexecute(
                    ctx,
                    executor,
                    p.as_ref(),
                    &current,
                    &before,
                    &after,
                    index,
                    scope,
                )
                .await;
        }
        transition(
            ctx,
            &before,
            &after,
            &TransitionOptions {
                index,
                worktree_from: None,
                reason: format!("gitaverse: redo {}", current.entry_type),
            },
        )
        .await?;
        Ok(vec![redone(now_ms(&*self.clock))])
    }

    /// Keeps the newest `keep.count` entries (and, with `keep.days`, only those at most that
    /// old); the redo branch is kept only when its entries are kept. No-op when nothing is
    /// dropped.
    ///
    /// # Errors
    ///
    /// `Stale` when another writer moved the journal meanwhile; the store's errors;
    /// `Cancelled`.
    pub async fn prune(
        &self,
        session: &RepositorySession,
        keep: JournalKeep,
        opts: &CallOptions,
    ) -> Result<()> {
        session
            .lock
            .write(
                |token| async move {
                    let o = CallOptions {
                        cancel: token,
                        ..opts.clone()
                    };
                    self.prune_locked(session, keep, &o).await
                },
                &RepoWriteOptions::default(),
                &CallOptions::with_cancel(opts.cancel.clone()),
            )
            .await
    }

    async fn prune_locked(
        &self,
        session: &RepositorySession,
        keep: JournalKeep,
        o: &CallOptions,
    ) -> Result<()> {
        let loc = self.location(session, o).await?;
        let loaded = self.read(&loc, o).await?;
        let all = loaded.entries;
        #[allow(
            clippy::cast_precision_loss,
            reason = "epoch milliseconds fit an f64 exactly"
        )]
        let cutoff = keep.days.map_or(f64::NEG_INFINITY, |d| {
            now_ms(&*self.clock) as f64 - d * DAY_MS
        });
        let first = all.len().saturating_sub(keep.count);
        #[allow(
            clippy::cast_precision_loss,
            reason = "epoch milliseconds fit an f64 exactly"
        )]
        let kept: Vec<JournalEntry> = all
            .iter()
            .enumerate()
            .filter(|(i, x)| *i >= first && x.at as f64 >= cutoff)
            .map(|(_, x)| x.clone())
            .collect();
        if kept.len() == all.len() {
            return Ok(());
        }
        let next = loaded.segment + 1;
        let mut lines = vec![Self::header(&loc, session)];
        lines.extend(kept.iter().map(entry_line));
        // Undone entries come after done ones (a new entry drops the redo branch), so marking
        // them newest first restores the stack.
        for x in kept.iter().rev() {
            if x.status == EntryStatus::Undone {
                lines.push(JournalLine::Undone {
                    id: x.id.clone(),
                    at: x.at,
                });
            }
        }
        let name = segment_name(&loc, next);
        for line in &lines {
            self.store.append_line(&name, &json_line(line)?, o).await?;
        }
        self.store
            .write(
                &loc.head,
                &json!({ "v": 1, "segment": next }),
                loaded.head_version,
                o,
            )
            .await?;
        self.set_cache(session, loc, kept);
        Ok(())
    }

    /// Forgets the cached entries of `session` (e.g. when it closes).
    pub fn forget(&self, session: &RepositorySession) {
        self.cache().remove(&cache_key(session));
    }

    /// The common frame of undo and redo, inside the write lock: re-reads the journal, checks
    /// that `target` is still the next entry with `status`, runs `body` and appends its marker
    /// lines.
    async fn in_step<F, Fut>(
        &self,
        ctx: &CommandContext,
        session: &RepositorySession,
        target: &JournalEntry,
        status: EntryStatus,
        body: F,
    ) -> Result<StepOutcome<JournalEntry>>
    where
        F: FnOnce(JournalEntry, RecordedState, String) -> Fut,
        Fut: Future<Output = Result<Vec<JournalLine>>>,
    {
        let o = ctx.call_options();
        let loc = self.location(session, &o).await?;
        let loaded = self.read(&loc, &o).await?;
        let current = if status == EntryStatus::Done {
            loaded
                .entries
                .iter()
                .rev()
                .find(|x| x.status == EntryStatus::Done)
        } else {
            loaded
                .entries
                .iter()
                .find(|x| x.status == EntryStatus::Undone)
        };
        let Some(current) = current.filter(|c| c.id == target.id).cloned() else {
            return Err(command_error(
                ErrorCode::Stale,
                "commands.journal.changed",
                "The undo history changed; try again.",
            )
            .with_detail("entry", target.id.as_str()));
        };
        let (after, snapshot) = undoable(&current)?;
        let lines = body(current.clone(), after, snapshot).await?;
        let mut warnings = Vec::new();
        let appended = self.append_lines(session, &loc, &loaded, &lines, &o).await;
        if let Err(e) = &appended {
            warnings.push(
                Warning::new(
                    "journal.markerFailed",
                    RecordedMessage::new(
                        "commands.journal.markerFailed",
                        "The change was made but the undo history could not be updated.",
                    ),
                )
                .with_detail("reason", e.code().as_str()),
            );
        }
        let updated = self
            .entries(session)
            .into_iter()
            .find(|x| x.id == current.id)
            .unwrap_or(current);
        Ok(StepOutcome {
            value: updated,
            warnings,
            journal_changed: appended.is_ok(),
        })
    }

    /// Redo by running the command again (it discards worktree data, so state alone is not
    /// enough): the repository must be at the pre-command state, the handler's preconditions
    /// must hold (their warnings are not repeated), then a fresh snapshot and `execute`.
    #[allow(
        clippy::too_many_arguments,
        reason = "the TS `states` record, unpacked"
    )]
    async fn reexecute<S: StepRunner>(
        &self,
        ctx: &CommandContext,
        executor: &S,
        prepared: &dyn PreparedCommand,
        entry: &JournalEntry,
        before: &RecordedState,
        after: &RecordedState,
        index: bool,
        scope: SnapshotRefs,
    ) -> Result<Vec<JournalLine>> {
        verify_at(ctx, before, after, index).await?;
        prepared.preconditions(ctx).await?;
        let snap = executor
            .snapshots()
            .take(
                ctx,
                &SnapshotSpec {
                    refs: scope.clone(),
                    index,
                    backup_paths: prepared.discards_worktree(),
                    include_ignored: prepared.discards_ignored(),
                },
                &CallOptions::default(),
            )
            .await?;
        prepared.execute(ctx).await?;
        let state = read_state(ctx, &ref_scope(&scope), snap.index_captured).await?;
        Ok(vec![JournalLine::Redone {
            id: entry.id.clone(),
            at: now_ms(&*self.clock),
            after: Some(state),
            snapshot: Some(snap.id),
            snapshot_commit: Some(snap.commit.into_string()),
        }])
    }

    fn header(loc: &Location, session: &RepositorySession) -> JournalLine {
        let info = &session.info;
        JournalLine::Header {
            repo: loc.identity.clone(),
            worktree: info
                .worktree
                .as_ref()
                .unwrap_or(&info.git_dir)
                .as_str()
                .to_owned(),
        }
    }

    async fn append_lines(
        &self,
        session: &RepositorySession,
        loc: &Location,
        loaded: &Loaded,
        lines: &[JournalLine],
        o: &CallOptions,
    ) -> Result<()> {
        let name = segment_name(loc, loaded.segment);
        let header = (!loaded.has_header).then(|| Self::header(loc, session));
        for line in header.iter().chain(lines) {
            self.store.append_line(&name, &json_line(line)?, o).await?;
        }
        if let Ok(reread) = self.read(loc, o).await {
            self.set_cache(session, loc.clone(), reread.entries);
        }
        Ok(())
    }

    async fn location(&self, session: &RepositorySession, o: &CallOptions) -> Result<Location> {
        if let Some(cached) = self.cache().get(&cache_key(session)) {
            return Ok(cached.loc.clone());
        }
        let identity = read_identity(&*self.fs, &session.info, o).await?;
        let worktree = worktree_key(&session.info);
        let head = format!("undo-journal/{identity}/{worktree}/head");
        Ok(Location {
            identity,
            worktree,
            head,
        })
    }

    async fn read(&self, loc: &Location, o: &CallOptions) -> Result<Loaded> {
        let head = self.store.read(&loc.head, o).await?;
        let (segment, head_version) = match head {
            None => (0, None),
            Some(doc) => {
                let segment = (doc.doc.get("v").and_then(Value::as_u64) == Some(1))
                    .then(|| doc.doc.get("segment").and_then(Value::as_u64))
                    .flatten();
                let Some(segment) = segment else {
                    return Err(command_error(
                        ErrorCode::ParseError,
                        "commands.journal.head",
                        "The undo journal index is unreadable.",
                    ));
                };
                (segment, Some(doc.version))
            }
        };
        let lines = self
            .store
            .read_lines(&segment_name(loc, segment), o)
            .await?;
        let parsed = parse_journal(&lines)?;
        if !parsed.dropped.is_empty() {
            tracing::warn!(dropped = parsed.dropped.len(), "undo journal lines dropped");
        }
        let replayed = replay_journal(&parsed.lines);
        Ok(Loaded {
            segment,
            head_version,
            entries: replayed.entries,
            has_header: replayed.header.is_some(),
        })
    }

    fn set_cache(&self, session: &RepositorySession, loc: Location, entries: Vec<JournalEntry>) {
        self.cache()
            .insert(cache_key(session), Cached { loc, entries });
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::HeadKind;

    use super::*;

    fn entry(touches: &[ChangeArea]) -> JournalEntry {
        JournalEntry {
            id: "x".to_owned(),
            at: 1,
            entry_type: "commit".to_owned(),
            params: Value::Null,
            description: RecordedMessage::new("k", "f"),
            touches: touches.to_vec(),
            snapshot: None,
            snapshot_commit: None,
            result: Value::Null,
            after: None,
            status: EntryStatus::Done,
        }
    }

    #[test]
    fn step_touches_add_refs_and_head_once_in_order() {
        assert_eq!(
            step_touches(&entry(&[ChangeArea::Index, ChangeArea::Head])),
            [ChangeArea::Index, ChangeArea::Head, ChangeArea::Refs]
        );
        assert_eq!(
            step_touches(&entry(&[])),
            [ChangeArea::Refs, ChangeArea::Head]
        );
    }

    #[test]
    fn entries_without_cas_data_are_not_undoable() {
        let e = undoable(&entry(&[])).unwrap_err();
        assert_eq!(e.code(), ErrorCode::PreconditionFailed);
        assert_eq!(e.details().get("entry").and_then(|d| d.as_str()), Some("x"));
        let mut ok = entry(&[]);
        ok.snapshot = Some("s".to_owned());
        ok.after = Some(RecordedState {
            head: RecordedHead {
                kind: HeadKind::Unborn,
                ref_name: None,
                oid: None,
            },
            refs: BTreeMap::new(),
            index_tree: None,
        });
        assert!(undoable(&ok).is_ok());
    }
}
