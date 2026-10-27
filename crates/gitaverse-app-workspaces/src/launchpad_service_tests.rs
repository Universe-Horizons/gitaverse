//! Port of `workspaces/launchpad-service.test.ts`.

use std::collections::HashMap;
use std::sync::Mutex;

use gitaverse_domain::WorkingTreeStatus;
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{HostedPrSide, HostedUser};
use gitaverse_testing::InMemoryFileSystem;

use super::*;
use crate::pool::lock;
use crate::test_support::{
    FakeSessions, cancelled, code, entry, err_of, o, run, seed_repos, sessions_of, status,
    workspace_of,
};
use crate::wip_service::WipOperation;
use crate::{StatusCounts, WipUpstream, Workspace};

const PATHS: [&str; 5] = ["/r/app", "/r/clone", "/r/lib", "/r/off", "/r/gone"];

fn user(login: &str) -> HostedUser {
    HostedUser {
        login: login.to_owned(),
        name: None,
        avatar_url: None,
    }
}

fn side(r: &str) -> HostedPrSide {
    HostedPrSide {
        ref_name: r.to_owned(),
        sha: "a".to_owned(),
        repo: None,
        clone_url: None,
    }
}

fn pr(n: u64) -> HostedPullRequest {
    HostedPullRequest {
        number: n,
        title: format!("PR {n}"),
        body: String::new(),
        state: HostedPrState::Open,
        draft: false,
        author: user("ann"),
        web_url: format!("https://h/app/pull/{n}"),
        head: side(&format!("feat-{n}")),
        base: side("main"),
        checkout_ref: None,
        labels: Vec::new(),
        assignees: Vec::new(),
        reviewers: Vec::new(),
        review_state: HostedReviewState::None,
        mergeable: None,
        created_at: 1,
        updated_at: 100 + i64::try_from(n).unwrap(),
        merged_at: None,
    }
}

fn issue(n: u64) -> HostedIssue {
    HostedIssue {
        number: n,
        key: format!("#{n}"),
        title: format!("Issue {n}"),
        body: String::new(),
        state: HostedIssueState::Open,
        author: user("bob"),
        web_url: format!("https://h/app/issues/{n}"),
        labels: vec!["bug".to_owned()],
        assignees: vec![user("ann")],
        created_at: 1,
        updated_at: 200 + i64::try_from(n).unwrap(),
    }
}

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
        let s = if session.id.as_str() == "s:/r/lib" {
            status(vec![entry(
                "x",
                gitaverse_domain::StatusCode::Unmodified,
                gitaverse_domain::StatusCode::Modified,
                None,
            )])
        } else {
            status(Vec::new())
        };
        Box::pin(std::future::ready(Ok(s)))
    }
}

#[derive(Default)]
struct Calls {
    pr: Vec<PullRequestListQuery>,
    issue: Vec<IssueListQuery>,
}

struct FakePrs {
    calls: Arc<Mutex<Calls>>,
    pages: HashMap<String, Vec<Vec<HostedPullRequest>>>,
}

impl PullRequestLister for FakePrs {
    fn list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        q: &'a PullRequestListQuery,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        lock(&self.calls).pr.push(q.clone());
        let id = session.id.as_str();
        let r = if id == "s:/r/off" {
            Err(err_of(ErrorCode::NotFound, Some("noHostedRemote")))
        } else if id == "s:/r/lib" && q.filter == Some(PullRequestFilter::Mine) {
            Err(err_of(ErrorCode::AuthFailed, None))
        } else if let Some(pages) = self.pages.get(id) {
            let idx: usize = q
                .query
                .page
                .cursor
                .as_deref()
                .map_or(0, |c| c.parse().unwrap());
            Ok(HostedPage {
                items: pages.get(idx).cloned().unwrap_or_default(),
                next_cursor: (idx + 1 < pages.len()).then(|| (idx + 1).to_string()),
            })
        } else {
            let items = if id == "s:/r/lib" {
                let mut p = pr(9);
                p.web_url = "https://h/lib/pull/9".to_owned();
                p.title = "Lib change".to_owned();
                vec![p]
            } else {
                let mut draft = pr(2);
                draft.draft = true;
                vec![pr(1), draft]
            };
            Ok(HostedPage {
                items,
                next_cursor: None,
            })
        };
        Box::pin(std::future::ready(r))
    }
}

struct FakeIssues {
    calls: Arc<Mutex<Calls>>,
}

impl IssueLister for FakeIssues {
    fn list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        q: &'a IssueListQuery,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        lock(&self.calls).issue.push(q.clone());
        let id = session.id.as_str();
        let r = if id == "s:/r/off" {
            Err(err_of(ErrorCode::PreconditionFailed, Some("noTracker")))
        } else {
            Ok(HostedPage {
                items: if id == "s:/r/lib" {
                    Vec::new()
                } else {
                    vec![issue(5)]
                },
                next_cursor: None,
            })
        };
        Box::pin(std::future::ready(r))
    }
}

struct Made {
    service: LaunchpadService,
    sessions: Arc<FakeSessions>,
    calls: Arc<Mutex<Calls>>,
}

fn make_with(pages: HashMap<String, Vec<Vec<HostedPullRequest>>>) -> Made {
    let fs = Arc::new(InMemoryFileSystem::new());
    let present: Vec<&str> = PATHS.iter().copied().filter(|p| *p != "/r/gone").collect();
    seed_repos(&fs, &present);
    let sessions = FakeSessions::new();
    let calls: Arc<Mutex<Calls>> = Arc::default();
    let repos: Vec<(&str, &str)> = PATHS.iter().map(|p| (&p[3..], *p)).collect();
    let service = LaunchpadService::new(LaunchpadServiceDeps {
        workspaces: Arc::new(FixedWorkspace(workspace_of(&repos))),
        sessions: sessions_of(&sessions),
        fs,
        pull_requests: Arc::new(FakePrs {
            calls: Arc::clone(&calls),
            pages,
        }),
        issues: Arc::new(FakeIssues {
            calls: Arc::clone(&calls),
        }),
        status: Arc::new(FakeStatus),
        concurrency: None,
    });
    Made {
        service,
        sessions,
        calls,
    }
}

fn make() -> Made {
    make_with(HashMap::new())
}

fn items(m: &Made, f: &LaunchpadFilters, lo: &LaunchpadOptions) -> LaunchpadResult {
    run(m.service.items("w", f, lo, &o())).unwrap()
}

#[allow(clippy::unnecessary_wraps, reason = "builds the optional filter field")]
fn kinds(k: &[LaunchpadKind]) -> Option<Vec<LaunchpadKind>> {
    Some(k.to_vec())
}

#[allow(clippy::unnecessary_wraps, reason = "builds the optional filter field")]
fn only(ids: &[&str]) -> Option<Vec<String>> {
    Some(ids.iter().map(|s| (*s).to_owned()).collect())
}

mod launchpad_service {
    use super::*;

    #[test]
    fn aggregates_prs_issues_and_wip_deduplicating_shared_hosted_items() {
        let m = make();
        let r = items(
            &m,
            &LaunchpadFilters::default(),
            &LaunchpadOptions::default(),
        );
        // app and clone share the same hosted PRs / issue: they appear once, under `app`.
        let ids: Vec<&str> = r.items.iter().map(|i| i.base.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "wip:lib",
                "issue:https://h/app/issues/5",
                "pr:https://h/lib/pull/9",
                "pr:https://h/app/pull/2",
                "pr:https://h/app/pull/1",
            ]
        );
        assert_eq!(
            r.counts,
            LaunchpadCounts {
                pr: 3,
                issue: 1,
                wip: 1
            }
        );
        let one = r
            .items
            .iter()
            .find(|i| i.base.id == "pr:https://h/app/pull/1")
            .unwrap();
        assert_eq!(one.base.repo_id, "app");
        let skipped: Vec<(&str, LaunchpadSource, LaunchpadSkipReason)> = r
            .skipped
            .iter()
            .map(|s| (s.repo_id.as_str(), s.source, s.reason))
            .collect();
        for wanted in [
            ("off", LaunchpadSource::Pr, LaunchpadSkipReason::NotHosted),
            (
                "off",
                LaunchpadSource::Issue,
                LaunchpadSkipReason::NoTracker,
            ),
            ("gone", LaunchpadSource::Repo, LaunchpadSkipReason::Missing),
        ] {
            assert!(skipped.contains(&wanted), "{wanted:?}");
        }
        assert!(r.failures.is_empty());
        assert!(!r.truncated);
        // The JSON item has the TS shape.
        let wip = serde_json::to_value(&r.items[0]).unwrap();
        assert_eq!(wip["kind"], "wip");
        assert_eq!(wip["updatedAt"], serde_json::Value::Null);
        assert_eq!(wip["wip"]["repoId"], "lib");
        let pr = serde_json::to_value(&r.items[2]).unwrap();
        assert_eq!(pr["kind"], "pr");
        assert_eq!(pr["headBranch"], "feat-9");
        assert_eq!(pr["repoName"], "lib");
    }

    #[test]
    fn filters_by_kind_text_drafts_repository_and_state() {
        let m = make();
        let wip_only = items(
            &m,
            &LaunchpadFilters {
                kinds: kinds(&[LaunchpadKind::Wip]),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        let k: Vec<LaunchpadKind> = wip_only.items.iter().map(LaunchpadItem::kind).collect();
        assert_eq!(k, [LaunchpadKind::Wip]);
        assert!(lock(&m.calls).pr.is_empty());
        let text = items(
            &m,
            &LaunchpadFilters {
                kinds: kinds(&[LaunchpadKind::Pr]),
                text: Some("LIB CHANGE".to_owned()),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        let titles: Vec<&str> = text.items.iter().map(|i| i.base.title.as_str()).collect();
        assert_eq!(titles, ["Lib change"]);
        let number = items(
            &m,
            &LaunchpadFilters {
                kinds: kinds(&[LaunchpadKind::Pr, LaunchpadKind::Issue]),
                text: Some("#5".to_owned()),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        let k: Vec<LaunchpadKind> = number.items.iter().map(LaunchpadItem::kind).collect();
        assert_eq!(k, [LaunchpadKind::Issue]);
        let no_drafts = items(
            &m,
            &LaunchpadFilters {
                kinds: kinds(&[LaunchpadKind::Pr]),
                drafts: Some(false),
                repo_ids: only(&["app"]),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        assert_eq!(no_drafts.items.len(), 1);
        items(
            &m,
            &LaunchpadFilters {
                kinds: kinds(&[LaunchpadKind::Pr]),
                state: Some(LaunchpadStateFilter::All),
                repo_ids: only(&["app"]),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        let calls = lock(&m.calls);
        let last = calls.pr.last().unwrap();
        assert_eq!(last.query.state, Some(HostedPrStateFilter::All));
        assert_eq!(last.query.page.per_page, Some(50));
    }

    #[test]
    fn maps_scopes_to_provider_filters_and_reports_anonymous_access_as_a_failure() {
        let m = make();
        let r = items(
            &m,
            &LaunchpadFilters {
                scope: Some(LaunchpadScope::Mine),
                kinds: kinds(&[LaunchpadKind::Pr, LaunchpadKind::Issue]),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        {
            let calls = lock(&m.calls);
            assert_eq!(calls.pr[0].filter, Some(PullRequestFilter::Mine));
            assert_eq!(calls.issue[0].author.as_deref(), Some("@me"));
        }
        let failures: Vec<(&str, LaunchpadSource, ErrorCode)> = r
            .failures
            .iter()
            .map(|f| (f.repo_id.as_str(), f.source, f.error.code()))
            .collect();
        assert_eq!(
            failures,
            [("lib", LaunchpadSource::Pr, ErrorCode::AuthFailed)]
        );
        let a = make();
        items(
            &a,
            &LaunchpadFilters {
                scope: Some(LaunchpadScope::Assigned),
                kinds: kinds(&[LaunchpadKind::Issue]),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        assert_eq!(lock(&a.calls).issue[0].assignee.as_deref(), Some("@me"));
        let rr = make();
        let rv = items(
            &rr,
            &LaunchpadFilters {
                scope: Some(LaunchpadScope::ReviewRequested),
                kinds: kinds(&[LaunchpadKind::Issue]),
                repo_ids: only(&["app"]),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        assert_eq!(rv.skipped[0].source, LaunchpadSource::Issue);
        assert_eq!(rv.skipped[0].reason, LaunchpadSkipReason::NotApplicable);
        assert!(lock(&rr.calls).issue.is_empty());
    }

    fn app_pages(n: u64) -> HashMap<String, Vec<Vec<HostedPullRequest>>> {
        [(
            "s:/r/app".to_owned(),
            (1..=n).map(|i| vec![pr(i)]).collect(),
        )]
        .into_iter()
        .collect()
    }

    fn app_prs() -> LaunchpadFilters {
        LaunchpadFilters {
            kinds: kinds(&[LaunchpadKind::Pr]),
            repo_ids: only(&["app"]),
            ..LaunchpadFilters::default()
        }
    }

    #[test]
    fn follows_pagination_up_to_max_pages_and_flags_truncation() {
        let m = make_with(app_pages(3));
        let two = items(&m, &app_prs(), &LaunchpadOptions::default());
        assert_eq!(two.items.len(), 2);
        assert!(two.truncated);
        let all = items(
            &m,
            &app_prs(),
            &LaunchpadOptions {
                max_pages: Some(5),
                ..LaunchpadOptions::default()
            },
        );
        assert_eq!(all.items.len(), 3);
        assert!(!all.truncated);
    }

    #[test]
    fn clamps_the_paging_options() {
        let m = make_with(app_pages(30));
        let none = items(
            &m,
            &app_prs(),
            &LaunchpadOptions {
                max_pages: Some(0),
                ..LaunchpadOptions::default()
            },
        );
        assert_eq!(none.items.len(), 1);
        assert!(none.truncated);
        lock(&m.calls).pr.clear();
        let huge = items(
            &m,
            &app_prs(),
            &LaunchpadOptions {
                max_pages: Some(1_000_000_000),
                per_page: Some(10_000),
                ..LaunchpadOptions::default()
            },
        );
        assert_eq!(huge.items.len(), 20);
        let calls = lock(&m.calls);
        assert_eq!(calls.pr.len(), 20);
        assert_eq!(calls.pr[0].query.page.per_page, Some(100));
    }

    #[test]
    fn limits_items_but_still_counts_them() {
        let m = make();
        let r = items(
            &m,
            &LaunchpadFilters::default(),
            &LaunchpadOptions::default(),
        );
        let limited = items(
            &m,
            &LaunchpadFilters {
                limit: Some(2),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        assert_eq!(limited.items.len(), 2);
        assert!(limited.truncated);
        assert_eq!(limited.counts, r.counts);
    }

    #[test]
    fn validates_input_and_handles_abort() {
        let m = make();
        let d = LaunchpadFilters::default();
        let lo = LaunchpadOptions::default();
        assert_eq!(
            code(run(m.service.items("zz", &d, &lo, &o()))),
            ErrorCode::NotFound
        );
        let zero = LaunchpadFilters {
            limit: Some(0),
            ..LaunchpadFilters::default()
        };
        assert_eq!(
            code(run(m.service.items("w", &zero, &lo, &o()))),
            ErrorCode::InvalidArgument
        );
        // An unknown kind (TS `kinds: ['nope']`) cannot be written: `LaunchpadKind` is closed.
        assert!(serde_json::from_value::<LaunchpadKind>(serde_json::json!("nope")).is_err());
        assert_eq!(
            code(run(m.service.items("w", &d, &lo, &cancelled()))),
            ErrorCode::Cancelled
        );
    }

    #[test]
    fn reports_session_failures_per_repository_and_closes_sessions() {
        let m = make();
        m.sessions.fail_open("/r/lib", err_of(ErrorCode::Io, None));
        let r = items(
            &m,
            &LaunchpadFilters::default(),
            &LaunchpadOptions::default(),
        );
        let failures: Vec<(&str, LaunchpadSource)> = r
            .failures
            .iter()
            .map(|f| (f.repo_id.as_str(), f.source))
            .collect();
        assert_eq!(failures, [("lib", LaunchpadSource::Repo)]);
        assert_eq!(m.sessions.closed().len(), m.sessions.opened().len());
    }

    #[test]
    fn rust_only_failed_stat_bare_wip_and_issue_paging() {
        let m = make();
        m.sessions.set_bare("/r/app");
        let r = items(
            &m,
            &LaunchpadFilters {
                kinds: kinds(&[LaunchpadKind::Wip]),
                repo_ids: only(&["app"]),
                ..LaunchpadFilters::default()
            },
            &LaunchpadOptions::default(),
        );
        assert_eq!(r.skipped[0].reason, LaunchpadSkipReason::Bare);
        assert!(format!("{:?}", m.service).contains("LaunchpadService"));
        // A failing stat is a `repo` failure.
        let fs = Arc::new(InMemoryFileSystem::new());
        fs.fail_next(gitaverse_testing::FileSystemOp::Stat, ErrorCode::Io);
        let sessions = FakeSessions::new();
        let calls: Arc<Mutex<Calls>> = Arc::default();
        let service = LaunchpadService::new(LaunchpadServiceDeps {
            workspaces: Arc::new(FixedWorkspace(workspace_of(&[("a", "/r/a")]))),
            sessions: sessions_of(&sessions),
            fs,
            pull_requests: Arc::new(FakePrs {
                calls: Arc::clone(&calls),
                pages: HashMap::new(),
            }),
            issues: Arc::new(FakeIssues {
                calls: Arc::clone(&calls),
            }),
            status: Arc::new(FakeStatus),
            concurrency: Some(2),
        });
        let r = run(service.items(
            "w",
            &LaunchpadFilters::default(),
            &LaunchpadOptions::default(),
            &o(),
        ))
        .unwrap();
        assert_eq!(r.failures[0].source, LaunchpadSource::Repo);
        assert_eq!(r.failures[0].error.code(), ErrorCode::Io);
    }
}

mod item_helpers {
    use super::*;

    fn base(id: &str, updated_at: Option<i64>) -> LaunchpadItemBase {
        LaunchpadItemBase {
            id: id.to_owned(),
            repo_id: "r".to_owned(),
            repo_path: "/r".to_owned(),
            repo_name: "Rëpo".to_owned(),
            title: "Fix".to_owned(),
            updated_at,
            web_url: None,
        }
    }

    fn a() -> LaunchpadItem {
        LaunchpadItem {
            base: base("pr:a", Some(5)),
            detail: LaunchpadDetail::Pr(LaunchpadPullRequest {
                number: 1,
                state: HostedPrState::Open,
                draft: false,
                author: "x".to_owned(),
                head_branch: "h".to_owned(),
                base_branch: "b".to_owned(),
                review_state: HostedReviewState::None,
                mergeable: None,
                labels: vec!["L".to_owned()],
            }),
        }
    }

    fn wip() -> LaunchpadItem {
        let mut b = base("wip:r", None);
        b.title = "t".to_owned();
        LaunchpadItem {
            base: b,
            detail: LaunchpadDetail::Wip(LaunchpadWip {
                wip: WipRepo {
                    repo_id: "r".to_owned(),
                    path: "/r".to_owned(),
                    name: "r".to_owned(),
                    head: gitaverse_domain::HeadKind::Branch,
                    branch: Some("topic".to_owned()),
                    upstream: Some(WipUpstream {
                        ahead: 0,
                        behind: 0,
                    }),
                    counts: StatusCounts::default(),
                    truncated: false,
                    stash_count: 0,
                    operation: WipOperation::None,
                    dirty: true,
                },
            }),
        }
    }

    #[test]
    fn matches_text_case_and_width_insensitively_over_several_fields() {
        assert!(matches_text(&a(), "rëpo"));
        assert!(matches_text(&a(), &fold("ＦＩＸ")));
        assert!(matches_text(&a(), "l"));
        assert!(!matches_text(&a(), "zzz"));
        assert!(matches_text(&wip(), "topic"));
        let issue = LaunchpadItem {
            base: base("issue:x", Some(1)),
            detail: LaunchpadDetail::Issue(LaunchpadIssue {
                number: 7,
                key: "PROJ-7".to_owned(),
                state: HostedIssueState::Open,
                author: "bob".to_owned(),
                labels: Vec::new(),
                assignees: vec!["carol".to_owned()],
            }),
        };
        assert!(matches_text(&issue, "proj-7"));
        assert!(matches_text(&issue, "carol"));
    }

    #[test]
    fn orders_wip_first_then_newest_then_id() {
        let older = LaunchpadItem {
            base: base("pr:b", Some(1)),
            ..a()
        };
        let mut sorted = [older, a(), wip()];
        sorted.sort_by(compare_items);
        let ids: Vec<&str> = sorted.iter().map(|i| i.base.id.as_str()).collect();
        assert_eq!(ids, ["wip:r", "pr:a", "pr:b"]);
        let z = LaunchpadItem {
            base: base("pr:z", Some(5)),
            ..a()
        };
        assert_eq!(compare_items(&a(), &z), Ordering::Less);
        assert_eq!(compare_items(&wip(), &wip()), Ordering::Equal);
    }
}
