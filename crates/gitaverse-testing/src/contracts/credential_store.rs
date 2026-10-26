//! `CredentialStorePort` contract suite. Port of
//! `packages/adapter-credentials/src/credential-store.contract.ts`, bound in TypeScript to
//! `InMemorySessionStore` (unit) and to `GitCredentialStore` over real git with a fake helper
//! (integration). Bind it with [`credential_store_contract!`](crate::credential_store_contract);
//! the factory builds a fresh, empty store per case (TS `dispose` is the store's `Drop`).
//!
//! The passwords are long and distinctive (`contract-pw-*` instead of TS `pa`, `x`, ...):
//! `Secret::new` registers its value in the process-wide `SecretRegistry`, and Rust runs every
//! test of a crate in one process, so a short secret would redact unrelated text (log
//! messages, error paths) in concurrent tests.

use std::sync::Arc;

use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Result, Secret};
use gitaverse_ports::{CredentialStorePort, GitCredential};

/// The cases, in TypeScript order.
pub const CASES: [&str; 12] = [
    "fill_on_an_unknown_host_is_ok_none",
    "approve_then_fill_returns_the_credential",
    "credentials_are_per_host_and_protocol",
    "a_username_in_the_url_selects_that_account",
    "approving_again_replaces_the_password_of_that_account",
    "reject_erases_the_credential_rejecting_something_unknown_succeeds",
    "forget_all_erases_everything_it_approved_and_is_idempotent",
    "approve_needs_a_username_and_a_password",
    "rejects_unusable_input_with_invalid_argument_including_injection_attempts",
    "unicode_usernames_and_passwords_survive_a_round_trip",
    "reports_cancelled_for_an_already_cancelled_token_on_every_operation",
    "returns_app_error_failures_and_never_panics",
];

type Store = Arc<dyn CredentialStorePort>;

fn none() -> CallOptions {
    CallOptions::default()
}

fn code_of<T>(result: &Result<T>) -> Option<ErrorCode> {
    result.as_ref().err().map(gitaverse_kernel::AppError::code)
}

fn cred(host: &str, username: &str, password: &str) -> GitCredential {
    GitCredential {
        protocol: "https".to_owned(),
        host: host.to_owned(),
        username: Some(username.to_owned()),
        password: Some(Secret::new(password)),
        ..GitCredential::default()
    }
}

fn default_cred() -> GitCredential {
    cred("example.org", "ann", "contract-pw-1")
}

async fn fill(store: &Store, url: &str) -> Option<GitCredential> {
    store
        .fill(url, &none())
        .await
        .unwrap_or_else(|e| panic!("fill({url}) failed: {:?}", e.code()))
}

async fn approve(store: &Store, credential: &GitCredential) {
    let result = store.approve(credential, &none()).await;
    assert!(result.is_ok(), "approve failed: {:?}", code_of(&result));
}

fn password(credential: Option<&GitCredential>) -> Option<&str> {
    credential
        .and_then(|c| c.password.as_ref())
        .map(Secret::expose)
}

/// TS `fill on an unknown host is Ok(null)`.
pub async fn fill_on_an_unknown_host_is_ok_none(store: Store) {
    assert_eq!(
        fill(&store, "https://nothing.example.org/r.git").await,
        None
    );
}

/// TS `approve then fill returns the credential`.
pub async fn approve_then_fill_returns_the_credential(store: Store) {
    approve(&store, &default_cred()).await;
    let found = fill(&store, "https://example.org/acme/r.git").await;
    let found = found.expect("a stored credential");
    assert_eq!(found.protocol, "https");
    assert_eq!(found.host, "example.org");
    assert_eq!(found.username.as_deref(), Some("ann"));
    assert_eq!(password(Some(&found)), Some("contract-pw-1"));
}

/// TS `credentials are per host and protocol`.
pub async fn credentials_are_per_host_and_protocol(store: Store) {
    approve(&store, &cred("a.example.org", "ann", "contract-pw-a")).await;
    approve(&store, &cred("b.example.org", "bob", "contract-pw-b")).await;
    let a = fill(&store, "https://a.example.org/x").await;
    let b = fill(&store, "https://b.example.org/x").await;
    let other = fill(&store, "http://a.example.org/x").await;
    assert_eq!(password(a.as_ref()), Some("contract-pw-a"));
    assert_eq!(password(b.as_ref()), Some("contract-pw-b"));
    assert_eq!(other, None);
}

/// TS `a username in the URL selects that account`.
pub async fn a_username_in_the_url_selects_that_account(store: Store) {
    approve(&store, &cred("example.org", "ann", "contract-pw-a")).await;
    approve(&store, &cred("example.org", "bob", "contract-pw-b")).await;
    let found = fill(&store, "https://ann@example.org/x").await;
    assert_eq!(password(found.as_ref()), Some("contract-pw-a"));
}

/// TS `approving again replaces the password of that account`.
pub async fn approving_again_replaces_the_password_of_that_account(store: Store) {
    approve(&store, &cred("example.org", "ann", "contract-pw-old")).await;
    approve(&store, &cred("example.org", "ann", "contract-pw-new")).await;
    let found = fill(&store, "https://example.org/x").await;
    assert_eq!(password(found.as_ref()), Some("contract-pw-new"));
}

/// TS `reject erases the credential; rejecting something unknown succeeds`.
pub async fn reject_erases_the_credential_rejecting_something_unknown_succeeds(store: Store) {
    approve(&store, &default_cred()).await;
    let ann = GitCredential {
        protocol: "https".to_owned(),
        host: "example.org".to_owned(),
        username: Some("ann".to_owned()),
        ..GitCredential::default()
    };
    assert!(store.reject(&ann, &none()).await.is_ok());
    assert_eq!(fill(&store, "https://example.org/x").await, None);
    let unknown = GitCredential {
        protocol: "https".to_owned(),
        host: "never.example.org".to_owned(),
        ..GitCredential::default()
    };
    assert!(store.reject(&unknown, &none()).await.is_ok());
}

/// TS `forgetAll erases everything it approved and is idempotent`.
pub async fn forget_all_erases_everything_it_approved_and_is_idempotent(store: Store) {
    approve(&store, &cred("a.example.org", "ann", "contract-pw-1")).await;
    approve(&store, &cred("b.example.org", "bob", "contract-pw-b")).await;
    assert!(store.forget_all(&none()).await.is_ok());
    assert_eq!(fill(&store, "https://a.example.org/x").await, None);
    assert_eq!(fill(&store, "https://b.example.org/x").await, None);
    assert!(store.forget_all(&none()).await.is_ok());
}

/// TS `approve needs a username and a password`.
pub async fn approve_needs_a_username_and_a_password(store: Store) {
    let no_password = GitCredential {
        protocol: "https".to_owned(),
        host: "example.org".to_owned(),
        username: Some("ann".to_owned()),
        ..GitCredential::default()
    };
    let no_username = GitCredential {
        protocol: "https".to_owned(),
        host: "example.org".to_owned(),
        password: Some(Secret::new("contract-pw-x")),
        ..GitCredential::default()
    };
    assert_eq!(
        code_of(&store.approve(&no_password, &none()).await),
        Some(ErrorCode::InvalidArgument)
    );
    assert_eq!(
        code_of(&store.approve(&no_username, &none()).await),
        Some(ErrorCode::InvalidArgument)
    );
}

/// TS `rejects unusable input with InvalidArgument (including injection attempts)`.
pub async fn rejects_unusable_input_with_invalid_argument_including_injection_attempts(
    store: Store,
) {
    let invalid = Some(ErrorCode::InvalidArgument);
    assert_eq!(code_of(&store.fill("not a url", &none()).await), invalid);
    assert_eq!(
        code_of(
            &store
                .fill("https://example.org/x\nhost=evil.org", &none())
                .await
        ),
        invalid
    );
    let injected = GitCredential {
        username: Some("ann\npassword=x".to_owned()),
        ..default_cred()
    };
    assert_eq!(code_of(&store.approve(&injected, &none()).await), invalid);
    let bad_host = GitCredential {
        protocol: "https".to_owned(),
        host: "a b".to_owned(),
        ..GitCredential::default()
    };
    assert_eq!(code_of(&store.reject(&bad_host, &none()).await), invalid);
}

/// TS `unicode usernames and passwords survive a round trip`.
pub async fn unicode_usernames_and_passwords_survive_a_round_trip(store: Store) {
    approve(&store, &cred("example.org", "Ålvaro 日本", "pä=ß ☃ x")).await;
    let found = fill(&store, "https://example.org/x").await;
    assert_eq!(
        found.as_ref().and_then(|c| c.username.as_deref()),
        Some("Ålvaro 日本")
    );
    assert_eq!(password(found.as_ref()), Some("pä=ß ☃ x"));
}

/// TS `reports Cancelled for an already aborted signal on every operation`.
pub async fn reports_cancelled_for_an_already_cancelled_token_on_every_operation(store: Store) {
    let token = CancellationToken::new();
    token.cancel();
    let opts = CallOptions::with_cancel(token);
    let cancelled = Some(ErrorCode::Cancelled);
    assert_eq!(
        code_of(&store.fill("https://example.org/x", &opts).await),
        cancelled
    );
    assert_eq!(
        code_of(&store.approve(&default_cred(), &opts).await),
        cancelled
    );
    assert_eq!(
        code_of(&store.reject(&default_cred(), &opts).await),
        cancelled
    );
    assert_eq!(code_of(&store.forget_all(&opts).await), cancelled);
}

/// TS `returns AppError-shaped failures and never rejects`: an unusable URL is an `Err` value
/// (the `AppError` shape is the type), never a panic.
pub async fn returns_app_error_failures_and_never_panics(store: Store) {
    assert!(store.fill("", &none()).await.is_err());
}

/// Binds the `CredentialStorePort` contract: expands to a module `$label` with one `#[test]`
/// per case. `$make` is an async closure returning a fresh `Arc<dyn CredentialStorePort>`.
/// Attributes before `$label` go on every test, for example `#[ignore = "real-git"]` for a
/// binding over real git:
///
/// ```ignore
/// gitaverse_testing::credential_store_contract!(
///     #[ignore = "real-git"]
///     over_real_git,
///     async || real_git_store()
/// );
/// ```
#[macro_export]
macro_rules! credential_store_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        mod $label {
            #[allow(unused_imports)]
            use super::*;
            use $crate::contracts::credential_store as suite;

            $crate::__credential_store_case_tests!(
                [$(#[$attr])*] $make;
                fill_on_an_unknown_host_is_ok_none,
                approve_then_fill_returns_the_credential,
                credentials_are_per_host_and_protocol,
                a_username_in_the_url_selects_that_account,
                approving_again_replaces_the_password_of_that_account,
                reject_erases_the_credential_rejecting_something_unknown_succeeds,
                forget_all_erases_everything_it_approved_and_is_idempotent,
                approve_needs_a_username_and_a_password,
                rejects_unusable_input_with_invalid_argument_including_injection_attempts,
                unicode_usernames_and_passwords_survive_a_round_trip,
                reports_cancelled_for_an_already_cancelled_token_on_every_operation,
                returns_app_error_failures_and_never_panics
            );
        }
    };
}

/// Expands the tests of [`credential_store_contract!`], one case at a time (so that the
/// attribute list can repeat per case); not part of the API.
#[doc(hidden)]
#[macro_export]
macro_rules! __credential_store_case_tests {
    ([$($attrs:tt)*] $make:expr; $case:ident $(, $rest:ident)* $(,)?) => {
        #[test]
        $($attrs)*
        fn $case() {
            let make = $make;
            $crate::__private::block_on(async move {
                suite::$case(make().await).await;
            });
        }
        $crate::__credential_store_case_tests!([$($attrs)*] $make; $($rest),*);
    };
    ([$($attrs:tt)*] $make:expr;) => {};
}
