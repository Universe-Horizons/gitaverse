//! Gitflow on real repositories (F-069): AVH-compatible configuration, start, finish of
//! features and releases (tags), all-or-nothing rollback on conflicts, with undo and redo
//! (port of `gitflow.int.test.ts`).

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

use gitaverse_app_commands::RunOptions;
use gitaverse_app_rewrite::{
    GitflowBranch, GitflowConfig, GitflowFinishOptions, GitflowKind, RewriteOperation,
};
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RepoFixture, RepoFixtureBuilder};
use gitaverse_kernel::{CallOptions, ErrorCode};
use support::{RewriteStack, expect_err, expect_ok, open_rewrite_stack, run};

fn open(
    env: &IsolatedGitEnv,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> RewriteStack {
    open_rewrite_stack(build(RepoFixture::in_env(env)))
}

fn initial(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("a", CommitOptions::with_files([("README.md", "hi\n")]))
}

fn ro() -> RunOptions {
    RunOptions::default()
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn initialised(s: &RewriteStack) -> GitflowConfig {
    let cfg = expect_ok(run(s.rw.gitflow.defaults(s.session(), &none())));
    let tagged = GitflowConfig {
        version_tag_prefix: "v".to_owned(),
        ..cfg
    };
    expect_ok(run(s.rw.gitflow.init(s.session(), &tagged, &ro())));
    tagged
}

fn start(
    s: &RewriteStack,
    kind: GitflowKind,
    name: &str,
) -> gitaverse_kernel::Result<
    gitaverse_app_commands::CommandResult<gitaverse_app_rewrite::GitflowStartResult>,
> {
    run(s.rw.gitflow.start(s.session(), kind, name, None, &ro()))
}

fn finish(
    s: &RewriteStack,
    kind: GitflowKind,
    name: &str,
    o: &GitflowFinishOptions,
) -> gitaverse_kernel::Result<
    gitaverse_app_commands::CommandResult<gitaverse_app_rewrite::GitflowFinishResult>,
> {
    run(s.rw.gitflow.finish(s.session(), kind, name, o))
}

fn head_ref(s: &RewriteStack) -> Option<String> {
    s.state().head.ref_name
}

#[test]
fn is_not_set_up_at_first_defaults_name_main_and_develop() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    assert_eq!(
        expect_ok(run(s.rw.gitflow.config(s.session(), &none()))),
        None
    );
    assert!(expect_ok(run(s.rw.gitflow.branches(s.session(), &none()))).is_empty());
    let d = expect_ok(run(s.rw.gitflow.defaults(s.session(), &none())));
    assert_eq!(d.main, "main");
    assert_eq!(d.develop, "develop");
    assert_eq!(d.prefixes.feature, "feature/");
    expect_err(
        start(&s, GitflowKind::Feature, "x"),
        ErrorCode::PreconditionFailed,
    );
    s.dispose();
}

#[test]
fn init_writes_avh_config_and_creates_develop_undo_removes_both_redo_restores() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    let before = s.state();
    let cfg = initialised(&s);
    assert_eq!(s.git(&["config", "gitflow.branch.master"]), "main");
    assert_eq!(s.git(&["config", "gitflow.prefix.versiontag"]), "v");
    assert_eq!(
        expect_ok(run(s.rw.gitflow.config(s.session(), &none()))),
        Some(cfg.clone())
    );
    assert_eq!(s.state().refs["refs/heads/develop"], s.label("a"));
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    assert_eq!(
        expect_ok(run(s.rw.gitflow.config(s.session(), &none()))),
        None
    );
    expect_ok(s.redo());
    assert_eq!(
        expect_ok(run(s.rw.gitflow.config(s.session(), &none()))),
        Some(cfg)
    );
    s.dispose();
}

#[test]
fn starts_and_finishes_a_feature_merge_no_ff_into_develop_branch_deleted_undo_redo() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    initialised(&s);
    let started = expect_ok(start(&s, GitflowKind::Feature, "login"));
    assert_eq!(started.value.branch, "refs/heads/feature/login");
    assert_eq!(head_ref(&s).as_deref(), Some("refs/heads/feature/login"));
    s.write("login.txt", "login\n");
    s.git(&["add", "login.txt"]);
    s.git(&["commit", "-q", "-m", "Add login"]);
    assert_eq!(
        expect_ok(run(s.rw.gitflow.branches(s.session(), &none()))),
        [GitflowBranch {
            kind: GitflowKind::Feature,
            name: "login".to_owned(),
            ref_name: "refs/heads/feature/login".to_owned(),
        }]
    );
    let before = s.state();
    let fin = expect_ok(finish(
        &s,
        GitflowKind::Feature,
        "login",
        &GitflowFinishOptions::default(),
    ));
    assert_eq!(fin.value.merged_into, ["refs/heads/develop"]);
    let after = s.state();
    assert_eq!(after.head.ref_name.as_deref(), Some("refs/heads/develop"));
    assert!(!after.refs.contains_key("refs/heads/feature/login"));
    assert_eq!(
        s.git(&["log", "-1", "--format=%s"]),
        "Merge branch 'feature/login' into develop"
    );
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
fn start_from_a_base_with_other_files_undo_checks_the_old_branch_out_redo_starts_again() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    initialised(&s);
    s.git(&["checkout", "-q", "develop"]);
    s.write("dev.txt", "develop only\n");
    s.git(&["add", "dev.txt"]);
    s.git(&["commit", "-q", "-m", "Develop work"]);
    s.git(&["checkout", "-q", "main"]);
    // An uncommitted change the start carries over and the undo carries back.
    s.write("README.md", "local edit\n");
    let before = s.state();
    let started = expect_ok(start(&s, GitflowKind::Feature, "files"));
    assert_eq!(started.value.oid, s.oid("develop"));
    assert_eq!(head_ref(&s).as_deref(), Some("refs/heads/feature/files"));
    assert_eq!(s.read("dev.txt"), "develop only\n");
    let after = s.state();
    expect_ok(s.undo());
    assert_eq!(s.state(), before);
    assert!(!s.abs("dev.txt").exists());
    assert_eq!(s.read("README.md"), "local edit\n");
    expect_ok(s.redo());
    assert_eq!(s.state(), after);
    s.dispose();
}

#[test]
fn undo_of_a_start_refuses_once_the_new_branch_has_a_commit_and_changes_nothing() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    initialised(&s);
    expect_ok(start(&s, GitflowKind::Feature, "busy"));
    s.git(&["commit", "--allow-empty", "-q", "-m", "work"]);
    let state = s.state();
    expect_err(s.undo(), ErrorCode::UndoConflict);
    assert_eq!(s.state(), state);
    s.dispose();
}

#[test]
fn redo_of_a_start_refuses_once_head_moved_after_the_undo_and_changes_nothing() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    initialised(&s);
    expect_ok(start(&s, GitflowKind::Feature, "later"));
    expect_ok(s.undo());
    s.git(&["checkout", "-q", "develop"]);
    let state = s.state();
    expect_err(s.redo(), ErrorCode::UndoConflict);
    assert_eq!(s.state(), state);
    assert!(!state.refs.contains_key("refs/heads/feature/later"));
    s.dispose();
}

#[test]
fn finishes_a_release_into_main_and_develop_with_an_annotated_tag() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    initialised(&s);
    expect_ok(start(&s, GitflowKind::Release, "1.0"));
    s.git(&["commit", "--allow-empty", "-q", "-m", "Bump"]);
    let fin = expect_ok(finish(
        &s,
        GitflowKind::Release,
        "1.0",
        &GitflowFinishOptions {
            tag_message: Some("Release 1.0 ✓\n".to_owned()),
            ..GitflowFinishOptions::default()
        },
    ));
    assert_eq!(fin.value.tag.as_deref(), Some("refs/tags/v1.0"));
    assert_eq!(
        fin.value.merged_into,
        ["refs/heads/main", "refs/heads/develop"]
    );
    assert_eq!(s.git(&["cat-file", "-t", "v1.0"]), "tag");
    // `merge-base --is-ancestor` exits non-zero (and the helper panics) unless it is one.
    s.git(&["merge-base", "--is-ancestor", "v1.0", "develop"]);
    expect_err(
        finish(
            &s,
            GitflowKind::Release,
            "1.0",
            &GitflowFinishOptions::default(),
        ),
        ErrorCode::NotFound,
    );
    s.dispose();
}

#[test]
fn keeps_the_branch_when_asked_and_rebases_a_feature_first() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    initialised(&s);
    expect_ok(start(&s, GitflowKind::Feature, "x"));
    s.git(&["commit", "--allow-empty", "-q", "-m", "x1"]);
    s.git(&["checkout", "-q", "develop"]);
    s.git(&["commit", "--allow-empty", "-q", "-m", "d1"]);
    expect_ok(finish(
        &s,
        GitflowKind::Feature,
        "x",
        &GitflowFinishOptions {
            keep_branch: true,
            rebase: true,
            ..GitflowFinishOptions::default()
        },
    ));
    assert!(s.state().refs.contains_key("refs/heads/feature/x"));
    assert_eq!(s.git(&["log", "-1", "--format=%s", "feature/x~1"]), "d1");
    s.dispose();
}

#[test]
fn rolls_everything_back_when_a_merge_conflicts_conflict_state_unchanged() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    initialised(&s);
    expect_ok(start(&s, GitflowKind::Hotfix, "1.0.1"));
    s.write("README.md", "hotfix\n");
    s.git(&["commit", "-q", "-am", "Fix"]);
    s.git(&["checkout", "-q", "develop"]);
    s.write("README.md", "develop\n");
    s.git(&["commit", "-q", "-am", "Dev change"]);
    s.git(&["checkout", "-q", "hotfix/1.0.1"]);
    let before = s.state();
    let e = expect_err(
        finish(
            &s,
            GitflowKind::Hotfix,
            "1.0.1",
            &GitflowFinishOptions::default(),
        ),
        ErrorCode::Conflict,
    );
    assert_eq!(
        e.details().get("step").and_then(|v| v.as_str()),
        Some("merge:develop")
    );
    assert_eq!(s.state(), before);
    assert_eq!(
        expect_ok(run(s.rw.operation_state.get(s.session(), &none()))).kind,
        RewriteOperation::None
    );
    s.dispose();
}

#[test]
fn refuses_a_dirty_tree_a_missing_branch_and_an_existing_tag() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, initial);
    initialised(&s);
    expect_err(
        finish(
            &s,
            GitflowKind::Feature,
            "none",
            &GitflowFinishOptions::default(),
        ),
        ErrorCode::NotFound,
    );
    expect_ok(start(&s, GitflowKind::Release, "2.0"));
    s.write("README.md", "dirty\n");
    expect_err(
        finish(
            &s,
            GitflowKind::Release,
            "2.0",
            &GitflowFinishOptions::default(),
        ),
        ErrorCode::UnstagedChanges,
    );
    s.git(&["checkout", "-q", "--", "README.md"]);
    s.git(&["tag", "v2.0"]);
    expect_err(
        finish(
            &s,
            GitflowKind::Release,
            "2.0",
            &GitflowFinishOptions::default(),
        ),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        start(&s, GitflowKind::Release, "2.0"),
        ErrorCode::PreconditionFailed,
    );
    s.dispose();
}
