//! Merging on real repositories through the pipeline and the real M-29 engine: fast-forward and
//! merge commits, conflicts concluded or aborted, the merge preview against the actual merge,
//! fast-forwarding other branches, squash merges, each with undo and redo checked against
//! `observable_state` (port of `merge.int.test.ts`).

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
    MergeAnalyzeOptions, MergeRequest, RewriteHead, RewriteOperation, RewriteRefChange,
    RewriteStatus, RewriteUndoStep, SequenceStatus, StopReason,
};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, IsolatedGitEnv, RepoFixture, RepoFixtureBuilder,
    WorktreeOptions,
};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::FastForwardMode;
use support::{RewriteStack, expect_err, expect_ok, open_rewrite_stack, run};

fn open(
    env: &IsolatedGitEnv,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> RewriteStack {
    open_rewrite_stack(build(RepoFixture::in_env(env)))
}

fn files(pairs: &[(&str, &str)]) -> CommitOptions {
    CommitOptions::with_files(pairs.iter().map(|(p, c)| (*p, *c)))
}

/// main: a, b; feature (from a): f1, f2 touching other files.
fn diverged(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a",
        files(&[
            ("README.md", "hello\n"),
            ("shared.txt", "one\ntwo\nthree\n"),
        ]),
    )
    .branch("feature", BranchOptions::checkout())
    .commit("f1", files(&[("feature.txt", "feature\n")]))
    .commit("f2", files(&[("shared.txt", "one\ntwo\nthree\nfour\n")]))
    .checkout("main", CheckoutOptions::default())
    .commit("b", files(&[("main.txt", "main\n")]))
}

/// main and feature change the same line of shared.txt.
fn conflicting(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("a", files(&[("shared.txt", "base\n")]))
        .branch("feature", BranchOptions::checkout())
        .commit("f", files(&[("shared.txt", "feature side\n")]))
        .checkout("main", CheckoutOptions::default())
        .commit("m", files(&[("shared.txt", "main side\n")]))
}

fn ro() -> RunOptions {
    RunOptions::default()
}

fn merge(
    s: &RewriteStack,
    source: &str,
    o: &MergeRequest,
) -> gitaverse_kernel::Result<
    gitaverse_app_commands::CommandResult<gitaverse_app_rewrite::RewriteOutcome>,
> {
    run(s.rw.merge.merge(s.session(), source, o))
}

fn no_ff() -> MergeRequest {
    MergeRequest {
        ff: Some(FastForwardMode::No),
        ..MergeRequest::default()
    }
}

// --- merge ---

#[test]
#[ignore = "real-git"]
fn fast_forwards_when_possible_undo_puts_the_branch_back_redo_forward_again() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        b.commit("a", files(&[("a.txt", "a\n")]))
            .branch("feature", BranchOptions::checkout())
            .commit("f", files(&[("f.txt", "f\n")]))
            .checkout("main", CheckoutOptions::default())
    });
    let before = s.state();
    let r = expect_ok(merge(&s, "feature", &MergeRequest::default()));
    assert_eq!(r.value.status, RewriteStatus::FastForward);
    assert_eq!(r.value.pre.oid, Some(s.label("a")));
    assert_eq!(
        r.value.post,
        RewriteHead {
            ref_name: Some("refs/heads/main".to_owned()),
            oid: Some(s.label("f")),
        }
    );
    assert_eq!(
        r.value.refs,
        [RewriteRefChange {
            ref_name: "refs/heads/main".to_owned(),
            before: Some(s.label("a")),
            after: Some(s.label("f")),
        }]
    );
    let after = s.state();
    assert_eq!(after.refs["refs/heads/main"], s.label("f"));
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn makes_a_merge_commit_with_a_unicode_message_no_ff_undo_and_redo_round_trip() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    let before = s.state();
    let message = "Merge feature — ünïcødé ✓\n\nBody line.\n";
    let r = expect_ok(merge(
        &s,
        "feature",
        &MergeRequest {
            message: Some(message.to_owned()),
            ..no_ff()
        },
    ));
    assert_eq!(r.value.status, RewriteStatus::Merged);
    assert_eq!(s.git(&["log", "-1", "--format=%B"]), message.trim());
    assert!(
        s.git(&["rev-list", "--parents", "-1", "HEAD"])
            .contains(&s.label("f2"))
    );
    let after = s.state();
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_ff_only_when_diverged_non_fast_forward_changing_nothing() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    let before = s.state();
    expect_err(
        merge(
            &s,
            "feature",
            &MergeRequest {
                ff: Some(FastForwardMode::Only),
                ..MergeRequest::default()
            },
        ),
        ErrorCode::NonFastForward,
    );
    assert_eq!(s.state(), before);
    assert!(s.entries().is_empty());
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn reports_up_to_date_for_an_ancestor_and_undo_is_a_no_op() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    let before = s.state();
    let r = expect_ok(merge(&s, &s.label("a"), &MergeRequest::default()));
    assert_eq!(r.value.status, RewriteStatus::UpToDate);
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn stops_on_conflicts_the_undo_service_aborts_and_restores_the_state_before() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, conflicting);
    let before = s.state();
    let r = expect_ok(merge(&s, "feature", &MergeRequest::default()));
    assert_eq!(r.value.status, RewriteStatus::Stopped);
    assert_eq!(r.value.reason, Some(StopReason::Conflicts));
    assert_eq!(r.value.operation, Some(RewriteOperation::Merge));
    assert_eq!(
        r.value
            .conflicts
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["shared.txt"]
    );
    assert!(s.read("shared.txt").contains("<<<<<<<"));
    // The pipeline itself refuses undo while the merge is in progress.
    expect_err(s.undo(), ErrorCode::OperationInProgress);
    let step = expect_ok(run(s.rw.undo.next(s.session(), &CallOptions::default())));
    assert!(matches!(step, RewriteUndoStep::AbortThenUndo { .. }));
    let u = expect_ok(run(s.rw.undo.undo(s.session(), &CallOptions::default())));
    assert_eq!(u.aborted, Some(OperationKind::Merge));
    assert_eq!(u.entry.map(|e| e.entry_type), Some("merge".to_owned()));
    assert_eq!(s.state(), before);
    expect_err(s.undo(), ErrorCode::NotFound);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn a_conflicted_merge_concluded_with_continue_is_undone_through_its_entry() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, conflicting);
    let before = s.state();
    expect_ok(merge(&s, "feature", &MergeRequest::default()));
    s.write("shared.txt", "resolved\n");
    expect_ok(run(s.rw.conflicts.mark_resolved(
        s.session(),
        &["shared.txt".to_owned()],
        &ro(),
    )));
    let c = expect_ok(run(s.rw.merge.continue_operation(s.session(), &ro())));
    assert_eq!(c.value.status, SequenceStatus::Completed);
    assert!(!s.git(&["rev-list", "--count", "HEAD^@"]).is_empty());
    let u = expect_ok(run(s.rw.undo.undo(s.session(), &CallOptions::default())));
    assert_eq!(u.aborted, None);
    assert_eq!(u.entry.map(|e| e.entry_type), Some("merge".to_owned()));
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_undo_when_the_branch_moved_after_the_merge_undo_conflict_nothing_changes() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    expect_ok(merge(&s, "feature", &no_ff()));
    s.git(&["commit", "--allow-empty", "-q", "-m", "later"]);
    let moved = s.state();
    expect_err(s.undo(), ErrorCode::UndoConflict);
    assert_eq!(s.state(), moved);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn keeps_uncommitted_work_across_undo_reset_keep() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    expect_ok(merge(&s, "feature", &no_ff()));
    s.write("README.md", "work in progress\n");
    expect_ok(s.undo());
    assert_eq!(s.read("README.md"), "work in progress\n");
    assert_eq!(s.oid("HEAD"), s.label("b"));
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_unrelated_histories_unless_allowed() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        b.commit("a", files(&[("a.txt", "a\n")]))
            .orphan("other")
            .commit("o", files(&[("o.txt", "o\n")]))
            .checkout("main", CheckoutOptions::default())
    });
    expect_err(
        merge(&s, "other", &MergeRequest::default()),
        ErrorCode::UnrelatedHistories,
    );
    let r = expect_ok(merge(
        &s,
        "other",
        &MergeRequest {
            allow_unrelated_histories: true,
            ..MergeRequest::default()
        },
    ));
    assert_eq!(r.value.status, RewriteStatus::Merged);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn rejects_an_unknown_source_before_running_unknown_revision() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    expect_err(
        merge(&s, "no-such-branch", &MergeRequest::default()),
        ErrorCode::UnknownRevision,
    );
    s.dispose();
}

// --- merge preview ---

fn analyze(
    s: &RewriteStack,
    source: &str,
    ours: Option<&str>,
) -> gitaverse_app_rewrite::MergeAnalysis {
    expect_ok(run(s.rw.merge.analyze(
        s.session(),
        source,
        &MergeAnalyzeOptions {
            ours: ours.map(str::to_owned),
            call: CallOptions::default(),
        },
    )))
}

#[test]
#[ignore = "real-git"]
fn matches_the_actual_merge_same_tree_for_a_clean_merge() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    let a = analyze(&s, "feature", None);
    assert!(!a.up_to_date);
    assert!(!a.fast_forward);
    assert_eq!(
        a.merge_base.as_ref().map(|o| o.as_str().to_owned()),
        Some(s.label("a"))
    );
    let preview = a.preview.unwrap();
    assert!(preview.clean);
    expect_ok(merge(&s, "feature", &no_ff()));
    assert_eq!(s.git(&["rev-parse", "HEAD^{tree}"]), preview.tree.as_str());
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn predicts_the_conflicted_paths_of_the_actual_merge() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, conflicting);
    let before = s.state();
    let a = analyze(&s, "feature", None);
    let preview = a.preview.unwrap();
    assert!(!preview.clean);
    assert_eq!(
        preview
            .conflicts
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["shared.txt"]
    );
    assert_eq!(s.state(), before);
    let r = expect_ok(merge(&s, "feature", &MergeRequest::default()));
    assert_eq!(
        r.value
            .conflicts
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["shared.txt"]
    );
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn says_fast_forward_and_up_to_date_without_a_preview() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    let up = analyze(&s, &s.label("a"), None);
    assert!(up.up_to_date);
    assert!(up.preview.is_none());
    let ff = analyze(&s, "main", Some("feature~1"));
    assert!(!ff.fast_forward);
    let ff2 = analyze(&s, "main", Some(&s.label("a")));
    assert!(ff2.fast_forward);
    s.dispose();
}

// --- fast-forward ---

#[test]
#[ignore = "real-git"]
fn moves_a_branch_that_is_not_checked_out_undo_and_redo_with_compare_and_swap() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        b.commit("a", files(&[("a.txt", "a\n")]))
            .branch("behind", BranchOptions::default())
            .commit("b", files(&[("b.txt", "b\n")]))
    });
    let before = s.state();
    let r = expect_ok(run(s.rw.merge.fast_forward(
        s.session(),
        "main",
        Some("behind"),
        &ro(),
    )));
    assert_eq!(r.value.status, RewriteStatus::FastForward);
    let after = s.state();
    assert_eq!(after.refs["refs/heads/behind"], s.label("b"));
    assert_eq!(after.head, before.head);
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn fast_forwards_the_checked_out_branch_worktree_follows() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        b.commit("a", files(&[("a.txt", "a\n")]))
            .branch("ahead", BranchOptions::checkout())
            .commit("b", files(&[("b.txt", "b\n")]))
            .checkout("main", CheckoutOptions::default())
    });
    expect_ok(run(s.rw.merge.fast_forward(
        s.session(),
        "ahead",
        None,
        &ro(),
    )));
    assert_eq!(s.read("b.txt"), "b\n");
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_a_diverged_branch_non_fast_forward_and_a_branch_checked_out_elsewhere() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        diverged(b).worktree(
            "wt",
            WorktreeOptions {
                branch: Some("feature".to_owned()),
                detach: false,
            },
        )
    });
    expect_err(
        run(s
            .rw
            .merge
            .fast_forward(s.session(), "feature", Some("main"), &ro())),
        ErrorCode::NonFastForward,
    );
    expect_err(
        run(s
            .rw
            .merge
            .fast_forward(s.session(), "main", Some("feature"), &ro())),
        ErrorCode::PreconditionFailed,
    );
    s.dispose();
}

// --- squash merge ---

#[test]
#[ignore = "real-git"]
fn stages_the_changes_without_committing_undo_restores_index_and_files_redo_stages_again() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    let before = s.state();
    let r = expect_ok(run(s.rw.squash_merge.squash(
        s.session(),
        "feature",
        false,
        &ro(),
    )));
    assert_eq!(r.value.status, RewriteStatus::Squashed);
    assert_eq!(r.value.post, r.value.pre);
    assert_eq!(s.oid("HEAD"), s.label("b"));
    let mut staged: Vec<String> = s
        .git(&["diff", "--cached", "--name-only"])
        .split('\n')
        .map(str::to_owned)
        .collect();
    staged.sort();
    assert_eq!(staged, ["feature.txt", "shared.txt"]);
    let after = s.state();
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    assert_eq!(s.git(&["status", "--porcelain"]), "");
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn suggests_a_message_listing_the_squashed_commits() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    let m = expect_ok(run(s.rw.squash_merge.suggested_message(
        s.session(),
        "feature",
        &CallOptions::default(),
    )));
    assert_eq!(m, "Squashed merge of feature\n\n* f1\n* f2\n");
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_undo_when_a_squashed_file_was_edited_afterwards() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, diverged);
    expect_ok(run(s.rw.squash_merge.squash(
        s.session(),
        "feature",
        false,
        &ro(),
    )));
    s.write("feature.txt", "edited\n");
    expect_err(s.undo(), ErrorCode::UndoConflict);
    assert_eq!(s.read("feature.txt"), "edited\n");
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn a_conflicted_squash_merge_is_undone_too_no_operation_in_progress() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, conflicting);
    let before = s.state();
    let r = expect_ok(run(s.rw.squash_merge.squash(
        s.session(),
        "feature",
        false,
        &ro(),
    )));
    assert_eq!(r.value.status, RewriteStatus::Stopped);
    assert_eq!(r.value.operation, Some(RewriteOperation::None));
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    s.dispose();
}
