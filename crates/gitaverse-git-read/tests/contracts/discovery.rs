//! Contract of `RepositoryDiscoveryPort` (discover, head, operation state). Port of
//! `read/contracts/discovery.contract.ts`.

use std::path::{Path, PathBuf};

use gitaverse_domain::{HeadKind, ObjectFormat};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::RepositoryDiscoveryPort;
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};
use serde_json::json;

use crate::support::{ReadSubject, aborted, err_code, json, o, ok};

/// The maker of every case.
pub(crate) type Make = ContractMake<ReadSubject<dyn RepositoryDiscoveryPort>>;

/// `dir` joined with `name`, with the separator `dir` uses.
fn join(dir: &str, name: &str) -> PathBuf {
    let sep = if dir.contains('\\') { '\\' } else { '/' };
    PathBuf::from(format!("{}{sep}{name}", dir.trim_end_matches(['\\', '/'])))
}

fn root(s: &ReadSubject<dyn RepositoryDiscoveryPort>) -> String {
    s.info
        .worktree
        .as_ref()
        .unwrap_or(&s.info.git_dir)
        .as_str()
        .to_owned()
}

/// `discovers %s from its root with the reported facts`.
pub(crate) async fn discovers_the_scenario_from_its_root_with_the_reported_facts(
    make: &Make,
    scenario: S,
) {
    let s = make.make(scenario).await;
    let again = ok(s.port.discover(Path::new(&root(&s)), &o()).await);
    assert_eq!(again, s.info);
    assert_eq!(again.is_bare, scenario == S::Bare);
    assert_eq!(again.worktree.is_none(), scenario == S::Bare);
    assert_eq!(
        again.object_format,
        if scenario == S::Sha256 {
            ObjectFormat::Sha256
        } else {
            ObjectFormat::Sha1
        }
    );
    assert_eq!(again.is_shallow, scenario == S::Shallow);
    let head = ok(s.port.head(&s.info, &o()).await);
    match scenario {
        S::Empty => assert_eq!(
            json(&head),
            json!({ "kind": "unborn", "ref": "refs/heads/main" })
        ),
        S::Detached => assert_eq!(head.kind, HeadKind::Detached),
        _ => assert_eq!(head.kind, HeadKind::Branch),
    }
}

pub(crate) async fn reports_head_on_a_branch_with_its_commit(make: &Make) {
    let s = make.make(S::Basic).await;
    assert_eq!(
        json(&ok(s.port.head(&s.info, &o()).await)),
        json!({ "kind": "branch", "ref": "refs/heads/main", "oid": s.repo.oid("c").as_str() })
    );
}

pub(crate) async fn reports_a_detached_head_with_its_commit_and_no_ref(make: &Make) {
    let s = make.make(S::Detached).await;
    assert_eq!(
        json(&ok(s.port.head(&s.info, &o()).await)),
        json!({ "kind": "detached", "oid": s.repo.oid("b").as_str() })
    );
}

pub(crate) async fn reports_the_checked_out_orphan_branch(make: &Make) {
    let s = make.make(S::Orphan).await;
    assert_eq!(
        json(&ok(s.port.head(&s.info, &o()).await)),
        json!({ "kind": "branch", "ref": "refs/heads/orphan-branch", "oid": s.repo.oid("o1").as_str() })
    );
}

pub(crate) async fn discovers_the_same_repository_from_a_subdirectory_and_from_a_file(make: &Make) {
    let s = make.make(S::Basic).await;
    let r = root(&s);
    assert_eq!(ok(s.port.discover(&join(&r, "src"), &o()).await), s.info);
    assert_eq!(
        ok(s.port.discover(&join(&r, "README.md"), &o()).await),
        s.info
    );
}

pub(crate) async fn discovers_a_repository_whose_paths_contain_spaces_and_non_ascii_characters(
    make: &Make,
) {
    let s = make.make(S::UnicodePaths).await;
    let r = root(&s);
    assert_eq!(
        ok(s.port.discover(&join(&r, "with space"), &o()).await),
        s.info
    );
    assert_eq!(ok(s.port.discover(&join(&r, "日本語"), &o()).await), s.info);
}

pub(crate) async fn a_missing_path_is_not_found_a_relative_path_is_invalid_argument(make: &Make) {
    let s = make.make(S::Basic).await;
    let r = root(&s);
    assert_eq!(
        err_code(s.port.discover(&join(&r, "no-such-dir"), &o()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        err_code(s.port.discover(Path::new("relative/path"), &o()).await),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_code(s.port.discover(Path::new(""), &o()).await),
        ErrorCode::InvalidArgument
    );
}

pub(crate) async fn operation_state_none_normally_a_merge_with_its_head_during_a_conflict(
    make: &Make,
) {
    let basic = make.make(S::Basic).await;
    assert_eq!(
        json(&ok(basic.port.operation_state(&basic.info, &o()).await)),
        json!({ "kind": "none" })
    );
    let conflict = make.make(S::Conflict).await;
    assert_eq!(
        json(&ok(conflict
            .port
            .operation_state(&conflict.info, &o())
            .await)),
        json!({ "kind": "merge", "heads": [conflict.repo.oid("conflict-theirs").as_str()] })
    );
}

pub(crate) async fn an_aborted_signal_is_cancelled(make: &Make) {
    let s = make.make(S::Basic).await;
    let c = aborted();
    assert_eq!(
        err_code(s.port.discover(Path::new(&root(&s)), &c).await),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(s.port.head(&s.info, &c).await),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(s.port.operation_state(&s.info, &c).await),
        ErrorCode::Cancelled
    );
}
