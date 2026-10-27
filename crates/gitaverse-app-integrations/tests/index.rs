//! Port of the module half of `integrations/index.test.ts`: the barrel exports the public
//! services and helpers (the package-barrel half is a `gitaverse-application` test, see
//! `PARITY.md`).

use gitaverse_app_integrations as integrations;

#[test]
fn exports_the_public_services_and_helpers() {
    // Types: naming them is the check (TS `typeof x === 'function'` for classes).
    fn exported<T>() {}
    exported::<integrations::ProviderRegistry>();
    exported::<integrations::AccountService>();
    exported::<integrations::RemoteMatcher>();
    exported::<integrations::OAuthService>();
    exported::<integrations::PullRequestService>();
    exported::<integrations::IssueService>();
    exported::<integrations::BranchFromIssue>();
    exported::<integrations::DefaultTrackerService>();
    exported::<integrations::PrDecorationProvider>();
    exported::<integrations::PrDecorationLoader>();
    exported::<integrations::CircuitBreaker>();
    // Functions.
    let _ = integrations::with_circuit_breaker;
    let _ = integrations::create_integration_services;
    let _ = integrations::remote_port_ref_fetcher;
    let _ = integrations::parse_remote_url;
    let _ = integrations::render_branch_name;
    let _ = integrations::match_account;
    let _ = integrations::create_pkce;
    assert_eq!(
        integrations::DEFAULT_BRANCH_TEMPLATE,
        "{type}/{number}-{title}"
    );
    assert_eq!(
        integrations::ACCOUNTS_DOCUMENT_NAME,
        "integrations/accounts"
    );
    assert_eq!(
        integrations::TRACKERS_DOCUMENT_NAME,
        "integrations/trackers"
    );
}
