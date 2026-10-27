//! Port of `remote/handlers/handlers.test.ts`: edge cases of the remote handlers run directly
//! through the pipeline (stale parameters, engine failures at every step), and of the ref
//! replay used by fetch/pull undo.
//!
//! TS replaces engine methods to fail the n-th call (`Object.assign(h.world.engine.config, ...)`);
//! the world scripts the same failures (`fail_nth`, `fail_refs_list_if`).

#![allow(
    clippy::needless_pass_by_value,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: failures are assertions"
)]

mod support;

use gitaverse_app_commands::RunOptions;
use gitaverse_app_remote::remote_internal::{ReplayDirection, read_refs, replay_ref_changes};
use gitaverse_app_remote::{
    PullRequest, PushRequest, PushUpstream, RemoteAddRequest, RemoteServices,
};
use gitaverse_application_testing::commands::FakeHead;
use gitaverse_domain::Oid;
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{RefChange, RefChangeKind};
use serde_json::{Value, json};
use support::world::{RemoteWorld, ServicesOptions, WorldHarness, services_of, world_harness};
use support::{block, code_of, value};

struct T {
    h: WorldHarness,
    s: RemoteServices,
}

fn setup() -> T {
    block(async {
        let h = world_harness(RemoteWorld::new()).await;
        let s = services_of(&h, ServicesOptions::default());
        T { h, s }
    })
}

impl Drop for T {
    fn drop(&mut self) {
        self.s.dispose();
        block(self.h.dispose());
    }
}

fn ro() -> RunOptions {
    RunOptions::default()
}

impl T {
    fn run(&self, command: &str, params: Value) -> ErrorCode {
        code_of(block(self.h.run(command, params)))
    }

    fn advance_origin(&self) -> Oid {
        let tip = self
            .h
            .world
            .remote_ref("origin", "refs/heads/main")
            .unwrap();
        let next = self.h.world.child(&tip);
        self.h
            .world
            .set_remote_ref("origin", "refs/heads/main", &next);
        next
    }

    fn pull(&self) -> gitaverse_kernel::Result<()> {
        block(
            self.s
                .pull
                .pull(&self.h.session, &PullRequest::default(), &ro()),
        )
        .map(drop)
    }

    fn push(&self, req: PushRequest) -> ErrorCode {
        code_of(block(self.s.push.push(&self.h.session, &req, &ro())))
    }
}

fn pull_params() -> Value {
    json!({
        "mode": "auto",
        "autostash": true,
        "branch": "refs/heads/main",
        "remote": "origin",
        "upstream": "refs/remotes/origin/main",
    })
}

// --- pull handler with stale parameters ----------------------------------------------------------

#[test]
fn refuses_when_another_branch_is_checked_out_now_head_moved() {
    let t = setup();
    let base = t.h.world.tracked();
    t.h.world.local().set_ref("refs/heads/other", &base);
    t.h.world
        .local()
        .set_head(FakeHead::Branch("refs/heads/other".to_owned()));
    let e = block(t.h.run("pull", pull_params())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        e.details().get("reason").and_then(|v| v.as_str()),
        Some("headMoved")
    );
}

#[test]
fn refuses_a_detached_head_and_an_unborn_branch() {
    let t = setup();
    let base = t.h.world.tracked();
    t.h.world.local().set_head(FakeHead::Detached(base));
    assert_eq!(t.run("pull", pull_params()), ErrorCode::DetachedHead);
    t.h.world
        .local()
        .set_head(FakeHead::Branch("refs/heads/main".to_owned()));
    t.h.world.local().delete_ref("refs/heads/main");
    let e = block(t.h.run("pull", pull_params())).unwrap_err();
    assert_eq!(
        e.details().get("reason").and_then(|v| v.as_str()),
        Some("unbornBranch")
    );
}

#[test]
fn reports_head_read_failures() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.local().fail_next("discovery.head", ErrorCode::Io);
    assert_eq!(t.run("pull", pull_params()), ErrorCode::Io);
}

#[test]
fn reports_a_failure_of_each_configuration_read() {
    let t = setup();
    t.h.world.tracked();
    for fail_at in [2, 3] {
        t.h.world.fail_nth("config.get", fail_at, ErrorCode::Io);
        assert_eq!(
            t.run("pull", pull_params()),
            ErrorCode::Io,
            "read {fail_at}"
        );
    }
}

#[test]
fn reports_the_second_ancestry_check_failing() {
    let t = setup();
    t.h.world.tracked();
    t.advance_origin();
    t.h.world.fail_nth("log.isAncestor", 2, ErrorCode::Io);
    assert_eq!(t.run("pull", pull_params()), ErrorCode::Io);
}

#[test]
fn reports_a_failing_fast_forward_and_head_read_after_integrating() {
    let t = setup();
    t.h.world.tracked();
    t.advance_origin();
    t.h.world
        .local()
        .fail_next("reset.reset", ErrorCode::WouldOverwrite);
    assert_eq!(t.run("pull", pull_params()), ErrorCode::WouldOverwrite);
}

#[test]
fn undo_and_redo_report_head_read_failures() {
    let t = setup();
    t.h.world.tracked();
    t.advance_origin();
    value(t.pull());
    t.h.world.local().fail_next("discovery.head", ErrorCode::Io);
    assert!(block(t.h.undo()).is_err());
    value(block(t.h.undo()));
    t.h.world.local().fail_next("discovery.head", ErrorCode::Io);
    assert!(block(t.h.redo()).is_err());
    value(block(t.h.redo()));
}

#[test]
fn undo_rolls_head_forward_again_when_the_fetched_refs_fail_to_move_back() {
    let t = setup();
    t.h.world.tracked();
    let next = t.advance_origin();
    value(t.pull());
    t.h.world
        .local()
        .fail_next("refUpdate.update", ErrorCode::Io);
    assert_eq!(code_of(block(t.h.undo())), ErrorCode::Io);
    assert_eq!(t.h.world.local().head_oid(), Some(next));
}

// --- fetch record handler ----------------------------------------------------------------------------

#[test]
fn reports_ref_read_failures_in_preconditions_and_execute() {
    let t = setup();
    t.h.world.tracked();
    let oid_a = "a".repeat(40);
    t.h.world
        .local()
        .set_ref("refs/remotes/origin/x", &Oid::parse(&oid_a).unwrap());
    let params = json!({
        "remotes": ["origin"],
        "updates": [{ "ref": "refs/remotes/origin/x", "kind": "created", "from": null, "to": oid_a }],
    });
    t.h.world.local().fail_next("refs.list", ErrorCode::Io);
    assert_eq!(t.run("fetch", params.clone()), ErrorCode::Io);
    // Preconditions pass, the snapshot reads refs, then execute's read fails.
    t.h.world.fail_refs_list_if(|n, patterns| {
        n > 1 && patterns.first().map(String::as_str) == Some("refs/remotes/origin/x")
    });
    assert!(block(t.h.run("fetch", params)).is_err());
    t.h.world.clear_refs_list_hook();
}

// --- remote handlers report engine failures ----------------------------------------------------------

#[test]
fn remote_remove_every_read_before_removing() {
    let t = setup();
    t.h.world.tracked();
    let fails: [&dyn Fn(); 4] = [
        &|| t.h.world.fail_next("config.list", ErrorCode::Io),
        &|| t.h.world.fail_next("config.get", ErrorCode::Io),
        &|| t.h.world.local().fail_next("refs.list", ErrorCode::Io),
        &|| t.h.world.fail_next("remove", ErrorCode::Io),
    ];
    for fail in fails {
        fail();
        assert!(block(t.s.remotes.remove(&t.h.session, "origin", &ro())).is_err());
        assert!(t.h.world.has_remote("origin"));
    }
}

#[test]
fn remote_remove_the_branch_listing_failing() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.fail_refs_list_if(|_, patterns| {
        patterns.first().map(String::as_str) == Some("refs/heads/")
    });
    assert_eq!(
        code_of(block(t.s.remotes.remove(&t.h.session, "origin", &ro()))),
        ErrorCode::Io
    );
    t.h.world.clear_refs_list_hook();
}

#[test]
fn undo_and_redo_of_every_remote_command_report_a_failing_remote_listing() {
    let t = setup();
    let session = &t.h.session;
    let remotes = &t.s.remotes;
    let ops: [(&dyn Fn(), &str); 4] = [
        (
            &|| {
                let _ = block(remotes.add(
                    session,
                    &RemoteAddRequest {
                        name: "n".to_owned(),
                        url: "https://example.test/n.git".to_owned(),
                        no_tags: None,
                    },
                    &ro(),
                ));
            },
            "list",
        ),
        (
            &|| {
                let _ = block(remotes.remove(session, "origin", &ro()));
            },
            "list",
        ),
        (
            &|| {
                let _ = block(remotes.rename(session, "origin", "renamed", &ro()));
            },
            "list",
        ),
        (
            &|| {
                let _ = block(remotes.set_url(
                    session,
                    "origin",
                    "https://example.test/u.git",
                    false,
                    &ro(),
                ));
            },
            "config.list",
        ),
    ];
    for (op, failing) in ops {
        op();
        t.h.world.fail_next(failing, ErrorCode::Io);
        assert!(block(t.h.undo()).is_err(), "{failing}");
        value(block(t.h.undo()));
        t.h.world.fail_next(failing, ErrorCode::Io);
        assert!(block(t.h.redo()).is_err(), "{failing}");
        value(block(t.h.redo()));
        value(block(t.h.undo()));
    }
}

#[test]
fn preconditions_report_a_failing_remote_listing() {
    let t = setup();
    let session = &t.h.session;
    let remotes = &t.s.remotes;
    let ops: [&dyn Fn() -> ErrorCode; 3] = [
        &|| code_of(block(remotes.remove(session, "origin", &ro()))),
        &|| code_of(block(remotes.rename(session, "origin", "x", &ro()))),
        &|| {
            code_of(block(remotes.set_url(
                session,
                "origin",
                "https://example.test/u.git",
                false,
                &ro(),
            )))
        },
    ];
    for op in ops {
        t.h.world.fail_next("list", ErrorCode::Io);
        assert_eq!(op(), ErrorCode::Io);
    }
    t.h.world.fail_next("config.list", ErrorCode::Io);
    assert_eq!(
        code_of(block(remotes.set_url(
            session,
            "origin",
            "https://example.test/u.git",
            false,
            &ro(),
        ))),
        ErrorCode::Io
    );
}

#[test]
fn rename_failures_and_a_failing_listing_after_a_redo_are_reported() {
    let t = setup();
    value(block(t.s.remotes.rename(
        &t.h.session,
        "origin",
        "up",
        &ro(),
    )));
    value(block(t.h.undo()));
    t.h.world.fail_nth("list", 2, ErrorCode::Io);
    assert!(block(t.h.redo()).is_err());
}

#[test]
fn push_the_branch_listing_and_tracking_read_failing() {
    let t = setup();
    t.h.world.tracked();
    let params = serde_json::to_value(value(block(t.s.push.resolve(
        &t.h.session,
        &PushRequest::default(),
        &CallOptions::default(),
    ))))
    .unwrap();
    t.h.world.local().fail_next("refs.list", ErrorCode::Io);
    assert_eq!(t.run("push", params.clone()), ErrorCode::Io);
    t.h.world.fail_refs_list_if(|_, patterns| {
        patterns
            .first()
            .is_some_and(|p| p.starts_with("refs/remotes/"))
    });
    assert_eq!(t.run("push", params), ErrorCode::Io);
    t.h.world.clear_refs_list_hook();
}

#[test]
fn push_resolution_reports_failing_reads() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.fail_next("config.get", ErrorCode::Io);
    assert_eq!(t.push(PushRequest::default()), ErrorCode::Io);
    t.h.world.local().fail_next("discovery.head", ErrorCode::Io);
    assert_eq!(t.push(PushRequest::default()), ErrorCode::Io);
    t.h.world.local().fail_next("refs.list", ErrorCode::Io);
    assert_eq!(
        t.push(PushRequest {
            branch: Some("main".to_owned()),
            ..PushRequest::default()
        }),
        ErrorCode::Io
    );
    t.h.world.clear_upstreams();
    let default = || PushRequest {
        set_upstream: PushUpstream::Default,
        ..PushRequest::default()
    };
    t.h.world.fail_next("list", ErrorCode::Io);
    assert_eq!(t.push(default()), ErrorCode::Io);
    t.h.world.fail_next("list", ErrorCode::Io);
    assert_eq!(
        t.push(PushRequest {
            set_upstream: PushUpstream::To {
                remote: "origin".to_owned(),
                branch: "x".to_owned(),
            },
            ..PushRequest::default()
        }),
        ErrorCode::Io
    );
    t.h.world.fail_next("config.get", ErrorCode::Io);
    assert_eq!(t.push(default()), ErrorCode::Io);
    // pushRemote read succeeds, remote.pushDefault fails.
    t.h.world.fail_nth("config.get", 2, ErrorCode::Io);
    assert_eq!(t.push(default()), ErrorCode::Io);
    // The suggestion listing fails after the default remote was found.
    t.h.world.fail_nth("list", 2, ErrorCode::Io);
    assert_eq!(t.push(PushRequest::default()), ErrorCode::Io);
}

#[test]
fn pull_resolution_reports_failing_reads() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.local().fail_next("refs.list", ErrorCode::Io);
    assert_eq!(code_of(t.pull()), ErrorCode::Io);
}

// --- replayRefChanges ------------------------------------------------------------------------------

fn change(r: &str, kind: RefChangeKind, from: Option<&Oid>, to: Option<&Oid>) -> RefChange {
    RefChange {
        ref_name: r.to_owned(),
        kind,
        from: from.cloned(),
        to: to.cloned(),
    }
}

#[test]
fn skips_our_own_refs_and_does_nothing_for_an_empty_list() {
    let t = setup();
    let base = t.h.world.tracked();
    let ctx = t.h.context();
    value(block(replay_ref_changes(
        &ctx,
        &[change(
            "refs/gitaverse/undo",
            RefChangeKind::Created,
            None,
            Some(&base),
        )],
        ReplayDirection::Back,
        "test",
    )));
    value(block(replay_ref_changes(
        &ctx,
        &[],
        ReplayDirection::Forward,
        "test",
    )));
}

#[test]
fn refuses_an_invalid_ref_name_and_reports_a_failing_read() {
    let t = setup();
    let base = t.h.world.tracked();
    let ctx = t.h.context();
    assert_eq!(
        code_of(block(replay_ref_changes(
            &ctx,
            &[change("bad ref", RefChangeKind::Created, None, Some(&base))],
            ReplayDirection::Back,
            "test",
        ))),
        ErrorCode::InvalidArgument
    );
    t.h.world.local().fail_next("refs.list", ErrorCode::Io);
    assert_eq!(
        code_of(block(replay_ref_changes(
            &ctx,
            &[change(
                "refs/remotes/origin/main",
                RefChangeKind::Updated,
                Some(&base),
                Some(&base)
            )],
            ReplayDirection::Back,
            "test",
        ))),
        ErrorCode::Io
    );
}

#[test]
fn logs_a_failing_rollback() {
    let t = setup();
    let base = t.h.world.tracked();
    let next = t.h.world.child(&base);
    let local = t.h.world.local();
    local.set_ref("refs/remotes/origin/a", &next);
    local.set_ref("refs/remotes/origin/b", &next);
    let changes = [
        change(
            "refs/remotes/origin/b",
            RefChangeKind::Created,
            None,
            Some(&next),
        ),
        change(
            "refs/remotes/origin/a",
            RefChangeKind::Updated,
            Some(&base),
            Some(&next),
        ),
    ];
    // b is deleted, moving a back fails, and re-creating b (the rollback) fails too: logged.
    local.fail_next("refUpdate.update", ErrorCode::Io);
    local.fail_next("refUpdate.update", ErrorCode::Io);
    let ctx = t.h.context();
    assert_eq!(
        code_of(block(replay_ref_changes(
            &ctx,
            &changes,
            ReplayDirection::Back,
            "test"
        ))),
        ErrorCode::Io
    );
    assert!(
        t.h.errors_logged()
            .contains(&"ref replay rollback failed".to_owned())
    );
}

#[test]
fn reads_more_than_one_chunk_of_refs() {
    let t = setup();
    let base = t.h.world.tracked();
    let mut names = Vec::new();
    for i in 0..450 {
        let name = format!("refs/remotes/origin/b{i}");
        t.h.world.local().set_ref(&name, &base);
        names.push(name);
    }
    let refs = value(block(read_refs(
        t.h.session.engine.refs.as_ref(),
        &t.h.session.info,
        &names,
        &CallOptions::default(),
    )));
    assert_eq!(refs.len(), 450);
}
