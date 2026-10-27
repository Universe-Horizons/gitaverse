//! Port of `scenario.int.test.ts`: `scenario()` on real fixture repositories (git-fixtures),
//! served from fakes and from a real-git engine factory.
//!
//! Difference: TS `withRealGit` used a hand-written factory (real-git discovery and a read model
//! over the snapshot) because the shared real engine came later; these tests use
//! [`real_git_engine_factory`], the engine the TS factory stood in for.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_app_session::EngineFactory;
use gitaverse_application_testing::{
    CommandResult, CommandRunner, CommandSpec, RealGitEngineOptions, RepoSource,
    ScenarioSessionOptions, real_git_engine_factory, scenario,
};
use gitaverse_domain::{ChangeArea, RepositoryInfo};
use gitaverse_git_fixtures::{
    CommitOptions, HeadKind, IsolatedGitEnv, RepoFixture, ScenarioName, scenario_names,
    with_external_git,
};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::GitEngine;
use gitaverse_testing::FakeClock;
use gitaverse_testing::read_model::InMemoryReadModel;
use serde_json::json;

fn block_on<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

fn text(b: Option<&Vec<u8>>) -> String {
    String::from_utf8_lossy(b.map_or(&[][..], Vec::as_slice)).into_owned()
}

// --- scenario().with_fakes() -------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn opens_a_named_scenario_as_an_in_memory_read_model_built_from_the_repository_snapshot() {
    block_on(async {
        let s = scenario()
            .repo(ScenarioName::Basic)
            .with_fakes()
            .open()
            .await
            .unwrap();
        let real = s.fixture().unwrap();
        let snapshot = real.snapshot().unwrap();
        let model = s.read_model.as_ref().unwrap();
        let mut ours: Vec<String> = model
            .data()
            .commits
            .iter()
            .map(|c| c.oid.as_str().to_owned())
            .collect();
        let mut theirs: Vec<String> = snapshot.commits.iter().map(|c| c.oid.clone()).collect();
        ours.sort();
        theirs.sort();
        assert_eq!(ours, theirs);
        assert_eq!(
            s.info.worktree.as_ref().unwrap().as_str(),
            real.path().to_string_lossy()
        );
        let state = s.state();
        let real_state = real.state().unwrap();
        assert_eq!(state.refs, real_state.refs);
        assert_eq!(state.head, real_state.head);
        assert_eq!(state, s.state_before);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn loads_file_contents_of_every_commit_into_the_model() {
    block_on(async {
        let s = scenario().repo(ScenarioName::Basic).open().await.unwrap();
        let data = s.read_model.as_ref().unwrap().data();
        let head = s.state().head.oid.unwrap();
        assert_eq!(
            text(data.blobs.get(&format!("{head}:README.md"))),
            "hello world\n"
        );
        assert_eq!(
            text(data.blobs.get(&format!("{head}:docs/guide.md"))),
            "# Guide\n"
        );
        let first = data
            .commits
            .iter()
            .find(|c| c.parents.is_empty())
            .unwrap()
            .oid
            .as_str()
            .to_owned();
        assert_eq!(
            text(data.blobs.get(&format!("{first}:README.md"))),
            "hello\n"
        );
        assert!(!data.blobs.contains_key(&format!("{first}:docs/guide.md")));
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn defaults_to_the_basic_scenario_and_with_fakes() {
    block_on(async {
        let s = scenario().open().await.unwrap();
        assert!(s.read_model.is_some());
        assert_eq!(s.state_before.head.kind, HeadKind::Branch);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn removes_the_repository_and_its_git_environment_on_dispose() {
    block_on(async {
        let s = scenario().repo(ScenarioName::Basic).open().await.unwrap();
        let path = s.fixture().unwrap().path().to_path_buf();
        assert!(path.join(".git").exists());
        s.dispose().await;
        assert!(!path.exists());
    });
}

#[test]
#[ignore = "real-git"]
fn accepts_a_fixture_builder_and_leaves_its_environment_to_the_caller() {
    let env = IsolatedGitEnv::new();
    block_on(async {
        let builder = RepoFixture::in_env(&env).commit(
            "a",
            CommitOptions::with_files([("só espaço/ü file.txt", "x\n")]),
        );
        let s = scenario().repo(builder).open().await.unwrap();
        assert_eq!(s.read_model.as_ref().unwrap().data().commits.len(), 1);
        let keys: Vec<String> = s.state().tracked_hashes.keys().cloned().collect();
        assert_eq!(keys, ["só espaço/ü file.txt"]);
        let path = s.fixture().unwrap().path().to_path_buf();
        s.dispose().await;
        assert!(!path.exists());
    });
    // The caller's environment is still usable.
    let again = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("f.txt", "1")]))
        .build()
        .unwrap();
    drop(again);
}

#[test]
#[ignore = "real-git"]
fn opens_every_named_scenario() {
    for &name in scenario_names() {
        block_on(async {
            let s = scenario()
                .repo(name)
                .open()
                .await
                .unwrap_or_else(|e| panic!("{name}: {}", e.message().fallback));
            assert_eq!(s.registry.list().len(), 1, "{name}");
            assert_eq!(s.state_before, s.state(), "{name}");
            s.dispose().await;
        });
    }
}

#[test]
#[ignore = "real-git"]
fn emit_change_on_a_fixture_repository_refreshes_through_the_real_scheduler() {
    block_on(async {
        let s = scenario().repo(ScenarioName::Basic).open().await.unwrap();
        s.emit_change(&["README.md"]).await;
        assert_eq!(s.recorded.events.changed().len(), 1);
        assert!(s.recorded.calls().iter().any(|c| c.port == "status"));
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn uses_the_clock_given_through_configure() {
    block_on(async {
        let clock = FakeClock::new();
        let s = scenario()
            .repo(ScenarioName::Basic)
            .configure(ScenarioSessionOptions {
                clock: Some(clock.clone()),
                ..ScenarioSessionOptions::default()
            })
            .open()
            .await
            .unwrap();
        clock.advance_ms(5);
        assert_eq!(s.clock.elapsed(), clock.elapsed());
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn run_undo_redo_answer_unsupported_until_a_pipeline_is_bound() {
    block_on(async {
        let s = scenario().repo(ScenarioName::Basic).open().await.unwrap();
        let results = [
            s.run(&CommandSpec::new("commit", json!({}))).await,
            s.undo().await,
            s.redo().await,
        ];
        for r in results {
            assert_eq!(r.unwrap_err().code(), ErrorCode::Unsupported);
        }
        s.dispose().await;
    });
}

/// Records its calls; `run` deletes `feature` from the model.
struct MutatingRunner {
    model: Arc<InMemoryReadModel>,
    log: Arc<Mutex<Vec<String>>>,
}

impl CommandRunner for MutatingRunner {
    fn run<'a>(
        &'a self,
        spec: &'a CommandSpec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult>> {
        self.log
            .lock()
            .unwrap()
            .push(format!("run {}", spec.command_type));
        self.model
            .mutate(|d| d.refs.retain(|r| !r.name.as_str().ends_with("/feature")));
        Box::pin(std::future::ready(Ok(json!({}))))
    }

    fn undo<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>> {
        self.log.lock().unwrap().push("undo".to_owned());
        Box::pin(std::future::ready(Ok(json!({}))))
    }

    fn redo<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>> {
        self.log.lock().unwrap().push("redo".to_owned());
        Box::pin(std::future::ready(Ok(json!({}))))
    }
}

#[test]
#[ignore = "real-git"]
fn run_undo_redo_delegate_to_the_bound_runner_and_state_sees_what_it_changed() {
    block_on(async {
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = Arc::clone(&log);
        let s = scenario()
            .repo(ScenarioName::Basic)
            .with_commands(move |session| {
                Arc::new(MutatingRunner {
                    model: Arc::clone(session.read_model.as_ref().unwrap()),
                    log: sink,
                })
            })
            .open()
            .await
            .unwrap();
        let before = s.state();
        s.run(&CommandSpec::new(
            "branch.delete",
            json!({ "name": "feature" }),
        ))
        .await
        .unwrap();
        s.undo().await.unwrap();
        s.redo().await.unwrap();
        assert_eq!(*log.lock().unwrap(), ["run branch.delete", "undo", "redo"]);
        let after = s.state();
        assert!(before.refs.contains_key("refs/heads/feature"));
        assert!(!after.refs.contains_key("refs/heads/feature"));
        assert_eq!(before, s.state_before);
        s.dispose().await;
    });
}

// --- scenario().with_real_git(factory) ---------------------------------------------------------

/// Counts `create` calls of another factory.
struct Counting {
    inner: Arc<dyn EngineFactory>,
    created: AtomicUsize,
}

impl EngineFactory for Counting {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        self.inner.discover(path, opts)
    }

    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        self.created.fetch_add(1, Ordering::SeqCst);
        self.inner.create(repo, opts)
    }
}

#[test]
#[ignore = "real-git"]
fn opens_a_repo_fixture_scenario_end_to_end_on_the_real_repository() {
    let env = IsolatedGitEnv::new();
    block_on(async {
        let engines = Arc::new(
            real_git_engine_factory(&env, RealGitEngineOptions::default())
                .await
                .unwrap(),
        );
        let factory = Arc::new(Counting {
            inner: Arc::clone(&engines) as Arc<dyn EngineFactory>,
            created: AtomicUsize::new(0),
        });
        let builder = RepoFixture::in_env(&env)
            .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
            .commit("b", CommitOptions::with_files([("b.txt", "b\n")]));
        let s = scenario()
            .repo(builder)
            .with_real_git(Arc::clone(&factory) as Arc<dyn EngineFactory>)
            .open()
            .await
            .unwrap();
        assert_eq!(factory.created.load(Ordering::SeqCst), 1);
        assert!(s.read_model.is_none());
        let real = s.fixture().unwrap();
        assert_eq!(
            s.info.worktree.as_ref().unwrap().as_str(),
            real.path().to_string_lossy()
        );

        // A file written in the worktree is reported and refreshed.
        real.write_file("c.txt", "c\n").unwrap();
        s.emit_change(&["c.txt"]).await;
        let changed = s.recorded.events.changed();
        assert!(
            changed
                .last()
                .unwrap()
                .areas
                .contains(&ChangeArea::Worktree)
        );
        assert!(s.recorded.calls().iter().any(|c| c.port == "status"));

        // A commit by another process changes refs; the fingerprint of the real git dir differs.
        let refs_before = s.generations.current().refs;
        with_external_git(real, |git| {
            git(&["add", "c.txt"])?;
            git(&["commit", "-m", "external"])
        })
        .unwrap();
        s.emit_change(&[".git/refs/heads/main", ".git/HEAD", ".git/index"])
            .await;
        assert_eq!(s.recorded.events.of_type("refresh.failed"), Vec::new());
        assert!(s.generations.current().refs > refs_before);

        // state() reads the real repository: it moved, and state_before stayed.
        let now = s.state();
        assert_eq!(now, real.state().unwrap());
        assert_ne!(now.head.oid, s.state_before.head.oid);
        s.dispose().await;
        engines.dispose().await;
    });
}

/// Discovers with a real factory; `create` fails with `GitNotFound`.
struct FailingCreate {
    inner: Arc<dyn EngineFactory>,
}

impl EngineFactory for FailingCreate {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        self.inner.discover(path, opts)
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::GitNotFound,
            Message::new("g", "no git"),
        ))))
    }
}

#[test]
#[ignore = "real-git"]
fn cleans_up_and_rejects_when_the_engine_cannot_be_created() {
    let env = IsolatedGitEnv::new();
    block_on(async {
        let engines = Arc::new(
            real_git_engine_factory(&env, RealGitEngineOptions::default())
                .await
                .unwrap(),
        );
        let built: Arc<Mutex<Option<PathBuf>>> = Arc::default();
        let seen = Arc::clone(&built);
        let builder =
            RepoFixture::in_env(&env).commit("a", CommitOptions::with_files([("a.txt", "a\n")]));
        let source = RepoSource::new(move || {
            let repo = builder.build()?;
            *seen.lock().unwrap() = Some(repo.path().to_path_buf());
            Ok(repo)
        });
        let e = scenario()
            .repo(source)
            .with_real_git(Arc::new(FailingCreate {
                inner: Arc::clone(&engines) as Arc<dyn EngineFactory>,
            }))
            .open()
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::GitNotFound);
        assert!(e.message().fallback.contains("GitNotFound"));
        let path = built.lock().unwrap().clone().unwrap();
        assert!(!path.exists());
        engines.dispose().await;
    });
}
