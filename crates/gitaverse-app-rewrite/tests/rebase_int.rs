//! Rebasing on real repositories: plain and interactive rebases through the pipeline and the
//! real M-29 engine, plans round-tripping through real `git rebase -i`, stops (edit, conflicts)
//! with continue/abort, reword and drop from the graph, ranges, the root, autostash and
//! `--update-refs`, each with undo (journal + `ORIG_HEAD` + abort-if-in-progress) and redo (port
//! of `rebase.int.test.ts`).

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
    BannerActions, ConflictResolution, ConflictSides, FixupOptions, FromTodoOptions, PlanEntry,
    RebasePlan, RebasePlanOptions, RebaseRange, RebaseRunOptions, RewriteOperation, RewriteStatus,
    RewriteTarget, SequenceStatus, StopReason,
};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, IsolatedGitEnv, MergeOptions, RepoFixture,
    RepoFixtureBuilder,
};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{AutostashOutcome, RebaseCommitAction};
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

/// main: base, m1; topic (from base): t1, t2, t3 on separate files.
fn topic(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", files(&[("README.md", "readme\n")]))
        .branch("topic", BranchOptions::checkout())
        .commit("t1", files(&[("t1.txt", "one\n")]))
        .commit("t2", files(&[("t2.txt", "two\n")]))
        .commit("t3", files(&[("t3.txt", "three\n")]))
        .checkout("main", CheckoutOptions::default())
        .commit("m1", files(&[("m1.txt", "main\n")]))
        .checkout("topic", CheckoutOptions::default())
}

/// topic's t1 and main's m1 change the same line.
fn clashing(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", files(&[("shared.txt", "base\n")]))
        .branch("topic", BranchOptions::checkout())
        .commit("t1", files(&[("shared.txt", "topic\n")]))
        .commit("t2", files(&[("other.txt", "other\n")]))
        .checkout("main", CheckoutOptions::default())
        .commit("m1", files(&[("shared.txt", "main\n")]))
        .checkout("topic", CheckoutOptions::default())
}

fn subjects(s: &RewriteStack, range: &str) -> Vec<String> {
    s.git(&["log", "--reverse", "--format=%s", range])
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn ro() -> RunOptions {
    RunOptions::default()
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn upstream(u: &str) -> RebaseRange {
    RebaseRange::upstream(u)
}

fn rebase(
    s: &RewriteStack,
    range: &RebaseRange,
    o: &RebaseRunOptions,
) -> gitaverse_kernel::Result<
    gitaverse_app_commands::CommandResult<gitaverse_app_rewrite::RewriteOutcome>,
> {
    run(s.rw.rebase.rebase(s.session(), range, o))
}

fn plan(s: &RewriteStack) -> RebasePlan {
    expect_ok(run(s.rw.rebase.plan(
        s.session(),
        &upstream("main"),
        &RebasePlanOptions::default(),
    )))
}

fn run_plan(
    s: &RewriteStack,
    p: &RebasePlan,
) -> gitaverse_kernel::Result<
    gitaverse_app_commands::CommandResult<gitaverse_app_rewrite::RewriteOutcome>,
> {
    run(s
        .rw
        .rebase
        .run(s.session(), p, &RebaseRunOptions::default()))
}

fn subjects_of(p: &RebasePlan) -> Vec<String> {
    p.entries()
        .iter()
        .map(|e| e.subject().unwrap_or("").to_owned())
        .collect()
}

// --- plain rebase ---

#[test]
#[ignore = "real-git"]
fn replays_the_branch_onto_main_undo_restores_the_branch_redo_moves_it_again() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    let before = s.state();
    let r = expect_ok(rebase(&s, &upstream("main"), &RebaseRunOptions::default()));
    assert_eq!(r.value.status, RewriteStatus::Completed);
    assert_eq!(
        r.value.target,
        RewriteTarget {
            ref_name: Some("refs/heads/topic".to_owned()),
            before: s.label("t3"),
        }
    );
    assert_eq!(subjects(&s, "main..topic"), ["t1", "t2", "t3"]);
    assert_eq!(s.git(&["merge-base", "main", "topic"]), s.label("m1"));
    let after = s.state();
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn reports_up_to_date_when_nothing_is_to_replay() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    expect_ok(rebase(&s, &upstream("main"), &RebaseRunOptions::default()));
    let again = expect_ok(rebase(&s, &upstream("main"), &RebaseRunOptions::default()));
    assert_eq!(again.value.status, RewriteStatus::UpToDate);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_a_dirty_tree_without_autostash_autostash_keeps_the_changes() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    s.write("README.md", "dirty\n");
    expect_err(
        rebase(
            &s,
            &upstream("main"),
            &RebaseRunOptions {
                autostash: Some(false),
                ..RebaseRunOptions::default()
            },
        ),
        ErrorCode::UnstagedChanges,
    );
    let r = expect_ok(rebase(
        &s,
        &upstream("main"),
        &RebaseRunOptions {
            autostash: Some(true),
            ..RebaseRunOptions::default()
        },
    ));
    assert_eq!(r.value.status, RewriteStatus::Completed);
    assert_eq!(r.value.autostash, Some(AutostashOutcome::Applied));
    assert_eq!(s.read("README.md"), "dirty\n");
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn rebases_a_range_of_another_branch_onto_main_to_undo_returns_to_the_old_branch() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        topic(b).checkout("main", CheckoutOptions::default())
    });
    let before = s.state();
    let r = expect_ok(rebase(
        &s,
        &RebaseRange {
            onto: Some("main".to_owned()),
            from: Some(s.label("t1")),
            to: Some("topic".to_owned()),
            ..RebaseRange::default()
        },
        &RebaseRunOptions::default(),
    ));
    assert_eq!(r.value.status, RewriteStatus::Completed);
    assert_eq!(r.value.post.ref_name.as_deref(), Some("refs/heads/topic"));
    assert_eq!(subjects(&s, "main..topic"), ["t2", "t3"]);
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn moves_stacked_branches_with_update_refs_undo_restores_both() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        topic(b).branch("stacked", BranchOptions::at("t2"))
    });
    let before = s.state();
    expect_ok(rebase(
        &s,
        &upstream("main"),
        &RebaseRunOptions {
            update_refs: true,
            ..RebaseRunOptions::default()
        },
    ));
    let after = s.state();
    assert_ne!(after.refs["refs/heads/stacked"], s.label("t2"));
    assert_eq!(subjects(&s, "main..stacked"), ["t1", "t2"]);
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn warns_when_the_rebase_rewrites_published_commits() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    s.git(&["update-ref", "refs/remotes/origin/topic", &s.label("t2")]);
    let r = expect_ok(rebase(&s, &upstream("main"), &RebaseRunOptions::default()));
    assert!(
        r.warnings
            .iter()
            .any(|w| w.code == "rewrite.rewritesPublished")
    );
    s.dispose();
}

// --- plans and real rebase -i ---

#[cfg(unix)]
fn editor_script(env: &IsolatedGitEnv, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = env.root().join(format!("{name}.sh"));
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

/// Runs `git <args>` with `GIT_SEQUENCE_EDITOR` set to `editor`. The fixture environment pins
/// the variable (no editor ever opens), which `-c sequence.editor` cannot override, so a shell
/// alias sets it for the one command.
#[cfg(unix)]
fn with_sequence_editor(s: &RewriteStack, editor: &str, args: &[&str], expect_fail: bool) {
    let alias =
        "!f() { GIT_SEQUENCE_EDITOR=\"$1\"; export GIT_SEQUENCE_EDITOR; shift; git \"$@\"; }; f";
    let alias_arg = format!("alias.with-editor={alias}");
    let mut all = vec!["-c", alias_arg.as_str(), "with-editor", editor];
    all.extend_from_slice(args);
    let o = gitaverse_git_fixtures::GitCallOptions {
        expect_fail,
        ..gitaverse_git_fixtures::GitCallOptions::default()
    };
    s.git_with(&all, &o);
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn plan_equals_the_todo_git_writes_for_the_same_range() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    let p = plan(&s);
    assert!(p.is_plain());
    assert_eq!(subjects_of(&p), ["t1", "t2", "t3"]);
    let out = env.root().join("todo-capture");
    let editor = editor_script(
        &env,
        "capture",
        &format!("cp \"$1\" \"{}\"\nexit 1", out.to_string_lossy()),
    );
    with_sequence_editor(&s, &editor, &["rebase", "-i", "main"], true);
    let text = std::fs::read_to_string(&out).unwrap();
    let oids: Vec<String> = p
        .entries()
        .iter()
        .filter_map(|e| e.oid().map(str::to_owned))
        .collect();
    let parsed = expect_ok(RebasePlan::from_todo(
        &text,
        &FromTodoOptions::expanding(move |prefix| {
            oids.iter().find(|o| o.starts_with(prefix)).cloned()
        }),
    ));
    assert!(parsed.equals(&p));
    assert_eq!(s.git(&["status", "--porcelain"]), "");
    s.dispose();
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn the_plan_s_todo_text_run_by_git_gives_the_same_history_as_the_service() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    let p = plan(&s);
    // t3 first, t1 dropped, t2 folded into t3 (fixup keeps t3's message).
    let edited = expect_ok(
        expect_ok(expect_ok(p.move_entry(2, 0)).drop(1)).fixup(2, &FixupOptions::default()),
    );
    assert_eq!(
        edited
            .entries()
            .iter()
            .map(PlanEntry::action)
            .collect::<Vec<_>>(),
        ["pick", "drop", "fixup"]
    );
    let todo_file = env.root().join("plan-todo");
    std::fs::write(&todo_file, edited.to_todo()).unwrap();
    let editor = editor_script(
        &env,
        "feed",
        &format!("cp \"{}\" \"$1\"", todo_file.to_string_lossy()),
    );
    s.git(&["branch", "via-git", "topic"]);
    s.git(&["checkout", "-q", "via-git"]);
    with_sequence_editor(&s, &editor, &["rebase", "-i", "main"], false);
    s.git(&["checkout", "-q", "topic"]);
    let r = expect_ok(run_plan(&s, &edited));
    assert_eq!(r.value.status, RewriteStatus::Completed);
    assert_eq!(subjects(&s, "main..topic"), subjects(&s, "main..via-git"));
    assert_eq!(
        s.git(&["rev-parse", "topic^{tree}"]),
        s.git(&["rev-parse", "via-git^{tree}"])
    );
    assert_eq!(subjects(&s, "main..topic"), ["t3"]);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn runs_reword_squash_with_a_new_message_exec_and_pick() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    let mut p = expect_ok(plan(&s).reword(0, "T1 reworded ✓\n\nWith a body.\n"));
    p = expect_ok(p.squash(1, Some("T1+T2 together\n\nSquashed body ✓\n")));
    p = expect_ok(p.insert(
        2,
        PlanEntry::Exec {
            command: "test -f t2.txt".to_owned(),
        },
    ));
    assert!(!p.is_plain());
    let r = expect_ok(run_plan(&s, &p));
    assert_eq!(r.value.status, RewriteStatus::Completed);
    assert_eq!(subjects(&s, "main..topic"), ["T1+T2 together", "t3"]);
    assert_eq!(
        s.git(&["log", "--format=%B", "-1", "topic~1"]),
        "T1+T2 together\n\nSquashed body ✓"
    );
    assert!(
        s.git(&["ls-tree", "--name-only", "topic~1"])
            .contains("t2.txt")
    );
    expect_ok(s.undo());
    assert_eq!(s.oid("topic"), s.label("t3"));
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn fixup_c_keeps_the_fixup_commit_message_a_failing_exec_stops() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    let p = expect_ok(
        expect_ok(plan(&s).fixup(
            1,
            &FixupOptions {
                message: None,
                keep_message: true,
            },
        ))
        .insert(
            3,
            PlanEntry::Exec {
                command: "false".to_owned(),
            },
        ),
    );
    let r = expect_ok(run_plan(&s, &p));
    assert_eq!(r.value.status, RewriteStatus::Stopped);
    assert_eq!(r.value.reason, Some(StopReason::Exec));
    expect_ok(run(s.rw.operation_state.continue_operation(
        s.session(),
        None,
        &ro(),
    )));
    assert_eq!(subjects(&s, "main..topic"), ["t2", "t3"]);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_an_invalid_plan_before_running_invalid_argument_changing_nothing() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    let p = plan(&s);
    let bad = expect_ok(p.set_action(0, RebaseCommitAction::Squash));
    let state = s.state();
    expect_err(run_plan(&s, &bad), ErrorCode::InvalidArgument);
    assert_eq!(s.state(), state);
    let no_range = RebasePlan::of(p.entries(), None);
    expect_err(run_plan(&s, &no_range), ErrorCode::InvalidArgument);
    s.dispose();
}

// --- stops ---

#[test]
#[ignore = "real-git"]
fn stops_at_edit_continues_and_undo_finds_the_conclusion_through_orig_head() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    let before = s.state();
    let r = expect_ok(run_plan(&s, &expect_ok(plan(&s).edit(1))));
    assert_eq!(r.value.status, RewriteStatus::Stopped);
    assert_eq!(r.value.reason, Some(StopReason::Edit));
    let banner = expect_ok(run(s.rw.operation_state.get(s.session(), &none())));
    assert_eq!(banner.kind, RewriteOperation::Rebase);
    assert_eq!(
        banner.actions,
        BannerActions {
            continue_operation: true,
            skip: true,
            abort: true,
        }
    );
    assert_eq!(banner.sides.theirs, "topic");
    let c = expect_ok(run(s.rw.rebase.continue_operation(s.session(), &ro())));
    assert_eq!(c.value.status, SequenceStatus::Completed);
    assert_eq!(subjects(&s, "main..topic"), ["t1", "t2", "t3"]);
    let u = expect_ok(run(s.rw.undo.undo(s.session(), &none())));
    assert_eq!(u.aborted, None);
    assert_eq!(u.entry.map(|e| e.entry_type), Some("rebase".to_owned()));
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn stops_on_conflicts_undo_aborts_the_rebase_and_restores_everything() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clashing);
    let before = s.state();
    let r = expect_ok(rebase(&s, &upstream("main"), &RebaseRunOptions::default()));
    assert_eq!(r.value.status, RewriteStatus::Stopped);
    assert_eq!(r.value.reason, Some(StopReason::Conflicts));
    assert_eq!(
        r.value
            .conflicts
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["shared.txt"]
    );
    let list = expect_ok(run(s.rw.conflicts.list(s.session(), &none())));
    // During a rebase "ours" is the branch rebased onto, "theirs" the replayed branch.
    assert_eq!(
        list.sides,
        ConflictSides {
            ours: "main".to_owned(),
            theirs: "topic".to_owned(),
        }
    );
    let banner = expect_ok(run(s.rw.operation_state.get(s.session(), &none())));
    assert!(!banner.actions.continue_operation);
    let u = expect_ok(run(s.rw.undo.undo(s.session(), &none())));
    assert_eq!(u.aborted, Some(OperationKind::Rebase));
    assert_eq!(u.entry.map(|e| e.entry_type), Some("rebase".to_owned()));
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn resolves_a_conflict_continues_to_the_end_and_undo_restores_the_branch() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clashing);
    let before = s.state();
    expect_ok(rebase(&s, &upstream("main"), &RebaseRunOptions::default()));
    expect_ok(run(s.rw.conflicts.resolve(
        s.session(),
        "shared.txt",
        &ConflictResolution::Text("both\n".to_owned()),
        &ro(),
    )));
    let c = expect_ok(run(s.rw.operation_state.continue_operation(
        s.session(),
        Some(OperationKind::Rebase),
        &ro(),
    )));
    assert_eq!(c.value.status, SequenceStatus::Completed);
    assert_eq!(s.read("shared.txt"), "both\n");
    expect_ok(run(s.rw.undo.undo(s.session(), &none())));
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn skips_the_conflicting_commit() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clashing);
    expect_ok(rebase(&s, &upstream("main"), &RebaseRunOptions::default()));
    let k = expect_ok(run(s.rw.rebase.skip(s.session(), &ro())));
    assert_eq!(k.value.status, SequenceStatus::Completed);
    assert_eq!(subjects(&s, "main..topic"), ["t2"]);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn a_stopped_rebase_cannot_be_redone() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clashing);
    expect_ok(rebase(&s, &upstream("main"), &RebaseRunOptions::default()));
    expect_ok(run(s.rw.undo.undo(s.session(), &none())));
    expect_err(s.redo(), ErrorCode::PreconditionFailed);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_continue_with_the_wrong_expected_operation_stale() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clashing);
    expect_ok(rebase(&s, &upstream("main"), &RebaseRunOptions::default()));
    expect_err(
        run(s.rw.merge.continue_operation(s.session(), &ro())),
        ErrorCode::Stale,
    );
    expect_ok(run(s.rw.rebase.abort(s.session(), &ro())));
    expect_err(
        run(s.rw.rebase.abort(s.session(), &ro())),
        ErrorCode::PreconditionFailed,
    );
    s.dispose();
}

// --- graph edits (F-095) ---

fn reword(
    s: &RewriteStack,
    oid: &str,
    message: &str,
) -> gitaverse_kernel::Result<
    gitaverse_app_commands::CommandResult<gitaverse_app_rewrite::RewriteOutcome>,
> {
    run(s
        .rw
        .rebase
        .reword(s.session(), oid, message, &RebaseRunOptions::default()))
}

#[test]
#[ignore = "real-git"]
fn rewords_a_middle_commit_descendants_are_replayed_undo_restores() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    let before = s.state();
    let r = expect_ok(reword(&s, &s.label("t2"), "Second ✓\n"));
    assert_eq!(r.value.status, RewriteStatus::Completed);
    assert_eq!(
        subjects(&s, &format!("{}..topic", s.label("base"))),
        ["t1", "Second ✓", "t3"]
    );
    assert_eq!(s.oid("topic~2"), s.label("t1"));
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn rewords_the_root_commit_and_head_itself() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    expect_ok(reword(&s, &s.label("base"), "Root\n"));
    assert_eq!(subjects(&s, "topic")[0], "Root");
    let head = s.oid("HEAD");
    expect_ok(reword(&s, &head, "Last\n"));
    assert_eq!(s.git(&["log", "-1", "--format=%s"]), "Last");
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn drops_commits_from_the_history() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, topic);
    expect_ok(run(s.rw.rebase.drop(
        s.session(),
        &[s.label("t3"), s.label("t1")],
        &RebaseRunOptions::default(),
    )));
    assert_eq!(subjects(&s, &format!("{}..topic", s.label("base"))), ["t2"]);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_commits_outside_head_merges_and_merges_in_between() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        topic(b)
            .checkout("main", CheckoutOptions::default())
            .merge(["topic"], MergeOptions::label("merge").no_ff())
            .commit("after", files(&[("after.txt", "x\n")]))
    });
    let state = s.state();
    // A merge lies between these commits and HEAD.
    expect_err(
        reword(&s, &s.label("m1"), "x\n"),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        reword(&s, &s.label("base"), "x\n"),
        ErrorCode::PreconditionFailed,
    );
    // The merge itself.
    expect_err(
        reword(&s, &s.label("merge"), "m\n"),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        run(s
            .rw
            .rebase
            .drop(s.session(), &[], &RebaseRunOptions::default())),
        ErrorCode::InvalidArgument,
    );
    s.git(&["checkout", "-q", "topic"]);
    // Not in the history of HEAD.
    expect_err(
        reword(&s, &s.label("m1"), "m\n"),
        ErrorCode::PreconditionFailed,
    );
    expect_err(reword(&s, "not-an-oid", "m\n"), ErrorCode::InvalidArgument);
    assert_eq!(s.state().refs, state.refs);
    s.dispose();
}
