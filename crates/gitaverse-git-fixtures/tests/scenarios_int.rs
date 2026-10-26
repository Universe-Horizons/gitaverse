//! Port of `packages/git-fixtures/src/scenarios.int.test.ts`: every scenario of the catalogue
//! against real git. The two `it.each(scenarioNames)` tables become one test per scenario
//! (modules `builds_snapshots_and_reports_a_consistent_state` and `is_deterministic`).
//!
//! Beyond TypeScript, `matches_the_typescript_object_ids` checks that every scenario gives the
//! same labels, refs, `HEAD` and worktree hashes as the TypeScript fixtures, so golden data
//! recorded from TypeScript fixtures keeps matching. `tests/data/typescript-scenarios.json` was
//! produced by building each scenario with `packages/git-fixtures/dist` (git 2.43.0):
//!
//! ```js
//! const repo = await scenarios[name](RepoFixture.in(env)).build();
//! const snap = await repo.snapshot();
//! result[name] = { labels: snap.labels, refs: snap.state.refs, head: snap.state.head,
//!                  trackedHashes: snap.state.trackedHashes };
//! ```

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeSet;

use common::out;
use gitaverse_domain::ObjectFormat;
use gitaverse_git_fixtures::{
    GitCallOptions, HeadState, IsolatedGitEnv, IsolatedGitEnvOptions, Repo, ScenarioName,
};

fn make(name: ScenarioName, env: &IsolatedGitEnv) -> Repo {
    name.build(env)
        .unwrap_or_else(|e| panic!("scenario {name} failed to build: {e:?}"))
}

fn builds_snapshots_and_reports_a_consistent_state(name: ScenarioName) {
    let env = IsolatedGitEnv::new();
    let repo = make(name, &env);
    let snap = repo.snapshot().unwrap();
    let expected_format = if name == ScenarioName::Sha256 {
        ObjectFormat::Sha256
    } else {
        ObjectFormat::Sha1
    };
    assert_eq!(snap.object_format, expected_format);
    assert_eq!(snap.bare, name == ScenarioName::Bare);
    // Every ref points at an object that exists and every commit parent is in the snapshot or
    // shallow.
    let known: BTreeSet<&str> = snap.commits.iter().map(|c| c.oid.as_str()).collect();
    if !snap.shallow {
        for c in &snap.commits {
            for p in &c.parents {
                assert!(known.contains(p.as_str()), "{name}: parent {p}");
            }
        }
    }
    for (label, oid) in &snap.labels {
        let r = repo
            .git_with(&["cat-file", "-e", oid], &GitCallOptions::expect_fail())
            .unwrap();
        assert_eq!(r.code, 0, "{label}");
    }
    let fsck = repo
        .git_with(&["fsck", "--no-dangling"], &GitCallOptions::expect_fail())
        .unwrap();
    assert_eq!(fsck.code, 0, "{}", fsck.stderr);
}

fn is_deterministic(name: ScenarioName) {
    let env = IsolatedGitEnv::new();
    let a = make(name, &env);
    let b = make(name, &env);
    let (sa, sb) = (a.snapshot().unwrap(), b.snapshot().unwrap());
    assert_eq!(sb.labels, sa.labels);
    assert_eq!(sb.state.refs, sa.state.refs);
    assert_eq!(sb.state.head, sa.state.head);
    let oids = |s: &gitaverse_git_fixtures::ScenarioData| -> Vec<String> {
        s.commits.iter().map(|c| c.oid.clone()).collect()
    };
    assert_eq!(oids(&sb), oids(&sa));
    assert_eq!(sb.state.index, sa.state.index);
    assert_eq!(sb.state.tracked_hashes, sa.state.tracked_hashes);
}

fn matches_the_typescript_object_ids(name: ScenarioName) {
    let data: serde_json::Value =
        serde_json::from_str(include_str!("data/typescript-scenarios.json")).unwrap();
    let expected = &data[name.as_str()];
    let env = IsolatedGitEnv::new();
    let repo = make(name, &env);
    let snap = repo.snapshot().unwrap();
    assert_eq!(
        serde_json::to_value(&snap.labels).unwrap(),
        expected["labels"]
    );
    assert_eq!(
        serde_json::to_value(&snap.state.refs).unwrap(),
        expected["refs"]
    );
    assert_eq!(
        serde_json::to_value(&snap.state.head).unwrap(),
        expected["head"]
    );
    assert_eq!(
        serde_json::to_value(&snap.state.tracked_hashes).unwrap(),
        expected["trackedHashes"]
    );
}

macro_rules! per_scenario {
    ($check:ident) => {
        mod $check {
            use gitaverse_git_fixtures::ScenarioName;

            per_scenario!(@tests $check:
                basic => Basic,
                tracked_branch => TrackedBranch,
                detached => Detached,
                bare => Bare,
                shallow => Shallow,
                worktrees => Worktrees,
                submodules => Submodules,
                sha256 => Sha256,
                unicode_paths => UnicodePaths,
                crlf => Crlf,
                conflict => Conflict,
                octopus => Octopus,
                orphan => Orphan,
                large_tags => LargeTags,
                hooks_reject => HooksReject,
                index_locked => IndexLocked,
                dirty_tree => DirtyTree,
                binary => Binary,
                renames => Renames,
                empty => Empty,
            );
        }
    };
    (@tests $check:ident: $($test:ident => $variant:ident),* $(,)?) => {
        $(
            #[test]
            #[ignore = "real-git"]
            fn $test() {
                super::$check(ScenarioName::$variant);
            }
        )*
    };
}

per_scenario!(builds_snapshots_and_reports_a_consistent_state);
per_scenario!(is_deterministic);
per_scenario!(matches_the_typescript_object_ids);

#[test]
#[ignore = "real-git"]
fn builds_are_identical_across_separate_environments() {
    let env = IsolatedGitEnv::new();
    let other = IsolatedGitEnv::new();
    for name in [
        ScenarioName::Basic,
        ScenarioName::Conflict,
        ScenarioName::Submodules,
        ScenarioName::Sha256,
        ScenarioName::UnicodePaths,
    ] {
        let a = make(name, &env);
        let b = make(name, &other);
        assert_eq!(
            b.snapshot().unwrap().state.refs,
            a.snapshot().unwrap().state.refs,
            "{name}"
        );
    }
}

#[test]
#[ignore = "real-git"]
fn an_explicit_autocrlf_false_environment_stores_the_same_crlf_blobs() {
    let env = IsolatedGitEnv::new();
    let crlf_env = IsolatedGitEnv::with_options(IsolatedGitEnvOptions {
        autocrlf: false,
        ..IsolatedGitEnvOptions::default()
    });
    let a = make(ScenarioName::Crlf, &env);
    let b = make(ScenarioName::Crlf, &crlf_env);
    assert_eq!(b.snapshot().unwrap().labels, a.snapshot().unwrap().labels);
}

// ---- scenario contents ----

#[test]
#[ignore = "real-git"]
fn basic_three_commits_on_main_and_a_branch_at_b() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Basic, &env);
    let s = repo.snapshot().unwrap();
    assert_eq!(s.commits.len(), 3);
    let refs: Vec<(&str, &str)> = s
        .state
        .refs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        refs,
        [
            ("refs/heads/feature", repo.oid("b")),
            ("refs/heads/main", repo.oid("c")),
        ]
    );
    let tree: Vec<&String> = s.head_tree.keys().collect();
    assert_eq!(tree, ["README.md", "docs/guide.md", "src/index.ts"]);
    assert_eq!(
        s.state.head,
        HeadState::branch("refs/heads/main", repo.oid("c"))
    );
}

#[test]
#[ignore = "real-git"]
fn tracked_branch_main_tracks_origin_main_and_is_one_commit_ahead() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::TrackedBranch, &env);
    assert_eq!(
        out(&repo, &["rev-parse", "--abbrev-ref", "main@{u}"]),
        "origin/main"
    );
    assert_eq!(
        out(
            &repo,
            &["rev-list", "--left-right", "--count", "origin/main...main"]
        ),
        "0\t1"
    );
    assert_eq!(
        out(
            &repo,
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        "refs/heads/feature\nrefs/heads/main"
    );
    let remotes: Vec<&String> = repo.remotes().keys().collect();
    assert_eq!(remotes, ["origin"]);
}

#[test]
#[ignore = "real-git"]
fn detached_head_is_detached_at_b() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Detached, &env);
    assert_eq!(
        repo.state().unwrap().head,
        HeadState::detached(repo.oid("b"))
    );
}

#[test]
#[ignore = "real-git"]
fn bare_bare_repository_with_a_branch_and_an_annotated_tag() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Bare, &env);
    let s = repo.snapshot().unwrap();
    assert!(s.bare);
    assert_eq!(s.tags.len(), 1);
    assert_eq!(s.tags[0].name, "v1.0.0");
    assert_eq!(s.tags[0].target, repo.oid("b"));
    assert!(s.tags[0].annotated);
    let refs: Vec<&String> = s.state.refs.keys().collect();
    assert_eq!(
        refs,
        ["refs/heads/feature", "refs/heads/main", "refs/tags/v1.0.0"]
    );
    assert_eq!(s.state.index.len(), 0);
}

#[test]
#[ignore = "real-git"]
fn shallow_only_two_commits_are_reachable_and_the_repository_says_so() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Shallow, &env);
    let s = repo.snapshot().unwrap();
    assert!(s.shallow);
    assert_eq!(s.commits.len(), 2);
    assert_eq!(s.commits.last().unwrap().parents.len(), 0);
    assert_eq!(
        std::fs::read_to_string(repo.common_dir().join("shallow")).unwrap(),
        format!("{}\n", repo.oid("s4"))
    );
}

#[test]
#[ignore = "real-git"]
fn worktrees_main_worktree_plus_a_branch_worktree_and_a_detached_one() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Worktrees, &env);
    let wts = repo.snapshot().unwrap().worktrees;
    assert_eq!(wts.len(), 3);
    assert_eq!(wts[0].branch.as_deref(), Some("refs/heads/main"));
    assert_eq!(wts.iter().filter(|w| w.detached).count(), 1);
    assert!(
        wts.iter()
            .any(|w| w.branch.as_deref() == Some("refs/heads/feature"))
    );
}

#[test]
#[ignore = "real-git"]
fn submodules_a_clean_initialised_submodule_at_vendor_lib() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Submodules, &env);
    let status = out(&repo, &["submodule", "status"]);
    let (oid, rest) = status[1..].split_once(' ').unwrap();
    assert!(status.starts_with(' ') && oid.len() == 40, "{status}");
    assert!(rest.starts_with("vendor/lib"), "{status}");
    assert_eq!(repo.snapshot().unwrap().submodules.len(), 1);
    assert_eq!(out(&repo, &["status", "--porcelain"]), "");
    assert_eq!(
        std::fs::read_to_string(repo.path().join("vendor/lib/lib.txt")).unwrap(),
        "library\n"
    );
}

#[test]
#[ignore = "real-git"]
fn sha256_every_id_has_64_hex_digits() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Sha256, &env);
    let s = repo.snapshot().unwrap();
    let hex64 = |o: &str| {
        o.len() == 64
            && o.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let mut ids: Vec<&String> = s.labels.values().chain(s.state.refs.values()).collect();
    for c in &s.commits {
        ids.push(&c.oid);
        ids.push(&c.tree);
        ids.extend(&c.parents);
    }
    for oid in ids {
        assert!(hex64(oid), "{oid}");
    }
    assert_eq!(out(&repo, &["rev-parse", "--show-object-format"]), "sha256");
}

#[test]
#[ignore = "real-git"]
fn unicode_paths_unusual_file_names_round_trip() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::UnicodePaths, &env);
    let s = repo.snapshot().unwrap();
    let mut expected = vec![
        "[glob]{set}.txt",
        "apostrophe'and#hash.txt",
        "café.txt",
        "emoji-😀.txt",
        "with space/file name.txt",
        "日本語/ファイル.md",
    ];
    expected.sort_unstable();
    let tree: Vec<&str> = s.head_tree.keys().map(String::as_str).collect();
    assert_eq!(tree, expected);
    for p in s.state.tracked_hashes.keys() {
        let abs = p
            .split('/')
            .fold(repo.path().to_path_buf(), |a, s| a.join(s));
        assert!(abs.is_file(), "{p}");
    }
    assert_eq!(s.state.tracked_hashes.len(), 6);
    // Non-ASCII names come back C-quoted from porcelain, which is what parsers must handle.
    assert_eq!(
        out(&repo, &["ls-files", "--", "café.txt"]),
        "\"caf\\303\\251.txt\""
    );
    // Every name of the scenario is a valid Windows file name (no reserved or control
    // characters).
    for p in s.head_tree.keys() {
        assert!(
            !p.contains(['<', '>', ':', '"', '|', '?', '*', '\\']),
            "{p}"
        );
        assert!(p.chars().all(|c| c >= '\u{20}'), "{p}");
    }
}

#[test]
#[ignore = "real-git"]
fn crlf_line_endings_are_stored_byte_for_byte() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Crlf, &env);
    let blob = |p: &str| {
        let spec = format!("HEAD:{p}");
        repo.git(&["cat-file", "blob", &spec]).unwrap().stdout
    };
    assert_eq!(blob("windows.txt"), b"one\r\ntwo\r\nthree\r\n");
    assert_eq!(blob("unix.txt"), b"one\ntwo\nthree\n");
    assert_eq!(blob("mixed.txt"), b"one\r\ntwo\nthree\r\n");
    assert_eq!(out(&repo, &["status", "--porcelain"]), "");
}

#[test]
#[ignore = "real-git"]
fn conflict_merge_in_progress_with_an_unmerged_path() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Conflict, &env);
    assert_eq!(out(&repo, &["status", "--porcelain"]), "UU conflict.txt");
    let index = repo.state().unwrap().index;
    assert_eq!(index.iter().filter(|l| !l.contains(" 0\t")).count(), 3);
}

#[test]
#[ignore = "real-git"]
fn octopus_the_merge_commit_has_three_merged_parents_plus_the_first_parent() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Octopus, &env);
    let line = out(&repo, &["rev-list", "--parents", "-n1", "HEAD"]);
    let parents: Vec<&str> = line.split(' ').skip(1).collect();
    assert_eq!(parents.len(), 4);
    assert_eq!(parents[0], repo.oid("m"));
    assert_eq!(repo.oid("octopus"), out(&repo, &["rev-parse", "HEAD"]));
}

#[test]
#[ignore = "real-git"]
fn orphan_a_second_root_commit_on_an_unrelated_branch() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Orphan, &env);
    let s = repo.snapshot().unwrap();
    assert_eq!(s.commits.iter().filter(|c| c.parents.is_empty()).count(), 2);
    assert_eq!(
        s.state.head.ref_name.as_deref(),
        Some("refs/heads/orphan-branch")
    );
    let tree: Vec<&String> = s.head_tree.keys().collect();
    assert_eq!(tree, ["ORPHAN.md"]);
}

#[test]
#[ignore = "real-git"]
fn large_tags_120_tags_half_annotated() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::LargeTags, &env);
    let s = repo.snapshot().unwrap();
    assert_eq!(s.tags.len(), 120);
    assert_eq!(s.tags.iter().filter(|t| t.annotated).count(), 60);
    assert!(s.tags.iter().all(|t| t.target == repo.oid("c")));
}

#[test]
#[ignore = "real-git"]
fn hooks_reject_commits_and_pushes_are_rejected_by_hooks() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::HooksReject, &env);
    repo.write_file("README.md", "changed\n").unwrap();
    let r = repo
        .git_with(&["commit", "-am", "x"], &GitCallOptions::expect_fail())
        .unwrap();
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("rejected by hook"));
    let bypass = repo
        .git_with(
            &["commit", "-am", "x", "--no-verify"],
            &GitCallOptions::expect_fail(),
        )
        .unwrap();
    assert_eq!(bypass.code, 0);
    for hook in ["pre-commit", "commit-msg", "pre-push"] {
        assert!(repo.common_dir().join("hooks").join(hook).is_file());
    }
    let commit_msg =
        std::fs::read_to_string(repo.common_dir().join("hooks").join("commit-msg")).unwrap();
    assert!(commit_msg.contains("exit 1"));
}

#[test]
#[ignore = "real-git"]
fn index_locked_index_lock_exists() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::IndexLocked, &env);
    assert!(repo.git_dir().join("index.lock").is_file());
    // A read-only status still works.
    let r = repo
        .git_with(&["status"], &GitCallOptions::expect_fail())
        .unwrap();
    assert_eq!(r.code, 0);
}

#[test]
#[ignore = "real-git"]
fn dirty_tree_staged_unstaged_untracked_deleted_and_ignored_states() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::DirtyTree, &env);
    let status = out(&repo, &["status", "--porcelain", "--ignored"]);
    let mut lines: Vec<&str> = status.split('\n').collect();
    lines.sort_unstable();
    let mut expected = vec![
        "!! ignored.log",
        " D deleted.txt",
        " M tracked.txt",
        "?? .gitignore",
        "?? untracked.txt",
        "A  added.txt",
        "D  gone.txt",
        "M  staged.txt",
    ];
    expected.sort_unstable();
    assert_eq!(lines, expected);
}

#[test]
#[ignore = "real-git"]
fn binary_git_treats_the_file_as_binary_and_keeps_the_bytes() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Binary, &env);
    assert_eq!(
        out(&repo, &["diff", "--numstat", repo.oid("a"), repo.oid("b")]),
        "-\t-\timage.png"
    );
    let bytes = repo
        .git(&["cat-file", "blob", "HEAD:image.png"])
        .unwrap()
        .stdout;
    assert_eq!(bytes.first(), Some(&0x89));
    assert_eq!(bytes.last(), Some(&3));
}

#[test]
#[ignore = "real-git"]
fn renames_git_detects_the_file_and_directory_renames() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Renames, &env);
    assert_eq!(
        out(
            &repo,
            &["diff", "-M", "--name-status", repo.oid("a"), repo.oid("b")]
        ),
        "R100\told-name.txt\tnew-name.txt"
    );
    let dir = out(
        &repo,
        &["diff", "-M", "--name-status", repo.oid("b"), repo.oid("c")],
    );
    let mut lines: Vec<&str> = dir.split('\n').collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "R100\tdir/one.txt\trenamed-dir/one.txt",
            "R100\tdir/two.txt\trenamed-dir/two.txt",
        ]
    );
}

#[test]
#[ignore = "real-git"]
fn empty_an_unborn_repository() {
    let env = IsolatedGitEnv::new();
    let repo = make(ScenarioName::Empty, &env);
    let s = repo.snapshot().unwrap();
    assert_eq!(s.state.head, HeadState::unborn("refs/heads/main"));
    assert_eq!(s.state.refs.len(), 0);
    assert_eq!(s.commits.len(), 0);
    assert_eq!(s.head_tree.len(), 0);
    assert_eq!(s.labels.len(), 0);
}
