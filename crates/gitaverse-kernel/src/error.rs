//! The single error shape ([`AppError`]), its codes and the user-facing [`Message`]
//! (architecture.md §10). Port of `packages/kernel/src/errors.ts`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Serialize, Serializer};

use crate::secret::{MAX_DEPTH, TRUNCATED, redact, redact_keyed};

/// Maximum length, in UTF-8 bytes, kept of [`ErrorDetails::stderr_tail`] (4 KB).
pub const STDERR_TAIL_MAX: usize = 4096;

/// Machine-readable failure category. Serialised as the same strings as the TypeScript union.
///
/// Extended per wave, in the kernel only; adding a code is a public API change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ErrorCode {
    /// The path is not inside a git repository.
    NotARepository,
    /// No usable git executable was found.
    GitNotFound,
    /// The git executable is older than the supported minimum.
    GitVersionUnsupported,
    /// `index.lock` (or another lock file) is held by another process.
    IndexLocked,
    /// A merge, rebase, cherry-pick or similar operation is in progress.
    OperationInProgress,
    /// The operation stopped on conflicts.
    Conflict,
    /// A push was rejected because it is not a fast-forward.
    NonFastForward,
    /// Authentication failed.
    AuthFailed,
    /// A hook rejected the operation.
    HookRejected,
    /// There is nothing to commit.
    NothingToCommit,
    /// The operation would overwrite local changes.
    WouldOverwrite,
    /// The histories to combine share no common ancestor.
    UnrelatedHistories,
    /// The operation needs a clean working tree.
    UnstagedChanges,
    /// A `--force-with-lease` expectation did not hold.
    StaleInfo,
    /// `HEAD` is detached where a branch is required.
    DetachedHead,
    /// A revision could not be resolved.
    UnknownRevision,
    /// An argument was rejected before running anything.
    InvalidArgument,
    /// A precondition of the operation does not hold.
    PreconditionFailed,
    /// An undo step conflicts with later changes.
    UndoConflict,
    /// The data the request was based on is outdated.
    Stale,
    /// The object, file or reference does not exist.
    NotFound,
    /// The operation is not supported here.
    Unsupported,
    /// The caller cancelled the operation.
    Cancelled,
    /// The operation exceeded its deadline.
    Timeout,
    /// Output could not be parsed.
    ParseError,
    /// An I/O operation failed.
    Io,
    /// git failed in a way no other code describes.
    GitFailed,
    /// A defect: a broken invariant or an unexpected failure.
    Internal,
}

/// Every error code, as a runtime list (for schemas and exhaustiveness checks).
pub const ERROR_CODES: [ErrorCode; 28] = [
    ErrorCode::NotARepository,
    ErrorCode::GitNotFound,
    ErrorCode::GitVersionUnsupported,
    ErrorCode::IndexLocked,
    ErrorCode::OperationInProgress,
    ErrorCode::Conflict,
    ErrorCode::NonFastForward,
    ErrorCode::AuthFailed,
    ErrorCode::HookRejected,
    ErrorCode::NothingToCommit,
    ErrorCode::WouldOverwrite,
    ErrorCode::UnrelatedHistories,
    ErrorCode::UnstagedChanges,
    ErrorCode::StaleInfo,
    ErrorCode::DetachedHead,
    ErrorCode::UnknownRevision,
    ErrorCode::InvalidArgument,
    ErrorCode::PreconditionFailed,
    ErrorCode::UndoConflict,
    ErrorCode::Stale,
    ErrorCode::NotFound,
    ErrorCode::Unsupported,
    ErrorCode::Cancelled,
    ErrorCode::Timeout,
    ErrorCode::ParseError,
    ErrorCode::Io,
    ErrorCode::GitFailed,
    ErrorCode::Internal,
];

impl ErrorCode {
    /// The code's name, identical to the TypeScript string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotARepository => "NotARepository",
            Self::GitNotFound => "GitNotFound",
            Self::GitVersionUnsupported => "GitVersionUnsupported",
            Self::IndexLocked => "IndexLocked",
            Self::OperationInProgress => "OperationInProgress",
            Self::Conflict => "Conflict",
            Self::NonFastForward => "NonFastForward",
            Self::AuthFailed => "AuthFailed",
            Self::HookRejected => "HookRejected",
            Self::NothingToCommit => "NothingToCommit",
            Self::WouldOverwrite => "WouldOverwrite",
            Self::UnrelatedHistories => "UnrelatedHistories",
            Self::UnstagedChanges => "UnstagedChanges",
            Self::StaleInfo => "StaleInfo",
            Self::DetachedHead => "DetachedHead",
            Self::UnknownRevision => "UnknownRevision",
            Self::InvalidArgument => "InvalidArgument",
            Self::PreconditionFailed => "PreconditionFailed",
            Self::UndoConflict => "UndoConflict",
            Self::Stale => "Stale",
            Self::NotFound => "NotFound",
            Self::Unsupported => "Unsupported",
            Self::Cancelled => "Cancelled",
            Self::Timeout => "Timeout",
            Self::ParseError => "ParseError",
            Self::Io => "Io",
            Self::GitFailed => "GitFailed",
            Self::Internal => "Internal",
        }
    }

    /// The code named `name` (the TypeScript string), or `None` for an unknown name.
    pub fn from_name(name: &str) -> Option<Self> {
        ERROR_CODES.iter().copied().find(|c| c.as_str() == name)
    }

    /// Whether errors with this code are retryable unless stated otherwise: `true` for
    /// `IndexLocked`, `Timeout` and `Stale`.
    pub const fn retryable_by_default(self) -> bool {
        matches!(self, Self::IndexLocked | Self::Timeout | Self::Stale)
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A value of a [`Message`] placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageParam {
    /// A text value (redacted by [`AppError`]).
    Text(String),
    /// A number.
    Number(i64),
}

impl Serialize for MessageParam {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text(s) => serializer.serialize_str(s),
            Self::Number(n) => serializer.serialize_i64(*n),
        }
    }
}

impl From<&str> for MessageParam {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for MessageParam {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<i64> for MessageParam {
    fn from(value: i64) -> Self {
        Self::Number(value)
    }
}

impl From<i32> for MessageParam {
    fn from(value: i32) -> Self {
        Self::Number(i64::from(value))
    }
}

impl From<u32> for MessageParam {
    fn from(value: u32) -> Self {
        Self::Number(i64::from(value))
    }
}

impl From<u64> for MessageParam {
    fn from(value: u64) -> Self {
        Self::Number(i64::try_from(value).unwrap_or(i64::MAX))
    }
}

impl From<usize> for MessageParam {
    fn from(value: usize) -> Self {
        Self::Number(i64::try_from(value).unwrap_or(i64::MAX))
    }
}

/// A translatable, user-facing text: hosts translate `key`; `fallback` is English and may
/// contain `{name}` placeholders filled from `params`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Message {
    /// Translation key, e.g. `error.cancelled`.
    pub key: &'static str,
    /// English text with `{name}` placeholders.
    pub fallback: Cow<'static, str>,
    /// Placeholder values in insertion order (serialised as an object, omitted when empty).
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "params_as_map"
    )]
    pub params: Vec<(&'static str, MessageParam)>,
}

fn params_as_map<S: Serializer>(
    params: &[(&'static str, MessageParam)],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(params.len()))?;
    for (k, v) in params {
        map.serialize_entry(k, v)?;
    }
    map.end()
}

impl Message {
    /// A message without parameters.
    pub fn new(key: &'static str, fallback: impl Into<Cow<'static, str>>) -> Self {
        Self {
            key,
            fallback: fallback.into(),
            params: Vec::new(),
        }
    }

    /// Adds (or replaces) the placeholder `name`.
    #[must_use]
    pub fn with_param(mut self, name: &'static str, value: impl Into<MessageParam>) -> Self {
        let value = value.into();
        if let Some(slot) = self.params.iter_mut().find(|(k, _)| *k == name) {
            slot.1 = value;
        } else {
            self.params.push((name, value));
        }
        self
    }

    /// The value of placeholder `name`.
    pub fn param(&self, name: &str) -> Option<&MessageParam> {
        self.params.iter().find(|(k, _)| *k == name).map(|(_, v)| v)
    }

    fn redacted(self) -> Self {
        let fallback = match redact(&self.fallback) {
            Cow::Borrowed(_) => self.fallback,
            Cow::Owned(s) => Cow::Owned(s),
        };
        let params = self
            .params
            .into_iter()
            .map(|(k, v)| match v {
                MessageParam::Text(s) => (k, MessageParam::Text(redact(&s).into_owned())),
                n @ MessageParam::Number(_) => (k, n),
            })
            .collect();
        Self {
            key: self.key,
            fallback,
            params,
        }
    }
}

/// A structured diagnostic value stored in [`ErrorDetails`] (the JSON-like subset that
/// details carry). Redacted deeply by [`AppError`] and [`redact_value`](crate::redact_value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailValue {
    /// No value (`null`).
    Null,
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A string.
    Text(String),
    /// A list.
    List(Vec<DetailValue>),
    /// An object with string keys.
    Map(BTreeMap<String, DetailValue>),
}

impl DetailValue {
    /// The string, if this is [`DetailValue::Text`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s),
            _ => None,
        }
    }

    /// The integer, if this is [`DetailValue::Int`].
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    /// The boolean, if this is [`DetailValue::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

impl Serialize for DetailValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(b) => serializer.serialize_bool(*b),
            Self::Int(n) => serializer.serialize_i64(*n),
            Self::Text(s) => serializer.serialize_str(s),
            Self::List(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Self::Map(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (k, v) in entries {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

impl From<&str> for DetailValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for DetailValue {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<bool> for DetailValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for DetailValue {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<i32> for DetailValue {
    fn from(value: i32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<u32> for DetailValue {
    fn from(value: u32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<u64> for DetailValue {
    fn from(value: u64) -> Self {
        Self::Int(i64::try_from(value).unwrap_or(i64::MAX))
    }
}

impl From<usize> for DetailValue {
    fn from(value: usize) -> Self {
        Self::Int(i64::try_from(value).unwrap_or(i64::MAX))
    }
}

impl<T: Into<DetailValue>> From<Vec<T>> for DetailValue {
    fn from(value: Vec<T>) -> Self {
        Self::List(value.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<DetailValue>> From<Option<T>> for DetailValue {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

impl From<BTreeMap<String, DetailValue>> for DetailValue {
    fn from(value: BTreeMap<String, DetailValue>) -> Self {
        Self::Map(value)
    }
}

/// Structured diagnostics of an [`AppError`]. Every field is redacted when it is set.
///
/// Built only through the [`AppError`] builder methods, so a value of this type is always
/// redacted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stderr_tail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    git_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, DetailValue>,
}

impl ErrorDetails {
    /// The process exit code.
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }

    /// The redacted stderr tail, at most [`STDERR_TAIL_MAX`] bytes.
    pub fn stderr_tail(&self) -> Option<&str> {
        self.stderr_tail.as_deref()
    }

    /// The git version that produced the error.
    pub fn git_version(&self) -> Option<&str> {
        self.git_version.as_deref()
    }

    /// The redacted argv.
    pub fn command(&self) -> Option<&[String]> {
        self.command.as_deref()
    }

    /// The path concerned.
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// An additional detail by its (camelCase) key.
    pub fn get(&self, key: &str) -> Option<&DetailValue> {
        self.extra.get(key)
    }

    /// Every additional detail.
    pub fn extra(&self) -> &BTreeMap<String, DetailValue> {
        &self.extra
    }

    /// Whether no field is set.
    pub fn is_empty(&self) -> bool {
        self.exit_code.is_none()
            && self.stderr_tail.is_none()
            && self.git_version.is_none()
            && self.command.is_none()
            && self.path.is_none()
            && self.extra.is_empty()
    }
}

/// The redacted description of what caused an [`AppError`]: the messages of an error chain,
/// outermost first. Chains deeper than 16 levels end in a `[Truncated]` node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErrorCause {
    /// The redacted message of this level.
    pub message: String,
    /// The next level of the chain.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<Box<ErrorCause>>,
}

impl ErrorCause {
    fn from_error(error: &(dyn std::error::Error + '_), depth: usize) -> Self {
        if depth >= MAX_DEPTH {
            return Self::truncated();
        }
        Self {
            message: redact(&error.to_string()).into_owned(),
            cause: error
                .source()
                .map(|source| Box::new(Self::from_error(source, depth + 1))),
        }
    }

    fn truncated() -> Self {
        Self {
            message: TRUNCATED.to_owned(),
            cause: None,
        }
    }

    /// Iterates over the chain, starting with this level.
    pub fn chain(&self) -> impl Iterator<Item = &ErrorCause> {
        std::iter::successors(Some(self), |c| c.cause.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Inner {
    code: ErrorCode,
    message: Message,
    retryable: bool,
    details: ErrorDetails,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<ErrorCause>,
}

/// The one error shape used by every port, service and DTO.
///
/// Fields are private: [`AppError::new`] and every builder method redact what they store
/// (message fallback and text params, every detail, the cause), and the stderr tail is trimmed
/// to its last [`STDERR_TAIL_MAX`] bytes. Serialises to the TypeScript shape
/// `{ code, message, retryable, details, cause? }`.
#[derive(Clone, PartialEq, Eq)]
pub struct AppError(Box<Inner>);

impl AppError {
    /// An error with `code` and `message` (redacted), retryable by the code's default
    /// ([`ErrorCode::retryable_by_default`]) and without details.
    pub fn new(code: ErrorCode, message: Message) -> Self {
        Self(Box::new(Inner {
            code,
            message: message.redacted(),
            retryable: code.retryable_by_default(),
            details: ErrorDetails::default(),
            cause: None,
        }))
    }

    /// The canonical `Cancelled` error (the caller cancelled).
    pub fn cancelled() -> Self {
        Self::new(
            ErrorCode::Cancelled,
            Message::new("error.cancelled", "The operation was cancelled."),
        )
    }

    /// The canonical `Timeout` error for a deadline of `timeout` (in milliseconds in the
    /// message parameter `ms` and the detail `timeoutMs`).
    pub fn timeout(timeout: Duration) -> Self {
        let ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        Self::new(
            ErrorCode::Timeout,
            Message::new("error.timeout", "The operation timed out after {ms} ms.")
                .with_param("ms", ms),
        )
        .with_detail("timeoutMs", ms)
    }

    /// An `Internal` error (a defect) with the generic message and `reason` (redacted) as its
    /// cause.
    pub fn internal(reason: impl AsRef<str>) -> Self {
        Self::new(
            ErrorCode::Internal,
            Message::new("error.internal", "An unexpected error occurred."),
        )
        .with_cause_message(reason)
    }

    /// Overrides the default retryable flag.
    #[must_use]
    pub fn retryable(mut self, retryable: bool) -> Self {
        self.0.retryable = retryable;
        self
    }

    /// Sets the process exit code.
    #[must_use]
    pub fn with_exit_code(mut self, exit_code: i32) -> Self {
        self.0.details.exit_code = Some(exit_code);
        self
    }

    /// Sets the stderr tail: redacted, then trimmed to its last [`STDERR_TAIL_MAX`] bytes
    /// (starting on a whole character).
    #[must_use]
    pub fn with_stderr_tail(mut self, stderr: impl AsRef<str>) -> Self {
        let redacted = redact(stderr.as_ref());
        self.0.details.stderr_tail = Some(tail(&redacted, STDERR_TAIL_MAX).to_owned());
        self
    }

    /// Sets the git version.
    #[must_use]
    pub fn with_git_version(mut self, version: impl AsRef<str>) -> Self {
        self.0.details.git_version = Some(redact(version.as_ref()).into_owned());
        self
    }

    /// Sets the argv (each argument redacted).
    #[must_use]
    pub fn with_command<I, S>(mut self, argv: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.0.details.command = Some(
            argv.into_iter()
                .map(|a| redact(a.as_ref()).into_owned())
                .collect(),
        );
        self
    }

    /// Sets the path concerned.
    #[must_use]
    pub fn with_path(mut self, path: impl AsRef<str>) -> Self {
        self.0.details.path = Some(redact(path.as_ref()).into_owned());
        self
    }

    /// Adds a detail under `key` (camelCase, as in TypeScript), redacted deeply. A
    /// credential-like key (`password`, `token`, `authorization`, ...) stores `[REDACTED]`
    /// unless the value is null or empty. The keys `exitCode`, `stderrTail`, `gitVersion`,
    /// `command` and `path` set the matching typed field when the value has its type.
    #[must_use]
    pub fn with_detail(mut self, key: impl Into<String>, value: impl Into<DetailValue>) -> Self {
        let key = key.into();
        let value = value.into();
        match (key.as_str(), value) {
            ("exitCode", DetailValue::Int(n)) if i32::try_from(n).is_ok() => {
                self.0.details.exit_code = i32::try_from(n).ok();
            }
            ("stderrTail", DetailValue::Text(s)) => return self.with_stderr_tail(s),
            ("gitVersion", DetailValue::Text(s)) => return self.with_git_version(s),
            ("path", DetailValue::Text(s)) => return self.with_path(s),
            ("command", DetailValue::List(items))
                if items.iter().all(|i| matches!(i, DetailValue::Text(_))) =>
            {
                let argv: Vec<String> = items
                    .into_iter()
                    .filter_map(|i| match i {
                        DetailValue::Text(s) => Some(s),
                        _ => None,
                    })
                    .collect();
                return self.with_command(argv);
            }
            (_, value) => {
                let redacted = redact_keyed(&key, &value, 1);
                self.0.details.extra.insert(key, redacted);
            }
        }
        self
    }

    /// Records `error` and its `source()` chain (each message redacted) as the cause.
    #[must_use]
    pub fn with_cause<E: std::error::Error + ?Sized>(mut self, error: &E) -> Self {
        let message = redact(&error.to_string()).into_owned();
        self.0.cause = Some(ErrorCause {
            message,
            cause: error
                .source()
                .map(|source| Box::new(ErrorCause::from_error(source, 1))),
        });
        self
    }

    /// Records a plain text (redacted) as the cause.
    #[must_use]
    pub fn with_cause_message(mut self, message: impl AsRef<str>) -> Self {
        self.0.cause = Some(ErrorCause {
            message: redact(message.as_ref()).into_owned(),
            cause: None,
        });
        self
    }

    /// The error code.
    pub fn code(&self) -> ErrorCode {
        self.0.code
    }

    /// The user-facing message (redacted).
    pub fn message(&self) -> &Message {
        &self.0.message
    }

    /// Whether retrying the operation may succeed.
    pub fn is_retryable(&self) -> bool {
        self.0.retryable
    }

    /// The diagnostics (redacted).
    pub fn details(&self) -> &ErrorDetails {
        &self.0.details
    }

    /// The cause (redacted), if any.
    pub fn cause(&self) -> Option<&ErrorCause> {
        self.0.cause.as_ref()
    }

    /// Adds `partial` (whether any record was delivered) and `count` to the details of a
    /// stream error, unless the error already has `partial`.
    pub(crate) fn with_partial(self, delivered: u64) -> Self {
        if self.0.details.extra.contains_key("partial") {
            return self;
        }
        self.with_detail("partial", delivered > 0)
            .with_detail("count", delivered)
    }
}

impl fmt::Debug for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppError")
            .field("code", &self.0.code)
            .field("message", &self.0.message)
            .field("retryable", &self.0.retryable)
            .field("details", &self.0.details)
            .field("cause", &self.0.cause)
            .finish()
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0.code, self.0.message.fallback)
    }
}

impl std::error::Error for AppError {}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// The last `max` bytes of `text`, moved forward to the next character boundary.
fn tail(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text.get(start..).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::Secret;
    use crate::secret::{REDACTED, TRUNCATED};

    fn msg() -> Message {
        Message::new("test.key", "Something failed.")
    }

    #[test]
    fn lists_the_28_codes_of_architecture_md_10_without_duplicates() {
        assert_eq!(ERROR_CODES.len(), 28);
        let unique: std::collections::BTreeSet<_> = ERROR_CODES.iter().collect();
        assert_eq!(unique.len(), ERROR_CODES.len());
        assert!(ERROR_CODES.contains(&ErrorCode::Cancelled));
        assert!(ERROR_CODES.contains(&ErrorCode::Internal));
        for code in ERROR_CODES {
            assert_eq!(ErrorCode::from_name(code.as_str()), Some(code));
            assert_eq!(
                serde_json::to_value(code).unwrap(),
                serde_json::json!(code.as_str())
            );
        }
    }

    #[test]
    fn fills_defaults_and_freezes() {
        let e = AppError::new(ErrorCode::Io, msg());
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!({
                "code": "Io",
                "message": { "key": "test.key", "fallback": "Something failed." },
                "retryable": false,
                "details": {}
            })
        );
        assert!(e.cause().is_none());
        assert!(e.details().is_empty());
    }

    #[test]
    fn defaults_retryable_per_code() {
        for (code, retryable) in [
            (ErrorCode::IndexLocked, true),
            (ErrorCode::Timeout, true),
            (ErrorCode::Stale, true),
            (ErrorCode::Conflict, false),
            (ErrorCode::Internal, false),
        ] {
            assert_eq!(
                AppError::new(code, msg()).is_retryable(),
                retryable,
                "{code}"
            );
        }
    }

    #[test]
    fn honours_an_explicit_retryable() {
        assert!(
            !AppError::new(ErrorCode::Timeout, msg())
                .retryable(false)
                .is_retryable()
        );
    }

    #[derive(Debug)]
    struct TestError(String, Option<Box<TestError>>);
    impl fmt::Display for TestError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.0)
        }
    }
    impl std::error::Error for TestError {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.1
                .as_deref()
                .map(|e| e as &(dyn std::error::Error + 'static))
        }
    }

    #[test]
    fn redacts_url_credentials_in_every_field() {
        let url = "https://alice:hunter2@example.com/repo.git";
        let mut nested = BTreeMap::new();
        nested.insert("deep".to_owned(), DetailValue::from(vec![url]));
        let e = AppError::new(
            ErrorCode::AuthFailed,
            Message::new("auth", format!("cannot reach {url}"))
                .with_param("url", url)
                .with_param("attempts", 2),
        )
        .with_command(["git", "fetch", url])
        .with_stderr_tail(format!("fatal: unable to access '{url}/': 403"))
        .with_detail("nested", nested)
        .with_cause(&TestError(format!("fetch {url}"), None));
        let text = serde_json::to_string(&e).unwrap();
        assert!(!text.contains("hunter2"));
        assert!(!text.contains("alice"));
        assert_eq!(
            e.message().param("url"),
            Some(&MessageParam::Text(format!(
                "https://{REDACTED}@example.com/repo.git"
            )))
        );
        assert_eq!(
            e.message().param("attempts"),
            Some(&MessageParam::Number(2))
        );
        assert_eq!(
            e.details().command().unwrap(),
            [
                "git".to_owned(),
                "fetch".to_owned(),
                format!("https://{REDACTED}@example.com/repo.git")
            ]
        );
        assert_eq!(e.message().key, "auth");
    }

    #[test]
    fn redacts_authorization_headers() {
        let mut headers = BTreeMap::new();
        headers.insert(
            "Authorization".to_owned(),
            DetailValue::from("Basic dXNlcjpwYXNz"),
        );
        headers.insert("accept".to_owned(), DetailValue::from("json"));
        let e = AppError::new(ErrorCode::GitFailed, msg())
            .with_stderr_tail(
                "> GET /info/refs\r\n> Authorization: Bearer abc.def.ghi\r\n> Accept: */*",
            )
            .with_detail("headers", headers);
        assert_eq!(
            e.details().stderr_tail().unwrap(),
            format!("> GET /info/refs\r\n> Authorization: Bearer {REDACTED}\r\n> Accept: */*")
        );
        assert_eq!(
            serde_json::to_value(e.details().get("headers").unwrap()).unwrap(),
            serde_json::json!({ "Authorization": REDACTED, "accept": "json" })
        );
    }

    #[test]
    fn redacts_secret_values_wherever_they_appear() {
        let token = Secret::new("ghp_0123456789abcdefSECRET");
        let t = token.expose();
        let mut extra = BTreeMap::new();
        extra.insert("k".to_owned(), DetailValue::from(format!("x{t}y")));
        let e = AppError::new(
            ErrorCode::AuthFailed,
            Message::new("k", format!("token {t} rejected")).with_param("t", t),
        )
        .with_detail("stdin", vec![t])
        .with_detail("extra", extra)
        .with_cause_message(format!("response {t}"));
        assert!(!serde_json::to_string(&e).unwrap().contains(t));
        assert_eq!(e.message().fallback, format!("token {REDACTED} rejected"));
        let DetailValue::Map(m) = e.details().get("extra").unwrap() else {
            panic!("map expected")
        };
        assert_eq!(
            m.get("k").unwrap().as_str(),
            Some(&*format!("x{REDACTED}y"))
        );
    }

    #[test]
    fn keeps_only_the_last_4_kb_of_stderr_tail_after_redaction() {
        let long = format!("{}END", "x".repeat(10_000));
        let e = AppError::new(ErrorCode::GitFailed, msg()).with_stderr_tail(long);
        let kept = e.details().stderr_tail().unwrap();
        assert_eq!(kept.len(), STDERR_TAIL_MAX);
        assert!(kept.ends_with("END"));
    }

    #[test]
    fn does_not_mutate_its_input() {
        let path = String::from("https://u:p@h/x");
        let e = AppError::new(ErrorCode::Io, msg()).with_path(&path);
        assert_eq!(path, "https://u:p@h/x");
        assert_eq!(
            e.details().path(),
            Some(&*format!("https://{REDACTED}@h/x"))
        );
    }

    #[test]
    fn redacts_details_given_as_a_class_instance_without_touching_the_instance() {
        // Rust analogue: details built from a borrowed struct leave the struct unchanged.
        struct Diagnostics {
            url: String,
            password: String,
            stderr_tail: String,
        }
        let diagnostics = Diagnostics {
            url: "https://u:p@h/x".to_owned(),
            password: "pw".to_owned(),
            stderr_tail: format!("{}tail", "x".repeat(STDERR_TAIL_MAX)),
        };
        let e = AppError::new(ErrorCode::Io, msg())
            .with_detail("url", diagnostics.url.as_str())
            .with_detail("password", diagnostics.password.as_str())
            .with_stderr_tail(&diagnostics.stderr_tail);
        assert_eq!(
            e.details().get("url").unwrap().as_str(),
            Some(&*format!("https://{REDACTED}@h/x"))
        );
        assert_eq!(
            e.details().get("password").unwrap().as_str(),
            Some(REDACTED)
        );
        assert_eq!(e.details().stderr_tail().unwrap().len(), STDERR_TAIL_MAX);
        assert_eq!(diagnostics.url, "https://u:p@h/x");
        assert_eq!(diagnostics.stderr_tail.len(), STDERR_TAIL_MAX + 4);
    }

    #[test]
    fn accepts_created_and_wire_round_tripped_errors() {
        // Rust analogue of the structural guard: the serialised code names a known code and the
        // shape carries every field.
        let e = AppError::new(ErrorCode::NotFound, msg()).with_path("a");
        let json = serde_json::to_value(&e).unwrap();
        let code = json["code"].as_str().unwrap();
        assert_eq!(ErrorCode::from_name(code), Some(ErrorCode::NotFound));
        assert!(json["message"]["key"].is_string());
        assert!(json["message"]["fallback"].is_string());
        assert!(json["retryable"].is_boolean());
        assert!(json["details"].is_object());
    }

    #[test]
    fn rejects_unknown_code_names() {
        for name in ["Nope", "", "cancelled", "1"] {
            assert_eq!(ErrorCode::from_name(name), None, "{name}");
        }
    }

    #[test]
    fn cancelled() {
        let e = AppError::cancelled();
        assert_eq!(e.code(), ErrorCode::Cancelled);
        assert!(!e.is_retryable());
        assert_eq!(e.message().key, "error.cancelled");
    }

    #[test]
    fn timeout_carries_the_deadline() {
        let e = AppError::timeout(Duration::from_millis(250));
        assert_eq!(e.code(), ErrorCode::Timeout);
        assert!(e.is_retryable());
        assert_eq!(
            serde_json::to_value(&e.message().params).unwrap(),
            serde_json::json!([["ms", 250]])
        );
        assert_eq!(
            serde_json::to_value(e.message()).unwrap()["params"],
            serde_json::json!({ "ms": 250 })
        );
        assert!(e.message().fallback.contains("{ms}"));
        assert_eq!(e.details().get("timeoutMs"), Some(&DetailValue::Int(250)));
    }

    #[test]
    fn keeps_a_tail_of_exactly_4096_bytes_and_trims_4097_by_one() {
        let exact = "a".repeat(STDERR_TAIL_MAX);
        let e1 = AppError::new(ErrorCode::GitFailed, msg()).with_stderr_tail(&exact);
        assert_eq!(e1.details().stderr_tail(), Some(exact.as_str()));
        let e2 = AppError::new(ErrorCode::GitFailed, msg()).with_stderr_tail(format!("b{exact}"));
        assert_eq!(e2.details().stderr_tail(), Some(exact.as_str()));
    }

    #[test]
    fn skips_a_partial_character_at_the_cut_so_the_tail_starts_on_a_whole_code_point() {
        let text = format!("{}z", "😀".repeat(STDERR_TAIL_MAX));
        let e = AppError::new(ErrorCode::GitFailed, msg()).with_stderr_tail(text);
        let kept = e.details().stderr_tail().unwrap();
        // 4096 bytes would start one byte into an emoji; the next 3 bytes are skipped.
        assert_eq!(kept.len(), STDERR_TAIL_MAX - 3);
        assert_eq!(kept.chars().next(), Some('😀'));
        assert!(kept.ends_with('z'));
    }

    #[test]
    fn a_cut_on_a_character_boundary_is_kept() {
        let text = format!("z{}", "😀".repeat(STDERR_TAIL_MAX));
        let e = AppError::new(ErrorCode::GitFailed, msg()).with_stderr_tail(text);
        assert_eq!(e.details().stderr_tail().unwrap().len(), STDERR_TAIL_MAX);
    }

    #[test]
    fn leaves_a_non_string_stderr_tail_alone() {
        let e = AppError::new(ErrorCode::GitFailed, msg())
            .with_exit_code(128)
            .with_detail("other", "x");
        assert_eq!(e.details().exit_code(), Some(128));
        assert_eq!(e.details().stderr_tail(), None);
    }

    #[test]
    fn internal_default_message_is_stable() {
        let e = AppError::internal("x");
        assert_eq!(e.code(), ErrorCode::Internal);
        assert_eq!(
            e.message(),
            &Message::new("error.internal", "An unexpected error occurred.")
        );
        assert_eq!(e.cause().unwrap().message, "x");
    }

    #[test]
    fn with_detail_routes_typed_keys_to_their_fields() {
        let e = AppError::new(ErrorCode::GitFailed, msg())
            .with_detail("exitCode", 1)
            .with_detail("path", "https://u:p@h/")
            .with_detail("command", vec!["git", "push"]);
        assert_eq!(e.details().exit_code(), Some(1));
        assert_eq!(e.details().path(), Some(&*format!("https://{REDACTED}@h/")));
        assert_eq!(e.details().command().unwrap(), ["git", "push"]);
        assert!(e.details().extra().is_empty());
    }

    #[test]
    fn records_and_redacts_a_cause_chain() {
        let chain = TestError(
            "outer https://u:p@h/".to_owned(),
            Some(Box::new(TestError("inner https://u:p@h/".to_owned(), None))),
        );
        let e = AppError::new(ErrorCode::Io, msg()).with_cause(&chain);
        let messages: Vec<_> = e
            .cause()
            .unwrap()
            .chain()
            .map(|c| c.message.clone())
            .collect();
        assert_eq!(
            messages,
            [
                format!("outer https://{REDACTED}@h/"),
                format!("inner https://{REDACTED}@h/")
            ]
        );
    }

    #[test]
    fn counts_depth_through_error_causes() {
        let mut e = TestError("leaf".to_owned(), None);
        for i in 0..20 {
            e = TestError(format!("e{i}"), Some(Box::new(e)));
        }
        let err = AppError::new(ErrorCode::Io, msg()).with_cause(&e);
        let chain: Vec<_> = err.cause().unwrap().chain().collect();
        assert_eq!(chain.len(), 17);
        assert_eq!(chain.last().unwrap().message, TRUNCATED);
        assert!(chain[..16].iter().all(|c| c.message != TRUNCATED));
    }

    #[test]
    fn display_names_code_and_fallback() {
        assert_eq!(
            AppError::cancelled().to_string(),
            "Cancelled: The operation was cancelled."
        );
    }

    #[test]
    fn detail_values_convert_only_to_their_own_type() {
        let int = DetailValue::from(-3_i64);
        let flag = DetailValue::from(true);
        assert_eq!(int.as_i64(), Some(-3));
        assert_eq!(flag.as_bool(), Some(true));
        assert_eq!(DetailValue::from(false).as_bool(), Some(false));
        assert_eq!(flag.as_i64(), None);
        assert_eq!(int.as_bool(), None);
        assert_eq!(int.as_str(), None);
    }

    #[test]
    fn details_are_empty_only_when_no_field_is_set() {
        let base = || AppError::new(ErrorCode::Io, msg());
        assert!(base().details().is_empty());
        let one_field_each = [
            base().with_exit_code(1),
            base().with_stderr_tail("x"),
            base().with_git_version("2.45.0"),
            base().with_command(["git"]),
            base().with_path("p"),
            base().with_detail("extra", 1_i64),
        ];
        for e in one_field_each {
            assert!(!e.details().is_empty(), "{e:?}");
        }
        assert_eq!(
            base().with_git_version("2.45.0").details().git_version(),
            Some("2.45.0")
        );
    }

    #[test]
    fn typed_keys_of_the_wrong_shape_stay_extra_details() {
        let e = AppError::new(ErrorCode::Io, msg())
            .with_detail("exitCode", i64::MAX)
            .with_detail(
                "command",
                DetailValue::List(vec![DetailValue::from("git"), DetailValue::from(1_i64)]),
            );
        assert_eq!(e.details().exit_code(), None);
        assert_eq!(
            e.details().get("exitCode"),
            Some(&DetailValue::Int(i64::MAX))
        );
        assert_eq!(e.details().command(), None);
        assert!(
            matches!(e.details().get("command"), Some(DetailValue::List(items)) if items.len() == 2)
        );
    }

    #[test]
    fn debug_lists_every_part() {
        let e = AppError::internal("boom").with_exit_code(2);
        let debug = format!("{e:?}");
        assert!(
            debug.starts_with("AppError { code: Internal, message: "),
            "{debug}"
        );
        assert!(debug.contains("retryable: false"), "{debug}");
        assert!(debug.contains("exit_code: Some(2)"), "{debug}");
        assert!(
            debug.contains("cause: Some(ErrorCause { message: \"boom\""),
            "{debug}"
        );
    }
}
