//! `ClaudeClient` over a real HTTP exchange with a loopback server (never the real API): the
//! request on the wire, a timeout, and a redirect that must not carry the key to a second host.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test assertions"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_adapter_claude::{ClaudeClient, ClaudeOptions, MAYBE_CHARGED};
use gitaverse_hosting_common::test_support::{
    LoopbackResponse, LoopbackServer, Reply, TestHttpClient,
};
use gitaverse_kernel::{CallOptions, ErrorCode, Secret};
use gitaverse_ports::{Effort, HttpClientPort, LanguageModelPort, ModelRequest, TextBlock};
use gitaverse_testing::FakeClock;
use serde_json::{Value, json};

const KEY: &str = "sk-ant-loopback-sentinel-not-real";

fn client(base_url: &str, timeout: Duration) -> ClaudeClient {
    ClaudeClient::new(
        Arc::new(TestHttpClient::new()) as Arc<dyn HttpClientPort>,
        Arc::new(FakeClock::new()),
        ClaudeOptions {
            base_url: base_url.to_owned(),
            timeout,
            ..ClaudeOptions::default()
        },
    )
    .unwrap()
}

fn request() -> ModelRequest {
    ModelRequest {
        model: "claude-opus-5-5".into(),
        effort: Effort::High,
        max_tokens: 24_000,
        system: vec![TextBlock::new("rules")],
        user: vec![TextBlock::new("data")],
        output_schema: Some(
            r#"{"type":"object","additionalProperties":false,"properties":{},"required":[]}"#
                .into(),
        ),
        fallback: true,
        max_budget_micro_usd: None,
    }
}

#[test]
fn a_full_exchange_sends_the_documented_request_and_reads_the_answer() {
    let server = LoopbackServer::start(|_| {
        LoopbackResponse::new(200)
            .json(&json!({
                "id": "msg_9", "type": "message", "role": "assistant", "model": "claude-opus-5-5",
                "content": [{"type": "text", "text": "{}"}], "stop_reason": "end_turn",
                "usage": {"input_tokens": 100, "output_tokens": 50,
                          "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0}
            }))
            .into()
    })
    .unwrap();
    let c = client(server.base_url(), Duration::from_secs(10));
    let answer =
        smol::block_on(c.messages(&request(), &Secret::new(KEY), &CallOptions::default())).unwrap();
    assert_eq!(answer.text, "{}");
    assert_eq!(answer.usage.input, 100);
    let seen = server.requests();
    assert_eq!(seen.len(), 1);
    let r = &seen[0];
    assert_eq!(r.method, "POST");
    assert_eq!(r.path(), "/v1/messages");
    assert_eq!(r.header("x-api-key"), Some(KEY));
    assert_eq!(r.header("anthropic-version"), Some("2026-10-21"));
    assert_eq!(
        r.header("anthropic-beta"),
        Some("server-side-fallback-2026-07-01")
    );
    assert_eq!(r.header("content-type"), Some("application/json"));
    let body: Value = serde_json::from_str(&r.body_text()).unwrap();
    assert_eq!(body["output_config"]["effort"], "high");
    assert_eq!(body["max_tokens"], 24_000);
    assert!(body.get("thinking").is_none() && body.get("temperature").is_none());
}

#[test]
fn a_hung_server_times_out_once_and_may_have_charged() {
    let server = LoopbackServer::start(|_| Reply::Hang).unwrap();
    let c = client(server.base_url(), Duration::from_millis(300));
    let e = smol::block_on(c.messages(&request(), &Secret::new(KEY), &CallOptions::default()))
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout);
    assert_eq!(
        e.details()
            .get(MAYBE_CHARGED)
            .and_then(gitaverse_kernel::DetailValue::as_bool),
        Some(true)
    );
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn a_redirect_never_reaches_the_second_host() {
    let second = LoopbackServer::start(|_| LoopbackResponse::new(200).into()).unwrap();
    let target = second.url("/v1/messages");
    let first = LoopbackServer::start(move |_| {
        LoopbackResponse::new(307)
            .header("location", &target)
            .into()
    })
    .unwrap();
    let c = client(first.base_url(), Duration::from_secs(10));
    let e = smol::block_on(c.messages(&request(), &Secret::new(KEY), &CallOptions::default()))
        .unwrap_err();
    assert_eq!(e.message().key, "claude.http.redirect");
    assert_eq!(first.requests().len(), 1);
    assert!(
        second.requests().is_empty(),
        "the key reached the redirect target"
    );
}
