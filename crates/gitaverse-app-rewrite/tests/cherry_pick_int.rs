//! Cherry-picking on real repositories: one and several commits, conflicts with continue, skip
//! and abort-through-undo, `noCommit`, merges with a mainline, and plans run as an interactive
//! rebase onto HEAD (F-096), each with undo and redo (port of `cherry-pick.int.test.ts`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::assert_is_empty,
    reason = "real-git tests: files and git are touched directly, failures panic, plain \
              emptiness assertions as in the TS suites"
)]

mod support;

use gitaverse_app_commands::{OperationKind, RunOptions};
use gitaverse_app_rewrite::{
    CherryPickRequest, RebaseRunOptions, RewriteOperation, RewriteStatus, SequenceStatus,
};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, IsolatedGitEnv, MergeOptions, RepoFixture,
    RepoFixtureBuilder,
};
use gitaverse_kernel::{CallOptions, ErrorCode};
use support::{RewriteStack, expect_any_err, expect_err, expect_ok, open_rewrite_stack, run};

fn open(
    env: &IsolatedGitEnv,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> RewriteStack {
    open_rewrite_stack(build(RepoFixture::in_env(env)))
}

fn files(pairs: &[(&str, &str)]) -> CommitOptions {
    CommitOptions::with_files(pairs.iter().map(|(p, c)| (*p, *c)))
}

/// main: base, m1; source (from base): s1, s2, s3 on their own files.
fn sources(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", files(&[("shared.txt", "base\n")]))
        .branch("source", BranchOptions::checkout())
        .commit("s1", files(&[("s1.txt", "one\n")]))
        .commit("s2", files(&[("s2.txt", "two\n")]))
        .commit("s3", files(&[("shared.txt", "source side\n")]))
        .checkout("main", CheckoutOptions::default())
        .commit("m1", files(&[("shared.txt", "main side\n")]))
}

fn subjects(s: &RewriteStack, range: &str) -> Vec<String> {
    s.git(&["log", "--reverse", "--format=%s", range])
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn pick(
    s: &RewriteStack,
    labels: &[&str],
    o: &CherryPickRequest,
) -> gitaverse_kernel::Result<
    gitaverse_app_commands::CommandResult<gitaverse_app_rewrite::CherryPickResult>,
> {
    let oids: Vec<String> = labels.iter().map(|l| s.label(l)).collect();
    run(s.rw.cherry_pick.pick(s.session(), &oids, o))
}

fn ro() -> RunOptions {
    RunOptions::default()
}

#[test]
#[ignore = "real-git"]
fn applies_one_commit_undo_removes_it_redo_restores_the_same_commit() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, sources);
    let before = s.state();
    let r = expect_ok(pick(&s, &["s1"], &CherryPickRequest::default()));
    assert_eq!(r.value.outcome.status, RewriteStatus::Completed);
    assert_eq!(r.value.picked, 1);
    assert_eq!(subjects(&s, &format!("{}..main", s.label("m1"))), ["s1"]);
    let after = s.state();
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn applies_several_commits_in_the_given_order_with_x() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, sources);
    expect_ok(pick(
        &s,
        &["s2", "s1"],
        &CherryPickRequest {
            record_origin: true,
            ..CherryPickRequest::default()
        },
    ));
    assert_eq!(
        subjects(&s, &format!("{}..main", s.label("m1"))),
        ["s2", "s1"]
    );
    assert!(
        s.git(&["log", "-1", "--format=%B"])
            .contains(&format!("(cherry picked from commit {})", s.label("s1")))
    );
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn stops_on_conflicts_undo_aborts_and_restores_skip_and_continue_also_work() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, sources);
    let before = s.state();
    let r = expect_ok(pick(&s, &["s1", "s3", "s2"], &CherryPickRequest::default()));
    assert_eq!(r.value.outcome.status, RewriteStatus::Stopped);
    assert_eq!(
        r.value.outcome.operation,
        Some(RewriteOperation::CherryPick)
    );
    let banner = expect_ok(run(s
        .rw
        .operation_state
        .get(s.session(), &CallOptions::default())));
    assert_eq!(banner.kind, RewriteOperation::CherryPick);
    assert_eq!(banner.sides.ours, "main");
    assert_eq!(
        banner
            .conflicts
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["shared.txt"]
    );
    let u = expect_ok(run(s.rw.undo.undo(s.session(), &CallOptions::default())));
    assert_eq!(u.aborted, Some(OperationKind::CherryPick));
    assert_eq!(s.state(), before);

    expect_ok(pick(&s, &["s1", "s3", "s2"], &CherryPickRequest::default()));
    let k = expect_ok(run(s.rw.cherry_pick.skip(s.session(), &ro())));
    assert_eq!(k.value.status, SequenceStatus::Completed);
    assert_eq!(
        subjects(&s, &format!("{}..main", s.label("m1"))),
        ["s1", "s2"]
    );
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn a_conflicted_pick_continued_after_resolving_is_undone_through_its_entry() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, sources);
    let before = s.state();
    expect_ok(pick(&s, &["s3", "s2"], &CherryPickRequest::default()));
    s.write("shared.txt", "merged\n");
    expect_ok(run(s.rw.conflicts.mark_resolved(
        s.session(),
        &["shared.txt".to_owned()],
        &ro(),
    )));
    let c = expect_ok(run(s.rw.cherry_pick.continue_operation(s.session(), &ro())));
    assert_eq!(c.value.status, SequenceStatus::Completed);
    assert_eq!(
        subjects(&s, &format!("{}..main", s.label("m1"))),
        ["s3", "s2"]
    );
    let u = expect_ok(run(s.rw.undo.undo(s.session(), &CallOptions::default())));
    assert_eq!(u.entry.map(|e| e.entry_type), Some("cherryPick".to_owned()));
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn no_commit_stages_the_changes_undo_puts_index_and_files_back() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, sources);
    let before = s.state();
    let r = expect_ok(pick(
        &s,
        &["s1"],
        &CherryPickRequest {
            no_commit: true,
            ..CherryPickRequest::default()
        },
    ));
    assert!(r.value.outcome.staged.is_some());
    assert_eq!(s.git(&["diff", "--cached", "--name-only"]), "s1.txt");
    let after = s.state();
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn picks_a_merge_with_a_mainline_and_refuses_one_without() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        b.commit("base", files(&[("a.txt", "a\n")]))
            .branch("side", BranchOptions::checkout())
            .commit("x1", files(&[("x.txt", "x\n")]))
            .branch(
                "other",
                BranchOptions {
                    at: Some("base".to_owned()),
                    checkout: true,
                },
            )
            .commit("y1", files(&[("y.txt", "y\n")]))
            .merge(["side"], MergeOptions::label("merge").no_ff())
            .checkout("main", CheckoutOptions::default())
    });
    expect_err(
        pick(&s, &["merge"], &CherryPickRequest::default()),
        ErrorCode::InvalidArgument,
    );
    let r = expect_ok(pick(
        &s,
        &["merge"],
        &CherryPickRequest {
            mainline: Some(1),
            ..CherryPickRequest::default()
        },
    ));
    assert_eq!(r.value.outcome.status, RewriteStatus::Completed);
    assert_eq!(s.read("x.txt"), "x\n");
    expect_err(
        pick(
            &s,
            &["merge"],
            &CherryPickRequest {
                mainline: Some(0),
                ..CherryPickRequest::default()
            },
        ),
        ErrorCode::InvalidArgument,
    );
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn runs_a_multi_commit_plan_onto_head_reorder_squash_with_a_message_drop() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, sources);
    let before = s.state();
    let oids: Vec<String> = ["s1", "s2", "s3"].iter().map(|l| s.label(l)).collect();
    let plan = expect_ok(run(s.rw.cherry_pick.plan(
        s.session(),
        &oids,
        &CallOptions::default(),
    )));
    assert_eq!(
        plan.entries()
            .iter()
            .map(|e| e.subject().unwrap_or(""))
            .collect::<Vec<_>>(),
        ["s1", "s2", "s3"]
    );
    let edited = expect_ok(
        expect_ok(expect_ok(plan.move_entry(1, 0)).squash(1, Some("S2 and S1\n"))).drop(2),
    );
    let r = expect_ok(run(s.rw.cherry_pick.run_plan(
        s.session(),
        &edited,
        &RebaseRunOptions::default(),
    )));
    assert_eq!(r.value.status, RewriteStatus::Completed);
    assert_eq!(
        subjects(&s, &format!("{}..main", s.label("m1"))),
        ["S2 and S1"]
    );
    assert_eq!(s.read("s1.txt"), "one\n");
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_an_empty_selection_and_unknown_commits() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, sources);
    expect_err(
        run(s
            .rw
            .cherry_pick
            .plan(s.session(), &[], &CallOptions::default())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        run(s
            .rw
            .cherry_pick
            .pick(s.session(), &[], &CherryPickRequest::default())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        run(s.rw.cherry_pick.pick(
            s.session(),
            &["xyz".to_owned()],
            &CherryPickRequest::default(),
        )),
        ErrorCode::InvalidArgument,
    );
    expect_any_err(run(s.rw.cherry_pick.pick(
        s.session(),
        &["0".repeat(40)],
        &CherryPickRequest::default(),
    )));
    s.dispose();
}
