//! `HostingProviderPort` contract suite: the behaviour every hosting adapter (M-34..M-39) shows,
//! against recorded fixtures, a simulator or a fake. Port of
//! `packages/application/src/integrations/hosting-provider.contract.ts` and of its vendored
//! copies in `packages/adapter-hosting-*/src/hosting-provider.contract.ts`, which differ only
//! in import paths except for Bitbucket Data Center's (`issues: 'none'`, kept here as
//! [`IssueSupport::None`]).
//!
//! The subject names data that exists in its fixtures (a repository with an open pull request
//! and an open issue); mutating cases run only when `mutable` is set. Bind it with
//! [`hosting_provider_contract!`](crate::hosting_provider_contract); the factory builds a fresh
//! subject per case (TS `dispose` is the subject's `Drop`).

use std::sync::Arc;

use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Result};
use gitaverse_ports::{
    HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedIssueState, HostedIssueStateFilter,
    HostedMergeMethod, HostedMergeSpec, HostedPageQuery, HostedPrHead, HostedPrQuery, HostedPrSpec,
    HostedPrState, HostedPrStateFilter, HostedRepoId, HostingProviderPort,
};

/// The cases, in TypeScript order.
pub const CASES: [&str; 16] = [
    "has_an_id_and_matches_its_own_host",
    "current_user_returns_the_authenticated_login",
    "a_refused_token_is_auth_failed_anonymous_current_user_is_auth_failed",
    "repo_maps_the_repository_a_missing_one_is_not_found",
    "lists_open_pull_requests_including_the_known_one_all_open",
    "paginates_with_an_opaque_cursor_pages_do_not_overlap",
    "gets_a_pull_request_with_both_sides_a_missing_number_is_not_found",
    "returns_the_unified_diff_of_a_pull_request",
    "lists_and_gets_issues",
    "reports_ci_status_with_a_known_state",
    "lists_pr_templates_possibly_none",
    "a_cancelled_token_is_cancelled",
    "rate_limits_are_retryable_io_with_reason_and_retry_after_ms",
    "creates_a_pull_request_and_refuses_a_duplicate_mutable",
    "merges_with_a_head_guard_mutable",
    "creates_and_updates_an_issue_mutable",
];

/// Whether the provider has an issue tracker (TS Bitbucket DC `issues?: 'supported' | 'none'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IssueSupport {
    /// Issues work (TS: absent or `'supported'`).
    #[default]
    Supported,
    /// No issue tracker: every `issues()` call must be `Unsupported`.
    None,
}

/// What a binding of the contract provides.
#[derive(Clone)]
pub struct HostingContractSubject {
    /// Authenticated as `login`.
    pub provider: Arc<dyn HostingProviderPort>,
    /// Unauthenticated connection (public data only).
    pub anonymous: Option<Arc<dyn HostingProviderPort>>,
    /// A connection whose token the server refuses.
    pub bad_token: Option<Arc<dyn HostingProviderPort>>,
    /// A connection whose next call is answered as rate limited.
    pub rate_limited: Option<Arc<dyn HostingProviderPort>>,
    /// The host the provider serves.
    pub host: String,
    /// The authenticated login.
    pub login: String,
    /// Exists, with `open_pr` and `open_issue` open.
    pub repo: HostedRepoId,
    /// Does not exist.
    pub missing_repo: HostedRepoId,
    /// An open pull request of `repo`.
    pub open_pr: u64,
    /// An open issue of `repo`.
    pub open_issue: u64,
    /// Create, update and merge cases may run (fakes, sandboxes).
    pub mutable: bool,
    /// Whether issues are supported.
    pub issues: IssueSupport,
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn code_of<T>(result: &Result<T>) -> Option<ErrorCode> {
    result.as_ref().err().map(gitaverse_kernel::AppError::code)
}

fn value<T>(result: Result<T>) -> T {
    result.unwrap_or_else(|e| panic!("expected Ok, got {:?}: {}", e.code(), e.message().fallback))
}

fn is_web_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn is_sha(sha: &str) -> bool {
    (7..=64).contains(&sha.len()) && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A sha of the same length that differs from `sha`.
fn other_sha(sha: &str) -> String {
    let c = if sha.starts_with('0') { "1" } else { "0" };
    c.repeat(sha.len())
}

/// TS `has an id and matches its own host`.
#[expect(
    clippy::unused_async,
    reason = "every case has the same async shape for the binding macro"
)]
pub async fn has_an_id_and_matches_its_own_host(s: HostingContractSubject) {
    assert_ne!(s.provider.id(), "");
    assert!(s.provider.matches(&s.host));
    assert!(!s.provider.matches("no-such-host.invalid"));
}

/// TS `currentUser returns the authenticated login`.
pub async fn current_user_returns_the_authenticated_login(s: HostingContractSubject) {
    let user = value(s.provider.current_user(&none()).await);
    assert_eq!(user.login.to_lowercase(), s.login.to_lowercase());
}

/// TS `a refused token is AuthFailed; anonymous currentUser is AuthFailed`.
pub async fn a_refused_token_is_auth_failed_anonymous_current_user_is_auth_failed(
    s: HostingContractSubject,
) {
    if let Some(bad) = &s.bad_token {
        assert_eq!(
            code_of(&bad.current_user(&none()).await),
            Some(ErrorCode::AuthFailed)
        );
    }
    if let Some(anonymous) = &s.anonymous {
        assert_eq!(
            code_of(&anonymous.current_user(&none()).await),
            Some(ErrorCode::AuthFailed)
        );
    }
}

/// TS `repo maps the repository; a missing one is NotFound`.
pub async fn repo_maps_the_repository_a_missing_one_is_not_found(s: HostingContractSubject) {
    let repo = value(s.provider.repo(&s.repo, &none()).await);
    assert_eq!(repo.id.owner.to_lowercase(), s.repo.owner.to_lowercase());
    assert_eq!(repo.id.name.to_lowercase(), s.repo.name.to_lowercase());
    assert!(is_web_url(&repo.web_url), "{}", repo.web_url);
    assert!(
        is_web_url(&repo.https_clone_url),
        "{}",
        repo.https_clone_url
    );
    assert_eq!(
        code_of(&s.provider.repo(&s.missing_repo, &none()).await),
        Some(ErrorCode::NotFound)
    );
}

fn state_query(state: HostedPrStateFilter, per_page: Option<u32>) -> HostedPrQuery {
    HostedPrQuery {
        page: HostedPageQuery {
            cursor: None,
            per_page,
        },
        state: Some(state),
        ..HostedPrQuery::default()
    }
}

/// TS `lists open pull requests including the known one, all open`.
pub async fn lists_open_pull_requests_including_the_known_one_all_open(s: HostingContractSubject) {
    let query = state_query(HostedPrStateFilter::Open, None);
    let page = value(
        s.provider
            .pull_requests()
            .list(&s.repo, &query, &none())
            .await,
    );
    assert!(page.items.iter().any(|p| p.number == s.open_pr));
    for pr in &page.items {
        assert_eq!(pr.state, HostedPrState::Open);
        assert!(pr.number > 0);
        assert_ne!(pr.head.ref_name, "");
        assert!(is_sha(&pr.head.sha), "{}", pr.head.sha);
    }
}

/// TS `paginates with an opaque cursor; pages do not overlap`.
pub async fn paginates_with_an_opaque_cursor_pages_do_not_overlap(s: HostingContractSubject) {
    let query = state_query(HostedPrStateFilter::All, Some(1));
    let first = value(
        s.provider
            .pull_requests()
            .list(&s.repo, &query, &none())
            .await,
    );
    assert!(first.items.len() <= 1);
    let Some(cursor) = first.next_cursor else {
        return;
    };
    let mut next = query.clone();
    next.page.cursor = Some(cursor);
    let second = value(
        s.provider
            .pull_requests()
            .list(&s.repo, &next, &none())
            .await,
    );
    let seen: Vec<u64> = first.items.iter().map(|p| p.number).collect();
    assert!(second.items.iter().all(|p| !seen.contains(&p.number)));
}

/// TS `gets a pull request with both sides; a missing number is NotFound`.
pub async fn gets_a_pull_request_with_both_sides_a_missing_number_is_not_found(
    s: HostingContractSubject,
) {
    let pr = value(
        s.provider
            .pull_requests()
            .get(&s.repo, s.open_pr, &none())
            .await,
    );
    assert_eq!(pr.number, s.open_pr);
    assert_ne!(pr.base.ref_name, "");
    assert!(is_web_url(&pr.web_url), "{}", pr.web_url);
    assert_eq!(
        code_of(
            &s.provider
                .pull_requests()
                .get(&s.repo, 999_999_999, &none())
                .await
        ),
        Some(ErrorCode::NotFound)
    );
}

/// TS `returns the unified diff of a pull request`.
pub async fn returns_the_unified_diff_of_a_pull_request(s: HostingContractSubject) {
    let diff = value(
        s.provider
            .pull_requests()
            .diff(&s.repo, s.open_pr, &none())
            .await,
    );
    assert!(diff.contains("diff --git"));
}

/// TS `lists and gets issues` (Bitbucket DC: `Unsupported` without an issue tracker).
pub async fn lists_and_gets_issues(s: HostingContractSubject) {
    let query = HostedIssueQuery {
        state: Some(HostedIssueStateFilter::Open),
        ..HostedIssueQuery::default()
    };
    if s.issues == IssueSupport::None {
        assert_eq!(
            code_of(&s.provider.issues().list(&s.repo, &query, &none()).await),
            Some(ErrorCode::Unsupported)
        );
        assert_eq!(
            code_of(
                &s.provider
                    .issues()
                    .get(&s.repo, s.open_issue, &none())
                    .await
            ),
            Some(ErrorCode::Unsupported)
        );
        return;
    }
    let page = value(s.provider.issues().list(&s.repo, &query, &none()).await);
    assert!(page.items.iter().any(|i| i.number == s.open_issue));
    let issue = value(
        s.provider
            .issues()
            .get(&s.repo, s.open_issue, &none())
            .await,
    );
    assert_eq!(issue.number, s.open_issue);
    assert_ne!(issue.key, "");
    assert_eq!(
        code_of(&s.provider.issues().get(&s.repo, 999_999_999, &none()).await),
        Some(ErrorCode::NotFound)
    );
}

/// TS `reports CI status with a known state` (the state set is the enum).
pub async fn reports_ci_status_with_a_known_state(s: HostingContractSubject) {
    let pr = value(
        s.provider
            .pull_requests()
            .get(&s.repo, s.open_pr, &none())
            .await,
    );
    // The state sets of the TS check are the `HostedCiState` enum; the call must succeed.
    let _ci = value(s.provider.ci_status(&s.repo, &pr.head.sha, &none()).await);
}

/// TS `lists PR templates (possibly none)`.
pub async fn lists_pr_templates_possibly_none(s: HostingContractSubject) {
    // TS checks that each body is a string, which the type guarantees; the call must succeed.
    let _templates = value(s.provider.templates(&s.repo, &none()).await);
}

/// TS `a cancelled signal is Cancelled`.
pub async fn a_cancelled_token_is_cancelled(s: HostingContractSubject) {
    let token = CancellationToken::new();
    token.cancel();
    let opts = CallOptions::with_cancel(token);
    assert_eq!(
        code_of(
            &s.provider
                .pull_requests()
                .list(&s.repo, &HostedPrQuery::default(), &opts)
                .await
        ),
        Some(ErrorCode::Cancelled)
    );
}

/// TS `rate limits are retryable Io with reason and retryAfterMs`.
pub async fn rate_limits_are_retryable_io_with_reason_and_retry_after_ms(
    s: HostingContractSubject,
) {
    let Some(limited) = &s.rate_limited else {
        return;
    };
    let result = limited
        .pull_requests()
        .list(&s.repo, &HostedPrQuery::default(), &none())
        .await;
    let error = result.expect_err("a rate-limited call fails");
    assert_eq!(error.code(), ErrorCode::Io);
    assert!(error.is_retryable());
    assert_eq!(
        error.details().get("reason").and_then(|v| v.as_str()),
        Some("rateLimited")
    );
    assert!(
        error
            .details()
            .get("retryAfterMs")
            .and_then(gitaverse_kernel::DetailValue::as_i64)
            .is_some()
    );
}

/// TS `creates a pull request and refuses a duplicate (mutable)`.
pub async fn creates_a_pull_request_and_refuses_a_duplicate_mutable(s: HostingContractSubject) {
    if !s.mutable {
        return;
    }
    let spec = HostedPrSpec {
        title: "Contract PR".to_owned(),
        body: "body".to_owned(),
        head: HostedPrHead {
            branch: "contract-branch".to_owned(),
            repo: None,
        },
        base: "main".to_owned(),
        draft: true,
        ..HostedPrSpec::default()
    };
    let pr = value(
        s.provider
            .pull_requests()
            .create(&s.repo, &spec, &none())
            .await,
    );
    assert_eq!(pr.title, "Contract PR");
    assert!(pr.draft);
    assert_eq!(pr.state, HostedPrState::Open);
    assert_eq!(
        code_of(
            &s.provider
                .pull_requests()
                .create(&s.repo, &spec, &none())
                .await
        ),
        Some(ErrorCode::PreconditionFailed)
    );
}

/// TS `merges with a head guard (mutable)`.
pub async fn merges_with_a_head_guard_mutable(s: HostingContractSubject) {
    if !s.mutable {
        return;
    }
    let pulls = s.provider.pull_requests();
    let pr = value(pulls.get(&s.repo, s.open_pr, &none()).await);
    let stale = HostedMergeSpec {
        expected_head_sha: Some(other_sha(&pr.head.sha)),
        ..HostedMergeSpec::new(HostedMergeMethod::Squash)
    };
    assert_eq!(
        code_of(&pulls.merge(&s.repo, s.open_pr, &stale, &none()).await),
        Some(ErrorCode::PreconditionFailed)
    );
    let guarded = HostedMergeSpec {
        expected_head_sha: Some(pr.head.sha.clone()),
        ..HostedMergeSpec::new(HostedMergeMethod::Merge)
    };
    let merged = value(pulls.merge(&s.repo, s.open_pr, &guarded, &none()).await);
    assert!(merged.merged);
    let after = value(pulls.get(&s.repo, s.open_pr, &none()).await);
    assert_eq!(after.state, HostedPrState::Merged);
}

/// TS `creates and updates an issue (mutable)` (Bitbucket DC: `Unsupported` without an issue
/// tracker).
pub async fn creates_and_updates_an_issue_mutable(s: HostingContractSubject) {
    if !s.mutable {
        return;
    }
    let issues = s.provider.issues();
    if s.issues == IssueSupport::None {
        let spec = HostedIssueSpec {
            title: "x".to_owned(),
            ..HostedIssueSpec::default()
        };
        let patch = HostedIssuePatch {
            title: Some("y".to_owned()),
            ..HostedIssuePatch::default()
        };
        assert_eq!(
            code_of(&issues.create(&s.repo, &spec, &none()).await),
            Some(ErrorCode::Unsupported)
        );
        assert_eq!(
            code_of(&issues.update(&s.repo, 1, &patch, &none()).await),
            Some(ErrorCode::Unsupported)
        );
        return;
    }
    let spec = HostedIssueSpec {
        title: "Contract issue".to_owned(),
        body: "x".to_owned(),
        ..HostedIssueSpec::default()
    };
    let created = value(issues.create(&s.repo, &spec, &none()).await);
    let patch = HostedIssuePatch {
        state: Some(HostedIssueState::Closed),
        title: Some("Done".to_owned()),
        ..HostedIssuePatch::default()
    };
    let updated = value(
        issues
            .update(&s.repo, created.number, &patch, &none())
            .await,
    );
    assert_eq!(updated.state, HostedIssueState::Closed);
    assert_eq!(updated.title, "Done");
    let blank = HostedIssueSpec {
        title: " ".to_owned(),
        ..HostedIssueSpec::default()
    };
    assert_eq!(
        code_of(&issues.create(&s.repo, &blank, &none()).await),
        Some(ErrorCode::InvalidArgument)
    );
}

/// Binds the `HostingProviderPort` contract: expands to a module `$label` with one `#[test]`
/// per case. `$make` is an async closure returning a fresh [`HostingContractSubject`].
#[macro_export]
macro_rules! hosting_provider_contract {
    ($label:ident, $make:expr) => {
        mod $label {
            #[allow(unused_imports)]
            use super::*;
            use $crate::contracts::hosting_provider as suite;

            $crate::__contract_cases!(
                $make;
                has_an_id_and_matches_its_own_host,
                current_user_returns_the_authenticated_login,
                a_refused_token_is_auth_failed_anonymous_current_user_is_auth_failed,
                repo_maps_the_repository_a_missing_one_is_not_found,
                lists_open_pull_requests_including_the_known_one_all_open,
                paginates_with_an_opaque_cursor_pages_do_not_overlap,
                gets_a_pull_request_with_both_sides_a_missing_number_is_not_found,
                returns_the_unified_diff_of_a_pull_request,
                lists_and_gets_issues,
                reports_ci_status_with_a_known_state,
                lists_pr_templates_possibly_none,
                a_cancelled_token_is_cancelled,
                rate_limits_are_retryable_io_with_reason_and_retry_after_ms,
                creates_a_pull_request_and_refuses_a_duplicate_mutable,
                merges_with_a_head_guard_mutable,
                creates_and_updates_an_issue_mutable
            );
        }
    };
}
