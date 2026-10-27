//! The `rebase` and `cherryPick` handlers on the in-memory model: option mapping (plans become
//! todo items), preconditions and warnings, outcomes, and undo/redo including the conclusion
//! evidence (`ORIG_HEAD`, the pick count). Port of `handlers-rebase.test.ts`.

use std::sync::{Arc, Mutex};

use gitaverse_app_commands::{CommandHandler, RefsTouched};
use gitaverse_domain::{ChangeArea, HeadKind, Oid, RefName, RepositoryOperationState, Revspec};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    AutostashOutcome, CherryPickOptions, FixupMessage, RebaseCommitAction, RebaseCommitItem,
    RebaseMerges, RebaseRange as PortRange, RebaseStartOptions, RebaseTodoItem, SequenceOutcome,
    StopReason, StoppedOutcome,
};
use serde_json::json;

use crate::handlers::cherry_pick::CherryPickHandler;
use crate::handlers::common::RewriteHandlerDeps;
use crate::handlers::rebase::{RebaseHandler, todo_items};
use crate::ports::RewritePorts;
use crate::test_support::fake_repo::{FakeHead, Shared};
use crate::test_support::{FakeRepo, PortsBuilder, block, expect_err, expect_ok, fake_error, snap};
use crate::types::{
    CherryPickParams, CherryPickResult, PlanCommitEntry, PlanEntry, RebaseParams, RebaseRange,
    RewriteHead, RewriteOperation, RewriteOutcome, RewriteRefChange, RewriteStatus, RewriteTarget,
};

fn deps(ports: Option<RewritePorts>) -> RewriteHandlerDeps {
    RewriteHandlerDeps {
        ports: ports.map(Into::into),
        ..RewriteHandlerDeps::default()
    }
}

fn rebase_handler(ports: Option<RewritePorts>) -> RebaseHandler {
    RebaseHandler::new(deps(ports))
}

fn pick_handler(ports: Option<RewritePorts>) -> CherryPickHandler {
    CherryPickHandler { deps: deps(ports) }
}

fn a() -> String {
    "a".repeat(40)
}
fn b() -> String {
    "b".repeat(40)
}

fn oid(s: &str) -> Oid {
    Oid::parse(s).unwrap()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

/// main: base ← m1; topic (HEAD): base ← t1 ← t2.
fn topic() -> FakeRepo {
    let r = FakeRepo::new();
    r.commit("base", &[]);
    r.commit("m1", &["base"]);
    r.commit("t1", &["base"]);
    r.commit("t2", &["t1"]);
    r.set_ref("refs/heads/main", "m1");
    r.set_ref("refs/heads/topic", "t2");
    r.on_branch("topic", None);
    r
}

type Seen = Arc<Mutex<Vec<RebaseStartOptions>>>;

fn rebase_port(
    r: &FakeRepo,
    seen: &Seen,
    effect: impl Fn(&Shared) -> SequenceOutcome + Send + Sync + 'static,
) -> RewritePorts {
    let shared = Arc::clone(&r.shared);
    let seen = Arc::clone(seen);
    PortsBuilder::default()
        .start(move |o| {
            seen.lock().unwrap().push(o.clone());
            Ok(effect(&shared))
        })
        .build()
}

fn base() -> RebaseParams {
    RebaseParams::of_range(&RebaseRange::default())
}

fn upstream(u: &str) -> RebaseParams {
    RebaseParams {
        upstream: Some(u.to_owned()),
        ..base()
    }
}

fn pick(o: &str) -> PlanEntry {
    PlanEntry::Pick(PlanCommitEntry::new(o))
}

fn completed(o: &str) -> SequenceOutcome {
    SequenceOutcome::Completed {
        head: Some(oid(o)),
        autostash: None,
    }
}

// --- rebase handler: parameters ---

#[test]
fn validates_the_option_set() {
    let h = rebase_handler(None);
    let ok = |v: serde_json::Value| h.parse_params(&v).is_ok();
    assert_eq!(
        serde_json::to_value(h.parse_params(&json!({ "upstream": "main" })).unwrap()).unwrap(),
        json!({ "upstream": "main", "root": false, "rebaseMerges": false, "updateRefs": false })
    );
    assert!(!ok(json!({})));
    assert!(!ok(json!({ "root": true, "upstream": "main" })));
    assert!(!ok(json!({ "root": true, "to": "x" })));
    assert!(!ok(json!({ "from": "x" })));
    assert!(ok(json!({ "from": "x", "onto": "main" })));
    assert!(ok(json!({ "root": true })));
    assert!(!ok(json!({ "upstream": "main", "to": "-x" })));
    assert!(!ok(json!({ "upstream": "main", "plan": [] })));
    assert!(!ok(
        json!({ "upstream": "main", "plan": [{ "action": "pick", "oid": "xyz" }] })
    ));
    assert!(ok(
        json!({ "upstream": "main", "rebaseMerges": "rebase-cousins" })
    ));
}

#[test]
fn describes_touches_and_scopes_its_refs() {
    let h = rebase_handler(None);
    assert_eq!(
        h.describe(&upstream("main")).fallback,
        "Rebase HEAD onto main"
    );
    assert_eq!(
        h.describe(&RebaseParams {
            root: true,
            ..base()
        })
        .fallback,
        "Rebase HEAD onto root"
    );
    assert_eq!(
        h.describe(&RebaseParams {
            onto: Some("x".to_owned()),
            from: Some("y".to_owned()),
            to: Some("refs/heads/t".to_owned()),
            plan: Some(vec![]),
            ..base()
        })
        .fallback,
        "Interactive rebase of t onto x"
    );
    assert!(
        !h.touches(&RebaseParams {
            autostash: Some(false),
            ..upstream("m")
        })
        .contains(&ChangeArea::Stash)
    );
    assert!(h.touches(&upstream("m")).contains(&ChangeArea::Stash));
    assert_eq!(h.refs_touched(&upstream("m")), RefsTouched::Head);
    assert_eq!(
        h.refs_touched(&RebaseParams {
            update_refs: true,
            ..upstream("m")
        }),
        RefsTouched::All
    );
    assert_eq!(
        h.refs_touched(&RebaseParams {
            to: Some("t".to_owned()),
            ..upstream("m")
        }),
        RefsTouched::All
    );
    assert_eq!(h.discards_worktree(&upstream("m")), None);
}

#[test]
fn converts_plan_entries_into_todo_items() {
    let entries = vec![
        PlanEntry::Pick(PlanCommitEntry::new(a()).with_subject("s")),
        PlanEntry::Reword(PlanCommitEntry::new(b()).with_message("m")),
        PlanEntry::Fixup(PlanCommitEntry {
            fixup_message: Some(FixupMessage::Use),
            ..PlanCommitEntry::new(a())
        }),
        PlanEntry::Exec {
            command: "x".to_owned(),
        },
        PlanEntry::Break,
        PlanEntry::Label {
            label: "l".to_owned(),
        },
        PlanEntry::Reset {
            label: "l".to_owned(),
        },
        PlanEntry::Merge {
            heads: vec!["l".to_owned()],
            original: Some(a()),
            message: Some("mm".to_owned()),
        },
        PlanEntry::Merge {
            heads: vec!["l".to_owned()],
            original: None,
            message: None,
        },
        PlanEntry::UpdateRef {
            ref_name: "refs/heads/x".to_owned(),
        },
    ];
    assert_eq!(
        serde_json::to_value(expect_ok(todo_items(&entries))).unwrap(),
        serde_json::to_value(&entries).unwrap()
    );
    expect_err(todo_items(&[pick("zz")]), ErrorCode::InvalidArgument);
    expect_err(
        todo_items(&[PlanEntry::Merge {
            heads: vec!["l".to_owned()],
            original: Some("zz".to_owned()),
            message: None,
        }]),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        todo_items(&[PlanEntry::UpdateRef {
            ref_name: "refs/heads/a..b".to_owned(),
        }]),
        ErrorCode::InvalidArgument,
    );
}

// --- rebase handler: preconditions ---

#[test]
fn needs_a_worktree_and_a_born_head_validates_the_plan() {
    let h = rebase_handler(None);
    expect_err(
        block(h.preconditions(&FakeRepo::bare().ctx(), &upstream("m"))),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(h.preconditions(&FakeRepo::new().ctx(), &upstream("m"))),
        ErrorCode::PreconditionFailed,
    );
    let r = topic();
    let bad = block(h.preconditions(
        &r.ctx(),
        &RebaseParams {
            plan: Some(vec![PlanEntry::Squash(PlanCommitEntry::new(r.oid("t1")))]),
            ..upstream("main")
        },
    ));
    assert_eq!(
        expect_err(bad, ErrorCode::InvalidArgument).message().key,
        "rewrite.plan.squashFirst"
    );
    assert!(expect_ok(block(h.preconditions(&r.ctx(), &upstream("main")))).is_empty());
}

#[test]
fn warns_when_the_oldest_replayed_commits_are_published() {
    let r = topic();
    let h = rebase_handler(None);
    r.m()
        .remote_contains
        .insert(r.oid("t1"), vec!["refs/remotes/origin/topic".to_owned()]);
    let w = expect_ok(block(h.preconditions(&r.ctx(), &upstream("main"))));
    assert_eq!(
        w.iter().map(|x| x.code.as_str()).collect::<Vec<_>>(),
        ["rewrite.rewritesPublished"]
    );
    assert_eq!(
        w[0].details.as_ref().unwrap()["commits"],
        gitaverse_app_commands::WarningDetail::Text(r.oid("t1"))
    );
    let root = expect_ok(block(h.preconditions(
        &r.ctx(),
        &RebaseParams {
            root: true,
            ..base()
        },
    )));
    assert!(root.is_empty());
    let ranged = expect_ok(block(h.preconditions(
        &r.ctx(),
        &RebaseParams {
            onto: Some("main".to_owned()),
            from: Some(r.oid("t1")),
            to: Some("topic".to_owned()),
            ..base()
        },
    )));
    assert!(ranged.is_empty());
}

#[test]
fn tolerates_a_failing_history_read_or_published_check_returns_cancellation() {
    let r = topic();
    let h = rebase_handler(None);
    let p = upstream("main");
    r.fail_next("log.search", fake_error(ErrorCode::GitFailed));
    assert!(expect_ok(block(h.preconditions(&r.ctx(), &p))).is_empty());
    r.fail_next("log.search", fake_error(ErrorCode::Cancelled));
    expect_err(block(h.preconditions(&r.ctx(), &p)), ErrorCode::Cancelled);
    r.fail_next("log.containingRefs", fake_error(ErrorCode::GitFailed));
    assert!(expect_ok(block(h.preconditions(&r.ctx(), &p))).is_empty());
    r.fail_next("log.containingRefs", fake_error(ErrorCode::Timeout));
    expect_err(block(h.preconditions(&r.ctx(), &p)), ErrorCode::Timeout);
}

// --- rebase handler: execute ---

#[test]
fn maps_the_options_to_the_port_and_records_the_branch_move() {
    let r = topic();
    let t2b = r.commit("t2b", &["m1"]);
    let t2 = r.oid("t2");
    let seen: Seen = Arc::default();
    let (orig, at) = (t2.clone(), t2b.clone());
    let ports = rebase_port(&r, &seen, move |s| {
        let mut m = s.model();
        m.orig_head = Some(orig.clone());
        m.move_head(&at);
        SequenceOutcome::Completed {
            head: Some(oid(&at)),
            autostash: Some(AutostashOutcome::Applied),
        }
    });
    let out = expect_ok(block(rebase_handler(Some(ports)).execute(
        &r.ctx(),
        &RebaseParams {
            onto: Some("main".to_owned()),
            plan: Some(vec![pick(&r.oid("t1")), pick(&t2)]),
            rebase_merges: RebaseMerges::RebaseCousins,
            autostash: Some(true),
            update_refs: true,
            ..upstream("main")
        },
    )));
    assert_eq!(
        *seen.lock().unwrap(),
        [RebaseStartOptions {
            upstream: Some(rev("main")),
            onto: Some(rev("main")),
            range: None,
            interactive: Some(vec![
                RebaseTodoItem::Pick(RebaseCommitItem::new(oid(&r.oid("t1")))),
                RebaseTodoItem::Pick(RebaseCommitItem::new(oid(&t2))),
            ]),
            rebase_merges: RebaseMerges::RebaseCousins,
            root: false,
            autostash: Some(true),
            update_refs: true,
        }]
    );
    assert_eq!(out.status, RewriteStatus::Completed);
    assert_eq!(out.autostash, Some(AutostashOutcome::Applied));
    assert_eq!(
        out.target,
        RewriteTarget {
            ref_name: Some("refs/heads/topic".to_owned()),
            before: t2.clone(),
        }
    );
    assert_eq!(
        out.refs,
        [RewriteRefChange {
            ref_name: "refs/heads/topic".to_owned(),
            before: Some(t2),
            after: Some(t2b),
        }]
    );
}

#[test]
fn passes_root_ranges_and_to_the_target_is_the_to_branch() {
    let r = topic();
    r.on_branch("main", None);
    let seen: Seen = Arc::default();
    let m1 = r.oid("m1");
    let ports = rebase_port(&r, &seen, move |_| SequenceOutcome::UpToDate {
        head: Some(oid(&m1)),
    });
    let h = rebase_handler(Some(ports));
    let out = expect_ok(block(h.execute(
        &r.ctx(),
        &RebaseParams {
            onto: Some("main".to_owned()),
            from: Some("base".to_owned()),
            to: Some("topic".to_owned()),
            ..base()
        },
    )));
    let topic_ref = RefName::parse("refs/heads/topic").unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        RebaseStartOptions {
            onto: Some(rev("main")),
            range: Some(PortRange {
                from: rev("base"),
                to: Some(topic_ref.clone()),
            }),
            ..RebaseStartOptions::default()
        }
    );
    assert_eq!(
        out.target,
        RewriteTarget {
            ref_name: Some("refs/heads/topic".to_owned()),
            before: r.oid("t2"),
        }
    );
    expect_ok(block(h.execute(
        &r.ctx(),
        &RebaseParams {
            to: Some("topic".to_owned()),
            ..upstream("main")
        },
    )));
    assert_eq!(
        seen.lock().unwrap()[1],
        RebaseStartOptions {
            upstream: Some(rev("main")),
            range: Some(PortRange {
                from: rev("main"),
                to: Some(topic_ref),
            }),
            ..RebaseStartOptions::default()
        }
    );
    expect_ok(block(h.execute(
        &r.ctx(),
        &RebaseParams {
            root: true,
            autostash: Some(false),
            ..base()
        },
    )));
    assert_eq!(
        seen.lock().unwrap()[2],
        RebaseStartOptions {
            root: true,
            autostash: Some(false),
            ..RebaseStartOptions::default()
        }
    );
    expect_err(
        block(h.execute(
            &r.ctx(),
            &RebaseParams {
                to: Some("gone".to_owned()),
                ..upstream("main")
            },
        )),
        ErrorCode::NotFound,
    );
}

#[test]
fn a_detached_head_rebase_targets_head_itself() {
    let r = topic();
    r.detach("t2");
    let t2 = r.oid("t2");
    let at = t2.clone();
    let ports = rebase_port(&r, &Arc::default(), move |_| SequenceOutcome::UpToDate {
        head: Some(oid(&at)),
    });
    let out = expect_ok(block(
        rebase_handler(Some(ports)).execute(&r.ctx(), &upstream("main")),
    ));
    assert_eq!(
        out.target,
        RewriteTarget {
            ref_name: None,
            before: t2.clone(),
        }
    );
    assert_eq!(
        out.pre,
        RewriteHead {
            ref_name: None,
            oid: Some(t2),
        }
    );
}

#[test]
fn refuses_without_ports_and_on_an_invalid_stored_plan_passes_port_errors() {
    let r = topic();
    expect_err(
        block(rebase_handler(None).execute(&r.ctx(), &upstream("main"))),
        ErrorCode::Unsupported,
    );
    let ports = rebase_port(&r, &Arc::default(), |_| SequenceOutcome::UpToDate {
        head: None,
    });
    expect_err(
        block(rebase_handler(Some(ports)).execute(
            &r.ctx(),
            &RebaseParams {
                plan: Some(vec![pick("nope")]),
                ..upstream("main")
            },
        )),
        ErrorCode::InvalidArgument,
    );
    let failing = PortsBuilder::default()
        .start(|_| Err(fake_error(ErrorCode::UnstagedChanges)))
        .build();
    expect_err(
        block(rebase_handler(Some(failing)).execute(&r.ctx(), &upstream("main"))),
        ErrorCode::UnstagedChanges,
    );
}

// --- rebase handler: undo and redo ---

fn stopped_then_continued() -> (FakeRepo, RewriteOutcome) {
    let r = topic();
    let (t2, m1) = (r.oid("t2"), r.oid("m1"));
    let ports = rebase_port(&r, &Arc::default(), move |s| {
        let mut m = s.model();
        m.orig_head = Some(t2.clone());
        m.op = RepositoryOperationState::Rebase {
            interactive: true,
            onto: None,
            head_name: Some(RefName::parse("refs/heads/topic").unwrap()),
            current: None,
            total: None,
        };
        m.head = FakeHead {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: Some(m1.clone()),
        };
        SequenceOutcome::Stopped(StoppedOutcome {
            reason: StopReason::Edit,
            operation: m.op.clone(),
            conflicts: vec![],
            head: Some(oid(&m1)),
        })
    });
    let out = expect_ok(block(
        rebase_handler(Some(ports)).execute(&r.ctx(), &upstream("main")),
    ));
    // Continued outside: the branch ends at a new commit, ORIG_HEAD still the old tip.
    r.commit("new", &["m1"]);
    r.m().op = RepositoryOperationState::None;
    r.on_branch("topic", Some("new"));
    r.clear_calls();
    (r, out)
}

#[test]
fn undoes_a_continued_rebase_when_orig_head_is_still_the_old_tip() {
    let (r, out) = stopped_then_continued();
    assert_eq!(out.status, RewriteStatus::Stopped);
    assert_eq!(
        out.post,
        RewriteHead {
            ref_name: None,
            oid: Some(r.oid("m1")),
        }
    );
    expect_ok(block(rebase_handler(None).undo(
        &r.ctx(),
        &upstream("main"),
        &snap(),
        &out,
    )));
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(r.oid("t2")));
}

#[test]
fn refuses_when_orig_head_moved_on_or_is_missing() {
    let (r, out) = stopped_then_continued();
    let h = rebase_handler(None);
    let p = upstream("main");
    r.m().orig_head = Some(r.oid("base"));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.m().orig_head = None;
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.fail_next("log.revParse", fake_error(ErrorCode::Io));
    expect_err(block(h.undo(&r.ctx(), &p, &snap(), &out)), ErrorCode::Io);
    r.fail_next("discovery.head", fake_error(ErrorCode::Io));
    expect_err(block(h.undo(&r.ctx(), &p, &snap(), &out)), ErrorCode::Io);
}

#[test]
fn refuses_to_undo_a_continued_update_refs_rebase_stacked_refs_unknown_changing_nothing() {
    let (r, out) = stopped_then_continued();
    let p = RebaseParams {
        update_refs: true,
        ..upstream("main")
    };
    expect_err(
        block(rebase_handler(None).undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::PreconditionFailed,
    );
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(r.oid("new")));
    assert!(r.calls().is_empty());
}

fn stacked() -> (FakeRepo, RebaseHandler, RebaseParams, RewriteOutcome) {
    let r = topic();
    r.set_ref("refs/heads/stacked", "t1");
    let t1b = r.commit("t1b", &["m1"]);
    let t2b = r.commit("t2b", &["t1b"]);
    let ports = rebase_port(&r, &Arc::default(), move |s| {
        let mut m = s.model();
        m.refs.insert("refs/heads/stacked".to_owned(), t1b.clone());
        m.move_head(&t2b);
        completed(&t2b)
    });
    let p = RebaseParams {
        update_refs: true,
        ..upstream("main")
    };
    let h = rebase_handler(Some(ports));
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    (r, h, p, out)
}

#[test]
fn puts_head_back_when_a_stacked_ref_cannot_be_moved_after_the_reset_undo_and_redo() {
    let (r, h, p, out) = stacked();
    r.fail_next("update-ref", fake_error(ErrorCode::Io));
    expect_err(block(h.undo(&r.ctx(), &p, &snap(), &out)), ErrorCode::Io);
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(r.oid("t2b")));
    assert_eq!(r.ref_oid("refs/heads/stacked"), Some(r.oid("t1b")));
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    r.fail_next("update-ref", fake_error(ErrorCode::Io));
    expect_err(block(h.redo(&r.ctx(), &p, &snap(), &out)), ErrorCode::Io);
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(r.oid("t2")));
    assert_eq!(r.ref_oid("refs/heads/stacked"), Some(r.oid("t1")));
}

#[test]
fn undoes_a_range_rebase_checks_the_old_branch_out_then_moves_to_back_redo_goes_forward() {
    let r = topic();
    r.on_branch("main", None);
    let t2b = r.commit("t2b", &["m1"]);
    let at = t2b.clone();
    let ports = rebase_port(&r, &Arc::default(), move |s| {
        let mut m = s.model();
        let o = m.refs.get("refs/heads/topic").cloned();
        m.head = FakeHead {
            kind: HeadKind::Branch,
            ref_name: Some("refs/heads/topic".to_owned()),
            oid: o,
        };
        m.move_head(&at);
        completed(&at)
    });
    let p = RebaseParams {
        onto: Some("main".to_owned()),
        from: Some("base".to_owned()),
        to: Some("topic".to_owned()),
        ..base()
    };
    let h = rebase_handler(Some(ports));
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    r.clear_calls();
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(
        r.calls(),
        [
            "checkout refs/heads/main".to_owned(),
            format!("update-ref refs/heads/topic {}", r.oid("t2")),
        ]
    );
    let head = r.head();
    assert_eq!(head.kind, HeadKind::Branch);
    assert_eq!(head.ref_name.as_deref(), Some("refs/heads/main"));
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(r.oid("t2")));
    r.clear_calls();
    expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(
        r.calls(),
        [
            format!("update-ref refs/heads/topic {t2b}"),
            "checkout refs/heads/topic".to_owned(),
        ]
    );
    // A refused checkout moves the branch back: nothing changes.
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    r.fail_next("checkout", fake_error(ErrorCode::WouldOverwrite));
    expect_err(
        block(h.redo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::WouldOverwrite,
    );
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(r.oid("t2")));
    assert_eq!(r.head().ref_name.as_deref(), Some("refs/heads/main"));
}

#[test]
fn undoes_a_range_rebase_started_on_a_detached_head_by_detaching_there_again() {
    let r = topic();
    r.detach("m1");
    let t2b = r.commit("t2b", &["m1"]);
    let at = t2b.clone();
    let ports = rebase_port(&r, &Arc::default(), move |s| {
        let mut m = s.model();
        let o = m.refs.get("refs/heads/topic").cloned();
        m.head = FakeHead {
            kind: HeadKind::Branch,
            ref_name: Some("refs/heads/topic".to_owned()),
            oid: o,
        };
        m.move_head(&at);
        completed(&at)
    });
    let p = RebaseParams {
        onto: Some("main".to_owned()),
        from: Some("base".to_owned()),
        to: Some("topic".to_owned()),
        ..base()
    };
    let h = rebase_handler(Some(ports));
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    let m1 = r.oid("m1");
    r.clear_calls();
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(
        r.calls(),
        [
            format!("checkout {m1} --detach"),
            format!("update-ref refs/heads/topic {}", r.oid("t2")),
        ]
    );
    assert_eq!(r.head().kind, HeadKind::Detached);
    assert_eq!(r.head().oid, Some(m1.clone()));
    // A refused checkout is passed on and changes nothing.
    expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out)));
    r.fail_next("checkout", fake_error(ErrorCode::WouldOverwrite));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::WouldOverwrite,
    );
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(t2b.clone()));
    assert_eq!(r.head().ref_name.as_deref(), Some("refs/heads/topic"));
    // A failing ref update after the checkout puts HEAD back on the target.
    r.fail_next("update-ref", fake_error(ErrorCode::Io));
    expect_err(block(h.undo(&r.ctx(), &p, &snap(), &out)), ErrorCode::Io);
    assert_eq!(
        r.head(),
        FakeHead {
            kind: HeadKind::Branch,
            ref_name: Some("refs/heads/topic".to_owned()),
            oid: Some(t2b),
        }
    );
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    r.fail_next("update-ref", fake_error(ErrorCode::Io));
    expect_err(block(h.redo(&r.ctx(), &p, &snap(), &out)), ErrorCode::Io);
    assert_eq!(r.head().kind, HeadKind::Detached);
    assert_eq!(r.head().oid, Some(m1));
}

#[test]
fn undo_and_redo_move_update_refs_branches_with_compare_and_swap() {
    let (r, h, p, out) = stacked();
    assert_eq!(
        out.refs
            .iter()
            .map(|c| c.ref_name.as_str())
            .collect::<Vec<_>>(),
        ["refs/heads/stacked", "refs/heads/topic"]
    );
    r.set_ref("refs/heads/stacked", "base");
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(r.oid("t2b")));
    r.set_ref("refs/heads/stacked", "t1b");
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.ref_oid("refs/heads/stacked"), Some(r.oid("t1")));
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(r.oid("t2")));
    r.set_ref("refs/heads/stacked", "base");
    expect_err(
        block(h.redo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.set_ref("refs/heads/stacked", "t1");
    expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.ref_oid("refs/heads/stacked"), Some(r.oid("t1b")));
    assert_eq!(r.ref_oid("refs/heads/topic"), Some(r.oid("t2b")));
}

#[test]
fn undoes_a_detached_head_rebase_by_moving_head_itself() {
    let r = topic();
    r.detach("t2");
    let t2b = r.commit("t2b", &["m1"]);
    let at = t2b.clone();
    let ports = rebase_port(&r, &Arc::default(), move |s| {
        s.model().move_head(&at);
        completed(&at)
    });
    let p = upstream("main");
    let h = rebase_handler(Some(ports));
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(
        r.head(),
        FakeHead {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: Some(r.oid("t2")),
        }
    );
    expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.head().oid, Some(t2b));
}

#[test]
fn rejects_malformed_journal_records_precondition_failed() {
    let r = topic();
    let h = rebase_handler(None);
    let t2 = r.oid("t2");
    let bad = RewriteOutcome {
        status: RewriteStatus::Completed,
        reason: None,
        operation: None,
        conflicts: vec![],
        autostash: None,
        pre: RewriteHead {
            ref_name: Some("not a ref".to_owned()),
            oid: Some(t2.clone()),
        },
        post: RewriteHead {
            ref_name: Some("refs/heads/topic".to_owned()),
            oid: Some(t2.clone()),
        },
        target: RewriteTarget {
            ref_name: Some("refs/heads/topic".to_owned()),
            before: t2,
        },
        refs: vec![],
        index_before: None,
        staged: None,
    };
    expect_err(
        block(h.undo(&r.ctx(), &upstream("m"), &snap(), &bad)),
        ErrorCode::PreconditionFailed,
    );
    let detached = RewriteOutcome {
        pre: RewriteHead {
            ref_name: None,
            oid: None,
        },
        ..bad
    };
    expect_err(
        block(h.undo(&r.ctx(), &upstream("m"), &snap(), &detached)),
        ErrorCode::PreconditionFailed,
    );
}

// --- cherryPick handler ---

fn picking() -> FakeRepo {
    let r = FakeRepo::new();
    r.commit("base", &[]);
    r.commit("s1", &["base"]);
    r.commit("s2", &["s1"]);
    r
}

type SeenPicks = Arc<Mutex<Vec<CherryPickOptions>>>;

fn pick_port(
    r: &FakeRepo,
    seen: &SeenPicks,
    effect: impl Fn(&Shared) -> SequenceOutcome + Send + Sync + 'static,
) -> RewritePorts {
    let shared = Arc::clone(&r.shared);
    let seen = Arc::clone(seen);
    PortsBuilder::default()
        .pick(move |o| {
            seen.lock().unwrap().push(o.clone());
            Ok(effect(&shared))
        })
        .build()
}

#[test]
fn validates_describes_and_maps_the_options() {
    let r = picking();
    let h0 = pick_handler(None);
    assert!(h0.parse_params(&json!({ "oids": [] })).is_err());
    assert!(
        h0.parse_params(&json!({ "oids": [a()], "mainline": 0 }))
            .is_err()
    );
    let p = h0
        .parse_params(&json!({ "oids": [a().to_uppercase()] }))
        .unwrap();
    assert_eq!(
        serde_json::to_value(&p).unwrap(),
        json!({ "oids": [a()], "noCommit": false, "recordOrigin": false, "allowEmpty": false, "keepRedundant": false })
    );
    assert_eq!(h0.describe(&p).fallback, "Cherry-pick aaaaaaa");
    assert_eq!(
        h0.describe(&CherryPickParams::new(vec![a(), b()])).fallback,
        "Cherry-pick 2 commits"
    );
    expect_err(
        block(h0.preconditions(&FakeRepo::new().ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(h0.preconditions(&FakeRepo::bare().ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    expect_ok(block(h0.preconditions(&r.ctx(), &p)));
    expect_err(block(h0.execute(&r.ctx(), &p)), ErrorCode::Unsupported);
    let seen: SeenPicks = Arc::default();
    let p1 = r.commit("p1", &["base"]);
    let at = p1.clone();
    let h = pick_handler(Some(pick_port(&r, &seen, move |s| {
        s.model().move_head(&at);
        completed(&at)
    })));
    let out = expect_ok(block(h.execute(
        &r.ctx(),
        &CherryPickParams {
            mainline: Some(1),
            record_origin: true,
            allow_empty: true,
            keep_redundant: true,
            ..CherryPickParams::new(vec![r.oid("s1")])
        },
    )));
    assert_eq!(
        *seen.lock().unwrap(),
        [CherryPickOptions {
            oids: vec![oid(&r.oid("s1"))],
            mainline: Some(1),
            no_commit: false,
            record_origin: true,
            allow_empty: true,
            keep_redundant: true,
        }]
    );
    assert_eq!(out.picked, 1);
    assert_eq!(out.outcome.staged, None);
}

#[test]
fn a_continued_pick_is_undone_when_at_most_picked_commits_are_on_top_of_the_old_tip() {
    let r = picking();
    let h = pick_handler(None);
    let p = CherryPickParams::new(vec![r.oid("s1"), r.oid("s2")]);
    let base = r.oid("base");
    let at_base = RewriteHead {
        ref_name: Some("refs/heads/main".to_owned()),
        oid: Some(base.clone()),
    };
    let stopped = CherryPickResult {
        outcome: RewriteOutcome {
            status: RewriteStatus::Stopped,
            reason: Some(StopReason::Conflicts),
            operation: Some(RewriteOperation::CherryPick),
            conflicts: vec![],
            autostash: None,
            pre: at_base.clone(),
            post: at_base,
            target: RewriteTarget {
                ref_name: Some("refs/heads/main".to_owned()),
                before: base.clone(),
            },
            refs: vec![],
            index_before: None,
            staged: None,
        },
        picked: 2,
    };
    r.commit("c1", &["base"]);
    r.commit("c2", &["c1"]);
    r.move_head(&r.oid("c2"));
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &stopped)));
    assert_eq!(r.ref_oid("refs/heads/main"), Some(base));
    r.commit("c3", &["c2"]);
    r.move_head(&r.oid("c3"));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &stopped)),
        ErrorCode::UndoConflict,
    );
    r.commit("elsewhere", &["s2"]);
    r.move_head(&r.oid("elsewhere"));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &stopped)),
        ErrorCode::UndoConflict,
    );
    r.fail_next("log.isAncestor", fake_error(ErrorCode::Io));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &stopped)),
        ErrorCode::Io,
    );
    r.move_head(&r.oid("c2"));
    r.fail_next("log.search", fake_error(ErrorCode::Io));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &stopped)),
        ErrorCode::Io,
    );
}

#[test]
fn no_commit_records_the_staged_index_redo_picks_again_from_the_same_state() {
    let r = picking();
    let base = r.oid("base");
    let h = pick_handler(Some(pick_port(&r, &Arc::default(), move |s| {
        s.model().index = Some("9".repeat(40));
        completed(&base)
    })));
    let p = h
        .parse_params(&json!({ "oids": [r.oid("s1")], "noCommit": true }))
        .unwrap();
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    assert_eq!(
        out.outcome.staged.as_ref().and_then(|s| s.index.clone()),
        Some("9".repeat(40))
    );
    r.m().index = Some("1".repeat(40));
    expect_err(
        block(h.redo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.m().index = out.outcome.index_before.clone();
    let again = expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(
        again.outcome.staged.and_then(|s| s.index),
        Some("9".repeat(40))
    );
    r.commit("x", &["base"]);
    r.move_head(&r.oid("x"));
    expect_err(
        block(h.redo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.fail_next("write-tree", fake_error(ErrorCode::Cancelled));
    expect_err(block(h.execute(&r.ctx(), &p)), ErrorCode::Cancelled);
}

#[test]
fn redo_of_a_committed_pick_moves_the_branch_to_the_recorded_result() {
    let r = picking();
    let p1 = r.commit("p1", &["base"]);
    let at = p1.clone();
    let h = pick_handler(Some(pick_port(&r, &Arc::default(), move |s| {
        s.model().move_head(&at);
        completed(&at)
    })));
    let p = CherryPickParams::new(vec![r.oid("s1")]);
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.head().oid, Some(r.oid("base")));
    expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.head().oid, Some(p1));
    expect_err(
        block(h.redo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
}

#[test]
fn rebase_commit_action_round_trips_through_plan_entries() {
    // Rust addition: `PlanEntry::commit` and `as_commit` agree for every action.
    for action in [
        RebaseCommitAction::Pick,
        RebaseCommitAction::Reword,
        RebaseCommitAction::Edit,
        RebaseCommitAction::Squash,
        RebaseCommitAction::Fixup,
        RebaseCommitAction::Drop,
    ] {
        let e = PlanEntry::commit(action, PlanCommitEntry::new(a()));
        assert_eq!(e.as_commit().map(|(x, _)| x), Some(action));
        assert_eq!(e.oid(), Some(a().as_str()));
    }
}
