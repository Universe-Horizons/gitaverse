//! Port of `errors.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use gitaverse_kernel::Secret;
use serde_json::json;

use gitaverse_kernel::DetailValue;

use super::*;
use crate::test_util::render;

const NOW: i64 = 1_700_000_000_000;

struct Res {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl Res {
    fn failed(&self) -> FailedResponse<'_> {
        FailedResponse {
            status: self.status,
            headers: &self.headers,
            body: &self.body,
        }
    }
}

fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn res(status: u16, body: &Value, hs: &[(&str, &str)]) -> Res {
    let body = match body {
        Value::String(s) => s.clone().into_bytes(),
        other => other.to_string().into_bytes(),
    };
    Res {
        status,
        headers: headers(hs),
        body,
    }
}

fn ctx() -> FailureContext<'static> {
    FailureContext {
        what: "doing it",
        now_ms: NOW,
    }
}

fn msg(message: &str) -> ApiMessage {
    ApiMessage {
        message: message.to_owned(),
        errors: Vec::new(),
    }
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
    // Civil from days (Howard Hinnant's algorithm).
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

// ---- apiMessage ------------------------------------------------------------------------------

#[test]
fn reads_message_and_flattens_errors() {
    let m = api_message(
        json!({
            "message": "Validation Failed",
            "errors": [
                { "resource": "Issue", "field": "title", "code": "missing_field" },
                "plain",
                { "message": "m" },
                5,
                {},
            ],
        })
        .to_string()
        .as_bytes(),
    );
    assert_eq!(m.message, "Validation Failed");
    assert_eq!(m.errors, ["Issue title missing_field", "plain", "m"]);
}

#[test]
fn strips_html_error_pages_and_collapses_whitespace() {
    assert_eq!(
        api_message(b"<html><body><h1>Bad   gateway</h1>\n</body></html>").message,
        "Bad gateway"
    );
}

#[test]
fn tolerates_empty_bodies_json_non_objects_and_invalid_utf8() {
    assert_eq!(api_message(b"").message, "");
    assert_eq!(api_message(b"[1,2]").message, "");
    assert_eq!(api_message(b"null").message, "");
    assert!(api_message(&[0xff, 0xfe, 0x41]).message.contains('A'));
}

#[test]
fn bounds_huge_bodies_and_messages() {
    let big = api_message(
        json!({ "message": "x".repeat(100_000) })
            .to_string()
            .as_bytes(),
    );
    assert!(big.message.len() <= 303);
    assert!(api_message(&vec![65u8; 5_000_000]).message.len() <= 303);
    let errors: Vec<String> = (0..100).map(|i| format!("e{i}")).collect();
    let many = api_message(json!({ "errors": errors }).to_string().as_bytes());
    assert_eq!(many.errors.len(), 10);
}

#[test]
fn keeps_unicode() {
    assert_eq!(
        api_message(
            json!({ "message": "Ungültig \u{1F680}" })
                .to_string()
                .as_bytes()
        )
        .message,
        "Ungültig \u{1F680}"
    );
}

// ---- rate limits -----------------------------------------------------------------------------

#[test]
fn detects_primary_secondary_and_429_limits_but_not_plain_403() {
    let none = ApiMessage::default();
    let empty = json!({});
    assert!(is_rate_limited(&res(429, &empty, &[]).failed(), &none));
    assert!(is_rate_limited(
        &res(403, &empty, &[("x-ratelimit-remaining", "0")]).failed(),
        &none
    ));
    assert!(is_rate_limited(
        &res(403, &empty, &[("retry-after", "60")]).failed(),
        &none
    ));
    assert!(is_rate_limited(
        &res(403, &empty, &[]).failed(),
        &msg("You have exceeded a secondary rate limit")
    ));
    assert!(is_rate_limited(
        &res(403, &empty, &[]).failed(),
        &msg("You have triggered an abuse detection mechanism")
    ));
    assert!(!is_rate_limited(
        &res(403, &empty, &[]).failed(),
        &msg("Resource not accessible by personal access token")
    ));
    assert!(!is_rate_limited(
        &res(403, &empty, &[("x-ratelimit-remaining", "12")]).failed(),
        &none
    ));
    assert!(!is_rate_limited(
        &res(404, &empty, &[("x-ratelimit-remaining", "0")]).failed(),
        &none
    ));
    assert!(!is_rate_limited(&res(500, &empty, &[]).failed(), &none));
}

#[test]
fn retry_after_ms_prefers_retry_after_seconds_then_http_date_then_reset_then_one_minute() {
    let ra = |v: &str| retry_after_ms(&headers(&[("retry-after", v)]), NOW);
    let reset = |v: &str| retry_after_ms(&headers(&[("x-ratelimit-reset", v)]), NOW);
    assert_eq!(ra("30"), 30_000);
    assert_eq!(ra("0"), 0);
    assert_eq!(ra(&utc_string(NOW + 5000)), 5000);
    assert_eq!(ra(&utc_string(NOW - 5000)), 0);
    assert_eq!(reset(&(NOW / 1000 + 90).to_string()), 90_000);
    assert_eq!(reset(&(NOW / 1000 - 90).to_string()), 0);
    assert_eq!(retry_after_ms(&BTreeMap::new(), NOW), 60_000);
    assert_eq!(ra("soon"), 60_000);
    assert_eq!(ra("-5"), 0);
    assert_eq!(ra("99999999"), 3_600_000);
    assert_eq!(reset("abc"), 60_000);
}

#[test]
fn utc_string_matches_date_to_utc_string() {
    // 1_700_000_000 s is 2023-11-14T22:13:20Z, a Tuesday.
    assert_eq!(utc_string(NOW + 5000), "Tue, 14 Nov 2023 22:13:25 GMT");
}

// ---- mapFailure ------------------------------------------------------------------------------

#[test]
fn status_gives_code_and_retryable() {
    for (status, code, retryable) in [
        (401, ErrorCode::AuthFailed, false),
        (403, ErrorCode::AuthFailed, false),
        (404, ErrorCode::NotFound, false),
        (410, ErrorCode::NotFound, false),
        (422, ErrorCode::InvalidArgument, false),
        (500, ErrorCode::Io, true),
        (502, ErrorCode::Io, true),
        (503, ErrorCode::Io, true),
        (400, ErrorCode::Io, false),
        (418, ErrorCode::Io, false),
        (409, ErrorCode::Io, false),
    ] {
        let r = res(status, &json!({ "message": "boom" }), &[]);
        let e = map_failure(&r.failed(), ctx());
        assert_eq!(e.code(), code, "{status}");
        assert_eq!(e.is_retryable(), retryable, "{status}");
        assert_eq!(
            e.details().get("status").and_then(DetailValue::as_i64),
            Some(i64::from(status))
        );
    }
}

#[test]
fn rate_limits_are_retryable_io_with_reason_and_retry_after_ms() {
    let r = res(
        403,
        &json!({ "message": "API rate limit exceeded" }),
        &[("x-ratelimit-remaining", "0"), ("retry-after", "42")],
    );
    let e = map_failure(&r.failed(), ctx());
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("rateLimited")
    );
    assert_eq!(
        e.details()
            .get("retryAfterMs")
            .and_then(DetailValue::as_i64),
        Some(42_000)
    );
}

#[test]
fn status_429_without_headers_waits_a_minute() {
    let r = res(429, &json!({}), &[]);
    assert_eq!(
        map_failure(&r.failed(), ctx())
            .details()
            .get("retryAfterMs")
            .and_then(DetailValue::as_i64),
        Some(60_000)
    );
}

#[test]
fn status_422_lists_the_validation_errors() {
    let r = res(
        422,
        &json!({
            "message": "Validation Failed",
            "errors": [{ "resource": "Issue", "field": "title", "code": "missing_field" }],
        }),
        &[],
    );
    let e = map_failure(&r.failed(), ctx());
    assert!(render(&e).contains("Issue title missing_field"));
    assert_eq!(
        serde_json::to_value(e.details().get("errors").unwrap()).unwrap(),
        json!(["Issue title missing_field"])
    );
}

#[test]
fn sso_enforcement_is_flagged() {
    let r = res(
        403,
        &json!({ "message": "Resource protected by organization SAML enforcement." }),
        &[(
            "x-github-sso",
            "required; url=https://github.com/orgs/x/sso?authorization_request=SECRETCODE",
        )],
    );
    let e = map_failure(&r.failed(), ctx());
    assert_eq!(e.code(), ErrorCode::AuthFailed);
    assert_eq!(
        e.details()
            .get("ssoRequired")
            .and_then(DetailValue::as_bool),
        Some(true)
    );
    assert!(!serde_json::to_string(&e).unwrap().contains("SECRETCODE"));
}

#[test]
fn uses_the_status_as_text_when_the_body_has_no_message() {
    let r = res(404, &json!(""), &[]);
    assert!(render(&map_failure(&r.failed(), ctx())).contains("HTTP 404"));
}

#[test]
fn never_echoes_a_registered_secret_that_the_server_reflected() {
    let token = Secret::new("ghp_FAKEreflectedtoken123456789");
    let r = res(
        401,
        &json!({ "message": format!("Bad credentials for {}", token.expose()) }),
        &[],
    );
    let e = map_failure(&r.failed(), ctx());
    assert!(!serde_json::to_string(&e).unwrap().contains(token.expose()));
}

#[test]
fn precondition_and_bad_payload_build_the_documented_shapes() {
    let p = precondition(Precondition::NotMergeable, "merging", &msg("nope"), 405);
    assert_eq!(p.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        p.details().get("reason").and_then(DetailValue::as_str),
        Some("notMergeable")
    );
    assert_eq!(bad_payload("x", "y").code(), ErrorCode::ParseError);
}
