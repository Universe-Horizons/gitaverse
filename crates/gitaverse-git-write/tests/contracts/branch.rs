//! Contract of `BranchPort` (ADR-0003 layer C; port of `branch.contract.ts`).

use gitaverse_domain::{HeadKind, HeadState, RefObjectType};
use gitaverse_kernel::{DetailValue, ErrorCode};
use gitaverse_ports::{
    BranchCreateOptions, BranchDeleteOptions, BranchPort, BranchRenameOptions, CheckoutOptions,
    UpstreamOptions,
};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{
    WriteSubject, expect_err, git, git_maybe, o, oid, r, read_worktree, ref_value, rev, run_git,
    unwrap, write,
};

/// The subject of every case.
pub type Subject = WriteSubject<dyn BranchPort>;
type Make = ContractMake<Subject>;

fn create(name: &str) -> BranchCreateOptions {
    BranchCreateOptions {
        name: r(name),
        start_point: None,
        checkout: false,
        track: None,
        force: false,
    }
}

fn delete(name: &str, force: bool) -> BranchDeleteOptions {
    BranchDeleteOptions {
        name: r(name),
        force,
    }
}

fn rename(from: &str, to: &str, force: bool) -> BranchRenameOptions {
    BranchRenameOptions {
        from: r(from),
        to: r(to),
        force,
    }
}

fn reason(e: &gitaverse_kernel::AppError) -> Option<&str> {
    e.details().get("reason").and_then(DetailValue::as_str)
}

fn head(kind: HeadKind, name: Option<&str>, at: &str) -> HeadState {
    HeadState {
        kind,
        ref_name: name.map(r),
        oid: Some(oid(at)),
    }
}

// create

pub async fn creates_at_a_start_point_and_returns_the_ref(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let created = unwrap(
        s.port
            .create(
                &s.info,
                &BranchCreateOptions {
                    start_point: Some(rev(repo.oid("a"))),
                    ..create("refs/heads/topic")
                },
                &o(),
            )
            .await,
    );
    assert_eq!(created.name.as_str(), "refs/heads/topic");
    assert_eq!(created.oid.as_str(), repo.oid("a"));
    assert_eq!(created.object_type, RefObjectType::Commit);
    assert_eq!(git(repo, &["symbolic-ref", "HEAD"]), "refs/heads/main");
}

pub async fn creates_at_head_and_checks_out_when_asked(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let created = unwrap(
        s.port
            .create(
                &s.info,
                &BranchCreateOptions {
                    checkout: true,
                    ..create("refs/heads/nested/topic")
                },
                &o(),
            )
            .await,
    );
    assert_eq!(created.oid.as_str(), repo.oid("c"));
    assert!(created.is_head);
    assert_eq!(
        git(repo, &["symbolic-ref", "HEAD"]),
        "refs/heads/nested/topic"
    );
}

pub async fn refuses_an_existing_name_unless_force_force_cannot_move_the_checked_out_branch(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    expect_err(
        s.port
            .create(&s.info, &create("refs/heads/feature"), &o())
            .await,
        ErrorCode::PreconditionFailed,
    );
    let moved = unwrap(
        s.port
            .create(
                &s.info,
                &BranchCreateOptions {
                    start_point: Some(rev(repo.oid("a"))),
                    force: true,
                    ..create("refs/heads/feature")
                },
                &o(),
            )
            .await,
    );
    assert_eq!(moved.oid.as_str(), repo.oid("a"));
    expect_err(
        s.port
            .create(
                &s.info,
                &BranchCreateOptions {
                    start_point: Some(rev(repo.oid("a"))),
                    force: true,
                    ..create("refs/heads/main")
                },
                &o(),
            )
            .await,
        ErrorCode::PreconditionFailed,
    );
}

pub async fn sets_the_upstream_with_track_from_a_remote_branch(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let created = unwrap(
        s.port
            .create(
                &s.info,
                &BranchCreateOptions {
                    start_point: Some(rev("refs/remotes/origin/main")),
                    track: Some(true),
                    ..create("refs/heads/tracking")
                },
                &o(),
            )
            .await,
    );
    assert_eq!(created.upstream, Some(r("refs/remotes/origin/main")));
    assert_eq!(
        git(&s.repo.repo, &["config", "branch.tracking.merge"]),
        "refs/heads/main"
    );
}

/// Rust-only case (no TS counterpart): `track: Some(false)` passes `--no-track`, so a branch
/// created from a remote branch gets no upstream even with git's default
/// `branch.autoSetupMerge`, which is what the TypeScript application relies on.
pub async fn sets_no_upstream_with_track_false_from_a_remote_branch(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let created = unwrap(
        s.port
            .create(
                &s.info,
                &BranchCreateOptions {
                    start_point: Some(rev("refs/remotes/origin/main")),
                    track: Some(false),
                    ..create("refs/heads/untracked")
                },
                &o(),
            )
            .await,
    );
    assert_eq!(created.upstream, None);
    let merge = git_maybe(&s.repo.repo, &["config", "branch.untracked.merge"]);
    assert_eq!(merge.code, 1, "no branch.untracked.merge");
}

pub async fn refuses_names_outside_refs_heads_and_unknown_start_points(make: &Make) {
    let s = make.make(S::Basic).await;
    expect_err(
        s.port.create(&s.info, &create("refs/tags/x"), &o()).await,
        ErrorCode::InvalidArgument,
    );
    expect_err(
        s.port
            .create(
                &s.info,
                &BranchCreateOptions {
                    start_point: Some(rev("no-such-rev")),
                    ..create("refs/heads/x")
                },
                &o(),
            )
            .await,
        ErrorCode::UnknownRevision,
    );
}

// delete

pub async fn deletes_a_merged_branch(make: &Make) {
    let s = make.make(S::Basic).await;
    unwrap(
        s.port
            .delete(&s.info, &delete("refs/heads/feature", false), &o())
            .await,
    );
    assert_eq!(ref_value(&s.repo.repo, "refs/heads/feature"), None);
}

pub async fn refuses_an_unmerged_branch_unless_force(make: &Make) {
    let s = make.make(S::Orphan).await;
    let repo = &s.repo.repo;
    run_git(repo, &["checkout", "-q", "main"]);
    let e = expect_err(
        s.port
            .delete(&s.info, &delete("refs/heads/orphan-branch", false), &o())
            .await,
        ErrorCode::PreconditionFailed,
    );
    assert_eq!(reason(&e), Some("notFullyMerged"));
    unwrap(
        s.port
            .delete(&s.info, &delete("refs/heads/orphan-branch", true), &o())
            .await,
    );
    assert_eq!(ref_value(repo, "refs/heads/orphan-branch"), None);
}

pub async fn refuses_the_checked_out_branch_not_found_for_a_missing_one(make: &Make) {
    let s = make.make(S::Basic).await;
    expect_err(
        s.port
            .delete(&s.info, &delete("refs/heads/main", true), &o())
            .await,
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        s.port
            .delete(&s.info, &delete("refs/heads/missing", false), &o())
            .await,
        ErrorCode::NotFound,
    );
}

// rename

pub async fn renames_a_branch_also_the_checked_out_one(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let renamed = unwrap(
        s.port
            .rename(
                &s.info,
                &rename("refs/heads/feature", "refs/heads/renamed", false),
                &o(),
            )
            .await,
    );
    assert_eq!(renamed.name.as_str(), "refs/heads/renamed");
    assert_eq!(renamed.oid.as_str(), repo.oid("b"));
    unwrap(
        s.port
            .rename(
                &s.info,
                &rename("refs/heads/main", "refs/heads/trunk", false),
                &o(),
            )
            .await,
    );
    assert_eq!(git(repo, &["symbolic-ref", "HEAD"]), "refs/heads/trunk");
}

pub async fn refuses_an_existing_target_unless_force(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    run_git(repo, &["branch", "other", repo.oid("a")]);
    expect_err(
        s.port
            .rename(
                &s.info,
                &rename("refs/heads/feature", "refs/heads/other", false),
                &o(),
            )
            .await,
        ErrorCode::PreconditionFailed,
    );
    let renamed = unwrap(
        s.port
            .rename(
                &s.info,
                &rename("refs/heads/feature", "refs/heads/other", true),
                &o(),
            )
            .await,
    );
    assert_eq!(renamed.oid.as_str(), repo.oid("b"));
}

// checkout

pub async fn switches_to_a_branch_by_full_name(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let h = unwrap(
        s.port
            .checkout(
                &s.info,
                &CheckoutOptions::new(r("refs/heads/feature")),
                &o(),
            )
            .await,
    );
    assert_eq!(
        h,
        head(HeadKind::Branch, Some("refs/heads/feature"), repo.oid("b"))
    );
    assert_eq!(read_worktree(repo, "docs/guide.md"), None);
}

pub async fn detaches_at_a_commit_or_with_detach(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let h1 = unwrap(
        s.port
            .checkout(&s.info, &CheckoutOptions::new(rev(repo.oid("a"))), &o())
            .await,
    );
    assert_eq!(h1, head(HeadKind::Detached, None, repo.oid("a")));
    let h2 = unwrap(
        s.port
            .checkout(
                &s.info,
                &CheckoutOptions {
                    detach: true,
                    ..CheckoutOptions::new(r("refs/heads/feature"))
                },
                &o(),
            )
            .await,
    );
    assert_eq!(h2, head(HeadKind::Detached, None, repo.oid("b")));
}

pub async fn creates_and_switches_with_create_branch(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let h = unwrap(
        s.port
            .checkout(
                &s.info,
                &CheckoutOptions {
                    create_branch: Some(r("refs/heads/new")),
                    ..CheckoutOptions::new(rev(repo.oid("a")))
                },
                &o(),
            )
            .await,
    );
    assert_eq!(
        h,
        head(HeadKind::Branch, Some("refs/heads/new"), repo.oid("a"))
    );
}

pub async fn refuses_with_would_overwrite_when_local_changes_block_discards_them_with_force(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "docs/guide.md", "local edit\n");
    expect_err(
        s.port
            .checkout(
                &s.info,
                &CheckoutOptions::new(r("refs/heads/feature")),
                &o(),
            )
            .await,
        ErrorCode::WouldOverwrite,
    );
    assert_eq!(git(repo, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert_eq!(
        read_worktree(repo, "docs/guide.md").as_deref(),
        Some("local edit\n")
    );
    unwrap(
        s.port
            .checkout(
                &s.info,
                &CheckoutOptions {
                    force: true,
                    ..CheckoutOptions::new(r("refs/heads/feature"))
                },
                &o(),
            )
            .await,
    );
    assert_eq!(git(repo, &["symbolic-ref", "HEAD"]), "refs/heads/feature");
}

pub async fn carries_compatible_local_changes_over_with_merge(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "src/index.ts", "export const x = 1;\n");
    unwrap(
        s.port
            .checkout(
                &s.info,
                &CheckoutOptions {
                    merge: true,
                    ..CheckoutOptions::new(r("refs/heads/feature"))
                },
                &o(),
            )
            .await,
    );
    assert_eq!(
        read_worktree(repo, "src/index.ts").as_deref(),
        Some("export const x = 1;\n")
    );
}

pub async fn refuses_force_with_merge_detach_with_create_branch_and_unknown_targets(make: &Make) {
    let s = make.make(S::Basic).await;
    expect_err(
        s.port
            .checkout(
                &s.info,
                &CheckoutOptions {
                    force: true,
                    merge: true,
                    ..CheckoutOptions::new(r("refs/heads/feature"))
                },
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
    expect_err(
        s.port
            .checkout(
                &s.info,
                &CheckoutOptions {
                    detach: true,
                    create_branch: Some(r("refs/heads/y")),
                    ..CheckoutOptions::new(rev("HEAD"))
                },
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
    expect_err(
        s.port
            .checkout(&s.info, &CheckoutOptions::new(rev("no-such-rev")), &o())
            .await,
        ErrorCode::UnknownRevision,
    );
}

// setUpstream

pub async fn sets_and_unsets_the_upstream_unset_is_idempotent(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let repo = &s.repo.repo;
    unwrap(
        s.port
            .set_upstream(
                &s.info,
                &UpstreamOptions {
                    branch: r("refs/heads/feature"),
                    upstream: Some(r("refs/remotes/origin/main")),
                },
                &o(),
            )
            .await,
    );
    assert_eq!(git(repo, &["config", "branch.feature.remote"]), "origin");
    assert_eq!(
        git(repo, &["config", "branch.feature.merge"]),
        "refs/heads/main"
    );
    let unset = UpstreamOptions {
        branch: r("refs/heads/feature"),
        upstream: None,
    };
    unwrap(s.port.set_upstream(&s.info, &unset, &o()).await);
    assert_eq!(git_maybe(repo, &["config", "branch.feature.merge"]).code, 1);
    unwrap(s.port.set_upstream(&s.info, &unset, &o()).await);
}

pub async fn reports_not_found_for_a_missing_upstream(make: &Make) {
    let s = make.make(S::Basic).await;
    let e = expect_err(
        s.port
            .set_upstream(
                &s.info,
                &UpstreamOptions {
                    branch: r("refs/heads/feature"),
                    upstream: Some(r("refs/remotes/origin/none")),
                },
                &o(),
            )
            .await,
        ErrorCode::NotFound,
    );
    assert_eq!(reason(&e), Some("upstreamMissing"));
}

/// Binds the suite: one `#[test]` per case.
macro_rules! branch_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::branch, $make;
            creates_at_a_start_point_and_returns_the_ref,
            creates_at_head_and_checks_out_when_asked,
            refuses_an_existing_name_unless_force_force_cannot_move_the_checked_out_branch,
            sets_the_upstream_with_track_from_a_remote_branch,
            sets_no_upstream_with_track_false_from_a_remote_branch,
            refuses_names_outside_refs_heads_and_unknown_start_points,
            deletes_a_merged_branch,
            refuses_an_unmerged_branch_unless_force,
            refuses_the_checked_out_branch_not_found_for_a_missing_one,
            renames_a_branch_also_the_checked_out_one,
            refuses_an_existing_target_unless_force,
            switches_to_a_branch_by_full_name,
            detaches_at_a_commit_or_with_detach,
            creates_and_switches_with_create_branch,
            refuses_with_would_overwrite_when_local_changes_block_discards_them_with_force,
            carries_compatible_local_changes_over_with_merge,
            refuses_force_with_merge_detach_with_create_branch_and_unknown_targets,
            sets_and_unsets_the_upstream_unset_is_idempotent,
            reports_not_found_for_a_missing_upstream,
        );
    };
}
