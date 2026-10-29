//! Port of `test-session.test.ts`: `create_test_session` over fakes (no real git).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_app_session::{
    EngineFactory, GenerationClock, PartialEngine, RefreshScheduler, RepoEvent, RepoWriteOptions,
    RepositoryRegistry, SessionCaches, SessionVisibility,
};
use gitaverse_application_testing::{
    CommandResult, CommandRunner, CommandSpec, SessionEvent, SessionRepo, TestSessionOptions,
    create_test_session,
};
use gitaverse_domain::{
    ChangeArea, Generations, Oid, RefName, RepoPath, RepositoryInfo, Revspec, TreeEntry,
    UntrackedMode,
};
use gitaverse_git_fixtures::{HeadKind, HeadState, ObservableState};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    ExpectedOld, GitEngine, NoopDisposer, ReadTreeOptions, RefUpdatePort, StatusOptions,
    UpdatableRef, WriteTreeOptions,
};
use gitaverse_testing::read_model::{
    InMemoryReadModel, ScenarioBuilder, ScenarioBuilderOptions, ScenarioData, files,
};
use gitaverse_testing::{FakeClock, FakeFileWatcher, InMemoryDocumentStore};
use serde_json::json;

fn block_on<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

fn data(path: &str) -> ScenarioData {
    ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some(path.to_owned()),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", files(&[("a.txt", "a\n")]))
    .commit("b", files(&[("b.txt", "b\n")]))
    .build()
}

fn engine_of(model: &InMemoryReadModel) -> GitEngine {
    GitEngine::new(model.engine(), Arc::new(NoopDisposer))
}

/// `engine` needs a repository to locate; a stand-in with a scripted state suffices.
struct FakeRepo {
    path: PathBuf,
    state: Result<ObservableState>,
}

impl SessionRepo for FakeRepo {
    fn path(&self) -> &Path {
        &self.path
    }

    fn state(&self) -> Result<ObservableState> {
        self.state.clone()
    }
}

fn unborn() -> ObservableState {
    ObservableState {
        head: HeadState {
            kind: HeadKind::Unborn,
            ref_name: None,
            oid: None,
        },
        refs: BTreeMap::new(),
        index: Vec::new(),
        tracked_hashes: BTreeMap::new(),
    }
}

fn fake_repo(path: &str) -> Arc<dyn SessionRepo> {
    Arc::new(FakeRepo {
        path: PathBuf::from(path),
        state: Ok(unborn()),
    })
}

fn default_session() -> gitaverse_application_testing::TestSession {
    block_on(create_test_session(TestSessionOptions::default())).unwrap()
}

// --- createTestSession wiring ------------------------------------------------------------------

#[test]
fn produces_a_session_whose_lock_caches_generations_and_refresh_are_the_real_ones() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        let _: &Arc<SessionCaches> = &s.caches;
        let _: &Arc<GenerationClock> = &s.generations;
        let _: &RefreshScheduler = &s.refresh;
        let _: &Arc<RepositoryRegistry> = &s.registry;
        let held = s
            .lock
            .write(
                |_| async { Ok(1) },
                &RepoWriteOptions::default(),
                &CallOptions::default(),
            )
            .await;
        assert_eq!(held.unwrap(), 1);
        assert!(Arc::ptr_eq(&s.registry.get(&s.id).unwrap(), &s.session));
        assert_eq!(s.visibility(), SessionVisibility::Visible);
        // The worktree watch starts after the open and refreshes the worktree once when it is
        // up (whatever changed while it was starting).
        assert_eq!(
            s.generations.current(),
            Generations {
                worktree: 1,
                ..Generations::default()
            }
        );
        s.dispose().await;
    });
}

#[test]
fn exposes_the_fakes_it_was_given_by_identity() {
    block_on(async {
        let clock = FakeClock::new();
        let watcher = Arc::new(FakeFileWatcher::new());
        let store = Arc::new(InMemoryDocumentStore::new());
        let s = create_test_session(TestSessionOptions {
            clock: Some(clock.clone()),
            watcher: Some(Arc::clone(&watcher)),
            store: Some(Arc::clone(&store)),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        clock.advance_ms(7);
        assert_eq!(s.clock.elapsed(), clock.elapsed());
        assert!(Arc::ptr_eq(&s.watcher, &watcher));
        assert!(Arc::ptr_eq(&s.store, &store));
        assert!(watcher.active() > 0);
        s.dispose().await;
    });
}

#[test]
fn serves_a_given_in_memory_read_model_and_plain_scenario_data_alike() {
    block_on(async {
        let model = Arc::new(InMemoryReadModel::new(&data("/m")));
        let a = create_test_session(TestSessionOptions {
            read_model: Some(Arc::clone(&model).into()),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        assert!(Arc::ptr_eq(a.read_model.as_ref().unwrap(), &model));
        assert_eq!(a.info.worktree.as_ref().unwrap().as_str(), "/m");
        let b = create_test_session(TestSessionOptions {
            read_model: Some(data("/plain").into()),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        assert_eq!(b.info.worktree.as_ref().unwrap().as_str(), "/plain");
        assert!(b.read_model.is_some());
        a.dispose().await;
        b.dispose().await;
    });
}

#[test]
fn defaults_to_a_one_commit_scenario_at_repo() {
    let s = default_session();
    assert_eq!(s.info.worktree.as_ref().unwrap().as_str(), "/repo");
    let st = s.state();
    assert_eq!(st.head.kind, HeadKind::Branch);
    assert!(!st.refs.is_empty());
    assert!(st.index.iter().any(|l| l.ends_with("\ta.txt")));
    block_on(s.dispose());
}

#[test]
fn records_state_before_at_open_and_state_follows_later_model_changes() {
    block_on(async {
        let model = Arc::new(InMemoryReadModel::new(&data("/repo")));
        let s = create_test_session(TestSessionOptions {
            read_model: Some(Arc::clone(&model).into()),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        assert_eq!(s.state_before, s.state());
        assert!(s.state_before.tracked_hashes.contains_key("b.txt"));
        model.mutate(|d| d.refs.clear());
        assert!(s.state().refs.is_empty());
        assert!(!s.state_before.refs.is_empty());
        s.dispose().await;
    });
}

/// A ref update port whose `update` succeeds and counts its calls.
#[derive(Default)]
struct StubRefUpdate {
    updates: AtomicUsize,
}

fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T>> {
    Box::pin(std::future::ready(Err(AppError::new(
        ErrorCode::Unsupported,
        Message::new("test.stub", "not scripted"),
    ))))
}

impl RefUpdatePort for StubRefUpdate {
    fn update<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _name: &'a UpdatableRef,
        _new_oid: &'a Oid,
        _expected_old: &'a ExpectedOld,
        _reason: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.updates.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(())))
    }

    fn delete<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _name: &'a RefName,
        _expected_old: Option<&'a Oid>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn symbolic_update<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _name: &'a UpdatableRef,
        _target: &'a RefName,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn write_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _write: &'a WriteTreeOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unsupported()
    }

    fn read_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _treeish: &'a Revspec,
        _read: &'a ReadTreeOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn commit_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _tree: &'a Oid,
        _parents: &'a [Oid],
        _message: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unsupported()
    }

    fn mktree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _entries: &'a [TreeEntry],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unsupported()
    }

    fn hash_object<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _data: &'a [u8],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unsupported()
    }

    fn update_index_refresh<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }
}

#[test]
fn installs_write_ports_over_the_base_engine_and_records_their_calls() {
    block_on(async {
        let stub = Arc::new(StubRefUpdate::default());
        let s = create_test_session(TestSessionOptions {
            write: Some(PartialEngine {
                ref_update: Some(Arc::clone(&stub) as Arc<dyn RefUpdatePort>),
                ..PartialEngine::default()
            }),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        let ref_update = s.engine.ref_update.clone().expect("the installed port");
        let oid = Oid::parse(&"b".repeat(40)).unwrap();
        let name = UpdatableRef::from(RefName::parse("refs/heads/x").unwrap());
        // The recorded engine forwards to the stub.
        let result = ref_update
            .update(
                &s.info,
                &name,
                &oid,
                &ExpectedOld::MustNotExist,
                "test",
                &CallOptions::default(),
            )
            .await;
        assert!(result.is_ok());
        assert_eq!(stub.updates.load(Ordering::SeqCst), 1);
        let names: Vec<String> = s
            .recorded
            .calls()
            .iter()
            .map(gitaverse_application_testing::RecordedCall::name)
            .collect();
        assert!(names.contains(&"refUpdate.update".to_owned()), "{names:?}");
        s.dispose().await;
    });
}

#[test]
fn works_without_write_ports_the_engine_has_none() {
    let s = default_session();
    assert!(s.engine.commit.is_none());
    assert!(s.engine.ref_update.is_none());
    block_on(s.dispose());
}

#[test]
fn uses_a_supplied_engine_found_through_the_repository_path() {
    block_on(async {
        let model = InMemoryReadModel::new(&data("/e"));
        let s = create_test_session(TestSessionOptions {
            engine: Some(engine_of(&model)),
            repo: Some(fake_repo("/e")),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        assert_eq!(s.info.worktree.as_ref().unwrap().as_str(), "/e");
        assert!(s.read_model.is_none());
        assert_eq!(s.state_before, unborn());
        s.dispose().await;
    });
}

/// An engine factory that is never asked anything.
struct NeverFactory;

impl EngineFactory for NeverFactory {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        panic!("discover must not be called")
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        panic!("create must not be called")
    }
}

#[test]
fn rejects_setup_defects_instead_of_returning_a_half_built_session() {
    block_on(async {
        let model = InMemoryReadModel::new(&data("/e"));
        let e = create_test_session(TestSessionOptions {
            engine: Some(engine_of(&model)),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert!(e.message().fallback.contains("needs `repo`"));
        let e = create_test_session(TestSessionOptions {
            engine_factory: Some(Arc::new(NeverFactory)),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap_err();
        assert!(e.message().fallback.contains("needs `repo`"));
    });
}

#[test]
fn rejects_with_the_discovery_error_when_the_engine_does_not_find_the_repository() {
    block_on(async {
        let model = InMemoryReadModel::new(&data("/e"));
        let watcher = Arc::new(FakeFileWatcher::new());
        let e = create_test_session(TestSessionOptions {
            engine: Some(engine_of(&model)),
            repo: Some(fake_repo("/elsewhere")),
            watcher: Some(Arc::clone(&watcher)),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap_err();
        assert_eq!(e.code(), ErrorCode::NotARepository);
        assert!(
            e.message().fallback.contains("discover: NotARepository"),
            "{}",
            e.message().fallback
        );
        assert_eq!(watcher.active(), 0);
    });
}

#[test]
fn disposes_the_registry_when_the_initial_state_cannot_be_read() {
    block_on(async {
        let model = InMemoryReadModel::new(&data("/e"));
        let watcher = Arc::new(FakeFileWatcher::new());
        let repo = Arc::new(FakeRepo {
            path: PathBuf::from("/e"),
            state: Err(AppError::new(
                ErrorCode::Io,
                Message::new("test.state", "state boom"),
            )),
        });
        let e = create_test_session(TestSessionOptions {
            engine: Some(engine_of(&model)),
            repo: Some(repo),
            watcher: Some(Arc::clone(&watcher)),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap_err();
        assert!(e.message().fallback.contains("state boom"));
        assert_eq!(watcher.active(), 0);
    });
}

#[test]
fn dispose_is_idempotent_closes_the_registry_and_releases_watchers() {
    block_on(async {
        let disposed = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&disposed);
        let s = create_test_session(TestSessionOptions {
            on_dispose: Some(Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        let watcher = Arc::clone(&s.watcher);
        assert!(watcher.active() > 0);
        futures_lite::future::zip(s.dispose(), s.dispose()).await;
        s.dispose().await;
        assert_eq!(disposed.load(Ordering::SeqCst), 1);
        assert!(s.registry.list().is_empty());
        assert_eq!(watcher.active(), 0);
        let reopen = s
            .registry
            .open(
                Path::new("/repo"),
                gitaverse_app_session::OpenOptions::default(),
                &CallOptions::default(),
            )
            .await;
        assert!(reopen.is_err());
    });
}

// --- recorded events and calls -----------------------------------------------------------------

#[test]
fn keeps_events_in_the_order_they_happened_with_lock_events_among_them() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        let r = s
            .lock
            .write(
                |_| async { Ok("done") },
                &RepoWriteOptions::touching(&[ChangeArea::Index]),
                &CallOptions::default(),
            )
            .await;
        assert_eq!(r.unwrap(), "done");
        s.set_visibility(SessionVisibility::Hidden);
        assert_eq!(
            s.recorded.events.types(),
            ["lock.writeStart", "lock.writeEnd", "repo.visibilityChanged"]
        );
        let starts = s.recorded.events.of_type("lock.writeStart");
        assert_eq!(starts[0].touches(), Some(&[ChangeArea::Index][..]));
        assert_eq!(
            s.recorded.events.of_type("repo.visibilityChanged"),
            [SessionEvent::Repo(RepoEvent::VisibilityChanged {
                visibility: SessionVisibility::Hidden
            })]
        );
        let seqs: Vec<usize> = s.recorded.events.all().iter().map(|e| e.seq).collect();
        let mut sorted = seqs.clone();
        sorted.sort_unstable();
        assert_eq!(seqs, sorted);
        s.dispose().await;
    });
}

#[test]
fn shares_one_sequence_between_events_and_engine_calls() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        let options = StatusOptions {
            untracked: UntrackedMode::No,
            ignored: false,
            paths: Vec::new(),
        };
        s.engine
            .status
            .status(&s.info, &options, &CallOptions::default())
            .await
            .unwrap();
        s.set_visibility(SessionVisibility::Hidden);
        let calls = s.recorded.calls();
        let call = calls.iter().find(|c| c.method == "status").unwrap();
        let event = &s.recorded.events.all()[0];
        assert!(call.seq < event.seq);
        assert_eq!(call.port, "status");
        // Rust records the arguments after the repository: the status options.
        assert_eq!(call.args[0], serde_json::to_value(&options).unwrap());
        s.dispose().await;
    });
}

#[test]
fn clear_forgets_recorded_events_but_keeps_ordering_monotonic() {
    let s = default_session();
    s.set_visibility(SessionVisibility::Hidden);
    let first = s.recorded.events.all()[0].seq;
    s.recorded.events.clear();
    assert_eq!(s.recorded.events.len(), 0);
    s.set_visibility(SessionVisibility::Visible);
    assert!(s.recorded.events.all()[0].seq > first);
    block_on(s.dispose());
}

#[test]
fn of_type_of_an_unknown_type_is_empty() {
    let s = default_session();
    assert!(s.recorded.events.of_type("nope").is_empty());
    block_on(s.dispose());
}

// --- emitChange --------------------------------------------------------------------------------

#[test]
fn emit_change_bumps_the_generations_of_the_classified_areas_through_the_real_scheduler() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        let before = s.generations.current();
        s.emit_change(&["/repo/.git/refs/heads/main"]).await;
        let after = s.generations.current();
        assert!(after.refs > before.refs);
        assert_eq!(after.worktree, before.worktree);
        let changed = s.recorded.events.changed();
        assert_eq!(changed.len(), 1);
        assert_eq!(
            changed[0].cause,
            gitaverse_app_session::RefreshCause::Watcher
        );
        assert!(changed[0].areas.contains(&ChangeArea::Refs));
        s.dispose().await;
    });
}

#[test]
fn emit_change_routes_worktree_paths_to_the_worktree_watch_and_resolves_relative_paths() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        let before = s.generations.current();
        s.emit_change(&["src/new file.ts"]).await;
        let after = s.generations.current();
        assert!(after.worktree > before.worktree);
        assert_eq!(after.refs, before.refs);
        s.dispose().await;
    });
}

#[test]
fn emit_change_routes_a_relative_path_under_git_to_the_git_dir_watch() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        let before = s.generations.current();
        s.emit_change(&[".git/HEAD"]).await;
        assert!(s.generations.current().head > before.head);
        s.dispose().await;
    });
}

#[test]
fn emit_change_reloads_status_into_the_cache_after_a_status_relevant_change() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        s.emit_change(&["a.txt"]).await;
        assert!(
            s.recorded
                .calls()
                .iter()
                .any(|c| c.port == "status" && c.method == "status")
        );
        s.dispose().await;
    });
}

#[test]
fn emit_change_coalesces_several_paths_into_one_refresh() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        s.emit_change(&["a.txt", "b.txt", "dir/c.txt", "/repo/.git/refs/heads/main"])
            .await;
        assert_eq!(s.recorded.events.changed().len(), 1);
        s.dispose().await;
    });
}

#[test]
fn emit_change_with_no_paths_changes_nothing() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        let before = s.generations.current();
        s.emit_change::<&str>(&[]).await;
        assert_eq!(s.recorded.events.len(), 0);
        assert_eq!(s.generations.current(), before);
        s.dispose().await;
    });
}

#[test]
fn emit_change_handles_windows_style_roots() {
    block_on(async {
        let mut win = data("/repo");
        let root = r"C:\work\my repo";
        win.repo.worktree = Some(RepoPath::parse(root).unwrap());
        win.repo.git_dir = RepoPath::parse(&format!(r"{root}\.git")).unwrap();
        win.repo.common_dir = RepoPath::parse(&format!(r"{root}\.git")).unwrap();
        let s = create_test_session(TestSessionOptions {
            read_model: Some(win.into()),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        s.emit_change(&["dir/x.txt"]).await;
        assert!(s.generations.current().worktree > 0);
        s.emit_change(&[format!(r"{root}\.git\refs\heads\main")])
            .await;
        assert!(s.generations.current().refs > 0);
        s.emit_change(&[".git/HEAD"]).await;
        assert!(s.generations.current().head > 0);
        s.dispose().await;
    });
}

#[test]
fn emit_change_is_the_only_thing_that_moves_time_nothing_refreshes_without_it() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        s.watcher.emit_worktree(&["/repo/x.txt"], false);
        assert!(s.recorded.events.changed().is_empty());
        s.clock
            .advance_and_settle(std::time::Duration::from_secs(2))
            .await;
        s.emit_change::<&str>(&[]).await;
        assert_eq!(s.recorded.events.changed().len(), 1);
        s.dispose().await;
    });
}

// --- commands ----------------------------------------------------------------------------------

#[test]
fn commands_answer_unsupported_without_a_pipeline() {
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        let e = s
            .commands()
            .run(
                &CommandSpec::new("commit", json!({})),
                &CallOptions::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Unsupported);
        s.dispose().await;
    });
}

struct EchoRunner {
    repo: String,
}

impl CommandRunner for EchoRunner {
    fn run<'a>(
        &'a self,
        spec: &'a CommandSpec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult>> {
        let out = json!({ "ran": spec.command_type, "repo": self.repo });
        Box::pin(std::future::ready(Ok(out)))
    }

    fn undo<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>> {
        Box::pin(std::future::ready(Ok(json!({}))))
    }

    fn redo<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>> {
        Box::pin(std::future::ready(Ok(json!({}))))
    }
}

#[test]
fn commands_build_the_runner_once_lazily_from_the_finished_session() {
    block_on(async {
        let made = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&made);
        let s = create_test_session(TestSessionOptions {
            commands: Some(Box::new(move |session| {
                counter.fetch_add(1, Ordering::SeqCst);
                Arc::new(EchoRunner {
                    repo: session.id.to_string(),
                })
            })),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        assert_eq!(made.load(Ordering::SeqCst), 0);
        let r = s.run(&CommandSpec::new("x", json!(1))).await.unwrap();
        assert_eq!(r, json!({ "ran": "x", "repo": s.id.to_string() }));
        s.undo().await.unwrap();
        assert_eq!(made.load(Ordering::SeqCst), 1);
        s.dispose().await;
    });
}

#[test]
fn absolute_and_relative_paths_classify_under_a_posix_root() {
    // Extra Rust check of the path helpers behind `emit_change`: a path under the common dir
    // of a session counts as a git-dir path.
    block_on(async {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .unwrap();
        let before = s.generations.current();
        s.emit_change(&["/repo/.git/index"]).await;
        assert!(s.generations.current().index > before.index);
        assert_eq!(s.generations.current().worktree, before.worktree);
        s.dispose().await;
    });
}
