//! Contract of `RefUpdatePort` (ADR-0003 layer C; port of `ref-update.contract.ts`).

use gitaverse_domain::{Oid, TreeEntry, TreeEntryType};
use gitaverse_git_fixtures::GitCallOptions;
use gitaverse_kernel::{DetailValue, ErrorCode};
use gitaverse_ports::{
    ExpectedOld, ReadTreeOptions, RefUpdatePort, UpdatableRef, WriteTreeOptions,
};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{
    WriteSubject, expect_err, git, o, oid, r, ref_value, rel, rev, run_git, unwrap,
};

/// The subject of every case.
pub type Subject = WriteSubject<dyn RefUpdatePort>;
type Make = ContractMake<Subject>;

fn named(name: &str) -> UpdatableRef {
    UpdatableRef::Ref(r(name))
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn entry(path: &str, mode: &str, entry_type: TreeEntryType, oid: Oid) -> TreeEntry {
    TreeEntry {
        path: rel(path),
        mode: mode.to_owned(),
        entry_type,
        oid,
        size: None,
    }
}

// update

pub async fn moves_a_ref_when_the_expected_old_value_matches_with_a_reflog_entry(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .update(
                &s.info,
                &named("refs/heads/feature"),
                &oid(repo.oid("a")),
                &ExpectedOld::Oid(oid(repo.oid("b"))),
                "undo: move feature",
                &o(),
            )
            .await,
    );
    assert_eq!(
        ref_value(repo, "refs/heads/feature").as_deref(),
        Some(repo.oid("a"))
    );
    assert_eq!(
        git(
            repo,
            &["reflog", "show", "-1", "--format=%gs", "refs/heads/feature"]
        ),
        "undo: move feature"
    );
}

pub async fn returns_precondition_failed_and_changes_nothing_when_the_old_value_differs(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let e = expect_err(
        s.port
            .update(
                &s.info,
                &named("refs/heads/feature"),
                &oid(repo.oid("a")),
                &ExpectedOld::Oid(oid(repo.oid("c"))),
                "x",
                &o(),
            )
            .await,
        ErrorCode::PreconditionFailed,
    );
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("refChanged")
    );
    assert_eq!(
        ref_value(repo, "refs/heads/feature").as_deref(),
        Some(repo.oid("b"))
    );
}

pub async fn creates_only_when_expected_old_is_null_with_a_reflog(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .update(
                &s.info,
                &named("refs/gitaverse/snap/1"),
                &oid(repo.oid("a")),
                &ExpectedOld::MustNotExist,
                "snapshot",
                &o(),
            )
            .await,
    );
    assert_eq!(
        ref_value(repo, "refs/gitaverse/snap/1").as_deref(),
        Some(repo.oid("a"))
    );
    assert_eq!(
        git(
            repo,
            &["reflog", "show", "--format=%gs", "refs/gitaverse/snap/1"]
        ),
        "snapshot"
    );
    expect_err(
        s.port
            .update(
                &s.info,
                &named("refs/heads/feature"),
                &oid(repo.oid("a")),
                &ExpectedOld::MustNotExist,
                "x",
                &o(),
            )
            .await,
        ErrorCode::PreconditionFailed,
    );
}

pub async fn updates_unconditionally_without_expected_old_and_head_moves_its_branch(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .update(
                &s.info,
                &named("refs/heads/feature"),
                &oid(repo.oid("c")),
                &ExpectedOld::Unconditional,
                "x",
                &o(),
            )
            .await,
    );
    assert_eq!(
        ref_value(repo, "refs/heads/feature").as_deref(),
        Some(repo.oid("c"))
    );
    unwrap(
        s.port
            .update(
                &s.info,
                &UpdatableRef::Head,
                &oid(repo.oid("a")),
                &ExpectedOld::Oid(oid(repo.oid("c"))),
                "move head",
                &o(),
            )
            .await,
    );
    assert_eq!(
        ref_value(repo, "refs/heads/main").as_deref(),
        Some(repo.oid("a"))
    );
    assert_eq!(git(repo, &["symbolic-ref", "HEAD"]), "refs/heads/main");
}

pub async fn expects_a_missing_ref_for_a_stale_cas_on_a_deleted_ref(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    run_git(repo, &["branch", "-D", "feature"]);
    expect_err(
        s.port
            .update(
                &s.info,
                &named("refs/heads/feature"),
                &oid(repo.oid("a")),
                &ExpectedOld::Oid(oid(repo.oid("b"))),
                "x",
                &o(),
            )
            .await,
        ErrorCode::PreconditionFailed,
    );
}

/// A bad ref name cannot be built in Rust (`RefName` validates); the empty reason remains.
pub async fn refuses_an_empty_reason_and_a_bad_ref_name(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    expect_err(
        s.port
            .update(
                &s.info,
                &named("refs/heads/x"),
                &oid(repo.oid("a")),
                &ExpectedOld::MustNotExist,
                " ",
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
    assert!(gitaverse_domain::RefName::parse("refs/heads/a..b").is_err());
}

pub async fn works_with_sha256_object_ids(make: &Make) {
    let s = make.make(S::Sha256).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .update(
                &s.info,
                &named("refs/heads/side"),
                &oid(repo.oid("a")),
                &ExpectedOld::MustNotExist,
                "create",
                &o(),
            )
            .await,
    );
    assert_eq!(
        ref_value(repo, "refs/heads/side").as_deref(),
        Some(repo.oid("a"))
    );
    unwrap(
        s.port
            .delete(
                &s.info,
                &r("refs/heads/side"),
                Some(&oid(repo.oid("a"))),
                &o(),
            )
            .await,
    );
    assert_eq!(ref_value(repo, "refs/heads/side"), None);
}

// delete

pub async fn deletes_with_or_without_cas_precondition_failed_on_mismatch_missing_ref_is_fine(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let feature = r("refs/heads/feature");
    expect_err(
        s.port
            .delete(&s.info, &feature, Some(&oid(repo.oid("a"))), &o())
            .await,
        ErrorCode::PreconditionFailed,
    );
    unwrap(
        s.port
            .delete(&s.info, &feature, Some(&oid(repo.oid("b"))), &o())
            .await,
    );
    assert_eq!(ref_value(repo, "refs/heads/feature"), None);
    unwrap(s.port.delete(&s.info, &feature, None, &o()).await);
    expect_err(
        s.port
            .delete(&s.info, &feature, Some(&oid(repo.oid("b"))), &o())
            .await,
        ErrorCode::PreconditionFailed,
    );
}

// symbolicUpdate

pub async fn points_head_at_another_branch_without_touching_the_worktree(make: &Make) {
    let s = make.make(S::Basic).await;
    unwrap(
        s.port
            .symbolic_update(&s.info, &UpdatableRef::Head, &r("refs/heads/feature"), &o())
            .await,
    );
    assert_eq!(
        git(&s.repo.repo, &["symbolic-ref", "HEAD"]),
        "refs/heads/feature"
    );
}

// trees and objects

pub async fn writes_the_index_as_a_tree(make: &Make) {
    let s = make.make(S::Basic).await;
    let tree = unwrap(
        s.port
            .write_tree(&s.info, &WriteTreeOptions::default(), &o())
            .await,
    );
    assert_eq!(
        tree.as_str(),
        git(&s.repo.repo, &["rev-parse", "HEAD^{tree}"])
    );
}

pub async fn uses_a_separate_index_file_without_touching_the_real_index(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let repo = &s.repo.repo;
    let index_file = Some(repo.git_dir().join("backup.index"));
    unwrap(
        s.port
            .read_tree(
                &s.info,
                &rev(repo.oid("a")),
                &ReadTreeOptions {
                    reset: false,
                    index_file: index_file.clone(),
                },
                &o(),
            )
            .await,
    );
    let backup = unwrap(
        s.port
            .write_tree(&s.info, &WriteTreeOptions { index_file }, &o())
            .await,
    );
    assert_eq!(
        backup.as_str(),
        git(repo, &["rev-parse", &format!("{}^{{tree}}", repo.oid("a"))])
    );
    let real = unwrap(
        s.port
            .write_tree(&s.info, &WriteTreeOptions::default(), &o())
            .await,
    );
    assert_ne!(real.as_str(), git(repo, &["rev-parse", "HEAD^{tree}"]));
    expect_err(
        s.port
            .write_tree(
                &s.info,
                &WriteTreeOptions {
                    index_file: Some("relative.index".into()),
                },
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
}

pub async fn reads_a_tree_into_the_index_discarding_unmerged_entries_with_reset(make: &Make) {
    let s = make.make(S::Conflict).await;
    let repo = &s.repo.repo;
    assert_ne!(git(repo, &["ls-files", "--unmerged"]), "");
    unwrap(
        s.port
            .read_tree(
                &s.info,
                &rev("HEAD"),
                &ReadTreeOptions {
                    reset: true,
                    index_file: None,
                },
                &o(),
            )
            .await,
    );
    assert_eq!(git(repo, &["ls-files", "--unmerged"]), "");
}

pub async fn creates_commits_trees_and_blobs(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let blob = unwrap(
        s.port
            .hash_object(&s.info, "blob ✓\r\n".as_bytes(), &o())
            .await,
    );
    assert_eq!(git(repo, &["cat-file", "-t", blob.as_str()]), "blob");
    assert_eq!(git(repo, &["cat-file", "blob", blob.as_str()]), "blob ✓");
    let src = oid(&git(repo, &["rev-parse", "HEAD:src"]));
    let tree = unwrap(
        s.port
            .mktree(
                &s.info,
                &[
                    entry("file name ✓.txt", "100644", TreeEntryType::Blob, blob),
                    entry("src", "040000", TreeEntryType::Tree, src),
                ],
                &o(),
            )
            .await,
    );
    assert_eq!(
        git(
            repo,
            &[
                "-c",
                "core.quotepath=false",
                "ls-tree",
                "--name-only",
                tree.as_str()
            ]
        ),
        "file name ✓.txt\nsrc"
    );
    let message = "snapshot\n\nbody ✓\n";
    let commit = unwrap(
        s.port
            .commit_tree(
                &s.info,
                &tree,
                &[oid(repo.oid("c")), oid(repo.oid("a"))],
                message,
                &o(),
            )
            .await,
    );
    assert_eq!(
        git(
            repo,
            &["rev-parse", &format!("{commit}^1"), &format!("{commit}^2")]
        ),
        format!("{}\n{}", repo.oid("c"), repo.oid("a"))
    );
    assert_eq!(
        git(repo, &["log", "-1", "--format=%B", commit.as_str()]),
        message.trim()
    );
    let root = unwrap(s.port.commit_tree(&s.info, &tree, &[], "root", &o()).await);
    assert_eq!(git(repo, &["rev-list", "--count", root.as_str()]), "1");
    assert_eq!(ref_value(repo, "HEAD").as_deref(), Some(repo.oid("c")));
}

pub async fn refuses_multi_component_and_mismatched_tree_entries(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let blob = oid(&git(repo, &["rev-parse", "HEAD:README.md"]));
    expect_err(
        s.port
            .mktree(
                &s.info,
                &[entry("a/b", "100644", TreeEntryType::Blob, blob.clone())],
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
    expect_err(
        s.port
            .mktree(
                &s.info,
                &[entry("a", "040000", TreeEntryType::Blob, blob)],
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
    let empty = repo
        .git_with(
            &["hash-object", "-t", "tree", "--stdin"],
            &GitCallOptions::stdin(Vec::new()),
        )
        .expect("hash-object");
    let empty = String::from_utf8_lossy(&empty.stdout).trim().to_owned();
    assert_eq!(
        unwrap(s.port.mktree(&s.info, &[], &o()).await).as_str(),
        empty
    );
}

pub async fn refreshes_the_index_without_failing_on_dirty_files(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    unwrap(s.port.update_index_refresh(&s.info, &o()).await);
    let bare = make.make(S::Bare).await;
    unwrap(bare.port.update_index_refresh(&bare.info, &o()).await);
}

pub async fn hashes_and_commits_in_sha256_repositories(make: &Make) {
    let s = make.make(S::Sha256).await;
    let repo = &s.repo.repo;
    let blob = unwrap(s.port.hash_object(&s.info, &[0, 1, 2], &o()).await);
    assert!(is_hex(blob.as_str(), 64));
    let tree = unwrap(
        s.port
            .write_tree(&s.info, &WriteTreeOptions::default(), &o())
            .await,
    );
    let c = unwrap(
        s.port
            .commit_tree(
                &s.info,
                &tree,
                &[oid(repo.oid("b"))],
                "sha256 snapshot",
                &o(),
            )
            .await,
    );
    assert!(is_hex(c.as_str(), 64));
}

/// Binds the suite: one `#[test]` per case.
macro_rules! ref_update_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::ref_update, $make;
            moves_a_ref_when_the_expected_old_value_matches_with_a_reflog_entry,
            returns_precondition_failed_and_changes_nothing_when_the_old_value_differs,
            creates_only_when_expected_old_is_null_with_a_reflog,
            updates_unconditionally_without_expected_old_and_head_moves_its_branch,
            expects_a_missing_ref_for_a_stale_cas_on_a_deleted_ref,
            refuses_an_empty_reason_and_a_bad_ref_name,
            works_with_sha256_object_ids,
            deletes_with_or_without_cas_precondition_failed_on_mismatch_missing_ref_is_fine,
            points_head_at_another_branch_without_touching_the_worktree,
            writes_the_index_as_a_tree,
            uses_a_separate_index_file_without_touching_the_real_index,
            reads_a_tree_into_the_index_discarding_unmerged_entries_with_reset,
            creates_commits_trees_and_blobs,
            refuses_multi_component_and_mismatched_tree_entries,
            refreshes_the_index_without_failing_on_dirty_files,
            hashes_and_commits_in_sha256_repositories,
        );
    };
}
