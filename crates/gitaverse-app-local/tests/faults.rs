//! Port of `local/faults.test.ts`: fault injection over every handler. With permissive write
//! ports (plausible successes) over an in-memory scenario, the N-th port call of a step fails
//! with `Io`, for every N until the step makes fewer calls. Every failure must come back as a
//! value (never a panic), and the step must stop at the failure (no later port call). Covers
//! preconditions + execute, undo and redo.
//!
//! TS runs one `it.each` row per case; here each row is a loop iteration of one test whose
//! failure message names the row (`kind #index`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "tests: assertions"
)]

#[path = "support/faulty.rs"]
mod faulty;
mod support;

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;

use futures_lite::FutureExt;
use gitaverse_app_commands::{
    AnyCommandHandler, CommandContext, CommandEngine, PreparedCommand, RefsMode, RepoSnapshot,
    command_engine,
};
use gitaverse_application_testing::local::{
    ModelSession, commit_files, model_session, repo_builder, writes,
};
use gitaverse_domain::{
    ConfigScope, HeadKind, HeadState, Oid, Ref, RefName, RefObjectType, RepoPath, RepoRelativePath,
    RepositoryInfo, Revspec, SignatureState, SignatureStatus, StashRef, Submodule, SubmoduleState,
    TreeEntry, Worktree, WorktreeFlag,
};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, ErrorCode, Result};
use gitaverse_ports::{
    ApplyPatchOptions, BranchCreateOptions, BranchDeleteOptions, BranchPort, BranchRenameOptions,
    CheckoutOptions, CleanOptions, CommitGraphInfo, CommitGraphWriteOptions, CommitOptions,
    CommitPort, ExpectedOld, FileSystemPort, GcOptions, HookInfo, HooksPort, MaintenancePort,
    PathSelection, PathSides, Pathspec, ReadTreeOptions, RefUpdatePort, ResetOptions, ResetPort,
    RevertOptions, RevertPort, StashApplyOptions, StashApplyPathsOptions, StashPort,
    StashPushOptions, SubmoduleAddOptions, SubmoduleDeinitOptions, SubmodulePort,
    SubmoduleUpdateOptions, TagCreateOptions, TagPort, UpdatableRef, UpstreamOptions,
    WorkingTreePort, WorktreeAddOptions, WorktreePort, WorktreeRemoveOptions, WriteEngine,
    WriteTreeOptions,
};
use gitaverse_testing::InMemoryFileSystem;
use serde_json::{Value, json};
use support::{block, handlers_over, o};

fn ready<'a, T: Send + 'a>(v: T) -> BoxFuture<'a, Result<T>> {
    Box::pin(std::future::ready(Ok(v)))
}

/// Write ports that succeed with plausible values (TS `permissiveWrite`).
struct Permissive {
    head: Oid,
}

impl Permissive {
    fn any_ref(&self, name: &RefName, object_type: RefObjectType) -> Ref {
        Ref {
            name: name.clone(),
            oid: self.head.clone(),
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

    fn stash_ref(&self) -> StashRef {
        StashRef {
            index: 0,
            oid: o("5"),
            base_oid: self.head.clone(),
            index_oid: o("6"),
            untracked_oid: None,
            message: "On main: m".to_owned(),
            time: 0,
        }
    }

    fn wt(&self, path: &str, is_main: bool, locked: bool) -> Worktree {
        Worktree {
            path: RepoPath::parse(path).unwrap(),
            head: Some(self.head.clone()),
            branch: (!is_main).then(|| RefName::parse("refs/heads/feature").unwrap()),
            is_bare: false,
            is_detached: false,
            locked: locked.then(|| WorktreeFlag {
                reason: Some("r".to_owned()),
            }),
            prunable: None,
            is_main,
        }
    }

    fn sub(name: &str, path: &str, state: SubmoduleState) -> Submodule {
        Submodule {
            name: name.to_owned(),
            path: RepoRelativePath::parse(path).unwrap(),
            url: Some("https://example.invalid/lib.git".to_owned()),
            head: None,
            state,
        }
    }
}

impl WorkingTreePort for Permissive {
    fn stage<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a PathSelection,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn unstage<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a PathSelection,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn apply_patch<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a str,
        _: &'a ApplyPatchOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn discard<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [Pathspec],
        _: &'a PathSides,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn clean<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: Option<&'a [Pathspec]>,
        _: &'a CleanOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RepoRelativePath>>> {
        ready(Vec::new())
    }
    fn restore<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a [Pathspec],
        _: &'a PathSides,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn remove_from_index<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [Pathspec],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl CommitPort for Permissive {
    fn commit<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CommitOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        ready(o("e"))
    }
    fn verify<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SignatureStatus>> {
        ready(SignatureStatus {
            state: SignatureState::None,
            signer: None,
            key: None,
        })
    }
}

impl BranchPort for Permissive {
    fn create<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        c: &'a BranchCreateOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        ready(self.any_ref(&c.name, RefObjectType::Commit))
    }
    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a BranchDeleteOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn rename<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        r: &'a BranchRenameOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        ready(self.any_ref(&r.to, RefObjectType::Commit))
    }
    fn checkout<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CheckoutOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        ready(HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(RefName::parse("refs/heads/feature").unwrap()),
            oid: Some(self.head.clone()),
        })
    }
    fn set_upstream<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpstreamOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl TagPort for Permissive {
    fn create<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        c: &'a TagCreateOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        ready(self.any_ref(&c.name, RefObjectType::Tag))
    }
    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RefName,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl StashPort for Permissive {
    fn push<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a StashPushOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<StashRef>>> {
        ready(Some(self.stash_ref()))
    }
    fn apply<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a StashApplyOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn pop<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a StashApplyOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn drop<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn apply_paths<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a [Pathspec],
        _: &'a StashApplyPathsOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn rename<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<StashRef>> {
        let mut renamed = self.stash_ref();
        renamed.oid = o("7");
        ready(renamed)
    }
    fn create<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: Option<&'a [Pathspec]>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        ready(None)
    }
    fn store<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl ResetPort for Permissive {
    fn reset<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a ResetOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl RevertPort for Permissive {
    fn revert<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RevertOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl RefUpdatePort for Permissive {
    fn update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpdatableRef,
        _: &'a Oid,
        _: &'a ExpectedOld,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RefName,
        _: Option<&'a Oid>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn symbolic_update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpdatableRef,
        _: &'a RefName,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn write_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a WriteTreeOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        ready(o("8"))
    }
    fn read_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a ReadTreeOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn commit_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a [Oid],
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        ready(o("9"))
    }
    fn mktree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [TreeEntry],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        ready(o("a"))
    }
    fn hash_object<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [u8],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        ready(o("b"))
    }
    fn update_index_refresh<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl WorktreePort for Permissive {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Worktree>>> {
        ready(vec![
            self.wt("/repo", true, false),
            self.wt("/wt/one", false, true),
            Worktree {
                prunable: Some(WorktreeFlag::default()),
                ..self.wt("/wt/gone", false, false)
            },
        ])
    }
    fn add<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        a: &'a WorktreeAddOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Worktree>> {
        ready(self.wt(a.path.as_str(), false, false))
    }
    fn remove<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: &'a WorktreeRemoveOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn lock<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: Option<&'a str>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn unlock<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn forget<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn prune<'a>(&'a self, _: &'a RepositoryInfo, _: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl SubmodulePort for Permissive {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Submodule>>> {
        ready(vec![
            Self::sub("lib", "vendor/lib", SubmoduleState::Initialized),
            Self::sub("other", "other", SubmoduleState::Uninitialized),
        ])
    }
    fn add<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a SubmoduleAddOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Submodule>> {
        ready(Self::sub("lib", "vendor/lib", SubmoduleState::Initialized))
    }
    fn init<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: Option<&'a [RepoRelativePath]>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a SubmoduleUpdateOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn deinit<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoRelativePath,
        _: &'a SubmoduleDeinitOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn remove<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoRelativePath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl HooksPort for Permissive {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HookInfo>>> {
        ready(vec![HookInfo {
            name: "pre-commit".to_owned(),
            path: PathBuf::from("/repo/.h/pre-commit"),
            enabled: true,
        }])
    }
    fn hooks_path<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        ready(PathBuf::from("/repo/.h"))
    }
    fn set_enabled<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a str,
        _: bool,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

impl MaintenancePort for Permissive {
    fn write_commit_graph<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CommitGraphWriteOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
    fn has_commit_graph<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>> {
        ready(CommitGraphInfo {
            present: false,
            changed_paths: false,
        })
    }
    fn gc<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a GcOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(())
    }
}

fn permissive_write(head: &Oid) -> WriteEngine {
    let p = Arc::new(Permissive { head: head.clone() });
    WriteEngine {
        working_tree: Arc::clone(&p) as Arc<dyn WorkingTreePort>,
        commit: Arc::clone(&p) as Arc<dyn CommitPort>,
        branch: Arc::clone(&p) as Arc<dyn BranchPort>,
        tag: Arc::clone(&p) as Arc<dyn TagPort>,
        stash: Arc::clone(&p) as Arc<dyn StashPort>,
        reset: Arc::clone(&p) as Arc<dyn ResetPort>,
        revert: Arc::clone(&p) as Arc<dyn RevertPort>,
        ref_update: Arc::clone(&p) as Arc<dyn RefUpdatePort>,
        worktree: Arc::clone(&p) as Arc<dyn WorktreePort>,
        submodule: Arc::clone(&p) as Arc<dyn SubmodulePort>,
        hooks: Arc::clone(&p) as Arc<dyn HooksPort>,
        maintenance: p as Arc<dyn MaintenancePort>,
    }
}

struct World {
    session: ModelSession,
    base: CommandEngine,
    handlers: std::collections::HashMap<String, Arc<dyn AnyCommandHandler>>,
    snap: RepoSnapshot,
    head: Oid,
}

impl World {
    fn context(&self, engine: CommandEngine) -> CommandContext {
        CommandContext::new(
            Arc::clone(&self.session.session),
            engine,
            CancellationToken::new(),
            |_| {},
            |_| {},
        )
    }
}

async fn world() -> World {
    let b = repo_builder()
        .commit(
            "a",
            commit_files(&[
                ("a.txt", "one\ntwo\nthree\n"),
                ("b.txt", "b\n"),
                (".gitmodules", ""),
            ]),
        )
        .commit("b", commit_files(&[("a.txt", "one\nTWO\nthree\n")]))
        .branch("feature", Some("a"), false)
        .tag("v1", Some("a"), None)
        .tag("v2", Some("b"), Some("Release 2"))
        .remote_branch("origin", "main", Some("b"))
        .upstream("feature", "origin", Some("main"))
        .stash(Some("one"), writes(&[("a.txt", "s1\n")]))
        .stash(Some("two"), writes(&[("b.txt", "s2\n")]))
        .config("core.hooksPath", ".h", Some(ConfigScope::Local))
        .index(writes(&[("b.txt", "b staged\n"), ("n.txt", "new\n")]))
        .worktree(writes(&[
            ("a.txt", "ONE\nTWO\nthree\n"),
            ("u.txt", "untracked\n"),
        ]));
    let head = b.oid("b");
    let data = b.build();
    let session = model_session(&data, Some(permissive_write(&head))).await;
    let base = command_engine(&session.session.engine);
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed([("/repo/.gitignore", "old\n")]);
    let handlers = handlers_over(fs as Arc<dyn FileSystemPort>);
    let snap = RepoSnapshot {
        id: "s".to_owned(),
        worktree: RepoPath::parse("/repo").unwrap(),
        head: HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(RefName::parse("refs/heads/main").unwrap()),
            oid: Some(head.clone()),
        },
        refs: o("c"),
        refs_mode: RefsMode::List,
        index_tree: Some(o("8")),
        index_captured: true,
        backup: Some(o("d")),
        backup_paths: vec!["a.txt".to_owned()],
        at: 0,
        commit: o("d"),
        warnings: Vec::new(),
    };
    World {
        session,
        base,
        handlers,
        snap,
        head,
    }
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Execute,
    Undo,
    Redo,
}

async fn phase(
    w: &World,
    p: &Arc<dyn PreparedCommand>,
    ctx: &CommandContext,
    which: Phase,
    result: &Value,
) -> Result<Value> {
    match which {
        Phase::Execute => {
            p.preconditions(ctx).await?;
            p.execute(ctx).await
        }
        Phase::Undo => p.undo(ctx, &w.snap, result).await.map(|()| Value::Null),
        Phase::Redo => p.redo(ctx, &w.snap, result).await,
    }
}

/// Steps that roll back with best-effort clean-ups that run without the caller's cancellation
/// (amendMessage puts the index back; autostash puts the changes back; a failed bulk branch,
/// stash or tag delete or a tag rename restores what it already changed; a failed worktree takes
/// the branch made for it away again).
const ROLLS_BACK: [&str; 8] = [
    "commit.amendMessage",
    "branch.checkout",
    "branch.delete",
    "stash.drop",
    "tag.delete",
    "tag.rename",
    "worktree.add",
    "worktree.remove",
];

/// Runs `which` with a failure at every call position; returns how many positions were tried.
async fn inject(
    w: &World,
    label: &str,
    kind: &str,
    p: &Arc<dyn PreparedCommand>,
    which: Phase,
    result: &Value,
) -> usize {
    for n in 0..200 {
        let (engine, state) = faulty::faulty(&w.base, n);
        let ctx = w.context(engine);
        let r = AssertUnwindSafe(phase(w, p, &ctx, which, result))
            .catch_unwind()
            .await
            .unwrap_or_else(|_| panic!("{label} {which:?}: panicked with a failure at call {n}"));
        if !state.failed() {
            return n;
        }
        if let Err(e) = &r {
            assert_ne!(
                e.code(),
                ErrorCode::Internal,
                "{label} {which:?} call {n}: {}",
                e.message().fallback
            );
            if e.code() == ErrorCode::Io && !ROLLS_BACK.contains(&kind) {
                assert_eq!(
                    state.after_failure(),
                    0,
                    "{label} {which:?}: calls after the failure at {n}"
                );
            }
        }
    }
    panic!("{label}: too many port calls");
}

fn cases(head: &str) -> Vec<(&'static str, Value)> {
    let sel = json!({ "path": "a.txt", "hunks": [{ "index": 0 }] });
    vec![
        ("stage", json!({ "paths": ["a.txt"] })),
        ("unstage", json!({ "paths": "all" })),
        ("stageHunks", json!({ "selection": sel })),
        (
            "unstageHunks",
            json!({ "selection": { "path": "b.txt", "hunks": [{ "index": 0 }] } }),
        ),
        (
            "applyPatch",
            json!({ "patch": "P", "index": true, "worktree": true }),
        ),
        (
            "discard",
            json!({ "target": { "kind": "paths", "paths": "all" }, "staged": true, "untracked": true, "ignored": true }),
        ),
        (
            "discard",
            json!({ "target": { "kind": "hunks", "selection": sel } }),
        ),
        ("clean", json!({})),
        (
            "revertHunkFromCommit",
            json!({ "oid": head, "selection": sel, "toIndex": true }),
        ),
        (
            "restoreFromCommit",
            json!({ "oid": head, "paths": ["a.txt"] }),
        ),
        ("commit", json!({ "message": "x", "amend": true })),
        ("commit.amendMessage", json!({ "message": "x" })),
        (
            "branch.create",
            json!({ "name": "new", "startPoint": "origin/main", "track": true }),
        ),
        ("branch.create", json!({ "name": "feature", "force": true })),
        ("branch.delete", json!({ "names": ["feature"] })),
        (
            "branch.delete",
            json!({ "names": ["origin/main"], "remote": true }),
        ),
        (
            "branch.rename",
            json!({ "from": "feature", "to": "renamed" }),
        ),
        (
            "branch.checkout",
            json!({ "target": "feature", "policy": "autostash" }),
        ),
        (
            "branch.checkout",
            json!({ "target": "v1", "policy": "force", "createBranch": "fresh" }),
        ),
        (
            "branch.checkout",
            json!({ "target": "feature", "policy": "refuse" }),
        ),
        (
            "branch.setUpstream",
            json!({ "branch": "main", "upstream": "origin/main" }),
        ),
        ("tag.create", json!({ "name": "v9", "message": "m" })),
        ("tag.delete", json!({ "names": ["v1", "v2"] })),
        ("tag.rename", json!({ "from": "v2", "to": "v3" })),
        ("tag.rename", json!({ "from": "v1", "to": "v4" })),
        ("tag.move", json!({ "name": "v2", "target": "feature" })),
        ("stash.push", json!({ "keepIndex": true })),
        ("stash.apply", json!({ "index": 1 })),
        ("stash.pop", json!({ "index": 1 })),
        ("stash.drop", json!({ "indices": [0, 1] })),
        (
            "stash.applyPaths",
            json!({ "index": 0, "paths": ["a.txt"] }),
        ),
        ("stash.rename", json!({ "index": 1, "message": "renamed" })),
        ("reset", json!({ "target": "feature", "mode": "hard" })),
        ("reset", json!({ "target": "feature", "mode": "soft" })),
        ("revert", json!({ "oids": [head] })),
        ("revert", json!({ "oids": [head], "noCommit": true })),
        (
            "worktree.add",
            json!({ "path": "/wt/new", "newBranch": "nb" }),
        ),
        (
            "worktree.add",
            json!({ "path": "/wt/new2", "branch": "feature" }),
        ),
        (
            "worktree.remove",
            json!({ "path": "/wt/one", "force": true, "deleteBranch": true, "forceDeleteBranch": true }),
        ),
        ("worktree.lock", json!({ "path": "/wt/one", "reason": "r" })),
        ("worktree.unlock", json!({ "path": "/wt/one" })),
        ("worktree.prune", json!({ "paths": ["/wt/gone"] })),
        (
            "submodule.add",
            json!({ "url": "u", "path": "vendor/lib", "name": "lib", "branch": "main" }),
        ),
        ("submodule.init", json!({ "paths": ["other"] })),
        ("submodule.update", json!({ "paths": ["vendor/lib"] })),
        ("submodule.remove", json!({ "path": "vendor/lib" })),
        (
            "ignore.add",
            json!({ "pattern": "x/y.log", "file": "nested" }),
        ),
        ("ignore.stopTracking", json!({ "paths": ["a.txt"] })),
        ("hooks.setHooksPath", json!({ "path": null })),
        (
            "hooks.setEnabled",
            json!({ "name": "pre-commit", "enabled": false }),
        ),
    ]
}

// fault injection (it.each over the 50 cases)

#[test]
fn fault_injection_every_failure_is_a_value_and_steps_stop_at_it() {
    block(async {
        let w = world().await;
        let head = w.head.as_str().to_owned();
        for (i, (kind, raw)) in cases(&head).into_iter().enumerate() {
            let label = format!("{kind} #{i}");
            let h = Arc::clone(w.handlers.get(kind).unwrap());
            let p = h
                .prepare(&raw)
                .unwrap_or_else(|issues| panic!("{label}: {issues:?}"));
            let clean = phase(
                &w,
                &p,
                &w.context(w.base.clone()),
                Phase::Execute,
                &Value::Null,
            )
            .await;
            let calls = inject(&w, &label, kind, &p, Phase::Execute, &Value::Null).await;
            // `ignore.add` edits files only (no engine port).
            if kind != "ignore.add" {
                assert!(calls > 0, "{label}");
            }
            let Ok(value) = clean else {
                continue;
            };
            inject(&w, &label, kind, &p, Phase::Undo, &value).await;
            inject(&w, &label, kind, &p, Phase::Redo, &value).await;
        }
        w.session.dispose().await;
    });
}
