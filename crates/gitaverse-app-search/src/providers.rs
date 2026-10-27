//! The built-in search providers (port of `search/providers.ts`): branches, tags, files,
//! commands, repositories and worktrees, plus a generic list provider for hosts and modules that
//! own other data (profiles, settings).

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_app_commands::{CommandDescriptor, CommandRegistry};
use gitaverse_app_queries::{QuerySession, RefsService, RefsView};
use gitaverse_app_session::{RegistryEvent, RepoSummary, RepositoryRegistry};
use gitaverse_domain::{ChangeArea, Ref, RepoRelativePath, Revspec, TreeEntryType};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, Release, Result};

use crate::join::join_all;
use crate::text::cmp_utf16;
use crate::types::{
    ChangeCallback, SearchEntry, SearchKind, SearchProvider, SearchScope, SearchSession,
};

/// The last path segment of a native or repository path (either separator, trailing ones
/// ignored); the path itself when it has none (a root).
pub fn base_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let name = trimmed
        .rfind(['/', '\\'])
        .map_or(trimmed, |at| trimmed.get(at + 1..).unwrap_or(""));
    if name.is_empty() { path } else { name }
}

/// What the branch and tag providers read (TS `Pick<RefsService, 'list'>`). Implemented by
/// [`RefsService`]; tests substitute their own.
pub trait RefsSource: Send + Sync {
    /// The refs view of `session`.
    ///
    /// # Errors
    ///
    /// The engine's failure, `Cancelled`/`Timeout`.
    fn list<'a>(
        &'a self,
        session: &'a QuerySession,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RefsView>>>;
}

impl RefsSource for RefsService {
    fn list<'a>(
        &'a self,
        session: &'a QuerySession,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RefsView>>> {
        Box::pin(RefsService::list(self, session, opts))
    }
}

const BRANCH_AREAS: [ChangeArea; 2] = [ChangeArea::Refs, ChangeArea::Head];
const TAG_AREAS: [ChangeArea; 1] = [ChangeArea::Refs];
const FILE_AREAS: [ChangeArea; 1] = [ChangeArea::Head];

struct BranchProvider {
    refs: Arc<dyn RefsSource>,
}

impl SearchProvider for BranchProvider {
    fn name(&self) -> &'static str {
        "branches"
    }
    fn kind(&self) -> SearchKind {
        SearchKind::Branch
    }
    fn scope(&self) -> SearchScope {
        SearchScope::Repo
    }
    fn areas(&self) -> Option<&[ChangeArea]> {
        Some(&BRANCH_AREAS)
    }
    fn list<'a>(
        &'a self,
        session: Option<&'a SearchSession>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<SearchEntry>>> {
        Box::pin(async move {
            let Some(session) = session else {
                return Ok(Vec::new());
            };
            let view = self.refs.list(session, opts).await?;
            let entry = |r: &Ref, detail: &str| {
                SearchEntry::new(SearchKind::Branch, r.name.as_str(), r.name.short())
                    .with_detail(detail)
            };
            let mut entries: Vec<SearchEntry> = view
                .local
                .iter()
                .map(|r| {
                    let current = view.head.ref_name.as_ref() == Some(&r.name);
                    entry(r, if current { "current" } else { "local" })
                })
                .collect();
            for g in &view.remotes {
                entries.extend(g.refs.iter().map(|r| entry(r, "remote")));
            }
            Ok(entries)
        })
    }
}

/// Local and remote branches (`RefsService`), refreshed when refs or HEAD change (TS
/// `branchProvider`).
pub fn branch_provider(refs: Arc<dyn RefsSource>) -> Arc<dyn SearchProvider> {
    Arc::new(BranchProvider { refs })
}

struct TagProvider {
    refs: Arc<dyn RefsSource>,
}

impl SearchProvider for TagProvider {
    fn name(&self) -> &'static str {
        "tags"
    }
    fn kind(&self) -> SearchKind {
        SearchKind::Tag
    }
    fn scope(&self) -> SearchScope {
        SearchScope::Repo
    }
    fn areas(&self) -> Option<&[ChangeArea]> {
        Some(&TAG_AREAS)
    }
    fn list<'a>(
        &'a self,
        session: Option<&'a SearchSession>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<SearchEntry>>> {
        Box::pin(async move {
            let Some(session) = session else {
                return Ok(Vec::new());
            };
            let view = self.refs.list(session, opts).await?;
            Ok(view
                .tags
                .iter()
                .map(|r| {
                    SearchEntry::new(SearchKind::Tag, r.name.as_str(), r.name.short())
                        .with_detail("tag")
                })
                .collect())
        })
    }
}

/// Tags (`RefsService`), refreshed when refs change (TS `tagProvider`).
pub fn tag_provider(refs: Arc<dyn RefsSource>) -> Arc<dyn SearchProvider> {
    Arc::new(TagProvider { refs })
}

/// A replacement of the file provider's listing (TS `FileProviderOptions.list`), for example a
/// host that runs `git ls-files`.
pub trait FileLister: Send + Sync {
    /// The repository-relative paths of `session`'s files.
    ///
    /// # Errors
    ///
    /// The listing's failure, `Cancelled`/`Timeout`.
    fn list<'a>(
        &'a self,
        session: &'a SearchSession,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>>;
}

/// Options of [`file_provider`] (TS `FileProviderOptions`).
#[derive(Clone, Default)]
pub struct FileProviderOptions {
    /// Most paths indexed per repository (default [`DEFAULT_MAX_FILES`]); the rest is dropped.
    pub max_files: Option<usize>,
    /// Directories read concurrently (default 4).
    pub concurrency: Option<usize>,
    /// Replaces the default listing (the committed tree at HEAD through `BlobPort::ls_tree`).
    pub list: Option<Arc<dyn FileLister>>,
}

impl fmt::Debug for FileProviderOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileProviderOptions")
            .field("max_files", &self.max_files)
            .field("concurrency", &self.concurrency)
            .field("list", &self.list.is_some())
            .finish()
    }
}

/// Default and ceiling of [`FileProviderOptions::max_files`] (TS `defaultMaxFiles`).
pub const DEFAULT_MAX_FILES: usize = 500_000;

struct FileProvider {
    max_files: usize,
    concurrency: usize,
    list: Option<Arc<dyn FileLister>>,
}

impl SearchProvider for FileProvider {
    fn name(&self) -> &'static str {
        "files"
    }
    fn kind(&self) -> SearchKind {
        SearchKind::File
    }
    fn scope(&self) -> SearchScope {
        SearchScope::Repo
    }
    fn areas(&self) -> Option<&[ChangeArea]> {
        Some(&FILE_AREAS)
    }
    fn list<'a>(
        &'a self,
        session: Option<&'a SearchSession>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<SearchEntry>>> {
        Box::pin(async move {
            let Some(session) = session else {
                return Ok(Vec::new());
            };
            let paths = match &self.list {
                Some(list) => list.list(session, opts).await?,
                None => walk_tree(session, self.max_files, self.concurrency, opts).await?,
            };
            Ok(paths
                .into_iter()
                .take(self.max_files)
                .map(|p| SearchEntry::new(SearchKind::File, p.clone(), p))
                .collect())
        })
    }
}

/// The files of the repository (committed tree at HEAD, directories walked with `ls_tree`),
/// refreshed when HEAD changes (TS `fileProvider`). An unborn HEAD has no files. Submodules are
/// not entered; untracked and staged-new files are not listed.
pub fn file_provider(opts: FileProviderOptions) -> Arc<dyn SearchProvider> {
    Arc::new(FileProvider {
        max_files: opts.max_files.unwrap_or(DEFAULT_MAX_FILES).max(1),
        concurrency: opts.concurrency.unwrap_or(4).max(1),
        list: opts.list,
    })
}

/// The shared state of one level of the tree walk.
struct Walk {
    cursor: usize,
    next: Vec<RepoRelativePath>,
    files: Vec<String>,
    failed: Option<AppError>,
}

fn walk(m: &Mutex<Walk>) -> std::sync::MutexGuard<'_, Walk> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn walk_tree(
    session: &SearchSession,
    max_files: usize,
    concurrency: usize,
    o: &CallOptions,
) -> Result<Vec<String>> {
    let head = session.engine.discovery.head(&session.info, o).await?;
    let Some(oid) = head.oid else {
        return Ok(Vec::new());
    };
    // An object id is a valid revspec.
    let rev = Revspec::from(oid);
    let state = Mutex::new(Walk {
        cursor: 0,
        next: Vec::new(),
        files: Vec::new(),
        failed: None,
    });
    let mut level: Vec<Option<RepoRelativePath>> = vec![None];
    while !level.is_empty() && walk(&state).files.len() < max_files {
        walk(&state).cursor = 0;
        let dirs = &level;
        let rev = &rev;
        let state_ref = &state;
        let worker = || async move {
            loop {
                let dir = {
                    let mut s = walk(state_ref);
                    if s.failed.is_some() || s.cursor >= dirs.len() || s.files.len() >= max_files {
                        return;
                    }
                    if let Some(reason) = o.cancel.reason() {
                        s.failed = Some(reason);
                        return;
                    }
                    s.cursor += 1;
                    dirs.get(s.cursor - 1).cloned().flatten()
                };
                let r = session
                    .engine
                    .blob
                    .ls_tree(&session.info, rev, dir.as_ref(), o)
                    .await;
                let mut s = walk(state_ref);
                match r {
                    Err(e) => {
                        s.failed = Some(e);
                        return;
                    }
                    Ok(entries) => {
                        for e in entries {
                            match e.entry_type {
                                TreeEntryType::Tree => s.next.push(e.path),
                                TreeEntryType::Blob => s.files.push(e.path.into_string()),
                                TreeEntryType::Commit => {}
                            }
                        }
                    }
                }
            }
        };
        join_all((0..concurrency.min(dirs.len())).map(|_| worker()).collect()).await;
        let mut s = walk(&state);
        if let Some(e) = s.failed.take() {
            return Err(e);
        }
        level = std::mem::take(&mut s.next).into_iter().map(Some).collect();
    }
    let mut files = std::mem::take(&mut walk(&state).files);
    files.sort_by(|a, b| cmp_utf16(a, b));
    files.truncate(max_files);
    Ok(files)
}

/// What [`command_provider`] reads (TS `Pick<CommandRegistry, 'list'>`). Implemented by
/// [`CommandRegistry`].
pub trait CommandList: Send + Sync {
    /// The registered commands.
    fn list(&self) -> Vec<CommandDescriptor>;
}

impl CommandList for CommandRegistry {
    fn list(&self) -> Vec<CommandDescriptor> {
        CommandRegistry::list(self)
    }
}

/// The label of a command type (TS `CommandProviderOptions.titleOf`).
pub type CommandTitle = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// Options of [`command_provider`] (TS `CommandProviderOptions`).
#[derive(Clone, Default)]
pub struct CommandProviderOptions {
    /// The label of a command (default: its type, such as `branch.create`).
    pub title_of: Option<CommandTitle>,
}

impl fmt::Debug for CommandProviderOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandProviderOptions")
            .field("title_of", &self.title_of.is_some())
            .finish()
    }
}

struct CommandProvider {
    registry: Arc<dyn CommandList>,
    title_of: Option<CommandTitle>,
}

/// The TS string of a serde enum value (`local`, `network`, ...).
fn wire_name(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

impl SearchProvider for CommandProvider {
    fn name(&self) -> &'static str {
        "commands"
    }
    fn kind(&self) -> SearchKind {
        SearchKind::Command
    }
    fn scope(&self) -> SearchScope {
        SearchScope::Global
    }
    fn list<'a>(
        &'a self,
        _session: Option<&'a SearchSession>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<SearchEntry>>> {
        let entries = self
            .registry
            .list()
            .into_iter()
            .map(|d| {
                let label = self
                    .title_of
                    .as_ref()
                    .map_or_else(|| d.command_type.clone(), |t| t(&d.command_type));
                SearchEntry::new(SearchKind::Command, d.command_type.clone(), label)
                    .with_detail(wire_name(&d.category))
                    .with_keywords(
                        d.command_type
                            .split(['.', '_', '-'])
                            .filter(|w| !w.is_empty()),
                    )
            })
            .collect();
        Box::pin(std::future::ready(Ok(entries)))
    }
}

/// The registered command handlers (`CommandRegistry::list`), read on every refresh (TS
/// `commandProvider`).
pub fn command_provider(
    registry: Arc<dyn CommandList>,
    opts: CommandProviderOptions,
) -> Arc<dyn SearchProvider> {
    Arc::new(CommandProvider {
        registry,
        title_of: opts.title_of,
    })
}

/// The registry events [`RegistryView`] reports (TS `'repo.opened' | 'repo.closed'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RegistryViewEvent {
    /// `repo.opened`.
    Opened,
    /// `repo.closed`.
    Closed,
}

impl RegistryViewEvent {
    /// The TypeScript event name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Opened => "repo.opened",
            Self::Closed => "repo.closed",
        }
    }
}

/// What [`repo_provider`] and [`worktree_provider`] read: the registry's list and events (TS
/// `RegistryView`). Implemented by [`RepositoryRegistry`].
pub trait RegistryView: Send + Sync {
    /// The open sessions.
    fn list(&self) -> Vec<RepoSummary>;

    /// Calls `f` on every `event` until the returned guard is released or dropped.
    fn on(&self, event: RegistryViewEvent, f: ChangeCallback) -> Release;
}

impl RegistryView for RepositoryRegistry {
    fn list(&self) -> Vec<RepoSummary> {
        RepositoryRegistry::list(self)
    }

    fn on(&self, event: RegistryViewEvent, f: ChangeCallback) -> Release {
        self.events.on(move |e| {
            let hit = matches!(
                (event, e),
                (RegistryViewEvent::Opened, RegistryEvent::Opened { .. })
                    | (RegistryViewEvent::Closed, RegistryEvent::Closed { .. })
            );
            if hit {
                f();
            }
        })
    }
}

fn registry_subscribe(registry: &dyn RegistryView, on_change: ChangeCallback) -> Release {
    let a = registry.on(RegistryViewEvent::Opened, Arc::clone(&on_change));
    let b = registry.on(RegistryViewEvent::Closed, on_change);
    Release::new(move || {
        a.release();
        b.release();
    })
}

struct SessionListProvider {
    registry: Arc<dyn RegistryView>,
    linked: bool,
}

impl SearchProvider for SessionListProvider {
    fn name(&self) -> &str {
        if self.linked { "worktrees" } else { "repos" }
    }
    fn kind(&self) -> SearchKind {
        if self.linked {
            SearchKind::Worktree
        } else {
            SearchKind::Repo
        }
    }
    fn scope(&self) -> SearchScope {
        SearchScope::Global
    }
    fn list<'a>(
        &'a self,
        _session: Option<&'a SearchSession>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<SearchEntry>>> {
        let kind = self.kind();
        let entries = self
            .registry
            .list()
            .into_iter()
            .filter(|s| s.is_linked_worktree == self.linked)
            .map(|s| SearchEntry::new(kind, s.path.clone(), base_name(&s.path)).with_detail(s.path))
            .collect();
        Box::pin(std::future::ready(Ok(entries)))
    }
    fn subscribe(&self, on_change: ChangeCallback) -> Option<Release> {
        Some(registry_subscribe(self.registry.as_ref(), on_change))
    }
}

/// The open repositories (main worktrees), refreshed when one opens or closes (TS
/// `repoProvider`).
pub fn repo_provider(registry: Arc<dyn RegistryView>) -> Arc<dyn SearchProvider> {
    Arc::new(SessionListProvider {
        registry,
        linked: false,
    })
}

/// The open linked worktrees, refreshed when one opens or closes (TS `worktreeProvider`).
pub fn worktree_provider(registry: Arc<dyn RegistryView>) -> Arc<dyn SearchProvider> {
    Arc::new(SessionListProvider {
        registry,
        linked: true,
    })
}

/// The entries of a [`list_provider`] (TS `ListProviderOptions.entries`, which may answer
/// synchronously or with a promise).
#[derive(Clone)]
pub enum ListEntries {
    /// Answers synchronously.
    Sync(SyncEntries),
    /// Answers asynchronously.
    Async(AsyncEntries),
}

/// The synchronous form of [`ListEntries`].
pub type SyncEntries = Arc<dyn Fn(&CallOptions) -> Vec<SearchEntry> + Send + Sync>;

/// The asynchronous form of [`ListEntries`].
pub type AsyncEntries =
    Arc<dyn Fn(&CallOptions) -> BoxFuture<'static, Vec<SearchEntry>> + Send + Sync>;

impl fmt::Debug for ListEntries {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Sync(_) => "ListEntries::Sync",
            Self::Async(_) => "ListEntries::Async",
        })
    }
}

/// The change reporting of a [`list_provider`] (TS `ListProviderOptions.subscribe`).
pub type ListSubscribe = Arc<dyn Fn(ChangeCallback) -> Release + Send + Sync>;

/// Options of [`list_provider`] (TS `ListProviderOptions`).
#[derive(Clone)]
pub struct ListProviderOptions {
    /// The provider's name.
    pub name: String,
    /// The kind of its entries.
    pub kind: SearchKind,
    /// Its entries.
    pub entries: ListEntries,
    /// Reports changes of the entries (`None`: the provider does not report changes).
    pub subscribe: Option<ListSubscribe>,
}

impl fmt::Debug for ListProviderOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListProviderOptions")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("subscribe", &self.subscribe.is_some())
            .finish_non_exhaustive()
    }
}

struct ListProvider {
    opts: ListProviderOptions,
}

impl SearchProvider for ListProvider {
    fn name(&self) -> &str {
        &self.opts.name
    }
    fn kind(&self) -> SearchKind {
        self.opts.kind
    }
    fn scope(&self) -> SearchScope {
        SearchScope::Global
    }
    fn list<'a>(
        &'a self,
        _session: Option<&'a SearchSession>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<SearchEntry>>> {
        Box::pin(async move {
            if let Some(reason) = opts.cancel.reason() {
                return Err(reason);
            }
            Ok(match &self.opts.entries {
                ListEntries::Sync(f) => f(opts),
                ListEntries::Async(f) => f(opts).await,
            })
        })
    }
    fn subscribe(&self, on_change: ChangeCallback) -> Option<Release> {
        self.opts.subscribe.as_ref().map(|s| s(on_change))
    }
}

/// A global provider over a function, for data other modules own (profiles, settings): the
/// host registers `list_provider(ListProviderOptions { name: "settings", kind:
/// SearchKind::Setting, ... })` (TS `listProvider`).
pub fn list_provider(opts: ListProviderOptions) -> Arc<dyn SearchProvider> {
    Arc::new(ListProvider { opts })
}
