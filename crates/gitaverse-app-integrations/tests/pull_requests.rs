//! Port of `integrations/pull-requests.test.ts`: `PullRequestService` over the fake hosting world
//! and `FakeRepo` (list F-105, detail/merge/review/diff F-114–F-116, create F-104/F-113, checkout
//! F-106, helpers).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    reason = "test code: failures are assertions"
)]

mod support;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use gitaverse_app_commands::RunOptions;
use gitaverse_app_integrations::{
    ConnectAccountRequest, PullRequestCheckoutMode, PullRequestCheckoutOptions,
    PullRequestCreateRequest, PullRequestFilter, PullRequestListQuery, PullRequestRefFetcher,
    PullRequestService, RemoteMatcher, RemoteMatcherDeps, default_worktree_path, fork_remote_name,
};
use gitaverse_app_local::CheckoutPolicy;
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    HostedDiffSide, HostedMergeMethod, HostedMergeSpec, HostedPageQuery, HostedPrQuery,
    HostedPrSide, HostedPrState, HostedPrTemplate, HostedPullRequest, HostedRepoId,
    HostedReviewComment, HostedReviewEvent, HostedReviewSpec, Remote,
};
use gitaverse_testing::DocumentStoreOp;
use serde_json::json;
use support::{
    FakeRepo, Harness, HarnessOptions, ann_token, block, code_of, err, harness, lock, must,
    reason_of, user,
};

fn base() -> HostedRepoId {
    HostedRepoId {
        host: "fake.example".into(),
        owner: "acme".into(),
        name: "app".into(),
    }
}

fn fork() -> HostedRepoId {
    HostedRepoId {
        host: "fake.example".into(),
        owner: "bob".into(),
        name: "app".into(),
    }
}

const ORIGIN_URL: &str = "https://fake.example/acme/app.git";
const FORK_URL: &str = "https://fake.example/bob/app.git";

fn o() -> CallOptions {
    CallOptions::default()
}

fn ro() -> RunOptions {
    RunOptions::default()
}

struct Setup {
    h: Harness,
    repo: FakeRepo,
    service: PullRequestService,
    same_pr: HostedPullRequest,
    fork_pr: HostedPullRequest,
    gone_pr: HostedPullRequest,
}

#[derive(Default)]
struct SetupOptions {
    no_account: bool,
    ref_fetcher: Option<Arc<dyn PullRequestRefFetcher>>,
    remotes: Option<Box<dyn Fn(&FakeRepo)>>,
}

fn side(r: &str, c: &str, repo: Option<HostedRepoId>, url: Option<&str>) -> HostedPrSide {
    HostedPrSide {
        ref_name: r.into(),
        sha: c.repeat(40),
        repo,
        clone_url: url.map(str::to_owned),
    }
}

fn setup(o: SetupOptions) -> Setup {
    let h = harness(HarnessOptions::default());
    h.world.add_repo("bob", "app", |r| {
        r.fork = true;
        r.parent = Some(base());
        r.https_clone_url = FORK_URL.into();
    });
    let repo = FakeRepo::new();
    match &o.remotes {
        None => {
            repo.add_remote("origin", ORIGIN_URL);
        }
        Some(f) => f(&repo),
    }
    repo.set_server_branches(ORIGIN_URL, &[("main", "a"), ("feature", "b")]);
    repo.set_server_branches(FORK_URL, &[("fix", "c"), ("main", "d")]);
    if !o.no_account {
        must(block(h.accounts.connect(
            &ConnectAccountRequest::new("fake", ann_token()),
            &CallOptions::default(),
        )));
    }
    let matcher = Arc::new(RemoteMatcher::new(RemoteMatcherDeps {
        registry: h.registry.clone(),
        accounts: Arc::new(h.accounts.clone()),
        remotes: repo.lister(),
    }));
    let mut deps = repo.pr_deps(matcher);
    deps.ref_fetcher = o.ref_fetcher;
    let service = PullRequestService::new(deps);
    let same_pr = h.world.add_pull(
        &base(),
        Some(1),
        side("feature", "b", Some(base()), Some(ORIGIN_URL)),
        |p| {
            p.author = user("ann");
            p.assignees = vec![user("bob")];
            p.reviewers = vec![user("ann")];
        },
    );
    let fork_pr = h.world.add_pull(
        &base(),
        Some(2),
        side("fix", "c", Some(fork()), Some(FORK_URL)),
        |p| p.author = user("bob"),
    );
    let gone_pr = h
        .world
        .add_pull(&base(), Some(3), side("old", "e", None, None), |p| {
            p.author = user("carol");
        });
    Setup {
        h,
        repo,
        service,
        same_pr,
        fork_pr,
        gone_pr,
    }
}

impl Setup {
    fn s(&self) -> &Arc<RepositorySession> {
        &self.repo.session
    }

    fn list(&self, q: PullRequestListQuery) -> Result<Vec<u64>> {
        block(self.service.list(self.s(), &q, &o()))
            .map(|p| p.items.iter().map(|x| x.number).collect())
    }

    fn checkout(&self, n: u64) -> Result<gitaverse_app_integrations::PullRequestCheckoutResult> {
        block(
            self.service
                .checkout(self.s(), n, &PullRequestCheckoutOptions::default(), &ro()),
        )
    }

    fn checkout_with(
        &self,
        pr: impl Into<gitaverse_app_integrations::PullRequestTarget>,
        opts: PullRequestCheckoutOptions,
    ) -> Result<gitaverse_app_integrations::PullRequestCheckoutResult> {
        block(self.service.checkout(self.s(), pr, &opts, &ro()))
    }

    fn create(&self, req: PullRequestCreateRequest) -> Result<HostedPullRequest> {
        block(self.service.create(self.s(), &req, &o()))
    }
}

fn filter(f: PullRequestFilter) -> PullRequestListQuery {
    PullRequestListQuery {
        filter: Some(f),
        ..PullRequestListQuery::default()
    }
}

fn create_req(title: &str, branch: &str) -> PullRequestCreateRequest {
    PullRequestCreateRequest {
        title: title.into(),
        branch: branch.into(),
        ..PullRequestCreateRequest::default()
    }
}

fn io() -> gitaverse_kernel::AppError {
    err(ErrorCode::Io)
}

// ---------------------------------------------------------------------------------------------
// list (F-105)
// ---------------------------------------------------------------------------------------------

#[test]
fn lists_open_prs_of_the_primary_remote_with_quick_filters() {
    let t = setup(SetupOptions::default());
    assert_eq!(must(t.list(PullRequestListQuery::default())), [1, 2, 3]);
    assert_eq!(must(t.list(filter(PullRequestFilter::Mine))), [1]);
    assert_eq!(
        must(t.list(filter(PullRequestFilter::ReviewRequested))),
        [1]
    );
    assert!(must(t.list(filter(PullRequestFilter::Assigned))).is_empty());
    assert_eq!(
        must(t.list(PullRequestListQuery {
            query: HostedPrQuery {
                author: Some("@me".into()),
                ..HostedPrQuery::default()
            },
            ..PullRequestListQuery::default()
        })),
        [1]
    );
    assert_eq!(
        must(t.list(PullRequestListQuery {
            query: HostedPrQuery {
                reviewer: Some("@me".into()),
                ..HostedPrQuery::default()
            },
            filter: Some(PullRequestFilter::All),
            ..PullRequestListQuery::default()
        })),
        [1]
    );
    assert_eq!(
        must(t.list(PullRequestListQuery {
            query: HostedPrQuery {
                author: Some("bob".into()),
                page: HostedPageQuery {
                    cursor: None,
                    per_page: Some(1)
                },
                ..HostedPrQuery::default()
            },
            ..PullRequestListQuery::default()
        })),
        [2]
    );
    let q = t.h.world.calls_of("pullRequests.list").last().unwrap().args[1].clone();
    assert_eq!(q, json!({ "author": "bob", "perPage": 1 }));
}

#[test]
fn personal_filters_need_an_account_other_lists_work_anonymously() {
    let t = setup(SetupOptions {
        no_account: true,
        ..SetupOptions::default()
    });
    assert_eq!(must(t.list(PullRequestListQuery::default())).len(), 3);
    for f in [
        PullRequestFilter::Mine,
        PullRequestFilter::Assigned,
        PullRequestFilter::ReviewRequested,
    ] {
        let r = t.list(filter(f));
        assert_eq!(code_of(&r), ErrorCode::AuthFailed);
        assert_eq!(reason_of(&r).as_deref(), Some("anonymous"));
    }
}

#[test]
fn prefers_upstream_over_origin_an_explicit_remote_wins_no_hosted_remote_is_not_found() {
    let t = setup(SetupOptions {
        remotes: Some(Box::new(|r| {
            r.add_remote("origin", FORK_URL)
                .add_remote("upstream", ORIGIN_URL)
                .add_remote("local", "/srv/x.git");
        })),
        ..SetupOptions::default()
    });
    must(t.list(PullRequestListQuery::default()));
    assert_eq!(
        t.h.world.calls_of("pullRequests.list").last().unwrap().args[0],
        serde_json::to_value(base()).unwrap()
    );
    assert_eq!(
        must(block(t.service.context(t.s(), Some("origin"), &o()))).repo,
        fork()
    );
    assert_eq!(
        must(block(t.service.context(t.s(), Some("nope"), &o()))).remote,
        "upstream"
    );
    let none = setup(SetupOptions {
        remotes: Some(Box::new(|r| {
            r.add_remote("origin", "/srv/x.git");
        })),
        ..SetupOptions::default()
    });
    let r = none.list(PullRequestListQuery::default());
    assert_eq!(code_of(&r), ErrorCode::NotFound);
    assert_eq!(reason_of(&r).as_deref(), Some("noHostedRemote"));
}

#[test]
fn remote_listing_and_account_errors_pass_through() {
    let t = setup(SetupOptions::default());
    t.repo.fail("list", io());
    assert_eq!(
        code_of(&t.list(PullRequestListQuery::default())),
        ErrorCode::Io
    );
    t.h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(
        code_of(&t.list(PullRequestListQuery::default())),
        ErrorCode::Io
    );
}

// ---------------------------------------------------------------------------------------------
// detail, merge, review, diff (F-114–F-116)
// ---------------------------------------------------------------------------------------------

fn review(event: HostedReviewEvent, comments: Vec<HostedReviewComment>) -> HostedReviewSpec {
    HostedReviewSpec {
        event,
        body: "x".into(),
        comments,
    }
}

fn comment(path: &str, line: u32) -> HostedReviewComment {
    HostedReviewComment {
        path: path.into(),
        line,
        side: HostedDiffSide::Left,
        body: "b".into(),
        suggestion: None,
    }
}

#[test]
fn get_for_branch_diff_merge_review_go_to_the_provider() {
    let t = setup(SetupOptions::default());
    let s = t.s();
    assert_eq!(
        must(block(t.service.get(s, 2, None, &o()))).head.ref_name,
        "fix"
    );
    assert_eq!(
        must(block(t.service.for_branch(s, "feature", &o())))
            .unwrap()
            .number,
        1
    );
    assert!(must(block(t.service.for_branch(s, "nothing", &o()))).is_none());
    assert!(must(block(t.service.diff(s, 1, &o()))).contains("diff --git"));
    let r = must(block(t.service.review(
        s,
        1,
        &review(
            HostedReviewEvent::RequestChanges,
            vec![HostedReviewComment {
                side: HostedDiffSide::Right,
                suggestion: Some("y".into()),
                body: "use y".into(),
                ..comment("a.txt", 3)
            }],
        ),
        &o(),
    )));
    assert_eq!(r.state, HostedReviewEvent::RequestChanges);
    let merged = must(block(t.service.merge(
        s,
        1,
        &HostedMergeSpec {
            expected_head_sha: Some("b".repeat(40)),
            ..HostedMergeSpec::new(HostedMergeMethod::Squash)
        },
        &o(),
    )));
    assert!(merged.merged);
    assert_eq!(merged.sha, Some("a".repeat(40)));
    assert_eq!(
        must(block(t.service.get(s, 1, None, &o()))).state,
        HostedPrState::Merged
    );
    assert_eq!(
        code_of(&block(t.service.merge(
            s,
            2,
            &HostedMergeSpec {
                expected_head_sha: Some("x".into()),
                ..HostedMergeSpec::new(HostedMergeMethod::Merge)
            },
            &o()
        ))),
        ErrorCode::PreconditionFailed
    );
}

#[test]
fn validates_numbers_and_review_comments_before_any_request() {
    let t = setup(SetupOptions::default());
    let s = t.s();
    let before = t.h.world.calls().len();
    // TS also tries -1, 1.5 and NaN: a `u64` cannot hold them.
    for n in [0, 1_u64 << 60] {
        assert_eq!(
            code_of(&block(t.service.get(s, n, None, &o()))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code_of(&block(t.service.merge(
                s,
                n,
                &HostedMergeSpec::new(HostedMergeMethod::Merge),
                &o()
            ))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code_of(&block(t.service.diff(s, n, &o()))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code_of(&block(t.service.review(
                s,
                n,
                &review(HostedReviewEvent::Comment, vec![]),
                &o()
            ))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(code_of(&t.checkout(n)), ErrorCode::InvalidArgument);
    }
    // TS also tries line 1.5: a `u32` cannot hold it.
    for c in [comment("", 1), comment("a", 0)] {
        assert_eq!(
            code_of(&block(t.service.review(
                s,
                1,
                &review(HostedReviewEvent::Comment, vec![c]),
                &o()
            ))),
            ErrorCode::InvalidArgument
        );
    }
    assert_eq!(t.h.world.calls().len(), before);
}

#[test]
fn context_errors_pass_through_every_operation() {
    let t = setup(SetupOptions {
        remotes: Some(Box::new(|r| {
            r.add_remote("origin", "/local");
        })),
        ..SetupOptions::default()
    });
    let s = t.s();
    assert_eq!(
        code_of(&block(t.service.get(s, 1, None, &o()))),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(&block(t.service.merge(
            s,
            1,
            &HostedMergeSpec::new(HostedMergeMethod::Merge),
            &o()
        ))),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(&block(t.service.review(
            s,
            1,
            &review(HostedReviewEvent::Comment, vec![]),
            &o()
        ))),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(&block(t.service.diff(s, 1, &o()))),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(&block(t.service.for_branch(s, "x", &o()))),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(&block(t.service.templates(s, &o()))),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(&t.create(create_req("t", "b"))),
        ErrorCode::NotFound
    );
    assert_eq!(code_of(&t.checkout(1)), ErrorCode::NotFound);
}

#[test]
fn provider_errors_of_for_branch_pass_through() {
    let t = setup(SetupOptions::default());
    t.h.world.fail_next("pullRequests.list", io(), 1);
    assert_eq!(
        code_of(&block(t.service.for_branch(t.s(), "feature", &o()))),
        ErrorCode::Io
    );
}

// ---------------------------------------------------------------------------------------------
// create (F-104, F-113)
// ---------------------------------------------------------------------------------------------

#[test]
fn defaults_the_base_to_the_default_branch_and_the_body_to_the_first_template() {
    let t = setup(SetupOptions::default());
    t.h.world.state().templates.insert(
        "acme/app".into(),
        vec![
            HostedPrTemplate {
                name: "default".into(),
                body: "## Summary\n".into(),
            },
            HostedPrTemplate {
                name: "bugfix.md".into(),
                body: "## Bug\n".into(),
            },
        ],
    );
    t.repo.add_branch("topic", Some("origin/topic"));
    let pr = must(t.create(PullRequestCreateRequest {
        draft: Some(true),
        labels: Some(vec!["x".into()]),
        reviewers: Some(vec!["bob".into()]),
        assignees: Some(vec!["ann".into()]),
        ..create_req("  Add topic  ", "refs/heads/topic")
    }));
    assert_eq!(pr.title, "Add topic");
    assert_eq!(pr.body, "## Summary\n");
    assert!(pr.draft);
    assert_eq!(pr.base.ref_name, "main");
    assert_eq!(pr.head.ref_name, "topic");
    assert_eq!(pr.head.repo, Some(base()));
    assert_eq!(pr.reviewers, [user("bob")]);
    let named = must(t.create(PullRequestCreateRequest {
        template: Some("BUGFIX.md".into()),
        base: Some("dev".into()),
        ..create_req("B", "other")
    }));
    assert_eq!(named.body, "## Bug\n");
    assert_eq!(named.base.ref_name, "dev");
    assert_eq!(
        must(t.create(PullRequestCreateRequest {
            body: Some("explicit".into()),
            ..create_req("C", "c2")
        }))
        .body,
        "explicit"
    );
    assert_eq!(must(block(t.service.templates(t.s(), &o()))).len(), 2);
}

#[test]
fn a_head_pushed_to_a_fork_head_remote_or_upstream_remote_becomes_a_cross_repository_pr() {
    let t = setup(SetupOptions {
        remotes: Some(Box::new(|r| {
            r.add_remote("origin", ORIGIN_URL)
                .add_remote("bob", FORK_URL);
        })),
        ..SetupOptions::default()
    });
    let body = |r: PullRequestCreateRequest| PullRequestCreateRequest {
        body: Some(String::new()),
        ..r
    };
    let via_remote = must(t.create(body(PullRequestCreateRequest {
        head_remote: Some("bob".into()),
        ..create_req("Fork", "fix2")
    })));
    assert_eq!(via_remote.head.repo, Some(fork()));
    t.repo.add_branch("fix3", Some("bob/fix3"));
    let via_upstream = must(t.create(body(create_req("Fork 2", "fix3"))));
    assert_eq!(via_upstream.head.repo, Some(fork()));
    t.repo.add_branch("local-only", None);
    assert_eq!(
        must(t.create(body(create_req("L", "local-only"))))
            .head
            .repo,
        Some(base())
    );
    t.repo.add_branch("weird", Some("mirror/weird"));
    assert_eq!(
        must(t.create(body(create_req("W", "weird")))).head.repo,
        Some(base())
    );
    assert_eq!(
        code_of(&t.create(body(PullRequestCreateRequest {
            head_remote: Some("nope".into()),
            ..create_req("X", "b")
        }))),
        ErrorCode::NotFound
    );
}

#[test]
fn validates_title_branch_base_missing_template_is_not_found_provider_refusals_pass_through() {
    let t = setup(SetupOptions::default());
    assert_eq!(
        code_of(&t.create(create_req(" ", "b"))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(&t.create(create_req(&"x".repeat(1025), "b"))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(&t.create(create_req("t", ""))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(&t.create(create_req("t", "main"))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(&t.create(PullRequestCreateRequest {
            template: Some("nope".into()),
            ..create_req("t", "b")
        })),
        ErrorCode::NotFound
    );
    let with_body = |b: &str| PullRequestCreateRequest {
        body: Some(String::new()),
        ..create_req("t", b)
    };
    must(t.create(with_body("dup")));
    assert_eq!(
        code_of(&t.create(with_body("dup"))),
        ErrorCode::PreconditionFailed
    );
    {
        let mut w = t.h.world.state();
        let r = w
            .repos
            .iter_mut()
            .find(|r| r.id.owner == "acme" && r.id.name == "app")
            .unwrap();
        r.default_branch = None;
    }
    assert_eq!(
        code_of(&t.create(create_req("t", "b2"))),
        ErrorCode::InvalidArgument
    );
    t.h.world.fail_next("repo", io(), 1);
    assert_eq!(code_of(&t.create(create_req("t", "b3"))), ErrorCode::Io);
    t.h.world.fail_next("templates", io(), 1);
    assert_eq!(
        code_of(&t.create(PullRequestCreateRequest {
            base: Some("main".into()),
            ..create_req("t", "b4")
        })),
        ErrorCode::Io
    );
}

// ---------------------------------------------------------------------------------------------
// checkout (F-106)
// ---------------------------------------------------------------------------------------------

#[test]
fn same_repository_fetches_origin_and_creates_the_head_branch_tracking_it() {
    let t = setup(SetupOptions::default());
    let r = must(t.checkout(1));
    assert_eq!(r.branch, "feature");
    assert_eq!(r.remote, "origin");
    assert!(!r.added_remote);
    assert!(!r.reused_branch);
    assert!(r.tracking);
    assert_eq!(r.start_point, "origin/feature");
    assert_eq!(r.journal_entry_ids.len(), 3);
    assert_eq!(
        t.repo.calls(),
        [
            "fetch origin",
            "checkout origin/feature -b feature refuse",
            "upstream feature origin/feature"
        ]
    );
    assert_eq!(
        t.repo
            .find("refs/heads/feature")
            .unwrap()
            .upstream
            .unwrap()
            .as_str(),
        "refs/remotes/origin/feature"
    );
}

#[test]
fn a_failed_upstream_setting_keeps_the_checkout_and_reports_tracking_false() {
    let t = setup(SetupOptions::default());
    t.repo.fail("upstream", io());
    let r = must(t.checkout(1));
    assert!(!r.tracking);
    assert_eq!(r.journal_entry_ids.len(), 2);
}

#[test]
fn reuses_a_local_branch_that_already_tracks_the_head() {
    let t = setup(SetupOptions::default());
    t.repo.add_branch("feature", Some("origin/feature"));
    let r = must(t.checkout_with(
        t.same_pr.clone(),
        PullRequestCheckoutOptions {
            policy: Some(CheckoutPolicy::Autostash),
            ..PullRequestCheckoutOptions::default()
        },
    ));
    assert!(r.reused_branch);
    assert!(r.tracking);
    assert_eq!(
        t.repo.calls(),
        ["fetch origin", "checkout feature autostash"]
    );
    assert!(t.h.world.calls_of("pullRequests.get").is_empty());
}

#[test]
fn an_unrelated_branch_of_the_same_name_falls_back_to_pr_n_both_taken_is_precondition_failed() {
    let t = setup(SetupOptions::default());
    t.repo.add_branch("feature", None);
    assert_eq!(must(t.checkout(1)).branch, "pr/1");
    let u = setup(SetupOptions::default());
    u.repo
        .add_branch("feature", None)
        .add_branch("pr/1", Some("origin/other"));
    let r = u.checkout(1);
    assert_eq!(code_of(&r), ErrorCode::PreconditionFailed);
    assert_eq!(reason_of(&r).as_deref(), Some("branchExists"));
    assert_eq!(
        must(u.checkout_with(
            1,
            PullRequestCheckoutOptions {
                branch_name: Some("review/feature".into()),
                ..PullRequestCheckoutOptions::default()
            }
        ))
        .branch,
        "review/feature"
    );
}

#[test]
fn fork_adds_the_fork_remote_fetches_it_and_names_the_branch_owner_branch() {
    let t = setup(SetupOptions::default());
    let r = must(t.checkout(2));
    assert_eq!(r.branch, "bob-fix");
    assert_eq!(r.remote, "bob");
    assert!(r.added_remote);
    assert_eq!(r.start_point, "bob/fix");
    assert_eq!(r.journal_entry_ids.len(), 4);
    assert_eq!(
        t.repo.calls(),
        [
            format!("remote add bob {FORK_URL}"),
            "fetch bob".into(),
            "checkout bob/fix -b bob-fix refuse".into(),
            "upstream bob-fix bob/fix".into()
        ]
    );
}

#[test]
fn fork_an_existing_remote_for_the_fork_is_reused_a_taken_remote_name_gets_a_suffix() {
    let t = setup(SetupOptions {
        remotes: Some(Box::new(|r| {
            r.add_remote("origin", ORIGIN_URL)
                .add_remote("mirror-of-bob", "git@fake.example:bob/app.git");
        })),
        ..SetupOptions::default()
    });
    t.repo
        .set_server_branches("git@fake.example:bob/app.git", &[("fix", "c")]);
    let r = must(t.checkout(2));
    assert_eq!(r.remote, "mirror-of-bob");
    assert!(!r.added_remote);
    let u = setup(SetupOptions {
        remotes: Some(Box::new(|x| {
            x.add_remote("origin", ORIGIN_URL)
                .add_remote("bob", "/srv/other.git");
        })),
        ..SetupOptions::default()
    });
    assert_eq!(must(u.checkout(2)).remote, "bob-2");
}

/// A ref fetcher that records its calls and answers with `answer`.
struct RecordingFetcher {
    calls: Mutex<Vec<String>>,
    answer: Option<ErrorCode>,
}

impl PullRequestRefFetcher for RecordingFetcher {
    fn fetch_ref<'a>(
        &'a self,
        _session: &'a RepositorySession,
        remote: &'a str,
        refspec: &'a str,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        lock(&self.calls).push(format!("{remote} {refspec}"));
        let r = match self.answer {
            Some(c) => Err(err(c)),
            None => Ok(()),
        };
        Box::pin(std::future::ready(r))
    }
}

fn fetcher(answer: Option<ErrorCode>) -> Arc<RecordingFetcher> {
    Arc::new(RecordingFetcher {
        calls: Mutex::new(Vec::new()),
        answer,
    })
}

#[test]
fn deleted_fork_fetches_the_provider_pr_ref_into_origin_pr_n() {
    let f = fetcher(None);
    let t = setup(SetupOptions {
        ref_fetcher: Some(Arc::clone(&f) as _),
        ..SetupOptions::default()
    });
    let r = must(t.checkout(3));
    assert_eq!(
        *lock(&f.calls),
        ["origin +refs/pull/3/head:refs/remotes/origin/pr/3"]
    );
    assert_eq!(r.branch, "old");
    assert_eq!(r.start_point, "origin/pr/3");
    assert_eq!(r.remote, "origin");
    assert!(!r.added_remote);
    assert_eq!(t.repo.calls(), ["checkout origin/pr/3 -b old refuse"]);
    assert!(!r.tracking);
}

#[test]
fn deleted_fork_without_a_ref_fetcher_or_checkout_ref_is_not_found_head_unavailable() {
    let t = setup(SetupOptions::default());
    let r = t.checkout(3);
    assert_eq!(code_of(&r), ErrorCode::NotFound);
    assert_eq!(reason_of(&r).as_deref(), Some("headUnavailable"));
    let u = setup(SetupOptions {
        ref_fetcher: Some(fetcher(None) as _),
        ..SetupOptions::default()
    });
    // The same PR without `checkout_ref` (a provider that has none).
    let no_ref = HostedPullRequest {
        checkout_ref: None,
        ..u.gone_pr.clone()
    };
    assert_eq!(
        code_of(&u.checkout_with(no_ref, PullRequestCheckoutOptions::default())),
        ErrorCode::NotFound
    );
}

#[test]
fn fork_branch_gone_from_the_fork_the_added_remote_is_removed_and_the_pr_ref_is_used() {
    let t = setup(SetupOptions {
        ref_fetcher: Some(fetcher(None) as _),
        ..SetupOptions::default()
    });
    t.repo.set_server_branches(FORK_URL, &[]);
    let r = must(t.checkout(2));
    assert_eq!(r.start_point, "origin/pr/2");
    assert!(!r.added_remote);
    assert_eq!(t.repo.remote_names(), ["origin"]);
    assert!(t.repo.calls().contains(&"remote remove bob".to_owned()));
}

#[test]
fn ref_fetch_errors_pass_through() {
    let t = setup(SetupOptions {
        ref_fetcher: Some(fetcher(Some(ErrorCode::AuthFailed)) as _),
        ..SetupOptions::default()
    });
    assert_eq!(code_of(&t.checkout(3)), ErrorCode::AuthFailed);
}

#[test]
fn rollback_a_failed_fetch_checkout_or_worktree_add_removes_the_added_fork_remote() {
    for op in ["fetch", "checkout", "worktree"] {
        let t = setup(SetupOptions::default());
        t.repo.fail(op, io());
        let opts = if op == "worktree" {
            PullRequestCheckoutOptions {
                mode: Some(PullRequestCheckoutMode::Worktree),
                ..PullRequestCheckoutOptions::default()
            }
        } else {
            PullRequestCheckoutOptions::default()
        };
        let r = t.checkout_with(2, opts);
        assert_eq!(code_of(&r), ErrorCode::Io, "{op}");
        assert_eq!(t.repo.remote_names(), ["origin"]);
        assert!(t.repo.calls().contains(&"remote remove bob".to_owned()));
        assert!(
            !t.repo
                .refs
                .lock()
                .unwrap()
                .iter()
                .any(|x| x.name.as_str().starts_with("refs/remotes/bob/"))
        );
    }
}

#[test]
fn a_refused_checkout_local_changes_keeps_an_existing_remote_and_reports_unstaged_changes() {
    let t = setup(SetupOptions::default());
    t.repo.state().dirty = true;
    assert_eq!(code_of(&t.checkout(1)), ErrorCode::UnstagedChanges);
    assert!(!t.repo.calls().contains(&"remote remove origin".to_owned()));
    assert_eq!(
        must(t.checkout_with(
            1,
            PullRequestCheckoutOptions {
                policy: Some(CheckoutPolicy::Autostash),
                ..PullRequestCheckoutOptions::default()
            }
        ))
        .branch,
        "feature"
    );
}

/// The fake repository with a failing remote list (TS overrides `remotes.list`).
struct FailingList(FakeRepo);

impl gitaverse_app_integrations::RemoteLister for FailingList {
    fn list<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>> {
        Box::pin(std::future::ready(Err(io())))
    }
}

impl gitaverse_app_integrations::RemoteCommands for FailingList {
    fn add<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a gitaverse_app_remote::RemoteAddRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<gitaverse_app_commands::CommandResult<Remote>>> {
        gitaverse_app_integrations::RemoteCommands::add(&self.0, session, req, o)
    }

    fn remove<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<()>> {
        gitaverse_app_integrations::RemoteCommands::remove(&self.0, session, name, o)
    }
}

#[test]
fn remote_add_remote_list_and_pr_lookup_errors_pass_through() {
    let l = setup(SetupOptions::default());
    let matcher = Arc::new(RemoteMatcher::new(RemoteMatcherDeps {
        registry: l.h.registry.clone(),
        accounts: Arc::new(l.h.accounts.clone()),
        remotes: l.repo.lister(),
    }));
    let mut deps = l.repo.pr_deps(matcher);
    deps.remotes = Arc::new(FailingList(l.repo.clone()));
    let svc = PullRequestService::new(deps);
    assert_eq!(
        code_of(&block(svc.checkout(
            l.s(),
            2,
            &PullRequestCheckoutOptions::default(),
            &ro()
        ))),
        ErrorCode::Io
    );
    let t = setup(SetupOptions::default());
    t.repo.fail("add", err(ErrorCode::InvalidArgument));
    assert_eq!(code_of(&t.checkout(2)), ErrorCode::InvalidArgument);
    assert_eq!(code_of(&t.checkout(99)), ErrorCode::NotFound);
}

#[test]
fn worktree_mode_default_path_next_to_the_repo_explicit_path_reuse_of_a_tracking_branch() {
    let t = setup(SetupOptions::default());
    let r = must(t.checkout_with(
        1,
        PullRequestCheckoutOptions {
            mode: Some(PullRequestCheckoutMode::Worktree),
            ..PullRequestCheckoutOptions::default()
        },
    ));
    assert_eq!(r.worktree_path.as_deref(), Some("/work/repo-pr-1"));
    let calls = t.repo.calls();
    assert_eq!(
        calls[calls.len() - 2..],
        [
            "worktree add /work/repo-pr-1 -b feature origin/feature",
            "upstream feature origin/feature"
        ]
    );
    let r2 = must(t.checkout_with(
        1,
        PullRequestCheckoutOptions {
            mode: Some(PullRequestCheckoutMode::Worktree),
            worktree_path: Some("/elsewhere/wt".into()),
            ..PullRequestCheckoutOptions::default()
        },
    ));
    assert!(r2.reused_branch);
    assert_eq!(
        t.repo.calls().last().unwrap(),
        "worktree add /elsewhere/wt feature"
    );
}

#[test]
fn a_malicious_head_branch_name_from_the_server_is_refused_before_any_git_call() {
    let t = setup(SetupOptions::default());
    for r in ["--upload-pack=evil", "a..b", "x y", "refs/../../x", ""] {
        let mut pr = t.same_pr.clone();
        pr.head.ref_name = r.into();
        assert_eq!(
            code_of(&t.checkout_with(pr, PullRequestCheckoutOptions::default())),
            ErrorCode::InvalidArgument,
            "{r}"
        );
    }
    assert!(t.repo.calls().is_empty());
}

#[test]
fn fork_owners_git_refuses_in_ref_names_bitbucket_dc_user_are_sanitised_in_the_branch_name() {
    let t = setup(SetupOptions::default());
    let mut pr = t.fork_pr.clone();
    pr.head.repo = Some(HostedRepoId {
        owner: "~Bob Smith".into(),
        ..fork()
    });
    let r = must(t.checkout_with(pr, PullRequestCheckoutOptions::default()));
    assert_eq!(r.branch, "Bob-Smith-fix");
    assert_eq!(r.remote, "Bob-Smith");
    assert!(
        t.repo
            .calls()
            .contains(&"checkout Bob-Smith/fix -b Bob-Smith-fix refuse".to_owned())
    );
}

#[test]
fn an_invalid_explicit_branch_name_is_refused_before_any_git_call() {
    let t = setup(SetupOptions::default());
    for name in ["-x", "a..b", "bad name", "x.lock"] {
        assert_eq!(
            code_of(&t.checkout_with(
                2,
                PullRequestCheckoutOptions {
                    branch_name: Some(name.into()),
                    ..PullRequestCheckoutOptions::default()
                }
            )),
            ErrorCode::InvalidArgument,
            "{name}"
        );
    }
    assert!(t.repo.calls().is_empty());
    assert_eq!(t.repo.remote_names(), ["origin"]);
}

#[test]
fn worktree_mode_in_a_bare_repository_needs_a_path() {
    let h = harness(HarnessOptions::default());
    let repo = FakeRepo::with_worktree(None);
    repo.add_remote("origin", ORIGIN_URL);
    let matcher = Arc::new(RemoteMatcher::new(RemoteMatcherDeps {
        registry: h.registry.clone(),
        accounts: Arc::new(h.accounts.clone()),
        remotes: repo.lister(),
    }));
    let service = PullRequestService::new(repo.pr_deps(matcher));
    h.world.add_pull(
        &base(),
        Some(1),
        side("feature", "b", Some(base()), Some(ORIGIN_URL)),
        |_| {},
    );
    assert_eq!(
        code_of(&block(service.checkout(
            &repo.session,
            1,
            &PullRequestCheckoutOptions {
                mode: Some(PullRequestCheckoutMode::Worktree),
                ..PullRequestCheckoutOptions::default()
            },
            &ro()
        ))),
        ErrorCode::InvalidArgument
    );
}

// ---------------------------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------------------------

#[test]
fn default_worktree_path_keeps_the_separator_style() {
    assert_eq!(
        default_worktree_path(Some("/a/b/repo/"), 7).as_deref(),
        Some("/a/b/repo-pr-7")
    );
    assert_eq!(
        default_worktree_path(Some("C:\\src\\repo\\"), 7).as_deref(),
        Some("C:\\src\\repo-pr-7")
    );
    assert_eq!(default_worktree_path(None, 7), None);
    assert_eq!(default_worktree_path(Some("/"), 7), None);
}

#[test]
fn fork_remote_name_sanitises_and_de_duplicates() {
    let none = HashSet::new();
    assert_eq!(fork_remote_name("bob", &none), "bob");
    let taken: HashSet<String> = ["bob".to_owned(), "bob-2".to_owned()].into();
    assert_eq!(fork_remote_name("bob", &taken), "bob-3");
    assert_eq!(
        fork_remote_name("Grüße Ünïon/sub", &none),
        "Gru-e-Union-sub"
    );
    assert_eq!(fork_remote_name("..", &none), "fork");
    assert_eq!(fork_remote_name("x.lock", &none), "fork");
    assert_eq!(fork_remote_name("a..b", &none), "a.b");
    assert_eq!(fork_remote_name("-lead", &none), "lead");
    assert_eq!(fork_remote_name(&"x".repeat(100), &none).len(), 64);
}

#[test]
fn the_checkout_result_keeps_the_typescript_json_shape() {
    // Rust-only: the result crosses the API boundary as JSON (camelCase, optional path).
    let t = setup(SetupOptions::default());
    let r = must(t.checkout(1));
    let v = serde_json::to_value(&r).unwrap();
    assert_eq!(v["startPoint"], "origin/feature");
    assert_eq!(v["reusedBranch"], false);
    assert!(v.get("worktreePath").is_none());
    assert_eq!(v["journalEntryIds"].as_array().unwrap().len(), 3);
}
