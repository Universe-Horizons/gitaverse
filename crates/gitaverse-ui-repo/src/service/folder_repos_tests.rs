//! The mapping of the core's folder records to the view model's.

use gitaverse_api::{ErrorDto, MessageDto};
use gitaverse_api_productivity::{
    FolderRepoDto, FolderRepoFailureDto, FolderRepoSummariesDto, FolderRepoSummaryDto,
    FolderScanDto, LastCommitDto, UpstreamDto,
};
use gitaverse_application::WipOperation;
use gitaverse_domain::HeadKind;
use gitaverse_kernel::ErrorCode;
use gitaverse_ui_model::FolderRepoKind;
use gitaverse_ui_model::folder_repos::{RepoHead, ScanCut};

use super::folder_repos::{to_repo, to_scan, to_summaries, to_summary};

fn repo(kind: &str, main: Option<&str>) -> FolderRepoDto {
    FolderRepoDto {
        path: "/w/shop/api".to_owned(),
        rel: "shop/api".to_owned(),
        kind: kind.to_owned(),
        main: main.map(str::to_owned),
        via_symlink: true,
        depth: 2,
    }
}

fn summary() -> FolderRepoSummaryDto {
    FolderRepoSummaryDto {
        path: "/w/shop/api".to_owned(),
        head: HeadKind::Branch,
        branch: Some("main".to_owned()),
        upstream: None,
        staged: 1,
        unstaged: 1,
        untracked: 1,
        conflicted: 0,
        changed: 3,
        dirty: true,
        operation: WipOperation::None,
        truncated: false,
        last_commit: None,
    }
}

#[test]
fn a_repository_keeps_its_kind_and_its_main() {
    assert_eq!(
        to_repo(&repo("repository", None)).kind,
        FolderRepoKind::Repository
    );
    assert_eq!(
        to_repo(&repo("submodule", None)).kind,
        FolderRepoKind::Submodule
    );
    assert_eq!(to_repo(&repo("bare", None)).kind, FolderRepoKind::Bare);
    // The main repository lies outside the scanned folder `/w`: its absolute path stays.
    let linked = to_repo(&repo("linkedWorktree", Some("/elsewhere/main")));
    assert_eq!(
        linked.kind,
        FolderRepoKind::LinkedWorktree {
            main: Some("/elsewhere/main".to_owned())
        }
    );
    assert!(linked.via_symlink);
    assert_eq!((linked.depth, linked.rel.as_str()), (2, "shop/api"));
}

fn worktree(path: &str, rel: &str, main: Option<&str>) -> FolderRepoKind {
    to_repo(&FolderRepoDto {
        path: path.to_owned(),
        rel: rel.to_owned(),
        kind: "linkedWorktree".to_owned(),
        main: main.map(str::to_owned),
        via_symlink: false,
        depth: 2,
    })
    .kind
}

fn main_of(main: &str) -> FolderRepoKind {
    FolderRepoKind::LinkedWorktree {
        main: Some(main.to_owned()),
    }
}

#[test]
fn a_main_repository_inside_the_folder_is_named_relative_to_it() {
    let hotfix = |main: Option<&str>| worktree("/w/shop/api-hotfix", "shop/api-hotfix", main);
    assert_eq!(hotfix(Some("/w/shop/api")), main_of("shop/api"));
    assert_eq!(hotfix(Some("/w/shop/api/")), main_of("shop/api"));
    // Elsewhere: the full path stays.
    assert_eq!(hotfix(Some("/elsewhere/api")), main_of("/elsewhere/api"));
    // A folder whose name only starts like the scanned folder's is not inside it.
    assert_eq!(hotfix(Some("/www/api")), main_of("/www/api"));
    // The scanned folder itself is no path below it.
    assert_eq!(hotfix(Some("/w")), main_of("/w"));
    // Without a main there is nothing to name.
    assert_eq!(hotfix(None), FolderRepoKind::LinkedWorktree { main: None });
    // A path that does not end in `rel` gives no folder: `main` stays.
    assert_eq!(
        worktree(
            "/w/shop/api-hotfix",
            "other/api-hotfix",
            Some("/w/shop/api")
        ),
        main_of("/w/shop/api")
    );
    assert_eq!(
        worktree("/wshop/api-hotfix", "shop/api-hotfix", Some("/wshop/api")),
        main_of("/wshop/api")
    );
    // At a file-system root, and with Windows separators.
    assert_eq!(
        worktree("/shop/api-hotfix", "shop/api-hotfix", Some("/shop/api")),
        main_of("shop/api")
    );
    assert_eq!(
        worktree(
            "C:\\w\\shop\\api-hotfix",
            "shop/api-hotfix",
            Some("C:\\w\\shop\\api")
        ),
        main_of("shop/api")
    );
}

#[test]
fn a_scan_maps_its_cut_and_counts() {
    let dto = |cut: Option<&str>| FolderScanDto {
        root: "/w".to_owned(),
        repos: vec![repo("repository", None)],
        cut: cut.map(str::to_owned),
        depth_limited: true,
        unreadable: 3,
        directories: 40,
    };
    assert_eq!(to_scan(&dto(None)).cut, None);
    assert_eq!(to_scan(&dto(Some("repos"))).cut, Some(ScanCut::Repos));
    let scan = to_scan(&dto(Some("directories")));
    assert_eq!(scan.cut, Some(ScanCut::Directories));
    assert_eq!(
        (scan.root.as_str(), scan.repos.len(), scan.depth_limited),
        ("/w", 1, true)
    );
    assert_eq!((scan.unreadable, scan.directories), (3, 40));
}

#[test]
fn a_summary_without_upstream_has_no_ahead_or_behind() {
    let s = to_summary(&summary());
    assert_eq!((s.ahead, s.behind), (None, None));
    assert_eq!((s.changed, s.conflicted, s.dirty), (3, 0, true));
    assert_eq!(s.operation, None);
    assert_eq!(s.head, RepoHead::Branch);
    assert_eq!(s.last_commit, None);
}

#[test]
fn a_summary_carries_upstream_commit_and_operation() {
    let mut d = summary();
    d.head = HeadKind::Detached;
    d.branch = None;
    d.upstream = Some(UpstreamDto {
        ahead: 2,
        behind: 1,
    });
    d.conflicted = 2;
    d.operation = WipOperation::CherryPick;
    d.last_commit = Some(LastCommitDto {
        oid: "abc".to_owned(),
        summary: "Add cart".to_owned(),
        author: "Ada".to_owned(),
        time: 1_700_000_000,
    });
    let s = to_summary(&d);
    assert_eq!((s.ahead, s.behind), (Some(2), Some(1)));
    assert_eq!(s.head, RepoHead::Detached);
    assert_eq!(s.branch, None);
    assert_eq!(s.operation.as_deref(), Some("cherry-pick"));
    assert_eq!(s.conflicted, 2);
    let c = s.last_commit.unwrap();
    assert_eq!(c.time_ms, 1_700_000_000_000);
    assert_eq!(
        (c.oid.as_str(), c.summary.as_str(), c.author.as_str()),
        ("abc", "Add cart", "Ada")
    );
}

#[test]
fn every_operation_has_its_word() {
    let word = |op| {
        let mut d = summary();
        d.operation = op;
        to_summary(&d).operation
    };
    assert_eq!(word(WipOperation::Merge).as_deref(), Some("merge"));
    assert_eq!(word(WipOperation::Rebase).as_deref(), Some("rebase"));
    assert_eq!(word(WipOperation::Revert).as_deref(), Some("revert"));
    assert_eq!(word(WipOperation::Bisect).as_deref(), Some("bisect"));
}

#[test]
fn a_huge_count_saturates() {
    let mut d = summary();
    d.changed = u64::MAX;
    assert_eq!(to_summary(&d).changed, u32::MAX);
}

#[test]
fn a_failure_is_the_rendered_message() {
    let dto = FolderRepoSummariesDto {
        repos: vec![summary()],
        failures: vec![FolderRepoFailureDto {
            path: "/w/archive/site.git".to_owned(),
            error: ErrorDto {
                code: ErrorCode::Unsupported,
                message: MessageDto {
                    key: "k".to_owned(),
                    fallback: "Bare repositories cannot be read".to_owned(),
                    params: None,
                },
                details: serde_json::Map::default(),
                retryable: false,
            },
        }],
    };
    let s = to_summaries(&dto);
    assert_eq!(s.repos.len(), 1);
    assert_eq!(
        s.failures,
        vec![(
            "/w/archive/site.git".to_owned(),
            "Bare repositories cannot be read".to_owned()
        )]
    );
}
