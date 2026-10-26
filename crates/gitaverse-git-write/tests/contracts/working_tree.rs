//! Contract of `WorkingTreePort` (ADR-0003 layer C; port of `working-tree.contract.ts`).

use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{ApplyPatchOptions, CleanOptions, PathSelection, PathSides, WorkingTreePort};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{
    WriteSubject, expect_err, git, o, read_worktree, rev, run_git, spec, staged_paths, status,
    unstaged_paths, unwrap, write,
};

/// The subject of every case.
pub type Subject = WriteSubject<dyn WorkingTreePort>;
type Make = ContractMake<Subject>;

fn readme_patch(from: &str, to: &str) -> String {
    [
        "diff --git a/README.md b/README.md",
        "--- a/README.md",
        "+++ b/README.md",
        "@@ -1 +1 @@",
        &format!("-{from}"),
        &format!("+{to}"),
        "",
    ]
    .join("\n")
}

fn apply(index: bool, worktree: bool, reverse: bool) -> ApplyPatchOptions {
    ApplyPatchOptions {
        index,
        worktree,
        reverse,
        check: false,
    }
}

fn sides(staged: bool, worktree: bool) -> PathSides {
    PathSides { staged, worktree }
}

fn paths(p: &[&str]) -> PathSelection {
    PathSelection::Paths(p.iter().map(|x| spec(x)).collect())
}

// stage

pub async fn stages_a_modified_file_and_a_deletion_leaving_others_alone(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    unwrap(
        s.port
            .stage(&s.info, &paths(&["tracked.txt", "deleted.txt"]), &o())
            .await,
    );
    let staged = staged_paths(&s.repo.repo);
    assert!(staged.contains(&"tracked.txt".to_owned()));
    assert!(staged.contains(&"deleted.txt".to_owned()));
    assert_eq!(unstaged_paths(&s.repo.repo), Vec::<String>::new());
    assert!(status(&s.repo.repo).contains(&"?? untracked.txt".to_owned()));
}

pub async fn stages_everything_with_all_untracked_files_included_and_ignored_ones_not(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    unwrap(s.port.stage(&s.info, &PathSelection::All, &o()).await);
    let st = status(&s.repo.repo);
    assert!(st.iter().all(|e| e.chars().nth(1) == Some(' ')), "{st:?}");
    assert!(st.contains(&"A  untracked.txt".to_owned()));
    assert!(!st.iter().any(|e| e.contains("ignored.log")));
}

pub async fn does_nothing_for_an_empty_selection(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let before = status(&s.repo.repo);
    unwrap(s.port.stage(&s.info, &paths(&[]), &o()).await);
    assert_eq!(status(&s.repo.repo), before);
}

pub async fn takes_paths_literally_spaces_unicode_and_glob_characters(make: &Make) {
    let s = make.make(S::UnicodePaths).await;
    let repo = &s.repo.repo;
    write(repo, "[glob]{set}.txt", "changed\n");
    write(repo, "g.txt", "must not be matched by a glob\n");
    write(repo, "with space/file name.txt", "changed\n");
    write(repo, "日本語/ファイル.md", "changed\n");
    unwrap(
        s.port
            .stage(
                &s.info,
                &paths(&[
                    "[glob]{set}.txt",
                    "with space/file name.txt",
                    "日本語/ファイル.md",
                ]),
                &o(),
            )
            .await,
    );
    let mut staged = staged_paths(repo);
    staged.sort();
    let mut expected = vec![
        "[glob]{set}.txt".to_owned(),
        "with space/file name.txt".to_owned(),
        "日本語/ファイル.md".to_owned(),
    ];
    expected.sort();
    assert_eq!(staged, expected);
}

pub async fn refuses_an_ignored_path_with_precondition_failed(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    expect_err(
        s.port.stage(&s.info, &paths(&["ignored.log"]), &o()).await,
        ErrorCode::PreconditionFailed,
    );
}

pub async fn reports_index_locked_while_index_lock_exists(make: &Make) {
    let s = make.make(S::IndexLocked).await;
    write(&s.repo.repo, "README.md", "changed\n");
    expect_err(
        s.port.stage(&s.info, &paths(&["README.md"]), &o()).await,
        ErrorCode::IndexLocked,
    );
}

// unstage

pub async fn unstages_selected_paths_only(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    unwrap(s.port.unstage(&s.info, &paths(&["staged.txt"]), &o()).await);
    let staged = staged_paths(&s.repo.repo);
    assert!(!staged.contains(&"staged.txt".to_owned()));
    assert!(staged.contains(&"added.txt".to_owned()));
    assert_eq!(
        read_worktree(&s.repo.repo, "staged.txt").as_deref(),
        Some("one\nstaged change\n")
    );
}

pub async fn unstages_everything_with_all(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    unwrap(s.port.unstage(&s.info, &PathSelection::All, &o()).await);
    assert_eq!(staged_paths(&s.repo.repo), Vec::<String>::new());
}

pub async fn works_in_a_repository_without_commits(make: &Make) {
    let s = make.make(S::Empty).await;
    let repo = &s.repo.repo;
    write(repo, "a.txt", "a\n");
    write(repo, "b.txt", "b\n");
    run_git(repo, &["add", "--", "a.txt", "b.txt"]);
    unwrap(s.port.unstage(&s.info, &paths(&["a.txt"]), &o()).await);
    assert_eq!(git(repo, &["ls-files"]), "b.txt");
    unwrap(s.port.unstage(&s.info, &PathSelection::All, &o()).await);
    assert_eq!(git(repo, &["ls-files"]), "");
    assert_eq!(read_worktree(repo, "a.txt").as_deref(), Some("a\n"));
}

pub async fn unstage_does_nothing_for_an_empty_selection(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let before = staged_paths(&s.repo.repo);
    unwrap(s.port.unstage(&s.info, &paths(&[]), &o()).await);
    assert_eq!(staged_paths(&s.repo.repo), before);
}

// applyPatch

pub async fn applies_to_the_index_only_leaving_the_worktree(make: &Make) {
    let s = make.make(S::Basic).await;
    unwrap(
        s.port
            .apply_patch(
                &s.info,
                &readme_patch("hello world", "patched"),
                &apply(true, false, false),
                &o(),
            )
            .await,
    );
    assert_eq!(git(&s.repo.repo, &["show", ":README.md"]), "patched");
    assert_eq!(
        read_worktree(&s.repo.repo, "README.md").as_deref(),
        Some("hello world\n")
    );
}

pub async fn applies_to_index_and_worktree_together(make: &Make) {
    let s = make.make(S::Basic).await;
    unwrap(
        s.port
            .apply_patch(
                &s.info,
                &readme_patch("hello world", "both"),
                &apply(true, true, false),
                &o(),
            )
            .await,
    );
    assert_eq!(git(&s.repo.repo, &["show", ":README.md"]), "both");
    assert_eq!(
        read_worktree(&s.repo.repo, "README.md").as_deref(),
        Some("both\n")
    );
}

pub async fn applies_to_the_worktree_only_and_in_reverse(make: &Make) {
    let s = make.make(S::Basic).await;
    unwrap(
        s.port
            .apply_patch(
                &s.info,
                &readme_patch("previous", "hello world"),
                &apply(false, true, true),
                &o(),
            )
            .await,
    );
    assert_eq!(
        read_worktree(&s.repo.repo, "README.md").as_deref(),
        Some("previous\n")
    );
    assert_eq!(git(&s.repo.repo, &["show", ":README.md"]), "hello world");
}

pub async fn only_checks_with_check_true(make: &Make) {
    let s = make.make(S::Basic).await;
    let check = ApplyPatchOptions {
        check: true,
        ..apply(true, true, false)
    };
    unwrap(
        s.port
            .apply_patch(&s.info, &readme_patch("hello world", "x"), &check, &o())
            .await,
    );
    assert_eq!(
        read_worktree(&s.repo.repo, "README.md").as_deref(),
        Some("hello world\n")
    );
    assert_eq!(staged_paths(&s.repo.repo), Vec::<String>::new());
}

pub async fn is_atomic_conflict_and_nothing_changes_when_one_hunk_does_not_apply(make: &Make) {
    let s = make.make(S::Basic).await;
    let patch = readme_patch("hello world", "changed")
        + &[
            "diff --git a/docs/guide.md b/docs/guide.md",
            "--- a/docs/guide.md",
            "+++ b/docs/guide.md",
            "@@ -1 +1 @@",
            "-# Not the content",
            "+# Other",
            "",
        ]
        .join("\n");
    expect_err(
        s.port
            .apply_patch(&s.info, &patch, &apply(true, true, false), &o())
            .await,
        ErrorCode::Conflict,
    );
    assert_eq!(
        read_worktree(&s.repo.repo, "README.md").as_deref(),
        Some("hello world\n")
    );
    assert_eq!(staged_paths(&s.repo.repo), Vec::<String>::new());
}

pub async fn refuses_no_target_an_empty_patch_and_garbage_with_invalid_argument(make: &Make) {
    let s = make.make(S::Basic).await;
    let p = readme_patch("hello world", "x");
    expect_err(
        s.port
            .apply_patch(&s.info, &p, &apply(false, false, false), &o())
            .await,
        ErrorCode::InvalidArgument,
    );
    expect_err(
        s.port
            .apply_patch(&s.info, "", &apply(true, false, false), &o())
            .await,
        ErrorCode::InvalidArgument,
    );
    expect_err(
        s.port
            .apply_patch(&s.info, "not a patch\n", &apply(true, false, false), &o())
            .await,
        ErrorCode::InvalidArgument,
    );
}

pub async fn keeps_crlf_line_endings_byte_for_byte(make: &Make) {
    let s = make.make(S::Crlf).await;
    let patch = [
        "diff --git a/windows.txt b/windows.txt",
        "--- a/windows.txt",
        "+++ b/windows.txt",
        "@@ -1,3 +1,3 @@",
        " one\r",
        "-two\r",
        "+TWO\r",
        " three\r",
        "",
    ]
    .join("\n");
    unwrap(
        s.port
            .apply_patch(&s.info, &patch, &apply(true, true, false), &o())
            .await,
    );
    assert_eq!(
        read_worktree(&s.repo.repo, "windows.txt").as_deref(),
        Some("one\r\nTWO\r\nthree\r\n")
    );
}

// discard

pub async fn restores_the_worktree_from_the_index_worktree_only(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .discard(
                &s.info,
                &[spec("tracked.txt"), spec("staged.txt")],
                &sides(false, true),
                &o(),
            )
            .await,
    );
    assert_eq!(read_worktree(repo, "tracked.txt").as_deref(), Some("one\n"));
    // staged.txt had no unstaged change: the staged content stays in both.
    assert_eq!(
        read_worktree(repo, "staged.txt").as_deref(),
        Some("one\nstaged change\n")
    );
    assert!(staged_paths(repo).contains(&"staged.txt".to_owned()));
}

pub async fn drops_staged_and_unstaged_changes_together(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .discard(
                &s.info,
                &[spec("staged.txt"), spec("deleted.txt")],
                &sides(true, true),
                &o(),
            )
            .await,
    );
    assert_eq!(read_worktree(repo, "staged.txt").as_deref(), Some("one\n"));
    assert_eq!(read_worktree(repo, "deleted.txt").as_deref(), Some("one\n"));
    assert!(!staged_paths(repo).contains(&"staged.txt".to_owned()));
}

pub async fn unstages_only_staged_side(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .discard(&s.info, &[spec("staged.txt")], &sides(true, false), &o())
            .await,
    );
    assert!(!staged_paths(repo).contains(&"staged.txt".to_owned()));
    assert_eq!(
        read_worktree(repo, "staged.txt").as_deref(),
        Some("one\nstaged change\n")
    );
}

pub async fn keeps_crlf_bytes_when_restoring(make: &Make) {
    let s = make.make(S::Crlf).await;
    let repo = &s.repo.repo;
    write(repo, "windows.txt", "changed\r\n");
    unwrap(
        s.port
            .discard(&s.info, &[spec("windows.txt")], &sides(true, true), &o())
            .await,
    );
    assert_eq!(
        read_worktree(repo, "windows.txt").as_deref(),
        Some("one\r\ntwo\r\nthree\r\n")
    );
    assert_eq!(
        read_worktree(repo, "mixed.txt").as_deref(),
        Some("one\r\ntwo\nthree\r\n")
    );
}

pub async fn removes_staged_additions_in_a_repository_without_commits(make: &Make) {
    let s = make.make(S::Empty).await;
    let repo = &s.repo.repo;
    write(repo, "new.txt", "new\n");
    run_git(repo, &["add", "--", "new.txt"]);
    unwrap(
        s.port
            .discard(&s.info, &[spec("new.txt")], &sides(true, true), &o())
            .await,
    );
    assert_eq!(read_worktree(repo, "new.txt"), None);
    assert_eq!(git(repo, &["ls-files"]), "");
}

pub async fn refuses_when_neither_side_is_chosen_empty_paths_do_nothing(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    expect_err(
        s.port
            .discard(&s.info, &[spec("tracked.txt")], &sides(false, false), &o())
            .await,
        ErrorCode::InvalidArgument,
    );
    unwrap(s.port.discard(&s.info, &[], &sides(true, true), &o()).await);
}

// clean

pub async fn lists_without_removing_on_dry_run_ignored_files_only_with_ignored(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let as_sorted = |v: Vec<gitaverse_domain::RepoRelativePath>| {
        let mut out: Vec<String> = v.iter().map(|p| p.as_str().to_owned()).collect();
        out.sort();
        out
    };
    let listed = unwrap(
        s.port
            .clean(
                &s.info,
                None,
                &CleanOptions {
                    directories: true,
                    ignored: false,
                    dry_run: true,
                },
                &o(),
            )
            .await,
    );
    assert_eq!(as_sorted(listed), [".gitignore", "untracked.txt"]);
    let with_ignored = unwrap(
        s.port
            .clean(
                &s.info,
                None,
                &CleanOptions {
                    directories: true,
                    ignored: true,
                    dry_run: true,
                },
                &o(),
            )
            .await,
    );
    assert_eq!(
        as_sorted(with_ignored),
        [".gitignore", "ignored.log", "untracked.txt"]
    );
    assert_eq!(
        read_worktree(&s.repo.repo, "untracked.txt").as_deref(),
        Some("untracked\n")
    );
}

pub async fn removes_untracked_files_and_directories_reporting_them(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "new dir/ünï.txt", "x\n");
    write(repo, "q\"uote.txt", "x\n");
    write(repo, "keep.txt", "x\n");
    let opts = CleanOptions {
        directories: true,
        ignored: false,
        dry_run: false,
    };
    let removed = unwrap(
        s.port
            .clean(
                &s.info,
                Some(&[spec("new dir"), spec("q\"uote.txt")]),
                &opts,
                &o(),
            )
            .await,
    );
    let mut removed: Vec<String> = removed.iter().map(|p| p.as_str().to_owned()).collect();
    removed.sort();
    assert_eq!(removed, ["new dir", "q\"uote.txt"]);
    assert_eq!(read_worktree(repo, "new dir/ünï.txt"), None);
    assert_eq!(read_worktree(repo, "keep.txt").as_deref(), Some("x\n"));
    assert_eq!(
        unwrap(s.port.clean(&s.info, Some(&[]), &opts, &o()).await),
        Vec::<gitaverse_domain::RepoRelativePath>::new()
    );
}

// restore

pub async fn restores_paths_from_a_revision_to_index_and_worktree(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .restore(
                &s.info,
                &rev(repo.oid("a")),
                &[spec("README.md")],
                &sides(true, true),
                &o(),
            )
            .await,
    );
    assert_eq!(read_worktree(repo, "README.md").as_deref(), Some("hello\n"));
    assert_eq!(git(repo, &["show", ":README.md"]), "hello");
}

pub async fn restores_only_the_staged_side(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .restore(
                &s.info,
                &rev(repo.oid("a")),
                &[spec("README.md")],
                &sides(true, false),
                &o(),
            )
            .await,
    );
    assert_eq!(
        read_worktree(repo, "README.md").as_deref(),
        Some("hello world\n")
    );
    assert_eq!(git(repo, &["show", ":README.md"]), "hello");
}

pub async fn removes_a_path_the_revision_lacks_not_found_for_an_unknown_path(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .restore(
                &s.info,
                &rev(repo.oid("a")),
                &[spec("docs/guide.md")],
                &sides(true, true),
                &o(),
            )
            .await,
    );
    assert_eq!(read_worktree(repo, "docs/guide.md"), None);
    expect_err(
        s.port
            .restore(
                &s.info,
                &rev(repo.oid("a")),
                &[spec("nowhere.txt")],
                &sides(true, true),
                &o(),
            )
            .await,
        ErrorCode::NotFound,
    );
}

pub async fn refuses_no_side_with_invalid_argument_empty_paths_do_nothing(make: &Make) {
    let s = make.make(S::Basic).await;
    expect_err(
        s.port
            .restore(
                &s.info,
                &rev("HEAD"),
                &[spec("README.md")],
                &sides(false, false),
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
    unwrap(
        s.port
            .restore(&s.info, &rev("HEAD"), &[], &sides(true, true), &o())
            .await,
    );
}

// removeFromIndex

pub async fn stops_tracking_a_file_and_a_directory_but_keeps_them_on_disk(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .remove_from_index(&s.info, &[spec("README.md"), spec("docs")], &o())
            .await,
    );
    assert_eq!(git(repo, &["ls-files"]), "src/index.ts");
    assert_eq!(
        read_worktree(repo, "README.md").as_deref(),
        Some("hello world\n")
    );
    assert_eq!(
        read_worktree(repo, "docs/guide.md").as_deref(),
        Some("# Guide\n")
    );
    unwrap(s.port.remove_from_index(&s.info, &[], &o()).await);
}

/// Binds the suite: one `#[test]` per case (attributes such as `#[ignore = "real-git"]` go
/// before the label).
macro_rules! working_tree_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::working_tree, $make;
            stages_a_modified_file_and_a_deletion_leaving_others_alone,
            stages_everything_with_all_untracked_files_included_and_ignored_ones_not,
            does_nothing_for_an_empty_selection,
            takes_paths_literally_spaces_unicode_and_glob_characters,
            refuses_an_ignored_path_with_precondition_failed,
            reports_index_locked_while_index_lock_exists,
            unstages_selected_paths_only,
            unstages_everything_with_all,
            works_in_a_repository_without_commits,
            unstage_does_nothing_for_an_empty_selection,
            applies_to_the_index_only_leaving_the_worktree,
            applies_to_index_and_worktree_together,
            applies_to_the_worktree_only_and_in_reverse,
            only_checks_with_check_true,
            is_atomic_conflict_and_nothing_changes_when_one_hunk_does_not_apply,
            refuses_no_target_an_empty_patch_and_garbage_with_invalid_argument,
            keeps_crlf_line_endings_byte_for_byte,
            restores_the_worktree_from_the_index_worktree_only,
            drops_staged_and_unstaged_changes_together,
            unstages_only_staged_side,
            keeps_crlf_bytes_when_restoring,
            removes_staged_additions_in_a_repository_without_commits,
            refuses_when_neither_side_is_chosen_empty_paths_do_nothing,
            lists_without_removing_on_dry_run_ignored_files_only_with_ignored,
            removes_untracked_files_and_directories_reporting_them,
            restores_paths_from_a_revision_to_index_and_worktree,
            restores_only_the_staged_side,
            removes_a_path_the_revision_lacks_not_found_for_an_unknown_path,
            refuses_no_side_with_invalid_argument_empty_paths_do_nothing,
            stops_tracking_a_file_and_a_directory_but_keeps_them_on_disk,
        );
    };
}
