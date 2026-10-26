//! Contract of `StashPort` (ADR-0003 layer C; port of `stash.contract.ts`).

use gitaverse_git_fixtures::{GitCallOptions, Repo};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{StashApplyOptions, StashApplyPathsOptions, StashPort, StashPushOptions};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{
    WriteSubject, expect_err, git, o, oid, read_worktree, ref_value, run_git, spec, staged_paths,
    status, unwrap, write,
};

/// The subject of every case.
pub type Subject = WriteSubject<dyn StashPort>;
type Make = ContractMake<Subject>;

/// `stash list` as `<oid> <subject>` lines, newest first.
fn stashes(repo: &Repo) -> Vec<String> {
    let out = git(repo, &["stash", "list", "--format=%H %gs"]);
    if out.is_empty() {
        Vec::new()
    } else {
        out.split('\n').map(str::to_owned).collect()
    }
}

/// The subjects of `stash list`, newest first.
fn subjects(repo: &Repo) -> Vec<String> {
    stashes(repo)
        .iter()
        .map(|l| l.split_once(' ').map_or("", |(_, s)| s).to_owned())
        .collect()
}

/// Pushes three entries (`one` oldest … `three` newest) touching README.md.
fn three_stashes(repo: &Repo) {
    for m in ["one", "two", "three"] {
        write(repo, "README.md", &format!("{m}\n"));
        run_git(repo, &["stash", "push", "-q", "-m", m]);
    }
}

fn plain() -> StashApplyOptions {
    StashApplyOptions::default()
}

fn push(message: Option<&str>) -> StashPushOptions {
    StashPushOptions {
        message: message.map(str::to_owned),
        ..StashPushOptions::default()
    }
}

// push

pub async fn stashes_local_changes_and_returns_stash_0(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    let entry = unwrap(s.port.push(&s.info, &push(Some("wip ✓")), &o()).await).expect("an entry");
    assert_eq!(entry.index, 0);
    assert_eq!(entry.message, "On main: wip ✓");
    assert_eq!(entry.base_oid.as_str(), repo.oid("a"));
    assert_eq!(Some(entry.oid.to_string()), ref_value(repo, "refs/stash"));
    assert_eq!(staged_paths(repo), Vec::<String>::new());
    assert_eq!(read_worktree(repo, "tracked.txt").as_deref(), Some("one\n"));
    assert_eq!(
        read_worktree(repo, "untracked.txt").as_deref(),
        Some("untracked\n")
    );
}

pub async fn returns_null_when_there_is_nothing_to_stash(make: &Make) {
    let s = make.make(S::Basic).await;
    assert_eq!(unwrap(s.port.push(&s.info, &push(None), &o()).await), None);
    assert_eq!(stashes(&s.repo.repo), Vec::<String>::new());
}

pub async fn stashes_only_the_given_paths(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    let entry = unwrap(
        s.port
            .push(
                &s.info,
                &StashPushOptions {
                    paths: vec![spec("tracked.txt")],
                    ..push(Some("partial"))
                },
                &o(),
            )
            .await,
    );
    assert_eq!(
        entry.map(|e| e.message).as_deref(),
        Some("On main: partial")
    );
    assert_eq!(read_worktree(repo, "tracked.txt").as_deref(), Some("one\n"));
    assert_eq!(
        read_worktree(repo, "staged.txt").as_deref(),
        Some("one\nstaged change\n")
    );
    assert!(staged_paths(repo).contains(&"staged.txt".to_owned()));
}

pub async fn includes_and_removes_untracked_files_with_include_untracked(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    write(repo, "new dir/nested.txt", "nested\n");
    let entry = unwrap(
        s.port
            .push(
                &s.info,
                &StashPushOptions {
                    include_untracked: true,
                    ..push(None)
                },
                &o(),
            )
            .await,
    )
    .expect("an entry");
    assert!(entry.untracked_oid.is_some());
    assert_eq!(read_worktree(repo, "untracked.txt"), None);
    assert_eq!(read_worktree(repo, "new dir/nested.txt"), None);
    assert_eq!(
        read_worktree(repo, "ignored.log").as_deref(),
        Some("ignored\n")
    );
    unwrap(s.port.pop(&s.info, 0, &plain(), &o()).await);
    assert_eq!(
        read_worktree(repo, "untracked.txt").as_deref(),
        Some("untracked\n")
    );
    assert_eq!(
        read_worktree(repo, "new dir/nested.txt").as_deref(),
        Some("nested\n")
    );
}

pub async fn keeps_the_index_with_keep_index_and_stashes_only_staged_changes_with_staged(
    make: &Make,
) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .push(
                &s.info,
                &StashPushOptions {
                    keep_index: true,
                    ..push(None)
                },
                &o(),
            )
            .await,
    );
    assert!(staged_paths(repo).contains(&"staged.txt".to_owned()));
    assert_eq!(read_worktree(repo, "tracked.txt").as_deref(), Some("one\n"));

    let second = make.make(S::DirtyTree).await;
    unwrap(
        second
            .port
            .push(
                &second.info,
                &StashPushOptions {
                    staged: true,
                    ..push(None)
                },
                &o(),
            )
            .await,
    );
    assert_eq!(staged_paths(&second.repo.repo), Vec::<String>::new());
    assert_eq!(
        read_worktree(&second.repo.repo, "tracked.txt").as_deref(),
        Some("one\nunstaged change\n")
    );
}

pub async fn refuses_staged_together_with_include_untracked_changing_nothing(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let before = status(&s.repo.repo);
    expect_err(
        s.port
            .push(
                &s.info,
                &StashPushOptions {
                    staged: true,
                    include_untracked: true,
                    ..push(None)
                },
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
    assert_eq!(status(&s.repo.repo), before);
}

// apply, pop and drop

pub async fn applies_an_entry_by_index_and_keeps_it(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    three_stashes(repo);
    unwrap(s.port.apply(&s.info, 1, &plain(), &o()).await);
    assert_eq!(read_worktree(repo, "README.md").as_deref(), Some("two\n"));
    assert_eq!(stashes(repo).len(), 3);
}

pub async fn restores_the_index_with_reinstate_index(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "README.md", "staged\n");
    run_git(repo, &["add", "--", "README.md"]);
    run_git(repo, &["stash", "push", "-q"]);
    unwrap(
        s.port
            .apply(
                &s.info,
                0,
                &StashApplyOptions {
                    reinstate_index: true,
                },
                &o(),
            )
            .await,
    );
    assert_eq!(staged_paths(repo), ["README.md"]);
}

pub async fn pops_apply_and_drop(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    three_stashes(repo);
    unwrap(s.port.pop(&s.info, 0, &plain(), &o()).await);
    assert_eq!(read_worktree(repo, "README.md").as_deref(), Some("three\n"));
    assert_eq!(subjects(repo), ["On main: two", "On main: one"]);
}

pub async fn reports_conflict_and_keeps_the_entry_when_the_apply_conflicts(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "README.md", "stashed\n");
    run_git(repo, &["stash", "push", "-q"]);
    write(repo, "README.md", "committed\n");
    run_git(repo, &["commit", "-q", "-am", "diverge"]);
    expect_err(
        s.port.pop(&s.info, 0, &plain(), &o()).await,
        ErrorCode::Conflict,
    );
    assert_eq!(stashes(repo).len(), 1);
}

pub async fn reports_would_overwrite_when_local_changes_block_the_apply(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "README.md", "stashed\n");
    run_git(repo, &["stash", "push", "-q"]);
    write(repo, "README.md", "local\n");
    expect_err(
        s.port.apply(&s.info, 0, &plain(), &o()).await,
        ErrorCode::WouldOverwrite,
    );
}

pub async fn drops_by_index(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    three_stashes(repo);
    unwrap(StashPort::drop(s.port.as_ref(), &s.info, 1, &o()).await);
    assert_eq!(subjects(repo), ["On main: three", "On main: one"]);
}

/// The `InvalidArgument` half (`-1`, `1.5`) cannot be expressed with Rust's `u32` index.
pub async fn reports_not_found_for_a_missing_index_and_invalid_argument_for_a_bad_one(make: &Make) {
    let s = make.make(S::Basic).await;
    expect_err(
        s.port.apply(&s.info, 0, &plain(), &o()).await,
        ErrorCode::NotFound,
    );
    three_stashes(&s.repo.repo);
    expect_err(
        s.port.apply(&s.info, 7, &plain(), &o()).await,
        ErrorCode::NotFound,
    );
    expect_err(
        s.port.pop(&s.info, 3, &plain(), &o()).await,
        ErrorCode::NotFound,
    );
    expect_err(
        StashPort::drop(s.port.as_ref(), &s.info, 3, &o()).await,
        ErrorCode::NotFound,
    );
}

// applyPaths

pub async fn restores_one_file_from_a_stash_to_the_worktree_only(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "README.md", "from stash\n");
    write(repo, "docs/guide.md", "also stashed\n");
    run_git(repo, &["stash", "push", "-q"]);
    unwrap(
        s.port
            .apply_paths(
                &s.info,
                0,
                &[spec("README.md")],
                &StashApplyPathsOptions::default(),
                &o(),
            )
            .await,
    );
    assert_eq!(
        read_worktree(repo, "README.md").as_deref(),
        Some("from stash\n")
    );
    assert_eq!(
        read_worktree(repo, "docs/guide.md").as_deref(),
        Some("# Guide\n")
    );
    assert_eq!(staged_paths(repo), Vec::<String>::new());
    assert_eq!(stashes(repo).len(), 1);
}

pub async fn also_stages_with_staged_true(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "README.md", "from stash\n");
    run_git(repo, &["stash", "push", "-q"]);
    unwrap(
        s.port
            .apply_paths(
                &s.info,
                0,
                &[spec("README.md")],
                &StashApplyPathsOptions { staged: true },
                &o(),
            )
            .await,
    );
    assert_eq!(staged_paths(repo), ["README.md"]);
}

pub async fn restores_a_file_from_the_untracked_part_of_a_stash(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "README.md", "tracked change\n");
    write(repo, "extra.txt", "untracked\n");
    run_git(repo, &["stash", "push", "-q", "--include-untracked"]);
    run_git(repo, &["clean", "-fdq"]);
    unwrap(
        s.port
            .apply_paths(
                &s.info,
                0,
                &[spec("extra.txt"), spec("README.md")],
                &StashApplyPathsOptions::default(),
                &o(),
            )
            .await,
    );
    assert_eq!(
        read_worktree(repo, "extra.txt").as_deref(),
        Some("untracked\n")
    );
    assert_eq!(
        read_worktree(repo, "README.md").as_deref(),
        Some("tracked change\n")
    );
    assert!(status(repo).contains(&"?? extra.txt".to_owned()));
}

pub async fn reports_not_found_for_a_path_the_stash_lacks_or_a_missing_entry(make: &Make) {
    let s = make.make(S::Basic).await;
    three_stashes(&s.repo.repo);
    let plain_paths = StashApplyPathsOptions::default();
    expect_err(
        s.port
            .apply_paths(&s.info, 0, &[spec("nope.txt")], &plain_paths, &o())
            .await,
        ErrorCode::NotFound,
    );
    expect_err(
        s.port
            .apply_paths(&s.info, 9, &[spec("README.md")], &plain_paths, &o())
            .await,
        ErrorCode::NotFound,
    );
    unwrap(
        s.port
            .apply_paths(&s.info, 0, &[], &plain_paths, &o())
            .await,
    );
}

// rename

pub async fn changes_one_message_keeping_every_index_oid_and_the_other_messages(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    three_stashes(repo);
    let before = stashes(repo);
    let renamed = unwrap(s.port.rename(&s.info, 1, "renamed ✓", &o()).await);
    assert_eq!(renamed.index, 1);
    assert_eq!(renamed.message, "renamed ✓");
    let after = stashes(repo);
    assert_eq!(after.len(), 3);
    assert_eq!(after[0], before[0]);
    assert_eq!(after[2], before[2]);
    let oid1 = before[1].split(' ').next().unwrap_or_default();
    assert_eq!(after[1], format!("{oid1} renamed ✓"));
}

pub async fn renames_the_newest_and_the_oldest_entry(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    three_stashes(repo);
    unwrap(s.port.rename(&s.info, 0, "newest", &o()).await);
    unwrap(s.port.rename(&s.info, 2, "oldest", &o()).await);
    assert_eq!(subjects(repo), ["newest", "On main: two", "oldest"]);
}

pub async fn reports_not_found_for_a_missing_entry_and_invalid_argument_for_an_empty_message(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    three_stashes(&s.repo.repo);
    expect_err(
        s.port.rename(&s.info, 3, "x", &o()).await,
        ErrorCode::NotFound,
    );
    expect_err(
        s.port.rename(&s.info, 0, "  ", &o()).await,
        ErrorCode::InvalidArgument,
    );
    assert_eq!(stashes(&s.repo.repo).len(), 3);
}

// create and store

pub async fn creates_a_stash_commit_without_touching_the_worktree_or_the_stash_list(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    let before = status(repo);
    let created = unwrap(s.port.create(&s.info, None, &o()).await).expect("a stash commit");
    assert_eq!(created.as_str().len(), 40);
    assert_eq!(status(repo), before);
    assert_eq!(stashes(repo), Vec::<String>::new());
    unwrap(s.port.store(&s.info, &created, "stored", &o()).await);
    assert_eq!(stashes(repo), [format!("{created} stored")]);
}

pub async fn returns_null_without_changes(make: &Make) {
    let s = make.make(S::Basic).await;
    assert_eq!(unwrap(s.port.create(&s.info, None, &o()).await), None);
    assert_eq!(
        unwrap(
            s.port
                .create(&s.info, Some(&[spec("README.md")]), &o())
                .await
        ),
        None
    );
}

pub async fn restricts_the_stash_commit_to_paths(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    let before = status(repo);
    let created = unwrap(
        s.port
            .create(
                &s.info,
                Some(&[spec("staged.txt"), spec("tracked.txt")]),
                &o(),
            )
            .await,
    )
    .expect("a stash commit");
    let c = created.as_str();
    assert_eq!(status(repo), before);
    assert_eq!(git(repo, &["rev-parse", &format!("{c}^1")]), repo.oid("a"));
    assert_eq!(
        git(repo, &["show", &format!("{c}^2:staged.txt")]),
        "one\nstaged change"
    );
    assert_eq!(git(repo, &["show", &format!("{c}^2:tracked.txt")]), "one");
    assert_eq!(
        git(repo, &["show", &format!("{c}:tracked.txt")]),
        "one\nunstaged change"
    );
    // Paths outside the selection keep their HEAD content.
    assert_eq!(git(repo, &["show", &format!("{c}:gone.txt")]), "one");
    assert!(!git(repo, &["ls-tree", "--name-only", c]).contains("added.txt"));
    // The result is a valid stash: it can be stored and applied.
    unwrap(s.port.store(&s.info, &oid(c), "partial", &o()).await);
    run_git(repo, &["reset", "-q", "--hard"]);
    unwrap(
        s.port
            .apply(
                &s.info,
                0,
                &StashApplyOptions {
                    reinstate_index: true,
                },
                &o(),
            )
            .await,
    );
    assert_eq!(
        read_worktree(repo, "tracked.txt").as_deref(),
        Some("one\nunstaged change\n")
    );
    assert_eq!(staged_paths(repo), ["staged.txt"]);
}

pub async fn fails_on_an_unborn_branch(make: &Make) {
    let s = make.make(S::Empty).await;
    let repo = &s.repo.repo;
    write(repo, "a.txt", "a\n");
    repo.git_with(&["add", "--", "a.txt"], &GitCallOptions::default())
        .expect("git add");
    expect_err(
        s.port.create(&s.info, Some(&[spec("a.txt")]), &o()).await,
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        s.port.create(&s.info, None, &o()).await,
        ErrorCode::PreconditionFailed,
    );
}

/// Binds the suite: one `#[test]` per case.
macro_rules! stash_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::stash, $make;
            stashes_local_changes_and_returns_stash_0,
            returns_null_when_there_is_nothing_to_stash,
            stashes_only_the_given_paths,
            includes_and_removes_untracked_files_with_include_untracked,
            keeps_the_index_with_keep_index_and_stashes_only_staged_changes_with_staged,
            refuses_staged_together_with_include_untracked_changing_nothing,
            applies_an_entry_by_index_and_keeps_it,
            restores_the_index_with_reinstate_index,
            pops_apply_and_drop,
            reports_conflict_and_keeps_the_entry_when_the_apply_conflicts,
            reports_would_overwrite_when_local_changes_block_the_apply,
            drops_by_index,
            reports_not_found_for_a_missing_index_and_invalid_argument_for_a_bad_one,
            restores_one_file_from_a_stash_to_the_worktree_only,
            also_stages_with_staged_true,
            restores_a_file_from_the_untracked_part_of_a_stash,
            reports_not_found_for_a_path_the_stash_lacks_or_a_missing_entry,
            changes_one_message_keeping_every_index_oid_and_the_other_messages,
            renames_the_newest_and_the_oldest_entry,
            reports_not_found_for_a_missing_entry_and_invalid_argument_for_an_empty_message,
            creates_a_stash_commit_without_touching_the_worktree_or_the_stash_list,
            returns_null_without_changes,
            restricts_the_stash_commit_to_paths,
            fails_on_an_unborn_branch,
        );
    };
}
