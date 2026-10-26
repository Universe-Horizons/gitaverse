//! Every conflict type (content, add/add, delete/modify both ways, rename/rename,
//! rename/delete, binary, submodule, unicode path) through merge, cherry-pick and rebase on real
//! git: listing, stage contents, quick resolve to each side, marking resolved and finishing the
//! operation. Port of `rewrite/conflicts.int.test.ts`; every test builds its own isolated
//! environment.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test helpers fail like assertions; plain emptiness assertions as in TS"
)]

mod support;

use std::collections::BTreeMap;

use gitaverse_domain::{ConflictKind, RepositoryOperationState};
use gitaverse_git_fixtures::{BranchOptions, CheckoutOptions, CommitOptions, IsolatedGitEnv, Repo};
use gitaverse_kernel::{ErrorCode, MessageParam};
use gitaverse_ports::{
    CherryPickOptions, ConflictEntry, ConflictEntryType, ConflictSide, FastForwardMode,
    MergeOptions, MergeOutcome, MergeToolCommand, RebaseStartOptions, SequenceOutcome,
    SequencerState, StageReadOptions, StopReason, StoppedOutcome,
};
use support::{
    GITLINK_OURS, IntStack, build, build_scenario, expect_err, git_fail, git_text, info_of,
    int_stack, o, oid, rel, rev, run, unwrap,
};

type Expected = (String, ConflictKind, ConflictEntryType);

/// Conflicts of merging `theirs` into `main` (ours = main).
fn expected(name: &str) -> Vec<Expected> {
    let file = |p: &str, k| (p.to_owned(), k, ConflictEntryType::File);
    match name {
        "content" => vec![file("f.txt", ConflictKind::BothModified)],
        "add-add" => vec![file("new.txt", ConflictKind::BothAdded)],
        "delete-modify" => vec![file("f.txt", ConflictKind::DeletedByUs)],
        "modify-delete" => vec![file("f.txt", ConflictKind::DeletedByThem)],
        "rename-rename" => vec![
            file("f.txt", ConflictKind::BothDeleted),
            file("ours.txt", ConflictKind::AddedByUs),
            file("theirs.txt", ConflictKind::AddedByThem),
        ],
        "rename-delete" => vec![file("moved.txt", ConflictKind::DeletedByThem)],
        "binary" => vec![file("img.bin", ConflictKind::BothModified)],
        "submodule" => vec![(
            "sub".to_owned(),
            ConflictKind::BothModified,
            ConflictEntryType::Submodule,
        )],
        "unicode-path" => vec![file("dír/ñame with space.txt", ConflictKind::BothModified)],
        other => panic!("unknown scenario {other}"),
    }
}

fn summary(entries: &[ConflictEntry]) -> Vec<Expected> {
    entries
        .iter()
        .map(|e| (e.path.as_str().to_owned(), e.kind, e.entry_type))
        .collect()
}

/// `git status --porcelain=v1 -z` XY of every unmerged path.
fn status_xy(repo: &Repo) -> BTreeMap<String, String> {
    let out = repo
        .git(&["-c", "core.quotepath=false", "status", "--porcelain", "-z"])
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|rec| rec.chars().count() > 3)
        .map(|rec| (rec[3..].to_owned(), rec[..2].to_owned()))
        .collect()
}

fn xy_of_kind(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::BothDeleted => "DD",
        ConflictKind::AddedByUs => "AU",
        ConflictKind::DeletedByThem => "UD",
        ConflictKind::AddedByThem => "UA",
        ConflictKind::DeletedByUs => "DU",
        ConflictKind::BothAdded => "AA",
        ConflictKind::BothModified => "UU",
    }
}

fn ls_stage(repo: &Repo, path: &str) -> String {
    git_text(
        repo,
        &["-c", "core.quotepath=false", "ls-files", "-s", "--", path],
    )
}

struct Case {
    // Field order matters: the engine (and its pools) go before the repository and its
    // environment.
    stack: IntStack,
    repo: Repo,
    info: gitaverse_domain::RepositoryInfo,
    _env: IsolatedGitEnv,
}

fn case(name: &str) -> Case {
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

fn merged(name: &str) -> Case {
    let c = case(name);
    git_fail(&c.repo, &["merge", "theirs"]);
    c
}

fn completed(out: &SequenceOutcome) {
    assert!(
        matches!(out, SequenceOutcome::Completed { .. }),
        "expected completed, got {out:?}"
    );
}

fn stopped_merge(out: MergeOutcome) -> StoppedOutcome {
    match out {
        MergeOutcome::Stopped(s) => s,
        other => panic!("expected stopped, got {other:?}"),
    }
}

fn stopped(out: SequenceOutcome) -> StoppedOutcome {
    match out {
        SequenceOutcome::Stopped(s) => s,
        other => panic!("expected stopped, got {other:?}"),
    }
}

fn merge_stops_with_the_conflicts_git_status_reports(name: &str) {
    let Case {
        stack, repo, info, ..
    } = &case(name);
    let e = &stack.engine;
    let out = stopped_merge(unwrap(run(e.merge.merge(
        info,
        &MergeOptions::new(rev("theirs"), FastForwardMode::No),
        &o(),
    ))));
    assert_eq!(out.reason, StopReason::Conflicts);
    assert!(matches!(
        out.operation,
        RepositoryOperationState::Merge { .. }
    ));
    assert_eq!(
        out.head.as_ref().map(ToString::to_string),
        Some(git_text(repo, &["rev-parse", "HEAD"]))
    );
    assert_eq!(summary(&out.conflicts), expected(name));
    let listed = unwrap(run(e.conflicts.list(info, &o())));
    assert_eq!(listed, out.conflicts);
    let xy = status_xy(repo);
    for c in &listed {
        assert_eq!(
            xy.get(c.path.as_str()).map(String::as_str),
            Some(xy_of_kind(c.kind))
        );
    }
    let state = unwrap(run(e.sequencer.state(info, &o())));
    assert!(matches!(
        state.operation,
        RepositoryOperationState::Merge { .. }
    ));
    assert_eq!(state.conflicts, listed);
}

fn reads_every_stage_with_the_blob_bytes_git_stores(name: &str) {
    let Case {
        stack, repo, info, ..
    } = &merged(name);
    let e = &stack.engine;
    for c in unwrap(run(e.conflicts.list(info, &o()))) {
        let stages = unwrap(run(e.conflicts.stages(
            info,
            &c.path,
            &StageReadOptions::default(),
            &o(),
        )));
        assert_eq!(stages.kind, c.kind);
        assert_eq!(stages.entry_type, c.entry_type);
        for (stage, content) in [
            (&c.base, &stages.base),
            (&c.ours, &stages.ours),
            (&c.theirs, &stages.theirs),
        ] {
            let Some(stage) = stage else {
                assert!(content.is_none());
                continue;
            };
            let content = content.as_ref().unwrap();
            assert_eq!(content.oid, stage.oid);
            assert_eq!(content.mode, stage.mode);
            if c.entry_type == ConflictEntryType::Submodule {
                assert!(content.bytes.is_empty());
                assert_eq!(content.size, 0);
            } else {
                let blob = repo.git(&["cat-file", "blob", stage.oid.as_str()]).unwrap();
                assert_eq!(content.bytes, blob.stdout);
                assert_eq!(content.size, u64::try_from(blob.stdout.len()).unwrap());
                assert!(!content.truncated);
            }
        }
    }
}

fn take_side_resolves_index_and_worktree_to_that_side(name: &str, side: ConflictSide) {
    let Case {
        stack, repo, info, ..
    } = &merged(name);
    let e = &stack.engine;
    let entries = unwrap(run(e.conflicts.list(info, &o())));
    let paths: Vec<_> = entries.iter().map(|c| c.path.clone()).collect();
    unwrap(run(e.conflicts.take_side(info, &paths, side, &o())));
    assert!(unwrap(run(e.conflicts.list(info, &o()))).is_empty());
    for c in &entries {
        let stage = match side {
            ConflictSide::Ours => &c.ours,
            ConflictSide::Theirs => &c.theirs,
        };
        let file = repo.path().join(c.path.as_str());
        let Some(stage) = stage else {
            assert_eq!(ls_stage(repo, c.path.as_str()), "");
            assert!(!file.exists(), "{} still exists", c.path);
            continue;
        };
        assert_eq!(
            ls_stage(repo, c.path.as_str()),
            format!("{} {} 0\t{}", stage.mode, stage.oid, c.path)
        );
        if c.entry_type == ConflictEntryType::File {
            let blob = repo.git(&["cat-file", "blob", stage.oid.as_str()]).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), blob.stdout);
        }
    }
    completed(&unwrap(run(e.sequencer.continue_operation(info, &o()))));
    let parents = git_text(repo, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split(' ').count(), 3);
    assert_eq!(
        unwrap(run(e.sequencer.state(info, &o()))).operation,
        RepositoryOperationState::None
    );
}

fn mark_resolved_stages_hand_edited_results_and_deletions(name: &str) {
    let Case {
        stack, repo, info, ..
    } = &merged(name);
    let e = &stack.engine;
    let entries = unwrap(run(e.conflicts.list(info, &o())));
    for c in &entries {
        if c.entry_type == ConflictEntryType::Submodule {
            // Record ours' gitlink without a checkout (what `git add sub` would do for a
            // checkout).
            let gitlink = c
                .ours
                .as_ref()
                .map_or_else(|| GITLINK_OURS.to_owned(), |s| s.oid.to_string());
            repo.git(&[
                "update-index",
                "--cacheinfo",
                &format!("160000,{gitlink},{}", c.path),
            ])
            .unwrap();
        } else if c.ours.is_none() {
            let _ = repo.delete_file(c.path.as_str());
        } else {
            repo.write_file(c.path.as_str(), "hand merged\n").unwrap();
        }
    }
    let files: Vec<_> = entries
        .iter()
        .filter(|c| c.entry_type != ConflictEntryType::Submodule)
        .map(|c| c.path.clone())
        .collect();
    if !files.is_empty() {
        unwrap(run(e.conflicts.mark_resolved(info, &files, &o())));
    }
    assert!(unwrap(run(e.conflicts.list(info, &o()))).is_empty());
    for c in &entries {
        if c.entry_type == ConflictEntryType::Submodule || c.ours.is_none() {
            continue;
        }
        let blob = git_text(repo, &["hash-object", "--", c.path.as_str()]);
        assert!(ls_stage(repo, c.path.as_str()).contains(&format!("{blob} 0\t")));
    }
    completed(&unwrap(run(e.sequencer.continue_operation(info, &o()))));
}

fn cherry_pick_stops_with_the_same_conflicts_and_abort_restores_head(name: &str) {
    let Case {
        stack, repo, info, ..
    } = &case(name);
    let e = &stack.engine;
    let head = git_text(repo, &["rev-parse", "HEAD"]);
    let theirs = oid(&git_text(repo, &["rev-parse", "theirs"]));
    let pick = CherryPickOptions {
        oids: vec![theirs.clone()],
        ..CherryPickOptions::default()
    };
    let out = stopped(unwrap(run(e.cherry_pick.pick(info, &pick, &o()))));
    assert_eq!(out.reason, StopReason::Conflicts);
    assert_eq!(
        out.operation,
        RepositoryOperationState::CherryPick { head: theirs }
    );
    assert_eq!(summary(&out.conflicts), expected(name));
    unwrap(run(e.sequencer.abort(info, &o())));
    assert_eq!(git_text(repo, &["rev-parse", "HEAD"]), head);
    assert!(unwrap(run(e.conflicts.list(info, &o()))).is_empty());
    assert_eq!(git_text(repo, &["status", "--porcelain"]), "");
}

fn rebase_stops_in_rebase_state_skip_finishes_abort_restores_the_branch(name: &str) {
    let Case {
        stack, repo, info, ..
    } = &case(name);
    let e = &stack.engine;
    repo.git(&["checkout", "-q", "theirs"]).unwrap();
    let theirs_head = git_text(repo, &["rev-parse", "HEAD"]);
    let upstream = RebaseStartOptions {
        upstream: Some(rev("main")),
        ..RebaseStartOptions::default()
    };
    let out = stopped(unwrap(run(e.rebase.start(info, &upstream, &o()))));
    assert_eq!(out.reason, StopReason::Conflicts);
    assert!(matches!(
        out.operation,
        RepositoryOperationState::Rebase { .. }
    ));
    assert!(!out.conflicts.is_empty());
    let state = unwrap(run(e.sequencer.state(info, &o())));
    assert!(matches!(
        state.operation,
        RepositoryOperationState::Rebase { .. }
    ));
    assert_eq!(state.stopped_at, Some(oid(&theirs_head)));
    unwrap(run(e.sequencer.abort(info, &o())));
    assert_eq!(git_text(repo, &["rev-parse", "HEAD"]), theirs_head);
    assert_eq!(
        git_text(repo, &["symbolic-ref", "HEAD"]),
        "refs/heads/theirs"
    );

    let again = unwrap(run(e.rebase.start(info, &upstream, &o())));
    assert!(matches!(again, SequenceOutcome::Stopped(_)));
    completed(&unwrap(run(e.sequencer.skip(info, &o()))));
    // The only theirs commit was skipped: theirs now equals main.
    assert_eq!(
        git_text(repo, &["rev-parse", "HEAD"]),
        git_text(repo, &["rev-parse", "main"])
    );
}

macro_rules! conflict_type_tests {
    ($($module:ident => $name:literal),+ $(,)?) => {
        $(
            mod $module {
                use super::*;

                #[test]
                #[ignore = "real-git"]
                fn merge_stops_with_the_conflicts_git_status_reports() {
                    super::merge_stops_with_the_conflicts_git_status_reports($name);
                }

                #[test]
                #[ignore = "real-git"]
                fn reads_every_stage_with_the_blob_bytes_git_stores() {
                    super::reads_every_stage_with_the_blob_bytes_git_stores($name);
                }

                #[test]
                #[ignore = "real-git"]
                fn take_side_ours_resolves_index_and_worktree_to_that_side() {
                    take_side_resolves_index_and_worktree_to_that_side($name, ConflictSide::Ours);
                }

                #[test]
                #[ignore = "real-git"]
                fn take_side_theirs_resolves_index_and_worktree_to_that_side() {
                    take_side_resolves_index_and_worktree_to_that_side(
                        $name,
                        ConflictSide::Theirs,
                    );
                }

                #[test]
                #[ignore = "real-git"]
                fn mark_resolved_stages_hand_edited_results_and_deletions() {
                    super::mark_resolved_stages_hand_edited_results_and_deletions($name);
                }

                #[test]
                #[ignore = "real-git"]
                fn cherry_pick_stops_with_the_same_conflicts_and_abort_restores_head() {
                    super::cherry_pick_stops_with_the_same_conflicts_and_abort_restores_head(
                        $name,
                    );
                }

                #[test]
                #[ignore = "real-git"]
                fn rebase_stops_in_rebase_state_skip_finishes_abort_restores_the_branch() {
                    super::rebase_stops_in_rebase_state_skip_finishes_abort_restores_the_branch(
                        $name,
                    );
                }
            }
        )+
    };
}

conflict_type_tests! {
    content => "content",
    add_add => "add-add",
    delete_modify => "delete-modify",
    modify_delete => "modify-delete",
    rename_rename => "rename-rename",
    rename_delete => "rename-delete",
    binary => "binary",
    submodule => "submodule",
    unicode_path => "unicode-path",
}

// conflict port edge cases

#[test]
#[ignore = "real-git"]
fn stages_honours_max_bytes_and_reports_truncation() {
    let Case { stack, info, .. } = &merged("content");
    let e = &stack.engine;
    let path = rel("f.txt");
    let s = unwrap(run(e.conflicts.stages(
        info,
        &path,
        &StageReadOptions { max_bytes: Some(4) },
        &o(),
    )));
    let ours = s.ours.unwrap();
    assert_eq!(ours.bytes.len(), 4);
    assert!(ours.truncated);
    assert!(ours.size > 4);
    let zero = unwrap(run(e.conflicts.stages(
        info,
        &path,
        &StageReadOptions { max_bytes: Some(0) },
        &o(),
    )));
    assert!(zero.theirs.unwrap().bytes.is_empty());
}

#[test]
#[ignore = "real-git"]
fn refuses_paths_that_are_not_conflicted_changing_nothing() {
    let Case {
        stack, repo, info, ..
    } = &merged("content");
    let e = &stack.engine;
    let before = repo.state().unwrap();
    let err = expect_err(
        run(e.conflicts.take_side(
            info,
            &[rel("f.txt"), rel("README.md")],
            ConflictSide::Ours,
            &o(),
        )),
        ErrorCode::NotFound,
    );
    assert_eq!(
        err.message().params,
        [("path", MessageParam::Text("README.md".to_owned()))]
    );
    assert_eq!(repo.state().unwrap(), before);
    expect_err(
        run(e
            .conflicts
            .stages(info, &rel("README.md"), &StageReadOptions::default(), &o())),
        ErrorCode::NotFound,
    );
    let tool = MergeToolCommand {
        executable: "true".into(),
        args: vec![],
        trust_exit_code: false,
    };
    expect_err(
        run(e.merge_tool.launch(info, &rel("nope.txt"), &tool, &o())),
        ErrorCode::NotFound,
    );
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn take_side_never_deletes_through_a_symlinked_parent_directory() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, |b| {
        b.commit(
            "root",
            CommitOptions::with_files([("README.md", "readme\n")]),
        )
        .commit("base", CommitOptions::with_files([("d/x.txt", "base\n")]))
        .branch("theirs", BranchOptions::default())
        .commit("ours", CommitOptions::default().remove("d/x.txt"))
        .checkout("theirs", CheckoutOptions::default())
        .commit(
            "theirs",
            CommitOptions::with_files([("d/x.txt", "theirs\n")]),
        )
        .checkout("main", CheckoutOptions::default())
    });
    let info = info_of(&repo, "symlink");
    git_fail(&repo, &["merge", "theirs"]);
    // The worktree's `d` is replaced by a link to a directory outside the repository.
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("x.txt"), "precious\n").unwrap();
    std::fs::remove_dir_all(repo.path().join("d")).unwrap();
    std::os::unix::fs::symlink(outside.path(), repo.path().join("d")).unwrap();
    unwrap(run(stack.engine.conflicts.take_side(
        &info,
        &[rel("d/x.txt")],
        ConflictSide::Ours,
        &o(),
    )));
    assert_eq!(
        std::fs::read_to_string(outside.path().join("x.txt")).unwrap(),
        "precious\n"
    );
    assert!(unwrap(run(stack.engine.conflicts.list(&info, &o()))).is_empty());
}

#[test]
#[ignore = "real-git"]
fn lists_nothing_in_a_clean_repository() {
    let Case { stack, info, .. } = &case("content");
    let e = &stack.engine;
    assert!(unwrap(run(e.conflicts.list(info, &o()))).is_empty());
    assert_eq!(
        unwrap(run(e.sequencer.state(info, &o()))),
        SequencerState {
            operation: RepositoryOperationState::None,
            conflicts: vec![],
            stopped_at: None,
            remaining: None,
        }
    );
}

#[test]
#[ignore = "real-git"]
fn handles_many_conflicted_paths_in_one_call_pathspecs_through_stdin() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let names: Vec<String> = (0..400)
        .map(|i| {
            format!(
                "deep/directory-{i:04}/a fairly long file name, to exceed the argv budget {i}.txt"
            )
        })
        .collect();
    let all = |content: &str| {
        CommitOptions::with_files(names.iter().map(|n| (n.clone(), content.to_owned())))
    };
    let repo = build(&env, |b| {
        b.commit("base", all("base\n"))
            .branch("theirs", BranchOptions::default())
            .commit("ours", all("ours\n"))
            .checkout("theirs", CheckoutOptions::default())
            .commit("theirs", all("theirs\n"))
            .checkout("main", CheckoutOptions::default())
    });
    let info = info_of(&repo, "many");
    git_fail(&repo, &["merge", "theirs"]);
    let e = &stack.engine;
    let entries = unwrap(run(e.conflicts.list(&info, &o())));
    assert_eq!(entries.len(), 400);
    let half: Vec<_> = entries[..200].iter().map(|c| c.path.clone()).collect();
    let rest: Vec<_> = entries[200..].iter().map(|c| c.path.clone()).collect();
    unwrap(run(e.conflicts.take_side(
        &info,
        &half,
        ConflictSide::Theirs,
        &o(),
    )));
    for p in &rest {
        repo.write_file(p.as_str(), "merged\n").unwrap();
    }
    unwrap(run(e.conflicts.mark_resolved(&info, &rest, &o())));
    assert!(unwrap(run(e.conflicts.list(&info, &o()))).is_empty());
    assert_eq!(
        std::fs::read_to_string(repo.path().join(half[0].as_str())).unwrap(),
        "theirs\n"
    );
}
