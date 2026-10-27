//! `WorkspaceService`: named groups of repositories (F-029, F-030). A workspace is `Manual`
//! (repositories added one by one), a synced `Folder` (every repository found below a
//! directory) or a `CodeWorkspace` (the folders of a VS Code `.code-workspace` file).
//! Repositories are shared records, so relocating one that moved fixes every workspace that
//! lists it. Port of `workspaces/workspace-service.ts`.
//!
//! Composite: a workspace is a group of repositories and bulk actions treat it as one unit.
//! Observer: [`WorkspaceService::events`] reports every change, local or made by another
//! process.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gitaverse_app_remote::RemoteFetcher;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, EventBus, Result,
};
use gitaverse_ports::{ClockPort, DocumentStorePort, FileKind, FileSystemPort};
use serde::{Deserialize, Serialize};

use crate::bulk::{
    BulkAction, BulkDeps, BulkOptions, BulkProgress, BulkProgressListener, BulkPuller, BulkResult,
    run_bulk,
};
use crate::code_workspace::{
    MAX_CODE_WORKSPACE_LENGTH, SkippedFolderReason, code_workspace_name, parse_code_workspace,
};
use crate::doc_ops::{
    NewWorkspace, SyncEntry, SyncedSpec, add_workspace, collect_garbage, ensure_repo, name_key,
    reconcile_synced, repo_by_path, repo_view, view_of,
};
use crate::doc_slot::{DocumentSlot, Pending, SlotOptions};
use crate::errors::{
    aborted_error, fail, has_control_chars, invalid, js_cmp, js_len, js_trim, millis, unexpected,
    ws_message,
};
use crate::model::{
    MAX_WORKSPACE_NAME_LENGTH, MAX_WORKSPACES, WORKSPACES_DOCUMENT_NAME, WORKSPACES_SCHEMA_VERSION,
    Workspace, WorkspaceKind, WorkspaceRepo, WorkspacesDocument, is_color,
};
use crate::paths::{base_name, normalize_absolute, path_key_of};
use crate::pool::{Slot, clamp_concurrency, map_pool};
use crate::repo_scan::{
    ScanOptions, detect_repository, find_repository_root, scan_for_repositories,
};
use crate::sessions::WorkspaceSessions;
use crate::wip_service::WorkspaceSource;

/// Why the workspaces changed (TS `WorkspaceChangeReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceChangeReason {
    /// A workspace was created.
    Created,
    /// A workspace or repository record changed.
    Updated,
    /// A workspace was removed.
    Removed,
    /// The order changed.
    Reordered,
    /// A workspace's repositories changed.
    Repos,
    /// A repository moved.
    Relocated,
    /// A synced workspace was refreshed.
    Synced,
    /// Another process changed the stored document.
    Reloaded,
}

/// Events of [`WorkspaceService`] (TS `WorkspaceEvents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceEvent {
    /// `workspaces.changed`.
    Changed {
        /// Why.
        reason: WorkspaceChangeReason,
        /// The workspace concerned.
        workspace_id: Option<String>,
        /// The repository concerned.
        repo_id: Option<String>,
    },
    /// `workspaces.bulk`: progress of a bulk run.
    Bulk(BulkProgress),
}

impl WorkspaceEvent {
    /// The TS event name.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Changed { .. } => "workspaces.changed",
            Self::Bulk(_) => "workspaces.bulk",
        }
    }
}

/// Dependencies of [`WorkspaceService`] (TS `WorkspaceServiceDeps`; the logger is the `tracing`
/// facade). Bulk actions need `sessions` and the service they use.
#[derive(Clone)]
pub struct WorkspaceServiceDeps {
    /// The document store.
    pub store: Arc<dyn DocumentStorePort>,
    /// Timestamps.
    pub clock: Arc<dyn ClockPort>,
    /// The file system (repository detection, scans, `.code-workspace` files).
    pub fs: Arc<dyn FileSystemPort>,
    /// The session registry of bulk runs.
    pub sessions: Option<WorkspaceSessions>,
    /// Bulk fetches.
    pub fetch: Option<Arc<dyn RemoteFetcher>>,
    /// Bulk pulls.
    pub pull: Option<Arc<dyn BulkPuller>>,
    /// Default bulk concurrency (3).
    pub concurrency: Option<u32>,
}

impl WorkspaceServiceDeps {
    /// Dependencies without bulk actions.
    pub fn new(
        store: Arc<dyn DocumentStorePort>,
        clock: Arc<dyn ClockPort>,
        fs: Arc<dyn FileSystemPort>,
    ) -> Self {
        Self {
            store,
            clock,
            fs,
            sessions: None,
            fetch: None,
            pull: None,
            concurrency: None,
        }
    }
}

impl fmt::Debug for WorkspaceServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceServiceDeps")
            .field("sessions", &self.sessions)
            .field("fetch", &self.fetch.is_some())
            .field("pull", &self.pull.is_some())
            .field("concurrency", &self.concurrency)
            .finish_non_exhaustive()
    }
}

/// Options of [`WorkspaceService::list`] and [`WorkspaceService::get`] (TS `ListOptions`
/// without its `CallOptions` half).
#[derive(Debug, Clone, Copy, Default)]
pub struct ListOptions {
    /// Check which repositories still exist (sets `WorkspaceRepo::missing`).
    pub check_missing: bool,
}

/// Input of [`WorkspaceService::create`] (TS `WorkspaceSpec`).
#[derive(Debug, Clone, Default)]
pub struct WorkspaceSpec {
    /// The name (trimmed; 1 to 128 characters, no control characters).
    pub name: String,
    /// `#rrggbb`.
    pub color: Option<String>,
}

/// Input of [`WorkspaceService::update`] (TS `WorkspacePatch`): `None` leaves a field alone;
/// `color: Some(None)` removes the colour (TS `color: null`).
#[derive(Debug, Clone, Default)]
pub struct WorkspacePatch {
    /// A new name.
    pub name: Option<String>,
    /// A new colour, or `Some(None)` to remove it.
    pub color: Option<Option<String>>,
    /// Hide or show.
    pub hidden: Option<bool>,
    /// Favourite or not.
    pub favourite: Option<bool>,
}

/// Why a synced workspace could not take an entry (TS `SyncSkipped['reason']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncSkipReason {
    /// A non-`file:` URI.
    Remote,
    /// A malformed entry.
    Invalid,
    /// Repeats an earlier entry (or maps to the same repository).
    Duplicate,
    /// The folder does not exist.
    Missing,
    /// The folder is not in a repository.
    NotARepository,
    /// The folder could not be read.
    Unreadable,
    /// Removed by hand from the workspace.
    Excluded,
}

impl From<SkippedFolderReason> for SyncSkipReason {
    fn from(r: SkippedFolderReason) -> Self {
        match r {
            SkippedFolderReason::Remote => Self::Remote,
            SkippedFolderReason::Invalid => Self::Invalid,
            SkippedFolderReason::Duplicate => Self::Duplicate,
        }
    }
}

/// An entry a synced workspace could not take (TS `SyncSkipped`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSkipped {
    /// The entry or path.
    pub path: String,
    /// Why.
    pub reason: SyncSkipReason,
}

/// What a sync or import did (TS `SyncResult`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncResult {
    /// The workspace afterwards.
    pub workspace: Workspace,
    /// The workspace did not exist before.
    pub created: bool,
    /// Repositories newly listed.
    pub added: usize,
    /// Repositories no longer listed.
    pub removed: usize,
    /// Entries left out.
    pub skipped: Vec<SyncSkipped>,
    /// The folder scan stopped at a limit; existing members were then kept, none removed.
    pub truncated: bool,
}

/// A repository whose folder no longer exists (TS `MissingRepo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingRepo {
    /// The repository (`missing: true`).
    pub repo: WorkspaceRepo,
    /// Names of the workspaces that list it.
    pub workspaces: Vec<String>,
}

const CHECK_CONCURRENCY: usize = 8;

fn not_found_workspace(id: &str) -> AppError {
    fail(
        ErrorCode::NotFound,
        ws_message!("workspace.notFound", "There is no workspace {id}.").with_param("id", id),
    )
    .with_detail("reason", "workspaceNotFound")
}

fn not_found_repo(id: &str) -> AppError {
    fail(
        ErrorCode::NotFound,
        ws_message!("repo.notFound", "There is no repo {id}.").with_param("id", id),
    )
    .with_detail("reason", "repoNotFound")
}

fn valid_name(name: &str) -> Result<String> {
    let n = js_trim(name);
    if n.is_empty() || js_len(n) > MAX_WORKSPACE_NAME_LENGTH || has_control_chars(n) {
        return Err(invalid(
            ws_message!(
                "name.invalid",
                "A workspace name must have 1 to {max} characters and no control characters."
            )
            .with_param("max", MAX_WORKSPACE_NAME_LENGTH),
        ));
    }
    Ok(n.to_owned())
}

fn bad_color() -> AppError {
    invalid(ws_message!(
        "color.invalid",
        "A colour must look like #rrggbb."
    ))
}

fn absolute(path: &str) -> Result<String> {
    let n = if path.contains('\0') {
        None
    } else {
        normalize_absolute(js_trim(path))
    };
    n.ok_or_else(|| {
        invalid(
            ws_message!(
                "path.notAbsolute",
                "The path {path} is not an absolute path."
            )
            .with_param("path", path),
        )
    })
}

fn path_missing(path: &str) -> AppError {
    fail(
        ErrorCode::NotFound,
        ws_message!("path.missing", "The folder {path} does not exist.").with_param("path", path),
    )
}

fn not_a_repository(path: &str) -> AppError {
    fail(
        ErrorCode::NotARepository,
        ws_message!(
            "path.notRepository",
            "The folder {path} is not a repository."
        )
        .with_param("path", path),
    )
}

fn taken(name: &str) -> AppError {
    fail(
        ErrorCode::PreconditionFailed,
        ws_message!("name.taken", "A workspace named {name} already exists.")
            .with_param("name", name),
    )
    .with_detail("reason", "alreadyExists")
}

fn limit() -> AppError {
    fail(
        ErrorCode::PreconditionFailed,
        ws_message!("limit", "There are too many workspaces."),
    )
    .with_detail("reason", "limit")
}

fn synced(id: &str) -> AppError {
    fail(
        ErrorCode::PreconditionFailed,
        ws_message!(
            "workspace.synced",
            "The repositories of workspace {id} come from its source; refresh it instead."
        )
        .with_param("id", id),
    )
    .with_detail("reason", "syncedWorkspace")
}

/// The event fields of a change (TS `{ workspaceId?, repoId? }`).
type EventTarget = (Option<String>, Option<String>);

/// Workspaces over a `DocumentStorePort` (one versioned document; optimistic concurrency,
/// corrupt documents are quarantined, changes by other processes are picked up by
/// [`run`](Self::run)).
pub struct WorkspaceService {
    events: EventBus<WorkspaceEvent>,
    deps: WorkspaceServiceDeps,
    slot: DocumentSlot<WorkspacesDocument>,
    loaded: AtomicBool,
    pending: Arc<Pending>,
    disposed: AtomicBool,
}

impl fmt::Debug for WorkspaceService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceService")
            .field("loaded", &self.loaded.load(Ordering::SeqCst))
            .field("disposed", &self.disposed.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl WorkspaceService {
    /// A service over `deps`; nothing is read until [`load`](Self::load) (or the first
    /// change).
    pub fn new(deps: WorkspaceServiceDeps) -> Self {
        let slot = DocumentSlot::new(SlotOptions {
            store: Arc::clone(&deps.store),
            clock: Arc::clone(&deps.clock),
            name: WORKSPACES_DOCUMENT_NAME,
            label: "workspaces",
            empty: WorkspacesDocument::empty,
            current_version: WORKSPACES_SCHEMA_VERSION,
        });
        Self {
            events: EventBus::new(),
            deps,
            slot,
            loaded: AtomicBool::new(false),
            pending: Arc::default(),
            disposed: AtomicBool::new(false),
        }
    }

    /// `workspaces.changed` after every change; `workspaces.bulk` during bulk runs.
    pub fn events(&self) -> &EventBus<WorkspaceEvent> {
        &self.events
    }

    fn emit(&self, reason: WorkspaceChangeReason, (workspace_id, repo_id): EventTarget) {
        self.events.emit(&WorkspaceEvent::Changed {
            reason,
            workspace_id,
            repo_id,
        });
    }

    fn now(&self) -> u64 {
        millis(self.deps.clock.now())
    }

    /// Reads the stored workspaces and starts watching the store (the host then spawns
    /// [`run`](Self::run)). Call once before use.
    ///
    /// # Errors
    ///
    /// `Io`; `ParseError` / `Unsupported` when the stored document was unusable (the service
    /// then works on an empty one and refuses to overwrite a newer document).
    pub async fn load(&self, o: &CallOptions) -> Result<()> {
        let r = self.slot.load(o).await;
        if !self.disposed.load(Ordering::SeqCst) {
            self.slot.watch(&self.pending, 0);
        }
        self.loaded.store(true, Ordering::SeqCst);
        if r? {
            self.emit(WorkspaceChangeReason::Reloaded, (None, None));
        }
        Ok(())
    }

    /// Reloads the document whenever the store reports a change, until `cancel` fires or the
    /// service is disposed (TS reloaded from the store's watch callback; libraries do not spawn,
    /// so the host spawns this future after [`load`](Self::load)).
    pub async fn run(&self, cancel: CancellationToken) {
        while self.pending.wait_until(&cancel).await {
            if self.disposed.load(Ordering::SeqCst) {
                return;
            }
            self.reload_pending().await;
        }
    }

    /// Processes the store notifications seen so far (one step of [`run`](Self::run)): a
    /// changed document emits `reloaded`.
    pub async fn reload_pending(&self) {
        while self.pending.next().is_some() {
            let changed = match self.slot.reload().await {
                None => false,
                Some(r) => r.unwrap_or(true),
            };
            if changed && !self.disposed.load(Ordering::SeqCst) {
                self.emit(WorkspaceChangeReason::Reloaded, (None, None));
            }
        }
    }

    /// Stops watching the store and ends [`run`](Self::run). Idempotent.
    pub fn dispose(&self) {
        self.disposed.store(true, Ordering::SeqCst);
        self.slot.dispose();
        self.pending.close();
    }

    /// The workspaces ordered by `order`, then name.
    ///
    /// # Errors
    ///
    /// `Cancelled` / `Timeout` during the missing-folder check.
    pub async fn list(&self, l: &ListOptions, o: &CallOptions) -> Result<Vec<Workspace>> {
        let doc = self.slot.value();
        let mut sorted: Vec<_> = doc.workspaces.iter().collect();
        sorted.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| js_cmp(&a.name, &b.name)));
        let missing = if l.check_missing {
            Some(self.check_missing(&doc, None, o).await?)
        } else {
            None
        };
        Ok(sorted
            .into_iter()
            .map(|w| view_of(&doc, w, missing.as_ref()))
            .collect())
    }

    /// One workspace.
    ///
    /// # Errors
    ///
    /// `NotFound`; `Cancelled` / `Timeout` during the missing-folder check.
    pub async fn get(&self, id: &str, l: &ListOptions, o: &CallOptions) -> Result<Workspace> {
        let doc = self.slot.value();
        let ws = doc
            .workspaces
            .iter()
            .find(|w| w.id == id)
            .ok_or_else(|| not_found_workspace(id))?;
        let missing = if l.check_missing {
            Some(self.check_missing(&doc, Some(id), o).await?)
        } else {
            None
        };
        Ok(view_of(&doc, ws, missing.as_ref()))
    }

    /// Repositories whose folder is gone, with the workspaces that list them (F-029
    /// relocate).
    ///
    /// # Errors
    ///
    /// `Cancelled` / `Timeout`.
    pub async fn missing_repos(&self, o: &CallOptions) -> Result<Vec<MissingRepo>> {
        let doc = self.slot.value();
        let m = self.check_missing(&doc, None, o).await?;
        let mut listed_by: HashMap<&str, Vec<String>> = HashMap::new();
        for w in &doc.workspaces {
            for id in &w.repo_ids {
                if m.get(id) == Some(&true) {
                    listed_by
                        .entry(id.as_str())
                        .or_default()
                        .push(w.name.clone());
                }
            }
        }
        Ok(doc
            .repos
            .iter()
            .filter_map(|r| {
                let names = listed_by.remove(r.id.as_str())?;
                Some(MissingRepo {
                    repo: repo_view(r, Some(true)),
                    workspaces: names,
                })
            })
            .collect())
    }

    /// Creates an empty manual workspace.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (bad name or colour), `PreconditionFailed` (`alreadyExists`: the
    /// name is taken, compared case-insensitively; `limit`: too many workspaces), and the
    /// store's errors.
    pub async fn create(&self, spec: &WorkspaceSpec, o: &CallOptions) -> Result<Workspace> {
        let name = valid_name(&spec.name)?;
        if spec.color.as_deref().is_some_and(|c| !is_color(c)) {
            return Err(bad_color());
        }
        let now = self.now();
        let mut id = String::new();
        let changed = self
            .change(
                |doc| {
                    if doc
                        .workspaces
                        .iter()
                        .any(|w| name_key(&w.name) == name_key(&name))
                    {
                        return Err(taken(&name));
                    }
                    if doc.workspaces.len() >= MAX_WORKSPACES {
                        return Err(limit());
                    }
                    let (next, record) = add_workspace(
                        doc,
                        NewWorkspace {
                            name: name.clone(),
                            kind: WorkspaceKind::Manual,
                            source: None,
                            color: spec.color.clone(),
                        },
                        now,
                    );
                    id = record.id;
                    Ok(next)
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Created,
            changed.then(|| (Some(id.clone()), None)),
        );
        self.get(&id, &ListOptions::default(), o).await
    }

    fn emit_if(&self, reason: WorkspaceChangeReason, target: Option<EventTarget>) {
        if let Some(target) = target {
            self.emit(reason, target);
        }
    }

    /// Renames, recolours, hides or favourites a workspace.
    ///
    /// # Errors
    ///
    /// `NotFound`, `InvalidArgument`, `PreconditionFailed` (`alreadyExists`).
    pub async fn update(
        &self,
        id: &str,
        patch: &WorkspacePatch,
        o: &CallOptions,
    ) -> Result<Workspace> {
        let name = patch.name.as_deref().map(valid_name).transpose()?;
        if let Some(Some(c)) = &patch.color
            && !is_color(c)
        {
            return Err(bad_color());
        }
        let changed = self
            .change(
                |doc| {
                    if !doc.workspaces.iter().any(|w| w.id == id) {
                        return Err(not_found_workspace(id));
                    }
                    if let Some(name) = &name
                        && doc
                            .workspaces
                            .iter()
                            .any(|w| w.id != id && name_key(&w.name) == name_key(name))
                    {
                        return Err(taken(name));
                    }
                    let mut next = doc.clone();
                    for w in next.workspaces.iter_mut().filter(|w| w.id == id) {
                        if let Some(name) = &name {
                            w.name.clone_from(name);
                        }
                        if let Some(hidden) = patch.hidden {
                            w.hidden = hidden;
                        }
                        if let Some(favourite) = patch.favourite {
                            w.favourite = favourite;
                        }
                        if let Some(color) = &patch.color {
                            w.color.clone_from(color);
                        }
                    }
                    Ok(next)
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Updated,
            changed.then(|| (Some(id.to_owned()), None)),
        );
        self.get(id, &ListOptions::default(), o).await
    }

    /// Deletes a workspace (its repositories stay on disk; unused records are dropped).
    ///
    /// # Errors
    ///
    /// `NotFound`.
    pub async fn remove(&self, id: &str, o: &CallOptions) -> Result<()> {
        let changed = self
            .change(
                |doc| {
                    if !doc.workspaces.iter().any(|w| w.id == id) {
                        return Err(not_found_workspace(id));
                    }
                    let mut next = doc.clone();
                    next.workspaces.retain(|w| w.id != id);
                    Ok(collect_garbage(next))
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Removed,
            changed.then(|| (Some(id.to_owned()), None)),
        );
        Ok(())
    }

    /// Sets the display order: `ids` must list every workspace exactly once.
    ///
    /// # Errors
    ///
    /// `InvalidArgument`.
    pub async fn reorder(&self, ids: &[String], o: &CallOptions) -> Result<()> {
        let changed = self
            .change(
                |doc| {
                    let known: HashSet<&str> =
                        doc.workspaces.iter().map(|w| w.id.as_str()).collect();
                    let unique: HashSet<&str> = ids.iter().map(String::as_str).collect();
                    if ids.len() != known.len()
                        || unique.len() != ids.len()
                        || !ids.iter().all(|i| known.contains(i.as_str()))
                    {
                        return Err(invalid(ws_message!(
                            "order.invalid",
                            "The order must list every workspace exactly once."
                        )));
                    }
                    let order: HashMap<&str, u64> =
                        ids.iter().map(String::as_str).zip(0_u64..).collect();
                    let mut next = doc.clone();
                    for w in &mut next.workspaces {
                        if let Some(o) = order.get(w.id.as_str()) {
                            w.order = *o;
                        }
                    }
                    Ok(next)
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Reordered,
            changed.then_some((None, None)),
        );
        Ok(())
    }

    /// Adds the repository at `path` to a manual workspace (idempotent).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (relative path), `NotFound` (workspace, or the folder),
    /// `NotARepository`, `PreconditionFailed` (`syncedWorkspace`: its members come from the
    /// source).
    pub async fn add_repo(
        &self,
        workspace_id: &str,
        path: &str,
        o: &CallOptions,
    ) -> Result<WorkspaceRepo> {
        let abs = absolute(path)?;
        self.manual(workspace_id)?;
        if self.deps.fs.stat(Path::new(&abs), o).await?.is_none() {
            return Err(path_missing(&abs));
        }
        if detect_repository(self.deps.fs.as_ref(), &abs, o)
            .await?
            .is_none()
        {
            return Err(not_a_repository(&abs));
        }
        let now = self.now();
        let mut repo_id = String::new();
        let changed = self
            .change(
                |doc| {
                    let ws = doc
                        .workspaces
                        .iter()
                        .find(|w| w.id == workspace_id)
                        .ok_or_else(|| not_found_workspace(workspace_id))?;
                    if ws.kind != WorkspaceKind::Manual {
                        return Err(synced(&ws.id));
                    }
                    let ensured = ensure_repo(doc, &abs, now, None);
                    repo_id.clone_from(&ensured.record.id);
                    let mut next = ensured.doc;
                    for w in &mut next.workspaces {
                        if w.id == workspace_id && !w.repo_ids.contains(&repo_id) {
                            w.repo_ids.push(repo_id.clone());
                        }
                    }
                    Ok(next)
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Repos,
            changed.then(|| (Some(workspace_id.to_owned()), Some(repo_id.clone()))),
        );
        self.repo_view(&repo_id)
    }

    /// Removes a repository from a workspace. In a synced workspace the path is remembered
    /// (`excluded`) so the next sync does not bring it back.
    ///
    /// # Errors
    ///
    /// `NotFound`.
    pub async fn remove_repo(
        &self,
        workspace_id: &str,
        repo_id: &str,
        o: &CallOptions,
    ) -> Result<()> {
        let changed = self
            .change(
                |doc| {
                    let ws = doc
                        .workspaces
                        .iter()
                        .find(|w| w.id == workspace_id)
                        .ok_or_else(|| not_found_workspace(workspace_id))?;
                    let rec = doc
                        .repos
                        .iter()
                        .find(|x| x.id == repo_id)
                        .filter(|_| ws.repo_ids.iter().any(|i| i == repo_id))
                        .ok_or_else(|| not_found_repo(repo_id))?;
                    let key = path_key_of(&rec.path);
                    let exclude = ws.kind != WorkspaceKind::Manual
                        && !ws.excluded.iter().any(|p| path_key_of(p) == key);
                    let rec_path = rec.path.clone();
                    let mut next = doc.clone();
                    for w in next.workspaces.iter_mut().filter(|w| w.id == workspace_id) {
                        w.repo_ids.retain(|i| i != repo_id);
                        if exclude {
                            w.excluded.push(rec_path.clone());
                        }
                    }
                    Ok(collect_garbage(next))
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Repos,
            changed.then(|| (Some(workspace_id.to_owned()), Some(repo_id.to_owned()))),
        );
        Ok(())
    }

    /// Allows a path again in a synced workspace (undoes a `remove_repo`) and syncs it.
    ///
    /// # Errors
    ///
    /// `InvalidArgument`, `NotFound`, and those of [`refresh`](Self::refresh).
    pub async fn include(
        &self,
        workspace_id: &str,
        path: &str,
        o: &CallOptions,
    ) -> Result<SyncResult> {
        let abs = absolute(path)?;
        let key = path_key_of(&abs);
        let changed = self
            .change(
                |doc| {
                    if !doc.workspaces.iter().any(|w| w.id == workspace_id) {
                        return Err(not_found_workspace(workspace_id));
                    }
                    let mut next = doc.clone();
                    for w in next.workspaces.iter_mut().filter(|w| w.id == workspace_id) {
                        w.excluded.retain(|p| path_key_of(p) != key);
                    }
                    Ok(next)
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Updated,
            changed.then(|| (Some(workspace_id.to_owned()), None)),
        );
        self.refresh(workspace_id, o).await
    }

    /// Marks a repository as favourite (or not). An unfavourited repository that no workspace
    /// lists is forgotten; the result then reports what it was.
    ///
    /// # Errors
    ///
    /// `NotFound`.
    pub async fn set_favourite(
        &self,
        repo_id: &str,
        favourite: bool,
        o: &CallOptions,
    ) -> Result<WorkspaceRepo> {
        let mut before = None;
        let changed = self
            .change(
                |doc| {
                    let rec = doc
                        .repos
                        .iter()
                        .find(|x| x.id == repo_id)
                        .ok_or_else(|| not_found_repo(repo_id))?;
                    before = Some(rec.clone());
                    let mut next = doc.clone();
                    for r in next.repos.iter_mut().filter(|r| r.id == repo_id) {
                        r.favourite = favourite;
                    }
                    Ok(collect_garbage(next))
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Updated,
            changed.then(|| (None, Some(repo_id.to_owned()))),
        );
        match (self.repo_view(repo_id), before) {
            (Err(_), Some(before)) => {
                let mut view = repo_view(&before, None);
                view.favourite = favourite;
                Ok(view)
            }
            (view, _) => view,
        }
    }

    /// Sets (or with `None` clears) the display name of a repository.
    ///
    /// # Errors
    ///
    /// `NotFound`, `InvalidArgument`.
    pub async fn set_alias(
        &self,
        repo_id: &str,
        alias: Option<&str>,
        o: &CallOptions,
    ) -> Result<WorkspaceRepo> {
        let value = alias.map(valid_name).transpose()?;
        let changed = self
            .change(
                |doc| {
                    if !doc.repos.iter().any(|x| x.id == repo_id) {
                        return Err(not_found_repo(repo_id));
                    }
                    let mut next = doc.clone();
                    for r in next.repos.iter_mut().filter(|r| r.id == repo_id) {
                        r.alias.clone_from(&value);
                    }
                    Ok(next)
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Updated,
            changed.then(|| (None, Some(repo_id.to_owned()))),
        );
        self.repo_view(repo_id)
    }

    /// Imports a VS Code `.code-workspace` file as a workspace named after the file. Importing
    /// the same file again refreshes that workspace. Folders inside a repository map to the
    /// repository; missing folders, non-repositories and remote entries are reported in
    /// `skipped`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument`, `NotFound` (the file), `ParseError`, `Io`, `Cancelled`.
    pub async fn import_code_workspace(&self, path: &str, o: &CallOptions) -> Result<SyncResult> {
        let abs = absolute(path)?;
        let Some(stat) = self.deps.fs.stat(Path::new(&abs), o).await? else {
            return Err(fail(
                ErrorCode::NotFound,
                ws_message!("path.missing", "The file {path} does not exist.")
                    .with_param("path", abs.as_str()),
            ));
        };
        let max_bytes = u64::try_from(MAX_CODE_WORKSPACE_LENGTH * 4).unwrap_or(u64::MAX);
        if stat.kind != FileKind::File || stat.size > max_bytes {
            return Err(fail(
                ErrorCode::InvalidArgument,
                ws_message!(
                    "codeWorkspace.notFile",
                    "The path {path} is not a workspace file."
                )
                .with_param("path", abs.as_str()),
            ));
        }
        let text = self.deps.fs.read_text(Path::new(&abs), o).await?;
        let parsed = parse_code_workspace(&text, &abs)?;
        let mut skipped: Vec<SyncSkipped> = parsed
            .skipped
            .iter()
            .map(|s| SyncSkipped {
                path: s.entry.clone(),
                reason: s.reason.into(),
            })
            .collect();
        let fs = self.deps.fs.as_ref();
        let roots = map_pool(
            &parsed.folders,
            CHECK_CONCURRENCY,
            |folder, _| find_repository_root(fs, &folder.path, o),
            Some(&o.cancel),
        )
        .await;
        if let Some(e) = aborted_error(o) {
            return Err(e);
        }
        let mut entries: Vec<SyncEntry> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for (folder, slot) in parsed.folders.iter().zip(roots) {
            let Slot::Ran(root) = slot else {
                continue;
            };
            let root = match root {
                Ok(root) => root,
                Err(e) => {
                    let reason = match e.code() {
                        ErrorCode::Cancelled | ErrorCode::Timeout => return Err(e),
                        ErrorCode::NotFound => SyncSkipReason::Missing,
                        ErrorCode::NotARepository => SyncSkipReason::NotARepository,
                        _ => SyncSkipReason::Unreadable,
                    };
                    skipped.push(SyncSkipped {
                        path: folder.path.clone(),
                        reason,
                    });
                    continue;
                }
            };
            let key = path_key_of(&root.path);
            if !seen.insert(key.clone()) {
                skipped.push(SyncSkipped {
                    path: folder.path.clone(),
                    reason: SyncSkipReason::Duplicate,
                });
                continue;
            }
            let alias = folder
                .name
                .clone()
                .filter(|_| path_key_of(&folder.path) == key);
            entries.push(SyncEntry {
                path: root.path,
                alias,
            });
        }
        let spec = SyncedSpec {
            kind: WorkspaceKind::CodeWorkspace,
            name: code_workspace_name(&abs),
            source: abs,
        };
        self.sync(spec, entries, skipped, false, o).await
    }

    /// Creates or refreshes a workspace that contains every repository found below `path`
    /// (see [`scan_for_repositories`] for what is searched).
    ///
    /// # Errors
    ///
    /// `InvalidArgument`, `NotFound`, `Io`, `Cancelled`.
    pub async fn sync_folder(
        &self,
        path: &str,
        scan: &ScanOptions,
        o: &CallOptions,
    ) -> Result<SyncResult> {
        let abs = absolute(path)?;
        let found = scan_for_repositories(self.deps.fs.as_ref(), &abs, scan, o).await?;
        let base = base_name(&abs);
        let name = if base.is_empty() { abs.clone() } else { base };
        let entries = found
            .repos
            .into_iter()
            .map(|r| SyncEntry::at(r.path))
            .collect();
        let spec = SyncedSpec {
            kind: WorkspaceKind::Folder,
            source: abs,
            name,
        };
        self.sync(spec, entries, Vec::new(), found.truncated, o)
            .await
    }

    /// Re-reads the source of a synced workspace.
    ///
    /// # Errors
    ///
    /// `NotFound`, `PreconditionFailed` (`notSynced`) for a manual one, and those of the sync.
    pub async fn refresh(&self, workspace_id: &str, o: &CallOptions) -> Result<SyncResult> {
        let ws = self
            .slot
            .with_value(|d| d.workspaces.iter().find(|w| w.id == workspace_id).cloned())
            .ok_or_else(|| not_found_workspace(workspace_id))?;
        match (ws.kind, ws.source) {
            (WorkspaceKind::Folder, Some(source)) => {
                self.sync_folder(&source, &ScanOptions::default(), o).await
            }
            (WorkspaceKind::CodeWorkspace, Some(source)) => {
                self.import_code_workspace(&source, o).await
            }
            _ => Err(fail(
                ErrorCode::PreconditionFailed,
                ws_message!(
                    "workspace.notSynced",
                    "The workspace {id} has no source to refresh."
                )
                .with_param("id", ws.id.as_str()),
            )
            .with_detail("reason", "notSynced")),
        }
    }

    /// Points a repository at its new location after the folder moved (F-029). Every
    /// workspace that lists the repository follows.
    ///
    /// # Errors
    ///
    /// `NotFound` (repository, or the new folder), `NotARepository`, `InvalidArgument`
    /// (relative path), `PreconditionFailed` (`alreadyExists`: another record has that path).
    pub async fn relocate(
        &self,
        repo_id: &str,
        new_path: &str,
        o: &CallOptions,
    ) -> Result<WorkspaceRepo> {
        let abs = absolute(new_path)?;
        if !self
            .slot
            .with_value(|d| d.repos.iter().any(|r| r.id == repo_id))
        {
            return Err(not_found_repo(repo_id));
        }
        if self.deps.fs.stat(Path::new(&abs), o).await?.is_none() {
            return Err(path_missing(&abs));
        }
        if detect_repository(self.deps.fs.as_ref(), &abs, o)
            .await?
            .is_none()
        {
            return Err(not_a_repository(&abs));
        }
        let changed = self
            .change(
                |doc| {
                    if !doc.repos.iter().any(|x| x.id == repo_id) {
                        return Err(not_found_repo(repo_id));
                    }
                    if repo_by_path(doc, &abs).is_some_and(|other| other.id != repo_id) {
                        return Err(fail(
                            ErrorCode::PreconditionFailed,
                            ws_message!(
                                "repo.pathTaken",
                                "Another repository already uses {path}."
                            )
                            .with_param("path", abs.as_str()),
                        )
                        .with_detail("reason", "alreadyExists"));
                    }
                    let mut next = doc.clone();
                    for r in next.repos.iter_mut().filter(|r| r.id == repo_id) {
                        r.path.clone_from(&abs);
                    }
                    Ok(next)
                },
                o,
            )
            .await?;
        self.emit_if(
            WorkspaceChangeReason::Relocated,
            changed.then(|| (None, Some(repo_id.to_owned()))),
        );
        self.repo_view(repo_id)
    }

    /// Runs `action` over the repositories of a workspace (see [`run_bulk`]). Progress is
    /// reported to `b.on_progress` and as `workspaces.bulk` events.
    ///
    /// # Errors
    ///
    /// `NotFound` (workspace), `Unsupported` (service not provided), `Cancelled`; failures of
    /// single repositories are items of the result.
    pub async fn bulk(
        &self,
        action: BulkAction,
        workspace_id: &str,
        b: &BulkOptions,
        o: &CallOptions,
    ) -> Result<BulkResult> {
        let Some(sessions) = &self.deps.sessions else {
            return Err(fail(
                ErrorCode::Unsupported,
                ws_message!("bulk.unsupported", "Bulk actions are not available."),
            ));
        };
        let ws = self.get(workspace_id, &ListOptions::default(), o).await?;
        let deps = BulkDeps {
            sessions: sessions.clone(),
            fs: Arc::clone(&self.deps.fs),
            clock: Arc::clone(&self.deps.clock),
            fetch: self.deps.fetch.clone(),
            pull: self.deps.pull.clone(),
            concurrency: self.deps.concurrency,
        };
        let events = self.events.clone();
        let user = b.on_progress.clone();
        let listener: BulkProgressListener = Arc::new(move |e: &BulkProgress| {
            events.emit(&WorkspaceEvent::Bulk(e.clone()));
            if let Some(user) = &user {
                user(e);
            }
        });
        let options = BulkOptions {
            on_progress: Some(listener),
            ..b.clone()
        };
        run_bulk(&deps, &ws, action, &options, o).await
    }

    // ---------------------------------------------------------------------------------------

    fn manual(&self, workspace_id: &str) -> Result<()> {
        self.slot.with_value(|d| {
            let ws = d
                .workspaces
                .iter()
                .find(|w| w.id == workspace_id)
                .ok_or_else(|| not_found_workspace(workspace_id))?;
            if ws.kind == WorkspaceKind::Manual {
                Ok(())
            } else {
                Err(synced(&ws.id))
            }
        })
    }

    fn repo_view(&self, repo_id: &str) -> Result<WorkspaceRepo> {
        self.slot.with_value(|d| {
            d.repos
                .iter()
                .find(|r| r.id == repo_id)
                .map(|r| repo_view(r, None))
                .ok_or_else(|| not_found_repo(repo_id))
        })
    }

    /// Applies `f` to the document (loading it first when [`load`](Self::load) was not
    /// called); whether anything changed. The caller emits the event.
    async fn change(
        &self,
        f: impl FnMut(&WorkspacesDocument) -> Result<WorkspacesDocument> + Send,
        o: &CallOptions,
    ) -> Result<bool> {
        if !self.loaded.load(Ordering::SeqCst) {
            // As TS: a failed first load leaves the defaults (and any block) in place.
            let _ = self.slot.load(o).await;
        }
        self.slot.update(f, o).await
    }

    async fn sync(
        &self,
        spec: SyncedSpec,
        entries: Vec<SyncEntry>,
        mut skipped: Vec<SyncSkipped>,
        truncated: bool,
        o: &CallOptions,
    ) -> Result<SyncResult> {
        let now = self.now();
        let mut outcome = None;
        let changed = self
            .change(
                |doc| {
                    let next = reconcile_synced(doc, &spec, &entries, now, truncated);
                    if next.created && next.doc.workspaces.len() > MAX_WORKSPACES {
                        return Err(limit());
                    }
                    let d = next.doc.clone();
                    outcome = Some(next);
                    Ok(d)
                },
                o,
            )
            .await?;
        let Some(outcome) = outcome else {
            return Err(unexpected());
        };
        self.emit_if(
            WorkspaceChangeReason::Synced,
            changed.then(|| (Some(outcome.workspace_id.clone()), None)),
        );
        let ws = self
            .get(&outcome.workspace_id, &ListOptions::default(), o)
            .await?;
        let offered: HashSet<String> = entries.iter().map(|e| path_key_of(&e.path)).collect();
        for p in &ws.excluded {
            if offered.contains(&path_key_of(p)) {
                skipped.push(SyncSkipped {
                    path: p.clone(),
                    reason: SyncSkipReason::Excluded,
                });
            }
        }
        Ok(SyncResult {
            workspace: ws,
            created: outcome.created,
            added: outcome.added.len(),
            removed: outcome.removed.len(),
            skipped,
            truncated,
        })
    }

    /// Which used repositories are missing (`true`), by id. `only` restricts the check to the
    /// repositories of one workspace.
    async fn check_missing(
        &self,
        doc: &WorkspacesDocument,
        only: Option<&str>,
        o: &CallOptions,
    ) -> Result<HashMap<String, bool>> {
        let used: HashSet<&str> = doc
            .workspaces
            .iter()
            .filter(|w| only.is_none_or(|id| w.id == id))
            .flat_map(|w| w.repo_ids.iter().map(String::as_str))
            .collect();
        let repos: Vec<_> = doc
            .repos
            .iter()
            .filter(|r| used.contains(r.id.as_str()))
            .collect();
        let fs = self.deps.fs.as_ref();
        let slots = map_pool(
            &repos,
            clamp_concurrency(None, CHECK_CONCURRENCY, CHECK_CONCURRENCY),
            |r, _| async move {
                match fs.stat(Path::new(&r.path), o).await {
                    Ok(s) => Ok(s.map(|s| s.kind) != Some(FileKind::Directory)),
                    Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => {
                        Err(e)
                    }
                    // Unreadable (permissions): not known to be missing.
                    Err(_) => Ok(false),
                }
            },
            Some(&o.cancel),
        )
        .await;
        if let Some(e) = aborted_error(o) {
            return Err(e);
        }
        let mut out = HashMap::new();
        for (r, slot) in repos.iter().zip(slots) {
            let Slot::Ran(missing) = slot else {
                continue;
            };
            out.insert(r.id.clone(), missing?);
        }
        Ok(out)
    }
}

impl WorkspaceSource for WorkspaceService {
    fn get<'a>(&'a self, id: &'a str, o: &'a CallOptions) -> BoxFuture<'a, Result<Workspace>> {
        Box::pin(async move { WorkspaceService::get(self, id, &ListOptions::default(), o).await })
    }
}

#[cfg(test)]
#[path = "workspace_service_tests.rs"]
mod tests;
