//! Port of `errors.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use gitaverse_kernel::{DetailValue, Secret};

use super::*;
use crate::test_util::text_param as param;

fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// `2024-01-01T00:00:00Z` in milliseconds.
const NOW: u64 = 1_704_067_200_000;

fn ctx() -> FailureContext<'static> {
    FailureContext {
        what: "testing",
        now_ms: NOW,
    }
}

fn failure(status: u16, body: &str, h: &[(&str, &str)]) -> AppError {
    let h = headers(h);
    map_failure(
        &FailedResponse {
            status,
            headers: &h,
            body: body.as_bytes(),
        },
        ctx(),
    )
}

fn limited(status: u16, h: &[(&str, &str)], message: &str) -> bool {
    let h = headers(h);
    is_rate_limited(
        &FailedResponse {
            status,
            headers: &h,
            body: b"",
        },
        &ApiMessage::text(message),
    )
}

// --- apiMessage -------------------------------------------------------------------------------

#[test]
fn api_message_reads_message_and_errors_strings_and_objects() {
    assert_eq!(
        api_message(br#"{"message":"bad","errors":["a",{"message":"b"},{"x":1},3],"url":"u"}"#),
        ApiMessage {
            message: "bad".to_owned(),
            errors: vec!["a".to_owned(), "b".to_owned()],
        }
    );
}

#[test]
fn api_message_strips_html_and_collapses_whitespace_for_non_json_bodies() {
    assert_eq!(
        api_message(b"<html><body><h1>502   Bad\nGateway</h1></body></html>").message,
        "502 Bad Gateway"
    );
    assert_eq!(api_message(b"").message, "");
}

#[test]
fn api_message_handles_json_of_other_shapes_and_clips_long_text() {
    assert_eq!(api_message(b"[1]"), ApiMessage::default());
    assert_eq!(api_message(b"\"s\""), ApiMessage::default());
    assert_eq!(api_message(b"null"), ApiMessage::default());
    let long = serde_json::json!({ "message": "x".repeat(1000) }).to_string();
    assert_eq!(api_message(long.as_bytes()).message.len(), 303);
    let many: Vec<String> = (0..50).map(|i| format!("e{i}")).collect();
    let body = serde_json::json!({ "errors": many }).to_string();
    assert_eq!(api_message(body.as_bytes()).errors.len(), 10);
}

#[test]
fn api_message_only_looks_at_the_first_64_kib_of_a_huge_body() {
    let big = vec![120u8; 5_000_000];
    assert!(api_message(&big).message.len() <= 303);
}

#[test]
fn api_message_decodes_invalid_utf8_with_replacement_characters() {
    assert_eq!(text_of(&[0x61, 0xff, 0x62]), "a\u{fffd}b");
}

// --- isRateLimited ----------------------------------------------------------------------------

#[test]
fn is_rate_limited_429_always_403_only_with_signals_503_only_with_remaining_0_others_never() {
    assert!(limited(429, &[], ""));
    assert!(!limited(403, &[], "forbidden"));
    assert!(limited(403, &[("retry-after", "5")], ""));
    assert!(limited(403, &[("x-ratelimit-remaining", "0")], ""));
    assert!(limited(403, &[], "Too Many Requests"));
    assert!(!limited(503, &[("retry-after", "5")], ""));
    assert!(limited(503, &[("x-ratelimit-remaining", "0")], ""));
    assert!(!limited(500, &[], "rate limit"));
    assert!(!limited(401, &[], "rate limit"));
}

// --- retryAfterMs -----------------------------------------------------------------------------

#[test]
fn retry_after_ms_seconds_fractional_seconds_http_dates_reset_epochs_and_defaults() {
    let r = |pairs: &[(&str, &str)]| retry_after_ms(&headers(pairs), NOW);
    assert_eq!(r(&[("retry-after", "30")]), 30_000);
    assert_eq!(r(&[("retry-after", "0.5")]), 500);
    assert_eq!(
        r(&[("retry-after", "Mon, 01 Jan 2024 00:01:00 GMT")]),
        60_000
    );
    let reset = (NOW / 1000 + 90).to_string();
    assert_eq!(r(&[("x-ratelimit-reset", &reset)]), 90_000);
    assert_eq!(r(&[]), 60_000);
    assert_eq!(r(&[("retry-after", "soon")]), 60_000);
    assert_eq!(r(&[("retry-after", "")]), 60_000);
    assert_eq!(r(&[("x-ratelimit-reset", "abc")]), 60_000);
}

#[test]
fn retry_after_ms_is_never_negative_and_capped_at_one_hour() {
    let r = |pairs: &[(&str, &str)]| retry_after_ms(&headers(pairs), NOW);
    assert_eq!(r(&[("retry-after", "-5")]), 0);
    assert_eq!(r(&[("retry-after", "Sun, 31 Dec 2023 00:00:00 GMT")]), 0);
    assert_eq!(r(&[("retry-after", "999999")]), 3_600_000);
    assert_eq!(r(&[("x-ratelimit-reset", "99999999999")]), 3_600_000);
}

// --- mapFailure -------------------------------------------------------------------------------

/// TS `it.each` rows: `status %i is %s`.
fn status_is(status: u16, expected: ErrorCode) {
    assert_eq!(
        failure(status, r#"{"message":"m"}"#, &[]).code(),
        expected,
        "{status}"
    );
}

#[test]
fn map_failure_status_401_is_auth_failed() {
    status_is(401, ErrorCode::AuthFailed);
}

#[test]
fn map_failure_status_403_is_auth_failed() {
    status_is(403, ErrorCode::AuthFailed);
}

#[test]
fn map_failure_status_404_is_not_found() {
    status_is(404, ErrorCode::NotFound);
}

#[test]
fn map_failure_status_410_is_not_found() {
    status_is(410, ErrorCode::NotFound);
}

#[test]
fn map_failure_status_422_is_invalid_argument() {
    status_is(422, ErrorCode::InvalidArgument);
}

#[test]
fn map_failure_status_500_is_io() {
    status_is(500, ErrorCode::Io);
}

#[test]
fn map_failure_status_502_is_io() {
    status_is(502, ErrorCode::Io);
}

#[test]
fn map_failure_status_418_is_io() {
    status_is(418, ErrorCode::Io);
}

#[test]
fn map_failure_status_400_is_io() {
    status_is(400, ErrorCode::Io);
}

#[test]
fn map_failure_status_409_is_io() {
    status_is(409, ErrorCode::Io);
}

#[test]
fn map_failure_5xx_and_rate_limits_are_retryable_4xx_are_not() {
    assert!(failure(500, "", &[]).is_retryable());
    assert!(failure(429, "", &[]).is_retryable());
    assert!(!failure(418, "", &[]).is_retryable());
    assert!(!failure(404, "", &[]).is_retryable());
}

#[test]
fn map_failure_a_422_lists_the_field_errors_details_carry_the_status_and_what() {
    let e = failure(
        422,
        r#"{"message":"Validation","errors":["Title empty"]}"#,
        &[],
    );
    assert_eq!(
        e.details().get("errors"),
        Some(&DetailValue::from(vec!["Title empty"]))
    );
    assert_eq!(
        e.details().get("status").and_then(DetailValue::as_i64),
        Some(422)
    );
    assert_eq!(
        e.details().get("what").and_then(DetailValue::as_str),
        Some("testing")
    );
    assert!(param(&e, "text").unwrap().contains("Title empty"));
}

#[test]
fn map_failure_a_rate_limit_has_reason_and_retry_after_ms() {
    let e = failure(429, "", &[("retry-after", "7")]);
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("rateLimited")
    );
    assert_eq!(
        e.details()
            .get("retryAfterMs")
            .and_then(DetailValue::as_i64),
        Some(7000)
    );
    assert_eq!(e.message().param("seconds"), Some(&MessageParam::Number(7)));
}

#[test]
fn map_failure_an_empty_error_body_falls_back_to_the_status_line() {
    assert_eq!(
        param(&failure(404, "", &[]), "text").as_deref(),
        Some("HTTP 404")
    );
}

#[test]
fn map_failure_redacts_registered_secrets_echoed_by_the_server() {
    let t = "tok-9f8e7d6c5b4a";
    let _registered = Secret::new(t);
    let body = serde_json::json!({ "message": format!("bad {t}") }).to_string();
    let e = failure(401, &body, &[]);
    let json = serde_json::to_string(&e).unwrap();
    assert!(!json.contains(t), "{json}");
}

// --- precondition and badPayload --------------------------------------------------------------

#[test]
fn precondition_and_bad_payload_carry_a_machine_readable_reason() {
    let p = precondition("headChanged", "merging", &ApiMessage::default(), 409);
    assert_eq!(p.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        p.details().get("reason").and_then(DetailValue::as_str),
        Some("headChanged")
    );
    assert_eq!(
        p.details().get("status").and_then(DetailValue::as_i64),
        Some(409)
    );
    assert_eq!(
        p.details().get("what").and_then(DetailValue::as_str),
        Some("merging")
    );
    assert_eq!(param(&p, "text").as_deref(), Some("headChanged"));
    assert_eq!(
        param(
            &precondition("x", "w", &ApiMessage::text("server says no"), 405),
            "text"
        )
        .as_deref(),
        Some("server says no")
    );
    assert_eq!(bad_payload("listing", "oops").code(), ErrorCode::ParseError);
}
