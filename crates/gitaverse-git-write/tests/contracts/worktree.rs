//! Contract of `WorktreePort` (ADR-0003 layer C; port of `worktree.contract.ts`).

use std::path::{Path, PathBuf};

use gitaverse_domain::{RepoPath, WorktreeFlag};
use gitaverse_kernel::{DetailValue, ErrorCode};
use gitaverse_ports::{WorktreeAddOptions, WorktreePort, WorktreeRemoveOptions};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};
use tempfile::TempDir;

use crate::support::{WriteSubject, expect_err, git, o, r, read_worktree, rev, unwrap};

/// The subject of every case.
pub type Subject = WriteSubject<dyn WorktreePort>;
type Make = ContractMake<Subject>;

/// A fresh parent directory for new worktrees, removed when dropped (TS `onTestFinished`).
struct ParentDir {
    _dir: TempDir,
    path: PathBuf,
}

fn parent_dir() -> ParentDir {
    let dir = tempfile::Builder::new()
        .prefix("gitaverse-wt-")
        .tempdir()
        .expect("a temporary directory");
    let path = std::fs::canonicalize(dir.path()).expect("canonical path");
    ParentDir { _dir: dir, path }
}

fn p(path: &Path) -> RepoPath {
    RepoPath::parse(&path.to_string_lossy()).expect("an absolute path")
}

fn add(path: &Path) -> WorktreeAddOptions {
    WorktreeAddOptions::new(p(path))
}

const KEEP: WorktreeRemoveOptions = WorktreeRemoveOptions { force: false };
const FORCE: WorktreeRemoveOptions = WorktreeRemoveOptions { force: true };

pub async fn lists_the_main_worktree_first_then_linked_ones(make: &Make) {
    let s = make.make(S::Worktrees).await;
    let repo = &s.repo.repo;
    let list = unwrap(s.port.list(&s.info, &o()).await);
    assert_eq!(list.len(), 3);
    assert!(list[0].is_main);
    assert_eq!(list[0].path.as_str(), repo.path().to_string_lossy());
    let feature = list
        .iter()
        .find(|w| w.branch == Some(r("refs/heads/feature")))
        .expect("the feature worktree");
    assert_eq!(
        feature.head.as_ref().map(gitaverse_domain::Oid::as_str),
        Some(repo.oid("b"))
    );
    assert_eq!(list.iter().filter(|w| w.is_detached).count(), 1);
}

pub async fn adds_worktrees_with_a_new_branch_an_existing_branch_or_detached(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let dir = parent_dir();
    let new_path = dir.path.join("new branch ✓");
    let a = unwrap(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    new_branch: Some(r("refs/heads/wt-new")),
                    commitish: Some(rev(repo.oid("a"))),
                    ..add(&new_path)
                },
                &o(),
            )
            .await,
    );
    assert_eq!(a.branch, Some(r("refs/heads/wt-new")));
    assert_eq!(
        a.head.as_ref().map(gitaverse_domain::Oid::as_str),
        Some(repo.oid("a"))
    );
    assert!(!a.is_main);
    assert_eq!(a.path.as_str(), new_path.to_string_lossy());
    let b = unwrap(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    branch: Some(r("refs/heads/feature")),
                    ..add(&dir.path.join("existing"))
                },
                &o(),
            )
            .await,
    );
    assert_eq!(b.branch, Some(r("refs/heads/feature")));
    let c = unwrap(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    detach: true,
                    ..add(&dir.path.join("detached"))
                },
                &o(),
            )
            .await,
    );
    assert!(c.is_detached);
    assert_eq!(
        c.head.as_ref().map(gitaverse_domain::Oid::as_str),
        Some(repo.oid("c"))
    );
    assert_eq!(unwrap(s.port.list(&s.info, &o()).await).len(), 4);
}

pub async fn refuses_a_branch_checked_out_elsewhere_unless_force(make: &Make) {
    let s = make.make(S::Basic).await;
    let dir = parent_dir();
    let e = expect_err(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    branch: Some(r("refs/heads/main")),
                    ..add(&dir.path.join("x"))
                },
                &o(),
            )
            .await,
        ErrorCode::PreconditionFailed,
    );
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("branchCheckedOut")
    );
    unwrap(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    branch: Some(r("refs/heads/main")),
                    force: true,
                    ..add(&dir.path.join("y"))
                },
                &o(),
            )
            .await,
    );
}

/// A relative `RepoPath` cannot be built in Rust (the brand is enforced); the contradictory
/// options remain.
pub async fn refuses_relative_paths_and_contradictory_options(make: &Make) {
    let s = make.make(S::Basic).await;
    assert!(RepoPath::parse("relative/wt").is_err());
    let dir = parent_dir();
    let z = dir.path.join("z");
    expect_err(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    branch: Some(r("refs/heads/feature")),
                    new_branch: Some(r("refs/heads/n")),
                    ..add(&z)
                },
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
    expect_err(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    branch: Some(r("refs/heads/feature")),
                    detach: true,
                    ..add(&z)
                },
                &o(),
            )
            .await,
        ErrorCode::InvalidArgument,
    );
}

pub async fn locks_and_unlocks_with_a_reason_double_lock_and_unlock_are_precondition_failed(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    let dir = parent_dir();
    let path = p(&dir.path.join("lockable"));
    unwrap(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    detach: true,
                    ..WorktreeAddOptions::new(path.clone())
                },
                &o(),
            )
            .await,
    );
    unwrap(
        s.port
            .lock(&s.info, &path, Some("on a USB disk ✓"), &o())
            .await,
    );
    let locked = unwrap(s.port.list(&s.info, &o()).await)
        .into_iter()
        .find(|w| w.path == path)
        .expect("the worktree");
    assert_eq!(
        locked.locked,
        Some(WorktreeFlag {
            reason: Some("on a USB disk ✓".to_owned())
        })
    );
    expect_err(
        s.port.lock(&s.info, &path, None, &o()).await,
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        s.port.remove(&s.info, &path, &KEEP, &o()).await,
        ErrorCode::PreconditionFailed,
    );
    unwrap(s.port.unlock(&s.info, &path, &o()).await);
    let unlocked = unwrap(s.port.list(&s.info, &o()).await)
        .into_iter()
        .find(|w| w.path == path)
        .expect("the worktree");
    assert_eq!(unlocked.locked, None);
    expect_err(
        s.port.unlock(&s.info, &path, &o()).await,
        ErrorCode::PreconditionFailed,
    );
}

pub async fn refuses_to_remove_a_dirty_worktree_unless_force(make: &Make) {
    let s = make.make(S::Basic).await;
    let dir = parent_dir();
    let native = dir.path.join("dirty");
    let path = p(&native);
    unwrap(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    detach: true,
                    ..WorktreeAddOptions::new(path.clone())
                },
                &o(),
            )
            .await,
    );
    std::fs::write(native.join("README.md"), "dirty\n").expect("write");
    expect_err(
        s.port.remove(&s.info, &path, &KEEP, &o()).await,
        ErrorCode::UnstagedChanges,
    );
    unwrap(s.port.remove(&s.info, &path, &FORCE, &o()).await);
    assert_eq!(unwrap(s.port.list(&s.info, &o()).await).len(), 1);
}

pub async fn removes_a_clean_worktree_not_found_for_an_unknown_path_main_cannot_be_removed(
    make: &Make,
) {
    let s = make.make(S::Worktrees).await;
    let repo = &s.repo.repo;
    let linked: Vec<_> = unwrap(s.port.list(&s.info, &o()).await)
        .into_iter()
        .filter(|w| !w.is_main)
        .collect();
    let first = linked.first().expect("fixture has linked worktrees");
    unwrap(s.port.remove(&s.info, &first.path, &KEEP, &o()).await);
    assert_eq!(unwrap(s.port.list(&s.info, &o()).await).len(), 2);
    expect_err(
        s.port
            .remove(&s.info, &p(&repo.path().join("nope")), &KEEP, &o())
            .await,
        ErrorCode::NotFound,
    );
    expect_err(
        s.port.remove(&s.info, &p(repo.path()), &FORCE, &o()).await,
        ErrorCode::PreconditionFailed,
    );
}

pub async fn prunes_administrative_data_of_deleted_worktrees(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let dir = parent_dir();
    let native = dir.path.join("gone");
    let path = p(&native);
    unwrap(
        s.port
            .add(
                &s.info,
                &WorktreeAddOptions {
                    detach: true,
                    ..WorktreeAddOptions::new(path.clone())
                },
                &o(),
            )
            .await,
    );
    std::fs::remove_dir_all(&native).expect("remove the worktree directory");
    let gone = unwrap(s.port.list(&s.info, &o()).await)
        .into_iter()
        .find(|w| w.path == path)
        .expect("the worktree");
    assert!(gone.prunable.is_some());
    unwrap(s.port.prune(&s.info, &o()).await);
    assert_eq!(unwrap(s.port.list(&s.info, &o()).await).len(), 1);
    assert_eq!(
        read_worktree(repo, "README.md").as_deref(),
        Some("hello world\n")
    );
    assert!(!git(repo, &["worktree", "list", "--porcelain"]).contains("gone"));
}

/// A folder that is there, whatever is in it, is refused and stays whole: the caller took it
/// for missing.
pub async fn forgets_one_missing_worktree_and_never_deletes_a_folder(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let dir = parent_dir();
    let disk = dir.path.join("disk");
    let places = [
        disk.join("on it"),
        dir.path.join("gone"),
        dir.path.join("other"),
        dir.path.join("back"),
        dir.path.join("kept"),
    ];
    for native in &places {
        let detached = WorktreeAddOptions {
            detach: true,
            ..add(native)
        };
        unwrap(s.port.add(&s.info, &detached, &o()).await);
    }
    let [on_disk, gone, other, back, kept] = &places;
    // The folder it was in is gone too, as when a disk is pulled out.
    std::fs::remove_dir_all(&disk).expect("remove the disk");
    for native in [gone, other, kept] {
        std::fs::remove_dir_all(native).expect("remove the worktree directory");
    }
    unwrap(s.port.lock(&s.info, &p(kept), None, &o()).await);
    for native in [on_disk, gone] {
        unwrap(s.port.forget(&s.info, &p(native), &o()).await);
    }
    let left = || git(repo, &["worktree", "list", "--porcelain"]);
    assert!(!left().contains("on it") && !left().contains("gone"));
    assert!(left().contains("/other"));

    // Nothing in it is new or changed, so that git alone would delete it.
    let refused = s.port.forget(&s.info, &p(back), &o()).await;
    expect_err(refused, ErrorCode::GitFailed);
    assert!(back.join("README.md").exists() && left().contains("/back"));
    let refused = s.port.forget(&s.info, &p(kept), &o()).await;
    expect_err(refused, ErrorCode::PreconditionFailed);
    assert!(left().contains("/kept"));
}

/// Binds the suite: one `#[test]` per case.
macro_rules! worktree_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::worktree, $make;
            lists_the_main_worktree_first_then_linked_ones,
            adds_worktrees_with_a_new_branch_an_existing_branch_or_detached,
            refuses_a_branch_checked_out_elsewhere_unless_force,
            refuses_relative_paths_and_contradictory_options,
            locks_and_unlocks_with_a_reason_double_lock_and_unlock_are_precondition_failed,
            refuses_to_remove_a_dirty_worktree_unless_force,
            removes_a_clean_worktree_not_found_for_an_unknown_path_main_cannot_be_removed,
            prunes_administrative_data_of_deleted_worktrees,
            forgets_one_missing_worktree_and_never_deletes_a_folder,
        );
    };
}
