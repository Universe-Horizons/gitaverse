//! Port of `packages/git-fixtures/src/builder.int.test.ts`: the `RepoFixture` builder against
//! real git. Each test has its own isolated environment (TypeScript shares one per file).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::Path;

use common::{exists, out, out_in};
use gitaverse_domain::ObjectFormat;
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, ConflictSpec, GitCallOptions, HeadState,
    InitOptions, IsolatedGitEnv, MergeOptions, RemoteOptions, Repo, RepoFixture,
    RepoFixtureBuilder, RepoFixtureOptions, StashOptions, SubmoduleOptions, TagOptions,
    WorktreeOptions, is_git_fixture_error,
};
use gitaverse_kernel::{AppError, ErrorCode};

fn build(
    env: &IsolatedGitEnv,
    f: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> Result<Repo, AppError> {
    f(RepoFixture::in_env(env)).build()
}

fn build_with(
    env: &IsolatedGitEnv,
    o: RepoFixtureOptions,
    f: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> Result<Repo, AppError> {
    f(RepoFixture::with_options(env, o)).build()
}

fn files(pairs: &[(&str, &str)]) -> CommitOptions {
    CommitOptions::with_files(pairs.iter().copied())
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn assert_err_contains(r: Result<Repo, AppError>, needle: &str) -> AppError {
    let e = r.expect_err("the build must fail");
    assert!(
        e.to_string().contains(needle),
        "{e} does not contain {needle:?}"
    );
    e
}

fn assert_git_error(r: Result<Repo, AppError>) {
    let e = r.expect_err("the build must fail");
    assert!(is_git_fixture_error(&e), "{e:?}");
}

// ---- commit ----

#[test]
#[ignore = "real-git"]
fn writes_nested_files_commits_them_and_labels_the_commit() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit(
            "a",
            files(&[("README.md", "hello\n"), ("deep/er/x.ts", "x\n")]),
        )
    })
    .unwrap();
    assert_eq!(out(&repo, &["rev-parse", "HEAD"]), repo.oid("a"));
    assert_eq!(
        out(&repo, &["ls-tree", "-r", "--name-only", "HEAD"]),
        "README.md\ndeep/er/x.ts"
    );
    assert_eq!(out(&repo, &["log", "-1", "--format=%s"]), "a");
}

#[test]
#[ignore = "real-git"]
fn uses_a_custom_message_and_author_keeping_the_pinned_committer() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit(
            "a",
            files(&[("f", "1")])
                .message("custom subject\n\nbody")
                .author("Bob", "bob@example.com"),
        )
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["log", "-1", "--format=%an <%ae> | %cn <%ce> | %s"]),
        "Bob <bob@example.com> | Fixture User <fixture@example.com> | custom subject"
    );
    assert_eq!(out(&repo, &["log", "-1", "--format=%b"]), "body");
}

#[test]
#[ignore = "real-git"]
fn removes_files() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("a", "1"), ("b", "2")]))
            .commit("b", CommitOptions::default().remove("a"))
    })
    .unwrap();
    assert_eq!(out(&repo, &["ls-files"]), "b");
}

#[test]
#[ignore = "real-git"]
fn removes_whole_directories() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("d/a", "1"), ("d/b", "2"), ("k", "3")]))
            .commit("b", CommitOptions::default().remove("d"))
    })
    .unwrap();
    assert_eq!(out(&repo, &["ls-files"]), "k");
}

#[test]
#[ignore = "real-git"]
fn supports_empty_commits_only_when_asked() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("e", CommitOptions::default().allow_empty())
    })
    .unwrap();
    assert_eq!(out(&repo, &["rev-list", "--count", "HEAD"]), "2");
    assert_git_error(build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("nothing", CommitOptions::default())
    }));
}

#[test]
#[ignore = "real-git"]
fn amends_the_last_commit_and_moves_the_label() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("a", files(&[("f", "2")]).amend().message("amended"))
    })
    .unwrap();
    assert_eq!(out(&repo, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(repo.oid("a"), out(&repo, &["rev-parse", "HEAD"]));
    assert_eq!(out(&repo, &["log", "-1", "--format=%s"]), "amended");
}

#[test]
#[ignore = "real-git"]
fn rejects_duplicate_and_empty_labels() {
    let env = IsolatedGitEnv::new();
    let e = assert_err_contains(
        build(&env, |b| {
            b.commit("a", files(&[("f", "1")]))
                .commit("a", files(&[("f", "2")]))
        }),
        "duplicate label",
    );
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_err_contains(build(&env, |b| b.commit("", files(&[("f", "1")]))), "label");
}

#[test]
#[ignore = "real-git"]
fn stores_binary_and_empty_content_exactly() {
    let env = IsolatedGitEnv::new();
    let bytes = [0u8, 255, 10, 13, 0, 1];
    let repo = build(&env, |b| {
        b.commit(
            "a",
            CommitOptions::default()
                .file("bin.dat", bytes)
                .file("empty.txt", ""),
        )
    })
    .unwrap();
    assert_eq!(std::fs::read(repo.path().join("bin.dat")).unwrap(), bytes);
    let blob = repo
        .git(&["cat-file", "blob", "HEAD:bin.dat"])
        .unwrap()
        .stdout;
    assert_eq!(blob, bytes);
    assert_eq!(out(&repo, &["ls-files"]), "bin.dat\nempty.txt");
}

#[test]
#[ignore = "real-git"]
fn treats_glob_characters_and_unicode_in_paths_literally() {
    // `[x]+.txt` as a glob pathspec would only match a file named `x+.txt`; the name is valid
    // on Windows too (unlike `*`).
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit(
            "a",
            files(&[
                ("[x]+.txt", "1"),
                ("plain.txt", "2"),
                ("dir with space/ünï.txt", "3"),
            ]),
        )
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["ls-files", "-z"]),
        "[x]+.txt\0dir with space/ünï.txt\0plain.txt\0"
    );
}

#[test]
#[ignore = "real-git"]
fn timestamps_commits_from_the_counter() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("b", files(&[("f", "2")]))
    })
    .unwrap();
    let dates = out(&repo, &["log", "--format=%aI|%cI", "--reverse"]);
    assert_eq!(
        dates.split('\n').collect::<Vec<_>>(),
        [
            "2024-01-01T00:00:00+00:00|2024-01-01T00:00:00+00:00",
            "2024-01-01T00:01:00+00:00|2024-01-01T00:01:00+00:00",
        ]
    );
}

#[test]
#[ignore = "real-git"]
fn refuses_paths_that_escape_the_repository() {
    let env = IsolatedGitEnv::new();
    assert_err_contains(
        build(&env, |b| b.commit("a", files(&[("../evil", "x")]))),
        "escapes",
    );
    assert_err_contains(
        build(&env, |b| b.commit("a", files(&[("/abs", "x")]))),
        "relative",
    );
}

// ---- branch, checkout, detach, orphan ----

#[test]
#[ignore = "real-git"]
fn creates_a_branch_at_a_label_and_optionally_checks_it_out() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("b", files(&[("f", "2")]))
            .branch("old", BranchOptions::at("a"))
            .branch("new", BranchOptions::checkout())
    })
    .unwrap();
    assert_eq!(out(&repo, &["rev-parse", "old"]), repo.oid("a"));
    assert_eq!(out(&repo, &["branch", "--show-current"]), "new");
    assert_eq!(out(&repo, &["rev-parse", "new"]), repo.oid("b"));
}

#[test]
#[ignore = "real-git"]
fn checks_out_branches_labels_detached_and_explicit_detach() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("b", files(&[("f", "2")]))
            .checkout("a", CheckoutOptions::default())
    })
    .unwrap();
    assert_eq!(
        repo.state().unwrap().head,
        HeadState::detached(repo.oid("a"))
    );
    let r2 = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .checkout("main", CheckoutOptions { detach: true })
    })
    .unwrap();
    assert_eq!(
        r2.state().unwrap().head.kind,
        gitaverse_git_fixtures::HeadKind::Detached
    );
}

#[test]
#[ignore = "real-git"]
fn detach_defaults_to_head_and_accepts_a_label() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("b", files(&[("f", "2")]))
            .detach()
    })
    .unwrap();
    assert_eq!(
        repo.state().unwrap().head.oid.as_deref(),
        Some(repo.oid("b"))
    );
    let r2 = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("b", files(&[("f", "2")]))
            .detach_at("a")
    })
    .unwrap();
    assert_eq!(r2.state().unwrap().head.oid.as_deref(), Some(r2.oid("a")));
}

#[test]
#[ignore = "real-git"]
fn orphan_starts_an_unborn_branch_with_an_empty_index_and_worktree() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| b.commit("a", files(&[("f", "1")])).orphan("free")).unwrap();
    let s = repo.state().unwrap();
    assert_eq!(s.head, HeadState::unborn("refs/heads/free"));
    assert_eq!(s.index.len(), 0);
    assert!(!exists(&repo.path().join("f")));
}

#[test]
#[ignore = "real-git"]
fn fails_clearly_when_the_branch_already_exists() {
    let env = IsolatedGitEnv::new();
    assert_git_error(build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .branch("main", BranchOptions::default())
    }));
}

#[test]
#[ignore = "real-git"]
fn refuses_names_and_revisions_that_would_be_parsed_as_git_options() {
    let env = IsolatedGitEnv::new();
    let b = || RepoFixture::in_env(&env).commit("a", files(&[("f", "1")]));
    let rejected = |x: RepoFixtureBuilder, needle: &str| {
        let e = x
            .rejected()
            .cloned()
            .expect("rejected when the step is added");
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert!(e.to_string().contains(needle), "{e}");
        // build() returns the rejection without running anything.
        assert_err_contains(x.build(), needle);
    };
    rejected(
        b().branch("--delete", BranchOptions::default()),
        "branch name",
    );
    rejected(b().tag("-f", TagOptions::default()), "tag name");
    rejected(b().orphan("-x"), "branch name");
    rejected(b().remote("-v", RemoteOptions::default()), "remote name");
    rejected(
        b().remote("o", RemoteOptions::url("--upload-pack=evil")),
        "remote url",
    );
    rejected(b().config("--global", "x"), "config key");
    rejected(
        b().worktree("-w", WorktreeOptions::default()),
        "worktree name",
    );
    rejected(
        b().worktree(
            "w",
            WorktreeOptions {
                branch: Some("-b".into()),
                detach: false,
            },
        ),
        "branch name",
    );
    rejected(
        b().worktree("..", WorktreeOptions::default()),
        "worktree name",
    );
    // Revisions are checked when the step runs, after label resolution.
    assert_err_contains(
        build(&env, |x| {
            x.commit("a", files(&[("f", "1")]))
                .checkout("--orphan", CheckoutOptions::default())
        }),
        "revision",
    );
    assert_err_contains(
        build(&env, |x| {
            x.commit("a", files(&[("f", "1")])).detach_at("-q")
        }),
        "revision",
    );
    assert_err_contains(
        build(&env, |x| {
            x.commit("a", files(&[("f", "1")])).conflict(ConflictSpec {
                theirs_branch: Some("-t".into()),
                ..ConflictSpec::default()
            })
        }),
        "branch name",
    );
}

// ---- merge ----

fn diverged(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("a", files(&[("a", "1")]))
        .branch("side", BranchOptions::checkout())
        .commit("s", files(&[("s", "1")]))
        .checkout("main", CheckoutOptions::default())
        .commit("m", files(&[("m", "1")]))
}

#[test]
#[ignore = "real-git"]
fn creates_a_merge_commit_with_two_parents_and_a_label() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        diverged(b).merge(["side"], MergeOptions::label("mm"))
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["rev-list", "--parents", "-n1", "HEAD"]),
        format!("{} {} {}", repo.oid("mm"), repo.oid("m"), repo.oid("s"))
    );
    assert_eq!(out(&repo, &["log", "-1", "--format=%s"]), "Merge side");
}

#[test]
#[ignore = "real-git"]
fn fast_forwards_by_default_and_creates_a_commit_with_no_ff() {
    let env = IsolatedGitEnv::new();
    let ff = |b: RepoFixtureBuilder| {
        b.commit("a", files(&[("a", "1")]))
            .branch("side", BranchOptions::checkout())
            .commit("s", files(&[("s", "1")]))
            .checkout("main", CheckoutOptions::default())
    };
    let r1 = build(&env, |b| ff(b).merge(["side"], MergeOptions::label("x"))).unwrap();
    assert_eq!(r1.oid("x"), r1.oid("s"));
    let r2 = build(&env, |b| {
        ff(b).merge(["side"], MergeOptions::label("x").no_ff())
    })
    .unwrap();
    assert_ne!(r2.oid("x"), r2.oid("s"));
    assert!(out(&r2, &["rev-list", "--parents", "-n1", "HEAD"]).contains(r2.oid("s")));
}

#[test]
#[ignore = "real-git"]
fn squashes_into_a_single_parent_commit() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        diverged(b).merge(["side"], MergeOptions::label("sq").squash())
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["rev-list", "--parents", "-n1", "HEAD"]),
        format!("{} {}", repo.oid("sq"), repo.oid("m"))
    );
    assert!(out(&repo, &["ls-files"]).contains('s'));
}

#[test]
#[ignore = "real-git"]
fn merges_several_branches_at_once_octopus() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("a", "1")]))
            .branch("x", BranchOptions::checkout())
            .commit("x", files(&[("x", "1")]))
            .checkout("main", CheckoutOptions::default())
            .branch("y", BranchOptions::checkout())
            .commit("y", files(&[("y", "1")]))
            .checkout("main", CheckoutOptions::default())
            .commit("m", files(&[("m", "1")]))
            .merge(["x", "y"], MergeOptions::label("o"))
    })
    .unwrap();
    let parents = out(&repo, &["rev-list", "--parents", "-n1", repo.oid("o")]);
    assert_eq!(parents.split(' ').count(), 4);
}

#[test]
#[ignore = "real-git"]
fn resolves_labels_as_merge_sources() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("a", "1")]))
            .branch("side", BranchOptions::checkout())
            .commit("s", files(&[("s", "1")]))
            .checkout("main", CheckoutOptions::default())
            .commit("m", files(&[("m", "1")]))
            .merge(["s"], MergeOptions::label("mm").no_ff())
    })
    .unwrap();
    assert_eq!(out(&repo, &["rev-list", "--count", "HEAD"]), "4");
}

// ---- tag ----

#[test]
#[ignore = "real-git"]
fn creates_lightweight_and_annotated_tags_at_head_or_a_label() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("b", files(&[("f", "2")]))
            .tag("light", TagOptions::default())
            .tag("ann", TagOptions::at("a").message("release notes"))
    })
    .unwrap();
    assert_eq!(out(&repo, &["cat-file", "-t", "light"]), "commit");
    assert_eq!(out(&repo, &["cat-file", "-t", "ann"]), "tag");
    assert_eq!(out(&repo, &["rev-parse", "ann^{commit}"]), repo.oid("a"));
    assert_eq!(out(&repo, &["rev-parse", "light"]), repo.oid("b"));
    assert!(out(&repo, &["tag", "-n1", "-l", "ann"]).contains("release notes"));
}

#[test]
#[ignore = "real-git"]
fn annotated_tags_use_the_counter_date_as_the_tagger_date() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .tag("t", TagOptions::annotated("m"))
    })
    .unwrap();
    assert_eq!(
        out(
            &repo,
            &[
                "for-each-ref",
                "--format=%(taggerdate:iso-strict)",
                "refs/tags/t"
            ]
        ),
        "2024-01-01T00:01:00+00:00"
    );
}

#[test]
#[ignore = "real-git"]
fn signing_without_a_usable_key_fails_with_a_git_error_rather_than_silently_succeeding() {
    let env = IsolatedGitEnv::new();
    assert_git_error(build(&env, |b| {
        b.commit("a", files(&[("f", "1")])).tag(
            "s",
            TagOptions {
                sign: true,
                ..TagOptions::default()
            },
        )
    }));
}

// ---- stash ----

#[test]
#[ignore = "real-git"]
fn stashes_tracked_modifications_with_a_message() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "clean\n")]))
            .stash(StashOptions::with_files([("f", "dirty\n")]).message("wip"))
    })
    .unwrap();
    assert_eq!(out(&repo, &["stash", "list"]), "stash@{0}: On main: wip");
    assert_eq!(read(repo.path().join("f")), "clean\n");
}

#[test]
#[ignore = "real-git"]
fn includes_untracked_files_only_when_asked() {
    let env = IsolatedGitEnv::new();
    let with_u = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .stash(StashOptions::with_files([("new.txt", "n")]).include_untracked())
    })
    .unwrap();
    assert!(out(&with_u, &["stash", "list"]).contains("stash@{0}"));
    assert!(!exists(&with_u.path().join("new.txt")));
    let e = assert_err_contains(
        build(&env, |b| {
            b.commit("a", files(&[("f", "1")]))
                .stash(StashOptions::with_files([("new.txt", "n")]))
        }),
        "nothing was stashed",
    );
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
}

#[test]
#[ignore = "real-git"]
fn stacks_several_stashes_newest_first() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .stash(StashOptions::with_files([("f", "2")]).message("one"))
            .stash(StashOptions::with_files([("f", "3")]).message("two"))
    })
    .unwrap();
    let list = out(&repo, &["stash", "list"]);
    let lines: Vec<&str> = list.split('\n').collect();
    assert!(lines[0].contains("two"));
    assert!(lines[1].contains("one"));
    let snap = repo.snapshot().unwrap();
    let refs: Vec<&str> = snap.stashes.iter().map(|s| s.ref_name.as_str()).collect();
    assert_eq!(refs, ["stash@{0}", "stash@{1}"]);
}

#[test]
#[ignore = "real-git"]
fn default_message_and_no_stash_without_changes() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .stash(StashOptions::with_files([("f", "2")]))
    })
    .unwrap();
    assert!(out(&repo, &["stash", "list"]).contains(": stash"));
    let e = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .stash(StashOptions::default())
    })
    .unwrap_err();
    let text = e.to_string().to_lowercase();
    assert!(
        text.contains("no local changes") || text.contains("stash"),
        "{e}"
    );
}

// ---- worktree ----

#[test]
#[ignore = "real-git"]
fn adds_worktrees_for_new_branches_existing_branches_and_detached_heads() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .branch("existing", BranchOptions::default())
            .worktree("wt-new", WorktreeOptions::default())
            .worktree(
                "wt-existing",
                WorktreeOptions {
                    branch: Some("existing".into()),
                    detach: false,
                },
            )
            .worktree(
                "wt-detached",
                WorktreeOptions {
                    branch: None,
                    detach: true,
                },
            )
    })
    .unwrap();
    let list = out(&repo, &["worktree", "list", "--porcelain"]);
    assert!(list.contains("branch refs/heads/wt-new"));
    assert!(list.contains("branch refs/heads/existing"));
    assert!(list.contains("detached"));
    assert_eq!(repo.snapshot().unwrap().worktrees.len(), 4);
}

#[test]
#[ignore = "real-git"]
fn lives_outside_the_main_worktree_and_is_removed_on_dispose() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", files(&[("f", "1")]))
        .worktree("wt", WorktreeOptions::default())
        .build()
        .unwrap();
    let snap = repo.snapshot().unwrap();
    let wt = snap
        .worktrees
        .iter()
        .find(|w| Path::new(&w.path) != repo.path())
        .expect("a linked worktree");
    let wt_path = Path::new(&wt.path).to_path_buf();
    assert!(!wt_path.starts_with(repo.path()));
    assert_eq!(read(wt_path.join("f")), "1");
    repo.dispose().unwrap();
    assert!(!exists(&wt_path));
}

#[test]
#[ignore = "real-git"]
fn rejects_names_with_path_separators() {
    let env = IsolatedGitEnv::new();
    assert_err_contains(
        build(&env, |b| {
            b.commit("a", files(&[("f", "1")]))
                .worktree("a/b", WorktreeOptions::default())
        }),
        "invalid worktree name",
    );
}

// ---- submodule ----

#[test]
#[ignore = "real-git"]
fn adds_an_initialised_submodule_with_a_stable_gitmodules() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        let lib = b
            .sibling(RepoFixtureOptions::default())
            .commit("l", files(&[("lib.txt", "x\n")]));
        b.commit("a", files(&[("r", "1")])).submodule(
            "lib",
            SubmoduleOptions::from_builder(lib).path("vendor/lib"),
        )
    })
    .unwrap();
    let status = out(&repo, &["submodule", "status"]);
    let (oid, rest) = status[1..].split_once(' ').unwrap();
    assert!(status.starts_with(' ') && oid.len() == 40, "{status}");
    assert!(rest.starts_with("vendor/lib ("), "{status}");
    assert_eq!(read(repo.path().join("vendor/lib/lib.txt")), "x\n");
    let gm = read(repo.path().join(".gitmodules"));
    assert!(gm.contains("path = vendor/lib"));
    assert!(gm.contains("https://example.invalid/lib.git"));
    assert!(!gm.contains(repo.path().to_string_lossy().as_ref()));
    assert_eq!(
        repo.oid("submodule:lib"),
        out(&repo, &["rev-parse", "HEAD"])
    );
    let paths: Vec<String> = repo
        .snapshot()
        .unwrap()
        .submodules
        .into_iter()
        .map(|s| s.path)
        .collect();
    assert_eq!(paths, ["vendor/lib"]);
}

#[test]
#[ignore = "real-git"]
fn accepts_an_existing_repository_path_and_defaults_the_path_to_the_name() {
    let env = IsolatedGitEnv::new();
    let source = build(&env, |b| b.commit("l", files(&[("lib.txt", "x\n")]))).unwrap();
    let source_path = source.path().to_string_lossy().into_owned();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("r", "1")]))
            .submodule("mod", SubmoduleOptions::from_path(source_path.clone()))
    })
    .unwrap();
    assert!(out(&repo, &["submodule", "status"]).contains(" mod "));
    assert_eq!(out(&repo, &["config", "submodule.mod.url"]), source_path);
}

#[test]
#[ignore = "real-git"]
fn the_superproject_can_update_the_submodule_after_a_fresh_clone() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        let lib = b
            .sibling(RepoFixtureOptions::default())
            .commit("l", files(&[("lib.txt", "x\n")]));
        b.commit("a", files(&[("r", "1")]))
            .submodule("lib", SubmoduleOptions::from_builder(lib))
    })
    .unwrap();
    let sub = out(
        &repo,
        &["submodule", "foreach", "--quiet", "git rev-parse HEAD"],
    );
    assert!(
        sub.len() == 40 && sub.bytes().all(|b| b.is_ascii_hexdigit()),
        "{sub}"
    );
}

#[test]
#[ignore = "real-git"]
fn rejects_invalid_names_option_like_sources_and_escaping_paths() {
    let env = IsolatedGitEnv::new();
    for name in ["bad name", "..", "-dash", ".hidden"] {
        assert_err_contains(
            build(&env, |b| {
                b.commit("a", files(&[("r", "1")]))
                    .submodule(name, SubmoduleOptions::from_path("/nowhere"))
            }),
            "invalid submodule name",
        );
    }
    assert_err_contains(
        build(&env, |b| {
            b.commit("a", files(&[("r", "1")])).submodule(
                "ok",
                SubmoduleOptions::from_path("/nowhere").path("../escape"),
            )
        }),
        "escapes",
    );
    assert_err_contains(
        build(&env, |b| {
            b.commit("a", files(&[("r", "1")]))
                .submodule("ok", SubmoduleOptions::from_path("--mirror"))
        }),
        "submodule source",
    );
}

#[test]
#[ignore = "real-git"]
fn disposing_the_superproject_disposes_the_submodule_source() {
    let env = IsolatedGitEnv::new();
    let mut parent = RepoFixture::in_env(&env)
        .commit("a", files(&[("r", "1")]))
        .submodule(
            "lib",
            SubmoduleOptions::from_builder(
                RepoFixture::in_env(&env).commit("l", files(&[("x", "1")])),
            ),
        )
        .build()
        .unwrap();
    let source = out(&parent, &["config", "submodule.lib.url"]);
    assert!(exists(Path::new(&source)));
    parent.dispose().unwrap();
    assert!(!exists(Path::new(&source)));
}

// ---- remote ----

#[test]
#[ignore = "real-git"]
fn creates_a_bare_remote_pushes_everything_and_tracks_the_current_branch() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .branch("feature", BranchOptions::default())
            .tag("v1", TagOptions::default())
            .remote("origin", RemoteOptions::default())
    })
    .unwrap();
    let remote = repo.remotes()["origin"].to_string_lossy().into_owned();
    assert_eq!(
        out(
            &repo,
            &["--git-dir", &remote, "rev-parse", "--is-bare-repository"]
        ),
        "true"
    );
    assert_eq!(
        out(
            &repo,
            &["--git-dir", &remote, "for-each-ref", "--format=%(refname)"]
        ),
        "refs/heads/feature\nrefs/heads/main\nrefs/tags/v1"
    );
    assert_eq!(out(&repo, &["rev-parse", "@{u}"]), repo.oid("a"));
    assert_eq!(out(&repo, &["rev-parse", "origin/main"]), repo.oid("a"));
    assert!(out(&repo, &["status", "-sb"]).contains("## main...origin/main"));
}

#[test]
#[ignore = "real-git"]
fn later_commits_leave_the_branch_ahead() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .remote("origin", RemoteOptions::default())
            .commit("b", files(&[("f", "2")]))
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["rev-list", "--count", "origin/main..main"]),
        "1"
    );
}

#[test]
#[ignore = "real-git"]
fn supports_an_explicit_url_and_an_unborn_repository() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.remote(
            "origin",
            RemoteOptions::url("https://example.invalid/x.git"),
        )
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["remote", "get-url", "origin"]),
        "https://example.invalid/x.git"
    );
    let empty = build(&env, |b| b.remote("origin", RemoteOptions::default())).unwrap();
    assert_eq!(out(&empty, &["remote"]), "origin");
    assert_eq!(empty.state().unwrap().refs.len(), 0);
}

#[test]
#[ignore = "real-git"]
fn can_have_several_remotes_and_removes_them_on_dispose() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", files(&[("f", "1")]))
        .remote("origin", RemoteOptions::default())
        .remote("backup", RemoteOptions::default())
        .build()
        .unwrap();
    let names: Vec<&String> = repo.remotes().keys().collect();
    assert_eq!(names, ["backup", "origin"]);
    let paths: Vec<_> = repo.remotes().values().cloned().collect();
    repo.dispose().unwrap();
    for p in paths {
        assert!(!exists(&p), "{}", p.display());
    }
}

#[test]
#[ignore = "real-git"]
fn a_detached_head_pushes_branches_without_setting_an_upstream() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .detach()
            .remote("origin", RemoteOptions::default())
    })
    .unwrap();
    assert_eq!(out(&repo, &["rev-parse", "origin/main"]), repo.oid("a"));
}

// ---- config ----

#[test]
#[ignore = "real-git"]
fn sets_repository_local_configuration() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.config("core.ignorecase", "false")
            .config("custom.key", "a value with spaces")
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["config", "--local", "custom.key"]),
        "a value with spaces"
    );
}

// ---- hook ----

#[test]
#[ignore = "real-git"]
fn writes_an_executable_hook_that_rejects_commits_with_its_exit_status() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .hook("pre-commit", "echo \"no way\" >&2", 1)
    })
    .unwrap();
    let file = repo.common_dir().join("hooks").join("pre-commit");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_ne!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o111,
            0
        );
    }
    assert!(exists(&file));
    repo.write_file("f", "2").unwrap();
    repo.git(&["add", "f"]).unwrap();
    let r = repo
        .git_with(&["commit", "-m", "x"], &GitCallOptions::expect_fail())
        .unwrap();
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("no way"));
}

#[test]
#[ignore = "real-git"]
fn a_hook_with_exit_0_lets_the_commit_through_and_sees_the_environment() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .hook("post-commit", "echo ran > .git/hook-ran", 0)
    })
    .unwrap();
    repo.write_file("f", "2").unwrap();
    repo.git(&["commit", "-aqm", "x"]).unwrap();
    assert_eq!(read(repo.git_dir().join("hook-ran")), "ran\n");
}

#[test]
#[ignore = "real-git"]
fn converts_crlf_scripts_so_sh_can_run_them() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .hook("pre-commit", "echo crlf >&2\r\n", 2)
    })
    .unwrap();
    repo.write_file("f", "2").unwrap();
    let r = repo
        .git_with(&["commit", "-aqm", "x"], &GitCallOptions::expect_fail())
        .unwrap();
    assert_eq!(r.code, 1); // git commit reports 1 whatever the hook's status
    assert!(r.stderr.contains("crlf"));
}

#[test]
#[ignore = "real-git"]
fn rejects_invalid_hook_names_and_exit_codes() {
    let env = IsolatedGitEnv::new();
    assert_err_contains(
        build(&env, |b| b.hook("../evil", "true", 0)),
        "invalid hook name",
    );
    let e = build(&env, |b| b.hook("pre-commit", "true", 300)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
}

#[test]
#[ignore = "real-git"]
fn can_be_removed_again_not_executable_hooks_are_ignored_by_git() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .hook("pre-commit", "exit 1", 0)
    })
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let hook = repo.common_dir().join("hooks").join("pre-commit");
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
        repo.write_file("f", "2").unwrap();
        let r = repo
            .git_with(&["commit", "-aqm", "x"], &GitCallOptions::expect_fail())
            .unwrap();
        assert_eq!(r.code, 0);
    }
    drop(repo);
}

// ---- lock and unlock ----

#[test]
#[ignore = "real-git"]
fn creates_index_lock_which_blocks_index_writes() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| b.commit("a", files(&[("f", "1")])).lock()).unwrap();
    assert!(exists(&repo.git_dir().join("index.lock")));
    repo.write_file("g", "1").unwrap();
    let r = repo
        .git_with(&["add", "g"], &GitCallOptions::expect_fail())
        .unwrap();
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("index.lock"));
}

#[test]
#[ignore = "real-git"]
fn unlock_removes_it_and_is_idempotent() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")])).lock().unlock().unlock()
    })
    .unwrap();
    assert!(!exists(&repo.git_dir().join("index.lock")));
    repo.write_file("g", "1").unwrap();
    repo.git(&["add", "g"]).unwrap();
}

// ---- conflict ----

#[test]
#[ignore = "real-git"]
fn leaves_a_merge_in_progress_with_three_index_stages_and_labels() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("other", "1")]))
            .conflict(ConflictSpec::default())
    })
    .unwrap();
    let unmerged = out(&repo, &["ls-files", "-u"]);
    let stages: Vec<&str> = unmerged
        .split('\n')
        .map(|l| l.split_once('\t').unwrap())
        .map(|(meta, path)| {
            assert_eq!(path, "conflict.txt");
            meta.rsplit(' ').next().unwrap()
        })
        .collect();
    assert_eq!(stages, ["1", "2", "3"]);
    assert!(exists(&repo.git_dir().join("MERGE_HEAD")));
    assert_eq!(out(&repo, &["status", "--porcelain"]), "UU conflict.txt");
    assert_eq!(
        repo.oid("conflict-theirs"),
        out(&repo, &["rev-parse", "MERGE_HEAD"])
    );
    assert_eq!(
        repo.oid("conflict-ours"),
        out(&repo, &["rev-parse", "HEAD"])
    );
    let body = read(repo.path().join("conflict.txt"));
    assert!(body.contains("<<<<<<<"));
    assert!(body.contains(">>>>>>> conflict-theirs"));
}

#[test]
#[ignore = "real-git"]
fn honours_custom_spec_values() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.conflict(ConflictSpec {
            path: Some("sub/x.txt".into()),
            base: Some("b\n".into()),
            ours: Some("o\n".into()),
            theirs: Some("t\n".into()),
            theirs_branch: Some("other".into()),
            label: Some("c".into()),
        })
    })
    .unwrap();
    assert_eq!(out(&repo, &["status", "--porcelain"]), "UU sub/x.txt");
    assert!(repo.try_oid("c-theirs").is_ok());
    assert_eq!(out(&repo, &["branch", "--show-current"]), "main");
}

#[test]
#[ignore = "real-git"]
fn works_from_a_detached_head() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .detach()
            .conflict(ConflictSpec::default())
    })
    .unwrap();
    assert_eq!(
        repo.state().unwrap().head.kind,
        gitaverse_git_fixtures::HeadKind::Detached
    );
    assert_eq!(out(&repo, &["status", "--porcelain"]), "UU conflict.txt");
}

#[test]
#[ignore = "real-git"]
fn fails_when_the_sides_do_not_conflict() {
    let env = IsolatedGitEnv::new();
    let e = assert_err_contains(
        build(&env, |b| {
            b.conflict(ConflictSpec {
                ours: Some("same\n".into()),
                theirs: Some("same\n".into()),
                ..ConflictSpec::default()
            })
        }),
        "expected a merge conflict",
    );
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
}

// ---- file helpers ----

#[test]
#[ignore = "real-git"]
fn files_writes_without_staging_binary_keeps_bytes_crlf_converts_large_file_is_deterministic() {
    let env = IsolatedGitEnv::new();
    let bytes = [1u8, 2, 0, 3];
    let mk = |b: RepoFixtureBuilder| {
        b.commit("a", files(&[("keep", "1")]))
            .files([("f.txt", "x\n")])
            .binary("b.bin", bytes)
            .crlf("c.txt", "one\ntwo\r\nthree\n")
            .large_file("big.dat", 100_000)
    };
    let repo = build(&env, mk).unwrap();
    assert_eq!(
        out(&repo, &["status", "--porcelain"]),
        "?? b.bin\n?? big.dat\n?? c.txt\n?? f.txt"
    );
    assert_eq!(std::fs::read(repo.path().join("b.bin")).unwrap(), bytes);
    assert_eq!(read(repo.path().join("c.txt")), "one\r\ntwo\r\nthree\r\n");
    let big = std::fs::read(repo.path().join("big.dat")).unwrap();
    assert_eq!(big.len(), 100_000);
    let again = build(&env, mk).unwrap();
    assert_eq!(std::fs::read(again.path().join("big.dat")).unwrap(), big);
    // The same bytes as TypeScript: the blob id of deterministicBytes(100000, hashString('big.dat')).
    assert_eq!(
        gitaverse_git_fixtures::blob_oid(&big, ObjectFormat::Sha1),
        out(&repo, &["hash-object", "big.dat"])
    );
}

#[test]
#[ignore = "real-git"]
fn large_file_supports_multi_megabyte_files() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.large_file("huge.bin", 5 * 1024 * 1024)
            .exec(["add", "huge.bin"])
            .commit("h", CommitOptions::default())
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["cat-file", "-s", "HEAD:huge.bin"]),
        (5 * 1024 * 1024).to_string()
    );
}

#[test]
#[ignore = "real-git"]
fn delete_files_removes_from_the_worktree_only() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")])).delete_files(["f"])
    })
    .unwrap();
    assert_eq!(out(&repo, &["status", "--porcelain"]), " D f");
}

#[test]
#[ignore = "real-git"]
fn exec_runs_arbitrary_git_with_the_counter_date() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .exec(["commit", "--allow-empty", "-qm", "via exec"])
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["log", "-1", "--format=%s|%cI"]),
        "via exec|2024-01-01T00:01:00+00:00"
    );
    assert_git_error(build(&env, |b| b.exec(["definitely-not-a-command"])));
}

// ---- repo handle ----

#[test]
#[ignore = "real-git"]
fn git_returns_bytes_supports_stdin_and_cwd_and_fails_unless_expect_fail() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| b.commit("a", files(&[("sub/f", "1")]))).unwrap();
    let h = repo
        .git_with(
            &["hash-object", "--stdin"],
            &GitCallOptions::stdin("hello\n"),
        )
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&h.stdout).trim(),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
    let prefix = repo
        .git_with(
            &["rev-parse", "--show-prefix"],
            &GitCallOptions::cwd(repo.path().join("sub")),
        )
        .unwrap();
    assert_eq!(prefix.stdout, b"sub/\n");
    assert_eq!(
        out_in(
            &repo,
            &["rev-parse", "--show-prefix"],
            &repo.path().join("sub")
        ),
        "sub/"
    );
    let e = repo.git(&["rev-parse", "--verify", "nope"]).unwrap_err();
    assert!(is_git_fixture_error(&e));
    let r = repo
        .git_with(
            &["rev-parse", "--verify", "nope"],
            &GitCallOptions::expect_fail(),
        )
        .unwrap();
    assert_ne!(r.code, 0);
    assert_ne!(r.stderr.len(), 0);
}

#[test]
#[ignore = "real-git"]
fn git_returns_binary_stdout_untouched() {
    let env = IsolatedGitEnv::new();
    let bytes = [0xffu8, 0xfe, 0, 1, 2];
    let repo = build(&env, |b| {
        b.commit("a", CommitOptions::default().file("x.bin", bytes))
    })
    .unwrap();
    assert_eq!(
        repo.git(&["cat-file", "blob", "HEAD:x.bin"])
            .unwrap()
            .stdout,
        bytes
    );
}

#[test]
#[ignore = "real-git"]
fn git_fixture_error_carries_args_exit_code_and_stderr() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| b).unwrap();
    let e = repo.git(&["frobnicate"]).unwrap_err();
    assert!(is_git_fixture_error(&e));
    assert_eq!(e.details().exit_code(), Some(1));
    assert_eq!(e.details().command(), Some(&["frobnicate".to_owned()][..]));
    assert!(e.details().stderr_tail().unwrap().contains("frobnicate"));
}

#[test]
#[ignore = "real-git"]
fn exposes_native_absolute_paths_for_path_git_dir_and_common_dir() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .worktree("wt", WorktreeOptions::default())
    })
    .unwrap();
    assert!(repo.path().is_absolute());
    assert_eq!(repo.git_dir(), repo.path().join(".git"));
    assert_eq!(repo.common_dir(), repo.git_dir());
    assert_eq!(repo.env(), env.env());
    assert_eq!(repo.git_executable(), env.git_program().as_os_str());
}

#[test]
#[ignore = "real-git"]
fn write_file_and_delete_file_mutate_the_worktree() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| b.commit("a", files(&[("f", "1")]))).unwrap();
    repo.write_file("new/dir/file.txt", "content").unwrap();
    repo.write_file("bin", [9u8, 9]).unwrap();
    assert_eq!(read(repo.path().join("new/dir/file.txt")), "content");
    repo.delete_file("new").unwrap();
    repo.delete_file("does-not-exist").unwrap();
    assert!(!exists(&repo.path().join("new")));
    assert_eq!(
        repo.write_file("../x", "x").unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        repo.delete_file("").unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
}

#[test]
#[ignore = "real-git"]
fn oid_names_the_known_labels_when_a_label_is_unknown() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| b.commit("a", files(&[("f", "1")]))).unwrap();
    let e = repo.try_oid("zzz").unwrap_err();
    assert!(
        e.to_string().contains("unknown label \"zzz\" (known: a)"),
        "{e}"
    );
    let empty = build(&env, |b| b).unwrap();
    assert!(
        empty
            .try_oid("a")
            .unwrap_err()
            .to_string()
            .contains("known: none")
    );
}

#[test]
#[ignore = "real-git"]
fn next_date_continues_the_build_counter() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| b.commit("a", files(&[("f", "1")]))).unwrap();
    assert_eq!(repo.next_date(), "2024-01-01T00:01:00+0000");
}

// ---- repository options ----

#[test]
#[ignore = "real-git"]
fn names_the_directory_including_spaces_and_unicode() {
    let env = IsolatedGitEnv::new();
    let repo = build_with(
        &env,
        RepoFixtureOptions::named("my répo with spaces"),
        |b| b.commit("a", files(&[("f", "1")])),
    )
    .unwrap();
    assert!(repo.path().ends_with("my répo with spaces"));
    assert_eq!(
        Path::new(&out(&repo, &["rev-parse", "--show-toplevel"])),
        repo.path()
    );
}

#[test]
#[ignore = "real-git"]
fn rejects_invalid_and_duplicate_names() {
    let env = IsolatedGitEnv::new();
    assert_err_contains(
        RepoFixture::with_options(&env, RepoFixtureOptions::named("a/b")).build(),
        "invalid repository name",
    );
    assert_err_contains(
        RepoFixture::with_options(&env, RepoFixtureOptions::named("..")).build(),
        "invalid repository name",
    );
    let first = build_with(&env, RepoFixtureOptions::named("dup"), |b| b).unwrap();
    assert!(first.path().to_string_lossy().contains("dup"));
    let e = RepoFixture::with_options(&env, RepoFixtureOptions::named("dup"))
        .build()
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    // The failed build did not touch the existing repository.
    assert!(exists(&first.path().join(".git")));
}

#[test]
#[ignore = "real-git"]
fn bare_true_builds_a_bare_repository_with_branches_and_tags() {
    let env = IsolatedGitEnv::new();
    let options = RepoFixtureOptions {
        bare: true,
        ..RepoFixtureOptions::default()
    };
    let repo = build_with(&env, options, |b| {
        b.commit("a", files(&[("f", "1")]))
            .branch("x", BranchOptions::default())
            .tag("t", TagOptions::annotated("m"))
    })
    .unwrap();
    assert!(repo.is_bare());
    assert_eq!(repo.git_dir(), repo.path());
    assert_eq!(out(&repo, &["rev-parse", "--is-bare-repository"]), "true");
    let s = repo.state().unwrap();
    let refs: Vec<&String> = s.refs.keys().collect();
    assert_eq!(refs, ["refs/heads/main", "refs/heads/x", "refs/tags/t"]);
    assert_eq!(s.index.len(), 0);
    assert_eq!(s.tracked_hashes.len(), 0);
    assert_eq!(repo.oid("a"), s.refs["refs/heads/main"]);
}

#[test]
#[ignore = "real-git"]
fn bare_disposal_removes_the_staging_work_repository_too() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::with_options(
        &env,
        RepoFixtureOptions {
            name: Some("bare-one".into()),
            bare: true,
            object_format: None,
        },
    )
    .commit("a", files(&[("f", "1")]))
    .build()
    .unwrap();
    let work = repo.path().with_file_name("bare-one.work");
    assert!(exists(&work));
    repo.dispose().unwrap();
    assert!(!exists(&work));
    assert!(!exists(repo.path()));
}

#[test]
#[ignore = "real-git"]
fn object_format_sha256_yields_64_hex_digit_ids() {
    let env = IsolatedGitEnv::new();
    let options = RepoFixtureOptions {
        object_format: Some(ObjectFormat::Sha256),
        ..RepoFixtureOptions::default()
    };
    let repo = build_with(&env, options, |b| b.commit("a", files(&[("f", "1")]))).unwrap();
    let hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    assert_eq!(repo.object_format(), ObjectFormat::Sha256);
    assert!(hex64(repo.oid("a")));
    let s = repo.state().unwrap();
    assert!(hex64(s.tracked_hashes.values().next().unwrap()));
    let (meta, path) = s.index[0].split_once('\t').unwrap();
    let parts: Vec<&str> = meta.split(' ').collect();
    assert_eq!(parts[0], "100644");
    assert!(hex64(parts[1]));
    assert_eq!((parts[2], path), ("0", "f"));
}

#[test]
#[ignore = "real-git"]
fn init_sets_creation_options_after_the_fact() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")])).init(InitOptions {
            bare: None,
            object_format: Some(ObjectFormat::Sha256),
        })
    })
    .unwrap();
    assert_eq!(repo.oid("a").len(), 64);
    let bare = build(&env, |b| {
        b.init(InitOptions {
            bare: Some(true),
            object_format: None,
        })
        .commit("a", files(&[("f", "1")]))
    })
    .unwrap();
    assert!(bare.is_bare());
}

#[test]
#[ignore = "real-git"]
fn shallow_n_makes_the_repository_shallow_with_n_commits_of_history() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f", "1")]))
            .commit("b", files(&[("f", "2")]))
            .commit("c", files(&[("f", "3")]))
            .shallow(2)
    })
    .unwrap();
    assert_eq!(
        out(&repo, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    assert_eq!(out(&repo, &["rev-list", "--count", "HEAD"]), "2");
    let e = build(&env, |b| b.commit("a", files(&[("f", "1")])).shallow(0)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert!(build(&env, |b| b.shallow(1)).is_err());
}

#[test]
#[ignore = "real-git"]
fn a_failing_build_leaves_nothing_behind() {
    let env = IsolatedGitEnv::new();
    let mut before = RepoFixture::with_options(&env, RepoFixtureOptions::named("failing"))
        .commit("a", files(&[("f", "1")]))
        .build()
        .unwrap();
    before.dispose().unwrap();
    assert!(
        RepoFixture::with_options(&env, RepoFixtureOptions::named("failing2"))
            .commit("a", files(&[("f", "1")]))
            .commit("a", files(&[("f", "2")]))
            .build()
            .is_err()
    );
    assert!(!exists(&env.root().join("repos").join("failing2")));
}

#[test]
#[ignore = "real-git"]
fn dispose_is_idempotent() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", files(&[("f", "1")]))
        .build()
        .unwrap();
    repo.dispose().unwrap();
    repo.dispose().unwrap();
    assert!(!exists(repo.path()));
}

#[test]
#[ignore = "real-git"]
fn a_failing_bare_build_leaves_neither_the_staging_nor_the_final_directory() {
    let env = IsolatedGitEnv::new();
    let r = RepoFixture::with_options(
        &env,
        RepoFixtureOptions {
            name: Some("bare-fail".into()),
            bare: true,
            object_format: None,
        },
    )
    .commit("a", files(&[("f", "1")]))
    .exec(["definitely-not-a-command"])
    .build();
    assert_git_error(r);
    let repos = env.root().join("repos");
    assert!(!exists(&repos.join("bare-fail")));
    assert!(!exists(&repos.join("bare-fail.work")));
}

#[test]
#[ignore = "real-git"]
fn dispose_removes_every_directory_even_when_a_child_fails_then_reports_the_failure() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", files(&[("f", "1")]))
        .remote("origin", RemoteOptions::default())
        .build()
        .unwrap();
    let remote = repo.remotes()["origin"].clone();
    repo.on_dispose(|| Err(AppError::internal("child failed")));
    let e = repo.dispose().unwrap_err();
    assert_eq!(e.cause().map(|c| c.message.as_str()), Some("child failed"));
    assert!(!exists(repo.path()));
    assert!(!exists(&remote));
}
