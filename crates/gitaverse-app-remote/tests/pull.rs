//! Port of `remote/pull.test.ts`: `PullService::pull` and the `pull` handler's undo/redo over
//! the unit-test world.

#![allow(
    clippy::needless_pass_by_value,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: failures are assertions"
)]

mod support;

use futures_lite::future::zip;
use gitaverse_app_commands::{CommandResult, OpEvent, RunOptions};
use gitaverse_app_remote::{
    PullMode, PullRequest, PullResult, PullStatus, PullStrategyKind, RemoteServices,
};
use gitaverse_application_testing::commands::FakeHead;
use gitaverse_domain::Oid;
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ErrorCode, Message, Result};
use gitaverse_ports::{AutostashOutcome, FastForwardMode, RebaseMerges, RefChange, RefChangeKind};
use serde_json::json;
use support::world::{
    IntegrationCall, IntegrationPorts, RemoteWorld, Scripted, ServicesOptions, WorldHarness,
    services_of, world_harness,
};
use support::{block, code_of, settle, value};

struct T {
    h: WorldHarness,
    s: RemoteServices,
    ports: IntegrationPorts,
}

fn setup() -> T {
    block(async {
        let h = world_harness(RemoteWorld::new()).await;
        let ports = IntegrationPorts::new(&h.world);
        let s = services_of(
            &h,
            ServicesOptions {
                merge: Some(ports.merge()),
                rebase: Some(ports.rebase()),
                ..ServicesOptions::default()
            },
        );
        T { h, s, ports }
    })
}

impl Drop for T {
    fn drop(&mut self) {
        self.s.dispose();
        block(self.h.dispose());
    }
}

impl T {
    fn pull(&self) -> Result<CommandResult<PullResult>> {
        self.pull_with(PullRequest::default())
    }

    fn pull_with(&self, req: PullRequest) -> Result<CommandResult<PullResult>> {
        block(
            self.s
                .pull
                .pull(&self.h.session, &req, &RunOptions::default()),
        )
    }

    fn head(&self) -> Option<Oid> {
        self.h.world.local().head_oid()
    }

    fn tracking(&self) -> Option<Oid> {
        self.h.world.local().ref_oid("refs/remotes/origin/main")
    }

    fn advance_remote(&self) -> Oid {
        let w = &self.h.world;
        let tip = w.remote_ref("origin", "refs/heads/main");
        let parents: Vec<Oid> = tip.into_iter().collect();
        let c = w.commit(&parents, &[("a.txt", "a\n"), ("r.txt", "remote\n")], "c");
        w.set_remote_ref("origin", "refs/heads/main", &c);
        c
    }

    fn local_commit(&self) -> Oid {
        self.h
            .world
            .local()
            .commit_files(&[("local.txt", "local\n")], "local")
    }
}

fn detail(r: &Result<CommandResult<PullResult>>, key: &str) -> Option<String> {
    r.as_ref()
        .err()
        .and_then(|e| e.details().get(key))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

#[test]
fn is_up_to_date_when_the_upstream_has_nothing_new() {
    let t = setup();
    let base = t.h.world.tracked();
    let r = value(t.pull()).value;
    assert_eq!(r.status, PullStatus::UpToDate);
    assert_eq!(r.strategy, PullStrategyKind::Merge);
    assert_eq!(r.before, base);
    assert_eq!(r.after, base);
    assert!(r.fetched.is_empty());
    assert_eq!(r.conflicts, 0);
    assert_eq!(r.branch, "refs/heads/main");
    assert_eq!(r.upstream, "refs/remotes/origin/main");
    assert!(t.ports.calls().is_empty());
}

#[test]
fn is_up_to_date_when_the_local_branch_is_ahead() {
    let t = setup();
    t.h.world.tracked();
    t.local_commit();
    assert_eq!(value(t.pull()).value.status, PullStatus::UpToDate);
}

#[test]
fn fast_forwards_reset_keep_and_undo_moves_head_and_the_fetched_refs_back() {
    let t = setup();
    let base = t.h.world.tracked();
    let next = t.advance_remote();
    let r = value(t.pull());
    assert_eq!(r.value.status, PullStatus::FastForward);
    assert_eq!(r.value.before, base);
    assert_eq!(r.value.after, next);
    assert_eq!(
        r.value.fetched,
        vec![RefChange {
            ref_name: "refs/remotes/origin/main".to_owned(),
            kind: RefChangeKind::Updated,
            from: Some(base.clone()),
            to: Some(next.clone()),
        }]
    );
    assert_eq!(t.head(), Some(next.clone()));
    assert!(r.journal_entry_id.is_some());
    assert!(t.ports.calls().is_empty());

    value(block(t.h.undo()));
    assert_eq!(t.head(), Some(base.clone()));
    assert_eq!(t.tracking(), Some(base));

    value(block(t.h.redo()));
    assert_eq!(t.head(), Some(next.clone()));
    assert_eq!(t.tracking(), Some(next));
}

#[test]
fn forwards_fetch_progress_as_op_progress_and_op_output_events() {
    let t = setup();
    t.h.world.tracked();
    t.advance_remote();
    value(t.pull());
    let events = t.h.events();
    assert!(events.iter().any(|e| matches!(
        e,
        OpEvent::Progress { progress, .. } if progress.phase.contains("Receiving")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        OpEvent::Output { text, .. } if text.contains("remote: hello")
    )));
}

#[test]
fn ff_only_refuses_diverged_histories_non_fast_forward_the_fetch_stays_nothing_journaled() {
    let t = setup();
    t.h.world.tracked();
    let next = t.advance_remote();
    t.local_commit();
    let r = t.pull_with(PullRequest {
        mode: Some(PullMode::FfOnly),
        autostash: None,
    });
    assert_eq!(detail(&r, "reason").as_deref(), Some("diverged"));
    assert_eq!(code_of(r), ErrorCode::NonFastForward);
    assert_eq!(t.tracking(), Some(next));
    assert!(block(t.h.entries()).is_empty());
}

#[test]
fn merges_diverged_histories_through_the_merge_port_undo_resets_back() {
    let t = setup();
    let base = t.h.world.tracked();
    t.advance_remote();
    let mine = t.local_commit();
    let r = value(t.pull()).value;
    assert_eq!(r.status, PullStatus::Merged);
    assert_eq!(r.strategy, PullStrategyKind::Merge);
    assert_eq!(r.before, mine);
    assert_eq!(
        t.ports.calls(),
        vec![IntegrationCall::Merge {
            source: "refs/remotes/origin/main".to_owned(),
            ff: FastForwardMode::Auto,
        }]
    );
    value(block(t.h.undo()));
    assert_eq!(t.head(), Some(mine));
    assert_eq!(t.tracking(), Some(base));
}

#[test]
fn pull_ff_false_merges_even_when_a_fast_forward_is_possible() {
    let t = setup();
    t.h.world.tracked();
    t.advance_remote();
    t.h.world.set_config("pull.ff", "false");
    let r = value(t.pull()).value;
    assert_eq!(r.status, PullStatus::Merged);
    assert!(matches!(
        &t.ports.calls()[0],
        IntegrationCall::Merge {
            ff: FastForwardMode::No,
            ..
        }
    ));
}

#[test]
fn rebases_with_autostash_when_pull_rebase_true_and_rebase_merges_for_merges() {
    let t = setup();
    t.h.world.tracked();
    t.advance_remote();
    t.local_commit();
    t.h.world.set_config("pull.rebase", "true");
    let r = value(t.pull()).value;
    assert_eq!(r.status, PullStatus::Rebased);
    assert_eq!(r.strategy, PullStrategyKind::Rebase);
    assert_eq!(
        t.ports.calls()[0],
        IntegrationCall::Rebase {
            upstream: "refs/remotes/origin/main".to_owned(),
            autostash: Some(true),
            rebase_merges: RebaseMerges::Off,
        }
    );
    value(block(t.h.undo()));
    t.h.world.set_config("branch.main.rebase", "merges");
    value(t.pull_with(PullRequest {
        mode: None,
        autostash: Some(false),
    }));
    assert_eq!(
        t.ports.calls()[1],
        IntegrationCall::Rebase {
            upstream: "refs/remotes/origin/main".to_owned(),
            autostash: Some(false),
            rebase_merges: RebaseMerges::On,
        }
    );
}

#[test]
fn rebase_mode_fast_forwards_without_the_rebase_port_when_possible() {
    let t = setup();
    t.h.world.tracked();
    let next = t.advance_remote();
    let r = value(t.pull_with(PullRequest {
        mode: Some(PullMode::Rebase),
        autostash: None,
    }));
    assert_eq!(r.value.status, PullStatus::FastForward);
    assert_eq!(t.head(), Some(next));
    assert!(t.ports.calls().is_empty());
}

#[test]
fn reports_conflicts_operation_stays_in_progress_and_the_autostash_outcome() {
    let t = setup();
    t.h.world.tracked();
    t.advance_remote();
    let mine = t.local_commit();
    t.ports.script(Scripted::Stopped {
        conflicts: 2,
        head: Some(mine.clone()),
    });
    let r = value(t.pull()).value;
    assert_eq!(r.status, PullStatus::Conflicts);
    assert_eq!(r.conflicts, 2);
    assert_eq!(r.after, mine);
    t.ports.script(Scripted::Completed {
        head: Some(mine),
        autostash: Some(AutostashOutcome::Conflicted),
    });
    t.h.world.set_config("pull.rebase", "true");
    // The conflicted merge "was aborted" by the user: HEAD is back where it was.
    let r2 = value(t.pull()).value;
    assert_eq!(r2.status, PullStatus::Rebased);
    assert_eq!(r2.autostash, Some(AutostashOutcome::Conflicted));
}

#[test]
fn maps_fast_forward_and_up_to_date_answers_of_the_merge_port() {
    let t = setup();
    t.h.world.tracked();
    t.advance_remote();
    t.local_commit();
    t.ports.script(Scripted::UpToDate);
    assert_eq!(value(t.pull()).value.status, PullStatus::UpToDate);
    t.ports.script(Scripted::FastForward);
    assert_eq!(value(t.pull()).value.status, PullStatus::FastForward);
}

#[test]
fn returns_the_integration_error() {
    let t = setup();
    t.h.world.tracked();
    t.advance_remote();
    t.local_commit();
    t.ports.script(Scripted::Error(AppError::new(
        ErrorCode::WouldOverwrite,
        Message::new("w", "w"),
    )));
    assert_eq!(code_of(t.pull()), ErrorCode::WouldOverwrite);
    t.h.world.set_config("pull.rebase", "true");
    t.ports.script(Scripted::Error(AppError::new(
        ErrorCode::UnstagedChanges,
        Message::new("u", "u"),
    )));
    assert_eq!(code_of(t.pull()), ErrorCode::UnstagedChanges);
}

#[test]
fn answers_unsupported_for_diverged_histories_when_no_merge_or_rebase_port_exists() {
    let h = block(world_harness(RemoteWorld::new()));
    let s = services_of(&h, ServicesOptions::default());
    h.world.tracked();
    let tip = h.world.remote_ref("origin", "refs/heads/main").unwrap();
    let theirs = h.world.child(&tip);
    h.world.set_remote_ref("origin", "refs/heads/main", &theirs);
    h.world.local().commit_files(&[("l.txt", "l\n")], "c");
    let pull = || {
        block(
            s.pull
                .pull(&h.session, &PullRequest::default(), &RunOptions::default()),
        )
    };
    let merged = pull();
    assert_eq!(detail(&merged, "kind").as_deref(), Some("merge"));
    assert_eq!(code_of(merged), ErrorCode::Unsupported);
    h.world.set_config("pull.rebase", "true");
    let rebased = pull();
    assert_eq!(detail(&rebased, "kind").as_deref(), Some("rebase"));
    s.dispose();
    block(h.dispose());
}

#[test]
fn pulls_from_a_local_upstream_without_fetching() {
    let t = setup();
    let local = t.h.world.local();
    let base = local.commit_files(&[("a.txt", "a\n")], "c");
    let next = t.h.world.commit(&[base], &[("a.txt", "b\n")], "c");
    local.set_ref("refs/heads/dev", &next);
    t.h.world
        .set_upstream("refs/heads/main", ".", "refs/heads/dev");
    let r = value(t.pull()).value;
    assert_eq!(r.status, PullStatus::FastForward);
    assert_eq!(r.upstream, "refs/heads/dev");
    assert!(r.fetched.is_empty());
    assert!(t.h.world.calls_of("fetch").is_empty());
}

#[test]
fn refuses_a_detached_head_a_branch_without_upstream_and_an_unborn_branch() {
    let t = setup();
    assert_eq!(code_of(t.pull()), ErrorCode::PreconditionFailed); // unborn
    let base = t.h.world.local().commit_files(&[("a.txt", "a\n")], "c");
    let r = t.pull();
    assert_eq!(detail(&r, "reason").as_deref(), Some("noUpstream"));
    assert_eq!(code_of(r), ErrorCode::PreconditionFailed);
    t.h.world.local().set_head(FakeHead::Detached(base));
    assert_eq!(code_of(t.pull()), ErrorCode::DetachedHead);
}

#[test]
fn reports_an_upstream_that_vanished_from_the_remote_not_found_upstream_gone() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.update_remote("origin", |r| r.refs.clear());
    t.h.world.set_config("fetch.prune", "true");
    let r = t.pull();
    assert_eq!(detail(&r, "reason").as_deref(), Some("upstreamGone"));
    assert_eq!(code_of(r), ErrorCode::NotFound);
}

#[test]
fn refuses_invalid_pull_configuration_invalid_argument() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.set_config("pull.ff", "sometimes");
    assert_eq!(code_of(t.pull()), ErrorCode::InvalidArgument);
}

#[test]
fn returns_fetch_and_engine_failures() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.fail_next("fetch", ErrorCode::AuthFailed);
    assert_eq!(code_of(t.pull()), ErrorCode::AuthFailed);
    t.h.world.fail_next("config.get", ErrorCode::Io);
    assert_eq!(code_of(t.pull()), ErrorCode::Io);
    t.advance_remote();
    t.h.world.fail_next("log.isAncestor", ErrorCode::Io);
    assert_eq!(code_of(t.pull()), ErrorCode::Io);
    t.h.world.local().fail_next("log.revParse", ErrorCode::Io);
    assert_eq!(code_of(t.pull()), ErrorCode::Io);
}

#[test]
fn is_cancellable_while_fetching_kill_class_cancelled_nothing_journaled() {
    let t = setup();
    t.h.world.tracked();
    t.advance_remote();
    let hold = t.h.world.hold();
    let cancel = CancellationToken::new();
    let o = RunOptions::from(CallOptions::with_cancel(cancel.clone()));
    let req = PullRequest::default();
    let (r, ()) = block(zip(t.s.pull.pull(&t.h.session, &req, &o), async {
        settle(20).await;
        cancel.cancel();
    }));
    assert_eq!(code_of(r), ErrorCode::Cancelled);
    assert!(block(t.h.entries()).is_empty());
    drop(hold);
}

#[test]
fn undo_refuses_when_head_moved_since_the_pull_undo_conflict_and_leaves_everything() {
    let t = setup();
    t.h.world.tracked();
    let next = t.advance_remote();
    value(t.pull());
    let later = t.h.world.local().commit_files(&[("later.txt", "x\n")], "c");
    assert_eq!(code_of(block(t.h.undo())), ErrorCode::UndoConflict);
    assert_eq!(t.head(), Some(later));
    assert_eq!(t.tracking(), Some(next));
}

#[test]
fn undo_puts_head_back_on_the_pulled_commit_when_the_fetched_refs_cannot_be_restored() {
    let t = setup();
    t.h.world.tracked();
    let next = t.advance_remote();
    value(t.pull());
    let elsewhere = t.h.world.child(&next);
    t.h.world
        .local()
        .set_ref("refs/remotes/origin/main", &elsewhere);
    assert_eq!(code_of(block(t.h.undo())), ErrorCode::UndoConflict);
    assert_eq!(t.head(), Some(next));
}

#[test]
fn undo_of_a_conflicted_pull_after_the_user_aborted_restores_only_the_fetched_refs() {
    let t = setup();
    let base = t.h.world.tracked();
    t.advance_remote();
    let mine = t.local_commit();
    t.ports.script(Scripted::Stopped {
        conflicts: 1,
        head: Some(mine.clone()),
    });
    value(t.pull());
    value(block(t.h.undo()));
    assert_eq!(t.head(), Some(mine));
    assert_eq!(t.tracking(), Some(base));
    value(block(t.h.redo()));
}

#[test]
fn undo_of_a_conflicted_pull_refuses_once_head_moved_the_user_concluded_the_merge() {
    let t = setup();
    t.h.world.tracked();
    t.advance_remote();
    let mine = t.local_commit();
    t.ports.script(Scripted::Stopped {
        conflicts: 1,
        head: Some(mine),
    });
    value(t.pull());
    t.h.world
        .local()
        .commit_files(&[("resolved.txt", "r\n")], "c");
    assert_eq!(code_of(block(t.h.undo())), ErrorCode::UndoConflict);
}

#[test]
fn undo_accepts_a_head_already_back_at_the_start_only_the_refs_move() {
    let t = setup();
    let base = t.h.world.tracked();
    t.advance_remote();
    value(t.pull());
    t.h.world.local().set_ref("refs/heads/main", &base);
    value(block(t.h.undo()));
    assert_eq!(t.tracking(), Some(base));
}

#[test]
fn redo_refuses_when_head_is_not_where_the_pull_started_and_rolls_back_refs_on_reset_failure() {
    let t = setup();
    let base = t.h.world.tracked();
    let next = t.advance_remote();
    value(t.pull());
    value(block(t.h.undo()));
    t.h.world
        .local()
        .fail_next("reset.reset", ErrorCode::WouldOverwrite);
    assert_eq!(code_of(block(t.h.redo())), ErrorCode::WouldOverwrite);
    assert_eq!(t.tracking(), Some(base.clone()));
    let moved = t.h.world.child(&base);
    t.h.world.local().set_ref("refs/heads/main", &moved);
    assert_eq!(code_of(block(t.h.redo())), ErrorCode::UndoConflict);
    assert_ne!(next, base);
}

#[test]
fn undo_reports_a_failing_reset() {
    let t = setup();
    t.h.world.tracked();
    t.advance_remote();
    value(t.pull());
    t.h.world
        .local()
        .fail_next("reset.reset", ErrorCode::WouldOverwrite);
    assert_eq!(code_of(block(t.h.undo())), ErrorCode::WouldOverwrite);
}

#[test]
fn the_pull_handler_is_a_kill_cancellable_undoable_network_command() {
    let t = setup();
    let d =
        t.h.registry
            .list()
            .into_iter()
            .find(|d| d.command_type == "pull")
            .unwrap();
    assert_eq!(
        serde_json::to_value(d).unwrap(),
        json!({ "type": "pull", "kind": "network", "undoable": true, "cancellable": "kill" })
    );
}
