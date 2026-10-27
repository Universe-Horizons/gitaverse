//! Port of `remote/push.test.ts`: `PushService` and the push handlers over the unit-test
//! world, and `with_lease_suggestion` / `tracking_ref_of`.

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
use gitaverse_app_commands::{CommandResult, RecordedMessage, RunOptions};
use gitaverse_app_remote::{
    DeleteRemoteRefsRequest, PushForce, PushOutcome, PushParams, PushRefsOutcome, PushRequest,
    PushTagsRequest, PushUpstream, RemoteServices, TagSelection, tracking_ref_of,
    with_lease_suggestion,
};
use gitaverse_application_testing::commands::FakeHead;
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, DetailValue, ErrorCode, Message, Result,
};
use gitaverse_ports::{ForceWithLease, Lease, LeaseExpect, PushOptions, PushRefStatus};
use serde_json::json;
use support::world::{RemoteWorld, ServicesOptions, WorldHarness, services_of, world_harness};
use support::{block, code_of, settle, value};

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

impl T {
    fn push(&self, req: PushRequest) -> Result<CommandResult<PushOutcome>> {
        block(
            self.s
                .push
                .push(&self.h.session, &req, &RunOptions::default()),
        )
    }

    fn resolve(&self, req: PushRequest) -> Result<PushParams> {
        block(
            self.s
                .push
                .resolve(&self.h.session, &req, &CallOptions::default()),
        )
    }

    fn push_tags(&self, req: PushTagsRequest) -> Result<CommandResult<PushRefsOutcome>> {
        block(
            self.s
                .push
                .push_tags(&self.h.session, &req, &RunOptions::default()),
        )
    }

    fn delete(&self, req: DeleteRemoteRefsRequest) -> Result<CommandResult<PushRefsOutcome>> {
        block(
            self.s
                .push
                .delete_remote_refs(&self.h.session, &req, &RunOptions::default()),
        )
    }

    fn last_push(&self) -> PushOptions {
        self.h.world.last_push().unwrap()
    }
}

fn to(remote: &str, branch: &str) -> PushUpstream {
    PushUpstream::To {
        remote: remote.to_owned(),
        branch: branch.to_owned(),
    }
}

fn detail_str(e: &AppError, key: &str) -> Option<String> {
    e.details()
        .get(key)
        .and_then(DetailValue::as_str)
        .map(str::to_owned)
}

fn spec(s: &str) -> Vec<String> {
    vec![s.to_owned()]
}

#[test]
fn pushes_the_current_branch_to_its_upstream_not_undoable() {
    let t = setup();
    t.h.world.tracked();
    let mine = t.h.world.local().commit_files(&[("b.txt", "b\n")], "c");
    let r = value(t.push(PushRequest::default()));
    assert_eq!(r.value.remote, "origin");
    assert_eq!(r.value.branch, "refs/heads/main");
    assert_eq!(r.value.remote_branch, "refs/heads/main");
    assert!(!r.value.forced);
    assert!(!r.value.upstream_set);
    assert_eq!(r.value.updates[0].status, PushRefStatus::FastForward);
    assert_eq!(
        t.last_push(),
        PushOptions {
            remote: "origin".to_owned(),
            refspecs: spec("refs/heads/main:refs/heads/main"),
            ..PushOptions::default()
        }
    );
    assert_eq!(
        t.h.world.remote_ref("origin", "refs/heads/main"),
        Some(mine)
    );
    assert!(r.journal_entry_id.is_none());
    assert!(block(t.h.entries()).is_empty());
}

#[test]
fn pushes_to_the_upstream_branch_name_from_branch_name_merge() {
    let t = setup();
    t.h.world.tracked();
    t.h.world
        .set_upstream("refs/heads/main", "origin", "refs/heads/trunk");
    t.h.world
        .set_config("branch.main.merge", "refs/heads/trunk");
    value(t.push(PushRequest {
        follow_tags: true,
        no_verify: true,
        ..PushRequest::default()
    }));
    assert_eq!(
        t.last_push(),
        PushOptions {
            remote: "origin".to_owned(),
            refspecs: spec("refs/heads/main:refs/heads/trunk"),
            follow_tags: true,
            no_verify: true,
            ..PushOptions::default()
        }
    );
}

#[test]
fn upstream_prompt_flow_no_upstream_no_upstream_with_suggestions_then_set_upstream() {
    let t = setup();
    t.h.world.local().commit_files(&[("a.txt", "a\n")], "c");
    let e = t.push(PushRequest::default()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&e, "reason").as_deref(), Some("noUpstream"));
    assert_eq!(detail_str(&e, "branch").as_deref(), Some("main"));
    assert_eq!(detail_str(&e, "suggestedRemote").as_deref(), Some("origin"));
    assert_eq!(detail_str(&e, "suggestedBranch").as_deref(), Some("main"));
    assert_eq!(
        e.details().get("remotes"),
        Some(&DetailValue::from(vec!["origin"]))
    );
    assert!(t.h.world.calls_of("push").is_empty());

    let pushed = value(t.push(PushRequest {
        set_upstream: to("origin", "feature/x"),
        ..PushRequest::default()
    }));
    assert_eq!(pushed.value.remote_branch, "refs/heads/feature/x");
    assert!(pushed.value.upstream_set);
    let last = t.last_push();
    assert!(last.set_upstream);
    assert_eq!(last.refspecs, spec("refs/heads/main:refs/heads/feature/x"));
    let up = t.h.world.upstream("refs/heads/main").unwrap();
    assert_eq!(up.remote, "origin");
    assert_eq!(up.merge, "refs/heads/feature/x");
}

#[test]
fn set_upstream_true_uses_the_default_remote_and_the_same_branch_name() {
    let t = setup();
    t.h.world.local().commit_files(&[("a.txt", "a\n")], "c");
    value(t.push(PushRequest {
        set_upstream: PushUpstream::Default,
        ..PushRequest::default()
    }));
    let last = t.last_push();
    assert_eq!(last.remote, "origin");
    assert_eq!(last.refspecs, spec("refs/heads/main:refs/heads/main"));
    assert!(last.set_upstream);
}

#[test]
fn chooses_branch_push_remote_then_remote_push_default_then_the_only_remote_then_origin() {
    let t = setup();
    t.h.world.local().commit_files(&[("a.txt", "a\n")], "c");
    t.h.world.add_remote("fork", None);
    t.h.world.add_remote("mirror", None);
    let default = || PushRequest {
        set_upstream: PushUpstream::Default,
        ..PushRequest::default()
    };
    assert_eq!(value(t.resolve(default())).remote, "origin");
    t.h.world.set_config("remote.pushDefault", "mirror");
    assert_eq!(value(t.resolve(default())).remote, "mirror");
    t.h.world.set_config("branch.main.pushRemote", "fork");
    assert_eq!(value(t.resolve(default())).remote, "fork");
}

#[test]
fn suggests_nothing_when_several_remotes_exist_and_none_is_a_default() {
    let t = setup();
    t.h.world.clear_remotes();
    t.h.world.add_remote("a", None);
    t.h.world.add_remote("b", None);
    t.h.world.local().commit_files(&[("a.txt", "a\n")], "c");
    let e = t.push(PushRequest::default()).unwrap_err();
    assert_eq!(detail_str(&e, "suggestedRemote").as_deref(), Some(""));
    assert_eq!(
        e.details().get("remotes"),
        Some(&DetailValue::from(vec!["a", "b"]))
    );
    let default = || PushRequest {
        set_upstream: PushUpstream::Default,
        ..PushRequest::default()
    };
    assert_eq!(code_of(t.push(default())), ErrorCode::NotFound);
    t.h.world.clear_remotes();
    t.h.world.add_remote("solo", None);
    assert_eq!(value(t.resolve(default())).remote, "solo");
}

#[test]
fn refuses_invalid_set_upstream_targets() {
    let t = setup();
    t.h.world.local().commit_files(&[("a.txt", "a\n")], "c");
    for (target, code) in [
        (to("bad name", "x"), ErrorCode::InvalidArgument),
        (to("origin", "a..b"), ErrorCode::InvalidArgument),
        (to("nope", "x"), ErrorCode::NotFound),
    ] {
        assert_eq!(
            code_of(t.push(PushRequest {
                set_upstream: target,
                ..PushRequest::default()
            })),
            code
        );
    }
}

#[test]
fn pushes_another_branch_by_name_drag_and_drop() {
    let t = setup();
    let base = t.h.world.tracked();
    t.h.world.local().set_ref("refs/heads/topic", &base);
    t.h.world
        .set_upstream("refs/heads/topic", "origin", "refs/heads/topic");
    let by_name = |b: &str| PushRequest {
        branch: Some(b.to_owned()),
        ..PushRequest::default()
    };
    value(t.push(by_name("topic")));
    assert_eq!(
        t.last_push().refspecs,
        spec("refs/heads/topic:refs/heads/topic")
    );
    assert_eq!(code_of(t.push(by_name("missing"))), ErrorCode::NotFound);
    assert_eq!(
        code_of(t.push(by_name("bad..name"))),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn maps_a_non_fast_forward_rejection_to_the_force_with_lease_suggestion() {
    let t = setup();
    let base = t.h.world.tracked();
    let theirs = t.h.world.child(&base);
    t.h.world
        .set_remote_ref("origin", "refs/heads/main", &theirs);
    t.h.world.local().commit_files(&[("mine.txt", "m\n")], "c");
    let e = t.push(PushRequest::default()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NonFastForward);
    assert_eq!(e.message().key, "remote.push.nonFastForward");
    assert_eq!(
        detail_str(&e, "suggestion").as_deref(),
        Some("forceWithLease")
    );
    assert_eq!(detail_str(&e, "remote").as_deref(), Some("origin"));
    assert_eq!(detail_str(&e, "branch").as_deref(), Some("refs/heads/main"));
    assert_eq!(
        detail_str(&e, "remoteBranch").as_deref(),
        Some("refs/heads/main")
    );
    assert_eq!(detail_str(&e, "expect").as_deref(), Some(base.as_str()));
}

#[test]
fn force_pushes_with_an_explicit_lease_on_the_tracking_value_or_the_value_the_user_saw() {
    let t = setup();
    let base = t.h.world.tracked();
    let theirs = t.h.world.child(&base);
    t.h.world
        .set_remote_ref("origin", "refs/heads/main", &theirs);
    let mine = t.h.world.local().commit_files(&[("mine.txt", "m\n")], "c");
    // The tracking ref still says `base`: the remote moved, so the lease fails.
    let stale = t
        .push(PushRequest {
            force: PushForce::Lease,
            ..PushRequest::default()
        })
        .unwrap_err();
    assert_eq!(stale.code(), ErrorCode::StaleInfo);
    assert_eq!(detail_str(&stale, "suggestion").as_deref(), Some("fetch"));
    assert_eq!(
        t.last_push().force_with_lease,
        ForceWithLease::Leases(vec![Lease {
            ref_name: "refs/heads/main".to_owned(),
            expect: LeaseExpect::Oid(base),
        }])
    );
    // After reviewing what is on the remote, the user forces with the value they saw.
    let r = value(t.push(PushRequest {
        force: PushForce::Lease,
        expect: LeaseExpect::Oid(theirs),
        ..PushRequest::default()
    }));
    assert!(r.value.forced);
    assert_eq!(
        t.h.world.remote_ref("origin", "refs/heads/main"),
        Some(mine)
    );
}

#[test]
fn a_lease_with_no_tracking_ref_requires_the_remote_branch_to_be_absent() {
    let t = setup();
    t.h.world.local().commit_files(&[("a.txt", "a\n")], "c");
    value(t.push(PushRequest {
        force: PushForce::Lease,
        set_upstream: to("origin", "new"),
        ..PushRequest::default()
    }));
    assert_eq!(
        t.last_push().force_with_lease,
        ForceWithLease::Leases(vec![Lease {
            ref_name: "refs/heads/new".to_owned(),
            expect: LeaseExpect::Absent,
        }])
    );
    // TS `expect: 'not-an-oid'`: the typed request cannot hold it; the command's validation
    // refuses it.
    t.h.world.tracked();
    let mut params = serde_json::to_value(value(t.resolve(PushRequest {
        force: PushForce::Lease,
        ..PushRequest::default()
    })))
    .unwrap();
    params["expect"] = json!("not-an-oid");
    assert_eq!(
        code_of(block(t.h.run("push", params))),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn passes_other_errors_through_unchanged() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.fail_next("push", ErrorCode::HookRejected);
    assert_eq!(
        code_of(t.push(PushRequest::default())),
        ErrorCode::HookRejected
    );
    t.h.world.fail_next("push", ErrorCode::AuthFailed);
    assert_eq!(
        code_of(t.push(PushRequest::default())),
        ErrorCode::AuthFailed
    );
}

#[test]
fn refuses_detached_head_and_unborn_branches() {
    let t = setup();
    assert_eq!(
        code_of(t.push(PushRequest::default())),
        ErrorCode::PreconditionFailed
    );
    let c = t.h.world.local().commit_files(&[("a.txt", "a\n")], "c");
    t.h.world.local().set_head(FakeHead::Detached(c));
    assert_eq!(
        code_of(t.push(PushRequest::default())),
        ErrorCode::DetachedHead
    );
}

#[test]
fn is_cancellable_while_transferring_kill_class() {
    let t = setup();
    t.h.world.tracked();
    let hold = t.h.world.hold();
    let cancel = CancellationToken::new();
    let o = RunOptions::from(CallOptions::with_cancel(cancel.clone()));
    let req = PushRequest::default();
    let (r, ()) = block(zip(t.s.push.push(&t.h.session, &req, &o), async {
        settle(20).await;
        cancel.cancel();
    }));
    assert_eq!(code_of(r), ErrorCode::Cancelled);
    drop(hold);
}

#[test]
fn the_push_handler_refuses_a_branch_deleted_before_it_ran() {
    let t = setup();
    t.h.world.tracked();
    let params = value(t.resolve(PushRequest::default()));
    t.h.world.local().delete_ref("refs/heads/main");
    assert_eq!(
        code_of(block(
            t.h.run("push", serde_json::to_value(params).unwrap())
        )),
        ErrorCode::NotFound
    );
}

// --- PushService.pushTags / deleteRemoteRefs -------------------------------------------------------

#[test]
fn pushes_all_tags_or_selected_tags() {
    let t = setup();
    let base = t.h.world.tracked();
    t.h.world.local().set_ref("refs/tags/v1", &base);
    let all = value(t.push_tags(PushTagsRequest {
        remote: None,
        tags: TagSelection::All,
    }));
    assert_eq!(
        all.value
            .updates
            .iter()
            .map(|u| u.dst.as_str())
            .collect::<Vec<_>>(),
        ["refs/tags/v1"]
    );
    assert_eq!(
        t.last_push(),
        PushOptions {
            remote: "origin".to_owned(),
            tags: true,
            ..PushOptions::default()
        }
    );
    t.h.world.local().set_ref("refs/tags/v2", &base);
    value(t.push_tags(PushTagsRequest {
        remote: Some("origin".to_owned()),
        tags: TagSelection::Refs(vec!["v1".to_owned(), "refs/tags/v2".to_owned()]),
    }));
    assert_eq!(
        t.last_push().refspecs,
        ["refs/tags/v1:refs/tags/v1", "refs/tags/v2:refs/tags/v2"]
    );
}

#[test]
fn refuses_invalid_tag_pushes() {
    let t = setup();
    assert_eq!(
        code_of(t.push_tags(PushTagsRequest {
            remote: Some("bad name".to_owned()),
            tags: TagSelection::All,
        })),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(t.push_tags(PushTagsRequest {
            remote: None,
            tags: TagSelection::Refs(Vec::new()),
        })),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(t.push_tags(PushTagsRequest {
            remote: None,
            tags: TagSelection::Refs(vec!["a..b".to_owned()]),
        })),
        ErrorCode::InvalidArgument
    );
    t.h.world.clear_remotes();
    assert_eq!(
        code_of(t.push_tags(PushTagsRequest {
            remote: None,
            tags: TagSelection::All,
        })),
        ErrorCode::NotFound
    );
}

#[test]
fn deletes_remote_branches_and_tags_and_git_drops_the_tracking_ref() {
    let t = setup();
    let base = t.h.world.tracked();
    t.h.world.set_remote_ref("origin", "refs/heads/old", &base);
    t.h.world.set_remote_ref("origin", "refs/tags/v0", &base);
    t.h.world.local().set_ref("refs/remotes/origin/old", &base);
    let r = value(t.delete(DeleteRemoteRefsRequest {
        remote: "origin".to_owned(),
        branches: vec!["old".to_owned()],
        tags: vec!["v0".to_owned()],
    }));
    assert_eq!(
        r.value.updates.iter().map(|u| u.status).collect::<Vec<_>>(),
        [PushRefStatus::Deleted, PushRefStatus::Deleted]
    );
    assert_eq!(
        t.last_push(),
        PushOptions {
            remote: "origin".to_owned(),
            refspecs: vec!["refs/heads/old".to_owned(), "refs/tags/v0".to_owned()],
            delete: true,
            ..PushOptions::default()
        }
    );
    assert!(!t.h.world.local().has_ref("refs/remotes/origin/old"));
}

#[test]
fn refuses_an_empty_or_invalid_deletion() {
    let t = setup();
    let req = |branches: &[&str]| DeleteRemoteRefsRequest {
        remote: "origin".to_owned(),
        branches: branches.iter().map(|b| (*b).to_owned()).collect(),
        tags: Vec::new(),
    };
    assert_eq!(code_of(t.delete(req(&[]))), ErrorCode::InvalidArgument);
    assert_eq!(code_of(t.delete(req(&["a b"]))), ErrorCode::InvalidArgument);
    t.h.world.fail_next("push", ErrorCode::Io);
    assert_eq!(code_of(t.delete(req(&["x"]))), ErrorCode::Io);
    t.h.world.fail_next("push", ErrorCode::Io);
    assert_eq!(
        code_of(t.push_tags(PushTagsRequest {
            remote: None,
            tags: TagSelection::All,
        })),
        ErrorCode::Io
    );
}

#[test]
fn describes_the_push_commands() {
    let t = setup();
    let prepare = |command: &str, params: serde_json::Value| {
        t.h.registry
            .get(command)
            .unwrap()
            .prepare(&params)
            .ok()
            .unwrap()
    };
    let all = prepare("push.tags", json!({ "remote": "o", "tags": "all" }));
    assert_eq!(all.describe().key, "remote.cmd.pushAllTags");
    let some = prepare(
        "push.tags",
        json!({ "remote": "o", "tags": ["refs/tags/a"] }),
    );
    assert_eq!(
        RecordedMessage::from(some.describe()).params.unwrap()["count"],
        1
    );
    let push = prepare(
        "push",
        json!({ "remote": "o", "branch": "refs/heads/a", "remoteBranch": "refs/heads/a", "force": "lease" }),
    );
    assert_eq!(push.describe().key, "remote.cmd.forcePush");
    let upstream = prepare(
        "push",
        json!({ "remote": "o", "branch": "refs/heads/a", "remoteBranch": "refs/heads/a", "setUpstream": true }),
    );
    assert_eq!(upstream.touches(), [ChangeArea::Refs, ChangeArea::Config]);
    let delete = prepare(
        "push.delete",
        json!({ "remote": "o", "refs": ["refs/heads/a"] }),
    );
    assert_eq!(
        RecordedMessage::from(delete.describe()).params.unwrap()["refs"],
        "refs/heads/a"
    );
}

// --- withLeaseSuggestion -----------------------------------------------------------------------------

fn p(force: PushForce) -> PushParams {
    PushParams {
        remote: "o".to_owned(),
        branch: "refs/heads/a".to_owned(),
        remote_branch: "refs/heads/a".to_owned(),
        force,
        expect: LeaseExpect::TrackingRef,
        set_upstream: false,
        follow_tags: false,
        no_verify: false,
    }
}

fn make(code: ErrorCode, updates: Option<DetailValue>) -> AppError {
    let e = AppError::new(code, Message::new("k", "f"));
    match updates {
        Some(u) => e.with_detail("updates", u),
        None => e,
    }
}

fn update(status: &str, rejection: Option<&str>) -> DetailValue {
    let mut m = std::collections::BTreeMap::new();
    m.insert("src".to_owned(), DetailValue::from("a"));
    m.insert("dst".to_owned(), DetailValue::from("b"));
    m.insert("status".to_owned(), DetailValue::from(status));
    m.insert("summary".to_owned(), DetailValue::from(""));
    if let Some(r) = rejection {
        m.insert("rejection".to_owned(), DetailValue::from(r));
    }
    DetailValue::Map(m)
}

#[test]
fn recognises_per_ref_rejections_behind_a_generic_error() {
    let e = with_lease_suggestion(
        make(
            ErrorCode::GitFailed,
            Some(DetailValue::List(vec![update(
                "rejected",
                Some("nonFastForward"),
            )])),
        ),
        &p(PushForce::No),
        None,
    );
    assert_eq!(e.code(), ErrorCode::NonFastForward);
    assert_eq!(detail_str(&e, "expect").as_deref(), Some(""));
}

#[test]
fn leaves_other_errors_alone_also_when_forcing() {
    let e = make(
        ErrorCode::GitFailed,
        Some(DetailValue::from("not-an-array")),
    );
    assert_eq!(with_lease_suggestion(e.clone(), &p(PushForce::No), None), e);
    let non_ff = make(ErrorCode::NonFastForward, None);
    assert_eq!(
        with_lease_suggestion(non_ff.clone(), &p(PushForce::Lease), None),
        non_ff
    );
    assert_eq!(
        with_lease_suggestion(
            make(
                ErrorCode::GitFailed,
                Some(DetailValue::List(vec![update("ok", None)]))
            ),
            &p(PushForce::No),
            None
        )
        .code(),
        ErrorCode::GitFailed
    );
}

#[test]
fn tracking_refs_follow_the_remote_branch_name() {
    assert_eq!(
        tracking_ref_of("origin", "refs/heads/feature/x"),
        "refs/remotes/origin/feature/x"
    );
}
