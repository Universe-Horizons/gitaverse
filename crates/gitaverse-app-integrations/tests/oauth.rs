//! Port of `integrations/oauth.test.ts`: the PKCE helpers and `OAuthService` (authorization code
//! with PKCE over the scripted loopback listener, flow selection, the device flow on fake time,
//! token refresh). TS `sleep` is crate-internal: its test is in `src/oauth_tests.rs`.
//!
//! TS `flow.result` is a promise that runs on its own; here [`OAuthFlow::result`] is the flow,
//! driven by the test (`Driven` polls it while the fake clock moves).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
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

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gitaverse_app_integrations::{
    AccountConnector, ConnectAccountRequest, HostingAccount, OAuthClient, OAuthEvent,
    OAuthFlowInfo, OAuthFlowKind, OAuthService, OAuthServiceDeps, OAuthStartRequest, create_pkce,
    pkce_challenge, safe_equal, with_query,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, LogLevel, Message, Result,
    Secret, TimerSource,
};
use gitaverse_ports::{HttpBody, HttpMethod, HttpRequest, LoopbackOutcome, OAuthEndpoints};
use gitaverse_testing::{FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer};
use serde_json::{Map, Value, json};
use support::{
    ANN_TOKEN, Driven, FakeFactoryOptions, FakeLoopback, Harness, HarnessOptions, SequenceRandom,
    ann_token, block, code_of, fake_provider_factory, harness, lock, must, reason_of,
};

fn endpoints() -> OAuthEndpoints {
    OAuthEndpoints {
        authorize_url: "https://fake.example/login/oauth/authorize".into(),
        token_url: "https://fake.example/login/oauth/access_token".into(),
        device_authorization_url: Some("https://fake.example/login/device/code".into()),
        scopes: vec!["repo".into(), "read:user".into()],
        scope_separator: None,
        pkce: None,
    }
}

const CLIENT_ID: &str = "fake-client-id";
const TOKEN_URL: &str = "https://fake.example/login/oauth/access_token";
const DEVICE_URL: &str = "https://fake.example/login/device/code";

struct Setup {
    h: Harness,
    loopback: Arc<FakeLoopback>,
    random: Arc<SequenceRandom>,
    service: OAuthService,
    events: Arc<Mutex<Vec<String>>>,
    _listener: gitaverse_kernel::Release,
}

#[derive(Default)]
struct SetupOptions {
    no_loopback: bool,
    /// `Some(None)`: the provider has no OAuth.
    oauth: Option<Option<OAuthEndpoints>>,
    no_client: bool,
    client_secret: bool,
}

fn setup(o: SetupOptions) -> Setup {
    let h = harness(HarnessOptions {
        oauth: o.oauth.unwrap_or_else(|| Some(endpoints())),
        ..HarnessOptions::default()
    });
    let loopback = Arc::new(FakeLoopback::new());
    let random = Arc::new(SequenceRandom::default());
    let no_client = o.no_client;
    let client_secret = o.client_secret;
    let service = OAuthService::new(OAuthServiceDeps {
        http: Arc::clone(&h.http) as _,
        clock: Arc::new(h.clock.clone()),
        random: Arc::clone(&random) as _,
        registry: h.registry.clone(),
        accounts: Arc::new(h.accounts.clone()),
        clients: Arc::new(move |provider_id: &str, _host: &str| {
            (!no_client && provider_id == "fake").then(|| OAuthClient {
                client_id: CLIENT_ID.into(),
                client_secret: client_secret.then(|| Secret::new("fake-client-secret")),
            })
        }),
        loopback: (!o.no_loopback).then(|| Arc::clone(&loopback) as _),
        timeout: Some(std::time::Duration::from_mins(1)),
        redirect_path: None,
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let listener = service.events.on(move |e| {
        let line = match e {
            OAuthEvent::Started { info } => format!(
                "started {}",
                if info.kind() == OAuthFlowKind::Pkce {
                    "pkce"
                } else {
                    "device"
                }
            ),
            OAuthEvent::Completed { account_id, .. } => format!("completed {account_id}"),
            OAuthEvent::Failed { code, reason, .. } => match reason {
                Some(r) => format!("failed {code} {r}"),
                None => format!("failed {code}"),
            },
        };
        lock(&sink).push(line);
    });
    Setup {
        h,
        loopback,
        random,
        service,
        events,
        _listener: listener,
    }
}

impl Setup {
    fn events(&self) -> Vec<String> {
        lock(&self.events).clone()
    }

    fn start(&self, req: OAuthStartRequest) -> Result<gitaverse_app_integrations::OAuthFlow> {
        block(self.service.start(&req, &CallOptions::default()))
    }

    fn now(&self) -> u64 {
        u64::try_from(self.h.clock.now().as_millis()).unwrap()
    }
}

fn fake() -> OAuthStartRequest {
    OAuthStartRequest {
        provider_id: "fake".into(),
        ..OAuthStartRequest::default()
    }
}

fn decode(s: &str) -> String {
    let s = s.replace('+', " ");
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() + 1 {
            if let Some(v) = b
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

fn params(text: &str) -> BTreeMap<String, String> {
    text.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

fn body_of(req: &HttpRequest) -> BTreeMap<String, String> {
    match &req.body {
        Some(HttpBody::Text(t)) => params(t),
        Some(HttpBody::Bytes(b)) => params(&String::from_utf8_lossy(b)),
        None => BTreeMap::new(),
    }
}

fn query(url: &str) -> BTreeMap<String, String> {
    url.split_once('?')
        .map(|(_, q)| params(q))
        .unwrap_or_default()
}

fn json_response(status: u16, body: &Value) -> FakeHttpResponse {
    FakeHttpResponse::status(status)
        .header("content-type", "application/json")
        .body(body.to_string())
}

fn token_json(access: &str, extra: &Value) -> FakeHttpResponse {
    let mut body =
        json!({ "access_token": access, "token_type": "bearer", "scope": "repo,read:user" });
    if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            b.insert(k.clone(), v.clone());
        }
    }
    json_response(200, &body)
}

fn post(url: &str) -> HttpMatcher {
    HttpMatcher::method(HttpMethod::Post, url)
}

fn authorize_url(info: &OAuthFlowInfo) -> String {
    match info {
        OAuthFlowInfo::Pkce { authorize_url, .. } => authorize_url.clone(),
        OAuthFlowInfo::Device { .. } => panic!("expected pkce"),
    }
}

fn state_of(info: &OAuthFlowInfo) -> String {
    query(&authorize_url(info))["state"].clone()
}

#[test]
fn matches_the_rfc_7636_appendix_b_vector() {
    assert_eq!(
        pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

#[test]
fn create_pkce_43_char_base64url_verifier_from_32_random_bytes_challenge_is_its_s256() {
    let r = SequenceRandom::default();
    let p = create_pkce(&r).unwrap();
    assert_eq!(*lock(&r.requests), [32]);
    assert_eq!(p.verifier.len(), 43);
    assert!(
        p.verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    assert_eq!(p.challenge, pkce_challenge(&p.verifier));
}

#[test]
fn safe_equal_and_with_query() {
    assert!(safe_equal("abc", "abc"));
    assert!(!safe_equal("abc", "abd"));
    assert!(!safe_equal("abc", "ab"));
    assert!(safe_equal("", ""));
    assert_eq!(
        with_query("https://h/a", &[("x", "1 2")]),
        "https://h/a?x=1%202"
    );
    assert_eq!(
        with_query("https://h/a?y=1", &[("x", "1")]),
        "https://h/a?y=1&x=1"
    );
    assert_eq!(with_query("https://h/a?", &[("x", "1")]), "https://h/a?x=1");
    assert_eq!(
        with_query("https://h/a?y=1&", &[("x", "1")]),
        "https://h/a?y=1&x=1"
    );
    assert_eq!(
        with_query("https://h/a#frag", &[("x", "1")]),
        "https://h/a?x=1"
    );
}

#[test]
fn runs_the_full_flow_authorize_url_state_check_code_exchange_with_verifier_account_connected() {
    let s = setup(SetupOptions::default());
    let sent_challenge = Arc::new(Mutex::new(String::new()));
    let seen = Arc::clone(&sent_challenge);
    let loopback = Arc::clone(&s.loopback);
    s.h.http.route(
        post(TOKEN_URL),
        HttpRouteAnswer::from_fn(move |req| {
            let b = body_of(req);
            assert_eq!(b["grant_type"], "authorization_code");
            assert_eq!(b["client_id"], CLIENT_ID);
            assert_eq!(b["code"], "fake-code-1");
            assert_eq!(b["redirect_uri"], loopback.last().redirect_uri);
            assert!(matches!(
                req.headers.get("accept"),
                Some(gitaverse_ports::HeaderValue::Plain(a)) if a == "application/json"
            ));
            // The verifier must hash to the challenge sent in the authorize URL.
            assert_eq!(pkce_challenge(&b["code_verifier"]), *lock(&seen));
            HttpOutcome::Response(token_json(
                ANN_TOKEN,
                &json!({ "refresh_token": "fake-refresh-x", "expires_in": 3600 }),
            ))
        }),
    );
    let flow = must(s.start(OAuthStartRequest {
        owners: Some(vec!["acme".into()]),
        ..fake()
    }));
    let info = flow.info().clone();
    let q = query(&authorize_url(&info));
    *lock(&sent_challenge) = q["code_challenge"].clone();
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], CLIENT_ID);
    assert_eq!(q["redirect_uri"], s.loopback.last().redirect_uri);
    assert_eq!(q["scope"], "repo read:user");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["state"].len(), 32);
    assert!(
        q["state"]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    assert_eq!(s.service.active(), std::slice::from_ref(&info));
    assert_eq!(s.service.active()[0].host(), "fake.example");
    let page = s
        .loopback
        .last()
        .deliver(&[("state", &q["state"]), ("code", "fake-code-1")]);
    let account = must(block(flow.result()));
    assert_eq!(account.login, "ann");
    assert_eq!(account.auth, gitaverse_app_integrations::AccountAuth::Oauth);
    assert_eq!(account.owners, ["acme"]);
    assert_eq!(account.scopes, ["repo", "read:user"]);
    assert_eq!(block(page).unwrap().outcome, LoopbackOutcome::Success);
    assert!(s.loopback.last().released());
    assert!(s.service.active().is_empty());
    let cred = s.h.tokens.get("fake.example", "ann").unwrap();
    assert_eq!(cred.password.unwrap().expose(), ANN_TOKEN);
    assert_eq!(cred.oauth_refresh_token.unwrap().expose(), "fake-refresh-x");
    assert_eq!(
        cred.password_expiry_utc,
        Some(i64::try_from((s.now() + 3_600_000) / 1000).unwrap())
    );
    assert_eq!(
        s.events(),
        [
            "started pkce".to_owned(),
            format!("completed {}", account.id)
        ]
    );
    let logs = format!("{:?}", s.h.logger.records());
    for secret in [ANN_TOKEN, "fake-code-1", "fake-refresh-x"] {
        assert!(!logs.contains(secret));
    }
}

#[test]
fn ignores_redirects_with_a_wrong_or_missing_state_answering_them_then_accepts_the_right_one() {
    let s = setup(SetupOptions::default());
    s.h.http
        .route(post(TOKEN_URL), token_json(ANN_TOKEN, &json!({})));
    let flow = must(s.start(OAuthStartRequest {
        flow: Some(OAuthFlowKind::Pkce),
        ..fake()
    }));
    let state = state_of(flow.info());
    let mut run = Driven::new(flow.result());
    let forged = s
        .loopback
        .last()
        .deliver(&[("state", "forged"), ("code", "evil")]);
    run.poll();
    assert_eq!(block(forged).unwrap().outcome, LoopbackOutcome::Failure);
    let missing = s.loopback.last().deliver(&[("code", "evil")]);
    run.poll();
    assert_eq!(block(missing).unwrap().outcome, LoopbackOutcome::Failure);
    assert!(s.h.http.requests().is_empty());
    let page = s
        .loopback
        .last()
        .deliver(&[("state", &state), ("code", "fake-good")]);
    must(run.finish());
    assert_eq!(block(page).unwrap().outcome, LoopbackOutcome::Success);
    assert_eq!(s.h.http.requests().len(), 1);
}

#[test]
fn fails_with_auth_failed_state_mismatch_after_five_stray_redirects() {
    let s = setup(SetupOptions::default());
    let flow = must(s.start(fake()));
    for i in 0..5 {
        drop(
            s.loopback
                .last()
                .deliver(&[("state", &format!("x{i}")), ("code", "fake-code-c")]),
        );
    }
    let r = block(flow.result());
    assert_eq!(code_of(&r), ErrorCode::AuthFailed);
    assert_eq!(reason_of(&r).as_deref(), Some("stateMismatch"));
    assert_eq!(
        s.events(),
        ["started pkce", "failed AuthFailed stateMismatch"]
    );
}

#[test]
fn a_denied_consent_is_auth_failed_denied_the_browser_gets_a_failure_page() {
    let s = setup(SetupOptions::default());
    let flow = must(s.start(fake()));
    let state = state_of(flow.info());
    let page = s.loopback.last().deliver(&[
        ("state", &state),
        ("error", "access_denied"),
        ("error_description", "User said no"),
    ]);
    let r = block(flow.result());
    assert_eq!(code_of(&r), ErrorCode::AuthFailed);
    assert_eq!(reason_of(&r).as_deref(), Some("denied"));
    assert_eq!(block(page).unwrap().outcome, LoopbackOutcome::Failure);
}

#[test]
fn a_redirect_without_a_code_is_parse_error() {
    let s = setup(SetupOptions::default());
    let flow = must(s.start(fake()));
    let state = state_of(flow.info());
    drop(
        s.loopback
            .last()
            .deliver(&[("state", &state), ("code", "")]),
    );
    assert_eq!(code_of(&block(flow.result())), ErrorCode::ParseError);
}

#[test]
fn token_endpoint_answer_maps_to_code_with_a_failure_page() {
    let rows: Vec<(FakeHttpResponse, ErrorCode)> = vec![
        (
            json_response(400, &json!({ "error": "invalid_grant" })),
            ErrorCode::AuthFailed,
        ),
        (
            FakeHttpResponse::status(200)
                .body("error=bad_verification_code&error_description=The+code+is+wrong"),
            ErrorCode::AuthFailed,
        ),
        (
            FakeHttpResponse::status(401).body(""),
            ErrorCode::ParseError,
        ),
        (
            json_response(401, &json!({ "message": "nope" })),
            ErrorCode::AuthFailed,
        ),
        (FakeHttpResponse::status(500).body("oops"), ErrorCode::Io),
        (FakeHttpResponse::status(429).body(""), ErrorCode::Io),
        (
            FakeHttpResponse::status(200)
                .header("content-type", "text/html")
                .body("<html>"),
            ErrorCode::ParseError,
        ),
        (
            FakeHttpResponse::status(200)
                .header("content-type", "application/json")
                .body("[1]"),
            ErrorCode::ParseError,
        ),
        (
            FakeHttpResponse::status(200)
                .header("content-type", "application/json")
                .body("{not json"),
            ErrorCode::ParseError,
        ),
        (
            json_response(200, &json!({ "token_type": "bearer" })),
            ErrorCode::ParseError,
        ),
    ];
    for (answer, code) in rows {
        let s = setup(SetupOptions::default());
        s.h.http.route(post(TOKEN_URL), answer.clone());
        let flow = must(s.start(fake()));
        let state = state_of(flow.info());
        let page = s
            .loopback
            .last()
            .deliver(&[("state", &state), ("code", "fake-code")]);
        let r = block(flow.result());
        assert_eq!(code_of(&r), code, "{answer:?}");
        assert_eq!(block(page).unwrap().outcome, LoopbackOutcome::Failure);
        if code == ErrorCode::Io {
            assert!(r.unwrap_err().is_retryable());
        }
    }
}

#[test]
fn a_form_encoded_token_answer_github_default_works_the_client_secret_is_sent_when_configured() {
    let s = setup(SetupOptions {
        client_secret: true,
        ..SetupOptions::default()
    });
    s.h.http.route(
        post(TOKEN_URL),
        HttpRouteAnswer::from_fn(|req| {
            assert_eq!(body_of(req)["client_secret"], "fake-client-secret");
            HttpOutcome::Response(FakeHttpResponse::status(200).body(format!(
                "access_token={ANN_TOKEN}&scope=repo&token_type=bearer"
            )))
        }),
    );
    let flow = must(s.start(fake()));
    let state = state_of(flow.info());
    drop(
        s.loopback
            .last()
            .deliver(&[("state", &state), ("code", "fake-code-c")]),
    );
    assert_eq!(must(block(flow.result())).scopes, ["repo"]);
}

#[test]
fn a_token_the_provider_refuses_fails_the_flow_at_account_connection() {
    let s = setup(SetupOptions::default());
    s.h.http.route(
        post(TOKEN_URL),
        token_json("fake-unknown-token", &json!({})),
    );
    let flow = must(s.start(fake()));
    let state = state_of(flow.info());
    let page = s
        .loopback
        .last()
        .deliver(&[("state", &state), ("code", "fake-code-c")]);
    assert_eq!(code_of(&block(flow.result())), ErrorCode::AuthFailed);
    assert_eq!(block(page).unwrap().outcome, LoopbackOutcome::Failure);
    assert_eq!(s.h.tokens.len(), 0);
}

#[test]
fn network_errors_of_the_token_request_pass_through() {
    let s = setup(SetupOptions::default());
    s.h.http
        .route(post(TOKEN_URL), HttpRouteAnswer::error(ErrorCode::Io));
    let flow = must(s.start(fake()));
    let state = state_of(flow.info());
    drop(
        s.loopback
            .last()
            .deliver(&[("state", &state), ("code", "fake-code-c")]),
    );
    assert_eq!(code_of(&block(flow.result())), ErrorCode::Io);
}

#[test]
fn cancel_ends_the_flow_with_cancelled_and_closes_the_listener() {
    let s = setup(SetupOptions::default());
    let flow = must(s.start(fake()));
    let id = flow.info().flow_id().to_owned();
    assert!(s.service.cancel(&id));
    assert_eq!(code_of(&block(flow.result())), ErrorCode::Cancelled);
    assert!(s.loopback.last().released());
    assert!(!s.service.cancel(&id));
    assert_eq!(s.events(), ["started pkce", "failed Cancelled"]);
}

#[test]
fn times_out_with_timeout_after_the_configured_time() {
    let s = setup(SetupOptions::default());
    let flow = must(s.start(fake()));
    assert_eq!(flow.info().expires_at(), s.now() + 60_000);
    let mut run = Driven::new(flow.result());
    run.advance(&s.h.clock, 60_000);
    assert_eq!(code_of(&run.finish()), ErrorCode::Timeout);
}

#[test]
fn dispose_cancels_every_running_flow() {
    let s = setup(SetupOptions::default());
    let a = must(s.start(fake()));
    let b = must(s.start(fake()));
    s.service.dispose();
    assert_eq!(code_of(&block(a.result())), ErrorCode::Cancelled);
    assert_eq!(code_of(&block(b.result())), ErrorCode::Cancelled);
}

struct PanickingAccounts;

impl AccountConnector for PanickingAccounts {
    fn connect<'a>(
        &'a self,
        _req: &'a ConnectAccountRequest,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostingAccount>> {
        Box::pin(async { panic!("defect") })
    }
}

#[test]
fn an_unexpected_exception_inside_the_flow_becomes_internal() {
    let s = setup(SetupOptions::default());
    s.h.http
        .route(post(TOKEN_URL), token_json(ANN_TOKEN, &json!({})));
    let svc = OAuthService::new(OAuthServiceDeps {
        http: Arc::clone(&s.h.http) as _,
        clock: Arc::new(s.h.clock.clone()),
        random: Arc::clone(&s.random) as _,
        registry: s.h.registry.clone(),
        accounts: Arc::new(PanickingAccounts),
        clients: Arc::new(|_: &str, _: &str| {
            Some(OAuthClient {
                client_id: CLIENT_ID.into(),
                client_secret: None,
            })
        }),
        loopback: Some(Arc::clone(&s.loopback) as _),
        timeout: None,
        redirect_path: None,
    });
    let flow = must(block(svc.start(&fake(), &CallOptions::default())));
    let state = state_of(flow.info());
    drop(
        s.loopback
            .last()
            .deliver(&[("state", &state), ("code", "fake-code-c")]),
    );
    assert_eq!(code_of(&block(flow.result())), ErrorCode::Internal);
    assert!(
        s.h.logger
            .messages(Some(LogLevel::Error))
            .contains(&"oauth flow failed".to_owned())
    );
}

#[test]
fn a_failing_listener_and_an_already_aborted_signal() {
    let s = setup(SetupOptions::default());
    *lock(&s.loopback.fail_listen) =
        Some(AppError::new(ErrorCode::Io, Message::new("k", "no port")));
    assert_eq!(code_of(&s.start(fake())), ErrorCode::Io);
    assert_eq!(s.events(), ["failed Io"]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        code_of(&block(
            s.service.start(&fake(), &CallOptions::with_cancel(cancel))
        )),
        ErrorCode::Cancelled
    );
}

#[test]
fn throwing_event_listeners_are_logged() {
    let s = setup(SetupOptions::default());
    let _l = s.service.events.on(|e| {
        if matches!(e, OAuthEvent::Started { .. }) {
            panic!("ui");
        }
    });
    let flow = must(s.start(fake()));
    flow.cancel();
    let _ = block(flow.result());
    assert!(
        s.h.logger
            .messages(Some(LogLevel::Error))
            .contains(&"oauth listener failed".to_owned())
    );
}

#[test]
fn unsupported_without_endpoints_without_a_client_or_for_a_flow_the_provider_lacks() {
    assert_eq!(
        code_of(
            &setup(SetupOptions {
                oauth: Some(None),
                ..SetupOptions::default()
            })
            .start(fake())
        ),
        ErrorCode::Unsupported
    );
    assert_eq!(
        code_of(
            &setup(SetupOptions {
                no_client: true,
                ..SetupOptions::default()
            })
            .start(fake())
        ),
        ErrorCode::Unsupported
    );
    assert_eq!(
        code_of(
            &setup(SetupOptions {
                no_loopback: true,
                ..SetupOptions::default()
            })
            .start(OAuthStartRequest {
                flow: Some(OAuthFlowKind::Pkce),
                ..fake()
            })
        ),
        ErrorCode::Unsupported
    );
    let no_device = setup(SetupOptions {
        oauth: Some(Some(OAuthEndpoints {
            device_authorization_url: None,
            ..endpoints()
        })),
        ..SetupOptions::default()
    });
    assert_eq!(
        code_of(&no_device.start(OAuthStartRequest {
            flow: Some(OAuthFlowKind::Device),
            ..fake()
        })),
        ErrorCode::Unsupported
    );
    let neither = setup(SetupOptions {
        no_loopback: true,
        oauth: Some(Some(OAuthEndpoints {
            authorize_url: "https://x/a".into(),
            token_url: "https://x/t".into(),
            device_authorization_url: None,
            scopes: vec![],
            scope_separator: None,
            pkce: None,
        })),
        ..SetupOptions::default()
    });
    assert_eq!(code_of(&neither.start(fake())), ErrorCode::Unsupported);
    let no_pkce = setup(SetupOptions {
        oauth: Some(Some(OAuthEndpoints {
            pkce: Some(false),
            ..endpoints()
        })),
        ..SetupOptions::default()
    });
    no_pkce.h.http.route(
        post(DEVICE_URL),
        json_response(
            200,
            &json!({ "device_code": "fake-device-d", "user_code": "U", "verification_uri": "https://v" }),
        ),
    );
    assert_eq!(
        must(no_pkce.start(fake())).info().kind(),
        OAuthFlowKind::Device
    );
}

#[test]
fn not_found_for_an_unknown_provider_invalid_argument_for_a_self_hosted_one_without_host() {
    let s = setup(SetupOptions::default());
    assert_eq!(
        code_of(&s.start(OAuthStartRequest {
            provider_id: "nope".into(),
            ..OAuthStartRequest::default()
        })),
        ErrorCode::NotFound
    );
    s.h.registry
        .register(fake_provider_factory(
            &s.h.world,
            FakeFactoryOptions {
                id: Some("self".into()),
                default_hosts: Some(vec![]),
                oauth: Some(endpoints()),
                ..FakeFactoryOptions::default()
            },
        ))
        .unwrap()
        .detach();
    assert_eq!(
        code_of(&s.start(OAuthStartRequest {
            provider_id: "self".into(),
            ..OAuthStartRequest::default()
        })),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn auto_without_a_loopback_listener_uses_the_device_flow() {
    let s = setup(SetupOptions {
        no_loopback: true,
        ..SetupOptions::default()
    });
    s.h.http.route(
        post(DEVICE_URL),
        json_response(
            200,
            &json!({
                "device_code": "fake-dc",
                "user_code": "WDJB-MJHT",
                "verification_uri": "https://fake.example/device"
            }),
        ),
    );
    assert_eq!(must(s.start(fake())).info().kind(), OAuthFlowKind::Device);
}

// -------------------------------------------------------------------------------------------
// Device flow (RFC 8628)
// -------------------------------------------------------------------------------------------

type Poll = Box<dyn Fn() -> HttpOutcome + Send + Sync>;

struct DeviceSetup {
    s: Setup,
    poll_times: Arc<Mutex<Vec<u64>>>,
}

fn json_poll(o: Value, status: u16) -> Poll {
    Box::new(move || HttpOutcome::Response(json_response(status, &o)))
}

fn device_setup(polls: Vec<Poll>, init: &Value) -> DeviceSetup {
    let s = setup(SetupOptions {
        no_loopback: true,
        ..SetupOptions::default()
    });
    let mut answer: Map<String, Value> = json!({
        "device_code": "fake-device-code",
        "user_code": "WDJB-MJHT",
        "verification_uri": "https://fake.example/device",
        "verification_uri_complete": "https://fake.example/device?code=WDJB-MJHT",
        "expires_in": 900,
        "interval": 5
    })
    .as_object()
    .cloned()
    .unwrap();
    for (k, v) in init.as_object().cloned().unwrap_or_default() {
        if v.is_null() {
            // TS `JSON.stringify` drops `undefined`.
            answer.remove(&k);
        } else {
            answer.insert(k, v);
        }
    }
    let answer = Value::Object(answer);
    s.h.http.route(
        post(DEVICE_URL),
        HttpRouteAnswer::from_fn(move |req| {
            let b = body_of(req);
            assert_eq!(
                b,
                BTreeMap::from([
                    ("client_id".to_owned(), CLIENT_ID.to_owned()),
                    ("scope".to_owned(), "repo read:user".to_owned())
                ])
            );
            HttpOutcome::Response(json_response(200, &answer))
        }),
    );
    let poll_times = Arc::new(Mutex::new(Vec::new()));
    let times = Arc::clone(&poll_times);
    let clock = s.h.clock.clone();
    let count = Mutex::new(0_usize);
    s.h.http.route(
        post(TOKEN_URL),
        HttpRouteAnswer::from_fn(move |req| {
            lock(&times).push(u64::try_from(clock.now().as_millis()).unwrap());
            let b = body_of(req);
            assert_eq!(
                b["grant_type"],
                "urn:ietf:params:oauth:grant-type:device_code"
            );
            assert_eq!(b["device_code"], "fake-device-code");
            let mut i = lock(&count);
            let p = &polls[(*i).min(polls.len() - 1)];
            *i += 1;
            p()
        }),
    );
    DeviceSetup { s, poll_times }
}

impl DeviceSetup {
    fn poll_times(&self) -> Vec<u64> {
        lock(&self.poll_times).clone()
    }

    fn start(&self) -> gitaverse_app_integrations::OAuthFlow {
        must(self.s.start(OAuthStartRequest {
            flow: Some(OAuthFlowKind::Device),
            ..fake()
        }))
    }
}

#[test]
fn shows_the_user_code_polls_at_the_interval_honours_slow_down_then_connects() {
    let d = device_setup(
        vec![
            json_poll(json!({ "error": "authorization_pending" }), 400),
            json_poll(json!({ "error": "slow_down" }), 400),
            json_poll(json!({ "error": "authorization_pending" }), 200),
            json_poll(json!({ "access_token": ANN_TOKEN, "scope": "repo" }), 200),
        ],
        &json!({}),
    );
    let start = d.s.now();
    let flow = d.start();
    match flow.info() {
        OAuthFlowInfo::Device {
            user_code,
            verification_uri,
            verification_uri_complete,
            expires_at,
            ..
        } => {
            assert_eq!(user_code, "WDJB-MJHT");
            assert_eq!(verification_uri, "https://fake.example/device");
            assert_eq!(
                verification_uri_complete.as_deref(),
                Some("https://fake.example/device?code=WDJB-MJHT")
            );
            assert_eq!(*expires_at, start + 900_000);
        }
        OAuthFlowInfo::Pkce { .. } => panic!("expected device"),
    }
    let mut run = Driven::new(flow.result());
    for step in [5000, 5000, 10_000, 10_000] {
        run.advance(&d.s.h.clock, step);
    }
    let account = must(run.finish());
    assert_eq!(account.login, "ann");
    let rel: Vec<u64> = d.poll_times().iter().map(|t| t - start).collect();
    assert_eq!(rel, [5000, 10_000, 20_000, 30_000]);
    assert_eq!(
        d.s.events(),
        [
            "started device".to_owned(),
            format!("completed {}", account.id)
        ]
    );
}

#[test]
fn terminal_poll_answers_end_the_flow() {
    let rows: Vec<(Poll, ErrorCode)> = vec![
        (
            json_poll(json!({ "error": "access_denied" }), 400),
            ErrorCode::AuthFailed,
        ),
        (
            json_poll(json!({ "error": "expired_token" }), 400),
            ErrorCode::Timeout,
        ),
        (
            json_poll(json!({ "error": "unsupported_grant_type" }), 400),
            ErrorCode::AuthFailed,
        ),
        (
            Box::new(|| HttpOutcome::Response(FakeHttpResponse::status(403).body(""))),
            ErrorCode::ParseError,
        ),
    ];
    for (answer, code) in rows {
        let d = device_setup(vec![answer], &json!({}));
        let mut run = Driven::new(d.start().result());
        run.advance(&d.s.h.clock, 5000);
        assert_eq!(code_of(&run.finish()), code);
    }
}

#[test]
fn transient_poll_failures_are_retried_five_in_a_row_give_up() {
    let d = device_setup(
        vec![
            Box::new(|| HttpOutcome::Response(FakeHttpResponse::status(503).body(""))),
            json_poll(json!({ "access_token": ANN_TOKEN }), 200),
        ],
        &json!({}),
    );
    let mut run = Driven::new(d.start().result());
    run.advance(&d.s.h.clock, 5000);
    run.advance(&d.s.h.clock, 5000);
    must(run.finish());

    let t = device_setup(
        vec![Box::new(|| {
            HttpOutcome::Response(FakeHttpResponse::status(502).body(""))
        })],
        &json!({}),
    );
    let mut run = Driven::new(t.start().result());
    for _ in 0..5 {
        run.advance(&t.s.h.clock, 5000);
    }
    assert_eq!(code_of(&run.finish()), ErrorCode::Io);
    assert_eq!(t.poll_times().len(), 5);
}

#[test]
fn a_non_retryable_network_error_ends_polling() {
    let d = device_setup(
        vec![Box::new(|| HttpOutcome::Error(ErrorCode::Timeout.into()))],
        &json!({}),
    );
    let mut run = Driven::new(d.start().result());
    run.advance(&d.s.h.clock, 5000);
    assert_eq!(code_of(&run.finish()), ErrorCode::Timeout);
}

#[test]
fn expires_after_expires_in_defaults_apply_for_missing_interval_expiry() {
    let d = device_setup(
        vec![json_poll(json!({ "error": "authorization_pending" }), 200)],
        &json!({ "expires_in": 12, "interval": null }),
    );
    let flow = d.start();
    assert_eq!(flow.info().expires_at(), d.s.now() + 12_000);
    let mut run = Driven::new(flow.result());
    run.advance(&d.s.h.clock, 12_000);
    assert_eq!(code_of(&run.finish()), ErrorCode::Timeout);
    assert_eq!(d.poll_times().len(), 2);
}

#[test]
fn an_incomplete_or_refused_device_authorization_fails_start() {
    let s = setup(SetupOptions {
        no_loopback: true,
        ..SetupOptions::default()
    });
    s.h.http.route(
        post(DEVICE_URL),
        json_response(200, &json!({ "user_code": "X" })),
    );
    assert_eq!(code_of(&s.start(fake())), ErrorCode::ParseError);
    let t = setup(SetupOptions {
        no_loopback: true,
        ..SetupOptions::default()
    });
    t.h.http.route(
        post(DEVICE_URL),
        json_response(401, &json!({ "error": "invalid_client" })),
    );
    assert_eq!(code_of(&t.start(fake())), ErrorCode::AuthFailed);
    let u = setup(SetupOptions {
        no_loopback: true,
        ..SetupOptions::default()
    });
    u.h.http
        .route(post(DEVICE_URL), HttpRouteAnswer::error(ErrorCode::Io));
    assert_eq!(code_of(&u.start(fake())), ErrorCode::Io);
}

#[test]
fn verification_url_older_providers_is_accepted() {
    let s = setup(SetupOptions {
        no_loopback: true,
        ..SetupOptions::default()
    });
    s.h.http.route(
        post(DEVICE_URL),
        json_response(
            200,
            &json!({ "device_code": "fake-device-d", "user_code": "U", "verification_url": "https://v" }),
        ),
    );
    match must(s.start(fake())).info() {
        OAuthFlowInfo::Device {
            verification_uri, ..
        } => assert_eq!(verification_uri, "https://v"),
        OAuthFlowInfo::Pkce { .. } => panic!("expected device"),
    }
}

// -------------------------------------------------------------------------------------------
// refresh
// -------------------------------------------------------------------------------------------

#[test]
fn exchanges_the_refresh_token_for_a_new_token_set() {
    let s = setup(SetupOptions {
        client_secret: true,
        ..SetupOptions::default()
    });
    s.h.http.route(
        post(TOKEN_URL),
        HttpRouteAnswer::from_fn(|req| {
            assert_eq!(
                body_of(req),
                BTreeMap::from([
                    ("grant_type".to_owned(), "refresh_token".to_owned()),
                    ("refresh_token".to_owned(), "fake-refresh-9".to_owned()),
                    ("client_id".to_owned(), CLIENT_ID.to_owned()),
                    ("client_secret".to_owned(), "fake-client-secret".to_owned()),
                ])
            );
            HttpOutcome::Response(token_json(
                "fake-token-refreshed",
                &json!({ "refresh_token": "fake-refresh-10", "expires_in": 60 }),
            ))
        }),
    );
    let account = must(block(s.h.accounts.connect(
        &ConnectAccountRequest {
            scopes: Some(vec!["repo".into()]),
            ..ConnectAccountRequest::new("fake", ann_token())
        },
        &CallOptions::default(),
    )));
    let t = must(block(s.service.refresh(
        &account,
        &Secret::new("fake-refresh-9"),
        &CallOptions::default(),
    )));
    assert_eq!(t.access_token.expose(), "fake-token-refreshed");
    assert_eq!(t.refresh_token.unwrap().expose(), "fake-refresh-10");
    assert_eq!(t.expires_at, Some(s.now() + 60_000));
    assert_eq!(t.scopes, ["repo", "read:user"]);
}

#[test]
fn refusals_are_auth_failed_unknown_providers_not_found_scopes_default_to_the_account() {
    let s = setup(SetupOptions::default());
    s.h.http.route(
        post(TOKEN_URL),
        json_response(400, &json!({ "error": "invalid_grant" })),
    );
    let account = must(block(s.h.accounts.connect(
        &ConnectAccountRequest {
            scopes: Some(vec!["x".into()]),
            ..ConnectAccountRequest::new("fake", ann_token())
        },
        &CallOptions::default(),
    )));
    let refresh = |svc: &OAuthService, a: &HostingAccount| {
        block(svc.refresh(a, &Secret::new("fake-r"), &CallOptions::default()))
    };
    assert_eq!(
        code_of(&refresh(&s.service, &account)),
        ErrorCode::AuthFailed
    );
    assert_eq!(
        code_of(&refresh(
            &s.service,
            &HostingAccount {
                provider_id: "nope".into(),
                ..account.clone()
            }
        )),
        ErrorCode::NotFound
    );
    let t = setup(SetupOptions::default());
    t.h.http.route(
        post(TOKEN_URL),
        json_response(200, &json!({ "access_token": "fake-a", "expires_in": 0 })),
    );
    let r = must(refresh(&t.service, &account));
    assert_eq!(r.access_token.expose(), "fake-a");
    assert!(r.refresh_token.is_none());
    assert!(r.expires_at.is_none());
    assert_eq!(r.scopes, ["x"]);
    let u = setup(SetupOptions::default());
    u.h.http
        .route(post(TOKEN_URL), HttpRouteAnswer::error(ErrorCode::Io));
    assert_eq!(code_of(&refresh(&u.service, &account)), ErrorCode::Io);
}

#[test]
fn errors_never_carry_the_tokens_or_codes() {
    let s = setup(SetupOptions::default());
    s.h.http.route(
        post(TOKEN_URL),
        json_response(
            400,
            &json!({ "error": "invalid_grant", "error_description": "bad fake-refresh-leak" }),
        ),
    );
    let account = must(block(s.h.accounts.connect(
        &ConnectAccountRequest::new("fake", ann_token()),
        &CallOptions::default(),
    )));
    let r = block(s.service.refresh(
        &account,
        &Secret::new("fake-refresh-leak"),
        &CallOptions::default(),
    ));
    let json = serde_json::to_string(r.as_ref().unwrap_err()).unwrap();
    assert!(!json.contains("fake-refresh-leak"));
}
