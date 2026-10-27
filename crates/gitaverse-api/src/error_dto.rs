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

/// `message.fallback` with its `{name}` placeholders filled from `params`; unknown names and
/// unclosed braces stay as they are (TS `renderMessage` of `@gitaverse/host-node`; a name is
/// `\w+`). A value is written as JavaScript's `String(v)` writes it: strings as they are,
/// numbers as JS number text, `true`, `false`, `null`, arrays joined with `,` (a `null` item
/// empty) and objects as `[object Object]`.
///
/// The one home of message rendering for the core's embedders (the CLI and the desktop app's
/// repository backend), next to the [`MessageDto`] it renders.
pub fn render_message(message: &MessageDto) -> String {
    let Some(params) = &message.params else {
        return message.fallback.clone();
    };
    let text = &message.fallback;
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        if name_len > 0 && after.as_bytes().get(name_len) == Some(&b'}') {
            let name = &after[..name_len];
            if let Some(v) = params.get(name) {
                out.push_str(&js_string(v));
            } else {
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
            rest = &after[name_len + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// A value as JavaScript's `String(v)` writes it (see [`render_message`]).
fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if n.is_f64() {
                crate::wire::js_number_text(n.as_f64().unwrap_or(f64::NAN))
            } else {
                n.to_string()
            }
        }
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_owned(),
        // `Array.prototype.join`: `null` items are empty.
        Value::Array(items) => items
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    js_string(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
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

    fn message(fallback: &str, params: &Value) -> MessageDto {
        MessageDto {
            key: "k".to_owned(),
            fallback: fallback.to_owned(),
            params: params.as_object().map(|o| {
                o.iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect::<BTreeMap<_, _>>()
            }),
        }
    }

    #[test]
    fn renders_placeholders_as_javascript_string_writes_the_values() {
        // Rust test: TS `renderMessage` (host-node `cli/format.ts`).
        let p = json!({
            "s": "x", "i": -3, "u": 7, "f": 0.5, "big": 1e21, "tiny": 1.5e-7,
            "t": true, "z": null, "a": [1, null, "b", [2, 3]], "o": { "k": 1 }
        });
        assert_eq!(
            render_message(&message("{s} {i} {u} {f} {big} {tiny}", &p)),
            "x -3 7 0.5 1e+21 1.5e-7"
        );
        assert_eq!(
            render_message(&message("{t} {z} {a} {o}", &p)),
            "true null 1,,b,2,3 [object Object]"
        );
        assert_eq!(
            render_message(&message("{s}{s} {missing} {s {} {2x}", &p)),
            "xx {missing} {s {} {2x}"
        );
        assert_eq!(
            render_message(&message("No {params}", &Value::Null)),
            "No {params}"
        );
    }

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
