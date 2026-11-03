//! Request bodies and response parsing of the Messages API.
//!
//! The body has no `thinking`, `temperature`, `top_p`, `top_k` or assistant turn: the port's
//! request type cannot express them, and the default model rejects all of them.

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{ModelRequest, ModelResponse, ModelStopReason, ModelUsage, TextBlock};
use serde_json::{Map, Value, json};

fn blocks(list: &[TextBlock]) -> Value {
    Value::Array(
        list.iter()
            .map(|b| {
                let mut block = json!({ "type": "text", "text": b.text });
                if b.cache
                    && let Value::Object(m) = &mut block
                {
                    m.insert("cache_control".into(), json!({ "type": "ephemeral" }));
                }
                block
            })
            .collect(),
    )
}

fn output_config(req: &ModelRequest) -> Result<Value> {
    let mut config = Map::new();
    config.insert("effort".into(), json!(req.effort.as_str()));
    if let Some(schema) = &req.output_schema {
        let parsed: Value = serde_json::from_str(schema).map_err(|e| {
            AppError::new(
                ErrorCode::InvalidArgument,
                Message::new(
                    "claude.request.schema",
                    "The output schema is not valid JSON.",
                ),
            )
            .with_cause(&e)
        })?;
        config.insert(
            "format".into(),
            json!({ "type": "json_schema", "schema": parsed }),
        );
    }
    Ok(Value::Object(config))
}

fn messages(req: &ModelRequest) -> Value {
    json!([{ "role": "user", "content": blocks(&req.user) }])
}

/// The body of `POST /v1/messages`.
///
/// # Errors
///
/// `InvalidArgument` when the output schema is not JSON.
pub fn messages_body(req: &ModelRequest) -> Result<Value> {
    let mut body = Map::new();
    body.insert("model".into(), json!(req.model));
    body.insert("max_tokens".into(), json!(req.max_tokens));
    body.insert("output_config".into(), output_config(req)?);
    body.insert("system".into(), blocks(&req.system));
    body.insert("messages".into(), messages(req));
    if req.fallback {
        body.insert("fallbacks".into(), json!("default"));
    }
    Ok(Value::Object(body))
}

/// The body of `POST /v1/messages/count_tokens`: the same prompt and output configuration (the
/// schema adds input tokens), without `max_tokens` and `fallbacks`, which the endpoint does not
/// take.
///
/// # Errors
///
/// `InvalidArgument` when the output schema is not JSON.
pub fn count_tokens_body(req: &ModelRequest) -> Result<Value> {
    let mut body = Map::new();
    body.insert("model".into(), json!(req.model));
    body.insert("output_config".into(), output_config(req)?);
    body.insert("system".into(), blocks(&req.system));
    body.insert("messages".into(), messages(req));
    Ok(Value::Object(body))
}

fn malformed(what: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "claude.response.malformed",
            "The API answered with an unexpected response: {what}.",
        )
        .with_param("what", what.to_owned()),
    )
}

fn count(usage: &Value, field: &str) -> u64 {
    usage.get(field).and_then(Value::as_u64).unwrap_or(0)
}

fn stop_reason(v: &Value) -> ModelStopReason {
    match v.get("stop_reason").and_then(Value::as_str) {
        Some("end_turn") => ModelStopReason::EndTurn,
        Some("max_tokens") => ModelStopReason::MaxTokens,
        Some("stop_sequence") => ModelStopReason::StopSequence,
        Some("refusal") => ModelStopReason::Refusal {
            category: v
                .get("stop_details")
                .and_then(|d| d.get("category"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
        Some(other) => ModelStopReason::Other {
            reason: other.to_owned(),
        },
        None => ModelStopReason::Other {
            reason: "missing".to_owned(),
        },
    }
}

/// A 2xx Messages response. Only `text` blocks are joined; `thinking` and `redacted_thinking`
/// blocks are skipped.
///
/// # Errors
///
/// `ParseError` when the body is not a message object.
pub fn parse_message(body: &[u8]) -> Result<ModelResponse> {
    let v: Value = serde_json::from_slice(body).map_err(|_| malformed("not JSON"))?;
    if v.get("type").and_then(Value::as_str) != Some("message") {
        return Err(malformed("not a message"));
    }
    let usage = v.get("usage").cloned().unwrap_or(Value::Null);
    let text = v
        .get("content")
        .and_then(Value::as_array)
        .map(|content| {
            content
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default();
    Ok(ModelResponse {
        id: v
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        served_model: v
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        stop: stop_reason(&v),
        text,
        usage: ModelUsage {
            input: count(&usage, "input_tokens"),
            output: count(&usage, "output_tokens"),
            cache_creation: count(&usage, "cache_creation_input_tokens"),
            cache_read: count(&usage, "cache_read_input_tokens"),
        },
        reported_cost_micro_usd: None,
    })
}

/// A 2xx `count_tokens` response.
///
/// # Errors
///
/// `ParseError` without a numeric `input_tokens`.
pub fn parse_count(body: &[u8]) -> Result<u64> {
    let v: Value = serde_json::from_slice(body).map_err(|_| malformed("not JSON"))?;
    v.get("input_tokens")
        .and_then(Value::as_u64)
        .ok_or_else(|| malformed("no input_tokens"))
}

/// `error.message` of an error body, when there is one.
pub fn error_message(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    v.get("error")?
        .get("message")?
        .as_str()
        .map(|s| s.chars().take(500).collect())
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
