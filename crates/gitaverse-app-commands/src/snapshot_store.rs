//! `SnapshotStore`: repository snapshots (Memento) as a chain of commits under the single ref
//! `refs/gitaverse/undo` (architecture.md §13; port of `commands/snapshot-store.ts`).
//!
//! A snapshot commit's tree holds `meta.json` (HEAD, time, what was captured), `refs` (the
//! packed refs blob) and, when captured, `index` (the index tree). Its parents are the previous
//! snapshot, the HEAD commit and the backup commit, so everything a snapshot needs stays
//! reachable through `git gc` from one ref that `RefsPort` never lists. The commit message
//! names the previous snapshot explicitly (`previous: <oid>` or `previous: none`), so walking
//! the chain never mistakes the HEAD parent of the oldest snapshot for a snapshot.

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_domain::{
    HeadState, Oid, RefName, RepoPath, RepoRelativePath, Revspec, TreeEntry, TreeEntryType,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Result};
use gitaverse_ports::{
    BlobReadOptions, ClockPort, ExpectedOld, Pathspec, UpdatableRef, WriteTreeOptions,
};
use serde::{Deserialize, Serialize};

use crate::backup::{BackupOptions, BackupOutcome, UndoBackupStrategy};
use crate::handler::CommandContext;
use crate::internal::refs_blob::{RefsContent, RefsMode, decode_refs, encode_refs};
use crate::internal::state::{RefScope, read_refs};
use crate::internal::support::{aborted, command_error, is_abort};
use crate::types::{RecordedHead, RecordedMessage, RepoSnapshot, Warning, WarningDetail};

/// The one ref that keeps every snapshot reachable (TS `undoRefName`).
pub const UNDO_REF_NAME: &str = "refs/gitaverse/undo";

const SUBJECT: &str = "gitaverse snapshot";
const DAY_MS: f64 = 86_400_000.0;

/// The refs a snapshot records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotRefs {
    /// Every ref (one packed blob however many there are).
    All,
    /// Exactly these refs (missing ones recorded as absent).
    Names(Vec<RefName>),
}

/// What [`SnapshotStore::take`] captures (TS `SnapshotSpec`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotSpec {
    /// Refs to record.
    pub refs: SnapshotRefs,
    /// Capture the index tree (skipped with a warning when the index is not mergeable).
    pub index: bool,
    /// Paths whose dirty worktree files are backed up; `None` for none (TS `false`).
    pub backup_paths: Option<Vec<Pathspec>>,
    /// Include ignored files in the backup.
    pub include_ignored: bool,
}

/// Tuning of [`SnapshotStore`] (TS `SnapshotStoreOptions`).
#[derive(Debug, Default)]
pub struct SnapshotStoreOptions {
    /// Backup strategy; without one, requested backups are skipped with a warning.
    pub backup: Option<Arc<UndoBackupStrategy>>,
    /// Size cap of a backup (default 64 MiB).
    pub max_backup_bytes: Option<u64>,
    /// Longest chain walk of `read`/`list`/`prune` (default 10 000 snapshots).
    pub max_walk: Option<usize>,
}

/// What [`SnapshotStore::prune`] keeps: the newest `count` snapshots at most `days` old.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapshotKeep {
    /// How many snapshots.
    pub count: usize,
    /// Maximum age in days (fractions allowed).
    pub days: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct MetaMessage {
    key: String,
    fallback: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct MetaWarning {
    code: String,
    message: MetaMessage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    details: Option<BTreeMap<String, WarningDetail>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    v: u32,
    worktree: String,
    head: RecordedHead,
    at: u64,
    refs_mode: RefsMode,
    index_captured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    index_tree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backup: Option<String>,
    backup_paths: Vec<String>,
    warnings: Vec<MetaWarning>,
}

/// A walk of the chain: the next commit to read.
struct Walk {
    next: Option<Oid>,
    steps: usize,
}

/// One link of the chain, as read by a walk.
#[derive(Debug, Clone)]
struct ChainLink {
    commit: Oid,
    tree: Oid,
    previous: Option<Oid>,
    /// Parents other than the previous snapshot (HEAD commit, backup commit).
    others: Vec<Oid>,
}

fn entry_name(s: &str) -> Result<RepoRelativePath> {
    RepoRelativePath::parse(s)
}

fn message(previous: Option<&Oid>) -> String {
    let previous = previous.map_or("none", Oid::as_str);
    format!("{SUBJECT}\n\nprevious: {previous}\n")
}

/// The `previous:` link of a snapshot commit.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Previous {
    /// `previous: none`: the oldest snapshot.
    First,
    /// `previous: <oid>`.
    After(Oid),
}

impl Previous {
    fn oid(&self) -> Option<&Oid> {
        match self {
            Self::First => None,
            Self::After(oid) => Some(oid),
        }
    }
}

/// Parses `previous: <oid>|none` from a snapshot commit; `None` when not a snapshot.
fn previous_of(subject: &str, body: &str) -> Option<Previous> {
    if subject != SUBJECT {
        return None;
    }
    let value = body.lines().find_map(|line| {
        let rest = line.strip_prefix("previous: ")?;
        (!rest.is_empty() && !rest.chars().any(char::is_whitespace)).then_some(rest)
    })?;
    if value == "none" {
        return Some(Previous::First);
    }
    Oid::parse(value).ok().map(Previous::After)
}

fn meta_error(commit: &Oid) -> gitaverse_kernel::AppError {
    command_error(
        ErrorCode::ParseError,
        "commands.snapshot.meta",
        "A snapshot has unreadable metadata.",
    )
    .with_detail("commit", commit.as_str())
}

fn to_snapshot(id: &Oid, commit: &Oid, refs: &Oid, meta: Meta) -> Result<RepoSnapshot> {
    let head = HeadState {
        kind: meta.head.kind,
        ref_name: meta
            .head
            .ref_name
            .as_deref()
            .map(RefName::parse)
            .transpose()?,
        oid: meta.head.oid.as_deref().map(Oid::parse).transpose()?,
    };
    let index_tree = meta.index_tree.as_deref().map(Oid::parse).transpose()?;
    let backup = meta.backup.as_deref().map(Oid::parse).transpose()?;
    // The worktree path was recorded from `RepositoryInfo` (a `RepoPath`).
    let worktree = RepoPath::parse(&meta.worktree).map_err(|_| meta_error(commit))?;
    Ok(RepoSnapshot {
        id: id.as_str().to_owned(),
        worktree,
        head,
        refs: refs.clone(),
        refs_mode: meta.refs_mode,
        index_tree,
        index_captured: meta.index_captured,
        backup,
        backup_paths: meta.backup_paths,
        at: meta.at,
        commit: commit.clone(),
        warnings: meta
            .warnings
            .into_iter()
            .map(|w| Warning {
                code: w.code,
                message: RecordedMessage::new(w.message.key, w.message.fallback),
                details: w.details,
            })
            .collect(),
    })
}

fn warning(code: &str, key: &str, fallback: &str) -> Warning {
    Warning::new(code, RecordedMessage::new(key, fallback))
}

fn now_ms(clock: &dyn ClockPort) -> u64 {
    u64::try_from(clock.now().as_millis()).unwrap_or(u64::MAX)
}

/// Takes, reads and prunes snapshots. Callers hold the repository write lock (the command
/// executor does); the chain ref is still updated compare-and-swap, so a concurrent writer in
/// another process makes `take` retry instead of losing a link.
pub struct SnapshotStore {
    clock: Arc<dyn ClockPort>,
    backup: Option<Arc<UndoBackupStrategy>>,
    max_backup_bytes: u64,
    max_walk: usize,
}

impl std::fmt::Debug for SnapshotStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnapshotStore")
            .field("backup", &self.backup.is_some())
            .field("max_backup_bytes", &self.max_backup_bytes)
            .field("max_walk", &self.max_walk)
            .finish_non_exhaustive()
    }
}

/// `ctx` whose token also follows `opts.cancel` (TS `withOptions`).
fn linked(
    ctx: &CommandContext,
    opts: &CallOptions,
) -> (CommandContext, gitaverse_kernel::LinkedToken) {
    let link = CancellationToken::linked(&[&ctx.cancel, &opts.cancel]);
    (ctx.with_cancel(link.token().clone()), link)
}

impl SnapshotStore {
    /// A store using `clock` for snapshot times.
    pub fn new(clock: Arc<dyn ClockPort>, opts: SnapshotStoreOptions) -> Self {
        Self {
            clock,
            backup: opts.backup,
            max_backup_bytes: opts.max_backup_bytes.unwrap_or(64 * 1024 * 1024),
            max_walk: opts.max_walk.unwrap_or(10_000),
        }
    }

    /// Records HEAD, the refs in `spec.refs` (one packed blob, also for `All`), the index tree
    /// and a backup of dirty `backup_paths`, and appends the snapshot commit to the chain.
    ///
    /// An unmergeable index or a backup above the size cap is not an error: the snapshot says
    /// so in `index_captured` / `warnings`.
    ///
    /// # Errors
    ///
    /// The engine ports' errors, `Cancelled`/`Timeout` on cancellation.
    pub async fn take(
        &self,
        ctx: &CommandContext,
        spec: &SnapshotSpec,
        opts: &CallOptions,
    ) -> Result<RepoSnapshot> {
        let (ctx, _link) = linked(ctx, opts);
        self.take_in(&ctx, spec).await
    }

    async fn take_in(&self, ctx: &CommandContext, spec: &SnapshotSpec) -> Result<RepoSnapshot> {
        let repo = ctx.info();
        let o = ctx.call_options();
        let at = now_ms(&*self.clock);
        let mut warnings: Vec<Warning> = Vec::new();

        let head = ctx.engine.discovery.head(repo, &o).await?;
        let (scope, mode) = match &spec.refs {
            SnapshotRefs::All => (RefScope::All, RefsMode::All),
            SnapshotRefs::Names(names) => (
                RefScope::Names(names.iter().map(|n| n.as_str().to_owned()).collect()),
                RefsMode::List,
            ),
        };
        let refs = read_refs(ctx, &scope).await?;
        let refs_content = RefsContent {
            mode,
            refs: refs
                .into_iter()
                .map(|(k, v)| {
                    let v = v.map(|s| Oid::parse(&s)).transpose()?;
                    Ok((k, v))
                })
                .collect::<Result<_>>()?,
        };

        let mut index_tree: Option<Oid> = None;
        if spec.index {
            match ctx
                .engine
                .ref_update
                .write_tree(repo, &WriteTreeOptions::default(), &o)
                .await
            {
                Ok(tree) => index_tree = Some(tree),
                Err(e) if is_abort(&e) => return Err(e),
                Err(e) => warnings.push(
                    warning(
                        "undo.indexNotCaptured",
                        "commands.undo.indexNotCaptured",
                        "The index has unmerged entries; undo will not restore it.",
                    )
                    .with_detail("reason", e.code().as_str()),
                ),
            }
        }

        let mut backup: Option<Oid> = None;
        let mut backup_paths: Vec<String> = Vec::new();
        if let Some(paths) = spec.backup_paths.as_ref().filter(|p| !p.is_empty()) {
            match &self.backup {
                None => warnings.push(warning(
                    "undo.backupUnavailable",
                    "commands.undo.backupUnavailable",
                    "No backup of discarded worktree changes could be taken.",
                )),
                Some(strategy) => {
                    ctx.progress(&crate::types::Progress::phase("backup"));
                    let outcome = strategy
                        .capture_detailed(
                            ctx,
                            paths,
                            &BackupOptions {
                                include_ignored: spec.include_ignored,
                                max_bytes: self.max_backup_bytes,
                            },
                        )
                        .await?;
                    match outcome {
                        BackupOutcome::Clean => {}
                        BackupOutcome::TooLarge { bytes, max_bytes } => warnings.push(
                            warning(
                                "undo.backupTooLarge",
                                "commands.undo.backupTooLarge",
                                "The discarded changes are too large to back up; undo cannot restore them.",
                            )
                            .with_detail("bytes", bytes)
                            .with_detail("maxBytes", max_bytes),
                        ),
                        BackupOutcome::Captured {
                            commit,
                            paths,
                            skipped,
                            ..
                        } => {
                            backup = Some(commit);
                            backup_paths = paths;
                            if !skipped.is_empty() {
                                warnings.push(
                                    warning(
                                        "undo.backupPartial",
                                        "commands.undo.backupPartial",
                                        "Some discarded files could not be backed up.",
                                    )
                                    .with_detail("skipped", skipped.len()),
                                );
                            }
                        }
                    }
                }
            }
        }

        let refs_blob = ctx
            .engine
            .ref_update
            .hash_object(repo, encode_refs(&refs_content).as_bytes(), &o)
            .await?;
        let meta = Meta {
            v: 1,
            worktree: repo
                .worktree
                .as_ref()
                .unwrap_or(&repo.git_dir)
                .as_str()
                .to_owned(),
            head: RecordedHead::of(&head),
            at,
            refs_mode: refs_content.mode,
            index_captured: index_tree.is_some(),
            index_tree: index_tree.as_ref().map(|t| t.as_str().to_owned()),
            backup: backup.as_ref().map(|b| b.as_str().to_owned()),
            backup_paths,
            warnings: warnings
                .iter()
                .map(|w| MetaWarning {
                    code: w.code.clone(),
                    message: MetaMessage {
                        key: w.message.key.clone(),
                        fallback: w.message.fallback.clone(),
                    },
                    details: w.details.clone(),
                })
                .collect(),
        };
        let meta_json = serde_json::to_string(&meta).map_err(|e| {
            command_error(
                ErrorCode::Internal,
                "commands.internal",
                "An unexpected error occurred while running the command.",
            )
            .with_cause(&e)
        })?;
        let meta_blob = ctx
            .engine
            .ref_update
            .hash_object(repo, format!("{meta_json}\n").as_bytes(), &o)
            .await?;
        let mut entries = vec![
            TreeEntry {
                path: entry_name("meta.json")?,
                mode: "100644".to_owned(),
                entry_type: TreeEntryType::Blob,
                oid: meta_blob,
                size: None,
            },
            TreeEntry {
                path: entry_name("refs")?,
                mode: "100644".to_owned(),
                entry_type: TreeEntryType::Blob,
                oid: refs_blob.clone(),
                size: None,
            },
        ];
        if let Some(tree) = &index_tree {
            entries.push(TreeEntry {
                path: entry_name("index")?,
                mode: "040000".to_owned(),
                entry_type: TreeEntryType::Tree,
                oid: tree.clone(),
                size: None,
            });
        }
        let tree = ctx.engine.ref_update.mktree(repo, &entries, &o).await?;

        let mut others: Vec<Oid> = Vec::new();
        if let Some(oid) = &head.oid {
            others.push(oid.clone());
        }
        if let Some(b) = &backup
            && !others.contains(b)
        {
            others.push(b.clone());
        }

        let mut attempt = 0;
        loop {
            let tip = self.tip(ctx).await?;
            let parents: Vec<Oid> = match &tip {
                None => others.clone(),
                Some(t) => std::iter::once(t.clone())
                    .chain(others.iter().filter(|p| *p != t).cloned())
                    .collect(),
            };
            let commit = ctx
                .engine
                .ref_update
                .commit_tree(repo, &tree, &parents, &message(tip.as_ref()), &o)
                .await?;
            match self
                .move_tip(ctx, &commit, tip.as_ref(), "gitaverse: snapshot")
                .await
            {
                Ok(()) => return to_snapshot(&tree, &commit, &refs_blob, meta),
                Err(e) if e.code() != ErrorCode::PreconditionFailed || attempt >= 2 => {
                    return Err(e);
                }
                Err(_) => attempt += 1,
            }
        }
    }

    /// The snapshot with `id`, found by walking the chain from its tip (newest first). `hint`
    /// (a snapshot commit recorded earlier) is tried first; prune rewrites commits, so a stale
    /// hint just falls back to the walk.
    ///
    /// # Errors
    ///
    /// `NotFound` when no snapshot has this id (pruned, or never taken here); `ParseError` for a
    /// damaged chain; the ports' errors.
    pub async fn read(
        &self,
        ctx: &CommandContext,
        id: &str,
        hint: Option<&str>,
        opts: &CallOptions,
    ) -> Result<RepoSnapshot> {
        let (c, _link) = linked(ctx, opts);
        if let Some(hint) = hint.and_then(|h| Oid::parse(h).ok()) {
            match self.link(&c, &hint).await {
                Ok(Some(link)) if link.tree.as_str() == id => return self.load(&c, &link).await,
                Err(e) if is_abort(&e) => return Err(e),
                _ => {}
            }
        }
        let mut walk = self.walk(&c).await?;
        while let Some(link) = self.next_link(&c, &mut walk).await? {
            if link.tree.as_str() == id {
                return self.load(&c, &link).await;
            }
        }
        Err(command_error(
            ErrorCode::NotFound,
            "commands.snapshot.notFound",
            "The snapshot no longer exists.",
        )
        .with_detail("id", id))
    }

    /// Every snapshot of the chain, newest first.
    ///
    /// # Errors
    ///
    /// As [`read`](Self::read) (without `NotFound`).
    pub async fn list(
        &self,
        ctx: &CommandContext,
        opts: &CallOptions,
    ) -> Result<Vec<RepoSnapshot>> {
        let (c, _link) = linked(ctx, opts);
        let mut out = Vec::new();
        let mut walk = self.walk(&c).await?;
        while let Some(link) = self.next_link(&c, &mut walk).await? {
            out.push(self.load(&c, &link).await?);
        }
        Ok(out)
    }

    /// The decoded refs blob of a snapshot.
    ///
    /// # Errors
    ///
    /// The blob port's error; `ParseError` for a malformed blob.
    pub async fn refs_of(
        &self,
        ctx: &CommandContext,
        snap: &RepoSnapshot,
        opts: &CallOptions,
    ) -> Result<RefsContent> {
        let (c, _link) = linked(ctx, opts);
        let blob = c
            .engine
            .blob
            .read(
                c.info(),
                &Revspec::from(snap.commit.clone()),
                &entry_name("refs")?,
                &BlobReadOptions::default(),
                &c.call_options(),
            )
            .await?;
        decode_refs(&String::from_utf8_lossy(&blob.bytes))
    }

    /// Keeps the newest `keep.count` snapshots that are at most `keep.days` old and rewrites the
    /// chain without the others (they become unreachable and `gc` removes them). Snapshot ids
    /// are unchanged. No-op when nothing is dropped; deletes the chain ref when everything is.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` when the chain moved during the prune (retry later); the ports'
    /// errors; `Cancelled`.
    pub async fn prune(
        &self,
        ctx: &CommandContext,
        keep: SnapshotKeep,
        opts: &CallOptions,
    ) -> Result<()> {
        let (c, _link) = linked(ctx, opts);
        let Some(tip) = self.tip(&c).await? else {
            return Ok(());
        };
        let mut links: Vec<(ChainLink, u64)> = Vec::new();
        let mut walk = self.walk(&c).await?;
        while let Some(link) = self.next_link(&c, &mut walk).await? {
            let snap = self.load(&c, &link).await?;
            links.push((link, snap.at));
        }
        #[allow(
            clippy::cast_precision_loss,
            reason = "epoch milliseconds fit an f64 exactly"
        )]
        let cutoff = now_ms(&*self.clock) as f64 - keep.days.max(0.0) * DAY_MS;
        #[allow(
            clippy::cast_precision_loss,
            reason = "epoch milliseconds fit an f64 exactly"
        )]
        let kept: Vec<&ChainLink> = links
            .iter()
            .enumerate()
            .filter(|(i, (_, at))| *i < keep.count && *at as f64 >= cutoff)
            .map(|(_, (l, _))| l)
            .collect();
        if kept.len() == links.len() {
            return Ok(());
        }
        let o = c.call_options();
        if kept.is_empty() {
            let undo = RefName::parse(UNDO_REF_NAME)?;
            return c
                .engine
                .ref_update
                .delete(c.info(), &undo, Some(&tip), &o)
                .await;
        }
        let mut previous: Option<Oid> = None;
        for link in kept.into_iter().rev() {
            if c.cancel.is_cancelled() {
                return aborted(&c.cancel);
            }
            let parents: Vec<Oid> = previous
                .iter()
                .cloned()
                .chain(link.others.iter().cloned())
                .collect();
            let commit = c
                .engine
                .ref_update
                .commit_tree(
                    c.info(),
                    &link.tree,
                    &parents,
                    &message(previous.as_ref()),
                    &o,
                )
                .await?;
            previous = Some(commit);
        }
        match previous {
            None => Ok(()),
            Some(next) => {
                self.move_tip(&c, &next, Some(&tip), "gitaverse: prune snapshots")
                    .await
            }
        }
    }

    async fn tip(&self, ctx: &CommandContext) -> Result<Option<Oid>> {
        let rev = Revspec::parse(UNDO_REF_NAME)?;
        match ctx
            .engine
            .log
            .rev_parse(ctx.info(), &rev, &ctx.call_options())
            .await
        {
            Ok(oid) => Ok(Some(oid)),
            Err(e) if matches!(e.code(), ErrorCode::UnknownRevision | ErrorCode::NotFound) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    async fn move_tip(
        &self,
        ctx: &CommandContext,
        next: &Oid,
        expected: Option<&Oid>,
        reason: &str,
    ) -> Result<()> {
        let undo = RefName::parse(UNDO_REF_NAME)?;
        let expected = expected.map_or(ExpectedOld::MustNotExist, |o| ExpectedOld::Oid(o.clone()));
        ctx.engine
            .ref_update
            .update(
                ctx.info(),
                &UpdatableRef::Ref(undo),
                next,
                &expected,
                reason,
                &ctx.call_options(),
            )
            .await
    }

    /// Reads one snapshot commit; `None` when the commit is not a snapshot commit.
    async fn link(&self, ctx: &CommandContext, oid: &Oid) -> Result<Option<ChainLink>> {
        let c = ctx
            .engine
            .log
            .commit(ctx.info(), oid, &ctx.call_options())
            .await?;
        let Some(previous) = previous_of(&c.subject, &c.body) else {
            return Ok(None);
        };
        let previous = previous.oid().cloned();
        if let Some(p) = &previous
            && c.parents.first() != Some(p)
        {
            return Ok(None);
        }
        let others = if previous.is_none() {
            c.parents.clone()
        } else {
            c.parents.iter().skip(1).cloned().collect()
        };
        Ok(Some(ChainLink {
            commit: c.oid,
            tree: c.tree,
            previous,
            others,
        }))
    }

    /// Starts a walk of the chain from its tip (newest first).
    async fn walk(&self, ctx: &CommandContext) -> Result<Walk> {
        Ok(Walk {
            next: self.tip(ctx).await?,
            steps: 0,
        })
    }

    /// The next link of `walk`; `None` at the end of the chain or after `max_walk` links.
    async fn next_link(&self, ctx: &CommandContext, walk: &mut Walk) -> Result<Option<ChainLink>> {
        let Some(oid) = walk.next.take() else {
            return Ok(None);
        };
        if walk.steps >= self.max_walk {
            return Ok(None);
        }
        walk.steps += 1;
        if ctx.cancel.is_cancelled() {
            return aborted(&ctx.cancel);
        }
        let Some(link) = self.link(ctx, &oid).await? else {
            return Err(command_error(
                ErrorCode::ParseError,
                "commands.snapshot.chainBroken",
                "The undo snapshot chain is damaged.",
            )
            .with_detail("commit", oid.as_str()));
        };
        walk.next.clone_from(&link.previous);
        Ok(Some(link))
    }

    async fn load(&self, ctx: &CommandContext, link: &ChainLink) -> Result<RepoSnapshot> {
        let rev = Revspec::from(link.commit.clone());
        let o = ctx.call_options();
        let meta = ctx
            .engine
            .blob
            .read(
                ctx.info(),
                &rev,
                &entry_name("meta.json")?,
                &BlobReadOptions::default(),
                &o,
            )
            .await?;
        let json: serde_json::Value =
            serde_json::from_slice(&meta.bytes).map_err(|_| meta_error(&link.commit))?;
        let parsed: Meta = serde_json::from_value(json).map_err(|_| meta_error(&link.commit))?;
        if parsed.v != 1 {
            return Err(meta_error(&link.commit));
        }
        let refs_oid = self.entry_oid(ctx, &link.commit, "refs").await?;
        to_snapshot(&link.tree, &link.commit, &refs_oid, parsed)
    }

    async fn entry_oid(&self, ctx: &CommandContext, commit: &Oid, path: &str) -> Result<Oid> {
        let entries = ctx
            .engine
            .blob
            .ls_tree(
                ctx.info(),
                &Revspec::from(commit.clone()),
                None,
                &ctx.call_options(),
            )
            .await?;
        entries
            .into_iter()
            .find(|e| e.path.as_str() == path)
            .map(|e| e.oid)
            .ok_or_else(|| {
                command_error(
                    ErrorCode::ParseError,
                    "commands.snapshot.entry",
                    "A snapshot lacks an entry.",
                )
                .with_detail("path", path)
            })
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::HeadKind;

    use super::*;

    #[test]
    fn previous_links_parse_like_the_typescript_regex() {
        let oid = "1".repeat(40);
        assert_eq!(
            previous_of(SUBJECT, "previous: none\n"),
            Some(Previous::First)
        );
        assert_eq!(
            previous_of(SUBJECT, &format!("x\nprevious: {oid}\n")),
            Some(Previous::After(Oid::parse(&oid).unwrap()))
        );
        assert_eq!(previous_of("something else", "previous: none\n"), None);
        assert_eq!(previous_of(SUBJECT, "previous: nothex\n"), None);
        assert_eq!(previous_of(SUBJECT, "no link\n"), None);
        assert_eq!(previous_of(SUBJECT, "previous: a b\n"), None);
        // An empty or spaced value does not match; a later line still can.
        assert_eq!(
            previous_of(SUBJECT, "previous: a b\nprevious: none\n"),
            Some(Previous::First)
        );
        assert_eq!(
            previous_of(SUBJECT, "previous: \nprevious: none\n"),
            Some(Previous::First)
        );
        assert_eq!(message(None), "gitaverse snapshot\n\nprevious: none\n");
    }

    #[test]
    fn meta_serialises_in_the_typescript_key_order() {
        let meta = Meta {
            v: 1,
            worktree: "/repo".to_owned(),
            head: RecordedHead {
                kind: HeadKind::Unborn,
                ref_name: Some("refs/heads/main".to_owned()),
                oid: None,
            },
            at: 1,
            refs_mode: RefsMode::List,
            index_captured: false,
            index_tree: None,
            backup: None,
            backup_paths: vec![],
            warnings: vec![],
        };
        assert_eq!(
            serde_json::to_string(&meta).unwrap(),
            r#"{"v":1,"worktree":"/repo","head":{"kind":"unborn","ref":"refs/heads/main"},"at":1,"refsMode":"list","indexCaptured":false,"backupPaths":[],"warnings":[]}"#
        );
    }
}
