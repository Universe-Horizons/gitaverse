//! The error shape on the wire: an `AppError` without its cause, redacted again, with bounded
//! JSON details. Port of `errorDtoSchema` (`schemas/common.ts`) and `errorDtoOf`
//! (`internal/json-safe.ts`).

use std::collections::BTreeMap;

use gitaverse_kernel::{AppError, ErrorCode, MessageParam, STDERR_TAIL_MAX, redact};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Deepest nesting kept in details; deeper values become `"[Truncated]"`.
const MAX_DEPTH: usize = 8;
/// Most entries kept per array or object.
const MAX_ENTRIES: usize = 256;

/// A translatable text on the wire (TS `messageSchema`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageDto {
    /// Translation key (`error.api.invalidParams`).
    pub key: String,
    /// English text with `{name}` placeholders.
    pub fallback: String,
    /// Placeholder values (strings or numbers); absent when the message has none. Keys
    /// starting with `$` are escaped on the wire, as everywhere in an envelope.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::wire::opt_json_map"
    )]
    pub params: Option<BTreeMap<String, Value>>,
}

/// The redacted wire form of an `AppError` (TS `ErrorDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorDto {
    /// The error code, as the TS string.
    pub code: ErrorCode,
    /// The user-facing message.
    pub message: MessageDto,
    /// Whether retrying may succeed.
    pub retryable: bool,
    /// Redacted, bounded diagnostics (`exitCode`, `stderrTail`, `command`, `path`, ...).
    /// Plain JSON; on the wire its keys starting with `$` are escaped
    /// ([`wire::json_object`](crate::wire::json_object)).
    #[serde(with = "crate::wire::json_object")]
    pub details: Map<String, Value>,
}

impl ErrorDto {
    /// An error DTO built on this side of the wire (the client's own errors): no parameters,
    /// no details, retryable as the code's default.
    pub fn new(code: ErrorCode, key: impl Into<String>, fallback: impl Into<String>) -> Self {
        Self {
            code,
            message: MessageDto {
                key: key.into(),
                fallback: fallback.into(),
                params: None,
            },
            retryable: code.retryable_by_default(),
            details: Map::new(),
        }
    }

    /// The message parameter `name`, if any.
    pub fn param(&self, name: &str) -> Option<&Value> {
        self.message.params.as_ref().and_then(|p| p.get(name))
    }

    /// The wire form of `error` (TS `dto.error`): the message and details are redacted again
    /// (secrets registered after the error was built), strings are capped at
    /// [`STDERR_TAIL_MAX`] bytes (process output keeps its tail), nesting at 8 levels and
    /// arrays and objects at 256 entries. The cause is not sent.
    pub fn from_app_error(error: &AppError) -> Self {
        let message = error.message();
        let params = (!message.params.is_empty()).then(|| {
            message
                .params
                .iter()
                .map(|(k, v)| {
                    let value = match v {
                        MessageParam::Text(s) => Value::String(head(&redact(s), STDERR_TAIL_MAX)),
                        MessageParam::Number(n) => Value::from(*n),
                    };
                    ((*k).to_owned(), value)
                })
                .collect()
        });
        let details = match serde_json::to_value(error.details()) {
            Ok(Value::Object(map)) => match bound(Value::Object(map), None, 0) {
                Value::Object(map) => map,
                _ => Map::new(),
            },
            _ => Map::new(),
        };
        Self {
            code: error.code(),
            message: MessageDto {
                key: message.key.to_owned(),
                fallback: head(&redact(&message.fallback), STDERR_TAIL_MAX),
                params,
            },
            retryable: error.is_retryable(),
            details,
        }
    }
}

impl From<&AppError> for ErrorDto {
    fn from(error: &AppError) -> Self {
        Self::from_app_error(error)
    }
}

/// Keys whose string values are process output: only their tail is kept (TS `outputKey`).
fn is_output_key(key: &str) -> bool {
    ["stderr", "stdout", "stderrTail", "stdoutTail", "output"]
        .iter()
        .any(|k| k.eq_ignore_ascii_case(key))
}

pub(crate) fn bound(value: Value, key: Option<&str>, depth: usize) -> Value {
    match value {
        Value::String(s) => {
            let s = redact(&s);
            Value::String(if key.is_some_and(is_output_key) {
                tail(&s, STDERR_TAIL_MAX)
            } else {
                head(&s, STDERR_TAIL_MAX)
            })
        }
        Value::Array(items) if depth < MAX_DEPTH => Value::Array(
            items
                .into_iter()
                .take(MAX_ENTRIES)
                .map(|v| bound(v, None, depth + 1))
                .collect(),
        ),
        Value::Object(map) if depth < MAX_DEPTH => Value::Object(
            map.into_iter()
                .take(MAX_ENTRIES)
                .map(|(k, v)| {
                    let v = bound(v, Some(&k), depth + 1);
                    (k, v)
                })
                .collect(),
        ),
        Value::Array(_) | Value::Object(_) => Value::String("[Truncated]".to_owned()),
        other => other,
    }
}

/// The first `max` bytes of `text`, cut back to a character boundary.
fn head(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default().to_owned()
}

/// The last `max` bytes of `text`, moved forward to a character boundary.
fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text.get(start..).unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::Message;
    use serde_json::json;

    use super::*;

    #[test]
    fn maps_code_message_params_retryable_and_details() {
        let e = AppError::new(
            ErrorCode::NotFound,
            Message::new("error.api.unknownMethod", "Unknown method {method}.")
                .with_param("method", "nope"),
        )
        .retryable(true)
        .with_exit_code(2)
        .with_detail("method", "nope");
        let d = ErrorDto::from_app_error(&e);
        assert_eq!(d.code, ErrorCode::NotFound);
        assert_eq!(d.message.key, "error.api.unknownMethod");
        assert_eq!(d.message.params.unwrap()["method"], json!("nope"));
        assert!(d.retryable);
        assert_eq!(d.details["exitCode"], json!(2));
        assert_eq!(d.details["method"], json!("nope"));
        let text = serde_json::to_value(ErrorDto::from(&e)).unwrap();
        assert_eq!(text["code"], json!("NotFound"));
    }

    #[test]
    fn caps_strings_keeping_the_tail_of_process_output() {
        let long = format!("{}end", "a".repeat(STDERR_TAIL_MAX));
        let e = AppError::new(ErrorCode::GitFailed, Message::new("k", "f"))
            .with_detail("output", long.clone())
            .with_detail("note", long);
        let d = ErrorDto::from_app_error(&e);
        let output = d.details["output"].as_str().unwrap();
        assert_eq!(output.len(), STDERR_TAIL_MAX);
        assert!(output.ends_with("end"));
        let note = d.details["note"].as_str().unwrap();
        assert_eq!(note.len(), STDERR_TAIL_MAX);
        assert!(note.starts_with('a') && !note.ends_with("end"));
        assert!(d.message.params.is_none());
    }

    #[test]
    fn truncates_deep_nesting() {
        let mut v = Value::from(1);
        for _ in 0..12 {
            v = json!([v]);
        }
        let bounded = bound(json!({ "deep": v }), None, 0);
        let mut cursor = &bounded["deep"];
        let mut levels = 0;
        while let Value::Array(items) = cursor {
            cursor = &items[0];
            levels += 1;
        }
        assert_eq!(levels, MAX_DEPTH - 1);
        assert_eq!(cursor, &json!("[Truncated]"));
    }
}
