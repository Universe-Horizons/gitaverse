//! Property tests: port of `errors.prop.test.ts`, `mappers.prop.test.ts` and
//! `urls.prop.test.ts` (each `fc.assert` is one `proptest!` property).

use std::collections::BTreeMap;

use gitaverse_hosting_common::js::date_parse;
use gitaverse_kernel::{ErrorCode, Secret};
use gitaverse_ports::{HostedCiState, HostedPageQuery, HostedPrState, HostedRepoId};
use proptest::prelude::*;
use serde_json::{Map, Value, json};

use crate::errors::{RawResponse, map_http_error, parse_retry_after, server_message};
use crate::mappers::{
    MrContext, combine_ci, map_ci_status, map_issue, map_merge_request, map_repo, mapped, seconds,
};
use crate::urls::{decode_cursor, encode_cursor, page_params, project_path, with_query};

/// Any JSON value up to depth 4 (TS `fc.jsonValue({ maxDepth: 4 })`).
fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|n| json!(n)),
        any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(|f| json!(f)),
        ".{0,8}".prop_map(Value::String),
        prop_oneof![
            Just("iid"),
            Just("title"),
            Just("state"),
            Just("web_url"),
            Just("opened"),
            Just("2024-01-01T00:00:00Z"),
        ]
        .prop_map(|s| Value::String(s.to_owned())),
    ];
    leaf.prop_recursive(4, 64, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            prop::collection::btree_map(
                prop_oneof![
                    Just("iid".to_owned()),
                    Just("title".to_owned()),
                    Just("state".to_owned()),
                    Just("web_url".to_owned()),
                    Just("source_branch".to_owned()),
                    Just("target_branch".to_owned()),
                    Just("username".to_owned()),
                    Just("status".to_owned()),
                    "[a-z_]{1,10}",
                ],
                inner,
                0..8
            )
            .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// TS `optional`: undefined, null, a string, an integer or a list of strings.
fn optional() -> impl Strategy<Value = Option<Value>> {
    prop_oneof![
        Just(None),
        Just(Some(Value::Null)),
        ".{0,12}".prop_map(|s| Some(Value::String(s))),
        any::<i32>().prop_map(|n| Some(json!(n))),
        prop::collection::vec(".{0,6}", 0..4).prop_map(|v| Some(json!(v))),
    ]
}

fn ci_state() -> impl Strategy<Value = HostedCiState> {
    prop_oneof![
        Just(HostedCiState::Success),
        Just(HostedCiState::Failure),
        Just(HostedCiState::Pending),
        Just(HostedCiState::Error),
        Just(HostedCiState::None),
    ]
}

/// `new Date(ms).toISOString()`.
fn iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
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
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// A path segment without slashes, dot names, control characters or backslashes.
fn segment() -> impl Strategy<Value = String> {
    "[^/\\\\\u{0}-\u{1f}\u{7f}]{1,12}".prop_filter("no dot segments", |s| s != "." && s != "..")
}

/// `decodeURIComponent` for the output of `encodeURIComponent`.
fn decode_uri_component(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
            out.push(u8::from_str_radix(hex, 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

proptest! {
    // --- errors.prop.test.ts ---------------------------------------------------------------------

    #[test]
    fn map_http_error_is_total_never_leaks_a_registered_token_and_keeps_conventions(
        status in 100_u16..=599,
        text in ".{0,200}",
        headers in prop::collection::btree_map(
            prop_oneof![Just("retry-after"), Just("ratelimit-reset"), Just("x")],
            ".{0,12}",
            0..3,
        ),
        embed in any::<bool>(),
    ) {
        let token = Secret::new("glpat-PROP-SECRET-xyz");
        let body = if embed { format!("{text}{}{text}", token.expose()) } else { text };
        let res = RawResponse {
            status,
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect::<BTreeMap<_, _>>(),
            text: json!({ "message": body }).to_string(),
        };
        let e = map_http_error(&res, 1_000_000_000_000);
        prop_assert!(!serde_json::to_string(&e).unwrap().contains(token.expose()));
        if status == 401 {
            prop_assert_eq!(e.code(), ErrorCode::AuthFailed);
        }
        if status == 404 {
            prop_assert_eq!(e.code(), ErrorCode::NotFound);
        }
        if status >= 500 {
            prop_assert!(e.is_retryable());
        }
        if status == 429 {
            prop_assert!(e.details().get("retryAfterMs").and_then(gitaverse_kernel::DetailValue::as_i64).is_some());
        }
    }

    #[test]
    fn server_message_and_parse_retry_after_never_throw(s in any::<String>()) {
        let _ = server_message(&s);
        let w = parse_retry_after(Some(&s), 0);
        prop_assert!(w.is_none_or(|w| (0..=3_600_000).contains(&w)));
    }

    // --- mappers.prop.test.ts --------------------------------------------------------------------

    #[test]
    fn arbitrary_json_never_makes_a_mapper_throw_ok_or_parse_error(x in any_json()) {
        let base = HostedRepoId { host: "h".to_owned(), owner: "o/g".to_owned(), name: "r".to_owned() };
        let ctx = MrContext { base: &base, base_clone_url: "https://h/o/g/r.git", source: None, approvals: None };
        let list = match &x { Value::Array(items) => items.clone(), other => vec![other.clone()] };
        let codes = [
            mapped("mr", || map_merge_request(&x, &ctx)).err().map(|e| e.code()),
            mapped("issue", || map_issue(&x)).err().map(|e| e.code()),
            mapped("repo", || map_repo(&x, "h")).err().map(|e| e.code()),
            mapped("ci", || map_ci_status("s", &list, None)).err().map(|e| e.code()),
        ];
        for c in codes {
            prop_assert!(c.is_none_or(|c| c == ErrorCode::ParseError));
        }
    }

    #[test]
    fn structurally_valid_merge_requests_always_map_whatever_the_optional_fields_hold(
        iid in 1_u64..=1_000_000_000,
        title in ".{0,20}",
        state in prop_oneof![
            prop_oneof![Just("opened"), Just("closed"), Just("merged"), Just("locked")].prop_map(str::to_owned),
            ".{0,8}",
        ],
        source_branch in ".{1,12}",
        target_branch in ".{1,12}",
        web_url in "https://[a-z]{1,8}\\.example/[a-z0-9/]{0,12}",
        fields in prop::collection::vec(optional(), 11),
    ) {
        let mut o = Map::new();
        o.insert("iid".into(), json!(iid));
        o.insert("title".into(), json!(title));
        o.insert("state".into(), json!(state));
        o.insert("source_branch".into(), json!(source_branch));
        o.insert("target_branch".into(), json!(target_branch));
        o.insert("web_url".into(), json!(web_url));
        let names = [
            "description", "labels", "author", "assignees", "reviewers", "created_at",
            "merged_at", "sha", "diff_refs", "draft", "updated_at",
        ];
        for (name, value) in names.iter().zip(fields) {
            if let Some(v) = value {
                o.insert((*name).to_owned(), v);
            }
        }
        // TS `author`, `assignees` and `reviewers` hold no objects here, so they never fail.
        let base = HostedRepoId { host: "h".to_owned(), owner: "o/g".to_owned(), name: "r".to_owned() };
        let ctx = MrContext { base: &base, base_clone_url: "https://h/o/g/r.git", source: None, approvals: None };
        let pr = mapped("mr", || map_merge_request(&Value::Object(o), &ctx)).unwrap();
        prop_assert_eq!(pr.number, iid);
        prop_assert!(matches!(pr.state, HostedPrState::Open | HostedPrState::Closed | HostedPrState::Merged));
        prop_assert!(pr.created_at >= 0);
    }

    #[test]
    fn combine_ci_picks_the_worst_state_and_ignores_order(list in prop::collection::vec(ci_state(), 0..=12)) {
        let out = combine_ci(&list);
        let mut reversed = list.clone();
        reversed.reverse();
        prop_assert_eq!(combine_ci(&reversed), out);
        let expected = [HostedCiState::Failure, HostedCiState::Error, HostedCiState::Pending, HostedCiState::Success]
            .into_iter()
            .find(|s| list.contains(s))
            .unwrap_or(HostedCiState::None);
        prop_assert_eq!(out, expected);
    }

    #[test]
    fn seconds_is_the_floor_of_epoch_milliseconds_over_1000_for_valid_dates(
        // 1970-01-01 .. 2200-01-01
        ms in 0_i64..=7_258_118_400_000,
    ) {
        let text = iso(ms);
        prop_assert_eq!(date_parse(&text), Some(ms));
        prop_assert_eq!(seconds(Some(&Value::String(text)), None), Some(ms.div_euclid(1000)));
    }

    // --- urls.prop.test.ts -----------------------------------------------------------------------

    #[test]
    fn project_paths_are_a_single_path_segment_that_decodes_to_owner_name(
        owners in prop::collection::vec(segment(), 1..=4),
        name in segment(),
    ) {
        let owner = owners.join("/");
        let id = HostedRepoId { host: "h".to_owned(), owner: owner.clone(), name: name.clone() };
        let path = project_path(&id).unwrap();
        let rest = path.strip_prefix("projects/").unwrap();
        prop_assert!(!rest.contains(['/', '?', '#']) && !rest.contains(char::is_whitespace));
        prop_assert_eq!(decode_uri_component(rest), format!("{owner}/{name}"));
    }

    #[test]
    fn cursors_round_trip_for_every_valid_page(n in 1_u32..=999_999) {
        prop_assert_eq!(decode_cursor(&encode_cursor(n)), Some(n));
    }

    #[test]
    fn decode_cursor_never_throws_and_only_accepts_what_encode_cursor_makes(s in ".{0,20}") {
        if let Some(page) = decode_cursor(&s) {
            prop_assert_eq!(encode_cursor(page), s);
        }
    }

    #[test]
    fn page_params_always_yields_1_le_per_page_le_100_and_a_positive_page(per_page in any::<Option<u32>>()) {
        let p = page_params(&HostedPageQuery { cursor: None, per_page }).unwrap();
        prop_assert!((1..=100).contains(&p.per_page));
        prop_assert!(p.page >= 1);
    }

    #[test]
    fn with_query_output_parses_back_to_the_defined_values(
        query in prop::collection::btree_map("[a-z_]{1,8}", ".{1,10}", 0..6),
    ) {
        let pairs: Vec<(&str, Option<String>)> =
            query.iter().map(|(k, v)| (k.as_str(), Some(v.clone()))).collect();
        let url = with_query("x", &pairs);
        let text = url.split_once('?').map_or("", |(_, q)| q);
        let parsed: BTreeMap<String, String> =
            url::form_urlencoded::parse(text.as_bytes()).into_owned().collect();
        prop_assert_eq!(parsed, query);
    }
}
