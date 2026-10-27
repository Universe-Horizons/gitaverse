//! The envelope: the one frame shape every transport carries (requests, responses, errors,
//! events and cancellations). Port of `packages/api/src/envelope.ts`.
//!
//! Payloads ([`Payload`]) stay typed on the in-process transport (no serialisation, shared by
//! reference) and are JSON only where a frame crosses a text boundary (the channel transport,
//! `--json` output). Serialising an [`Envelope`] with serde gives the TS wire shape:
//! `{"kind": "request", "id": ..., "method": ..., "params": ..., "meta": ...}`.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use gitaverse_kernel::{AppError, Priority, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error_dto::ErrorDto;

/// A value that can travel in a [`Payload`]: typed in process, JSON at a text boundary.
///
/// Implemented for every `Serialize + Debug + Send + Sync + 'static` type; DTOs never
/// implement it by hand.
pub trait WireValue: Any + Send + Sync + fmt::Debug {
    /// The JSON form of the value (what a JSON transport writes).
    ///
    /// # Errors
    ///
    /// `Internal` when the value's `Serialize` implementation fails (a defect).
    fn to_json(&self) -> Result<serde_json::Value>;

    /// The value as `Any`, for the typed receiver's downcast.
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;
}

impl<T> WireValue for T
where
    T: Serialize + Any + Send + Sync + fmt::Debug,
{
    fn to_json(&self) -> Result<serde_json::Value> {
        serde_json::to_value(self)
            .map_err(|e| AppError::internal(format!("wire value not serialisable: {e}")))
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

/// The parameters, result or event payload of a frame.
///
/// The default is JSON `null` (what a frame without `params` or `result`, TS `undefined`,
/// carries).
#[derive(Clone)]
pub enum Payload {
    /// JSON from a text transport; the receiver decodes it with serde into the typed value.
    Json(serde_json::Value),
    /// A typed value passed by reference (in-process transport; zero-copy).
    Value(Arc<dyn WireValue>),
}

impl Default for Payload {
    fn default() -> Self {
        Self::Json(serde_json::Value::Null)
    }
}

impl Payload {
    /// A typed payload.
    pub fn value<T: WireValue>(value: T) -> Self {
        Self::Value(Arc::new(value))
    }

    /// The JSON form of the payload.
    ///
    /// # Errors
    ///
    /// `Internal` when a typed value cannot be serialised.
    pub fn to_json(&self) -> Result<serde_json::Value> {
        match self {
            Self::Json(v) => Ok(v.clone()),
            Self::Value(v) => v.to_json(),
        }
    }

    /// Whether both payloads are the same shared value (in process, passed by reference).
    pub fn same_value(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Value(a), Self::Value(b)) => std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b)),
            _ => false,
        }
    }

    /// The typed value when this payload holds a `T` (in process), without copying it when the
    /// payload is its only owner. `Err(self)` for JSON payloads and other types: callers then
    /// decode the JSON form ([`decode_payload`](crate::decode_payload) does both).
    ///
    /// # Errors
    ///
    /// Returns the payload unchanged when it does not hold a `T`.
    pub fn downcast<T: Any + Clone + Send + Sync>(self) -> std::result::Result<T, Self> {
        match self {
            Self::Value(v) => {
                let keep = Arc::clone(&v);
                match v.into_any().downcast::<T>() {
                    Ok(typed) => {
                        Ok(Arc::try_unwrap(typed).unwrap_or_else(|shared| (*shared).clone()))
                    }
                    Err(_) => Err(Self::Value(keep)),
                }
            }
            json @ Self::Json(_) => Err(json),
        }
    }
}

impl fmt::Debug for Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(v) => f.debug_tuple("Json").field(v).finish(),
            Self::Value(v) => f.debug_tuple("Value").field(v).finish(),
        }
    }
}

impl Serialize for Payload {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Json(v) => v.serialize(serializer),
            Self::Value(v) => v
                .to_json()
                .map_err(|e| serde::ser::Error::custom(e.message().fallback.as_ref()))?
                .serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Payload {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        serde_json::Value::deserialize(deserializer).map(Self::Json)
    }
}

/// Per-request metadata (TS `RequestMeta`): correlation id, priority and server-side deadline.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestMeta {
    /// Joins the request's log records; defaults to `<connection>:<id>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// Scheduling priority handed to the services (default `interactive`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    /// Server-side deadline in milliseconds; exceeding it answers `Timeout`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// A frame on a transport (TS `Envelope`). Request ids are chosen by the client, unique per
/// connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Envelope {
    /// A call.
    Request {
        /// Request id (1 to 256 characters).
        id: String,
        /// Method name (`repos.open`).
        method: String,
        /// Parameters, validated by the server against the method's types.
        #[serde(default)]
        params: Payload,
        /// Correlation id, priority and deadline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta: Option<RequestMeta>,
    },
    /// A successful answer.
    Response {
        /// The request's id.
        id: String,
        /// The method's result.
        #[serde(default)]
        result: Payload,
    },
    /// A failed answer.
    Error {
        /// The request's id.
        id: String,
        /// The redacted error.
        error: ErrorDto,
    },
    /// A server event.
    Event {
        /// Event name (`repo.changed`).
        event: String,
        /// The event's payload.
        #[serde(default)]
        payload: Payload,
    },
    /// The client gave up on a request.
    Cancel {
        /// The request's id.
        id: String,
    },
}

impl Envelope {
    /// The request id of the frame (`None` for events).
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Request { id, .. }
            | Self::Response { id, .. }
            | Self::Error { id, .. }
            | Self::Cancel { id } => Some(id),
            Self::Event { .. } => None,
        }
    }

    /// The TS `kind` of the frame.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Request { .. } => "request",
            Self::Response { .. } => "response",
            Self::Error { .. } => "error",
            Self::Event { .. } => "event",
            Self::Cancel { .. } => "cancel",
        }
    }
}

/// Length of `s` as TS measures it (UTF-16 code units), for the zod `.min`/`.max` bounds.
pub fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

const PRIORITIES: [&str; 4] = ["interactive", "visible", "background", "maintenance"];

fn string_within(v: Option<&serde_json::Value>, min: usize, max: usize) -> bool {
    v.and_then(serde_json::Value::as_str)
        .is_some_and(|s| (min..=max).contains(&js_len(s)))
}

fn valid_meta(meta: Option<&serde_json::Value>) -> bool {
    let Some(meta) = meta else { return true };
    let Some(map) = meta.as_object() else {
        return false;
    };
    map.iter().all(|(k, v)| match k.as_str() {
        "correlationId" => string_within(Some(v), 1, 256),
        "priority" => v.as_str().is_some_and(|p| PRIORITIES.contains(&p)),
        "timeoutMs" => v
            .as_f64()
            .is_some_and(|n| n.fract() == 0.0 && n > 0.0 && n <= 2_147_483_647.0),
        _ => false,
    })
}

fn valid_error_dto(error: Option<&serde_json::Value>) -> bool {
    let Some(error) = error.and_then(serde_json::Value::as_object) else {
        return false;
    };
    let code_ok = error
        .get("code")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|c| gitaverse_kernel::ErrorCode::from_name(c).is_some());
    let message_ok = error
        .get("message")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|m| {
            m.get("key").is_some_and(serde_json::Value::is_string)
                && m.get("fallback").is_some_and(serde_json::Value::is_string)
                && m.get("params").is_none_or(|p| {
                    p.as_object()
                        .is_some_and(|p| p.values().all(|v| v.is_string() || v.is_number()))
                })
        });
    let retryable_ok = error
        .get("retryable")
        .is_some_and(serde_json::Value::is_boolean);
    let details_ok = error
        .get("details")
        .is_some_and(|d| d.is_object() && crate::wire::unescape_keys(d.clone()).is_ok());
    code_ok && message_ok && retryable_ok && details_ok
}

/// Whether `value` (a frame in its wire JSON form) is a well-formed envelope (TS `isEnvelope`,
/// `envelopeSchema`): the kind, request ids of 1 to 256 characters (other ids at most 256), a
/// method or event name of 1 to 256 characters, a strict `meta` (correlation id of 1 to 256
/// characters, a known priority, a positive integer deadline up to 2^31 - 1 ms) and a
/// well-formed error DTO. Payloads are not inspected: the receiver decodes them into their
/// types.
pub fn is_envelope(value: &serde_json::Value) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    match map.get("kind").and_then(serde_json::Value::as_str) {
        Some("request") => {
            string_within(map.get("id"), 1, 256)
                && string_within(map.get("method"), 1, 256)
                && valid_meta(map.get("meta"))
        }
        Some("response") => string_within(map.get("id"), 0, 256),
        Some("error") => string_within(map.get("id"), 0, 256) && valid_error_dto(map.get("error")),
        Some("event") => string_within(map.get("event"), 1, 256),
        Some("cancel") => string_within(map.get("id"), 1, 256),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Echo {
        value: u32,
    }

    #[test]
    fn typed_payloads_downcast_without_serialising_and_refuse_other_types() {
        let p = Payload::value(Echo { value: 7 });
        let back = p.clone().downcast::<Echo>().unwrap();
        assert_eq!(back, Echo { value: 7 });
        assert!(matches!(p.downcast::<String>(), Err(Payload::Value(_))));
        assert!(
            Payload::Json(serde_json::json!({"value": 7}))
                .downcast::<Echo>()
                .is_err()
        );
    }

    #[test]
    fn envelopes_serialise_to_the_ts_wire_shape_and_back() {
        let frame = Envelope::Request {
            id: "r1".into(),
            method: "test.echo".into(),
            params: Payload::value(Echo { value: 1 }),
            meta: Some(RequestMeta {
                correlation_id: None,
                priority: Some(Priority::Background),
                timeout_ms: Some(50),
            }),
        };
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(
            text,
            r#"{"kind":"request","id":"r1","method":"test.echo","params":{"value":1},"meta":{"priority":"background","timeoutMs":50}}"#
        );
        let back: Envelope = serde_json::from_str(&text).unwrap();
        assert_eq!(back.kind(), "request");
        let Envelope::Request { params, .. } = back else {
            panic!("not a request");
        };
        assert_eq!(params.to_json().unwrap(), serde_json::json!({"value": 1}));
        let cancel: Envelope = serde_json::from_str(r#"{"kind":"cancel","id":"x"}"#).unwrap();
        assert_eq!(cancel.kind(), "cancel");
    }
}
