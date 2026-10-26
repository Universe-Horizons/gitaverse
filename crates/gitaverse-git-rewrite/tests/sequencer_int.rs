//! `CherryPickPort` and `SequencerPort` on real git (cherry-pick, revert and merge sequences).
//! Port of `rewrite/sequencer.int.test.ts`; every test builds its own isolated environment.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test helpers fail like assertions; plain emptiness assertions as in TS"
)]

mod support;

use gitaverse_domain::{ConflictKind, Oid, RepositoryInfo, RepositoryOperationState};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, IsolatedGitEnv, MergeOptions as FixtureMerge,
    Repo, RepoFixtureBuilder,
};
use gitaverse_git_rewrite::CHERRY_PICK_ARGV_LIMIT;
use gitaverse_kernel::{CallOptions, DetailValue, ErrorCode};
use gitaverse_ports::{CherryPickOptions, ConflictSide, SequenceOutcome, StopReason};
use support::{
    IntStack, build, build_scenario, code, expect_err, git_fail, git_text, info_of, int_stack, o,
    oid, reason, rel, run, unwrap,
};

fn commit(path: &str, content: &str, message: &str) -> CommitOptions {
    CommitOptions::with_files([(path, content)]).message(message)
}

/// main: base, m1; topic: base, t1, t2, t3 (t2 conflicts with main's m1).
fn picks(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "base",
        CommitOptions::with_files([("shared.txt", "shared\n")]),
    )
    .branch("topic", BranchOptions::checkout())
    .commit("t1", commit("t1.txt", "1\n", "t1"))
    .commit("t2", commit("shared.txt", "topic\n", "t2"))
    .commit("t3", commit("t3.txt", "3\n", "t3"))
    .checkout("main", CheckoutOptions::default())
    .commit("m1", commit("shared.txt", "main\n", "m1"))
}

struct Case {
    stack: IntStack,
    repo: Repo,
    info: RepositoryInfo,
    _env: IsolatedGitEnv,
}

fn case(recipe: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Case {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, recipe);
    let info = info_of(&repo, "seq");
    Case {
        stack,
        repo,
        info,
        _env: env,
    }
}

fn scenario(name: &str) -> Case {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build_scenario(&env, name);
    let info = info_of(&repo, name);
    Case {
        stack,
        repo,
        info,
        _env: env,
    }
}

fn oid_of(repo: &Repo, label: &str) -> Oid {
    oid(repo.oid(label))
}

fn pick_of(oids: Vec<Oid>) -> CherryPickOptions {
    CherryPickOptions {
        oids,
        ..CherryPickOptions::default()
    }
}

fn completed(out: &SequenceOutcome) {
    assert!(
        matches!(out, SequenceOutcome::Completed { .. }),
        "expected completed, got {out:?}"
    );
}

// cherry-pick

#[test]
#[ignore = "real-git"]
fn picks_several_commits_in_order() {
    let c = case(picks);
    let out = unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &pick_of(vec![oid_of(&c.repo, "t3"), oid_of(&c.repo, "t1")]),
        &o(),
    )));
    let SequenceOutcome::Completed { head, .. } = &out else {
        panic!("expected completed, got {out:?}");
    };
    assert_eq!(
        head.as_ref().map(ToString::to_string),
        Some(git_text(&c.repo, &["rev-parse", "HEAD"]))
    );
    assert_eq!(git_text(&c.repo, &["log", "--format=%s", "-2"]), "t1\nt3");
}

#[test]
#[ignore = "real-git"]
fn picks_more_commits_than_fit_in_argv_ids_on_stdin_in_the_given_order() {
    let count = CHERRY_PICK_ARGV_LIMIT + 2;
    let c = case(|b| {
        let mut x = b
            .commit("root", commit("r.txt", "r\n", "root"))
            .branch("topic", BranchOptions::checkout());
        for i in 0..count {
            x = x.commit(
                format!("t{i}"),
                commit(&format!("n{i}.txt"), &format!("{i}\n"), &format!("t{i}")),
            );
        }
        x.checkout("main", CheckoutOptions::default())
    });
    // Reverse order: proves git takes the stdin order, not the history order.
    let oids: Vec<Oid> = (0..count)
        .map(|i| oid_of(&c.repo, &format!("t{}", count - 1 - i)))
        .collect();
    completed(&unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &pick_of(oids),
        &o(),
    ))));
    let subjects = git_text(&c.repo, &["log", "--format=%s", &format!("-{count}")]);
    let expected: Vec<String> = (0..count).map(|i| format!("t{i}")).collect();
    assert_eq!(subjects.split('\n').collect::<Vec<_>>(), expected);
}

#[test]
#[ignore = "real-git"]
fn record_origin_appends_the_origin_line_no_commit_stages_without_committing() {
    let c = case(picks);
    unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &CherryPickOptions {
            record_origin: true,
            ..pick_of(vec![oid_of(&c.repo, "t1")])
        },
        &o(),
    )));
    assert!(
        git_text(&c.repo, &["log", "-1", "--format=%B"])
            .contains(&format!("(cherry picked from commit {})", c.repo.oid("t1")))
    );
    let head = git_text(&c.repo, &["rev-parse", "HEAD"]);
    let out = unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &CherryPickOptions {
            no_commit: true,
            ..pick_of(vec![oid_of(&c.repo, "t3")])
        },
        &o(),
    )));
    assert_eq!(
        out,
        SequenceOutcome::Completed {
            head: Some(oid(&head)),
            autostash: None
        }
    );
    assert_eq!(
        git_text(&c.repo, &["diff", "--cached", "--name-only"]),
        "t3.txt"
    );
}

#[test]
#[ignore = "real-git"]
fn stops_at_a_conflicting_commit_continue_picks_the_rest() {
    let c = case(picks);
    let r = &c.repo;
    let out = unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &pick_of(vec![oid_of(r, "t1"), oid_of(r, "t2"), oid_of(r, "t3")]),
        &o(),
    )));
    let SequenceOutcome::Stopped(stopped) = out else {
        panic!("expected stopped, got {out:?}");
    };
    assert_eq!(stopped.reason, StopReason::Conflicts);
    assert_eq!(
        stopped.operation,
        RepositoryOperationState::CherryPick {
            head: oid_of(r, "t2")
        }
    );
    let paths: Vec<&str> = stopped.conflicts.iter().map(|x| x.path.as_str()).collect();
    assert_eq!(paths, ["shared.txt"]);
    r.write_file("shared.txt", "resolved\n").unwrap();
    unwrap(run(c.stack.engine.conflicts.mark_resolved(
        &c.info,
        &[rel("shared.txt")],
        &o(),
    )));
    completed(&unwrap(run(c
        .stack
        .engine
        .sequencer
        .continue_operation(&c.info, &o()))));
    assert_eq!(git_text(r, &["log", "--format=%s", "-4"]), "t3\nt2\nt1\nm1");
}

#[test]
#[ignore = "real-git"]
fn a_pick_that_became_empty_stops_as_empty_skip_drops_it_keep_redundant_keeps_it() {
    let c = case(|b| picks(b).commit("dup", commit("t1.txt", "1\n", "same change as t1")));
    let r = &c.repo;
    let out = unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &pick_of(vec![oid_of(r, "t1")]),
        &o(),
    )));
    let SequenceOutcome::Stopped(stopped) = out else {
        panic!("expected stopped, got {out:?}");
    };
    assert_eq!(stopped.reason, StopReason::Empty);
    assert!(stopped.conflicts.is_empty());
    completed(&unwrap(run(c.stack.engine.sequencer.skip(&c.info, &o()))));
    assert_eq!(git_text(r, &["rev-parse", "HEAD"]), r.oid("dup"));
    let kept = unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &CherryPickOptions {
            keep_redundant: true,
            ..pick_of(vec![oid_of(r, "t1")])
        },
        &o(),
    )));
    completed(&kept);
    assert_eq!(git_text(r, &["log", "-1", "--format=%s"]), "t1");
}

#[test]
#[ignore = "real-git"]
fn allow_empty_picks_a_commit_that_was_empty_to_begin_with() {
    let c = case(|b| {
        picks(b)
            .checkout("topic", CheckoutOptions::default())
            .commit(
                "empty",
                CommitOptions::default()
                    .allow_empty()
                    .message("empty marker"),
            )
            .checkout("main", CheckoutOptions::default())
    });
    completed(&unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &CherryPickOptions {
            allow_empty: true,
            ..pick_of(vec![oid_of(&c.repo, "empty")])
        },
        &o(),
    ))));
    assert_eq!(
        git_text(&c.repo, &["log", "-1", "--format=%s"]),
        "empty marker"
    );
}

#[test]
#[ignore = "real-git"]
fn picks_a_merge_with_mainline_and_refuses_merges_without_it() {
    let c = case(|b| {
        picks(b)
            .branch(
                "m",
                BranchOptions {
                    at: Some("base".to_owned()),
                    checkout: true,
                },
            )
            .commit("x1", CommitOptions::with_files([("x.txt", "x\n")]))
            .merge(["topic"], FixtureMerge::label("merge").no_ff())
            .checkout("main", CheckoutOptions::default())
    });
    let r = &c.repo;
    let missing =
        run(c
            .stack
            .engine
            .cherry_pick
            .pick(&c.info, &pick_of(vec![oid_of(r, "merge")]), &o()));
    assert_eq!(code(&missing), "InvalidArgument");
    assert_eq!(
        unwrap(run(c.stack.engine.sequencer.state(&c.info, &o()))).operation,
        RepositoryOperationState::None
    );
    // git ≥ 2.21 accepts -m 1 on an ordinary commit.
    let not_merge = unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &CherryPickOptions {
            mainline: Some(1),
            ..pick_of(vec![oid_of(r, "t1")])
        },
        &o(),
    )));
    completed(&not_merge);
    let out = unwrap(run(c.stack.engine.cherry_pick.pick(
        &c.info,
        &CherryPickOptions {
            mainline: Some(1),
            ..pick_of(vec![oid_of(r, "merge")])
        },
        &o(),
    )));
    // Mainline 1: the change brought in by topic, which conflicts with m1 on shared.txt.
    assert!(
        matches!(
            out,
            SequenceOutcome::Completed { .. } | SequenceOutcome::Stopped(_)
        ),
        "{out:?}"
    );
}

#[test]
#[ignore = "real-git"]
fn refuses_invalid_input_before_running_git() {
    let c = case(picks);
    let before = c.stack.spawner.spawned_count();
    for pick in [
        pick_of(vec![]),
        CherryPickOptions {
            mainline: Some(0),
            ..pick_of(vec![oid_of(&c.repo, "t1")])
        },
    ] {
        let r = run(c.stack.engine.cherry_pick.pick(&c.info, &pick, &o()));
        assert_eq!(code(&r), "InvalidArgument");
    }
    assert_eq!(c.stack.spawner.spawned_count(), before);
}

#[test]
#[ignore = "real-git"]
fn a_pre_aborted_signal_cancels_without_running_git() {
    let c = case(picks);
    let opts = CallOptions::default();
    opts.cancel.cancel();
    let r =
        run(c
            .stack
            .engine
            .cherry_pick
            .pick(&c.info, &pick_of(vec![oid_of(&c.repo, "t1")]), &opts));
    expect_err(r, ErrorCode::Cancelled);
    assert_eq!(git_text(&c.repo, &["rev-parse", "HEAD"]), c.repo.oid("m1"));
}

// sequencer

#[test]
#[ignore = "real-git"]
fn reports_no_operation_when_nothing_is_in_progress() {
    let c = case(picks);
    let e = &c.stack.engine;
    let results = [
        run(e.sequencer.continue_operation(&c.info, &o())).map(drop),
        run(e.sequencer.skip(&c.info, &o())).map(drop),
        run(e.sequencer.abort(&c.info, &o())),
    ];
    for r in results {
        let err = expect_err(r, ErrorCode::PreconditionFailed);
        assert_eq!(reason(&err), "noOperation");
    }
}

#[test]
#[ignore = "real-git"]
fn refuses_to_continue_while_conflicts_remain_and_cannot_skip_a_merge() {
    let c = scenario("content");
    let e = &c.stack.engine;
    git_fail(&c.repo, &["merge", "theirs"]);
    let err = expect_err(
        run(e.sequencer.continue_operation(&c.info, &o())),
        ErrorCode::Conflict,
    );
    assert_eq!(
        err.details().get("paths"),
        Some(&DetailValue::List(vec!["f.txt".into()]))
    );
    let s = expect_err(
        run(e.sequencer.skip(&c.info, &o())),
        ErrorCode::PreconditionFailed,
    );
    assert_eq!(reason(&s), "skipUnsupported");
    unwrap(run(e.sequencer.abort(&c.info, &o())));
    assert_eq!(
        git_text(&c.repo, &["rev-parse", "HEAD"]),
        git_text(&c.repo, &["rev-parse", "main"])
    );
    assert_eq!(git_text(&c.repo, &["status", "--porcelain"]), "");
}

#[test]
#[ignore = "real-git"]
fn continues_and_skips_a_revert_started_outside_the_engine() {
    let c = case(|b| {
        b.commit("base", CommitOptions::with_files([("f.txt", "1\n")]))
            .commit("two", CommitOptions::with_files([("f.txt", "2\n")]))
            .commit("three", CommitOptions::with_files([("f.txt", "3\n")]))
            .commit("other", CommitOptions::with_files([("g.txt", "g\n")]))
    });
    let (r, e) = (&c.repo, &c.stack.engine);
    git_fail(r, &["revert", "--no-edit", r.oid("other"), r.oid("two")]);
    let state = unwrap(run(e.sequencer.state(&c.info, &o())));
    assert_eq!(
        state.operation,
        RepositoryOperationState::Revert {
            head: oid_of(r, "two")
        }
    );
    let kinds: Vec<ConflictKind> = state.conflicts.iter().map(|x| x.kind).collect();
    assert_eq!(kinds, [ConflictKind::BothModified]);
    unwrap(run(e.conflicts.take_side(
        &c.info,
        &[rel("f.txt")],
        ConflictSide::Theirs,
        &o(),
    )));
    completed(&unwrap(run(e.sequencer.continue_operation(&c.info, &o()))));
    assert_eq!(git_text(r, &["log", "-1", "--format=%s"]), "Revert \"two\"");

    r.git(&["reset", "-q", "--hard", r.oid("other")]).unwrap();
    git_fail(r, &["revert", "--no-edit", r.oid("two")]);
    assert!(matches!(
        unwrap(run(e.sequencer.state(&c.info, &o()))).operation,
        RepositoryOperationState::Revert { .. }
    ));
    completed(&unwrap(run(e.sequencer.skip(&c.info, &o()))));
    assert_eq!(
        unwrap(run(e.sequencer.state(&c.info, &o()))).operation,
        RepositoryOperationState::None
    );
}

#[test]
#[ignore = "real-git"]
fn continues_a_merge_whose_conflicts_were_resolved_with_git_default_message() {
    let c = scenario("add-add");
    let e = &c.stack.engine;
    git_fail(&c.repo, &["merge", "theirs"]);
    unwrap(run(e.conflicts.take_side(
        &c.info,
        &[rel("new.txt")],
        ConflictSide::Ours,
        &o(),
    )));
    completed(&unwrap(run(e.sequencer.continue_operation(&c.info, &o()))));
    assert_eq!(
        git_text(&c.repo, &["log", "-1", "--format=%s"]),
        "Merge branch 'theirs'"
    );
}
