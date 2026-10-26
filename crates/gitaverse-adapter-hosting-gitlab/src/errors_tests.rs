//! Port of `errors.test.ts`.

use gitaverse_kernel::{ErrorCode, Secret};

use super::*;
use crate::test_harness::{detail_int, detail_str, rendered};

const NOW: i64 = 1_700_000_000_000;

fn res(status: u16, body: &str, headers: &[(&str, &str)]) -> RawResponse {
    RawResponse::new(status, body, headers)
}

fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// `new Date(ms).toUTCString()`.
fn utc_string(ms: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil from days (H. Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        DAYS[usize::try_from(days.rem_euclid(7)).unwrap()],
        d,
        MONTHS[usize::try_from(m - 1).unwrap()],
        y,
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

// --- serverMessage --------------------------------------------------------------------------------

#[test]
fn reads_string_array_and_object_messages_and_the_error_fields() {
    assert_eq!(
        server_message(r#"{"message":"404 Project Not Found"}"#),
        "404 Project Not Found"
    );
    assert_eq!(server_message(r#"{"message":["a","b"]}"#), "a; b");
    assert!(
        server_message(r#"{"message":{"title":["is too long"],"base":["bad"]}}"#)
            .contains("title is too long")
    );
    assert_eq!(
        server_message(r#"{"error":"invalid_token","error_description":"expired"}"#),
        "invalid_token; expired"
    );
}

#[test]
fn is_empty_for_non_json_non_objects_and_unknown_shapes_caps_and_collapses() {
    assert_eq!(server_message("<html>502</html>"), "");
    assert_eq!(server_message("[1]"), "");
    assert_eq!(server_message("null"), "");
    assert_eq!(server_message(r#"{"message":42}"#), "");
    assert_eq!(server_message(r#"{"message":"a\n\n  b"}"#), "a b");
    let long = server_message(&serde_json::json!({ "message": "x".repeat(5000) }).to_string());
    assert!(long.len() <= 303);
    assert!(long.ends_with("..."));
}

#[test]
fn stops_descending_into_deeply_nested_messages() {
    assert_eq!(
        server_message(r#"{"message":{"a":{"b":{"c":{"d":["deep"]}}}}}"#),
        ""
    );
}

// --- retry-after ----------------------------------------------------------------------------------

#[test]
fn parses_seconds_and_http_dates_clamps_and_rejects_junk() {
    assert_eq!(parse_retry_after(Some("30"), NOW), Some(30_000));
    assert_eq!(parse_retry_after(Some(" 0 "), NOW), Some(0));
    assert_eq!(
        parse_retry_after(Some(&utc_string(NOW + 5000)), NOW),
        Some(5000)
    );
    assert_eq!(
        parse_retry_after(Some(&utc_string(NOW - 5000)), NOW),
        Some(0)
    );
    assert_eq!(parse_retry_after(Some("999999999"), NOW), Some(3_600_000));
    assert_eq!(parse_retry_after(Some("soon"), NOW), None);
    assert_eq!(parse_retry_after(Some("-5"), NOW), None);
    assert_eq!(parse_retry_after(None, NOW), None);
}

#[test]
fn falls_back_to_ratelimit_reset_epoch_seconds_then_to_a_minute() {
    assert_eq!(retry_after_ms(&headers(&[("retry-after", "3")]), NOW), 3000);
    let ahead = (NOW / 1000 + 12).to_string();
    let behind = (NOW / 1000 - 12).to_string();
    assert_eq!(
        retry_after_ms(&headers(&[("ratelimit-reset", &ahead)]), NOW),
        12_000
    );
    assert_eq!(
        retry_after_ms(&headers(&[("ratelimit-reset", &behind)]), NOW),
        0
    );
    assert_eq!(
        retry_after_ms(&headers(&[("ratelimit-reset", "x")]), NOW),
        60_000
    );
    assert_eq!(retry_after_ms(&headers(&[]), NOW), 60_000);
}

// --- mapHttpError ---------------------------------------------------------------------------------

#[test]
fn status_429_is_a_retryable_io_with_reason_and_retry_after_ms() {
    let e = map_http_error(
        &res(429, r#"{"message":"Retry later"}"#, &[("retry-after", "7")]),
        NOW,
    );
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
    assert_eq!(detail_str(&e, "reason"), Some("rateLimited"));
    assert_eq!(detail_int(&e, "retryAfterMs"), Some(7000));
}

#[test]
fn status_403_with_retry_after_is_a_rate_limit_403_without_is_auth_failed() {
    assert!(is_rate_limited(&res(403, "", &[("retry-after", "1")])));
    assert_eq!(
        map_http_error(&res(403, r#"{"message":"403 Forbidden"}"#, &[]), NOW).code(),
        ErrorCode::AuthFailed
    );
    assert_eq!(
        map_http_error(&res(401, "", &[]), NOW).code(),
        ErrorCode::AuthFailed
    );
}

#[test]
fn maps_the_remaining_statuses() {
    let map = |status: u16, body: &str| map_http_error(&res(status, body, &[]), NOW);
    assert_eq!(map(404, "").code(), ErrorCode::NotFound);
    assert_eq!(
        map(400, r#"{"message":"title is missing"}"#).code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(map(422, "").code(), ErrorCode::InvalidArgument);
    let dup = map(400, r#"{"message":{"name":["has already been taken"]}}"#);
    assert_eq!(dup.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&dup, "reason"), Some("alreadyExists"));
    assert_eq!(
        detail_str(
            &map(405, r#"{"message":"405 Method Not Allowed"}"#),
            "reason"
        ),
        Some("notMergeable")
    );
    assert_eq!(
        detail_str(&map(406, r#"{"message":"Cannot merge a draft"}"#), "reason"),
        Some("draft")
    );
    assert_eq!(
        detail_str(&map(409, r#"{"message":"SHA does not match"}"#), "reason"),
        Some("conflict")
    );
    assert_eq!(
        detail_str(
            &map(
                409,
                r#"{"message":"Another open merge request already exists"}"#
            ),
            "reason"
        ),
        Some("alreadyExists")
    );
    let server = map(502, "<html>");
    assert_eq!(server.code(), ErrorCode::Io);
    assert!(server.is_retryable());
    assert!(rendered(&map(302, "")).contains("redirect"));
    assert!(!map(302, "").is_retryable());
    let other = map(418, "");
    assert_eq!(other.code(), ErrorCode::Io);
    assert!(!other.is_retryable());
}

#[test]
fn never_carries_a_registered_token_from_the_server_text() {
    let token = Secret::new("glpat-LEAKY-1234567890");
    let body = serde_json::json!({ "message": format!("bad {}", token.expose()) }).to_string();
    let e = map_http_error(&res(401, &body, &[]), NOW);
    assert!(!serde_json::to_string(&e).unwrap().contains(token.expose()));
}

#[test]
fn utc_string_matches_to_utc_string() {
    // Rust-only check of the test helper against values recorded with Node 22.
    assert_eq!(
        utc_string(1_700_000_005_000),
        "Tue, 14 Nov 2023 22:13:25 GMT"
    );
    assert_eq!(utc_string(0), "Thu, 01 Jan 1970 00:00:00 GMT");
}
