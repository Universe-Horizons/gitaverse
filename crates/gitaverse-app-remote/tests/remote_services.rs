//! Port of `remote/remote-services.test.ts`: `create_remote_services` (handlers, dispose,
//! auto-fetch through the fetch service), commit-and-push and `CloneService`.

#![allow(
    clippy::needless_pass_by_value,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: failures are assertions"
)]

mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_app_commands::{
    AnyCommandHandler, CancellationClass, CommandCategory, CommandContext, CommandHandler,
    ParamIssue, RefsTouched, RunOptions, Warning,
};
use gitaverse_app_local::CommitRequest;
use gitaverse_app_remote::{
    AutoFetchConfig, CloneCallOptions, CompositeStatus, CompositeStepOutcome, PushRequest,
    REMOTE_COMMAND_KINDS, RemoteServices,
};
use gitaverse_domain::{ChangeArea, Oid};
use gitaverse_kernel::{AppError, BoxFuture, ErrorCode, Message, Priority, Result};
use gitaverse_ports::{CloneFilter, CloneKind, CloneOptions, Pathspec, ProgressEvent};
use serde::{Deserialize, Serialize};
use support::world::{
    CallArgs, FakeAskpass, RemoteWorld, ServicesOptions, WorldHarness, services_of, world_harness,
};
use support::{block, code_of, settle, value};

#[derive(Serialize, Deserialize)]
struct CommitParams {
    message: String,
}

/// A stand-in `commit` handler over the fake repository (`FakeGit` has no commit port).
struct StandInCommit {
    world: RemoteWorld,
}

impl CommandHandler for StandInCommit {
    type Params = CommitParams;
    type Output = Oid;

    fn command_type(&self) -> &'static str {
        "commit"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn validate(&self, _p: &CommitParams) -> Vec<ParamIssue> {
        Vec::new()
    }

    fn describe(&self, _p: &CommitParams) -> Message {
        Message::new("commit", "Commit")
    }

    fn touches(&self, _p: &CommitParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs, ChangeArea::Head, ChangeArea::Index]
    }

    fn refs_touched(&self, _p: &CommitParams) -> RefsTouched {
        RefsTouched::Head
    }

    fn discards_worktree(&self, _p: &CommitParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a CommitParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        p: &'a CommitParams,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(async move {
            if p.message.is_empty() {
                return Err(AppError::new(
                    ErrorCode::NothingToCommit,
                    Message::new("n", "n"),
                ));
            }
            Ok(self
                .world
                .local()
                .commit_files(&[("c.txt", &p.message)], &p.message))
        })
    }
}

struct T {
    h: WorldHarness,
    s: RemoteServices,
}

fn setup() -> T {
    block(async {
        let h = world_harness(RemoteWorld::new()).await;
        let s = services_of(&h, ServicesOptions::default());
        h.registry
            .register(Arc::new(StandInCommit {
                world: h.world.clone(),
            }) as Arc<dyn AnyCommandHandler>)
            .unwrap()
            .detach();
        T { h, s }
    })
}

impl Drop for T {
    fn drop(&mut self) {
        self.s.dispose();
        block(self.h.dispose());
    }
}

fn commit(message: &str) -> CommitRequest {
    CommitRequest {
        message: message.to_owned(),
        ..CommitRequest::default()
    }
}

impl T {
    fn commit_and_push(
        &self,
        message: &str,
        o: &RunOptions,
    ) -> Result<gitaverse_app_remote::CompositeResult> {
        block(self.s.commit_and_push(
            &self.h.session,
            &commit(message),
            &PushRequest::default(),
            o,
        ))
    }

    fn clone_repo(
        &self,
        url: &str,
        dest: &str,
        opts: &CloneOptions,
    ) -> Result<gitaverse_ports::CloneResult> {
        block(
            self.s
                .clone
                .clone_repository(url, dest, opts, &CloneCallOptions::default()),
        )
    }
}

// --- createRemoteServices --------------------------------------------------------------------------

#[test]
fn registers_one_handler_per_remote_command_kind() {
    let t = setup();
    let mut types: Vec<&str> = t.s.handlers.iter().map(|h| h.command_type()).collect();
    types.sort_unstable();
    let mut kinds = REMOTE_COMMAND_KINDS.to_vec();
    kinds.sort_unstable();
    assert_eq!(types, kinds);
    let mut network: Vec<&str> =
        t.s.handlers
            .iter()
            .filter(|h| h.category() == CommandCategory::Network)
            .map(|h| h.command_type())
            .collect();
    network.sort_unstable();
    assert_eq!(
        network,
        ["fetch", "pull", "push", "push.delete", "push.tags"]
    );
    let mut kill: Vec<&str> =
        t.s.handlers
            .iter()
            .filter(|h| h.cancellable() == CancellationClass::Kill)
            .map(|h| h.command_type())
            .collect();
    kill.sort_unstable();
    assert_eq!(kill, ["pull", "push", "push.delete", "push.tags"]);
}

#[test]
fn dispose_stops_auto_fetch_and_declines_pending_prompts_idempotent() {
    let t = setup();
    t.h.world.tracked();
    value(t.s.auto_fetch.configure(
        &t.h.session,
        &AutoFetchConfig {
            interval_min: 1.0,
            immediate: false,
        },
    ));
    t.s.dispose();
    t.s.dispose();
    assert!(t.s.auto_fetch.status(&t.h.session.id).is_none());
    t.h.clock.advance(Duration::from_mins(5));
    block(t.s.auto_fetch.drive_until(settle(20)));
    assert!(t.h.world.calls_of("fetch").is_empty());
}

#[test]
fn auto_fetch_goes_through_the_fetch_service_background_not_journaled() {
    let t = setup();
    t.h.world.tracked();
    let tip = t.h.world.remote_ref("origin", "refs/heads/main").unwrap();
    let next = t.h.world.child(&tip);
    t.h.world.set_remote_ref("origin", "refs/heads/main", &next);
    value(t.s.auto_fetch.configure(
        &t.h.session,
        &AutoFetchConfig {
            interval_min: 1.0,
            immediate: true,
        },
    ));
    block(t.s.auto_fetch.drive_until(settle(50)));
    let call = t.h.world.calls_of("fetch").remove(0);
    assert_eq!(call.options.unwrap().priority, Some(Priority::Background));
    assert!(block(t.h.entries()).is_empty());
}

// --- commitAndPush (F-052) -------------------------------------------------------------------------

#[test]
fn commits_then_pushes_completed() {
    let t = setup();
    t.h.world.tracked();
    let r = value(t.commit_and_push("work", &RunOptions::default()));
    assert_eq!(r.status, CompositeStatus::Completed);
    let steps: Vec<(&str, bool)> = r
        .steps
        .iter()
        .map(|s| (s.name(), matches!(s, CompositeStepOutcome::Ok { .. })))
        .collect();
    assert_eq!(steps, [("commit", true), ("push", true)]);
    assert_eq!(
        t.h.world.remote_ref("origin", "refs/heads/main"),
        t.h.world.local().head_oid()
    );
}

#[test]
fn a_failed_push_leaves_the_local_commit_journaled_and_undoable_partial() {
    let t = setup();
    let base = t.h.world.tracked();
    t.h.world.fail_next("push", ErrorCode::AuthFailed);
    let r = value(t.commit_and_push(
        "work",
        &RunOptions {
            op_id: Some("cp-1".to_owned()),
            ..RunOptions::default()
        },
    ));
    assert_eq!(r.status, CompositeStatus::Partial);
    assert!(matches!(&r.steps[0], CompositeStepOutcome::Ok { name, .. } if name == "commit"));
    match &r.steps[1] {
        CompositeStepOutcome::Failed { error, .. } => {
            assert_eq!(error.code(), ErrorCode::AuthFailed);
        }
        other => panic!("expected a failed push, got {other:?}"),
    }
    let committed = t.h.world.local().head_oid();
    assert_ne!(committed, Some(base.clone()));
    let journal: Vec<(String, String)> = block(t.h.entries())
        .into_iter()
        .map(|e| (e.entry_type, e.id))
        .collect();
    assert_eq!(journal, [("commit".to_owned(), "cp-1".to_owned())]);
    assert_eq!(
        t.h.world.remote_ref("origin", "refs/heads/main"),
        Some(base.clone())
    );
    value(block(t.h.undo()));
    assert_eq!(t.h.world.local().head_oid(), Some(base));
}

#[test]
fn a_failed_commit_pushes_nothing_and_returns_the_commit_error() {
    let t = setup();
    t.h.world.tracked();
    assert_eq!(
        code_of(t.commit_and_push("", &RunOptions::default())),
        ErrorCode::NothingToCommit
    );
    assert!(t.h.world.calls_of("push").is_empty());
}

#[test]
fn a_non_fast_forward_push_keeps_the_commit_and_carries_the_lease_suggestion() {
    let t = setup();
    let base = t.h.world.tracked();
    let theirs = t.h.world.child(&base);
    t.h.world
        .set_remote_ref("origin", "refs/heads/main", &theirs);
    let r = value(t.commit_and_push("work", &RunOptions::default()));
    match &r.steps[1] {
        CompositeStepOutcome::Failed { error, .. } => assert_eq!(
            error.details().get("suggestion").and_then(|v| v.as_str()),
            Some("forceWithLease")
        ),
        other => panic!("expected a failed push, got {other:?}"),
    }
}

// --- CloneService ----------------------------------------------------------------------------------

#[test]
fn clones_with_options_progress_and_an_askpass_session() {
    let h = block(world_harness(RemoteWorld::new()));
    let askpass = FakeAskpass::new();
    let s = services_of(
        &h,
        ServicesOptions {
            askpass: Some(Arc::new(askpass.clone())),
            ..ServicesOptions::default()
        },
    );
    let seen: Arc<Mutex<Vec<ProgressEvent>>> = Arc::default();
    let record = Arc::clone(&seen);
    let opts = CloneOptions {
        depth: Some(1),
        filter: Some(CloneFilter::BlobNone),
        sparse_paths: Some(vec!["src".to_owned()]),
        ..CloneOptions::default()
    };
    let r = value(block(s.clone.clone_repository(
        "https://example.test/repo.git",
        "/work/repo",
        &opts,
        &CloneCallOptions {
            on_progress: Some(Arc::new(move |e: &ProgressEvent| {
                record.lock().unwrap().push(e.clone());
            })),
            ..CloneCallOptions::default()
        },
    )));
    assert_eq!(r.path.as_str(), "/work/repo");
    assert_eq!(r.kinds, [CloneKind::Shallow]);
    assert_eq!(*seen.lock().unwrap(), h.world.progress());
    let call = h.world.calls_of("clone").remove(0);
    assert_eq!(
        call.args,
        CallArgs::Clone(
            "https://example.test/repo.git".to_owned(),
            PathBuf::from("/work/repo"),
            opts
        )
    );
    assert!(call.options.unwrap().askpass_env.is_some());
    assert_eq!(askpass.released(), 1);
    s.dispose();
    block(h.dispose());
}

#[test]
fn refuses_invalid_urls_and_destinations() {
    let t = setup();
    for (url, dest) in [
        ("", "/d"),
        ("-u evil", "/d"),
        ("https://x.test/r\n", "/d"),
        ("https://x.test/r", "relative/dir"),
        ("https://x.test/r", "/d\u{0}x"),
    ] {
        assert_eq!(
            code_of(t.clone_repo(url, dest, &CloneOptions::default())),
            ErrorCode::InvalidArgument,
            "{url:?} {dest:?}"
        );
    }
    assert!(t.h.world.calls().is_empty());
}

#[test]
fn refuses_invalid_clone_options() {
    let t = setup();
    // TS also refuses `depth: 2.5` and `filter: { blobLimitBytes: -1 }`, which the Rust types
    // cannot hold (an integer depth, an unsigned byte limit).
    for (opts, option) in [
        (
            CloneOptions {
                depth: Some(0),
                ..CloneOptions::default()
            },
            "depth",
        ),
        (
            CloneOptions {
                since: Some(-1),
                ..CloneOptions::default()
            },
            "since",
        ),
        (
            CloneOptions {
                origin: Some("a b".to_owned()),
                ..CloneOptions::default()
            },
            "origin",
        ),
        (
            CloneOptions {
                branch: Some(String::new()),
                ..CloneOptions::default()
            },
            "branch",
        ),
        (
            CloneOptions {
                branch: Some("--upload-pack=x".to_owned()),
                ..CloneOptions::default()
            },
            "branch",
        ),
        (
            CloneOptions {
                filter: Some(CloneFilter::BlobLimit {
                    blob_limit_bytes: 1 << 60,
                }),
                ..CloneOptions::default()
            },
            "filter",
        ),
        (
            CloneOptions {
                bare: true,
                sparse_paths: Some(vec!["src".to_owned()]),
                ..CloneOptions::default()
            },
            "sparsePaths",
        ),
    ] {
        let e = t.clone_repo("https://x.test/r", "/d", &opts).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(
            e.details().get("option").and_then(|v| v.as_str()),
            Some(option)
        );
    }
}

#[test]
fn accepts_windows_destinations_and_valid_options() {
    let t = setup();
    value(t.clone_repo(
        "https://x.test/r",
        "C:\\work\\r",
        &CloneOptions {
            since: Some(0),
            origin: Some("up".to_owned()),
            ..CloneOptions::default()
        },
    ));
    value(t.clone_repo(
        "https://x.test/r",
        "\\\\server\\share\\r",
        &CloneOptions {
            filter: Some(CloneFilter::BlobLimit {
                blob_limit_bytes: 10,
            }),
            ..CloneOptions::default()
        },
    ));
}

#[test]
fn returns_clone_failures() {
    let t = setup();
    t.h.world.fail_next("clone", ErrorCode::PreconditionFailed);
    assert_eq!(
        code_of(t.clone_repo("https://x.test/r", "/d", &CloneOptions::default())),
        ErrorCode::PreconditionFailed
    );
}

#[test]
fn register_remote_handlers_registers_every_kind_and_the_release_unregisters_them() {
    // Rust addition: TS `registerRemoteHandlers` has no test of its own.
    let world = RemoteWorld::new();
    let registry = gitaverse_app_commands::CommandRegistry::new();
    let deps = gitaverse_app_remote::RemoteHandlerDeps {
        remote: world.port(),
        network: Arc::new(gitaverse_app_remote::NetworkRuntime::default()),
        merge: None,
        rebase: None,
    };
    let release = gitaverse_app_remote::register_remote_handlers(&registry, &deps).unwrap();
    assert_eq!(registry.list().len(), REMOTE_COMMAND_KINDS.len());
    assert!(format!("{deps:?}").contains("RemoteHandlerDeps"));
    release.release();
    assert!(registry.list().is_empty());
}

#[test]
fn every_remote_handler_has_its_undo_guarantee_row_and_pushes_are_not_undoable() {
    // rust-coding-standards.md §13.4: the registry against the table, so a new kind cannot
    // ship without its row.
    let world = RemoteWorld::new();
    let registry = gitaverse_app_commands::CommandRegistry::new();
    let deps = gitaverse_app_remote::RemoteHandlerDeps {
        remote: world.port(),
        network: Arc::new(gitaverse_app_remote::NetworkRuntime::default()),
        merge: None,
        rebase: None,
    };
    gitaverse_app_remote::register_remote_handlers(&registry, &deps)
        .unwrap()
        .detach();
    assert!(
        gitaverse_app_commands::undo_guarantee_gaps(&registry).is_empty(),
        "{:?}",
        gitaverse_app_commands::undo_guarantee_gaps(&registry)
    );
    for kind in REMOTE_COMMAND_KINDS {
        let g = gitaverse_app_commands::undo_guarantee(kind).unwrap();
        // Undo never reaches the remote: a kind that changes it promises nothing.
        assert_eq!(g.undoable, !kind.starts_with("push"), "{kind}");
    }
}
