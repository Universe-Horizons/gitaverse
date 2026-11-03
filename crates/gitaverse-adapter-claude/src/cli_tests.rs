//! The Claude Code backend's pure parts: the argument list, the size checks, the search path and
//! the mapping of the CLI's JSON result. The process runs (a fake `claude` script) are in
//! `tests/cli_int.rs`.

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use gitaverse_kernel::DetailValue;
use gitaverse_ports::{Effort, TextBlock};
use gitaverse_testing::process::FakeProcessSpawner;
use gitaverse_testing::{FakeClock, FakeEnv, FakeEnvOptions};
use serde_json::json;

use super::*;
use crate::cli_errors::CLI_REASON;
use crate::errors::MAYBE_CHARGED;

fn req() -> ModelRequest {
    ModelRequest {
        model: "claude-opus-5-5".to_owned(),
        effort: Effort::High,
        max_tokens: 24_000,
        system: vec![TextBlock::new("rules"), TextBlock::new("boards")],
        user: vec![TextBlock::new("<data>"), TextBlock::new("go")],
        output_schema: Some(Arc::from(r#"{"type":"object"}"#)),
        fallback: true,
        max_budget_micro_usd: Some(750_000),
    }
}

fn reason(e: &gitaverse_kernel::AppError) -> Option<&str> {
    e.details().get(CLI_REASON).and_then(DetailValue::as_str)
}

fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

#[test]
fn the_argument_list_locks_the_cli_down_and_never_uses_bare() {
    let args = analysis_args(&req());
    assert!(
        !args.iter().any(|a| a == "--bare"),
        "--bare skips the login"
    );
    assert_eq!(args.first().map(String::as_str), Some("-p"));
    assert_eq!(value_after(&args, "--output-format"), Some("json"));
    assert_eq!(value_after(&args, "--tools"), Some(""));
    assert_eq!(value_after(&args, "--setting-sources"), Some(""));
    assert!(args.iter().any(|a| a == "--strict-mcp-config"));
    assert!(args.iter().any(|a| a == "--no-session-persistence"));
    assert_eq!(value_after(&args, "--model"), Some("claude-opus-5-5"));
    assert_eq!(value_after(&args, "--effort"), Some("high"));
    assert_eq!(value_after(&args, "--max-budget-usd"), Some("0.75"));
    assert_eq!(value_after(&args, "--max-turns"), Some("4"));
    assert_eq!(
        value_after(&args, "--system-prompt"),
        Some("rules\n\nboards")
    );
    assert_eq!(
        value_after(&args, "--json-schema"),
        Some(r#"{"type":"object"}"#)
    );
    assert!(
        !args.iter().any(|a| a.contains("<data>")),
        "the prompt goes on stdin"
    );
    assert_eq!(analysis_stdin(&req()), "<data>\n\ngo");
    let mut no_budget = req();
    no_budget.max_budget_micro_usd = None;
    assert_eq!(
        value_after(&analysis_args(&no_budget), "--max-budget-usd"),
        Some("0.50")
    );
}

#[test]
fn budgets_round_up_to_the_cent() {
    assert_eq!(budget_text(0), "0.01");
    assert_eq!(budget_text(1), "0.01");
    assert_eq!(budget_text(10_000), "0.01");
    assert_eq!(budget_text(10_001), "0.02");
    assert_eq!(budget_text(500_000), "0.50");
    assert_eq!(budget_text(12_345_678), "12.35");
}

#[test]
fn oversized_arguments_are_refused_before_spawning() {
    assert!(check_args(&analysis_args(&req())).is_ok());
    let mut big = req();
    big.system = vec![TextBlock::new("x".repeat(MAX_ARG_STRLEN))];
    let e = check_args(&analysis_args(&big)).unwrap_err();
    assert_eq!(reason(&e), Some("argv_too_large"));
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    let mut wide = req();
    wide.system = vec![TextBlock::new("x".repeat(MAX_COMMAND_LINE))];
    assert!(check_args(&analysis_args(&wide)).is_err());
}

fn cli(env: FakeEnvOptions, search_path: Option<&str>) -> ClaudeCodeCli {
    ClaudeCodeCli::with_options(
        Arc::new(FakeProcessSpawner::new()),
        Arc::new(FakeEnv::with_options(env)),
        Arc::new(FakeClock::new()),
        ClaudeCodeOptions {
            search_path: search_path.map(str::to_owned),
            ..ClaudeCodeOptions::default()
        },
    )
}

#[test]
fn the_search_path_is_path_then_the_installer_directories() {
    let c = cli(
        FakeEnvOptions {
            vars: vec![
                ("PATH".into(), Some("/usr/bin:/home/test/.local/bin".into())),
                ("ANTHROPIC_API_KEY".into(), Some("sk-ant-sentinel".into())),
                ("ANTHROPIC_AUTH_TOKEN".into(), Some("tok-sentinel".into())),
                ("HOME".into(), Some("/home/test".into())),
            ],
            ..FakeEnvOptions::default()
        },
        None,
    );
    assert_eq!(
        c.search_path(),
        "/usr/bin:/home/test/.local/bin:/home/test/.claude/local"
    );
    let env = c.child_env(&[("X", "1".to_owned())]);
    assert!(!env.contains_key("ANTHROPIC_API_KEY"));
    assert!(!env.contains_key("ANTHROPIC_AUTH_TOKEN"));
    assert_eq!(env.get("HOME").map(String::as_str), Some("/home/test"));
    assert_eq!(env.get("X").map(String::as_str), Some("1"));
    let injected = cli(FakeEnvOptions::default(), Some("/fake"));
    assert_eq!(injected.search_path(), "/fake");
    assert_eq!(
        injected.child_env(&[]).get("PATH").map(String::as_str),
        Some("/fake")
    );
}

fn success(extra: Value) -> Value {
    let mut v = json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": "{\"verdict\":{}}",
        "structured_output": {"verdict": {"summary": "ok"}},
        "stop_reason": "tool_use",
        "num_turns": 2,
        "session_id": "sess-1",
        "total_cost_usd": 0.01028,
        "usage": {
            "input_tokens": 2,
            "cache_creation_input_tokens": 1099,
            "cache_read_input_tokens": 5,
            "output_tokens": 74
        },
        "modelUsage": {"claude-opus-5-5": {"costUSD": 0.01028}},
        "api_error_status": null,
        "terminal_reason": "completed"
    });
    if let (Some(m), Value::Object(e)) = (v.as_object_mut(), extra) {
        m.extend(e);
    }
    v
}

#[test]
fn a_success_reads_the_structured_output_usage_and_reported_cost() {
    let r = parse_result(&success(json!({})), &req()).unwrap();
    assert_eq!(r.stop, ModelStopReason::EndTurn);
    assert_eq!(
        serde_json::from_str::<Value>(&r.text).unwrap(),
        json!({"verdict": {"summary": "ok"}}),
        "structured_output, never result"
    );
    assert_eq!(r.served_model, "claude-opus-5-5");
    assert_eq!(r.id, "sess-1");
    assert_eq!(r.reported_cost_micro_usd, Some(10_280));
    assert_eq!(
        r.usage,
        ModelUsage {
            input: 2,
            output: 74,
            cache_creation: 1099,
            cache_read: 5
        }
    );
    let end_turn = parse_result(&success(json!({"stop_reason": "end_turn"})), &req()).unwrap();
    assert_eq!(end_turn.stop, ModelStopReason::EndTurn);
    let other_model = parse_result(
        &success(json!({"modelUsage": {
            "claude-haiku-5": {"costUSD": 0.001},
            "claude-sonnet-5-5": {"costUSD": 0.02}
        }})),
        &req(),
    )
    .unwrap();
    assert_eq!(other_model.served_model, "claude-sonnet-5-5");
}

#[test]
fn stop_reasons_map_as_the_api_backend_does() {
    let cut = parse_result(&success(json!({"stop_reason": "max_tokens"})), &req()).unwrap();
    assert_eq!(cut.stop, ModelStopReason::MaxTokens);
    let refused = parse_result(
        &success(json!({"stop_reason": "refusal", "stop_details": {"category": "cyber"}})),
        &req(),
    )
    .unwrap();
    assert_eq!(
        refused.stop,
        ModelStopReason::Refusal {
            category: Some("cyber".into())
        }
    );
    let seq = parse_result(&success(json!({"stop_reason": "stop_sequence"})), &req()).unwrap();
    assert_eq!(seq.stop, ModelStopReason::StopSequence);
    let odd = parse_result(&success(json!({"stop_reason": "pause_turn"})), &req()).unwrap();
    assert_eq!(
        odd.stop,
        ModelStopReason::Other {
            reason: "pause_turn".into()
        }
    );
}

#[test]
fn a_missing_structured_output_is_not_an_answer() {
    for missing in [
        json!({"structured_output": null}),
        json!({"structured_output": null, "stop_reason": "end_turn"}),
    ] {
        let r = parse_result(&success(missing), &req()).unwrap();
        assert_eq!(
            r.stop,
            ModelStopReason::Other {
                reason: "no_structured_output".into()
            }
        );
        assert!(r.text.is_empty());
        assert_eq!(r.reported_cost_micro_usd, Some(10_280), "still charged");
    }
}

#[test]
fn errors_map_to_their_kinds_with_what_was_spent() {
    let login = parse_result(
        &json!({"type": "result", "subtype": "success", "is_error": true,
                "result": "Not logged in · Please run /login", "total_cost_usd": 0}),
        &req(),
    )
    .unwrap_err();
    assert_eq!(reason(&login), Some("not_logged_in"));
    assert_eq!(login.code(), ErrorCode::AuthFailed);
    assert!(login.message().fallback.contains("Run `claude`"));

    let budget = parse_result(
        &success(json!({"subtype": "error_max_budget_usd", "is_error": true})),
        &req(),
    )
    .unwrap_err();
    assert_eq!(reason(&budget), Some("over_budget"));
    assert_eq!(
        budget
            .details()
            .get("costMicroUsd")
            .and_then(DetailValue::as_i64),
        Some(10_280)
    );
    assert_eq!(
        budget
            .details()
            .get(MAYBE_CHARGED)
            .and_then(DetailValue::as_bool),
        Some(true)
    );

    let turns = parse_result(&success(json!({"subtype": "error_max_turns"})), &req()).unwrap_err();
    assert_eq!(reason(&turns), Some("max_turns"));

    let rate = parse_result(
        &success(json!({"is_error": true, "api_error_status": 429, "result": "limit"})),
        &req(),
    )
    .unwrap_err();
    assert_eq!(reason(&rate), Some("api_error"));
    assert!(!rate.is_retryable(), "never retried: no double billing");

    let auth = parse_result(
        &success(json!({"is_error": true, "api_error_status": 401, "result": "OAuth expired"})),
        &req(),
    )
    .unwrap_err();
    assert_eq!(reason(&auth), Some("not_logged_in"));

    let generic = parse_result(
        &success(json!({"subtype": "error_during_execution", "is_error": true, "result": "boom"})),
        &req(),
    )
    .unwrap_err();
    assert_eq!(reason(&generic), Some("failed"));
    assert!(format!("{:?}", generic.message().param("subtype")).contains("error_during_execution"));
}

#[test]
fn the_result_object_is_found_after_stray_lines() {
    let out = format!("warning: something\n{}\n", success(json!({})));
    assert!(result_json(out.as_bytes()).is_some());
    assert!(result_json(b"not json").is_none());
    assert!(result_json(b"[1,2]").is_none());
}

#[test]
fn count_tokens_is_unsupported_and_nothing_is_spawned() {
    let spawner = Arc::new(FakeProcessSpawner::new());
    let c = ClaudeCodeCli::with_options(
        Arc::clone(&spawner) as _,
        Arc::new(FakeEnv::with_options(FakeEnvOptions::default())),
        Arc::new(FakeClock::new()),
        ClaudeCodeOptions::default(),
    );
    let e = futures_lite::future::block_on(c.count_tokens(
        &req(),
        &Secret::new(""),
        &CallOptions::default(),
    ))
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Unsupported);
    assert!(spawner.calls().is_empty());
}
