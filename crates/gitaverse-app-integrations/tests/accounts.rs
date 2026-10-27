//! Port of `integrations/accounts.test.ts`: `AccountService` over the harness (fake hosting
//! world, in-memory document and credential stores).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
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

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_app_integrations::{
    ACCOUNTS_DOCUMENT_NAME, AccountAuth, AccountEvent, AccountPatch, ConnectAccountRequest,
    HostingAccount, OAuthTokenSet, TokenRefresher, account_id, token_url,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, LogLevel, Message, Result, Secret, TimerSource,
};
use gitaverse_testing::DocumentStoreOp;
use serde_json::json;
use support::{
    ANN_TOKEN, FakeFactoryOptions, HarnessOptions, ann_token, block, bob_token, code_of,
    fake_provider_factory, harness, lock, must, reason_of,
};

fn io_err(retryable: bool) -> AppError {
    AppError::new(ErrorCode::Io, Message::new("k", "x")).retryable(retryable)
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn req(token: Secret) -> ConnectAccountRequest {
    ConnectAccountRequest::new("fake", token)
}

fn now_ms(clock: &gitaverse_testing::FakeClock) -> u64 {
    u64::try_from(clock.now().as_millis()).unwrap()
}

#[test]
fn connect_verifies_the_token_stores_it_records_the_account_no_secret_in_the_record() {
    let h = harness(HarnessOptions::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let _l = h.accounts.events.on(move |e| {
        if let AccountEvent::Connected { account } = e {
            lock(&sink).push(account.id.clone());
        }
    });
    let a = must(block(h.accounts.connect(
        &ConnectAccountRequest {
            owners: Some(vec![" acme ".into(), "ACME".into(), String::new()]),
            ..req(ann_token())
        },
        &o(),
    )));
    assert_eq!(a.id, "fake:fake.example:ann");
    assert_eq!(a.provider_id, "fake");
    assert_eq!(a.host, "fake.example");
    assert_eq!(a.login, "ann");
    assert_eq!(a.display_name.as_deref(), Some("Ann A"));
    assert_eq!(a.auth, AccountAuth::Pat);
    assert_eq!(a.owners, ["acme"]);
    assert!(a.is_default);
    assert_eq!(*lock(&events), std::slice::from_ref(&a.id));
    assert_eq!(
        h.tokens
            .get("fake.example", "ann")
            .unwrap()
            .password
            .unwrap()
            .expose(),
        ANN_TOKEN
    );
    let stored = block(gitaverse_ports::DocumentStorePort::read(
        &*h.store,
        ACCOUNTS_DOCUMENT_NAME,
        &o(),
    ))
    .unwrap()
    .unwrap();
    assert!(!stored.doc.to_string().contains(ANN_TOKEN));
    assert_eq!(must(block(h.accounts.list(&o()))), std::slice::from_ref(&a));
    assert_eq!(must(block(h.accounts.get(&a.id, &o()))), a);
}

#[test]
fn several_accounts_on_one_host_the_first_is_default_make_default_moves_it() {
    let h = harness(HarnessOptions::default());
    let ann = must(block(h.accounts.connect(&req(ann_token()), &o())));
    h.clock.advance(Duration::from_millis(5));
    let bob = must(block(h.accounts.connect(&req(bob_token()), &o())));
    assert!(ann.is_default);
    assert!(!bob.is_default);
    must(block(h.accounts.connect(
        &ConnectAccountRequest {
            make_default: Some(true),
            ..req(bob_token())
        },
        &o(),
    )));
    let all = must(block(h.accounts.list(&o())));
    let flags: Vec<(String, bool)> = all
        .iter()
        .map(|x| (x.login.clone(), x.is_default))
        .collect();
    assert_eq!(flags, [("ann".into(), false), ("bob".into(), true)]);
    must(block(h.accounts.set_default(&ann.id, &o())));
    let flags: Vec<bool> = must(block(h.accounts.list(&o())))
        .iter()
        .map(|x| x.is_default)
        .collect();
    assert_eq!(flags, [true, false]);
    let m = must(block(h.accounts.match_owner(
        "fake.example",
        "zzz",
        None,
        &o(),
    )));
    assert_eq!(m.unwrap().login, "ann");
    let m = must(block(h.accounts.match_owner(
        "fake.example",
        "bob",
        None,
        &o(),
    )));
    assert_eq!(m.unwrap().login, "bob");
}

#[test]
fn reconnecting_the_same_login_replaces_the_token_and_keeps_settings_and_added_at() {
    let h = harness(HarnessOptions::default());
    let first = must(block(h.accounts.connect(
        &ConnectAccountRequest {
            owners: Some(vec!["acme".into()]),
            scopes: Some(vec!["repo".into()]),
            ..req(ann_token())
        },
        &o(),
    )));
    let new_token = Secret::new("fake-token-ann-0003");
    h.world.add_token("fake-token-ann-0003", "ann");
    h.clock.advance(Duration::from_secs(1));
    let again = must(block(h.accounts.connect(&req(new_token.clone()), &o())));
    assert_eq!(again.added_at, first.added_at);
    assert_eq!(again.owners, ["acme"]);
    assert_eq!(again.scopes, ["repo"]);
    assert_eq!(must(block(h.accounts.list(&o()))).len(), 1);
    assert_eq!(must(block(h.accounts.token(&again, &o()))), Some(new_token));
}

#[test]
fn connect_refuses_unknown_providers_bad_hosts_urls_owners_and_empty_tokens_storing_nothing() {
    let h = harness(HarnessOptions::default());
    let c = |r: ConnectAccountRequest| code_of(&block(h.accounts.connect(&r, &o())));
    assert_eq!(
        c(ConnectAccountRequest::new("nope", ann_token())),
        ErrorCode::NotFound
    );
    assert_eq!(
        c(ConnectAccountRequest {
            host: Some("  ".into()),
            ..req(ann_token())
        }),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        c(ConnectAccountRequest {
            host: Some("a b".into()),
            ..req(ann_token())
        }),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        c(ConnectAccountRequest {
            base_url: Some("ftp://x".into()),
            ..req(ann_token())
        }),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        c(ConnectAccountRequest {
            base_url: Some("https://u:p@x/".into()),
            ..req(ann_token())
        }),
        ErrorCode::InvalidArgument
    );
    assert_eq!(c(req(Secret::new(""))), ErrorCode::InvalidArgument);
    assert_eq!(
        c(ConnectAccountRequest {
            owners: Some(vec!["a b".into()]),
            ..req(ann_token())
        }),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        c(ConnectAccountRequest {
            owners: Some(vec!["a\u{0}".into()]),
            ..req(ann_token())
        }),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        c(req(Secret::new("fake-wrong-token"))),
        ErrorCode::AuthFailed
    );
    assert_eq!(h.tokens.len(), 0);
    assert!(must(block(h.accounts.list(&o()))).is_empty());
}

#[test]
fn a_self_hosted_provider_without_a_default_host_needs_one() {
    let h = harness(HarnessOptions::default());
    h.registry
        .register(fake_provider_factory(
            &h.world,
            FakeFactoryOptions {
                id: Some("selfhosted".into()),
                default_hosts: Some(vec![]),
                ..FakeFactoryOptions::default()
            },
        ))
        .unwrap()
        .detach();
    assert_eq!(
        code_of(&block(h.accounts.connect(
            &ConnectAccountRequest::new("selfhosted", ann_token()),
            &o()
        ))),
        ErrorCode::InvalidArgument
    );
    let a = must(block(h.accounts.connect(
        &ConnectAccountRequest {
            host: Some("FAKE.example:443".into()),
            base_url: Some("https://fake.example/api/v4".into()),
            ..ConnectAccountRequest::new("selfhosted", ann_token())
        },
        &o(),
    )));
    assert_eq!(a.host, "fake.example");
    assert_eq!(a.base_url.as_deref(), Some("https://fake.example/api/v4"));
}

#[test]
fn when_recording_fails_after_the_token_was_stored_the_token_is_erased_again() {
    let h = harness(HarnessOptions::default());
    h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
    assert_eq!(
        code_of(&block(h.accounts.connect(&req(ann_token()), &o()))),
        ErrorCode::Io
    );
    assert_eq!(h.tokens.len(), 0);
    assert_eq!(
        h.tokens.ops(),
        ["approve fake.example ann", "reject fake.example ann"]
    );
}

#[test]
fn a_failing_rollback_is_logged_a_failing_token_store_aborts_connect() {
    let h = harness(HarnessOptions::default());
    h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
    *lock(&h.tokens.fail_reject) = Some(io_err(false));
    assert_eq!(
        code_of(&block(h.accounts.connect(&req(ann_token()), &o()))),
        ErrorCode::Io
    );
    assert!(
        h.logger
            .messages(Some(LogLevel::Warn))
            .contains(&"token rollback failed".to_owned())
    );
    *lock(&h.tokens.fail_approve) = Some(io_err(false));
    assert_eq!(
        code_of(&block(h.accounts.connect(&req(bob_token()), &o()))),
        ErrorCode::Io
    );
}

#[test]
fn concurrent_writers_stale_is_retried_with_the_fresh_document() {
    let h = harness(HarnessOptions::default());
    must(block(h.accounts.connect(&req(ann_token()), &o())));
    h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Stale);
    must(block(h.accounts.connect(&req(bob_token()), &o())));
    let logins: Vec<String> = must(block(h.accounts.list(&o())))
        .into_iter()
        .map(|a| a.login)
        .collect();
    assert_eq!(logins, ["ann", "bob"]);
}

#[test]
fn update_changes_owners_and_display_name_unknown_ids_are_not_found() {
    let h = harness(HarnessOptions::default());
    let a = must(block(h.accounts.connect(&req(ann_token()), &o())));
    let updated = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&updated);
    let _l = h.accounts.events.on(move |e| {
        if let AccountEvent::Updated { account } = e {
            lock(&sink).push(account.owners.join(","));
        }
    });
    let u = must(block(h.accounts.update(
        &a.id,
        &AccountPatch {
            owners: Some(vec!["acme".into(), "zeta".into()]),
            display_name: Some("Work".into()),
        },
        &o(),
    )));
    assert_eq!(u.owners, ["acme", "zeta"]);
    assert_eq!(u.display_name.as_deref(), Some("Work"));
    assert_eq!(
        must(block(h.accounts.update(
            &a.id,
            &AccountPatch::default(),
            &o()
        )))
        .owners,
        ["acme", "zeta"]
    );
    assert_eq!(*lock(&updated), ["acme,zeta", "acme,zeta"]);
    assert_eq!(
        code_of(&block(h.accounts.update(
            "nope",
            &AccountPatch::default(),
            &o()
        ))),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(&block(h.accounts.update(
            &a.id,
            &AccountPatch {
                owners: Some(vec!["bad owner".into()]),
                ..AccountPatch::default()
            },
            &o()
        ))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code_of(&block(h.accounts.set_default("nope", &o()))),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(&block(h.accounts.get("nope", &o()))),
        ErrorCode::NotFound
    );
}

#[test]
fn disconnect_erases_the_token_removes_the_record_and_passes_the_default_on() {
    let h = harness(HarnessOptions::default());
    let ann = must(block(h.accounts.connect(&req(ann_token()), &o())));
    let bob = must(block(h.accounts.connect(&req(bob_token()), &o())));
    let gone = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&gone);
    let _l = h.accounts.events.on(move |e| {
        if let AccountEvent::Disconnected { id, .. } = e {
            lock(&sink).push(id.clone());
        }
    });
    must(block(h.accounts.disconnect(&ann.id, &o())));
    assert_eq!(*lock(&gone), std::slice::from_ref(&ann.id));
    assert!(h.tokens.get("fake.example", "ann").is_none());
    assert_eq!(
        must(block(h.accounts.list(&o()))),
        [HostingAccount {
            is_default: true,
            ..bob.clone()
        }]
    );
    must(block(h.accounts.disconnect(&bob.id, &o())));
    assert!(must(block(h.accounts.list(&o()))).is_empty());
    assert_eq!(
        code_of(&block(h.accounts.disconnect(&bob.id, &o()))),
        ErrorCode::NotFound
    );
}

#[test]
fn disconnect_keeps_the_record_when_the_token_cannot_be_erased_read_errors_pass_through() {
    let h = harness(HarnessOptions::default());
    let ann = must(block(h.accounts.connect(&req(ann_token()), &o())));
    *lock(&h.tokens.fail_reject) = Some(io_err(false));
    assert_eq!(
        code_of(&block(h.accounts.disconnect(&ann.id, &o()))),
        ErrorCode::Io
    );
    assert_eq!(must(block(h.accounts.list(&o()))).len(), 1);
    *lock(&h.tokens.fail_reject) = None;
    h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
    assert_eq!(
        code_of(&block(h.accounts.disconnect(&ann.id, &o()))),
        ErrorCode::Io
    );
    h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(code_of(&block(h.accounts.list(&o()))), ErrorCode::Io);
    h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(
        code_of(&block(h.accounts.match_owner("h", "o", None, &o()))),
        ErrorCode::Io
    );
}

#[test]
fn invalid_stored_data_is_parse_error_never_silently_dropped() {
    let h = harness(HarnessOptions::default());
    h.store.simulate_external_change(
        ACCOUNTS_DOCUMENT_NAME,
        Some(&json!({ "version": 1, "accounts": [{ "id": "x" }] })),
    );
    assert_eq!(
        code_of(&block(h.accounts.list(&o()))),
        ErrorCode::ParseError
    );
    h.store.simulate_external_change(
        ACCOUNTS_DOCUMENT_NAME,
        Some(&json!({ "version": 2, "accounts": [] })),
    );
    assert_eq!(
        code_of(&block(h.accounts.list(&o()))),
        ErrorCode::ParseError
    );
}

#[test]
fn token_missing_token_is_auth_failed_token_missing_store_errors_pass_through() {
    let h = harness(HarnessOptions::default());
    let a = must(block(h.accounts.connect(&req(ann_token()), &o())));
    lock(&h.tokens.creds).clear();
    let r = block(h.accounts.token(&a, &o()));
    assert_eq!(code_of(&r), ErrorCode::AuthFailed);
    assert_eq!(reason_of(&r).as_deref(), Some("tokenMissing"));
    *lock(&h.tokens.fail_fill) = Some(io_err(false));
    assert_eq!(code_of(&block(h.accounts.token(&a, &o()))), ErrorCode::Io);
}

/// A refresher that counts calls and answers with `answer`.
struct CountingRefresher {
    calls: Mutex<u32>,
    expect: Option<(String, String)>,
    answer: Box<dyn Fn() -> Result<OAuthTokenSet> + Send + Sync>,
}

impl TokenRefresher for CountingRefresher {
    fn refresh<'a>(
        &'a self,
        account: &'a HostingAccount,
        refresh_token: &'a Secret,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OAuthTokenSet>> {
        *lock(&self.calls) += 1;
        if let Some((id, rt)) = &self.expect {
            assert_eq!(&account.id, id);
            assert_eq!(refresh_token.expose(), rt);
        }
        let r = (self.answer)();
        Box::pin(async move {
            // Let a concurrent caller join the shared lookup first.
            futures_lite::future::yield_now().await;
            r
        })
    }
}

#[test]
fn token_expired_oauth_tokens_are_refreshed_once_shared_by_concurrent_callers_and_stored() {
    let h = harness(HarnessOptions::default());
    let a = must(block(h.accounts.connect(
        &ConnectAccountRequest {
            auth: Some(AccountAuth::Oauth),
            refresh_token: Some(Secret::new("fake-refresh-1")),
            expires_at: Some(now_ms(&h.clock) + 3_600_000),
            ..req(ann_token())
        },
        &o(),
    )));
    assert_eq!(a.auth, AccountAuth::Oauth);
    assert_eq!(must(block(h.accounts.token(&a, &o()))), Some(ann_token()));
    let fresh = Secret::new("fake-token-ann-fresh");
    let clock = h.clock.clone();
    let answer = fresh.clone();
    let refresher = Arc::new(CountingRefresher {
        calls: Mutex::new(0),
        expect: Some((a.id.clone(), "fake-refresh-1".into())),
        answer: Box::new(move || {
            Ok(OAuthTokenSet {
                access_token: answer.clone(),
                refresh_token: None,
                expires_at: Some(now_ms(&clock) + 7_200_000),
                scopes: vec![],
            })
        }),
    });
    h.accounts.use_refresher(Arc::clone(&refresher) as _);
    h.clock.advance(Duration::from_secs(3_600 - 30));
    let (t1, t2) = block(futures_lite::future::zip(
        h.accounts.token(&a, &o()),
        h.accounts.token(&a, &o()),
    ));
    assert_eq!(must(t1), Some(fresh.clone()));
    assert_eq!(must(t2), Some(fresh.clone()));
    assert_eq!(*lock(&refresher.calls), 1);
    let cred = h.tokens.get("fake.example", "ann").unwrap();
    assert_eq!(cred.password, Some(fresh.clone()));
    assert_eq!(cred.oauth_refresh_token.unwrap().expose(), "fake-refresh-1");
    assert_eq!(must(block(h.accounts.token(&a, &o()))), Some(fresh));
    assert_eq!(*lock(&refresher.calls), 1);
}

#[test]
fn token_refresh_refused_is_token_expired_other_refresh_errors_pass_through_store_failure_is_logged()
 {
    let h = harness(HarnessOptions::default());
    let a = must(block(h.accounts.connect(
        &ConnectAccountRequest {
            refresh_token: Some(Secret::new("fake-refresh-2")),
            expires_at: Some(now_ms(&h.clock) + 1000),
            ..req(ann_token())
        },
        &o(),
    )));
    let refused = |answer: Box<dyn Fn() -> Result<OAuthTokenSet> + Send + Sync>| {
        Arc::new(CountingRefresher {
            calls: Mutex::new(0),
            expect: None,
            answer,
        })
    };
    h.accounts.use_refresher(refused(Box::new(|| {
        Err(AppError::new(
            ErrorCode::AuthFailed,
            Message::new("k", "no"),
        ))
    })));
    let r = block(h.accounts.token(&a, &o()));
    assert_eq!(reason_of(&r).as_deref(), Some("tokenExpired"));
    h.accounts
        .use_refresher(refused(Box::new(|| Err(io_err(true)))));
    assert_eq!(code_of(&block(h.accounts.token(&a, &o()))), ErrorCode::Io);
    h.accounts.use_refresher(refused(Box::new(|| {
        Ok(OAuthTokenSet {
            access_token: Secret::new("fake-token-new"),
            refresh_token: None,
            expires_at: None,
            scopes: vec![],
        })
    })));
    *lock(&h.tokens.fail_approve) = Some(io_err(false));
    assert_eq!(
        must(block(h.accounts.token(&a, &o()))),
        Some(Secret::new("fake-token-new"))
    );
    assert!(
        h.logger
            .messages(Some(LogLevel::Warn))
            .contains(&"refreshed token not stored".to_owned())
    );
}

#[test]
fn token_without_refresh_token_or_refresher_a_near_expiry_token_is_used_until_it_expires() {
    let h = harness(HarnessOptions::default());
    let a = must(block(h.accounts.connect(
        &ConnectAccountRequest {
            expires_at: Some(now_ms(&h.clock) + 30_000),
            ..req(ann_token())
        },
        &o(),
    )));
    assert_eq!(must(block(h.accounts.token(&a, &o()))), Some(ann_token()));
    h.clock.advance(Duration::from_secs(30));
    let r = block(h.accounts.token(&a, &o()));
    assert_eq!(code_of(&r), ErrorCode::AuthFailed);
    assert_eq!(reason_of(&r).as_deref(), Some("tokenExpired"));
    let json = serde_json::to_string(r.as_ref().unwrap_err()).unwrap();
    assert!(!json.contains(ANN_TOKEN));
}

#[test]
fn helpers_account_id_and_token_url() {
    assert_eq!(
        account_id("fake", "Fake.Example:443", "Ann"),
        "fake:fake.example:ann"
    );
    assert_eq!(token_url("h", "a b@c"), "https://a%20b%40c@h/");
}

#[test]
fn a_throwing_listener_is_logged_and_does_not_fail_the_operation() {
    let h = harness(HarnessOptions::default());
    let _l = h.accounts.events.on(|e| {
        if matches!(e, AccountEvent::Connected { .. }) {
            panic!("ui bug");
        }
    });
    must(block(h.accounts.connect(&req(ann_token()), &o())));
    assert!(
        h.logger
            .messages(Some(LogLevel::Error))
            .contains(&"account listener failed".to_owned())
    );
}

#[test]
fn the_accounts_document_keeps_the_typescript_json_shape() {
    // Round trip against the JSON the TS service writes (rust-coding-standards.md §13.5).
    let h = harness(HarnessOptions::default());
    let doc = json!({
        "version": 1,
        "accounts": [{
            "id": "fake:fake.example:ann",
            "providerId": "fake",
            "host": "fake.example",
            "baseUrl": "https://fake.example/api",
            "login": "ann",
            "displayName": "Ann A",
            "auth": "oauth",
            "scopes": ["repo"],
            "owners": ["acme"],
            "isDefault": true,
            "addedAt": 1_700_000_000_000_u64
        }],
        "extra": "stripped"
    });
    h.store
        .simulate_external_change(ACCOUNTS_DOCUMENT_NAME, Some(&doc));
    let list = must(block(h.accounts.list(&o())));
    assert_eq!(serde_json::to_value(&list).unwrap(), doc["accounts"]);
    // A strict account refuses unknown keys, like zod `.strict()`.
    h.store.simulate_external_change(
        ACCOUNTS_DOCUMENT_NAME,
        Some(&json!({ "version": 1, "accounts": [{
            "id": "x", "providerId": "p", "host": "h", "login": "l", "auth": "pat",
            "scopes": [], "owners": [], "isDefault": false, "addedAt": 1, "token": "t"
        }] })),
    );
    assert_eq!(
        code_of(&block(h.accounts.list(&o()))),
        ErrorCode::ParseError
    );
}
