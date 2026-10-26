//! Port of `errors.test.ts`.

use gitaverse_hosting_common::js::date_parse;
use serde_json::json;

use super::*;

fn res(status: u16, body: &str, headers: &[(&str, &str)]) -> HttpResponse {
    HttpResponse {
        status,
        headers: headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        body: body.as_bytes().to_vec(),
        url: "https://api.bitbucket.org/2.0/x".to_owned(),
    }
}

fn res_json(status: u16, body: &serde_json::Value) -> HttpResponse {
    res(status, &body.to_string(), &[])
}

fn now() -> i64 {
    date_parse("2024-01-01T00:00:00Z").unwrap()
}

fn map(r: &HttpResponse) -> AppError {
    error_from_response(r, now(), "GET /2.0/x")
}

fn retry_after(value: Option<&str>) -> Option<i64> {
    let headers: BTreeMap<String, String> = value
        .map(|v| ("retry-after".to_owned(), v.to_owned()))
        .into_iter()
        .collect();
    retry_after_ms(&headers, now())
}

#[test]
fn reads_seconds_and_http_dates_clamps_and_ignores_junk() {
    assert_eq!(retry_after(Some("120")), Some(120_000));
    assert_eq!(retry_after(Some(" 0 ")), Some(0));
    assert_eq!(
        retry_after(Some("Mon, 01 Jan 2024 00:00:30 GMT")),
        Some(30_000)
    );
    assert_eq!(retry_after(Some("Sun, 31 Dec 2023 23:00:00 GMT")), Some(0));
    assert_eq!(retry_after(Some("999999999")), Some(3_600_000));
    assert_eq!(
        retry_after(Some("99999999999999999999999")),
        Some(3_600_000)
    );
    assert_eq!(retry_after(Some("soon")), None);
    assert_eq!(retry_after(Some("-5")), None);
    assert_eq!(retry_after(None), None);
}

#[test]
fn joins_message_detail_and_field_errors_and_shortens() {
    let body = json!({
        "error": {
            "message": "Bad",
            "detail": "why",
            "fields": { "title": ["required", "short"], "n": 3 },
        },
    });
    assert_eq!(
        server_message(body.to_string().as_bytes()).as_deref(),
        Some("Bad why title: required; short")
    );
    assert_eq!(
        server_message(br#"{"message":"top level"}"#).as_deref(),
        Some("top level")
    );
    assert_eq!(server_message(b"<html>"), None);
    assert_eq!(server_message(b"[]"), None);
    let long = json!({ "error": { "message": "x".repeat(1000) } });
    assert_eq!(
        server_message(long.to_string().as_bytes()).map(|m| m.len()),
        Some(303)
    );
}

/// TS `it.each` table `status %i is %s (retryable %s)`, one row per status.
#[test]
fn status_maps_to_code_and_retryable() {
    let rows = [
        (401, ErrorCode::AuthFailed, false),
        (403, ErrorCode::AuthFailed, false),
        (404, ErrorCode::NotFound, false),
        (400, ErrorCode::InvalidArgument, false),
        (409, ErrorCode::PreconditionFailed, false),
        (422, ErrorCode::InvalidArgument, false),
        (429, ErrorCode::Io, true),
        (500, ErrorCode::Io, true),
        (502, ErrorCode::Io, true),
        (503, ErrorCode::Io, true),
        (408, ErrorCode::Io, true),
        (418, ErrorCode::Io, false),
        (301, ErrorCode::Io, false),
    ];
    for (status, code, retryable) in rows {
        let e = map(&res_json(status, &json!({ "error": { "message": "m" } })));
        assert_eq!(e.code(), code, "{status}");
        assert_eq!(e.is_retryable(), retryable, "{status}");
        assert_eq!(
            e.details()
                .get("status")
                .and_then(gitaverse_kernel::DetailValue::as_i64),
            Some(i64::from(status))
        );
        assert_eq!(
            e.details()
                .get("request")
                .and_then(gitaverse_kernel::DetailValue::as_str),
            Some("GET /2.0/x")
        );
    }
}

#[test]
fn rate_limits_carry_reason_and_retry_after_ms_with_a_default() {
    let a = map(&res(429, "", &[("retry-after", "7")]));
    assert_eq!(
        a.details()
            .get("reason")
            .and_then(gitaverse_kernel::DetailValue::as_str),
        Some("rateLimited")
    );
    assert_eq!(
        a.details()
            .get("retryAfterMs")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(7000)
    );
    let b = map(&res(429, "", &[]));
    assert_eq!(
        b.details()
            .get("retryAfterMs")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(60_000)
    );
    let c = map(&res(403, "", &[("retry-after", "3")]));
    assert_eq!(c.code(), ErrorCode::Io);
    assert_eq!(
        c.details()
            .get("reason")
            .and_then(gitaverse_kernel::DetailValue::as_str),
        Some("rateLimited")
    );
    assert!(!is_rate_limited(&res(403, "", &[])));
}

#[test]
fn a_400_that_says_the_thing_exists_is_already_exists() {
    let e = map(&res_json(
        400,
        &json!({ "error": { "message": "Repository with this Slug and Owner already exists" } }),
    ));
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        e.details()
            .get("reason")
            .and_then(gitaverse_kernel::DetailValue::as_str),
        Some("alreadyExists")
    );
}

#[test]
fn a_missing_issue_tracker_is_unsupported_any_other_404_is_not_found() {
    assert_eq!(
        map(&res_json(
            404,
            &json!({ "error": { "message": "Repository has no issue tracker." } })
        ))
        .code(),
        ErrorCode::Unsupported
    );
    let disabled = map(&res_json(
        404,
        &json!({ "error": { "message": "Issue tracker is disabled" } }),
    ));
    assert_eq!(
        disabled
            .details()
            .get("feature")
            .and_then(gitaverse_kernel::DetailValue::as_str),
        Some("issues")
    );
    assert_eq!(map(&res(404, "not json", &[])).code(), ErrorCode::NotFound);
}

#[test]
fn includes_the_server_text_and_redacts_credentials_echoed_by_the_server() {
    let e = map(&res_json(
        401,
        &json!({ "error": { "message": "bad token ?access_token=abc123def&x=1" } }),
    ));
    assert!(e.message().fallback.contains("bad token"));
    assert!(!e.message().fallback.contains("abc123def"));
}
