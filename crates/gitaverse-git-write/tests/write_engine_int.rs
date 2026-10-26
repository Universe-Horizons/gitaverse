//! Integration cases of the write engine that are about this implementation rather than the
//! port contracts: argv hygiene on real processes, pool disposal order, patch-algebra output fed
//! to `git apply`, autocrlf repositories, cancellation and real stderr classification. Port of
//! `write-engine.int.test.ts`; every test builds its own isolated environment.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_domain::{DiffLineKind, FileDiff};
use gitaverse_git_fixtures::{
    CommitOptions as FixtureCommit, IsolatedGitEnv, IsolatedGitEnvOptions, Repo, RepoFixture,
    ScenarioName,
};
use gitaverse_git_parsers::{StreamingParser, UnifiedDiffParser, UnifiedDiffParserOptions};
use gitaverse_kernel::{CallOptions, DetailValue, ErrorCode};
use gitaverse_patch::{HunkSelection, PatchAlgebra, PatchMode, SelectedHunk};
use gitaverse_ports::{
    ApplyPatchOptions, CommitGraphWriteOptions, CommitOptions, GcOptions, PathSelection, PathSides,
    ResetMode, ResetOptions, StashApplyPathsOptions, StashPushOptions, TagCreateOptions,
    WriteTreeOptions,
};
use proptest::test_runner::{Config, TestRunner};
use support::{
    expect_err, git, git_raw, info_of, int_stack, make_executable, o, r, read_worktree, rel, rev,
    run_git, spec, staged_paths, unwrap, write,
};

fn build(env: &IsolatedGitEnv, name: ScenarioName) -> Repo {
    name.build(env).expect("the scenario builds")
}

/// The worktree diff of one file, parsed like the read engine does.
fn worktree_diff(repo: &Repo, path: &str) -> FileDiff {
    let out = repo
        .git(&[
            "-c",
            "core.quotepath=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--",
            path,
        ])
        .expect("git diff");
    let parsed = UnifiedDiffParser::new(UnifiedDiffParserOptions::default())
        .parse_all(&out.stdout)
        .expect("a parsable diff");
    parsed.into_iter().next().expect("one file diff")
}

fn base() -> String {
    (1..=30).fold(String::new(), |mut acc, i| {
        acc.push_str("line ");
        acc.push_str(&i.to_string());
        acc.push('\n');
        acc
    })
}

/// `(index, worktree, reverse, check)` as apply options.
fn apply(flags: (bool, bool, bool, bool)) -> ApplyPatchOptions {
    let (index, worktree, reverse, check) = flags;
    ApplyPatchOptions {
        index,
        worktree,
        reverse,
        check,
    }
}

// argv hygiene on real processes

#[test]
#[ignore = "real-git"]
fn never_puts_commit_tag_or_commit_tree_messages_in_argv() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, ScenarioName::Basic);
    let info = info_of(&repo, "fixture");
    let secretish = "message-marker-7f3a";
    let before = stack.spawner.spawned_count();
    smol::block_on(async {
        unwrap(
            stack
                .engine
                .commit
                .commit(
                    &info,
                    &CommitOptions {
                        message: format!("{secretish} commit"),
                        allow_empty: true,
                        ..CommitOptions::default()
                    },
                    &o(),
                )
                .await,
        );
        unwrap(
            stack
                .engine
                .tag
                .create(
                    &info,
                    &TagCreateOptions {
                        name: r("refs/tags/t"),
                        target: None,
                        message: Some(format!("{secretish} tag")),
                        sign: gitaverse_ports::SignMode::Default,
                        force: false,
                    },
                    &o(),
                )
                .await,
        );
        let tree = unwrap(
            stack
                .engine
                .ref_update
                .write_tree(&info, &WriteTreeOptions::default(), &o())
                .await,
        );
        unwrap(
            stack
                .engine
                .ref_update
                .commit_tree(&info, &tree, &[], &format!("{secretish} snapshot"), &o())
                .await,
        );
    });
    let argv: Vec<String> = stack
        .spawner
        .spawned_args()
        .into_iter()
        .skip(before)
        .flatten()
        .collect();
    assert!(!argv.iter().any(|a| a.contains(secretish)));
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%s"]),
        format!("{secretish} commit")
    );
}

// maintenance and pools

#[test]
#[ignore = "real-git"]
fn disposes_the_repository_pools_before_gc_and_commit_graph_write() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, ScenarioName::Basic);
    let info = info_of(&repo, "pool-repo");
    let before = stack.pools.disposed.lock().unwrap().len();
    smol::block_on(async {
        unwrap(
            stack
                .engine
                .maintenance
                .write_commit_graph(
                    &info,
                    &CommitGraphWriteOptions {
                        changed_paths: true,
                    },
                    &o(),
                )
                .await,
        );
        unwrap(
            stack
                .engine
                .maintenance
                .gc(
                    &info,
                    &GcOptions {
                        prune: Some("now".to_owned()),
                        auto: false,
                    },
                    &o(),
                )
                .await,
        );
    });
    let disposed: Vec<String> = stack.pools.disposed.lock().unwrap()[before..].to_vec();
    assert_eq!(disposed, ["pool-repo", "pool-repo"]);
    let info_graph = smol::block_on(stack.engine.maintenance.has_commit_graph(&info, &o()));
    assert!(unwrap(info_graph).present);
}

#[test]
#[ignore = "real-git"]
fn returns_cancelled_and_changes_nothing_when_aborted_before_gc_starts() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, ScenarioName::Basic);
    let opts = CallOptions::default();
    opts.cancel.cancel();
    let r = smol::block_on(stack.engine.maintenance.gc(
        &info_of(&repo, "fixture"),
        &GcOptions {
            prune: Some("now".to_owned()),
            auto: false,
        },
        &opts,
    ));
    expect_err(r, ErrorCode::Cancelled);
}

// patch algebra output applied by git

#[test]
#[ignore = "real-git"]
fn stages_exactly_the_selected_lines_index_only() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let base = base();
    let repo = RepoFixture::in_env(&env)
        .commit(
            "a",
            FixtureCommit::with_files([("dir with space/ü.txt", base.as_str())]),
        )
        .build()
        .expect("fixture");
    let info = info_of(&repo, "fixture");
    let changed = base
        .replace("line 3\n", "line 3 changed\n")
        .replace("line 25\n", "line 25 changed\n");
    write(&repo, "dir with space/ü.txt", &changed);
    let file = worktree_diff(&repo, "dir with space/ü.txt");
    assert_eq!(file.hunks.len(), 2);
    let patch = unwrap(PatchAlgebra::build(
        &file,
        &HunkSelection {
            path: rel("dir with space/ü.txt"),
            hunks: vec![SelectedHunk::whole(1)],
        },
        PatchMode::Stage,
    ));
    unwrap(smol::block_on(stack.engine.working_tree.apply_patch(
        &info,
        &patch,
        &apply((true, false, false, false)),
        &o(),
    )));
    assert_eq!(
        git_raw(&repo, &["show", ":dir with space/ü.txt"]),
        base.replace("line 25\n", "line 25 changed\n")
    );
    assert_eq!(
        read_worktree(&repo, "dir with space/ü.txt").as_deref(),
        Some(changed.as_str())
    );
}

#[test]
#[ignore = "real-git"]
fn stages_any_selection_of_single_lines_and_discards_the_rest_property_real_git() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let base = base();
    let repo = RepoFixture::in_env(&env)
        .commit("a", FixtureCommit::with_files([("f.txt", base.as_str())]))
        .build()
        .expect("fixture");
    let info = info_of(&repo, "fixture");
    let changed_lines: Vec<usize> = vec![2, 9, 10, 17, 28];
    let mut runner = TestRunner::new(Config::with_cases(12));
    let strategy = proptest::sample::subsequence(changed_lines.clone(), 1..=changed_lines.len());
    runner
        .run(&strategy, |chosen| {
            run_git(&repo, &["reset", "-q", "--hard"]);
            let mut lines: Vec<String> = base.split('\n').map(str::to_owned).collect();
            for &n in &changed_lines {
                lines[n] = format!("{} edited", lines[n]);
            }
            write(&repo, "f.txt", &lines.join("\n"));
            let file = worktree_diff(&repo, "f.txt");
            let selection = HunkSelection {
                path: rel("f.txt"),
                hunks: file
                    .hunks
                    .iter()
                    .enumerate()
                    .map(|(index, h)| {
                        let picked: Vec<usize> = h
                            .lines
                            .iter()
                            .enumerate()
                            .filter(|(_, l)| {
                                l.kind != DiffLineKind::Context
                                    && chosen
                                        .iter()
                                        .any(|n| l.text.starts_with(&format!("line {}", n + 1)))
                            })
                            .map(|(i, _)| i)
                            .collect();
                        SelectedHunk::with_lines(index, picked)
                    })
                    .collect(),
            };
            let patch = unwrap(PatchAlgebra::build(&file, &selection, PatchMode::Stage));
            unwrap(smol::block_on(stack.engine.working_tree.apply_patch(
                &info,
                &patch,
                &apply((true, false, false, true)),
                &o(),
            )));
            unwrap(smol::block_on(stack.engine.working_tree.apply_patch(
                &info,
                &patch,
                &apply((true, false, false, false)),
                &o(),
            )));
            // Within one block, a partial selection may reorder lines (patch-algebra keeps
            // unselected deletions as context); membership is what selection decides.
            let staged = git_raw(&repo, &["show", ":f.txt"]);
            let staged: Vec<&str> = staged.split('\n').collect();
            for &n in &changed_lines {
                let edited = format!("line {} edited", n + 1);
                let original = format!("line {}", n + 1);
                assert_eq!(staged.contains(&edited.as_str()), chosen.contains(&n));
                assert_eq!(staged.contains(&original.as_str()), !chosen.contains(&n));
            }
            Ok(())
        })
        .unwrap();
}

#[test]
#[ignore = "real-git"]
fn discards_a_hunk_from_the_worktree_with_a_reversed_discard_patch() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let base = base();
    let repo = RepoFixture::in_env(&env)
        .commit("a", FixtureCommit::with_files([("f.txt", base.as_str())]))
        .build()
        .expect("fixture");
    let changed = base.replace("line 3\n", "x\n").replace("line 25\n", "y\n");
    write(&repo, "f.txt", &changed);
    let file = worktree_diff(&repo, "f.txt");
    let patch = unwrap(PatchAlgebra::build(
        &file,
        &HunkSelection {
            path: rel("f.txt"),
            hunks: vec![SelectedHunk::whole(0)],
        },
        PatchMode::Discard,
    ));
    unwrap(smol::block_on(stack.engine.working_tree.apply_patch(
        &info_of(&repo, "fixture"),
        &patch,
        &apply((false, true, true, false)),
        &o(),
    )));
    assert_eq!(
        read_worktree(&repo, "f.txt").as_deref(),
        Some(base.replace("line 25\n", "y\n").as_str())
    );
}

// Windows line endings (core.autocrlf=true)

#[test]
#[ignore = "real-git"]
fn stages_commits_and_discards_crlf_files_without_changing_their_bytes() {
    let env = IsolatedGitEnv::with_options(IsolatedGitEnvOptions {
        autocrlf: true,
        ..IsolatedGitEnvOptions::default()
    });
    let stack = int_stack(&env);
    let repo = RepoFixture::in_env(&env)
        .commit(
            "a",
            FixtureCommit::with_files([("w.txt", "one\r\ntwo\r\n")]),
        )
        .build()
        .expect("fixture");
    let info = info_of(&repo, "fixture");
    write(&repo, "w.txt", "one\r\ntwo\r\nthree\r\n");
    smol::block_on(async {
        unwrap(
            stack
                .engine
                .working_tree
                .stage(&info, &PathSelection::Paths(vec![spec("w.txt")]), &o())
                .await,
        );
        unwrap(
            stack
                .engine
                .commit
                .commit(
                    &info,
                    &CommitOptions {
                        message: "crlf".to_owned(),
                        ..CommitOptions::default()
                    },
                    &o(),
                )
                .await,
        );
    });
    // Stored normalised (LF) in the repository, CRLF in the worktree.
    assert_eq!(
        git_raw(&repo, &["cat-file", "blob", "HEAD:w.txt"]),
        "one\ntwo\nthree\n"
    );
    write(&repo, "w.txt", "changed\r\n");
    smol::block_on(async {
        unwrap(
            stack
                .engine
                .working_tree
                .discard(
                    &info,
                    &[spec("w.txt")],
                    &PathSides {
                        staged: true,
                        worktree: true,
                    },
                    &o(),
                )
                .await,
        );
    });
    assert_eq!(
        read_worktree(&repo, "w.txt").as_deref(),
        Some("one\r\ntwo\r\nthree\r\n")
    );
    let stash = unwrap(smol::block_on(stack.engine.stash.push(
        &info,
        &StashPushOptions {
            message: Some("crlf stash".to_owned()),
            ..StashPushOptions::default()
        },
        &o(),
    )));
    assert_eq!(stash, None);
}

// real stderr classification

#[test]
#[ignore = "real-git"]
fn reports_index_locked_for_commit_stash_and_reset_while_index_lock_exists() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, ScenarioName::IndexLocked);
    let info = info_of(&repo, "fixture");
    write(&repo, "README.md", "x\n");
    smol::block_on(async {
        expect_err(
            stack
                .engine
                .commit
                .commit(
                    &info,
                    &CommitOptions {
                        message: "m".to_owned(),
                        allow_empty: true,
                        ..CommitOptions::default()
                    },
                    &o(),
                )
                .await,
            ErrorCode::IndexLocked,
        );
        expect_err(
            stack
                .engine
                .stash
                .push(&info, &StashPushOptions::default(), &o())
                .await,
            ErrorCode::IndexLocked,
        );
        expect_err(
            stack
                .engine
                .reset
                .reset(
                    &info,
                    &ResetOptions {
                        target: rev("HEAD"),
                        mode: ResetMode::Hard,
                        paths: vec![],
                    },
                    &o(),
                )
                .await,
            ErrorCode::IndexLocked,
        );
    });
}

#[test]
#[ignore = "real-git"]
fn reports_hook_rejected_for_a_failing_pre_commit_hook_with_its_output_and_not_found_for_a_missing_hook()
 {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, ScenarioName::Basic);
    let info = info_of(&repo, "fixture");
    let hook = repo.common_dir().join("hooks").join("pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(
        &hook,
        "#!/bin/sh\necho \"line one ✓\" >&2\necho \"line two\" >&2\nexit 3\n",
    )
    .unwrap();
    make_executable(&hook);
    let commit = |message: &str| CommitOptions {
        message: message.to_owned(),
        allow_empty: true,
        ..CommitOptions::default()
    };
    smol::block_on(async {
        let e = expect_err(
            stack.engine.commit.commit(&info, &commit("m"), &o()).await,
            ErrorCode::HookRejected,
        );
        assert_eq!(
            e.details().get("hookOutput").and_then(DetailValue::as_str),
            Some("line one ✓\nline two\n")
        );
        unwrap(
            stack
                .engine
                .hooks
                .set_enabled(&info, "pre-commit", false, &o())
                .await,
        );
        unwrap(
            stack
                .engine
                .commit
                .commit(&info, &commit("after disabling"), &o())
                .await,
        );
        expect_err(
            stack
                .engine
                .hooks
                .set_enabled(&info, "no-such-hook", true, &o())
                .await,
            ErrorCode::NotFound,
        );
    });
}

#[test]
#[ignore = "real-git"]
fn applies_and_stashes_paths_with_spaces_and_unicode() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, ScenarioName::UnicodePaths);
    let info = info_of(&repo, "fixture");
    write(&repo, "with space/file name.txt", "stashed ✓\n");
    write(&repo, "日本語/ファイル.md", "also\n");
    smol::block_on(async {
        let entry = unwrap(
            stack
                .engine
                .stash
                .push(
                    &info,
                    &StashPushOptions {
                        paths: vec![spec("with space/file name.txt")],
                        ..StashPushOptions::default()
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(entry.map(|e| e.index), Some(0));
        assert_eq!(
            read_worktree(&repo, "with space/file name.txt").as_deref(),
            Some("spaces\n")
        );
        assert_eq!(
            read_worktree(&repo, "日本語/ファイル.md").as_deref(),
            Some("also\n")
        );
        unwrap(
            stack
                .engine
                .stash
                .apply_paths(
                    &info,
                    0,
                    &[spec("with space/file name.txt")],
                    &StashApplyPathsOptions { staged: true },
                    &o(),
                )
                .await,
        );
        assert_eq!(staged_paths(&repo), ["with space/file name.txt"]);
        unwrap(
            stack
                .engine
                .working_tree
                .discard(
                    &info,
                    &[spec("[glob]{set}.txt"), spec("with space/file name.txt")],
                    &PathSides {
                        staged: true,
                        worktree: true,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            read_worktree(&repo, "with space/file name.txt").as_deref(),
            Some("spaces\n")
        );
    });
}
