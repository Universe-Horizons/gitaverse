//! Parameter validation: zod schemas become serde types (structure) plus [`Validate`]
//! (refinements: lengths, ranges, `refine` checks), reporting zod-style issues with the TS
//! issue paths (`a.b[0].c`, `(root)`). Port of `issuePath` and `invalidParams`
//! (`server.ts`); rust-coding-standards.md §14.4.

use std::any::Any;
use std::fmt;

use gitaverse_kernel::{AppError, DetailValue, ErrorCode, Message};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::envelope::Payload;

/// Most issues reported per request (TS `maxIssues`).
pub const MAX_ISSUES: usize = 20;

/// The zod issue code of an [`Issue`], serialised as the zod string (`invalid_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueCode {
    /// Wrong JSON type, or a required field is missing.
    InvalidType,
    /// A literal did not match.
    InvalidLiteral,
    /// A string is outside an enum.
    InvalidEnumValue,
    /// The discriminator of a tagged union is unknown.
    InvalidUnionDiscriminator,
    /// No member of a union matched.
    InvalidUnion,
    /// A strict object has keys it does not declare.
    UnrecognizedKeys,
    /// A string, array or number is below its minimum.
    TooSmall,
    /// A string, array or number is above its maximum.
    TooBig,
    /// A string does not match its format (regex, URL, ...).
    InvalidString,
    /// A `refine` check failed (`invalid object id`).
    Custom,
}

impl IssueCode {
    /// The zod string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidType => "invalid_type",
            Self::InvalidLiteral => "invalid_literal",
            Self::InvalidEnumValue => "invalid_enum_value",
            Self::InvalidUnionDiscriminator => "invalid_union_discriminator",
            Self::InvalidUnion => "invalid_union",
            Self::UnrecognizedKeys => "unrecognized_keys",
            Self::TooSmall => "too_small",
            Self::TooBig => "too_big",
            Self::InvalidString => "invalid_string",
            Self::Custom => "custom",
        }
    }
}

impl fmt::Display for IssueCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One validation failure (TS zod issue reduced to `{ path, code, message }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    /// The TS issue path (`spec.params.indices[0]`, `(root)` for the top level).
    pub path: String,
    /// The zod issue code.
    pub code: IssueCode,
    /// The message; the TS (zod) text where a test asserts it.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Key(String),
    Index(usize),
}

fn render(path: &[Segment]) -> String {
    let mut out = String::new();
    for segment in path {
        match segment {
            Segment::Index(i) => {
                out.push('[');
                out.push_str(&i.to_string());
                out.push(']');
            }
            Segment::Key(k) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(k);
            }
        }
    }
    if out.is_empty() {
        "(root)".to_owned()
    } else {
        out
    }
}

/// The issues found while validating a value, with the path of the field being checked.
#[derive(Debug, Default)]
pub struct Issues {
    path: Vec<Segment>,
    issues: Vec<Issue>,
}

impl Issues {
    /// No issues, at the root.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `check` with `name` appended to the current path.
    pub fn field(&mut self, name: &str, check: impl FnOnce(&mut Self)) -> &mut Self {
        self.path.push(Segment::Key(name.to_owned()));
        check(self);
        self.path.pop();
        self
    }

    /// Runs `check` with the array index `index` appended to the current path.
    pub fn index(&mut self, index: usize, check: impl FnOnce(&mut Self)) -> &mut Self {
        self.path.push(Segment::Index(index));
        check(self);
        self.path.pop();
        self
    }

    /// Validates `value` as the field `name`.
    pub fn nested<T: Validate + ?Sized>(&mut self, name: &str, value: &T) -> &mut Self {
        self.field(name, |issues| value.validate(issues))
    }

    /// Records an issue at the current path.
    pub fn add(&mut self, code: IssueCode, message: impl Into<String>) -> &mut Self {
        self.issues.push(Issue {
            path: render(&self.path),
            code,
            message: message.into(),
        });
        self
    }

    /// Records an issue at the current path unless `ok`.
    pub fn check(&mut self, ok: bool, code: IssueCode, message: impl Into<String>) -> &mut Self {
        if !ok {
            self.add(code, message);
        }
        self
    }

    /// Records `issues` found by decoding or validating a nested value on its own (their
    /// paths relative to that value, `(root)` for the value itself) at the current path: a
    /// `z.unknown()` field checked against a schema chosen at run time (api-local's
    /// `commands.run` spec, TS `ctx.addIssue({ ...issue, path: ['params', ...issue.path] })`).
    pub fn merge(&mut self, issues: impl IntoIterator<Item = Issue>) -> &mut Self {
        let base = render(&self.path);
        for issue in issues {
            let path = if self.path.is_empty() {
                issue.path
            } else if issue.path == "(root)" {
                base.clone()
            } else if issue.path.starts_with('[') {
                format!("{base}{}", issue.path)
            } else {
                format!("{base}.{}", issue.path)
            };
            self.issues.push(Issue { path, ..issue });
        }
        self
    }

    /// True when nothing failed.
    pub fn is_empty(&self) -> bool {
        self.issues.is_empty()
    }

    /// The issues so far, in the order they were found.
    pub fn issues(&self) -> &[Issue] {
        &self.issues
    }

    /// The issues.
    pub fn into_vec(self) -> Vec<Issue> {
        self.issues
    }
}

/// The refinements of a zod schema beyond its structure (`.min`, `.max`, `.int`, `.regex`,
/// `.refine`), checked after serde built the value. Structure (types, required fields, enum
/// strings, unknown keys of strict objects) is serde's job.
pub trait Validate {
    /// Adds an issue for every failing refinement, in field declaration order.
    fn validate(&self, issues: &mut Issues);
}

impl<T: Validate + ?Sized> Validate for Box<T> {
    fn validate(&self, issues: &mut Issues) {
        (**self).validate(issues);
    }
}

impl<T: Validate> Validate for Option<T> {
    fn validate(&self, issues: &mut Issues) {
        if let Some(value) = self {
            value.validate(issues);
        }
    }
}

impl<T: Validate> Validate for Vec<T> {
    fn validate(&self, issues: &mut Issues) {
        for (i, item) in self.iter().enumerate() {
            issues.index(i, |issues| item.validate(issues));
        }
    }
}

/// Decodes a payload into `T`: the typed value itself in process (no copy when unshared),
/// otherwise its JSON form through serde. Structural failures are one issue with the path of
/// the failing field (serde stops at the first one); refinements are not checked here. As in
/// zod, a struct (`z.object`) or a tagged union is read from a JSON object only, never from an
/// array of positional fields.
///
/// # Errors
///
/// The structural issue (or an `invalid_type` at the root when a typed payload cannot even be
/// serialised).
pub fn decode_payload<T>(payload: Payload) -> Result<T, Vec<Issue>>
where
    T: DeserializeOwned + Clone + Any + Send + Sync,
{
    let other = match payload.downcast::<T>() {
        Ok(value) => return Ok(value),
        Err(other) => other,
    };
    let json = other.to_json().map_err(|e| {
        vec![Issue {
            path: render(&[]),
            code: IssueCode::InvalidType,
            message: e.message().fallback.to_string(),
        }]
    })?;
    // zod's object semantics: a struct is never read from an array (crate::strict).
    serde_path_to_error::deserialize::<_, T>(crate::strict::Strict(json))
        .map_err(|e| vec![structural_issue(&e)])
}

/// [`decode_payload`] followed by [`Validate::validate`]: what the server does with request
/// parameters before calling a handler.
///
/// # Errors
///
/// The structural issue, or every failing refinement.
pub fn decode_params<T>(payload: Payload) -> Result<T, Vec<Issue>>
where
    T: DeserializeOwned + Validate + Clone + Any + Send + Sync,
{
    let value: T = decode_payload(payload)?;
    let mut issues = Issues::new();
    value.validate(&mut issues);
    if issues.is_empty() {
        Ok(value)
    } else {
        Err(issues.into_vec())
    }
}

/// The text between the first pair of backticks of a serde message (the `name` of a missing field).
fn backticked(message: &str) -> Option<&str> {
    let (_, rest) = message.split_once('`')?;
    rest.split_once('`').map(|(inner, _)| inner)
}

fn structural_issue(error: &serde_path_to_error::Error<serde_json::Error>) -> Issue {
    let mut path: Vec<Segment> = error
        .path()
        .iter()
        .filter_map(|segment| match segment {
            serde_path_to_error::Segment::Seq { index } => Some(Segment::Index(*index)),
            serde_path_to_error::Segment::Map { key } => Some(Segment::Key(key.clone())),
            serde_path_to_error::Segment::Enum { .. } | serde_path_to_error::Segment::Unknown => {
                None
            }
        })
        .collect();
    let message = error.inner().to_string();
    let code = if message.starts_with("missing field") {
        // zod reports a missing field at the field's own path.
        if let Some(field) = backticked(&message) {
            path.push(Segment::Key(field.to_owned()));
        }
        IssueCode::InvalidType
    } else if message.starts_with("unknown field") {
        // zod reports unrecognized keys at the object's path, not at the key.
        if let Some(field) = backticked(&message)
            && path.last() == Some(&Segment::Key(field.to_owned()))
        {
            path.pop();
        }
        IssueCode::UnrecognizedKeys
    } else if message.starts_with("unknown variant") {
        IssueCode::InvalidEnumValue
    } else if message.starts_with("invalid length") {
        IssueCode::TooSmall
    } else {
        IssueCode::InvalidType
    };
    Issue {
        path: render(&path),
        code,
        message,
    }
}

/// `InvalidArgument` listing the failing field paths (TS `invalidParams`): message key
/// `error.api.invalidParams`, `{method}` and `{fields}` parameters, and details `method`,
/// `fields` (unique paths in order) and `issues` (at most [`MAX_ISSUES`]).
pub fn invalid_params(method: &str, issues: &[Issue]) -> AppError {
    let issues = issues.get(..MAX_ISSUES).unwrap_or(issues);
    let mut fields: Vec<String> = Vec::new();
    for issue in issues {
        if !fields.contains(&issue.path) {
            fields.push(issue.path.clone());
        }
    }
    let listed: Vec<DetailValue> = issues
        .iter()
        .map(|i| {
            DetailValue::Map(
                [
                    ("path".to_owned(), DetailValue::from(i.path.as_str())),
                    ("code".to_owned(), DetailValue::from(i.code.as_str())),
                    ("message".to_owned(), DetailValue::from(i.message.as_str())),
                ]
                .into_iter()
                .collect(),
            )
        })
        .collect();
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.api.invalidParams",
            "Invalid parameters for {method}: {fields}.",
        )
        .with_param("method", method)
        .with_param("fields", fields.join(", ")),
    )
    .with_detail("method", method)
    .with_detail("fields", fields)
    .with_detail("issues", DetailValue::List(listed))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Inner {
        c: String,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Params {
        name: String,
        a: Vec<Inner>,
    }

    impl Validate for Inner {
        fn validate(&self, issues: &mut Issues) {
            issues.field("c", |i| {
                i.check(!self.c.is_empty(), IssueCode::TooSmall, "too short");
            });
        }
    }

    impl Validate for Params {
        fn validate(&self, issues: &mut Issues) {
            issues.field("a", |i| self.a.validate(i));
            issues.field("name", |i| {
                i.check(self.name.len() <= 3, IssueCode::TooBig, "too long");
            });
        }
    }

    #[test]
    fn refinement_issues_carry_ts_paths_and_build_invalid_argument() {
        let params = Params {
            name: "long name".into(),
            a: vec![Inner { c: "x".into() }, Inner { c: String::new() }],
        };
        let issues = decode_params::<Params>(Payload::value(params)).unwrap_err();
        let paths: Vec<&str> = issues.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, ["a[1].c", "name"]);
        let e = invalid_params("test.echo", &issues);
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        let dto = crate::ErrorDto::from_app_error(&e);
        assert_eq!(dto.details["fields"], json!(["a[1].c", "name"]));
        assert_eq!(dto.message.params.unwrap()["fields"], json!("a[1].c, name"));
    }

    #[test]
    fn structural_issues_point_at_the_failing_field() {
        let missing = decode_payload::<Params>(Payload::Json(json!({ "a": [] }))).unwrap_err();
        assert_eq!(missing[0].path, "name");
        assert_eq!(missing[0].code, IssueCode::InvalidType);
        let wrong =
            decode_payload::<Params>(Payload::Json(json!({ "name": "n", "a": [{ "c": 1 }] })))
                .unwrap_err();
        assert_eq!(wrong[0].path, "a[0].c");
        let root = decode_payload::<Params>(Payload::Json(json!(3))).unwrap_err();
        assert_eq!(root[0].path, "(root)");
    }

    #[test]
    fn merged_issues_are_prefixed_with_the_current_path() {
        let nested = |path: &str| Issue {
            path: path.to_owned(),
            code: IssueCode::Custom,
            message: "bad".into(),
        };
        let mut issues = Issues::new();
        issues.merge([nested("x")]);
        issues.field("spec", |i| {
            i.field("params", |i| {
                i.merge([nested("(root)"), nested("indices[0]"), nested("[2]")]);
            });
        });
        let paths: Vec<String> = issues.into_vec().into_iter().map(|i| i.path).collect();
        assert_eq!(
            paths,
            [
                "x",
                "spec.params",
                "spec.params.indices[0]",
                "spec.params[2]"
            ]
        );
    }

    #[test]
    fn caps_reported_issues() {
        let issues: Vec<Issue> = (0..30)
            .map(|i| Issue {
                path: format!("f{i}"),
                code: IssueCode::Custom,
                message: "bad".into(),
            })
            .collect();
        let dto = crate::ErrorDto::from_app_error(&invalid_params("m", &issues));
        assert_eq!(dto.details["fields"].as_array().unwrap().len(), MAX_ISSUES);
    }
}
