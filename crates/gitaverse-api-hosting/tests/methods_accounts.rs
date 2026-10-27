//! Port of `methods.test.ts` (part 1: providers and accounts, OAuth, repositories, forks and
//! keys of an account): unit tests of the hosting group over the real integration services on
//! a fake hosting world, checked on what the provider received, with the guarantee that no
//! token appears in a result, event or log.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use gitaverse_kernel::{AppError, ErrorCode, Message};
use gitaverse_ports::LoopbackOutcome;
use serde_json::{Value, json};
use support::unit_rig::{
    ANN_TOKEN, BOB_TOKEN, HOST, ORIGIN_URL, UnitOptions, account_id_of, base_id_json, boot_unit,
    oauth_endpoints,
};
use support::{
    advance, assert_matches, code, eventually, json_response, must, post, query_param, reason, run,
};

fn token_json(access: &str) -> gitaverse_testing::FakeHttpResponse {
    json_response(
        200,
        &json!({ "access_token": access, "token_type": "bearer", "scope": "repo" }),
    )
}

fn str_of(v: &Value) -> String {
    v.as_str().expect("a string").to_owned()
}

// --- providers and accounts -------------------------------------------------------------------

#[test]
fn hosting_provider_list_names_the_registered_providers_and_whether_oauth_is_possible() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = must(rig.call("hosting.provider.list", json!({})).await);
        assert_eq!(
            r["providers"],
            json!([{ "id": "fake", "displayName": "Fake fake", "defaultHosts": [HOST], "oauth": true }])
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_account_list_maps_accounts_and_never_carries_a_token() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = must(rig.call("hosting.account.list", json!({})).await);
        let accounts = r["accounts"].as_array().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_matches(
            &accounts[0],
            &json!({
                "id": account_id_of("ann"),
                "providerId": "fake",
                "host": HOST,
                "login": "ann",
                "auth": "pat",
                "isDefault": true,
            }),
        );
        assert!(!r.to_string().contains(ANN_TOKEN));
        let mut keys: Vec<&String> = accounts[0].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "addedAt",
                "auth",
                "displayName",
                "host",
                "id",
                "isDefault",
                "login",
                "owners",
                "providerId",
                "scopes"
            ]
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_account_connect_stores_the_token_emits_account_connected_and_leaks_nothing() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let r = must(
            rig.call(
                "hosting.account.connect",
                json!({
                    "providerId": "fake",
                    "token": BOB_TOKEN,
                    "owners": [" acme/ ", "acme", "tools"],
                    "scopes": ["repo"],
                    "makeDefault": true,
                }),
            )
            .await,
        );
        assert_matches(
            &r["account"],
            &json!({ "login": "bob", "owners": ["acme", "tools"], "scopes": ["repo"], "isDefault": true }),
        );
        let stored = rig.tokens.get(HOST, "bob").expect("stored");
        assert_eq!(
            stored
                .password
                .as_ref()
                .map(gitaverse_kernel::Secret::expose),
            Some(BOB_TOKEN)
        );
        eventually(|| rig.saw("account.connected")).await;
        assert_eq!(
            rig.payload_of("account.connected"),
            Some(json!({ "account": r["account"] }))
        );
        assert!(!r.to_string().contains(BOB_TOKEN));
        assert!(!rig.everything().contains(BOB_TOKEN));
        rig.dispose().await;
    });
}

#[test]
fn a_rejected_token_is_auth_failed_and_appears_in_no_error_event_or_log() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let bad = "fake-token-wrong-9999";
        let r = rig
            .call(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": bad }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::AuthFailed);
        assert!(!format!("{r:?}").contains(bad));
        assert!(
            !serde_json::to_string(&r.as_ref().unwrap_err())
                .unwrap()
                .contains(bad)
        );
        assert!(!rig.everything().contains(bad));
        assert_eq!(rig.tokens.len(), 0);
        assert_eq!(
            must(rig.call("hosting.account.list", json!({})).await)["accounts"],
            json!([])
        );
        rig.dispose().await;
    });
}

#[test]
fn an_unknown_provider_is_not_found_and_a_failing_provider_surfaces_its_error() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let r = rig
            .call(
                "hosting.account.connect",
                json!({ "providerId": "nope", "token": BOB_TOKEN }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        rig.world.fail_next(
            "*",
            AppError::new(ErrorCode::Io, Message::new("x", "down")).retryable(true),
            1,
        );
        let r = rig
            .call(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": BOB_TOKEN }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::Io);
        assert!(r.unwrap_err().retryable);
        rig.dispose().await;
    });
}

#[test]
fn hosting_account_connect_refuses_bad_parameters_at_the_boundary() {
    let owners: Vec<String> = (0..101).map(|i| format!("o{i}")).collect();
    let rows: Vec<(&str, Value)> = vec![
        ("token too short", json!({ "token": "short" })),
        (
            "token with whitespace",
            json!({ "token": "fake token with spaces" }),
        ),
        (
            "token with a newline",
            json!({ "token": "fake-token\n-0001" }),
        ),
        (
            "token with a NUL",
            json!({ "token": "fake-token\u{0}-0001" }),
        ),
        ("empty provider id", json!({ "providerId": "" })),
        ("provider id with a slash", json!({ "providerId": "a/b" })),
        (
            "provider id starting with a digit",
            json!({ "providerId": "1fake" }),
        ),
        ("host with a path", json!({ "host": "fake.example/evil" })),
        (
            "host with credentials",
            json!({ "host": "me:pw@fake.example" }),
        ),
        (
            "base URL with credentials",
            json!({ "baseUrl": "https://me:secret-pass@ghe.example/api/v3" }),
        ),
        (
            "base URL with a user name only",
            json!({ "baseUrl": "https://me@ghe.example/api/v3" }),
        ),
        (
            "base URL with another scheme",
            json!({ "baseUrl": "ftp://ghe.example" }),
        ),
        (
            "base URL that is not a URL",
            json!({ "baseUrl": "ghe.example" }),
        ),
        (
            "base URL with whitespace",
            json!({ "baseUrl": "https://ghe.example/a b" }),
        ),
        (
            "owner with a control character",
            json!({ "owners": ["ac\nme"] }),
        ),
        ("too many owners", json!({ "owners": owners })),
        ("unexpected type", json!({ "makeDefault": "yes" })),
    ];
    for (name, bad) in rows {
        run(|spawn| async move {
            let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
            let mut params = json!({ "providerId": "fake", "token": BOB_TOKEN });
            for (k, v) in bad.as_object().unwrap() {
                params[k] = v.clone();
            }
            let r = rig.call("hosting.account.connect", params).await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{name}");
            assert!(rig.world.calls().is_empty(), "{name}");
            assert!(!rig.everything().contains(BOB_TOKEN), "{name}");
            rig.dispose().await;
        });
    }
}

#[test]
fn a_token_that_fails_validation_is_still_never_echoed_back() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let sneaky = "fake token with a space 0001";
        let r = rig
            .call(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": sneaky }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        assert!(
            !serde_json::to_string(&r.unwrap_err())
                .unwrap()
                .contains("with a space")
        );
        rig.dispose().await;
    });
}

#[test]
fn service_level_validation_answers_invalid_argument() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let r = rig
            .call(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": BOB_TOKEN, "host": "bad host!" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn hosting_account_update_changes_owners_and_the_display_name_and_emits_account_updated() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = must(
            rig.call(
                "hosting.account.update",
                json!({
                    "accountId": account_id_of("ann"),
                    "owners": ["acme"],
                    "displayName": "Ann (work)",
                }),
            )
            .await,
        );
        assert_matches(
            &r["account"],
            &json!({ "owners": ["acme"], "displayName": "Ann (work)" }),
        );
        eventually(|| rig.saw("account.updated")).await;
        let r = rig
            .call(
                "hosting.account.update",
                json!({ "accountId": "fake:nowhere:x", "owners": [] }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn hosting_account_set_default_moves_the_default_between_accounts_of_one_host() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        must(
            rig.call(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": BOB_TOKEN }),
            )
            .await,
        );
        let r = must(
            rig.call(
                "hosting.account.setDefault",
                json!({ "accountId": account_id_of("bob") }),
            )
            .await,
        );
        assert_matches(&r["account"], &json!({ "login": "bob", "isDefault": true }));
        let list = must(rig.call("hosting.account.list", json!({})).await);
        let defaults: Vec<&str> = list["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["isDefault"] == json!(true))
            .map(|a| a["login"].as_str().unwrap())
            .collect();
        assert_eq!(defaults, ["bob"]);
        let r = rig
            .call("hosting.account.setDefault", json!({ "accountId": "x" }))
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn hosting_account_disconnect_erases_the_token_and_emits_account_disconnected() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        assert_eq!(rig.tokens.len(), 1);
        let r = must(
            rig.call(
                "hosting.account.disconnect",
                json!({ "accountId": account_id_of("ann") }),
            )
            .await,
        );
        assert_eq!(r, Value::Null);
        assert_eq!(rig.tokens.len(), 0);
        eventually(|| rig.saw("account.disconnected")).await;
        assert_eq!(
            rig.payload_of("account.disconnected"),
            Some(json!({ "id": account_id_of("ann"), "providerId": "fake", "host": HOST }))
        );
        let r = rig
            .call(
                "hosting.account.disconnect",
                json!({ "accountId": account_id_of("ann") }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn hosting_account_user_verifies_the_stored_token_against_the_provider() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = must(
            rig.call(
                "hosting.account.user",
                json!({ "accountId": account_id_of("ann") }),
            )
            .await,
        );
        assert_eq!(r["user"], json!({ "login": "ann", "name": "Ann A" }));
        // The stored token is revoked on the server: the next call is AuthFailed.
        rig.world.remove_token(ANN_TOKEN);
        let r = rig
            .call(
                "hosting.account.user",
                json!({ "accountId": account_id_of("ann") }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::AuthFailed);
        let r = rig
            .call("hosting.account.user", json!({ "accountId": "nope" }))
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn account_events_reach_every_connection_not_only_the_one_that_made_the_change() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let other = rig.connect();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(0_usize));
        let s = std::sync::Arc::clone(&seen);
        let _listener = other.on::<gitaverse_api_hosting::events::AccountConnected>(move |_| {
            *s.lock().unwrap() += 1;
        });
        must(
            rig.call(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": ANN_TOKEN }),
            )
            .await,
        );
        eventually(|| *seen.lock().unwrap() == 1).await;
        rig.dispose().await;
    });
}

// --- OAuth ------------------------------------------------------------------------------------

#[test]
fn start_answers_with_the_flow_info_the_outcome_arrives_as_correlated_events() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        rig.http
            .route(post(&oauth_endpoints().token_url), token_json(ANN_TOKEN));
        let r = must(
            rig.call(
                "hosting.oauth.start",
                json!({ "providerId": "fake", "owners": ["acme"] }),
            )
            .await,
        );
        let info = r["flow"].clone();
        assert_matches(
            &info,
            &json!({ "kind": "pkce", "providerId": "fake", "host": HOST }),
        );
        let url = str_of(&info["authorizeUrl"]);
        assert_eq!(
            query_param(&url, "code_challenge_method").as_deref(),
            Some("S256")
        );
        assert_eq!(
            query_param(&url, "client_id").as_deref(),
            Some("fake-client-id")
        );
        // `oauth.started` carries the same info, keyed by flowId.
        eventually(|| rig.saw("oauth.started")).await;
        assert_eq!(
            rig.payload_of("oauth.started"),
            Some(json!({ "info": info }))
        );
        assert_eq!(
            must(rig.call("hosting.oauth.active", json!({})).await)["flows"],
            json!([info])
        );

        let page = rig.loopback.last().deliver(&[
            (
                "state",
                query_param(&url, "state").unwrap_or_default().as_str(),
            ),
            ("code", "fake-code-1"),
        ]);
        assert_eq!(page.await.unwrap().outcome, LoopbackOutcome::Success);
        eventually(|| rig.saw("oauth.completed")).await;
        let accounts = must(rig.call("hosting.account.list", json!({})).await);
        assert_eq!(
            rig.payload_of("oauth.completed"),
            Some(json!({ "flowId": info["flowId"], "accountId": accounts["accounts"][0]["id"] }))
        );
        assert_matches(
            &accounts["accounts"][0],
            &json!({ "login": "ann", "auth": "oauth", "owners": ["acme"] }),
        );
        assert_eq!(
            must(rig.call("hosting.oauth.active", json!({})).await)["flows"],
            json!([])
        );
        assert!(!rig.everything().contains(ANN_TOKEN));
        assert!(!rig.everything().contains("fake-code-1"));
        rig.dispose().await;
    });
}

#[test]
fn concurrent_flows_are_told_apart_by_flow_id() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        rig.http
            .route(post(&oauth_endpoints().token_url), token_json(ANN_TOKEN));
        let a = must(
            rig.call("hosting.oauth.start", json!({ "providerId": "fake" }))
                .await,
        )["flow"]
            .clone();
        let listener_a = rig.loopback.last();
        let b = must(
            rig.call("hosting.oauth.start", json!({ "providerId": "fake" }))
                .await,
        )["flow"]
            .clone();
        assert_ne!(a["flowId"], b["flowId"]);
        assert_eq!(
            must(rig.call("hosting.oauth.active", json!({})).await)["flows"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            must(
                rig.call("hosting.oauth.cancel", json!({ "flowId": b["flowId"] }))
                    .await
            ),
            json!({ "cancelled": true })
        );
        let state_a = query_param(&str_of(&a["authorizeUrl"]), "state").unwrap_or_default();
        drop(listener_a.deliver(&[("state", state_a.as_str()), ("code", "fake-code-0042")]));
        eventually(|| rig.saw("oauth.completed")).await;
        eventually(|| rig.saw("oauth.failed")).await;
        let outcomes: Vec<(String, Value)> = rig
            .events()
            .into_iter()
            .filter(|(n, _)| n == "oauth.completed" || n == "oauth.failed")
            .map(|(n, p)| (n, p["flowId"].clone()))
            .collect();
        assert!(outcomes.contains(&("oauth.failed".to_owned(), b["flowId"].clone())));
        assert!(outcomes.contains(&("oauth.completed".to_owned(), a["flowId"].clone())));
        assert_matches(
            &rig.payload_of("oauth.failed").unwrap(),
            &json!({ "code": "Cancelled" }),
        );
        rig.dispose().await;
    });
}

#[test]
fn the_device_flow_shows_the_user_code_and_finishes_through_events() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let endpoints = oauth_endpoints();
        rig.http.route(
            post(endpoints.device_authorization_url.as_deref().unwrap()),
            json_response(
                200,
                &json!({
                    "device_code": "fake-device-code",
                    "user_code": "WDJB-MJHT",
                    "verification_uri": format!("https://{HOST}/device"),
                    "expires_in": 900,
                    "interval": 5,
                }),
            ),
        );
        rig.http
            .route(post(&endpoints.token_url), token_json(ANN_TOKEN));
        let r = must(
            rig.call(
                "hosting.oauth.start",
                json!({ "providerId": "fake", "flow": "device" }),
            )
            .await,
        );
        assert_matches(
            &r["flow"],
            &json!({
                "kind": "device",
                "userCode": "WDJB-MJHT",
                "verificationUri": format!("https://{HOST}/device"),
            }),
        );
        assert!(r["flow"].get("authorizeUrl").is_none());
        advance(&rig.session.clock, 5000).await;
        eventually(|| rig.saw("oauth.completed")).await;
        assert!(!format!("{:?}", rig.events()).contains("fake-device-code"));
        rig.dispose().await;
    });
}

#[test]
fn a_denied_consent_is_reported_as_oauth_failed_with_its_reason() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let info = must(
            rig.call("hosting.oauth.start", json!({ "providerId": "fake" }))
                .await,
        )["flow"]
            .clone();
        let state = query_param(&str_of(&info["authorizeUrl"]), "state").unwrap_or_default();
        drop(
            rig.loopback
                .last()
                .deliver(&[("state", state.as_str()), ("error", "access_denied")]),
        );
        eventually(|| rig.saw("oauth.failed")).await;
        assert_eq!(
            rig.payload_of("oauth.failed"),
            Some(json!({ "flowId": info["flowId"], "code": "AuthFailed", "reason": "denied" }))
        );
        rig.dispose().await;
    });
}

#[test]
fn cancel_of_an_unknown_flow_is_false_unknown_providers_and_missing_oauth_are_errors() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        assert_eq!(
            must(
                rig.call("hosting.oauth.cancel", json!({ "flowId": "nope" }))
                    .await
            ),
            json!({ "cancelled": false })
        );
        let r = rig
            .call("hosting.oauth.start", json!({ "providerId": "nope" }))
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        let r = rig
            .call(
                "hosting.oauth.start",
                json!({ "providerId": "fake", "flow": "telepathy" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn a_failing_listener_is_reported_both_as_the_error_and_as_an_event() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        *rig.loopback.fail_listen.lock().unwrap() =
            Some(AppError::new(ErrorCode::Io, Message::new("x", "no port")));
        let r = rig
            .call(
                "hosting.oauth.start",
                json!({ "providerId": "fake", "flow": "pkce" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::Io);
        eventually(|| rig.saw("oauth.failed")).await;
        rig.dispose().await;
    });
}

// --- repositories, forks and keys of an account -----------------------------------------------

#[test]
fn hosting_repo_list_passes_the_filters_and_paginates() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        for i in 0..5 {
            rig.world.add_repo("ann", &format!("r{i}"), |_| {});
        }
        let first = must(
            rig.call(
                "hosting.repo.list",
                json!({ "accountId": account_id_of("ann"), "affiliation": "mine", "perPage": 2 }),
            )
            .await,
        );
        assert_eq!(first["items"].as_array().unwrap().len(), 2);
        assert_eq!(first["nextCursor"], json!("2"));
        assert_eq!(
            rig.world.calls_of("repos")[0].args[0],
            json!({ "affiliation": "mine", "perPage": 2 })
        );
        let mut seen: Vec<String> = first["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| str_of(&r["id"]["name"]))
            .collect();
        let mut cursor = first["nextCursor"].clone();
        while !cursor.is_null() {
            let p = must(
                rig.call(
                    "hosting.repo.list",
                    json!({
                        "accountId": account_id_of("ann"),
                        "affiliation": "mine",
                        "perPage": 2,
                        "cursor": cursor,
                    }),
                )
                .await,
            );
            seen.extend(
                p["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| str_of(&r["id"]["name"])),
            );
            cursor = p["nextCursor"].clone();
        }
        assert_eq!(seen, ["r0", "r1", "r2", "r3", "r4"]);
        rig.dispose().await;
    });
}

#[test]
fn hosting_repo_list_refuses_a_bad_page_size_and_cursor_at_the_boundary() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        for bad in [
            json!({ "perPage": 0 }),
            json!({ "perPage": 101 }),
            json!({ "perPage": 1.5 }),
            json!({ "cursor": "" }),
        ] {
            let mut params = json!({ "accountId": account_id_of("ann") });
            for (k, v) in bad.as_object().unwrap() {
                params[k] = v.clone();
            }
            let r = rig.call("hosting.repo.list", params).await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{bad}");
        }
        let r = rig
            .call(
                "hosting.repo.list",
                json!({ "accountId": account_id_of("ann"), "cursor": "x" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn hosting_repo_get_addresses_owner_name_on_the_account_host() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = must(
            rig.call(
                "hosting.repo.get",
                json!({ "accountId": account_id_of("ann"), "owner": "acme", "name": "app" }),
            )
            .await,
        );
        assert_matches(
            &r["repo"],
            &json!({
                "id": base_id_json(),
                "description": "The app",
                "private": false,
                "defaultBranch": "main",
                "httpsCloneUrl": ORIGIN_URL,
            }),
        );
        let r = rig
            .call(
                "hosting.repo.get",
                json!({ "accountId": account_id_of("ann"), "owner": "x", "name": "y" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        for bad in [
            json!({ "name": "a/b" }),
            json!({ "name": ".." }),
            json!({ "owner": "" }),
            json!({ "name": "a\nb" }),
        ] {
            let mut params =
                json!({ "accountId": account_id_of("ann"), "owner": "acme", "name": "app" });
            for (k, v) in bad.as_object().unwrap() {
                params[k] = v.clone();
            }
            let r = rig.call("hosting.repo.get", params).await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{bad}");
        }
        rig.dispose().await;
    });
}

#[test]
fn hosting_repo_create_creates_in_the_user_namespace_or_an_organisation_duplicates_are_refused() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let mine = must(
            rig.call(
                "hosting.repo.create",
                json!({
                    "accountId": account_id_of("ann"),
                    "name": "tool",
                    "private": true,
                    "description": "Ünïcode 🚀 description",
                    "initialize": true,
                }),
            )
            .await,
        );
        assert_matches(
            &mine["repo"],
            &json!({
                "id": { "owner": "ann", "name": "tool" },
                "private": true,
                "description": "Ünïcode 🚀 description",
            }),
        );
        let org = must(
            rig.call(
                "hosting.repo.create",
                json!({
                    "accountId": account_id_of("ann"),
                    "name": "tool",
                    "owner": "acme",
                    "private": false,
                }),
            )
            .await,
        );
        assert_eq!(
            org["repo"]["id"],
            json!({ "host": HOST, "owner": "acme", "name": "tool" })
        );
        let dup = rig
            .call(
                "hosting.repo.create",
                json!({ "accountId": account_id_of("ann"), "name": "tool", "private": true }),
            )
            .await;
        assert_eq!(code(&dup), ErrorCode::PreconditionFailed);
        assert_eq!(reason(&dup).as_deref(), Some("alreadyExists"));
        let r = rig
            .call(
                "hosting.repo.create",
                json!({ "accountId": account_id_of("ann"), "name": "x" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn hosting_fork_create_and_hosting_fork_list() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let f = must(
            rig.call(
                "hosting.fork.create",
                json!({ "accountId": account_id_of("ann"), "owner": "acme", "name": "app" }),
            )
            .await,
        );
        assert_matches(
            &f["repo"],
            &json!({ "id": { "owner": "ann", "name": "app" }, "fork": true, "parent": base_id_json() }),
        );
        let named = must(
            rig.call(
                "hosting.fork.create",
                json!({
                    "accountId": account_id_of("ann"),
                    "owner": "acme",
                    "name": "app",
                    "forkOwner": "tools",
                    "forkName": "app2",
                }),
            )
            .await,
        );
        assert_eq!(
            named["repo"]["id"],
            json!({ "host": HOST, "owner": "tools", "name": "app2" })
        );
        let list = must(
            rig.call(
                "hosting.fork.list",
                json!({ "accountId": account_id_of("ann"), "owner": "acme", "name": "app" }),
            )
            .await,
        );
        let mut owners: Vec<String> = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| str_of(&r["id"]["owner"]))
            .collect();
        owners.sort();
        assert_eq!(owners, ["ann", "tools"]);
        let r = rig
            .call(
                "hosting.fork.create",
                json!({ "accountId": account_id_of("ann"), "owner": "acme", "name": "app" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::PreconditionFailed);
        rig.dispose().await;
    });
}

#[test]
fn hosting_ssh_key_upload_validates_the_key_line_and_forwards_title_and_key() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let key =
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFakeFakeFakeFakeFakeFakeFakeFakeFake me@laptop";
        let r = must(
            rig.call(
                "hosting.sshKey.upload",
                json!({ "accountId": account_id_of("ann"), "title": "Laptop", "publicKey": key }),
            )
            .await,
        );
        assert_eq!(r, json!({ "id": "1", "title": "Laptop" }));
        assert_eq!(
            rig.world.state().ssh_keys[0],
            ("ann".to_owned(), "Laptop".to_owned(), key.to_owned())
        );
        let r = rig
            .call(
                "hosting.sshKey.upload",
                json!({ "accountId": account_id_of("ann"), "title": "Laptop", "publicKey": key }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::PreconditionFailed);
        let two_lines = format!("{key}\nssh-rsa AAAA other");
        for bad in [
            "",
            "not a key",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            two_lines.as_str(),
            "ssh-ed25519",
        ] {
            let r = rig
                .call(
                    "hosting.sshKey.upload",
                    json!({ "accountId": account_id_of("ann"), "title": "x", "publicKey": bad }),
                )
                .await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{bad}");
        }
        rig.dispose().await;
    });
}

#[test]
fn every_account_scoped_method_answers_not_found_for_an_unknown_account() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let probes = [
            ("hosting.repo.list", json!({})),
            ("hosting.repo.get", json!({ "owner": "a", "name": "b" })),
            (
                "hosting.repo.create",
                json!({ "name": "x", "private": false }),
            ),
            ("hosting.fork.list", json!({ "owner": "a", "name": "b" })),
            ("hosting.fork.create", json!({ "owner": "a", "name": "b" })),
            (
                "hosting.sshKey.upload",
                json!({ "title": "t", "publicKey": "ssh-ed25519 AAAAFakeKeyData0000 c" }),
            ),
            ("hosting.account.user", json!({})),
        ];
        for (method, mut params) in probes {
            params["accountId"] = json!("fake:nowhere:ghost");
            let r = rig.call(method, params).await;
            assert_eq!(code(&r), ErrorCode::NotFound, "{method}");
        }
        rig.dispose().await;
    });
}
