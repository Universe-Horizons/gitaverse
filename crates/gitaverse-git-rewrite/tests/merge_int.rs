//! `MergePort` on real git: fast-forward modes, squash, messages, refusals and merge-tree
//! previews. Port of `rewrite/merge.int.test.ts`; every test builds its own isolated
//! environment.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test helpers fail like assertions; plain emptiness assertions as in TS"
)]

mod support;

use gitaverse_domain::{ConflictKind, RepositoryOperationState};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, InitOptions, IsolatedGitEnv, RepoFixture,
    RepoFixtureBuilder,
};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{FastForwardMode, MergeOptions, MergeOutcome, StopReason};
use support::{
    build, build_scenario, code, conflict_scenario, expect_err, git_fail, git_text, info_of,
    int_stack, o, oid, rev, run, unwrap,
};

fn commit(path: &str, content: &str) -> CommitOptions {
    CommitOptions::with_files([(path, content)])
}

/// main: base; feature: base + f1 (fast-forwardable).
fn linear(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", commit("a.txt", "a\n"))
        .branch("feature", BranchOptions::checkout())
        .commit("f1", commit("b.txt", "b\n"))
        .checkout("main", CheckoutOptions::default())
}

/// main and feature both moved on, without conflicts.
fn diverged(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    linear(b).commit("m1", commit("c.txt", "c\n"))
}

/// main: a.txt; an unrelated `other` branch with o.txt.
fn unrelated(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", commit("a.txt", "a\n"))
        .orphan("other")
        .commit("o1", commit("o.txt", "o\n"))
        .checkout("main", CheckoutOptions::default())
}

fn merge(source: &str, ff: FastForwardMode) -> MergeOptions {
    MergeOptions::new(rev(source), ff)
}

// merge

#[test]
#[ignore = "real-git"]
fn fast_forwards_with_ff_auto() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, linear);
    let info = info_of(&repo, "m");
    let out = unwrap(run(stack.engine.merge.merge(
        &info,
        &merge("feature", FastForwardMode::Auto),
        &o(),
    )));
    assert_eq!(
        out,
        MergeOutcome::FastForward {
            head: Some(oid(repo.oid("f1")))
        }
    );
    assert_eq!(git_text(&repo, &["rev-parse", "main"]), repo.oid("f1"));
}

#[test]
#[ignore = "real-git"]
fn fast_forwards_with_ff_only_and_accepts_a_full_ref_name() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, linear);
    let info = info_of(&repo, "m");
    let out = unwrap(run(stack.engine.merge.merge(
        &info,
        &merge("refs/heads/feature", FastForwardMode::Only),
        &o(),
    )));
    assert_eq!(
        out,
        MergeOutcome::FastForward {
            head: Some(oid(repo.oid("f1")))
        }
    );
}

#[test]
#[ignore = "real-git"]
fn creates_a_merge_commit_with_ff_no_and_the_given_message_never_in_argv() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, linear);
    let info = info_of(&repo, "m");
    let message = "Merge feature --into main\n\n#42 body with \"quotes\" and $(echo no)\n";
    let before = stack.spawner.spawned_count();
    let out = unwrap(run(stack.engine.merge.merge(
        &info,
        &MergeOptions {
            message: Some(message.to_owned()),
            ..merge("feature", FastForwardMode::No)
        },
        &o(),
    )));
    let MergeOutcome::Merged { head: Some(head) } = out else {
        panic!("expected merged, got {out:?}");
    };
    let parents = git_text(&repo, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(
        parents.split(' ').collect::<Vec<_>>(),
        [head.as_str(), repo.oid("base"), repo.oid("f1")]
    );
    assert_eq!(
        git_text(&repo, &["log", "-1", "--format=%B"]),
        message.trim()
    );
    let argv: Vec<String> = stack
        .spawner
        .spawned_args()
        .into_iter()
        .skip(before)
        .flatten()
        .collect();
    assert!(!argv.iter().any(|a| a.contains("quotes")));
    let dir = repo.git_dir().join("gitaverse");
    let leftovers: Vec<_> = if dir.exists() {
        std::fs::read_dir(&dir).unwrap().collect()
    } else {
        Vec::new()
    };
    assert!(leftovers.is_empty());
}

#[test]
#[ignore = "real-git"]
fn merges_diverged_branches_with_git_default_message_and_no_editor() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, diverged);
    let info = info_of(&repo, "m");
    let out = unwrap(run(stack.engine.merge.merge(
        &info,
        &merge("feature", FastForwardMode::Auto),
        &o(),
    )));
    assert!(matches!(out, MergeOutcome::Merged { .. }));
    assert_eq!(
        git_text(&repo, &["log", "-1", "--format=%s"]),
        "Merge branch 'feature'"
    );
}

#[test]
#[ignore = "real-git"]
fn reports_up_to_date() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, |b| {
        linear(b).checkout("feature", CheckoutOptions::default())
    });
    let info = info_of(&repo, "m");
    let out = unwrap(run(stack.engine.merge.merge(
        &info,
        &merge("main", FastForwardMode::Auto),
        &o(),
    )));
    assert_eq!(
        out,
        MergeOutcome::UpToDate {
            head: Some(oid(repo.oid("f1")))
        }
    );
}

#[test]
#[ignore = "real-git"]
fn refuses_ff_only_on_diverged_branches_with_non_fast_forward_changing_nothing() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, diverged);
    let info = info_of(&repo, "m");
    let before = repo.state().unwrap();
    let r = run(stack
        .engine
        .merge
        .merge(&info, &merge("feature", FastForwardMode::Only), &o()));
    assert_eq!(code(&r), "NonFastForward");
    assert_eq!(repo.state().unwrap(), before);
}

#[test]
#[ignore = "real-git"]
fn squashes_stages_the_changes_commits_nothing_leaves_no_merge_state() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, diverged);
    let info = info_of(&repo, "m");
    let out = unwrap(run(stack.engine.merge.merge(
        &info,
        &MergeOptions {
            squash: true,
            ..merge("feature", FastForwardMode::Auto)
        },
        &o(),
    )));
    assert_eq!(
        out,
        MergeOutcome::Squashed {
            head: Some(oid(repo.oid("m1")))
        }
    );
    assert_eq!(
        git_text(&repo, &["diff", "--cached", "--name-only"]),
        "b.txt"
    );
    assert_eq!(
        unwrap(run(stack.engine.sequencer.state(&info, &o()))).operation,
        RepositoryOperationState::None
    );
}

#[test]
#[ignore = "real-git"]
fn a_conflicted_squash_stops_with_conflicts_but_no_operation() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build_scenario(&env, "content");
    let info = info_of(&repo, "m");
    let out = unwrap(run(stack.engine.merge.merge(
        &info,
        &MergeOptions {
            squash: true,
            ..merge("theirs", FastForwardMode::Auto)
        },
        &o(),
    )));
    let MergeOutcome::Stopped(stopped) = out else {
        panic!("expected stopped, got {out:?}");
    };
    assert_eq!(stopped.operation, RepositoryOperationState::None);
    assert_eq!(stopped.reason, StopReason::Conflicts);
    let paths: Vec<&str> = stopped.conflicts.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, ["f.txt"]);
}

#[test]
#[ignore = "real-git"]
fn refuses_local_changes_that_would_be_overwritten_changing_nothing() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, linear);
    let info = info_of(&repo, "m");
    repo.write_file("b.txt", "untracked in the way\n").unwrap();
    let r = run(stack
        .engine
        .merge
        .merge(&info, &merge("feature", FastForwardMode::Auto), &o()));
    assert_eq!(code(&r), "WouldOverwrite");
    assert_eq!(git_text(&repo, &["rev-parse", "HEAD"]), repo.oid("base"));
}

#[test]
#[ignore = "real-git"]
fn refuses_unrelated_histories_unless_allowed() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, unrelated);
    let info = info_of(&repo, "m");
    let r = run(stack
        .engine
        .merge
        .merge(&info, &merge("other", FastForwardMode::Auto), &o()));
    assert_eq!(code(&r), "UnrelatedHistories");
    let ok2 = unwrap(run(stack.engine.merge.merge(
        &info,
        &MergeOptions {
            allow_unrelated_histories: true,
            ..merge("other", FastForwardMode::Auto)
        },
        &o(),
    )));
    assert!(matches!(ok2, MergeOutcome::Merged { .. }));
    assert_eq!(git_text(&repo, &["ls-files"]), "a.txt\no.txt");
}

#[test]
#[ignore = "real-git"]
fn reports_an_unknown_source_as_unknown_revision() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, linear);
    let info = info_of(&repo, "m");
    let r =
        run(stack
            .engine
            .merge
            .merge(&info, &merge("no-such-branch", FastForwardMode::Auto), &o()));
    assert_eq!(code(&r), "UnknownRevision");
}

#[test]
#[ignore = "real-git"]
fn refuses_to_start_while_conflicts_are_unresolved_nothing_changes() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, |b| {
        conflict_scenario(b, "content").branch("other", BranchOptions::default())
    });
    let info = info_of(&repo, "m");
    git_fail(&repo, &["merge", "theirs"]);
    let r = run(stack
        .engine
        .merge
        .merge(&info, &merge("other", FastForwardMode::No), &o()));
    assert!(
        ["OperationInProgress", "Conflict"].contains(&code(&r).as_str()),
        "{r:?}"
    );
    assert!(matches!(
        unwrap(run(stack.engine.sequencer.state(&info, &o()))).operation,
        RepositoryOperationState::Merge { .. }
    ));
}

#[test]
#[ignore = "real-git"]
fn no_verify_skips_the_pre_merge_commit_hook() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, |b| {
        linear(b).hook("pre-merge-commit", "echo refused >&2", 1)
    });
    let info = info_of(&repo, "m");
    let refused = unwrap(run(stack.engine.merge.merge(
        &info,
        &merge("feature", FastForwardMode::No),
        &o(),
    )));
    let MergeOutcome::Stopped(stopped) = refused else {
        panic!("expected stopped, got {refused:?}");
    };
    assert_eq!(stopped.reason, StopReason::Hook);
    assert!(stopped.conflicts.is_empty());
    unwrap(run(stack.engine.sequencer.abort(&info, &o())));
    assert_eq!(git_text(&repo, &["rev-parse", "HEAD"]), repo.oid("base"));
    let out = unwrap(run(stack.engine.merge.merge(
        &info,
        &MergeOptions {
            no_verify: true,
            ..merge("feature", FastForwardMode::No)
        },
        &o(),
    )));
    assert!(matches!(out, MergeOutcome::Merged { .. }));
}

// merge-tree preview

#[test]
#[ignore = "real-git"]
fn previews_a_clean_merge_without_touching_refs_index_or_worktree() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, diverged);
    let info = info_of(&repo, "m");
    let before = repo.state().unwrap();
    let p = unwrap(run(stack.engine.merge.preview(
        &info,
        None,
        &rev("main"),
        &rev("feature"),
        &o(),
    )));
    assert!(p.clean);
    assert!(p.conflicts.is_empty());
    assert_eq!(
        git_text(&repo, &["ls-tree", "--name-only", p.tree.as_str()]),
        "a.txt\nb.txt\nc.txt"
    );
    assert_eq!(repo.state().unwrap(), before);
}

#[test]
#[ignore = "real-git"]
fn previews_conflicts_with_stages_and_messages() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build_scenario(&env, "rename-rename");
    let info = info_of(&repo, "m");
    let before = repo.state().unwrap();
    let p = unwrap(run(stack.engine.merge.preview(
        &info,
        None,
        &rev("main"),
        &rev("theirs"),
        &o(),
    )));
    assert!(!p.clean);
    let got: Vec<(&str, ConflictKind)> = p
        .conflicts
        .iter()
        .map(|c| (c.path.as_str(), c.kind))
        .collect();
    assert_eq!(
        got,
        [
            ("f.txt", ConflictKind::BothDeleted),
            ("ours.txt", ConflictKind::AddedByUs),
            ("theirs.txt", ConflictKind::AddedByThem),
        ]
    );
    assert!(
        p.messages
            .iter()
            .any(|m| m.message_type.starts_with("CONFLICT (rename/rename)"))
    );
    assert_eq!(repo.state().unwrap(), before);
}

#[test]
#[ignore = "real-git"]
fn agrees_with_a_real_merge_on_every_conflict_path() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build_scenario(&env, "content");
    let info = info_of(&repo, "m");
    let p = unwrap(run(stack.engine.merge.preview(
        &info,
        None,
        &rev("main"),
        &rev("theirs"),
        &o(),
    )));
    git_fail(&repo, &["merge", "theirs"]);
    let real = unwrap(run(stack.engine.conflicts.list(&info, &o())));
    assert_eq!(p.conflicts, real);
}

#[test]
#[ignore = "real-git"]
fn honours_an_explicit_merge_base() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build_scenario(&env, "content");
    let info = info_of(&repo, "m");
    let preview = run(stack.engine.merge.preview(
        &info,
        Some(&rev("theirs")),
        &rev("main"),
        &rev("theirs"),
        &o(),
    ));
    // `merge-tree --merge-base` needs git 2.40; the engine refuses it on older git (TS runs
    // this case without a version check, so it fails on git 2.39).
    let git = env.git_program().to_string_lossy().into_owned();
    if !gitaverse_git_fixtures::git_satisfies(">=2.40", Some(&git)) {
        assert_eq!(code(&preview), "Unsupported");
        return;
    }
    // With theirs as the base, merging main and theirs is just main's change: clean.
    let p = unwrap(preview);
    assert!(p.clean);
    assert_eq!(
        git_text(&repo, &["rev-parse", &format!("{}:f.txt", p.tree)]),
        git_text(&repo, &["rev-parse", "main:f.txt"])
    );
}

#[test]
#[ignore = "real-git"]
fn reports_unrelated_histories_and_unknown_revisions() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, unrelated);
    let info = info_of(&repo, "m");
    let u = run(stack
        .engine
        .merge
        .preview(&info, None, &rev("main"), &rev("other"), &o()));
    assert_eq!(code(&u), "UnrelatedHistories");
    let n = run(stack
        .engine
        .merge
        .preview(&info, None, &rev("main"), &rev("nope"), &o()));
    assert!(n.is_err());
}

#[test]
#[ignore = "real-git"]
fn works_in_a_bare_repository_conflict_prevention_after_fetch() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build_scenario(&env, "content");
    let bare = RepoFixture::in_env(&env)
        .init(InitOptions {
            bare: Some(true),
            ..InitOptions::default()
        })
        .build()
        .unwrap();
    let bare_path = bare.path().to_string_lossy().into_owned();
    repo.git(&["push", "-q", &bare_path, "main", "theirs"])
        .unwrap();
    let p = unwrap(run(stack.engine.merge.preview(
        &info_of(&bare, "bare"),
        None,
        &rev("main"),
        &rev("theirs"),
        &o(),
    )));
    assert!(!p.clean);
    let paths: Vec<&str> = p.conflicts.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, ["f.txt"]);
}

#[test]
#[ignore = "real-git"]
fn is_cancelled_by_an_aborted_signal() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, diverged);
    let info = info_of(&repo, "m");
    let opts = CallOptions::default();
    opts.cancel.cancel();
    let r = run(stack
        .engine
        .merge
        .preview(&info, None, &rev("main"), &rev("feature"), &opts));
    expect_err(r, ErrorCode::Cancelled);
}
