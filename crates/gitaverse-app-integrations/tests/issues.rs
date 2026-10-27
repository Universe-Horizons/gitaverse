//! Port of `integrations/issues.test.ts`: `IssueService` (F-123) on the default tracker
//! (F-125). TS `resolveMe`/`checkNumber` are crate-internal: their test is in
//! `src/issues_tests.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_app_integrations::{
    AccountLister, ConnectAccountRequest, DefaultTrackerService, HostingAccount,
    IssueCreateRequest, IssueService, IssueServiceDeps, IssueTrackerConfig, RemoteMatcher,
    RemoteMatcherDeps, TrackerScope,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    HostedIssuePatch, HostedIssueQuery, HostedIssueState, HostedIssueStateFilter, HostedRepoId,
};
use gitaverse_testing::DocumentStoreOp;
use serde_json::json;
use support::{
    FakeRepo, Harness, HarnessOptions, ann_token, block, code_of, err, harness, must, reason_of,
    user,
};

fn base() -> HostedRepoId {
    HostedRepoId {
        host: "fake.example".into(),
        owner: "acme".into(),
        name: "app".into(),
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

struct Setup {
    h: Harness,
    repo: FakeRepo,
    trackers: Arc<DefaultTrackerService>,
    issues: IssueService,
}

impl Setup {
    fn s(&self) -> &RepositorySession {
        &self.repo.session
    }

    fn numbers(&self, q: &HostedIssueQuery) -> Vec<u64> {
        must(block(self.issues.list(self.s(), q, &o())))
            .items
            .iter()
            .map(|i| i.number)
            .collect()
    }

    fn set(&self, config: IssueTrackerConfig) {
        must(block(self.trackers.set(
            &TrackerScope::Repo(self.s().id.as_str().to_owned()),
            &config,
            &o(),
        )));
    }
}

fn issues_with(
    h: &Harness,
    repo: &FakeRepo,
    accounts: Arc<dyn AccountLister>,
) -> (Arc<DefaultTrackerService>, IssueService) {
    let matcher = Arc::new(RemoteMatcher::new(RemoteMatcherDeps {
        registry: h.registry.clone(),
        accounts: Arc::new(h.accounts.clone()),
        remotes: repo.lister(),
    }));
    let trackers = Arc::new(DefaultTrackerService::new(Arc::clone(&h.store) as _));
    let issues = IssueService::new(IssueServiceDeps {
        registry: h.registry.clone(),
        matcher,
        accounts,
        trackers: Arc::clone(&trackers),
    });
    (trackers, issues)
}

fn setup(account: bool) -> Setup {
    let h = harness(HarnessOptions::default());
    h.world.add_repo("acme", "tracker", |_| {});
    h.world.add_issue(&base(), Some(10), |i| {
        i.title = "Crash on start".into();
        i.labels = vec!["bug".into()];
        i.assignees = vec![user("ann")];
    });
    h.world.add_issue(&base(), Some(11), |i| {
        i.title = "Dark mode".into();
        i.state = HostedIssueState::Closed;
    });
    h.world.add_issue(
        &HostedRepoId {
            name: "tracker".into(),
            ..base()
        },
        Some(99),
        |i| i.title = "Elsewhere".into(),
    );
    let repo = FakeRepo::new();
    repo.add_remote("origin", "git@fake.example:acme/app.git");
    if account {
        must(block(h.accounts.connect(
            &ConnectAccountRequest::new("fake", ann_token()),
            &o(),
        )));
    }
    let (trackers, issues) = issues_with(&h, &repo, Arc::new(h.accounts.clone()));
    Setup {
        h,
        repo,
        trackers,
        issues,
    }
}

fn tracker_repo() -> IssueTrackerConfig {
    IssueTrackerConfig::Repository {
        provider_id: "fake".into(),
        host: "fake.example".into(),
        owner: "acme".into(),
        name: "tracker".into(),
    }
}

#[test]
fn lists_filters_and_reads_issues_of_the_default_tracker_primary_remote() {
    let t = setup(true);
    assert_eq!(t.numbers(&HostedIssueQuery::default()), [10]);
    assert_eq!(
        t.numbers(&HostedIssueQuery {
            state: Some(HostedIssueStateFilter::All),
            ..HostedIssueQuery::default()
        }),
        [10, 11]
    );
    assert_eq!(
        t.numbers(&HostedIssueQuery {
            assignee: Some("@me".into()),
            ..HostedIssueQuery::default()
        }),
        [10]
    );
    assert_eq!(
        t.h.world.calls_of("issues.list").last().unwrap().args[1],
        json!({ "assignee": "ann" })
    );
    assert_eq!(
        t.numbers(&HostedIssueQuery {
            labels: vec!["bug".into()],
            search: Some("Crash".into()),
            ..HostedIssueQuery::default()
        })
        .len(),
        1
    );
    assert_eq!(
        must(block(t.issues.get(t.s(), 11, &o()))).title,
        "Dark mode"
    );
    let tr = must(block(t.issues.tracker(t.s(), &o()))).unwrap();
    assert_eq!(tr.repo, base());
    assert_eq!(tr.account.unwrap().login, "ann");
}

#[test]
fn creates_and_updates_issues_validating_titles_and_numbers_first() {
    let t = setup(true);
    let created = must(block(t.issues.create(
        t.s(),
        &IssueCreateRequest {
            title: "  New  ".into(),
            labels: Some(vec!["x".into()]),
            assignees: Some(vec!["bob".into()]),
            ..IssueCreateRequest::default()
        },
        &o(),
    )));
    assert_eq!(created.title, "New");
    assert_eq!(created.body, "");
    assert_eq!(created.labels, ["x"]);
    assert_eq!(created.assignees, [user("bob")]);
    assert_eq!(
        must(block(t.issues.create(
            t.s(),
            &IssueCreateRequest {
                title: "With body".into(),
                body: Some("b".into()),
                ..IssueCreateRequest::default()
            },
            &o()
        )))
        .body,
        "b"
    );
    let updated = must(block(t.issues.update(
        t.s(),
        created.number,
        &HostedIssuePatch {
            state: Some(HostedIssueState::Closed),
            title: Some("Done".into()),
            ..HostedIssuePatch::default()
        },
        &o(),
    )));
    assert_eq!(updated.state, HostedIssueState::Closed);
    assert_eq!(updated.title, "Done");
    let calls = t.h.world.calls().len();
    let title = |s: &str| IssueCreateRequest {
        title: s.into(),
        ..IssueCreateRequest::default()
    };
    assert_eq!(
        code_of(&block(t.issues.create(t.s(), &title(" "), &o()))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(&block(t.issues.create(
            t.s(),
            &title(&"x".repeat(2000)),
            &o()
        ))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(&block(t.issues.update(
            t.s(),
            1,
            &HostedIssuePatch {
                title: Some(String::new()),
                ..HostedIssuePatch::default()
            },
            &o()
        ))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(&block(t.issues.update(
            t.s(),
            0,
            &HostedIssuePatch::default(),
            &o()
        ))),
        ErrorCode::InvalidArgument
    );
    // TS `-3`: a `u64` cannot be negative; above 2^53 - 1 is the other invalid range.
    assert_eq!(
        code_of(&block(t.issues.get(t.s(), 1 << 60, &o()))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(t.h.world.calls().len(), calls);
    assert_eq!(
        code_of(&block(t.issues.get(t.s(), 12345, &o()))),
        ErrorCode::NotFound
    );
}

#[test]
fn another_hosted_repository_as_tracker_anonymous_when_no_account_matches() {
    let t = setup(false);
    t.set(tracker_repo());
    assert_eq!(t.numbers(&HostedIssueQuery::default()), [99]);
    assert!(
        must(block(t.issues.tracker(t.s(), &o())))
            .unwrap()
            .account
            .is_none()
    );
    assert_eq!(
        code_of(&block(t.issues.list(
            t.s(),
            &HostedIssueQuery {
                author: Some("@me".into()),
                ..HostedIssueQuery::default()
            },
            &o()
        ))),
        ErrorCode::AuthFailed
    );
    assert_eq!(
        code_of(&block(t.issues.create(
            t.s(),
            &IssueCreateRequest {
                title: "x".into(),
                ..IssueCreateRequest::default()
            },
            &o()
        ))),
        ErrorCode::AuthFailed
    );
}

#[test]
fn a_tracker_on_another_repository_with_a_matching_account_uses_it() {
    let t = setup(true);
    must(block(t.trackers.set(
        &TrackerScope::All,
        &tracker_repo(),
        &o(),
    )));
    assert_eq!(
        must(block(t.issues.tracker(t.s(), &o())))
            .unwrap()
            .account
            .unwrap()
            .login,
        "ann"
    );
}

#[test]
fn none_precondition_failed_no_tracker_for_every_operation_unknown_provider_not_found() {
    let t = setup(true);
    t.set(IssueTrackerConfig::None);
    assert!(must(block(t.issues.tracker(t.s(), &o()))).is_none());
    let r = block(t.issues.list(t.s(), &HostedIssueQuery::default(), &o()));
    assert_eq!(code_of(&r), ErrorCode::PreconditionFailed);
    assert_eq!(reason_of(&r).as_deref(), Some("noTracker"));
    assert_eq!(
        code_of(&block(t.issues.get(t.s(), 1, &o()))),
        ErrorCode::PreconditionFailed
    );
    assert_eq!(
        code_of(&block(t.issues.create(
            t.s(),
            &IssueCreateRequest {
                title: "t".into(),
                ..IssueCreateRequest::default()
            },
            &o()
        ))),
        ErrorCode::PreconditionFailed
    );
    assert_eq!(
        code_of(&block(t.issues.update(
            t.s(),
            1,
            &HostedIssuePatch::default(),
            &o()
        ))),
        ErrorCode::PreconditionFailed
    );
    t.set(IssueTrackerConfig::Repository {
        provider_id: "gone".into(),
        host: "h".into(),
        owner: "o".into(),
        name: "n".into(),
    });
    assert_eq!(
        code_of(&block(t.issues.tracker(t.s(), &o()))),
        ErrorCode::NotFound
    );
}

/// An account list that fails (TS replaces `accounts.list`).
struct FailingAccounts;

impl AccountLister for FailingAccounts {
    fn list<'a>(&'a self, _o: &'a CallOptions) -> BoxFuture<'a, Result<Vec<HostingAccount>>> {
        Box::pin(async { Err(err(ErrorCode::Io)) })
    }
}

#[test]
fn a_named_remote_tracker_store_and_account_errors_pass_through() {
    let t = setup(true);
    t.repo
        .add_remote("upstream", "https://fake.example/acme/tracker.git");
    t.set(IssueTrackerConfig::Remote {
        remote: Some("upstream".into()),
    });
    assert_eq!(t.numbers(&HostedIssueQuery::default()), [99]);
    t.h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(
        code_of(&block(t.issues.tracker(t.s(), &o()))),
        ErrorCode::Io
    );
    t.set(tracker_repo());
    t.h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(
        code_of(&block(t.issues.list(
            t.s(),
            &HostedIssueQuery::default(),
            &o()
        ))),
        ErrorCode::Io
    );
    // The second read is the account list.
    let (_, failing) = issues_with(&t.h, &t.repo, Arc::new(FailingAccounts));
    assert_eq!(code_of(&block(failing.tracker(t.s(), &o()))), ErrorCode::Io);
    let none = setup(true);
    none.repo.state().remotes.clear();
    assert_eq!(
        code_of(&block(none.issues.list(
            none.s(),
            &HostedIssueQuery::default(),
            &o()
        ))),
        ErrorCode::NotFound
    );
}
