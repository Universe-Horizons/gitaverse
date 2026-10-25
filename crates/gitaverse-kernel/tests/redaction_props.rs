//! Redaction properties that register arbitrary secrets in the process-wide registry
//! (port of the `AppError.create` property of `packages/kernel/src/secret.prop.test.ts`).
//!
//! They live in their own test binary, which is its own process: an arbitrary secret such as
//! `h` would otherwise mask text in unit tests running concurrently.

use std::collections::BTreeMap;

use gitaverse_kernel::{AppError, DetailValue, ErrorCode, Message, MessageParam, REDACTED, Secret};
use proptest::prelude::*;

/// Markers are replaced by a character no generated secret contains, so markers cannot hide
/// leaks.
fn unmask(s: &str) -> String {
    s.replace(REDACTED, "\u{0}")
}

proptest! {
    #[test]
    fn never_leaks_a_secret_through_app_error_nested_anywhere(
        value in "[^\u{0}]{1,24}",
        noise in "(?s).{0,40}",
    ) {
        let secret = Secret::new(value);
        let s = secret.expose();
        let mut inner = BTreeMap::new();
        inner.insert("b".to_owned(), DetailValue::from(s));
        let mut nested = BTreeMap::new();
        nested.insert("a".to_owned(), DetailValue::List(vec![DetailValue::Map(inner)]));
        let e = AppError::new(
            ErrorCode::AuthFailed,
            Message::new("k", format!("{noise}{s}")).with_param("p", format!("{s}{noise}")),
        )
        .with_stderr_tail(format!("{noise}{s}"))
        .with_command(["git", s])
        .with_detail("nested", nested)
        .with_cause_message(format!("{s}{noise}"));

        let DetailValue::Map(nested) = e.details().get("nested").unwrap() else {
            panic!("nested map expected");
        };
        let DetailValue::List(a) = &nested["a"] else {
            panic!("list expected");
        };
        let DetailValue::Map(first) = &a[0] else {
            panic!("map expected");
        };
        let Some(MessageParam::Text(p)) = e.message().param("p") else {
            panic!("text param expected");
        };
        let fields = [
            e.message().fallback.to_string(),
            p.clone(),
            e.details().stderr_tail().unwrap().to_owned(),
            e.details().command().unwrap()[1].clone(),
            first["b"].as_str().unwrap().to_owned(),
            e.cause().unwrap().message.clone(),
        ];
        for f in fields {
            prop_assert!(!unmask(&f).contains(s));
        }
    }
}

#[test]
fn a_registered_secret_is_masked_by_the_global_redact() {
    let secret = Secret::new("global-registry-secret-0815");
    assert_eq!(
        gitaverse_kernel::redact(&format!("x {} y", secret.expose())),
        format!("x {REDACTED} y")
    );
}
