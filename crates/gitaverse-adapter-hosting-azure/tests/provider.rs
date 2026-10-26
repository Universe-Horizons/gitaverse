//! Port of `provider.test.ts`: the current user, authentication headers, host matching,
//! self-hosted servers, `upload_ssh_key`, call options and the provider factory.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_adapter_hosting_azure::{
    AzureProviderFactory, AzureProviderOptions, create_azure_provider,
};
use gitaverse_hosting_common::web::base64;
use gitaverse_kernel::{CallOptions, CancellationToken};
use gitaverse_ports::{
    HostedRepoId, HostedUser, HostingProviderPort, HttpClientPort, ProviderContext,
    ProviderFactory, RemotePathInput, RemotePathMatch, RemoteScheme,
};
use gitaverse_testing::FakeHttpResponse;
use smol::block_on;
use support::fake_azure::SignIn;
use support::{
    FAKE_TOKEN, FailingToken, HangingHttp, Make, SequenceToken, StaticToken, TestClock, Token,
    code, make_harness, must, none, repo, with_cancel,
};

fn basic(token: &str) -> String {
    format!("Basic {}", base64(format!(":{token}").as_bytes()))
}

#[test]
fn returns_the_authenticated_identity_sign_in_name_as_login() {
    block_on(async {
        let h = make_harness();
        assert_eq!(
            must(h.provider.current_user(&none()).await),
            HostedUser {
                login: "ada@example.com".into(),
                name: Some("Ada Lovelace".into()),
                avatar_url: None,
            }
        );
        must(h.provider.current_user(&none()).await);
        // Cached per connection.
        assert_eq!(h.azure.count("GET", |p| p.ends_with("connectionData")), 1);
    });
}

#[test]
fn is_auth_failed_without_a_token_and_with_a_refused_token() {
    block_on(async {
        let h = make_harness();
        assert_eq!(
            code(&h.anonymous().current_user(&none()).await),
            "AuthFailed"
        );
        assert!(h.http.requests().is_empty());
        assert_eq!(
            code(&h.with_token("wrong").current_user(&none()).await),
            "AuthFailed"
        );
    });
}

#[test]
fn treats_the_anonymous_identity_azure_returns_for_unknown_tokens_as_auth_failed() {
    block_on(async {
        let h = make_harness();
        h.azure.inject(
            |_, p| p.ends_with("connectionData"),
            || {
                Some(FakeHttpResponse::status(200).body(
                    r#"{"authenticatedUser":{"id":"00000000-0000-0000-0000-000000000000","descriptor":"Microsoft.TeamFoundation.Identity;S-1-0-0"},"instanceId":"x"}"#,
                ))
            },
            true,
        );
        assert_eq!(code(&h.provider.current_user(&none()).await), "AuthFailed");
    });
}

#[test]
fn reports_malformed_connection_data() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |_, p| p.ends_with("connectionData"),
            200,
            r#"{"authenticatedUser":{"id":"1"}}"#,
            true,
        );
        assert_eq!(code(&h.provider.current_user(&none()).await), "ParseError");
    });
}

#[test]
fn turns_the_203_sign_in_page_and_302_redirects_azure_gives_for_bad_pats_into_auth_failed() {
    block_on(async {
        let h = make_harness();
        h.azure.state().sign_in = SignIn::Html203;
        assert_eq!(
            code(&h.with_token("bad").repo(&repo(), &none()).await),
            "AuthFailed"
        );
        h.azure.state().sign_in = SignIn::Redirect302;
        assert_eq!(
            code(&h.with_token("bad").repo(&repo(), &none()).await),
            "AuthFailed"
        );
    });
}

#[test]
fn propagates_a_vanished_stored_token() {
    block_on(async {
        let h = make_harness();
        let p = h.make_with(Arc::new(FailingToken), None, None, None);
        assert_eq!(code(&p.repo(&repo(), &none()).await), "AuthFailed");
        assert!(h.http.requests().is_empty());
    });
}

#[test]
fn sends_pats_as_basic_and_entra_tokens_as_bearer_anonymous_requests_without_credentials() {
    block_on(async {
        let h = make_harness();
        let _ = h.provider.repo(&repo(), &none()).await;
        assert_eq!(
            h.azure.log()[0].header("authorization"),
            Some(basic(FAKE_TOKEN).as_str())
        );
        let jwt = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln";
        h.azure.state().token = Some(jwt.into());
        must(h.with_token(jwt).repo(&repo(), &none()).await);
        assert_eq!(
            h.azure.log().last().unwrap().header("authorization"),
            Some(format!("Bearer {jwt}").as_str())
        );
        h.azure.state().public_reads = true;
        must(h.anonymous().repo(&repo(), &none()).await);
        assert_eq!(h.azure.log().last().unwrap().header("authorization"), None);
    });
}

#[test]
fn refreshes_the_token_on_every_request() {
    block_on(async {
        let h = make_harness();
        let tokens = SequenceToken(
            Mutex::new(VecDeque::from(["first".to_owned(), "second".to_owned()])),
            "last".into(),
        );
        let p = h.make_with(Arc::new(tokens), None, None, None);
        h.azure.state().token = Some("second".into());
        let _ = p.repo(&repo(), &none()).await;
        must(p.repo(&repo(), &none()).await);
        let seen: Vec<Option<String>> = h
            .azure
            .log()
            .iter()
            .map(|l| l.header("authorization").map(str::to_owned))
            .collect();
        assert_eq!(seen, [Some(basic("first")), Some(basic("second"))]);
    });
}

#[test]
fn never_exposes_the_token_in_errors_or_logs() {
    block_on(async {
        let h = make_harness();
        let _guard = h.logger.install();
        let r = h
            .with_token("super-secret-pat-123")
            .repo(&repo(), &none())
            .await;
        let text = format!(
            "{}{}",
            serde_json::to_string(&r.err()).unwrap(),
            serde_json::to_string(&h.logger.records()).unwrap()
        );
        assert!(!text.contains("super-secret-pat-123"));
        assert!(!text.contains("c3VwZXItc2VjcmV0"));
    });
}

#[test]
fn serves_the_host_it_was_created_for_and_every_saas_spelling_for_dev_azure_com() {
    let h = make_harness();
    for host in [
        "dev.azure.com",
        "DEV.AZURE.COM",
        "ssh.dev.azure.com",
        "acme.visualstudio.com",
    ] {
        assert!(h.provider.matches(host), "{host}");
    }
    for host in ["github.com", "tfs.example.com", "no-such-host.invalid"] {
        assert!(!h.provider.matches(host), "{host}");
    }
    assert_eq!(h.provider.id(), "azure");
}

#[test]
fn a_server_connection_matches_only_its_own_host() {
    let h = make_harness();
    let server = h.make(Make {
        host: Some("tfs.example.com:8443".into()),
        base_url: Some("https://tfs.example.com:8443/tfs".into()),
        ..Make::default()
    });
    assert!(server.matches("TFS.example.com:8443"));
    assert!(!server.matches("dev.azure.com"));
}

#[test]
fn uses_the_base_url_as_api_root_and_ids_with_the_server_host() {
    block_on(async {
        let h = make_harness();
        h.route_server("https://tfs.example.com/tfs");
        let server = h.make(Make {
            host: Some("tfs.example.com".into()),
            base_url: Some("https://tfs.example.com/tfs".into()),
            ..Make::default()
        });
        let id = HostedRepoId {
            host: "tfs.example.com".into(),
            owner: "acme/Web".into(),
            name: "app".into(),
        };
        let r = must(server.repo(&id, &none()).await);
        assert!(
            h.http
                .requests()
                .last()
                .unwrap()
                .url
                .starts_with("https://tfs.example.com/tfs/acme/Web/_apis/git/repositories/app")
        );
        assert_eq!(r.id.host, "tfs.example.com");
        // The server states its own web URL.
        assert_eq!(r.web_url, "https://dev.azure.com/acme/Web/_git/app");
    });
}

#[test]
fn upload_ssh_key_is_unsupported_and_says_which_feature() {
    block_on(async {
        let h = make_harness();
        let r = h
            .provider
            .upload_ssh_key("laptop", "ssh-ed25519 AAAA", &none())
            .await;
        assert_eq!(code(&r), "Unsupported");
        assert_eq!(
            r.unwrap_err()
                .details()
                .get("feature")
                .and_then(|v| v.as_str()),
            Some("uploadSshKey")
        );
        assert!(h.http.requests().is_empty());
    });
}

#[test]
fn passes_the_signal_on_so_an_abort_during_the_request_is_cancelled() {
    block_on(async {
        let h = make_harness();
        let cancel = CancellationToken::new();
        let during = cancel.clone();
        h.azure.inject(
            |_, _| true,
            move || {
                during.cancel();
                None
            },
            true,
        );
        assert_eq!(
            code(&h.provider.repo(&repo(), &with_cancel(&cancel)).await),
            "Cancelled"
        );
    });
}

#[test]
fn reports_timeout_when_the_deadline_passes() {
    block_on(async {
        let h = make_harness();
        // The immediate clock fires the deadline timer at once, before the (never ending)
        // request completes.
        let ctx = ProviderContext {
            http: Arc::new(HangingHttp) as Arc<dyn HttpClientPort>,
            clock: h.clock.port(),
            host: "dev.azure.com".into(),
            base_url: None,
            token: Arc::new(StaticToken(Some(FAKE_TOKEN.into()))),
        };
        let p = create_azure_provider(&ctx, AzureProviderOptions::default());
        let opts = CallOptions {
            timeout: Some(Duration::from_millis(5)),
            ..CallOptions::default()
        };
        assert_eq!(code(&p.repo(&repo(), &opts).await), "Timeout");
        assert!(matches!(h.clock, TestClock::Immediate(_)));
    });
}

#[test]
fn describes_the_provider() {
    let f = AzureProviderFactory::new();
    assert_eq!(f.id(), "azure");
    assert_eq!(f.display_name(), "Azure DevOps");
    assert!(f.default_hosts().iter().any(|h| h == "dev.azure.com"));
    assert!(f.matches("dev.azure.com"));
    assert!(!f.matches("github.com"));
}

#[test]
fn parses_remote_paths() {
    let f = AzureProviderFactory::new();
    assert_eq!(
        f.parse_remote_path(&RemotePathInput {
            host: "dev.azure.com".into(),
            path: "acme/Web/_git/app".into(),
            scheme: RemoteScheme::Https,
        }),
        RemotePathMatch::Repo(HostedRepoId {
            host: "dev.azure.com".into(),
            owner: "acme/Web".into(),
            name: "app".into(),
        })
    );
}

#[test]
fn offers_entra_id_oauth_with_pkce_and_device_flow_for_the_saas_only() {
    let f = AzureProviderFactory::new();
    let o = f.oauth("dev.azure.com", None).unwrap();
    assert_eq!(o.pkce, Some(true));
    assert_eq!(
        o.scopes,
        [
            "499b84ac-1321-427f-aa17-267ca6975798/.default",
            "offline_access"
        ]
    );
    assert!(
        o.authorize_url
            .starts_with("https://login.microsoftonline.com/")
    );
    assert!(o.device_authorization_url.unwrap().ends_with("devicecode"));
    assert!(f.oauth("tfs.example.com", None).is_none());
    assert!(
        f.oauth("dev.azure.com", Some("https://tfs.example.com/tfs"))
            .is_none()
    );
}

#[test]
fn creates_a_provider_from_a_context() {
    let h = make_harness();
    let p = AzureProviderFactory::new().create(ProviderContext {
        http: Arc::clone(&h.http) as Arc<dyn HttpClientPort>,
        clock: h.clock.port(),
        host: "dev.azure.com".into(),
        base_url: None,
        token: Arc::new(StaticToken(None)),
    });
    assert_eq!(p.id(), "azure");
    let _ = Token::Default;
}
