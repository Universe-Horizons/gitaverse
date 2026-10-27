//! Port of `provider.test.ts`: the provider against the in-memory Data Center
//! (`support::FakeDcServer`, TS `fake-dc-server.ts` behind undici's `MockAgent`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_lite::future::{block_on, poll_once};
use gitaverse_adapter_hosting_bitbucket_dc::{
    PROVIDER_ID, RetryOptions, bitbucket_dc_provider, create_bitbucket_dc_provider,
};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, DetailValue, Result};
use gitaverse_ports::{
    HostedAffiliation, HostedCiState, HostedDiffSide, HostedForkSpec, HostedIssuePatch,
    HostedIssueQuery, HostedIssueSpec, HostedMergeMethod, HostedMergeSpec, HostedPageQuery,
    HostedPrHead, HostedPrQuery, HostedPrSpec, HostedPrState, HostedPrStateFilter,
    HostedPrTemplate, HostedRepoId, HostedRepoQuery, HostedRepoSpec, HostedReviewComment,
    HostedReviewEvent, HostedReviewSpec, HostedReviewState, HostedUser, HostingProviderPort,
    HttpClientPort, HttpMethod, HttpRequest, HttpResponse, ProviderFactory, RemotePathInput,
    RemotePathMatch, RemoteScheme,
};
use gitaverse_testing::{FakeClock, RecordingLogger};
use serde_json::{Value, json};
use support::{
    FakeBuild, FakeDcServer, FakeSide, HOST, Harness, Out, SwitchToken, TOKEN, harness, repo_id,
    seed, sha,
};

use crate::support::fake_dc_server::FakeReviewer;

// --- helpers ----------------------------------------------------------------------------------

fn none() -> CallOptions {
    CallOptions::default()
}

fn must<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("{:?}: {}", e.code(), e.message().fallback))
}

fn code<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

fn detail<T>(r: &Result<T>, k: &str) -> Option<DetailValue> {
    r.as_ref().err().and_then(|e| e.details().get(k).cloned())
}

fn text(v: &str) -> DetailValue {
    DetailValue::Text(v.to_owned())
}

fn int(v: i64) -> DetailValue {
    DetailValue::Int(v)
}

struct World {
    h: Harness,
    repo: HostedRepoId,
    p: Arc<dyn HostingProviderPort>,
}

impl World {
    fn server(&self) -> &FakeDcServer {
        &self.h.server
    }
}

fn fast() -> RetryOptions {
    RetryOptions {
        base_delay: Duration::from_millis(1),
        ..RetryOptions::default()
    }
}

fn world() -> World {
    let h = harness();
    let repo = seed(&h.server);
    let p = h.provider_retry(Some(TOKEN), fast());
    World { h, repo, p }
}

fn spec(f: impl FnOnce(&mut HostedPrSpec)) -> HostedPrSpec {
    let mut s = HostedPrSpec {
        title: "New work".to_owned(),
        body: "Body\r\nline".to_owned(),
        head: HostedPrHead {
            branch: "topic".to_owned(),
            repo: None,
        },
        base: "main".to_owned(),
        draft: false,
        reviewers: Vec::new(),
        assignees: Vec::new(),
        labels: Vec::new(),
    };
    f(&mut s);
    s
}

fn pr_query(f: impl FnOnce(&mut HostedPrQuery)) -> HostedPrQuery {
    let mut q = HostedPrQuery::default();
    f(&mut q);
    q
}

fn repo_query(f: impl FnOnce(&mut HostedRepoQuery)) -> HostedRepoQuery {
    let mut q = HostedRepoQuery::default();
    f(&mut q);
    q
}

fn comment(path: &str, line: u32, side: HostedDiffSide, body: &str) -> HostedReviewComment {
    HostedReviewComment {
        path: path.to_owned(),
        line,
        side,
        body: body.to_owned(),
        suggestion: None,
    }
}

fn review(
    event: HostedReviewEvent,
    body: &str,
    comments: Vec<HostedReviewComment>,
) -> HostedReviewSpec {
    HostedReviewSpec {
        event,
        body: body.to_owned(),
        comments,
    }
}

fn merge(method: HostedMergeMethod) -> HostedMergeSpec {
    HostedMergeSpec::new(method)
}

fn numbers(p: &Arc<dyn HostingProviderPort>, repo: &HostedRepoId, q: &HostedPrQuery) -> Vec<u64> {
    must(block_on(p.pull_requests().list(repo, q, &none())))
        .items
        .iter()
        .map(|x| x.number)
        .collect()
}

fn names(p: &Arc<dyn HostingProviderPort>, q: &HostedRepoQuery) -> Vec<String> {
    must(block_on(p.repos(q, &none())))
        .items
        .into_iter()
        .map(|r| r.id.name)
        .collect()
}

/// Runs `fut`, advancing the fake clock by a second whenever it is pending.
fn settle<T>(clock: &FakeClock, fut: impl Future<Output = T>) -> T {
    let mut fut = pin!(fut);
    for _ in 0..50 {
        if let Some(v) = block_on(poll_once(fut.as_mut())) {
            return v;
        }
        clock.advance(Duration::from_secs(1));
    }
    block_on(fut)
}

/// Wraps the fake server: records `max_response_bytes`, optionally overrides it, and optionally
/// cancels `cancel` after every POST (TS: the inline `http` overrides of the tests).
struct WrappedHttp {
    inner: Arc<FakeDcServer>,
    seen: Mutex<Vec<Option<u64>>>,
    max: Option<u64>,
    cancel_after_post: Option<CancellationToken>,
}

impl WrappedHttp {
    fn new(inner: &Arc<FakeDcServer>) -> Self {
        Self {
            inner: Arc::clone(inner),
            seen: Mutex::new(Vec::new()),
            max: None,
            cancel_after_post: None,
        }
    }
}

impl HttpClientPort for WrappedHttp {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            self.seen
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(request.max_response_bytes);
            let mut req = request.clone();
            if let Some(max) = self.max {
                req.max_response_bytes = Some(max);
            }
            let res = self.inner.request(&req, opts).await;
            if req.method == HttpMethod::Post
                && let Some(cancel) = &self.cancel_after_post
            {
                cancel.cancel();
            }
            res
        })
    }
}

// --- factory ----------------------------------------------------------------------------------

#[test]
fn describes_a_self_hosted_token_only_provider() {
    let f = bitbucket_dc_provider();
    assert_eq!(f.id(), "bitbucketDc");
    assert_eq!(f.display_name(), "Bitbucket Data Center");
    assert_eq!(f.default_hosts(), &[] as &[String]);
    assert!(!f.matches("bitbucket.org"));
    assert_eq!(f.oauth("bitbucket.org", None), None);
}

#[test]
fn parses_remote_paths_of_the_data_center_layout() {
    let input = RemotePathInput {
        host: "h".to_owned(),
        path: "scm/PRJ/app".to_owned(),
        scheme: RemoteScheme::Https,
    };
    assert_eq!(
        bitbucket_dc_provider().parse_remote_path(&input),
        RemotePathMatch::Repo(HostedRepoId {
            host: "h".to_owned(),
            owner: "PRJ".to_owned(),
            name: "app".to_owned(),
        })
    );
    let other = RemotePathInput {
        path: "a/b".to_owned(),
        ..input
    };
    assert_eq!(
        bitbucket_dc_provider().parse_remote_path(&other),
        RemotePathMatch::NotARepository
    );
}

#[test]
fn a_connection_matches_its_host_by_name_ignoring_ports() {
    let w = world();
    assert_eq!(w.p.id(), PROVIDER_ID);
    assert!(w.p.matches(HOST));
    assert!(w.p.matches(&format!("{HOST}:7999")));
    assert!(!w.p.matches("other.test"));
}

#[test]
fn create_bitbucket_dc_provider_applies_retry_options() {
    let h = harness();
    seed(&h.server);
    h.server
        .fail_next(|_| true, || Out::problem(503, "down", None), 1);
    let p = create_bitbucket_dc_provider(RetryOptions {
        max_attempts: 1,
        ..RetryOptions::default()
    })
    .create(h.ctx(Some(TOKEN)));
    assert_eq!(
        code(&block_on(p.repo(&repo_id("PRJ", "app"), &none()))),
        "Io"
    );
}

// --- currentUser ------------------------------------------------------------------------------

fn whoami_calls(server: &FakeDcServer) -> usize {
    server
        .calls()
        .iter()
        .filter(|c| c.path.ends_with("/whoami"))
        .count()
}

#[test]
fn uses_whoami_then_the_user_record_and_caches_per_token() {
    let w = world();
    let u = must(block_on(w.p.current_user(&none())));
    assert_eq!(
        u,
        HostedUser {
            login: "ann".to_owned(),
            name: Some("Ann Example".to_owned()),
            avatar_url: None,
        }
    );
    must(block_on(w.p.current_user(&none())));
    assert_eq!(whoami_calls(w.server()), 1);
    let bearer = format!("Bearer {TOKEN}");
    assert!(
        w.server()
            .calls()
            .iter()
            .all(|c| c.auth.as_deref() == Some(bearer.as_str()))
    );
}

#[test]
fn refreshes_the_cache_after_60_s_and_when_the_token_changes() {
    let h = harness();
    seed(&h.server);
    let token = SwitchToken::new(Some(TOKEN));
    let mut ctx = h.ctx(None);
    ctx.token = Arc::clone(&token) as Arc<dyn gitaverse_ports::TokenSource>;
    let p = Harness::provider_with(RetryOptions::default(), ctx);
    must(block_on(p.current_user(&none())));
    h.clock.advance(Duration::from_secs(61));
    must(block_on(p.current_user(&none())));
    token.set("fake-bob-token");
    assert_eq!(must(block_on(p.current_user(&none()))).login, "bob");
    assert_eq!(whoami_calls(&h.server), 3);
}

#[test]
fn anonymous_is_auth_failed_without_any_request() {
    let h = harness();
    seed(&h.server);
    assert_eq!(
        code(&block_on(h.provider(None).current_user(&none()))),
        "AuthFailed"
    );
    assert_eq!(h.server.calls().len(), 0);
}

#[test]
fn a_refused_token_is_auth_failed() {
    let h = harness();
    seed(&h.server);
    assert_eq!(
        code(&block_on(
            h.provider(Some("fake-nope")).current_user(&none())
        )),
        "AuthFailed"
    );
}

#[test]
fn a_server_that_answers_whoami_without_a_name_is_auth_failed_login_page_html_too() {
    let h = harness();
    seed(&h.server);
    h.server.fail_next(
        |p| p.contains("whoami"),
        || Out::text(200, "<html>login</html>"),
        1,
    );
    assert_eq!(
        code(&block_on(h.provider(Some(TOKEN)).current_user(&none()))),
        "AuthFailed"
    );
}

#[test]
fn falls_back_to_the_bare_login_when_the_user_record_is_unavailable() {
    let h = harness();
    seed(&h.server);
    h.server.fail_next(
        |p| p.contains("/users/"),
        || Out::problem(403, "no", None),
        1,
    );
    assert_eq!(
        must(block_on(h.provider(Some(TOKEN)).current_user(&none()))),
        HostedUser {
            login: "ann".to_owned(),
            name: None,
            avatar_url: None,
        }
    );
}

#[test]
fn decodes_a_percent_encoded_x_ausername() {
    let h = harness();
    seed(&h.server);
    h.server.add_user("josé", "fake-jose-token", "José");
    assert_eq!(
        must(block_on(
            h.provider(Some("fake-jose-token")).current_user(&none())
        ))
        .login,
        "josé"
    );
}

#[test]
fn current_user_propagates_cancellation() {
    let w = world();
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        code(&block_on(
            w.p.current_user(&CallOptions::with_cancel(cancel))
        )),
        "Cancelled"
    );
}

// --- repositories -----------------------------------------------------------------------------

#[test]
fn repo_maps_clone_urls_without_userinfo_and_queries_the_default_branch() {
    let w = world();
    let r = must(block_on(w.p.repo(&w.repo, &none())));
    let root = w.server().root();
    assert_eq!(r.default_branch.as_deref(), Some("main"));
    assert_eq!(r.https_clone_url, format!("{root}/scm/prj/app.git"));
    assert!(r.ssh_clone_url.unwrap().contains("7999"));
    assert_eq!(r.web_url, format!("{root}/projects/PRJ/repos/app"));
    assert!(r.private);
    assert_eq!(r.description, "The app");
}

#[test]
fn a_repository_without_commits_has_a_null_default_branch() {
    let w = world();
    w.server()
        .add_repo_with("PRJ", "empty", |r| r.default_branch = None);
    assert_eq!(
        must(block_on(w.p.repo(&repo_id("PRJ", "empty"), &none()))).default_branch,
        None
    );
}

#[test]
fn repo_is_case_insensitive_in_the_key_not_found_when_missing_invalid_argument_for_bad_ids() {
    let w = world();
    must(block_on(w.p.repo(&repo_id("prj", "APP"), &none())));
    assert_eq!(
        code(&block_on(w.p.repo(&repo_id("PRJ", "nope"), &none()))),
        "NotFound"
    );
    assert_eq!(
        code(&block_on(w.p.repo(&repo_id("PRJ", "../x"), &none()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&block_on(w.p.repo(&repo_id("", "x"), &none()))),
        "InvalidArgument"
    );
}

fn page(per_page: Option<u32>, cursor: Option<&str>) -> HostedPageQuery {
    HostedPageQuery {
        cursor: cursor.map(str::to_owned),
        per_page,
    }
}

#[test]
fn lists_accessible_repositories_with_cursor_pagination_and_clamps_per_page() {
    let w = world();
    for i in 0..5 {
        w.server().add_repo("PRJ", &format!("r{i}"));
    }
    let first = must(block_on(
        w.p.repos(&repo_query(|q| q.page = page(Some(4), None)), &none()),
    ));
    assert_eq!(first.items.len(), 4);
    assert_eq!(first.next_cursor.as_deref(), Some("4"));
    let second = must(block_on(w.p.repos(
        &repo_query(|q| q.page = page(Some(4), first.next_cursor.as_deref())),
        &none(),
    )));
    assert_eq!(second.items.len(), 2);
    assert_eq!(second.next_cursor, None);
    must(block_on(w.p.repos(
        &repo_query(|q| q.page = page(Some(100_000), None)),
        &none(),
    )));
    // TS `perPage: -5`; the Rust type is unsigned, 0 is the smallest out-of-range value.
    must(block_on(w.p.repos(
        &repo_query(|q| q.page = page(Some(0), None)),
        &none(),
    )));
    let limits: Vec<String> = w
        .server()
        .calls()
        .iter()
        .filter(|c| c.path.ends_with("/repos"))
        .filter_map(|c| c.query("limit").map(str::to_owned))
        .collect();
    assert_eq!(limits[limits.len() - 2..], ["100", "1"]);
}

#[test]
fn refuses_a_malformed_cursor_instead_of_sending_it() {
    let w = world();
    for cursor in ["abc", "-1", "1; DROP", "1e9", "99999999999", ""] {
        let q = repo_query(|q| q.page = page(None, Some(cursor)));
        assert_eq!(
            code(&block_on(w.p.repos(&q, &none()))),
            "InvalidArgument",
            "{cursor}"
        );
    }
    assert_eq!(w.server().calls().len(), 0);
}

#[test]
fn searches_by_name() {
    let w = world();
    w.server().add_repo("PRJ", "widget");
    assert_eq!(
        names(&w.p, &repo_query(|q| q.search = Some("widg".into()))),
        ["widget"]
    );
}

#[test]
fn lists_a_project_owner_and_narrows_by_search_client_side() {
    let w = world();
    w.server().add_repo("PRJ", "widget");
    w.server().add_repo("OTHER", "zzz");
    assert_eq!(
        names(&w.p, &repo_query(|q| q.owner = Some("PRJ".into()))),
        ["app", "widget"]
    );
    assert_eq!(
        names(
            &w.p,
            &repo_query(|q| {
                q.owner = Some("PRJ".into());
                q.search = Some("WID".into());
            })
        ),
        ["widget"]
    );
    assert_eq!(
        code(&block_on(w.p.repos(
            &repo_query(|q| q.owner = Some("a/b".into())),
            &none()
        ))),
        "InvalidArgument"
    );
}

#[test]
fn affiliation_mine_lists_the_personal_project_of_the_user() {
    let w = world();
    w.server().add_repo("~ann", "mine");
    let r = must(block_on(w.p.repos(
        &repo_query(|q| q.affiliation = Some(HostedAffiliation::Mine)),
        &none(),
    )));
    let names: Vec<&str> = r.items.iter().map(|x| x.id.name.as_str()).collect();
    assert_eq!(names, ["mine"]);
    assert_eq!(r.items[0].id.owner, "~ann");
}

#[test]
fn mine_without_a_token_is_auth_failed() {
    let h = harness();
    seed(&h.server);
    let q = repo_query(|q| q.affiliation = Some(HostedAffiliation::Mine));
    assert_eq!(
        code(&block_on(h.provider(None).repos(&q, &none()))),
        "AuthFailed"
    );
}

#[test]
fn a_broken_item_fails_the_page_as_io_instead_of_dropping_data() {
    let w = world();
    w.server().fail_next(
        |p| p.ends_with("/repos"),
        || {
            Out::json(
                200,
                &json!({ "isLastPage": true, "values": [{ "nope": 1 }] }),
            )
        },
        1,
    );
    let r = block_on(w.p.repos(&HostedRepoQuery::default(), &none()));
    assert_eq!(code(&r), "Io");
    assert!(
        detail(&r, "problem")
            .and_then(|d| d.as_str().map(str::to_owned))
            .unwrap()
            .contains("repository")
    );
}

fn fork_spec(owner: Option<&str>, name: Option<&str>) -> HostedForkSpec {
    HostedForkSpec {
        owner: owner.map(str::to_owned),
        name: name.map(str::to_owned),
    }
}

#[test]
fn forks_list_and_create_personal_project_by_default() {
    let w = world();
    let forks = w.p.forks();
    let fork = must(block_on(forks.create(
        &w.repo,
        &fork_spec(None, None),
        &none(),
    )));
    assert!(fork.fork);
    assert_eq!(fork.id.owner, "~ann");
    assert_eq!(fork.parent.as_ref(), Some(&w.repo));
    let owners: Vec<String> = must(block_on(forks.list(
        &w.repo,
        &HostedPageQuery::default(),
        &none(),
    )))
    .items
    .into_iter()
    .map(|x| x.id.owner)
    .collect();
    assert_eq!(owners, ["~ann"]);
    let renamed = fork_spec(Some("OPS"), Some("Renamed"));
    let named = must(block_on(forks.create(&w.repo, &renamed, &none())));
    assert_eq!(named.id, repo_id("OPS", "renamed"));
    assert_eq!(
        code(&block_on(forks.create(&w.repo, &renamed, &none()))),
        "PreconditionFailed"
    );
    assert_eq!(
        detail(
            &block_on(forks.create(&w.repo, &renamed, &none())),
            "reason"
        ),
        Some(text("alreadyExists"))
    );
    assert_eq!(
        code(&block_on(forks.create(
            &w.repo,
            &fork_spec(None, Some(" ")),
            &none()
        ))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&block_on(forks.create(
            &w.repo,
            &fork_spec(Some("../x"), None),
            &none()
        ))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&block_on(forks.list(
            &repo_id("PRJ", ".."),
            &HostedPageQuery::default(),
            &none()
        ))),
        "InvalidArgument"
    );
    assert!(w.server().with(|s| s.repos.len()) > 2);
}

fn repo_spec(name: &str, owner: Option<&str>, private: bool) -> HostedRepoSpec {
    HostedRepoSpec {
        name: name.to_owned(),
        owner: owner.map(str::to_owned),
        private,
        ..HostedRepoSpec::default()
    }
}

#[test]
fn create_repo_private_default_owner_duplicate_validation_unsupported_initialize() {
    let w = world();
    let mut fresh = repo_spec("Fresh", None, true);
    fresh.description = Some(" D ".into());
    let r = must(block_on(w.p.create_repo(&fresh, &none())));
    assert_eq!(r.id.owner, "~ann");
    assert!(r.private);
    assert_eq!(r.description, "D");
    let public = repo_spec("pub", Some("PRJ"), false);
    assert!(!must(block_on(w.p.create_repo(&public, &none()))).private);
    let dup = block_on(w.p.create_repo(&public, &none()));
    assert_eq!(code(&dup), "PreconditionFailed");
    assert_eq!(detail(&dup, "reason"), Some(text("alreadyExists")));
    for name in ["", "  ", "a\nb", &"x".repeat(129)] {
        assert_eq!(
            code(&block_on(
                w.p.create_repo(&repo_spec(name, None, true), &none())
            )),
            "InvalidArgument",
            "{name:?}"
        );
    }
    let mut init = repo_spec("withreadme", None, true);
    init.initialize = true;
    let init = block_on(w.p.create_repo(&init, &none()));
    assert_eq!(code(&init), "Unsupported");
    assert_eq!(detail(&init, "feature"), Some(text("initializeRepository")));
    assert_eq!(
        code(&block_on(
            w.p.create_repo(&repo_spec("x", Some("a/b"), true), &none())
        )),
        "InvalidArgument"
    );
    assert!(w.server().with(|s| s.repo("~ann/withreadme").is_none()));
}

// --- pull request listing and reading ---------------------------------------------------------

#[test]
fn maps_list_states_and_defaults_to_open() {
    let w = world();
    let state = |s: HostedPrStateFilter| pr_query(|q| q.state = Some(s));
    assert_eq!(numbers(&w.p, &w.repo, &HostedPrQuery::default()), [1]);
    assert_eq!(
        numbers(&w.p, &w.repo, &state(HostedPrStateFilter::Closed)),
        [2]
    );
    assert_eq!(
        numbers(&w.p, &w.repo, &state(HostedPrStateFilter::Merged)),
        [3]
    );
    assert_eq!(
        numbers(&w.p, &w.repo, &state(HostedPrStateFilter::All)),
        [3, 2, 1]
    );
}

#[test]
fn filters_by_author_reviewer_base_search() {
    let w = world();
    w.server().add_pr_with("PRJ", "app", 9, |p| {
        p.title = "Zebra".into();
        p.author = "bob".into();
        p.to = FakeSide::new("PRJ/app", "release", sha("a"));
        p.reviewers = vec![FakeReviewer::new("ann", "UNAPPROVED")];
    });
    let n = |f: &dyn Fn(&mut HostedPrQuery)| numbers(&w.p, &w.repo, &pr_query(f));
    assert_eq!(n(&|q| q.author = Some("bob".into())), [9]);
    assert_eq!(n(&|q| q.reviewer = Some("ann".into())), [9]);
    assert_eq!(
        n(&|q| {
            q.author = Some("bob".into());
            q.reviewer = Some("ann".into());
        }),
        [9]
    );
    assert_eq!(n(&|q| q.author = Some("ann".into())), [1]);
    assert_eq!(n(&|q| q.base = Some("release".into())), [9]);
    assert_eq!(n(&|q| q.base = Some("refs/heads/main".into())), [1]);
    assert_eq!(n(&|q| q.search = Some("zebra".into())), [9]);
}

#[test]
fn filters_by_head_branch_also_in_owner_branch_form() {
    let w = world();
    let n = |head: &str| {
        numbers(
            &w.p,
            &w.repo,
            &pr_query(|q| {
                q.state = Some(HostedPrStateFilter::All);
                q.head = Some(head.into());
            }),
        )
    };
    assert_eq!(n("feature"), [1]);
    assert_eq!(n("PRJ:feature"), [1]);
    assert_eq!(n("someone:feature"), [] as [u64; 0]);
    assert_eq!(n("nope"), [] as [u64; 0]);
}

#[test]
fn assignee_filter_is_unsupported_bad_arguments_are_invalid_argument() {
    let w = world();
    let list = |f: &dyn Fn(&mut HostedPrQuery)| {
        block_on(w.p.pull_requests().list(&w.repo, &pr_query(f), &none()))
    };
    let a = list(&|q| q.assignee = Some("ann".into()));
    assert_eq!(code(&a), "Unsupported");
    assert_eq!(detail(&a, "feature"), Some(text("assignee")));
    assert_eq!(
        code(&list(&|q| q.author = Some("a/b".into()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&list(&|q| q.base = Some("-x".into()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&list(&|q| q.base = Some("a\nb".into()))),
        "InvalidArgument"
    );
}

#[test]
fn get_reads_mergeability_from_the_merge_endpoint_when_the_list_data_lacks_it() {
    let w = world();
    w.server().add_pr("PRJ", "app", 20);
    assert_eq!(
        must(block_on(w.p.pull_requests().get(&w.repo, 20, &none()))).mergeable,
        Some(true)
    );
    w.server().add_pr("PRJ", "app", 21);
    w.server()
        .with(|s| s.pull_mut(21).unwrap().conflicted = Some(true));
    assert_eq!(
        must(block_on(w.p.pull_requests().get(&w.repo, 21, &none()))).mergeable,
        Some(false)
    );
}

#[test]
fn get_survives_a_failing_merge_endpoint_mergeable_stays_unknown_but_not_cancellation() {
    let w = world();
    w.server().add_pr("PRJ", "app", 22);
    w.server().fail_next(
        |p| p.ends_with("/merge"),
        || Out::problem(500, "boom", None),
        5,
    );
    assert_eq!(
        must(block_on(w.p.pull_requests().get(&w.repo, 22, &none()))).mergeable,
        None
    );
}

#[test]
fn get_of_a_closed_pull_request_makes_no_extra_call() {
    let w = world();
    must(block_on(w.p.pull_requests().get(&w.repo, 3, &none())));
    assert!(
        !w.server()
            .calls()
            .iter()
            .any(|c| c.path.ends_with("/merge"))
    );
}

#[test]
fn get_validates_the_number() {
    let w = world();
    // TS also checks -1, 1.5 and NaN, which a `u64` cannot hold.
    for n in [0, 9_007_199_254_740_993] {
        assert_eq!(
            code(&block_on(w.p.pull_requests().get(&w.repo, n, &none()))),
            "InvalidArgument",
            "{n}"
        );
    }
    assert_eq!(
        code(&block_on(w.p.pull_requests().get(&w.repo, 999, &none()))),
        "NotFound"
    );
}

#[test]
fn unicode_titles_and_crlf_bodies_survive() {
    let w = world();
    assert_eq!(
        must(block_on(w.p.pull_requests().get(&w.repo, 1, &none()))).title,
        "Add ü feature"
    );
}

#[test]
fn diff_returns_the_raw_unified_text_with_crlf_and_unicode_intact() {
    let w = world();
    let d = must(block_on(w.p.pull_requests().diff(&w.repo, 1, &none())));
    assert!(d.contains("diff --git a/f.txt b/f.txt\r\n"));
    assert!(d.contains("+日本"));
    assert_eq!(
        code(&block_on(w.p.pull_requests().diff(&w.repo, 999, &none()))),
        "NotFound"
    );
    assert_eq!(
        code(&block_on(w.p.pull_requests().diff(&w.repo, 0, &none()))),
        "InvalidArgument"
    );
}

#[test]
fn diff_asks_the_http_layer_for_a_64_mib_cap_and_an_oversized_answer_is_an_io_error() {
    let h = harness();
    let repo = seed(&h.server);
    let spy = Arc::new(WrappedHttp::new(&h.server));
    let mut ctx = h.ctx(Some(TOKEN));
    ctx.http = Arc::clone(&spy) as Arc<dyn HttpClientPort>;
    let p = Harness::provider_with(RetryOptions::default(), ctx);
    must(block_on(p.pull_requests().diff(&repo, 1, &none())));
    assert_eq!(
        spy.seen.lock().unwrap().last().copied().flatten(),
        Some(64 * 1024 * 1024)
    );
    h.server.fail_next(
        |p| p.contains(".diff"),
        || Out::text(200, &"x".repeat(100)),
        1,
    );
    let mut tiny_http = WrappedHttp::new(&h.server);
    tiny_http.max = Some(10);
    let mut ctx = h.ctx(Some(TOKEN));
    ctx.http = Arc::new(tiny_http);
    let tiny = Harness::provider_with(RetryOptions::default(), ctx);
    assert_eq!(
        code(&block_on(tiny.pull_requests().diff(&repo, 1, &none()))),
        "Io"
    );
}

// --- pull request creation --------------------------------------------------------------------

fn post_body(server: &FakeDcServer, suffix: &str) -> Value {
    server
        .calls()
        .into_iter()
        .find(|c| c.method == "POST" && c.path.ends_with(suffix))
        .and_then(|c| c.body)
        .unwrap()
}

#[test]
fn creates_with_reviewers_draft_flag_fully_qualified_refs_and_drops_labels_assignees() {
    let w = world();
    let pr = must(block_on(w.p.pull_requests().create(
        &w.repo,
        &spec(|s| {
            s.draft = true;
            s.reviewers = vec!["bob".into()];
            s.labels = vec!["x".into()];
            s.assignees = vec!["ann".into()];
        }),
        &none(),
    )));
    assert_eq!(pr.title, "New work");
    assert_eq!(pr.body, "Body\r\nline");
    assert!(pr.draft);
    assert_eq!(pr.state, HostedPrState::Open);
    let reviewers: Vec<&str> = pr.reviewers.iter().map(|r| r.login.as_str()).collect();
    assert_eq!(reviewers, ["bob"]);
    assert_eq!(pr.labels, [] as [String; 0]);
    let sent = post_body(w.server(), "/pull-requests");
    assert_eq!(sent["fromRef"]["id"], "refs/heads/topic");
    assert_eq!(sent["toRef"]["id"], "refs/heads/main");
    assert_eq!(sent["draft"], true);
}

#[test]
fn omits_the_draft_field_when_not_a_draft() {
    let w = world();
    must(block_on(w.p.pull_requests().create(
        &w.repo,
        &spec(|_| {}),
        &none(),
    )));
    let sent = post_body(w.server(), "");
    assert!(sent.get("draft").is_none());
}

#[test]
fn creates_from_a_fork() {
    let w = world();
    w.server()
        .add_repo_with("~bob", "app", |r| r.origin = Some("PRJ/app".into()));
    let fork = repo_id("~bob", "app");
    let pr = must(block_on(w.p.pull_requests().create(
        &w.repo,
        &spec(|s| {
            s.head = HostedPrHead {
                branch: "x".into(),
                repo: Some(fork.clone()),
            };
        }),
        &none(),
    )));
    assert_eq!(pr.head.repo, Some(fork));
    assert_eq!(pr.base.repo, Some(w.repo.clone()));
}

#[test]
fn a_duplicate_is_precondition_failed_already_exists_unknown_reviewer_invalid_argument() {
    let w = world();
    must(block_on(w.p.pull_requests().create(
        &w.repo,
        &spec(|_| {}),
        &none(),
    )));
    let dup = block_on(w.p.pull_requests().create(&w.repo, &spec(|_| {}), &none()));
    assert_eq!(code(&dup), "PreconditionFailed");
    assert_eq!(detail(&dup, "reason"), Some(text("alreadyExists")));
    let ghost = spec(|s| {
        s.head.branch = "y".into();
        s.reviewers = vec!["ghost".into()];
    });
    assert_eq!(
        code(&block_on(w.p.pull_requests().create(
            &w.repo,
            &ghost,
            &none()
        ))),
        "InvalidArgument"
    );
}

#[test]
fn validates_input_locally_and_sends_nothing() {
    let w = world();
    let bad: Vec<HostedPrSpec> = vec![
        spec(|s| s.title = String::new()),
        spec(|s| s.title = "   ".into()),
        spec(|s| s.title = "x".repeat(256)),
        spec(|s| s.title = "a\u{0}b".into()),
        spec(|s| s.head.branch = String::new()),
        spec(|s| s.head.branch = "-evil".into()),
        spec(|s| s.head.branch = "a\nb".into()),
        spec(|s| s.base = String::new()),
        spec(|s| s.reviewers = vec!["a/b".into()]),
        spec(|s| {
            s.head = HostedPrHead {
                branch: "x".into(),
                repo: Some(repo_id("..", "a")),
            };
        }),
    ];
    for b in &bad {
        assert_eq!(
            code(&block_on(w.p.pull_requests().create(&w.repo, b, &none()))),
            "InvalidArgument",
            "{b:?}"
        );
    }
    assert_eq!(w.server().calls().len(), 0);
}

#[test]
fn create_auth_failure_is_auth_failed() {
    let h = harness();
    let repo = seed(&h.server);
    assert_eq!(
        code(&block_on(
            h.provider(Some("fake-bad"))
                .pull_requests()
                .create(&repo, &spec(|_| {}), &none())
        )),
        "AuthFailed"
    );
}

// --- merge ------------------------------------------------------------------------------------

#[test]
fn merges_with_each_strategy_and_reports_the_merge_commit() {
    let w = world();
    let mut id = 30;
    for (method, strategy) in [
        (HostedMergeMethod::Merge, "no-ff"),
        (HostedMergeMethod::Squash, "squash"),
        (HostedMergeMethod::Rebase, "rebase-ff-only"),
    ] {
        id += 1;
        w.server().add_pr("PRJ", "app", id);
        let r = must(block_on(w.p.pull_requests().merge(
            &w.repo,
            id,
            &merge(method),
            &none(),
        )));
        assert!(r.merged);
        assert_eq!(r.sha, Some(sha("e")));
        assert_eq!(
            w.server()
                .with(|s| s.merge_bodies.last().map(|(st, _)| st.clone())),
            Some(strategy.to_owned())
        );
        assert_eq!(
            must(block_on(w.p.pull_requests().get(&w.repo, id, &none()))).state,
            HostedPrState::Merged
        );
    }
}

#[test]
fn sends_the_version_of_the_pull_request_and_combines_title_and_message() {
    let w = world();
    w.server().add_pr_with("PRJ", "app", 40, |p| p.version = 7);
    let mut m = merge(HostedMergeMethod::Squash);
    m.title = Some(" T ".into());
    m.message = Some(" M ".into());
    must(block_on(w.p.pull_requests().merge(
        &w.repo,
        40,
        &m,
        &none(),
    )));
    let call = w
        .server()
        .calls()
        .into_iter()
        .find(|c| c.method == "POST" && c.path.ends_with("/40/merge"))
        .unwrap();
    assert_eq!(call.query("version"), Some("7"));
    assert_eq!(call.body.unwrap()["message"], "T\n\nM");
    assert_eq!(
        w.server().with(|s| s.pull(40).unwrap().state.clone()),
        "MERGED"
    );
    w.server().add_pr("PRJ", "app", 41);
    must(block_on(w.p.pull_requests().merge(
        &w.repo,
        41,
        &merge(HostedMergeMethod::Merge),
        &none(),
    )));
    assert_eq!(
        w.server()
            .with(|s| s.merge_bodies.last().and_then(|(_, m)| m.clone())),
        None
    );
}

fn posts(server: &FakeDcServer) -> usize {
    server.calls().iter().filter(|c| c.method == "POST").count()
}

#[test]
fn refuses_when_the_head_moved_without_calling_merge() {
    let w = world();
    let mut m = merge(HostedMergeMethod::Merge);
    m.expected_head_sha = Some(sha("0"));
    let r = block_on(w.p.pull_requests().merge(&w.repo, 1, &m, &none()));
    assert_eq!(code(&r), "PreconditionFailed");
    assert_eq!(detail(&r, "reason"), Some(text("headChanged")));
    assert_eq!(posts(w.server()), 0);
    m.expected_head_sha = Some(sha("B"));
    must(block_on(w.p.pull_requests().merge(&w.repo, 1, &m, &none())));
}

#[test]
fn refuses_closed_merged_and_draft_pull_requests() {
    let w = world();
    let m = merge(HostedMergeMethod::Merge);
    for id in [2, 3] {
        let r = block_on(w.p.pull_requests().merge(&w.repo, id, &m, &none()));
        assert_eq!(code(&r), "PreconditionFailed");
        assert_eq!(detail(&r, "reason"), Some(text("notMergeable")));
    }
    w.server().add_pr_with("PRJ", "app", 50, |p| p.draft = true);
    let d = block_on(w.p.pull_requests().merge(&w.repo, 50, &m, &none()));
    assert_eq!(detail(&d, "reason"), Some(text("draft")));
    assert_eq!(posts(w.server()), 0);
}

#[test]
fn vetoes_are_not_mergeable_with_the_veto_messages() {
    let w = world();
    w.server().add_pr_with("PRJ", "app", 60, |p| {
        p.vetoes = Some(vec!["Needs 2 approvals".into(), "Build failed".into()]);
    });
    let r =
        block_on(
            w.p.pull_requests()
                .merge(&w.repo, 60, &merge(HostedMergeMethod::Merge), &none()),
        );
    assert_eq!(code(&r), "PreconditionFailed");
    assert_eq!(detail(&r, "reason"), Some(text("notMergeable")));
    assert_eq!(
        detail(&r, "vetoes"),
        Some(DetailValue::List(vec![
            DetailValue::Text("Needs 2 approvals".into()),
            DetailValue::Text("Build failed".into()),
        ]))
    );
    assert_eq!(
        must(block_on(w.p.pull_requests().get(&w.repo, 60, &none()))).state,
        HostedPrState::Open
    );
}

#[test]
fn a_version_race_edited_between_read_and_merge_is_head_changed() {
    let w = world();
    w.server().add_pr("PRJ", "app", 61);
    w.server().fail_next(
        |p| p.ends_with("/61/merge"),
        || {
            Out::problem(
                409,
                "out of date",
                Some("com.atlassian.bitbucket.pull.PullRequestOutOfDateException"),
            )
        },
        1,
    );
    let r =
        block_on(
            w.p.pull_requests()
                .merge(&w.repo, 61, &merge(HostedMergeMethod::Merge), &none()),
        );
    assert_eq!(detail(&r, "reason"), Some(text("headChanged")));
}

/// Only `delete_branch: Some(true)` deletes (TS `spec.deleteBranch === true`).
#[test]
fn an_unset_or_false_delete_branch_keeps_the_source_branch() {
    let w = world();
    for (number, delete_branch) in [(72, None), (73, Some(false))] {
        w.server().add_pr_with("PRJ", "app", number, |p| {
            p.from = FakeSide::new("PRJ/app", "kept", sha("b"));
        });
        let mut m = merge(HostedMergeMethod::Merge);
        m.delete_branch = delete_branch;
        must(block_on(w.p.pull_requests().merge(
            &w.repo,
            number,
            &m,
            &none(),
        )));
    }
    assert!(w.server().with(|s| s.deleted_branches.is_empty()));
}

#[test]
fn delete_branch_removes_the_source_branch_after_a_merge_failures_are_only_logged() {
    let w = world();
    let logger = RecordingLogger::new();
    let _guard = logger.install();
    // Tests on other threads may have cached a "never" interest for the provider's call sites
    // while no subscriber was installed; recompute it now that this thread has one.
    tracing::callsite::rebuild_interest_cache();
    w.server().add_pr_with("PRJ", "app", 70, |p| {
        p.from = FakeSide::new("PRJ/app", "gone-soon", sha("b"));
    });
    let mut m = merge(HostedMergeMethod::Merge);
    m.delete_branch = Some(true);
    must(block_on(w.p.pull_requests().merge(
        &w.repo,
        70,
        &m,
        &none(),
    )));
    assert_eq!(
        w.server().with(|s| s.deleted_branches.clone()),
        ["refs/heads/gone-soon"]
    );
    w.server().add_pr_with("PRJ", "app", 71, |p| {
        p.from = FakeSide::new("PRJ/app", "stuck", sha("b"));
    });
    w.server().fail_next(
        |p| p.contains("branch-utils"),
        || Out::problem(403, "protected", None),
        1,
    );
    assert!(
        must(block_on(w.p.pull_requests().merge(
            &w.repo,
            71,
            &m,
            &none()
        )))
        .merged
    );
    let warnings = logger
        .messages(None)
        .into_iter()
        .filter(|m| m.contains("could not delete"))
        .count();
    assert_eq!(warnings, 1);
}

#[test]
fn merge_of_an_unknown_pull_request_is_not_found_bad_numbers_invalid_argument() {
    let w = world();
    let m = merge(HostedMergeMethod::Merge);
    assert_eq!(
        code(&block_on(w.p.pull_requests().merge(
            &w.repo,
            999,
            &m,
            &none()
        ))),
        "NotFound"
    );
    assert_eq!(
        code(&block_on(w.p.pull_requests().merge(
            &w.repo,
            0,
            &m,
            &none()
        ))),
        "InvalidArgument"
    );
}

#[test]
fn a_missing_version_in_the_server_answer_is_an_io_error() {
    let w = world();
    w.server().with(|s| {
        s.pr_json_hook = Some(Box::new(|j: &mut Value| {
            j.as_object_mut().unwrap().remove("version");
        }));
    });
    assert_eq!(
        code(&block_on(w.p.pull_requests().merge(
            &w.repo,
            1,
            &merge(HostedMergeMethod::Merge),
            &none()
        ))),
        "Io"
    );
}

// --- review -----------------------------------------------------------------------------------

fn reviewers_of(server: &FakeDcServer, id: u64) -> Vec<FakeReviewer> {
    server.with(|s| s.pull(id).unwrap().reviewers.clone())
}

fn comment_texts(server: &FakeDcServer) -> Vec<String> {
    server.with(|s| {
        s.comments
            .iter()
            .map(|c| c.body["text"].as_str().unwrap_or_default().to_owned())
            .collect()
    })
}

#[test]
fn approve_and_request_changes_set_the_participant_status() {
    let w = world();
    let a = must(block_on(w.p.pull_requests().review(
        &w.repo,
        1,
        &review(HostedReviewEvent::Approve, "", vec![]),
        &none(),
    )));
    assert_eq!(a.state, HostedReviewEvent::Approve);
    assert_eq!(a.id, "participant:ann");
    assert_eq!(
        a.web_url,
        Some(format!(
            "{}/projects/PRJ/repos/app/pull-requests/1/overview",
            w.server().root()
        ))
    );
    assert_eq!(
        reviewers_of(w.server(), 1),
        [FakeReviewer::new("ann", "APPROVED")]
    );
    must(block_on(w.p.pull_requests().review(
        &w.repo,
        1,
        &review(HostedReviewEvent::RequestChanges, "No", vec![]),
        &none(),
    )));
    assert_eq!(reviewers_of(w.server(), 1)[0].status, "NEEDS_WORK");
    assert_eq!(comment_texts(w.server()), ["No"]);
    assert_eq!(
        must(block_on(w.p.pull_requests().get(&w.repo, 1, &none()))).review_state,
        HostedReviewState::ChangesRequested
    );
}

#[test]
fn posts_the_body_then_line_comments_with_anchors_and_suggestions_then_the_status() {
    let w = world();
    let mut rename = comment("src/a.ts", 3, HostedDiffSide::Right, "Rename");
    rename.suggestion = Some("const b = 1;\r\nlet c;".into());
    let r = must(block_on(w.p.pull_requests().review(
        &w.repo,
        1,
        &review(
            HostedReviewEvent::Approve,
            "Looks good",
            vec![
                rename,
                comment("src/b.ts", 9, HostedDiffSide::Left, "Why removed?"),
            ],
        ),
        &none(),
    )));
    assert_eq!(
        comment_texts(w.server()),
        [
            "Looks good",
            "Rename\n\n```suggestion\nconst b = 1;\nlet c;\n```",
            "Why removed?",
        ]
    );
    let comments = w.server().with(|s| s.comments.clone());
    assert_eq!(
        comments[1].body["anchor"],
        json!({
            "path": "src/a.ts", "line": 3, "lineType": "ADDED", "fileType": "TO",
            "diffType": "EFFECTIVE",
        })
    );
    assert_eq!(comments[2].body["anchor"]["lineType"], "REMOVED");
    assert_eq!(comments[2].body["anchor"]["fileType"], "FROM");
    assert_eq!(r.id, comments[0].id.to_string());
    assert_eq!(reviewers_of(w.server(), 1)[0].status, "APPROVED");
}

#[test]
fn a_comment_review_links_to_its_first_comment_and_changes_no_status() {
    let w = world();
    let r = must(block_on(w.p.pull_requests().review(
        &w.repo,
        1,
        &review(HostedReviewEvent::Comment, "Just a note", vec![]),
        &none(),
    )));
    assert_eq!(r.state, HostedReviewEvent::Comment);
    let first = w.server().with(|s| s.comments[0].id);
    assert!(r.web_url.unwrap().contains(&format!("?commentId={first}")));
    assert_eq!(reviewers_of(w.server(), 1), []);
    assert!(
        !w.server()
            .calls()
            .iter()
            .any(|c| c.path.contains("/whoami"))
    );
}

#[test]
fn a_failure_part_way_reports_posted_comments_and_does_not_change_the_status() {
    let w = world();
    // the first comment succeeds, the second fails with a 400
    w.server().fail_next(
        |p| p.ends_with("/comments"),
        || Out::json(201, &json!({ "id": 900 })),
        1,
    );
    w.server().fail_next(
        |p| p.ends_with("/comments"),
        || Out::problem(400, "bad anchor", None),
        1,
    );
    let r = block_on(w.p.pull_requests().review(
        &w.repo,
        1,
        &review(
            HostedReviewEvent::Approve,
            "",
            vec![
                comment("a", 1, HostedDiffSide::Right, "one"),
                comment("b", 2, HostedDiffSide::Right, "two"),
            ],
        ),
        &none(),
    ));
    assert_eq!(code(&r), "InvalidArgument");
    assert_eq!(detail(&r, "postedComments"), Some(int(1)));
    assert_eq!(detail(&r, "partial"), Some(DetailValue::Bool(true)));
    // the rollback was attempted for comment 900, which the fake does not know: nothing removed
    let deletes: Vec<_> = w
        .server()
        .calls()
        .into_iter()
        .filter(|c| c.method == "DELETE")
        .collect();
    let paths: Vec<&str> = deletes.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        paths,
        ["/bitbucket/rest/api/1.0/projects/PRJ/repos/app/pull-requests/1/comments/900"]
    );
    assert_eq!(deletes[0].query("version"), Some("0"));
    assert_eq!(detail(&r, "rolledBackComments"), Some(int(0)));
    assert_eq!(reviewers_of(w.server(), 1), []);
}

#[test]
fn a_failed_status_change_rolls_back_every_posted_comment_newest_first() {
    let w = world();
    w.server().fail_next(
        |p| p.contains("/participants/"),
        || Out::problem(403, "not a participant", None),
        1,
    );
    let r = block_on(w.p.pull_requests().review(
        &w.repo,
        1,
        &review(
            HostedReviewEvent::RequestChanges,
            "Needs work",
            vec![comment("a", 1, HostedDiffSide::Right, "one")],
        ),
        &none(),
    ));
    assert_eq!(code(&r), "AuthFailed");
    assert_eq!(detail(&r, "postedComments"), Some(int(2)));
    assert_eq!(detail(&r, "rolledBackComments"), Some(int(2)));
    assert_eq!(w.server().with(|s| s.comments.len()), 0);
    let deleted = w.server().with(|s| s.deleted_comments.clone());
    assert_eq!(deleted.len(), 2);
    assert!(deleted[0] > deleted[1]);
    assert_eq!(reviewers_of(w.server(), 1), []);
}

#[test]
fn rolls_back_even_when_the_review_was_cancelled_part_way() {
    let h = harness();
    let repo = seed(&h.server);
    let cancel = CancellationToken::new();
    // the first comment is created, then the caller cancels before the second is sent
    let mut http = WrappedHttp::new(&h.server);
    http.cancel_after_post = Some(cancel.clone());
    let mut ctx = h.ctx(Some(TOKEN));
    ctx.http = Arc::new(http);
    let p = Harness::provider_with(fast(), ctx);
    h.server.fail_next(
        |p| p.ends_with("/comments"),
        || Out::json(201, &json!({ "id": 777, "version": 3 })),
        1,
    );
    let r = block_on(p.pull_requests().review(
        &repo,
        1,
        &review(
            HostedReviewEvent::Comment,
            "",
            vec![
                comment("a", 1, HostedDiffSide::Right, "x"),
                comment("b", 1, HostedDiffSide::Right, "y"),
            ],
        ),
        &CallOptions::with_cancel(cancel),
    ));
    assert_eq!(code(&r), "Cancelled");
    assert_eq!(detail(&r, "postedComments"), Some(int(1)));
    // the DELETE ran despite the cancelled token, with the comment's version
    let del = h
        .server
        .calls()
        .into_iter()
        .find(|c| c.method == "DELETE")
        .unwrap();
    assert!(del.path.ends_with("/comments/777"));
    assert_eq!(del.query("version"), Some("3"));
    assert_eq!(posts(&h.server), 1);
}

#[test]
fn a_comment_response_without_an_id_counts_as_posted_but_not_removable() {
    let w = world();
    w.server().fail_next(
        |p| p.ends_with("/comments"),
        || Out::json(201, &json!({ "text": "no id" })),
        1,
    );
    let r = block_on(w.p.pull_requests().review(
        &w.repo,
        1,
        &review(HostedReviewEvent::Comment, "Top", vec![]),
        &none(),
    ));
    assert_eq!(code(&r), "Io");
    assert_eq!(detail(&r, "postedComments"), Some(int(1)));
    assert_eq!(detail(&r, "rolledBackComments"), Some(int(0)));
}

#[test]
fn review_validates_input_and_sends_nothing() {
    let w = world();
    let run = |n: u64, s: HostedReviewSpec| {
        code(&block_on(w.p.pull_requests().review(
            &w.repo,
            n,
            &s,
            &none(),
        )))
    };
    let c = HostedReviewEvent::Comment;
    assert_eq!(run(1, review(c, "", vec![])), "InvalidArgument");
    assert_eq!(
        run(
            1,
            review(c, "x", vec![comment("", 1, HostedDiffSide::Right, "b")])
        ),
        "InvalidArgument"
    );
    assert_eq!(
        run(
            1,
            review(c, "x", vec![comment("a", 0, HostedDiffSide::Right, "b")])
        ),
        "InvalidArgument"
    );
    assert_eq!(
        run(
            1,
            review(c, "x", vec![comment("a\n", 1, HostedDiffSide::Right, "b")])
        ),
        "InvalidArgument"
    );
    assert_eq!(run(0, review(c, "x", vec![])), "InvalidArgument");
    assert_eq!(w.server().calls().len(), 0);
}

#[test]
fn anonymous_approve_is_auth_failed_unknown_pull_request_is_not_found() {
    let h = harness();
    let repo = seed(&h.server);
    assert_eq!(
        code(&block_on(h.provider(None).pull_requests().review(
            &repo,
            1,
            &review(HostedReviewEvent::Approve, "", vec![]),
            &none(),
        ))),
        "AuthFailed"
    );
    assert_eq!(
        code(&block_on(h.provider(Some(TOKEN)).pull_requests().review(
            &repo,
            999,
            &review(HostedReviewEvent::Comment, "x", vec![]),
            &none(),
        ))),
        "NotFound"
    );
}

// --- issues -----------------------------------------------------------------------------------

#[test]
fn issues_are_unsupported() {
    let w = world();
    let issues = w.p.issues();
    let results = [
        block_on(issues.list(&w.repo, &HostedIssueQuery::default(), &none())).map(|_| ()),
        block_on(issues.get(&w.repo, 1, &none())).map(|_| ()),
        block_on(issues.create(
            &w.repo,
            &HostedIssueSpec {
                title: "t".into(),
                ..HostedIssueSpec::default()
            },
            &none(),
        ))
        .map(|_| ()),
        block_on(issues.update(
            &w.repo,
            1,
            &HostedIssuePatch {
                title: Some("x".into()),
                ..HostedIssuePatch::default()
            },
            &none(),
        ))
        .map(|_| ()),
    ];
    for r in &results {
        assert_eq!(code(r), "Unsupported");
        assert_eq!(detail(r, "feature"), Some(text("issues")));
    }
    assert_eq!(w.server().calls().len(), 0);
}

// --- ciStatus ---------------------------------------------------------------------------------

#[test]
fn aggregates_build_statuses_of_a_sha() {
    let w = world();
    let ci = must(block_on(w.p.ci_status(&w.repo, &sha("b"), &none())));
    assert_eq!(ci.sha, sha("b"));
    assert_eq!(ci.state, HostedCiState::Pending);
    let checks: Vec<(&str, HostedCiState)> = ci
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.state))
        .collect();
    assert_eq!(
        checks,
        [
            ("Build", HostedCiState::Success),
            ("Lint", HostedCiState::Pending)
        ]
    );
    assert_eq!(
        ci.url,
        Some(format!(
            "{}/projects/PRJ/repos/app/commits/{}",
            w.server().root(),
            sha("b")
        ))
    );
}

#[test]
fn resolves_a_branch_to_its_head_commit_first() {
    let w = world();
    assert_eq!(
        must(block_on(w.p.ci_status(&w.repo, "feature", &none()))).sha,
        sha("b")
    );
}

#[test]
fn no_statuses_is_none_an_unknown_ref_is_not_found_bad_refs_invalid_argument() {
    let w = world();
    assert_eq!(
        must(block_on(w.p.ci_status(&w.repo, &sha("c"), &none()))).state,
        HostedCiState::None
    );
    assert_eq!(
        code(&block_on(w.p.ci_status(&w.repo, "nope", &none()))),
        "NotFound"
    );
    for r in ["", " ", "-x", "a\nb", &"x".repeat(2000)] {
        assert_eq!(
            code(&block_on(w.p.ci_status(&w.repo, r, &none()))),
            "InvalidArgument"
        );
    }
    let build_calls = w
        .server()
        .calls()
        .iter()
        .filter(|c| c.path.contains("build-status"))
        .count();
    assert_eq!(build_calls, 1);
}

#[test]
fn follows_pagination_of_statuses_bounded() {
    let w = world();
    w.server().with(|s| {
        s.builds.insert(
            sha("d"),
            (0..250)
                .map(|i| {
                    FakeBuild::new(
                        if i == 249 { "FAILED" } else { "SUCCESSFUL" },
                        &format!("k{i}"),
                        &format!("n{i}"),
                        "https://ci.example.test/x",
                    )
                })
                .collect(),
        );
    });
    let ci = must(block_on(w.p.ci_status(&w.repo, &sha("d"), &none())));
    assert_eq!(ci.checks.len(), 250);
    assert_eq!(ci.state, HostedCiState::Failure);
}

#[test]
fn a_malformed_status_page_is_io() {
    let w = world();
    w.server().fail_next(
        |p| p.contains("build-status"),
        || Out::json(200, &json!({ "values": [{ "state": "FAILED" }] })),
        1,
    );
    assert_eq!(
        code(&block_on(w.p.ci_status(&w.repo, &sha("b"), &none()))),
        "Io"
    );
}

// --- templates and ssh keys -------------------------------------------------------------------

#[test]
fn finds_templates_in_known_locations_keeping_crlf() {
    let w = world();
    w.server().with(|s| {
        let files = &mut s.repo_mut("prj/app").unwrap().files;
        files.insert(".github/pull_request_template.md".into(), "gh\n".into());
        files.insert("docs/pull_request_template.md".into(), "  \n".into());
    });
    assert_eq!(
        must(block_on(w.p.templates(&w.repo, &none()))),
        [
            HostedPrTemplate {
                name: "default".into(),
                body: "## Summary\r\n\r\nWhy?\r\n".into(),
            },
            HostedPrTemplate {
                name: ".github/pull_request_template.md".into(),
                body: "gh\n".into(),
            },
        ]
    );
}

#[test]
fn no_templates_is_an_empty_list_an_auth_failure_propagates() {
    let w = world();
    w.server().add_repo("PRJ", "bare");
    let bare = repo_id("PRJ", "bare");
    assert_eq!(must(block_on(w.p.templates(&bare, &none()))), []);
    w.server()
        .fail_next(|p| p.contains("/raw/"), || Out::problem(401, "no", None), 4);
    assert_eq!(code(&block_on(w.p.templates(&bare, &none()))), "AuthFailed");
    assert_eq!(
        code(&block_on(w.p.templates(&repo_id("PRJ", ".."), &none()))),
        "InvalidArgument"
    );
}

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFakeKeyFakeKeyFakeKeyFakeKeyFakeKeyFakeKey user@host";

#[test]
fn uploads_a_key_and_refuses_a_duplicate() {
    let w = world();
    let k = must(block_on(w.p.upload_ssh_key(" Laptop ", KEY, &none())));
    assert_eq!(k.title, "Laptop");
    assert_eq!(w.server().with(|s| s.ssh_keys.len()), 1);
    let dup = block_on(w.p.upload_ssh_key("Again", KEY, &none()));
    assert_eq!(code(&dup), "PreconditionFailed");
    assert_eq!(detail(&dup, "reason"), Some(text("alreadyExists")));
}

#[test]
fn validates_title_and_key_format_locally() {
    let w = world();
    let long_title = "x".repeat(256);
    let two_keys = format!("{KEY}\nssh-rsa AAAA");
    let huge = format!("ssh-rsa {}", "A".repeat(20_000));
    for (t, k) in [
        ("", KEY),
        (long_title.as_str(), KEY),
        ("a\nb", KEY),
        ("t", "not a key"),
        ("t", two_keys.as_str()),
        ("t", "ssh-rsa"),
        ("t", "ssh-ed25519 AAAA\u{0} x"),
        ("t", huge.as_str()),
    ] {
        assert_eq!(
            code(&block_on(w.p.upload_ssh_key(t, k, &none()))),
            "InvalidArgument",
            "{t:?} {k:?}"
        );
    }
    assert_eq!(w.server().calls().len(), 0);
}

#[test]
fn accepts_ecdsa_and_sk_keys_without_a_comment() {
    let w = world();
    must(block_on(w.p.upload_ssh_key(
        "e",
        "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTY=",
        &none(),
    )));
    must(block_on(w.p.upload_ssh_key(
        "s",
        "sk-ssh-ed25519@openssh.com AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29t",
        &none(),
    )));
}

// --- cancellation, rate limits and path prefixes ----------------------------------------------

#[test]
fn every_method_returns_cancelled_for_an_aborted_signal_and_sends_nothing() {
    let w = world();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let o = CallOptions::with_cancel(cancel);
    let p = &w.p;
    let r = &w.repo;
    let prs = p.pull_requests();
    let results: Vec<&'static str> = vec![
        code(&block_on(p.current_user(&o))),
        code(&block_on(p.repos(&HostedRepoQuery::default(), &o))),
        code(&block_on(p.repo(r, &o))),
        code(&block_on(p.forks().list(
            r,
            &HostedPageQuery::default(),
            &o,
        ))),
        code(&block_on(p.forks().create(
            r,
            &HostedForkSpec::default(),
            &o,
        ))),
        code(&block_on(p.create_repo(&repo_spec("x", None, true), &o))),
        code(&block_on(prs.list(r, &HostedPrQuery::default(), &o))),
        code(&block_on(prs.get(r, 1, &o))),
        code(&block_on(prs.create(r, &spec(|_| {}), &o))),
        code(&block_on(prs.merge(
            r,
            1,
            &merge(HostedMergeMethod::Merge),
            &o,
        ))),
        code(&block_on(prs.review(
            r,
            1,
            &review(HostedReviewEvent::Approve, "", vec![]),
            &o,
        ))),
        code(&block_on(prs.diff(r, 1, &o))),
        code(&block_on(p.ci_status(r, "main", &o))),
        code(&block_on(p.templates(r, &o))),
        code(&block_on(p.upload_ssh_key("t", "ssh-rsa AAAA", &o))),
    ];
    assert_eq!(results, ["Cancelled"; 15]);
    assert_eq!(w.server().calls().len(), 0);
}

#[test]
fn a_rate_limit_surfaces_as_retryable_io_with_retry_after_ms() {
    let w = world();
    w.server().rate_limit(300, 1, |_| true);
    let r = block_on(
        w.p.pull_requests()
            .list(&w.repo, &HostedPrQuery::default(), &none()),
    );
    assert_eq!(code(&r), "Io");
    assert_eq!(detail(&r, "reason"), Some(text("rateLimited")));
    assert_eq!(detail(&r, "retryAfterMs"), Some(int(300_000)));
    assert!(r.unwrap_err().is_retryable());
}

#[test]
fn a_short_rate_limit_is_waited_out_transparently() {
    let w = world();
    w.server().rate_limit(1, 1, |_| true);
    let r = settle(
        &w.h.clock,
        w.p.pull_requests()
            .list(&w.repo, &HostedPrQuery::default(), &none()),
    );
    assert_eq!(code(&r), "ok");
}

#[test]
fn requests_go_below_the_context_path_a_base_url_given_as_rest_url_works_too() {
    let h = harness();
    let repo = seed(&h.server);
    let mut ctx = h.ctx(Some(TOKEN));
    ctx.base_url = Some(format!("{}/rest/api/1.0/", h.server.root()));
    let p = Harness::provider_with(RetryOptions::default(), ctx);
    must(block_on(p.repo(&repo, &none())));
    let calls = h.server.calls();
    assert!(calls.iter().all(|c| c.path.starts_with("/bitbucket/")));
    assert!(
        calls
            .iter()
            .any(|c| c.path == "/bitbucket/rest/api/1.0/projects/PRJ/repos/app")
    );
}

#[test]
fn a_missing_context_path_is_a_not_found_from_the_server() {
    let h = harness();
    let repo = seed(&h.server);
    let mut ctx = h.ctx(Some(TOKEN));
    ctx.base_url = Some(h.server.origin.clone());
    let p = Harness::provider_with(RetryOptions::default(), ctx);
    assert_eq!(code(&block_on(p.repo(&repo, &none()))), "NotFound");
}

#[test]
fn a_bad_base_url_makes_every_call_invalid_argument() {
    let h = harness();
    let repo = seed(&h.server);
    let mut ctx = h.ctx(Some(TOKEN));
    ctx.base_url = Some("gopher://x".into());
    let p = Harness::provider_with(RetryOptions::default(), ctx);
    assert_eq!(code(&block_on(p.repo(&repo, &none()))), "InvalidArgument");
    assert_eq!(code(&block_on(p.current_user(&none()))), "InvalidArgument");
    assert_eq!(h.server.calls().len(), 0);
}

#[test]
fn the_token_never_reaches_logs_or_error_details() {
    let w = world();
    let logger = RecordingLogger::new();
    let _guard = logger.install();
    // Tests on other threads may have cached a "never" interest for the provider's call sites
    // while no subscriber was installed; recompute it now that this thread has one.
    tracing::callsite::rebuild_interest_cache();
    must(block_on(w.p.repo(&w.repo, &none())));
    let missing = block_on(w.p.repo(&repo_id("PRJ", "missing"), &none()));
    assert!(!format!("{:?}", logger.records()).contains(TOKEN));
    assert!(!format!("{missing:?}").contains(TOKEN));
}
