//! Request bodies fixed field by field (the forbidden fields are absent, effort is explicit,
//! the cache marker sits on the last stable block only) and response parsing.

use gitaverse_ports::Effort;
use serde_json::json;

use super::*;
use crate::constants::max_tokens_for;

fn req(effort: Effort, cache: bool, fallback: bool) -> ModelRequest {
    ModelRequest {
        model: "claude-opus-5-5".into(),
        effort,
        max_tokens: max_tokens_for(effort),
        system: vec![
            TextBlock::new("rules"),
            TextBlock {
                text: "boards".into(),
                cache,
            },
        ],
        user: vec![TextBlock::new("data"), TextBlock::new("final")],
        output_schema: Some(r#"{"type":"object","additionalProperties":false}"#.into()),
        fallback,
        max_budget_micro_usd: None,
    }
}

#[test]
fn messages_body_is_fixed_for_every_effort() {
    for effort in Effort::ALL {
        let body = messages_body(&req(effort, true, true)).unwrap();
        let expected = json!({
            "model": "claude-opus-5-5",
            "max_tokens": max_tokens_for(effort),
            "output_config": {
                "effort": effort.as_str(),
                "format": {"type": "json_schema", "schema": {"type": "object", "additionalProperties": false}}
            },
            "system": [
                {"type": "text", "text": "rules"},
                {"type": "text", "text": "boards", "cache_control": {"type": "ephemeral"}}
            ],
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "data"},
                {"type": "text", "text": "final"}
            ]}],
            "fallbacks": "default"
        });
        assert_eq!(body, expected, "{effort:?}");
    }
}

#[test]
fn forbidden_fields_never_appear_and_cache_and_fallback_are_optional() {
    let body = messages_body(&req(Effort::Medium, false, false)).unwrap();
    let text = body.to_string();
    for forbidden in [
        "temperature",
        "top_p",
        "top_k",
        "thinking",
        "budget_tokens",
        "\"assistant\"",
        "cache_control",
        "fallbacks",
    ] {
        assert!(!text.contains(forbidden), "{forbidden} in {text}");
    }
    assert_eq!(body["output_config"]["effort"], "medium");
    assert_eq!(body["max_tokens"], 16_000);
}

#[test]
fn count_tokens_body_drops_max_tokens_and_fallbacks_but_keeps_the_schema() {
    let body = count_tokens_body(&req(Effort::High, true, true)).unwrap();
    assert_eq!(
        body,
        json!({
            "model": "claude-opus-5-5",
            "output_config": {
                "effort": "high",
                "format": {"type": "json_schema", "schema": {"type": "object", "additionalProperties": false}}
            },
            "system": [
                {"type": "text", "text": "rules"},
                {"type": "text", "text": "boards", "cache_control": {"type": "ephemeral"}}
            ],
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "data"},
                {"type": "text", "text": "final"}
            ]}]
        })
    );
}

#[test]
fn an_invalid_schema_is_an_invalid_argument() {
    let mut r = req(Effort::Low, false, false);
    r.output_schema = Some("{".into());
    assert_eq!(
        messages_body(&r).unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn parses_text_skipping_thinking_and_maps_usage_and_model() {
    let body = json!({
        "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-4-8",
        "content": [
            {"type": "thinking", "thinking": "", "signature": "x"},
            {"type": "redacted_thinking", "data": "y"},
            {"type": "text", "text": "{\"a\":"},
            {"type": "text", "text": "1}"}
        ],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 10, "output_tokens": 20,
                  "cache_creation_input_tokens": 3, "cache_read_input_tokens": 4}
    });
    let r = parse_message(body.to_string().as_bytes()).unwrap();
    assert_eq!(r.text, "{\"a\":1}");
    assert_eq!(r.served_model, "claude-opus-4-8");
    assert_eq!(r.id, "msg_1");
    assert_eq!(r.stop, ModelStopReason::EndTurn);
    assert_eq!(
        r.usage,
        ModelUsage {
            input: 10,
            output: 20,
            cache_creation: 3,
            cache_read: 4
        }
    );
}

#[test]
fn parses_every_stop_reason_and_keeps_usage_of_incomplete_answers() {
    let parse = |stop: Value, details: Value| {
        parse_message(
            json!({"type": "message", "model": "m", "content": [], "stop_reason": stop,
                   "stop_details": details, "usage": {"input_tokens": 5, "output_tokens": 7}})
            .to_string()
            .as_bytes(),
        )
        .unwrap()
    };
    let cut = parse(json!("max_tokens"), json!(null));
    assert_eq!(cut.stop, ModelStopReason::MaxTokens);
    assert_eq!(cut.usage.output, 7);
    assert_eq!(
        parse(
            json!("refusal"),
            json!({"type": "refusal", "category": "cyber"})
        )
        .stop,
        ModelStopReason::Refusal {
            category: Some("cyber".into())
        }
    );
    assert_eq!(
        parse(json!("refusal"), json!(null)).stop,
        ModelStopReason::Refusal { category: None }
    );
    assert_eq!(
        parse(json!("stop_sequence"), json!(null)).stop,
        ModelStopReason::StopSequence
    );
    assert_eq!(
        parse(json!("pause_turn"), json!(null)).stop,
        ModelStopReason::Other {
            reason: "pause_turn".into()
        }
    );
}

#[test]
fn rejects_bodies_that_are_not_messages_and_reads_counts_and_error_messages() {
    assert_eq!(
        parse_message(b"<html>").unwrap_err().code(),
        ErrorCode::ParseError
    );
    assert_eq!(
        parse_message(br#"{"type":"error"}"#).unwrap_err().code(),
        ErrorCode::ParseError
    );
    assert_eq!(parse_count(br#"{"input_tokens": 1234}"#).unwrap(), 1234);
    assert!(parse_count(b"{}").is_err());
    assert_eq!(
        error_message(
            br#"{"type":"error","error":{"type":"invalid_request_error","message":"bad schema"}}"#
        )
        .as_deref(),
        Some("bad schema")
    );
    assert_eq!(error_message(b"not json"), None);
}
