//! Port of `local/services.test.ts`: each facade method builds the right command spec (defaults
//! filled, native paths converted, bad paths refused before anything runs), plus the read
//! helpers (lists, hooks view, commit template). The `toRepoRelative` cases of that file are unit
//! tests of the paths module (`src/paths.rs`).
//!
//! TS hands the services a fake executor that records the specs. The Rust services take the
//! concrete `CommandExecutor`, so the fake is a real executor whose registry has a recording
//! handler for every local kind (not undoable, any operation, result `null`). The facade then
//! fails to read the typed result (`Internal`), which these tests ignore, as TS ignores the
//! fake's `undefined` value.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "tests: assertions"
)]

mod support;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CancellationClass, CommandCategory, CommandContext,
    CommandExecutor, CommandExecutorDeps, CommandHandler, CommandRegistry, RefsTouched, RunOptions,
    SnapshotStore, SnapshotStoreOptions, UndoJournal, Warning,
};
use gitaverse_app_local::{
    ApplyPatchRequest, BranchCreateRequest, CheckoutPolicy, CheckoutRequest, CleanRequest,
    CommitRequest, CommitService, CommitServiceDeps, CommitTemplateSource, CommitTemplateView,
    DiscardInput, DiscardRequest, HooksView, IgnoreFile, LOCAL_COMMAND_KINDS, LocalInitDeps,
    LocalPathList, LocalResetMode, LocalServices, LocalServicesDeps, RevertRequest,
    SelectionOptions, StashPushRequest, SubmoduleAddRequest, SubmoduleUpdateRequest,
    TagCreateRequest, WorktreeAddRequest, WorktreeRemoveRequest, create_local_services,
};
use gitaverse_application_testing::local::{
    ModelSession, ScriptedWrite, commit_files, model_session, repo_builder, scripted_write, writes,
};
use gitaverse_domain::{ChangeArea, ConfigScope, Identity, RepoRelativePath};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Message, Metrics, Result};
use gitaverse_patch::{HunkSelection, SelectedHunk};
use gitaverse_ports::{ClockPort, EnvPort, FileSystemPort, HookInfo, Pathspec};
use gitaverse_testing::read_model::ScenarioData;
use gitaverse_testing::{
    FakeClock, FakeEnv, FakeEnvOptions, FakeMetrics, InMemoryDocumentStore, InMemoryFileSystem,
};
use serde_json::{Value, json};
use support::{block, code, o};

type Specs = Arc<Mutex<Vec<(String, Value)>>>;

/// Records every spec it is run with (the TS fake executor's `specs`).
struct Recording {
    command_type: &'static str,
    specs: Specs,
}

impl CommandHandler for Recording {
    type Params = Value;
    type Output = Value;

    fn command_type(&self) -> &str {
        self.command_type
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn describe(&self, _p: &Value) -> Message {
        Message::new("test.recording", "recording")
    }

    fn touches(&self, _p: &Value) -> Vec<ChangeArea> {
        Vec::new()
    }

    fn refs_touched(&self, _p: &Value) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &Value) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a Value,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        p: &'a Value,
    ) -> BoxFuture<'a, Result<Value>> {
        self.specs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((self.command_type.to_owned(), p.clone()));
        Box::pin(std::future::ready(Ok(Value::Null)))
    }
}

struct Setup {
    session: ModelSession,
    services: LocalServices,
    specs: Specs,
    fs: Arc<InMemoryFileSystem>,
    write: ScriptedWrite,
    executor: Arc<CommandExecutor>,
}

impl Setup {
    fn specs(&self) -> Vec<(String, Value)> {
        self.specs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn s(&self) -> &Arc<gitaverse_app_session::RepositorySession> {
        &self.session.session
    }
}

fn default_data() -> ScenarioData {
    repo_builder()
        .commit("a", commit_files(&[("a.txt", "a\n")]))
        .build()
}

fn recording_executor(fs: &Arc<InMemoryFileSystem>) -> (Arc<CommandExecutor>, Specs) {
    let specs: Specs = Arc::default();
    let registry = Arc::new(CommandRegistry::new());
    for kind in LOCAL_COMMAND_KINDS {
        let h: Arc<dyn AnyCommandHandler> = Arc::new(Recording {
            command_type: kind,
            specs: Arc::clone(&specs),
        });
        registry.register(h).unwrap().detach();
    }
    let clock: Arc<dyn ClockPort> = Arc::new(FakeClock::new());
    let fs: Arc<dyn FileSystemPort> = Arc::clone(fs) as Arc<dyn FileSystemPort>;
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry,
        journal: Arc::new(UndoJournal::new(
            Arc::new(InMemoryDocumentStore::new()),
            Arc::clone(&clock),
            Arc::clone(&fs),
        )),
        snapshots: Arc::new(SnapshotStore::new(
            Arc::clone(&clock),
            SnapshotStoreOptions::default(),
        )),
        clock,
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        fs,
    }));
    (executor, specs)
}

fn me() -> Arc<dyn EnvPort> {
    Arc::new(FakeEnv::with_options(FakeEnvOptions {
        home_dir: Some("/home/me".into()),
        ..FakeEnvOptions::default()
    }))
}

async fn setup(data: Option<ScenarioData>) -> Setup {
    let data = data.unwrap_or_else(default_data);
    let write = scripted_write();
    let session = model_session(&data, Some(write.engine())).await;
    let fs = Arc::new(InMemoryFileSystem::new());
    let (executor, specs) = recording_executor(&fs);
    let services = create_local_services(&LocalServicesDeps {
        executor: Arc::clone(&executor),
        fs: Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        env: Some(me()),
        init: LocalInitDeps {
            discovery: Arc::clone(&session.session.engine.discovery),
            clock: Arc::new(FakeClock::starting_at(Duration::ZERO, Duration::ZERO)),
        },
    });
    Setup {
        session,
        services,
        specs,
        fs,
        write,
        executor,
    }
}

fn sel() -> HunkSelection {
    HunkSelection {
        path: RepoRelativePath::parse("a.txt").unwrap(),
        hunks: vec![SelectedHunk::with_lines(0, vec![1]), SelectedHunk::whole(2)],
    }
}

fn sel_json() -> Value {
    json!({ "path": "a.txt", "hunks": [{ "index": 0, "lines": [1] }, { "index": 2 }] })
}

fn paths(p: &[&str]) -> LocalPathList {
    LocalPathList::Paths(p.iter().map(|x| (*x).to_owned()).collect())
}

fn strings(p: &[&str]) -> Vec<String> {
    p.iter().map(|x| (*x).to_owned()).collect()
}

fn ro() -> RunOptions {
    RunOptions::default()
}

// command specs

#[test]
fn staging() {
    block(async {
        let t = setup(None).await;
        let (s, x) = (t.s(), &t.services.staging);
        let _ = x.stage(s, &paths(&["/repo/a.txt", "./b.txt"]), &ro()).await;
        let _ = x.unstage(s, &LocalPathList::All, &ro()).await;
        let _ = x.stage_hunks(s, &sel(), &SelectionOptions::default()).await;
        let _ = x
            .unstage_hunks(
                s,
                &sel(),
                &SelectionOptions {
                    context: Some(1),
                    ..SelectionOptions::default()
                },
            )
            .await;
        let _ = x
            .apply_patch(s, "P", ApplyPatchRequest::default(), &ro())
            .await;
        let _ = x
            .discard(
                s,
                &DiscardInput::Paths(paths(&["a.txt"])),
                DiscardRequest {
                    untracked: true,
                    ..DiscardRequest::default()
                },
                &SelectionOptions::default(),
            )
            .await;
        let _ = x
            .discard_hunks(s, &sel(), &SelectionOptions::default())
            .await;
        let _ = x
            .clean(
                s,
                &CleanRequest {
                    paths: Some(strings(&["tmp"])),
                    ignored: Some(true),
                    ..CleanRequest::default()
                },
                &ro(),
            )
            .await;
        let _ = x.clean(s, &CleanRequest::default(), &ro()).await;
        let _ = x
            .revert_hunk_from_commit(s, &o("a"), &sel(), true, &SelectionOptions::default())
            .await;
        let _ = x
            .restore_from_commit(s, &o("a"), &paths(&["a.txt"]), &ro())
            .await;
        assert_eq!(
            t.specs(),
            [
                ("stage".to_owned(), json!({ "paths": ["a.txt", "b.txt"] })),
                ("unstage".to_owned(), json!({ "paths": "all" })),
                (
                    "stageHunks".to_owned(),
                    json!({ "selection": sel_json(), "context": 3 })
                ),
                (
                    "unstageHunks".to_owned(),
                    json!({ "selection": sel_json(), "context": 1 })
                ),
                (
                    "applyPatch".to_owned(),
                    json!({ "patch": "P", "index": true, "worktree": false, "reverse": false })
                ),
                (
                    "discard".to_owned(),
                    json!({ "target": { "kind": "paths", "paths": ["a.txt"] }, "staged": false, "untracked": true, "ignored": false })
                ),
                (
                    "discard".to_owned(),
                    json!({ "target": { "kind": "hunks", "selection": sel_json(), "context": 3 }, "staged": false, "untracked": false, "ignored": false })
                ),
                (
                    "clean".to_owned(),
                    json!({ "paths": ["tmp"], "directories": true, "ignored": true })
                ),
                (
                    "clean".to_owned(),
                    json!({ "directories": true, "ignored": false })
                ),
                (
                    "revertHunkFromCommit".to_owned(),
                    json!({ "oid": "a".repeat(40), "selection": sel_json(), "context": 3, "toIndex": true })
                ),
                (
                    "restoreFromCommit".to_owned(),
                    json!({ "oid": "a".repeat(40), "paths": ["a.txt"], "staged": true })
                ),
            ]
        );
        t.session.dispose().await;
    });
}

#[test]
fn refuses_paths_outside_the_worktree_without_running_anything() {
    block(async {
        let t = setup(None).await;
        let s = t.s();
        let x = &t.services;
        assert_eq!(
            code(
                &x.staging
                    .stage(s, &paths(&["/elsewhere/a.txt"]), &ro())
                    .await
            ),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(
                &x.staging
                    .discard(
                        s,
                        &DiscardInput::Paths(paths(&["../up"])),
                        DiscardRequest::default(),
                        &SelectionOptions::default()
                    )
                    .await
            ),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(
                &x.stash
                    .push(
                        s,
                        &StashPushRequest {
                            paths: Some(strings(&["/repo"])),
                            ..StashPushRequest::default()
                        },
                        &ro()
                    )
                    .await
            ),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(
                &x.submodule
                    .add(
                        s,
                        &SubmoduleAddRequest {
                            url: "u".to_owned(),
                            path: "/x".to_owned(),
                            ..SubmoduleAddRequest::default()
                        },
                        &ro()
                    )
                    .await
            ),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(&x.ignore.stop_tracking(s, &paths(&["a\0b"]), &ro()).await),
            ErrorCode::InvalidArgument
        );
        assert!(t.specs().is_empty());
        t.session.dispose().await;
    });
}

#[test]
fn commit_branch_tag_history() {
    block(async {
        let t = setup(None).await;
        let s = t.s();
        let x = &t.services;
        let req = |message: &str| CommitRequest {
            message: message.to_owned(),
            ..CommitRequest::default()
        };
        let _ = x.commit.commit(s, &req("m"), &ro()).await;
        let _ = x
            .commit
            .commit(
                s,
                &CommitRequest {
                    message: "m".to_owned(),
                    amend: Some(true),
                    no_verify: Some(true),
                    sign: Some(true),
                    co_authors: vec![Identity::new("A", "a@x")],
                    allow_empty: Some(true),
                },
                &ro(),
            )
            .await;
        let _ = x.commit.amend_message(s, "reworded", &ro()).await;
        let _ = x
            .branch
            .create(s, "x", &BranchCreateRequest::default(), &ro())
            .await;
        let _ = x
            .branch
            .create(
                s,
                "y",
                &BranchCreateRequest {
                    start_point: Some("main".to_owned()),
                    force: true,
                    track: true,
                },
                &ro(),
            )
            .await;
        let _ = x
            .branch
            .delete(s, &strings(&["x", "y"]), false, true, &ro())
            .await;
        let _ = x.branch.rename(s, "x", "z", false, &ro()).await;
        let _ = x
            .branch
            .checkout(
                s,
                "main",
                &CheckoutRequest {
                    policy: CheckoutPolicy::Autostash,
                    ..CheckoutRequest::default()
                },
                &ro(),
            )
            .await;
        let _ = x
            .branch
            .checkout(
                s,
                "HEAD~1",
                &CheckoutRequest {
                    policy: CheckoutPolicy::Force,
                    create_branch: Some("n".to_owned()),
                    detach: false,
                },
                &ro(),
            )
            .await;
        let _ = x.branch.set_upstream(s, "main", None, &ro()).await;
        let _ = x
            .tag
            .create(s, "v1", &TagCreateRequest::default(), &ro())
            .await;
        let _ = x
            .tag
            .create(
                s,
                "v2",
                &TagCreateRequest {
                    target: Some("HEAD".to_owned()),
                    message: Some("m".to_owned()),
                    sign: Some(false),
                    force: true,
                },
                &ro(),
            )
            .await;
        let _ = x.tag.delete(s, &strings(&["v1"]), &ro()).await;
        let _ = x.tag.delete(s, &strings(&["v1", "v2"]), &ro()).await;
        let _ = x.tag.rename(s, "v1", "v3", &ro()).await;
        let _ = x.tag.move_to(s, "v3", "HEAD~1", &ro()).await;
        let _ = x
            .history
            .reset(s, "HEAD~1", LocalResetMode::Keep, &ro())
            .await;
        let _ = x
            .history
            .revert(s, &[o("b")], RevertRequest::default(), &ro())
            .await;
        let _ = x
            .history
            .revert(
                s,
                &[o("b")],
                RevertRequest {
                    no_commit: true,
                    mainline: Some(1),
                },
                &ro(),
            )
            .await;
        let b = "b".repeat(40);
        assert_eq!(
            t.specs(),
            [
                (
                    "commit".to_owned(),
                    json!({ "message": "m", "amend": false, "noVerify": false, "coAuthors": [], "allowEmpty": false })
                ),
                (
                    "commit".to_owned(),
                    json!({ "message": "m", "amend": true, "noVerify": true, "sign": true, "coAuthors": [{ "name": "A", "email": "a@x" }], "allowEmpty": true })
                ),
                (
                    "commit.amendMessage".to_owned(),
                    json!({ "message": "reworded", "noVerify": false })
                ),
                (
                    "branch.create".to_owned(),
                    json!({ "name": "x", "force": false, "track": false })
                ),
                (
                    "branch.create".to_owned(),
                    json!({ "name": "y", "startPoint": "main", "force": true, "track": true })
                ),
                (
                    "branch.delete".to_owned(),
                    json!({ "names": ["x", "y"], "force": true, "remote": false })
                ),
                (
                    "branch.rename".to_owned(),
                    json!({ "from": "x", "to": "z", "force": false })
                ),
                (
                    "branch.checkout".to_owned(),
                    json!({ "target": "main", "policy": "autostash", "detach": false })
                ),
                (
                    "branch.checkout".to_owned(),
                    json!({ "target": "HEAD~1", "policy": "force", "createBranch": "n", "detach": false })
                ),
                (
                    "branch.setUpstream".to_owned(),
                    json!({ "branch": "main", "upstream": null })
                ),
                (
                    "tag.create".to_owned(),
                    json!({ "name": "v1", "force": false })
                ),
                (
                    "tag.create".to_owned(),
                    json!({ "name": "v2", "target": "HEAD", "message": "m", "sign": false, "force": true })
                ),
                ("tag.delete".to_owned(), json!({ "names": ["v1"] })),
                ("tag.delete".to_owned(), json!({ "names": ["v1", "v2"] })),
                ("tag.rename".to_owned(), json!({ "from": "v1", "to": "v3" })),
                (
                    "tag.move".to_owned(),
                    json!({ "name": "v3", "target": "HEAD~1" })
                ),
                (
                    "reset".to_owned(),
                    json!({ "target": "HEAD~1", "mode": "keep" })
                ),
                (
                    "revert".to_owned(),
                    json!({ "oids": [b], "noCommit": false })
                ),
                (
                    "revert".to_owned(),
                    json!({ "oids": [b], "noCommit": true, "mainline": 1 })
                ),
            ]
        );
        t.session.dispose().await;
    });
}

#[test]
fn stash_worktree_submodule_ignore_hooks() {
    block(async {
        let t = setup(None).await;
        let s = t.s();
        let x = &t.services;
        let _ = x.stash.push(s, &StashPushRequest::default(), &ro()).await;
        let _ = x
            .stash
            .push(
                s,
                &StashPushRequest {
                    message: Some("m".to_owned()),
                    paths: Some(strings(&["a.txt"])),
                    include_untracked: true,
                    ..StashPushRequest::default()
                },
                &ro(),
            )
            .await;
        let _ = x.stash.apply(s, 1, false, &ro()).await;
        let _ = x.stash.pop(s, 0, true, &ro()).await;
        let _ = x.stash.drop(s, &[0, 1], &ro()).await;
        let _ = x
            .stash
            .apply_paths(s, 0, &paths(&["/repo/a.txt"]), true, &ro())
            .await;
        let _ = x.stash.rename(s, 0, "n", &ro()).await;
        let _ = x
            .worktree
            .add(
                s,
                &WorktreeAddRequest {
                    path: "/wt".to_owned(),
                    new_branch: Some("b".to_owned()),
                    ..WorktreeAddRequest::default()
                },
                &ro(),
            )
            .await;
        let _ = x
            .worktree
            .remove(
                s,
                &WorktreeRemoveRequest {
                    path: "/wt".to_owned(),
                    force: true,
                    ..WorktreeRemoveRequest::default()
                },
                &ro(),
            )
            .await;
        let _ = x.worktree.lock(s, "/wt", None, &ro()).await;
        let _ = x.worktree.lock(s, "/wt", Some("why"), &ro()).await;
        let _ = x.worktree.unlock(s, "/wt", &ro()).await;
        let _ = x.worktree.prune(s, &["/wt".to_owned()], &ro()).await;
        let _ = x
            .submodule
            .add(
                s,
                &SubmoduleAddRequest {
                    url: "u".to_owned(),
                    path: "lib".to_owned(),
                    name: Some("n".to_owned()),
                    branch: Some("b".to_owned()),
                },
                &ro(),
            )
            .await;
        let _ = x.submodule.init(s, None, &ro()).await;
        let _ = x.submodule.init(s, Some(&strings(&["lib"])), &ro()).await;
        let _ = x
            .submodule
            .update(s, &SubmoduleUpdateRequest::default(), &ro())
            .await;
        let _ = x
            .submodule
            .update(
                s,
                &SubmoduleUpdateRequest {
                    paths: Some(strings(&["lib"])),
                    init: Some(false),
                    recursive: true,
                },
                &ro(),
            )
            .await;
        let _ = x.submodule.remove(s, "/repo/lib", &ro()).await;
        let _ = x
            .ignore
            .ignore(s, "*.log", IgnoreFile::Exclude, &ro())
            .await;
        let _ = x.ignore.stop_tracking(s, &paths(&["a.txt"]), &ro()).await;
        let _ = x.hooks.set_hooks_path(s, Some(".githooks"), &ro()).await;
        let _ = x.hooks.set_enabled(s, "pre-push", true, &ro()).await;
        assert_eq!(
            t.specs(),
            [
                (
                    "stash.push".to_owned(),
                    json!({ "includeUntracked": false, "keepIndex": false, "staged": false })
                ),
                (
                    "stash.push".to_owned(),
                    json!({ "message": "m", "paths": ["a.txt"], "includeUntracked": true, "keepIndex": false, "staged": false })
                ),
                (
                    "stash.apply".to_owned(),
                    json!({ "index": 1, "reinstateIndex": false })
                ),
                (
                    "stash.pop".to_owned(),
                    json!({ "index": 0, "reinstateIndex": true })
                ),
                ("stash.drop".to_owned(), json!({ "indices": [0, 1] })),
                (
                    "stash.applyPaths".to_owned(),
                    json!({ "index": 0, "paths": ["a.txt"], "staged": true })
                ),
                (
                    "stash.rename".to_owned(),
                    json!({ "index": 0, "message": "n" })
                ),
                (
                    "worktree.add".to_owned(),
                    json!({ "path": "/wt", "newBranch": "b", "detach": false, "force": false })
                ),
                (
                    "worktree.remove".to_owned(),
                    json!({ "path": "/wt", "force": true, "deleteBranch": false })
                ),
                ("worktree.lock".to_owned(), json!({ "path": "/wt" })),
                (
                    "worktree.lock".to_owned(),
                    json!({ "path": "/wt", "reason": "why" })
                ),
                ("worktree.unlock".to_owned(), json!({ "path": "/wt" })),
                ("worktree.prune".to_owned(), json!({ "paths": ["/wt"] })),
                (
                    "submodule.add".to_owned(),
                    json!({ "url": "u", "path": "lib", "name": "n", "branch": "b" })
                ),
                ("submodule.init".to_owned(), json!({})),
                ("submodule.init".to_owned(), json!({ "paths": ["lib"] })),
                (
                    "submodule.update".to_owned(),
                    json!({ "init": true, "recursive": false })
                ),
                (
                    "submodule.update".to_owned(),
                    json!({ "paths": ["lib"], "init": false, "recursive": true })
                ),
                ("submodule.remove".to_owned(), json!({ "path": "lib" })),
                (
                    "ignore.add".to_owned(),
                    json!({ "pattern": "*.log", "file": "exclude" })
                ),
                (
                    "ignore.stopTracking".to_owned(),
                    json!({ "paths": ["a.txt"] })
                ),
                (
                    "hooks.setHooksPath".to_owned(),
                    json!({ "path": ".githooks" })
                ),
                (
                    "hooks.setEnabled".to_owned(),
                    json!({ "name": "pre-push", "enabled": true })
                ),
            ]
        );
        t.session.dispose().await;
    });
}

// read helpers

#[test]
fn lists_stashes_worktrees_submodules_and_hooks() {
    block(async {
        let data = repo_builder()
            .commit("a", commit_files(&[("a.txt", "a\n")]))
            .stash(Some("s"), writes(&[("a.txt", "x\n")]))
            .config("core.hooksPath", ".h", Some(ConfigScope::Local))
            .build();
        let t = setup(Some(data)).await;
        let s = &t.session.session;
        let o = CallOptions::default();
        let stashes = t.services.stash.list(s, &o).await.unwrap();
        assert_eq!(stashes.iter().map(|x| x.index).collect::<Vec<_>>(), [0]);
        t.write.worktree.expect_call("list").returns(Ok::<
            Vec<gitaverse_domain::Worktree>,
            gitaverse_kernel::AppError,
        >(Vec::new()));
        assert!(t.services.worktree.list(s, &o).await.unwrap().is_empty());
        t.write.submodule.expect_call("list").returns(Ok::<
            Vec<gitaverse_domain::Submodule>,
            gitaverse_kernel::AppError,
        >(Vec::new()));
        assert!(t.services.submodule.list(s, &o).await.unwrap().is_empty());
        let hook = HookInfo {
            name: "pre-commit".to_owned(),
            path: "/repo/.h/pre-commit".into(),
            enabled: true,
        };
        t.write
            .hooks
            .expect_call("hooks_path")
            .returns(Ok::<std::path::PathBuf, gitaverse_kernel::AppError>(
                "/repo/.h".into(),
            ));
        t.write
            .hooks
            .expect_call("list")
            .returns(Ok::<Vec<HookInfo>, gitaverse_kernel::AppError>(vec![
                hook.clone(),
            ]));
        assert_eq!(
            t.services.hooks.list(s, &o).await.unwrap(),
            HooksView {
                path: "/repo/.h".to_owned(),
                configured: Some(".h".to_owned()),
                hooks: vec![hook],
            }
        );
        t.session.dispose().await;
    });
}

#[test]
fn answers_unsupported_for_engines_without_the_write_ports() {
    block(async {
        let t = setup(None).await;
        let read_only = model_session(&default_data(), None).await;
        let s = &read_only.session;
        let o = CallOptions::default();
        assert_eq!(
            code(&t.services.worktree.list(s, &o).await),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code(&t.services.submodule.list(s, &o).await),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code(&t.services.hooks.list(s, &o).await),
            ErrorCode::Unsupported
        );
        read_only.dispose().await;
        t.session.dispose().await;
    });
}

#[test]
fn reads_the_commit_template_from_the_repository_global_or_none() {
    block(async {
        let data = repo_builder()
            .commit("a", commit_files(&[("a.txt", "a\n")]))
            .config(
                "commit.template",
                "~/.gitmessage",
                Some(ConfigScope::Global),
            )
            .build();
        let t = setup(Some(data)).await;
        t.fs.seed([("/home/me/.gitmessage", "# comment\r\nTitle\r\n\r\n")]);
        let o = CallOptions::default();
        assert_eq!(
            t.services
                .commit
                .template(&t.session.session, &o)
                .await
                .unwrap(),
            CommitTemplateView {
                text: "Title".to_owned(),
                source: CommitTemplateSource::Global
            }
        );
        let local = repo_builder()
            .commit("a", commit_files(&[("a.txt", "a\n")]))
            .config("commit.template", "tpl/msg.txt", Some(ConfigScope::Local))
            .config("core.commentChar", "auto", None)
            .build();
        let second = setup(Some(local)).await;
        second.fs.seed([("/repo/tpl/msg.txt", "Body\n#x\n")]);
        assert_eq!(
            second
                .services
                .commit
                .template(&second.session.session, &o)
                .await
                .unwrap(),
            CommitTemplateView {
                text: "Body".to_owned(),
                source: CommitTemplateSource::Repo
            }
        );
        let abs = repo_builder()
            .commit("a", commit_files(&[("a.txt", "a\n")]))
            .config("commit.template", "/etc/tpl", None)
            .build();
        let third = setup(Some(abs)).await;
        assert_eq!(
            code(
                &third
                    .services
                    .commit
                    .template(&third.session.session, &o)
                    .await
            ),
            ErrorCode::NotFound
        );
        assert_eq!(
            third
                .services
                .commit
                .preview_trailers("m", &[Identity::new("A", "a@x")]),
            "m\n\nCo-authored-by: A <a@x>"
        );
        t.session.dispose().await;
        second.session.dispose().await;
        third.session.dispose().await;
    });
}

#[test]
fn template_needs_a_home_directory_for_tilde_and_a_file_system_at_all() {
    block(async {
        let data = repo_builder()
            .commit("a", commit_files(&[("a.txt", "a\n")]))
            .config("commit.template", "~/t", None)
            .build();
        let t = setup(Some(data)).await;
        let o = CallOptions::default();
        let bare = CommitService::new(CommitServiceDeps {
            executor: Arc::clone(&t.executor),
            fs: None,
            env: None,
        });
        assert_eq!(
            bare.template(&t.session.session, &o).await.unwrap(),
            CommitTemplateView {
                text: String::new(),
                source: CommitTemplateSource::None
            }
        );
        let no_home = CommitService::new(CommitServiceDeps {
            executor: Arc::clone(&t.executor),
            fs: Some(Arc::new(InMemoryFileSystem::new())),
            env: None,
        });
        assert_eq!(
            code(&no_home.template(&t.session.session, &o).await),
            ErrorCode::NotFound
        );
        assert!(t.services.init.templates().gitignore.len() > 10);
        t.session.dispose().await;
    });
}
