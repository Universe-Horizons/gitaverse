//! Port of `workspaces/wip-service.test.ts`.

use gitaverse_domain::{ConflictKind, Oid, UpstreamStatus};
use gitaverse_kernel::ErrorCode;
use gitaverse_testing::InMemoryFileSystem;

use super::*;
use crate::test_support::{
    FakeSessions, cancelled, code, entry, err_of, o, run, seed_repos, sessions_of, status,
    workspace_of,
};

const REPO_PATHS: [&str; 6] = [
    "/r/clean", "/r/dirty", "/r/conf", "/r/bare", "/r/gone", "/r/boom",
];

struct FixedWorkspace(Workspace);

impl WorkspaceSource for FixedWorkspace {
    fn get<'a>(&'a self, id: &'a str, _o: &'a CallOptions) -> BoxFuture<'a, Result<Workspace>> {
        let r = if id == self.0.id {
            Ok(self.0.clone())
        } else {
            Err(err_of(ErrorCode::NotFound, None))
        };
        Box::pin(std::future::ready(r))
    }
}

struct FakeStatus;

impl StatusReader for FakeStatus {
    fn get<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        use StatusCode::{Ignored, Modified, Unmerged, Unmodified, Untracked};
        let r = match session.id.as_str() {
            "s:/r/boom" => Err(err_of(ErrorCode::Io, None)),
            "s:/r/dirty" => {
                let mut s = status(vec![
                    entry("a", Modified, Unmodified, None),
                    entry("a", Unmodified, Modified, None),
                    entry("n", Untracked, Untracked, None),
                    entry("i", Ignored, Ignored, None),
                ]);
                s.upstream = Some(UpstreamStatus {
                    ref_name: gitaverse_domain::RefName::parse("refs/remotes/origin/main").unwrap(),
                    ahead: 2,
                    behind: 1,
                });
                s.stash_count = Some(3);
                Ok(s)
            }
            "s:/r/conf" => {
                let mut s = status(vec![entry(
                    "c",
                    Unmerged,
                    Unmerged,
                    Some(ConflictKind::BothModified),
                )]);
                s.head.kind = HeadKind::Detached;
                s.head.ref_name = None;
                s.operation = gitaverse_domain::RepositoryOperationState::Merge {
                    heads: Vec::<Oid>::new(),
                };
                Ok(s)
            }
            _ => Ok(status(Vec::new())),
        };
        Box::pin(std::future::ready(r))
    }
}

fn make() -> (WipService, Arc<FakeSessions>) {
    let fs = Arc::new(InMemoryFileSystem::new());
    let present: Vec<&str> = REPO_PATHS
        .iter()
        .copied()
        .filter(|p| *p != "/r/gone")
        .collect();
    seed_repos(&fs, &present);
    let sessions = FakeSessions::new();
    sessions.set_bare("/r/bare");
    let repos: Vec<(&str, &str)> = REPO_PATHS.iter().map(|p| (&p[3..], *p)).collect();
    let service = WipService::new(WipServiceDeps {
        workspaces: Arc::new(FixedWorkspace(workspace_of(&repos))),
        sessions: sessions_of(&sessions),
        status: Arc::new(FakeStatus),
        fs,
        concurrency: None,
    });
    (service, sessions)
}

mod count_status {
    use super::*;

    #[test]
    fn counts_staged_unstaged_untracked_and_conflicted_ignores_ignored_paths() {
        use StatusCode::{Added, Ignored, Modified, Unmerged, Unmodified, Untracked};
        assert_eq!(
            count_status(&[
                entry("a", Modified, Modified, None),
                entry("b", Added, Unmodified, None),
                entry("c", Untracked, Untracked, None),
                entry("d", Ignored, Ignored, None),
                entry("e", Unmerged, Unmerged, None),
            ]),
            StatusCounts {
                staged: 2,
                unstaged: 1,
                untracked: 1,
                conflicted: 1,
                changed: 4
            }
        );
        assert_eq!(count_status(&[]), StatusCounts::default());
    }
}

mod wip_service {
    use super::*;

    #[test]
    fn lists_dirty_repositories_with_counts_skips_and_failures() {
        let (service, sessions) = make();
        let r = run(service.repos("w", &WipOptions::default(), &o())).unwrap();
        assert_eq!(r.examined, 6);
        let ids: Vec<&str> = r.repos.iter().map(|x| x.repo_id.as_str()).collect();
        assert_eq!(ids, ["dirty", "conf"]);
        let dirty = &r.repos[0];
        assert_eq!(dirty.branch.as_deref(), Some("main"));
        assert_eq!(
            dirty.counts,
            StatusCounts {
                staged: 1,
                unstaged: 1,
                untracked: 1,
                conflicted: 0,
                changed: 3
            }
        );
        assert_eq!(dirty.stash_count, 3);
        assert_eq!(
            dirty.upstream,
            Some(WipUpstream {
                ahead: 2,
                behind: 1
            })
        );
        assert!(dirty.dirty);
        let conf = &r.repos[1];
        assert_eq!(conf.head, HeadKind::Detached);
        assert_eq!(conf.branch, None);
        assert_eq!(conf.counts.conflicted, 1);
        assert_eq!(conf.operation, WipOperation::Merge);
        assert!(conf.dirty);
        assert_eq!(
            r.skipped,
            [
                WipSkipped {
                    repo_id: "bare".to_owned(),
                    path: "/r/bare".to_owned(),
                    reason: WipSkipReason::Bare
                },
                WipSkipped {
                    repo_id: "gone".to_owned(),
                    path: "/r/gone".to_owned(),
                    reason: WipSkipReason::Missing
                },
            ]
        );
        let failures: Vec<(&str, ErrorCode)> = r
            .failures
            .iter()
            .map(|f| (f.repo_id.as_str(), f.error.code()))
            .collect();
        assert_eq!(failures, [("boom", ErrorCode::Io)]);
        assert_eq!(sessions.closed().len(), 5);
        // The JSON row has the TS shape.
        let row = serde_json::to_value(dirty).unwrap();
        assert_eq!(row["staged"], 1);
        assert_eq!(row["operation"], "none");
        assert_eq!(row["head"], "branch");
        assert_eq!(
            serde_json::to_value(conf).unwrap()["branch"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn includes_clean_repositories_on_request_and_filters_by_id() {
        let (service, _) = make();
        let r = run(service.repos(
            "w",
            &WipOptions {
                include_clean: true,
                repo_ids: Some(vec!["clean".to_owned(), "dirty".to_owned()]),
                ..WipOptions::default()
            },
            &o(),
        ))
        .unwrap();
        let rows: Vec<(&str, bool)> = r
            .repos
            .iter()
            .map(|x| (x.repo_id.as_str(), x.dirty))
            .collect();
        assert_eq!(rows, [("clean", false), ("dirty", true)]);
    }

    #[test]
    fn errors_for_an_unknown_workspace_and_on_abort() {
        let (service, _) = make();
        assert_eq!(
            code(run(service.repos("zz", &WipOptions::default(), &o()))),
            ErrorCode::NotFound
        );
        assert_eq!(
            code(run(service.repos(
                "w",
                &WipOptions::default(),
                &cancelled()
            ))),
            ErrorCode::Cancelled
        );
    }

    #[test]
    fn rust_only_failed_stat_and_open_and_operations() {
        let fs = Arc::new(InMemoryFileSystem::new());
        seed_repos(&fs, &["/r/a", "/r/b"]);
        fs.fail_next(gitaverse_testing::FileSystemOp::Stat, ErrorCode::Io);
        let sessions = FakeSessions::new();
        sessions.fail_open("/r/b", err_of(ErrorCode::NotARepository, None));
        let service = WipService::new(WipServiceDeps {
            workspaces: Arc::new(FixedWorkspace(workspace_of(&[
                ("a", "/r/a"),
                ("b", "/r/b"),
            ]))),
            sessions: sessions_of(&sessions),
            status: Arc::new(FakeStatus),
            fs,
            concurrency: Some(1),
        });
        let r = run(service.repos("w", &WipOptions::default(), &o())).unwrap();
        let codes: Vec<ErrorCode> = r.failures.iter().map(|f| f.error.code()).collect();
        assert_eq!(codes, [ErrorCode::Io, ErrorCode::NotARepository]);
        assert!(format!("{service:?}").contains("WipService"));
        let repo = &workspace_of(&[("a", "/r/a")]).repos[0];
        for (state, op) in [
            (
                gitaverse_domain::RepositoryOperationState::Bisect,
                WipOperation::Bisect,
            ),
            (
                gitaverse_domain::RepositoryOperationState::Revert {
                    head: Oid::parse(&"b".repeat(40)).unwrap(),
                },
                WipOperation::Revert,
            ),
            (
                gitaverse_domain::RepositoryOperationState::CherryPick {
                    head: Oid::parse(&"c".repeat(40)).unwrap(),
                },
                WipOperation::CherryPick,
            ),
            (
                gitaverse_domain::RepositoryOperationState::Rebase {
                    interactive: false,
                    onto: None,
                    head_name: None,
                    current: None,
                    total: None,
                },
                WipOperation::Rebase,
            ),
        ] {
            let mut s = status(Vec::new());
            s.operation = state;
            let row = wip_repo_of(repo, &s);
            assert_eq!(row.operation, op);
            assert!(row.dirty);
        }
        let mut unborn = status(Vec::new());
        unborn.head.kind = HeadKind::Unborn;
        unborn.head.ref_name = Some(gitaverse_domain::RefName::parse("refs/heads/new").unwrap());
        assert_eq!(wip_repo_of(repo, &unborn).branch.as_deref(), Some("new"));
    }
}
