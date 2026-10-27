//! Test support of the local handlers' integration tests (the TS helpers that `mapping.test.ts`,
//! `undo-helpers.test.ts` and `faults.test.ts` define at the top of each file): the handler
//! lookup and its `run`, snapshots, injected failures and read port overrides.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "each test binary uses a part of the shared test support"
)]

pub mod real;

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use gitaverse_app_commands::{
    AnyCommandHandler, PreparedCommand, RecordedMessage, RefsMode, RepoSnapshot, Warning,
};
use gitaverse_app_local::{LocalHandlerDeps, local_handlers};
use gitaverse_application_testing::local::UnitContext;
use gitaverse_domain::{
    HeadKind, HeadState, Oid, Ref, RefName, RefObjectType, RepoPath, RepositoryInfo, StashRef,
    WorkingTreeStatus,
};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    FileSystemPort, RefEnrichField, RefListOptions, RefsPort, StatusOptions, StatusPort,
};
use gitaverse_testing::InMemoryFileSystem;
use serde_json::Value;

/// Runs `fut` to completion on the current thread.
pub fn block<T>(fut: impl Future<Output = T>) -> T {
    smol::block_on(fut)
}

/// An object id of 40 `c` characters.
pub fn o(c: &str) -> Oid {
    Oid::parse(&c.repeat(40)).unwrap()
}

/// 40 `c` characters.
pub fn hex(c: &str) -> String {
    c.repeat(40)
}

/// An `AppError` with `code` and a `test.<code>` key (TS `failure(code)`).
pub fn error(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("test.failure", "failure"))
}

/// `Err(error(code))`.
pub fn failure<T>(code: ErrorCode) -> Result<T> {
    Err(error(code))
}

/// A warning with `code` (`{ code, message: { key: 'k', fallback: 'f' } }`).
pub fn warning(code: &str) -> Warning {
    Warning::new(code, RecordedMessage::new("k", "f"))
}

/// A ref (TS `ref(name, oid, extra)` of `mapping.test.ts`).
pub fn a_ref(name: &str, oid: &str, object_type: RefObjectType) -> Ref {
    Ref {
        name: RefName::parse(name).unwrap(),
        oid: Oid::parse(oid).unwrap(),
        object_type,
        peeled: None,
        is_head: false,
        upstream: None,
        upstream_remote: None,
        track: None,
        worktree_path: None,
        annotation: None,
        ahead_behind_head: None,
    }
}

/// A branch HEAD.
pub fn branch_head(name: &str, oid: Option<Oid>) -> HeadState {
    HeadState {
        kind: HeadKind::Branch,
        ref_name: Some(RefName::parse(name).unwrap()),
        oid,
    }
}

/// A snapshot on `refs/heads/main` at `b…` (TS `snapshot(over)`); adjust the fields.
pub fn snapshot() -> RepoSnapshot {
    RepoSnapshot {
        id: "snap".to_owned(),
        worktree: RepoPath::parse("/repo").unwrap(),
        head: branch_head("refs/heads/main", Some(o("b"))),
        refs: o("c"),
        refs_mode: RefsMode::List,
        index_tree: None,
        index_captured: false,
        backup: None,
        backup_paths: Vec::new(),
        at: 0,
        commit: o("d"),
        warnings: Vec::new(),
    }
}

/// The local handlers over an in-memory file system, by command type.
pub fn handlers() -> HashMap<String, Arc<dyn AnyCommandHandler>> {
    handlers_over(Arc::new(InMemoryFileSystem::new()))
}

/// The local handlers over `fs`, by command type.
pub fn handlers_over(fs: Arc<dyn FileSystemPort>) -> HashMap<String, Arc<dyn AnyCommandHandler>> {
    local_handlers(&LocalHandlerDeps::new(fs))
        .into_iter()
        .map(|h| (h.command_type().to_owned(), h))
        .collect()
}

/// The handler of `kind`.
pub fn h(kind: &str) -> Arc<dyn AnyCommandHandler> {
    handlers()
        .remove(kind)
        .unwrap_or_else(|| panic!("no handler for {kind}"))
}

/// `kind` with `params` validated (TS `h(kind).schema.parse(params)`).
#[expect(
    clippy::needless_pass_by_value,
    reason = "callers pass `json!` literals, as the TS tests pass object literals"
)]
pub fn prepared(kind: &str, params: Value) -> Arc<dyn PreparedCommand> {
    match h(kind).prepare(&params) {
        Ok(p) => p,
        Err(issues) => panic!("{kind}: invalid params {params}: {issues:?}"),
    }
}

/// Preconditions, then (when they pass) execute (TS `run(c, kind, params)`).
pub async fn run(
    c: &UnitContext,
    kind: &str,
    params: Value,
) -> (Result<Vec<Warning>>, Option<Result<Value>>) {
    let p = prepared(kind, params);
    let pre = p.preconditions(&c.ctx).await;
    if pre.is_err() {
        return (pre, None);
    }
    let exec = p.execute(&c.ctx).await;
    (pre, Some(exec))
}

/// The error code of a failed result.
pub fn code<T: std::fmt::Debug>(r: &Result<T>) -> ErrorCode {
    match r {
        Ok(v) => panic!("expected an error, got Ok({v:?})"),
        Err(e) => e.code(),
    }
}

type StashList = Arc<dyn Fn() -> Vec<StashRef> + Send + Sync>;

/// A `RefsPort` answering `stashes` from a closure and everything else from `inner` (TS
/// `{ ...refs, stashes: () => ... }`).
pub struct StashesOverride {
    inner: Arc<dyn RefsPort>,
    list: StashList,
}

impl StashesOverride {
    /// `inner` with `stashes` answered by `list`.
    pub fn wrap(
        inner: Arc<dyn RefsPort>,
        list: impl Fn() -> Vec<StashRef> + Send + Sync + 'static,
    ) -> Arc<dyn RefsPort> {
        Arc::new(Self {
            inner,
            list: Arc::new(list),
        })
    }
}

impl RefsPort for StashesOverride {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        self.inner.list(repo, list, opts)
    }

    fn enrich<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        refs: &'a [RefName],
        fields: &'a [RefEnrichField],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        self.inner.enrich(repo, refs, fields, opts)
    }

    fn stashes<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<StashRef>>> {
        Box::pin(std::future::ready(Ok((self.list)())))
    }
}

/// A `StatusPort` answering with a fixed status (TS `{ status: () => ok(...) }`).
pub struct FixedStatus(pub WorkingTreeStatus);

impl StatusPort for FixedStatus {
    fn status<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _status: &'a StatusOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
}

/// A stash entry (TS `entry(index, c)` of `undo-helpers.test.ts`).
pub fn stash_entry(index: u32, c: &str) -> StashRef {
    StashRef {
        index,
        oid: o(c),
        base_oid: o("0"),
        index_oid: o("0"),
        untracked_oid: None,
        message: format!("m{c}"),
        time: 0,
    }
}
