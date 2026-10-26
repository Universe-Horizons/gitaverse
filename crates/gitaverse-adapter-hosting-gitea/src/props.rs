//! Port of the pure-function properties of `properties.prop.test.ts` (the pagination model and
//! the secret-hygiene properties need the in-memory server and live in `tests/properties.rs`).

use std::collections::BTreeMap;

use gitaverse_hosting_common::js::{is_js_whitespace, utf16_len};
use gitaverse_ports::{HostedPrState, HostedRepoId, HostedReviewEvent};
use proptest::prelude::*;
use serde_json::{Value, json};

use crate::client::next_page_of;
use crate::config::{check_ref, clamp_per_page, parse_cursor, repo_path, resolve_endpoints};
use crate::errors::{FailedResponse, FailureContext, api_message, map_failure, retry_after_ms};
use crate::mappers::{
    MapContext, add_wip, aggregate_reviews, has_wip_prefix, map_ci_status, map_issue, map_pull,
    map_repo, map_review, map_ssh_key, map_user, to_seconds,
};

const CTX: MapContext<'static> = MapContext {
    host: "h",
    web: "https://h",
    what: "prop",
};

fn decode_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Arbitrary JSON (TS `fc.jsonValue()`).
fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        (-1e9f64..1e9).prop_map(Value::from),
        ".{0,12}".prop_map(Value::from),
    ];
    leaf.prop_recursive(4, 32, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            prop::collection::btree_map(
                prop_oneof![
                    Just("number".to_owned()),
                    Just("user".to_owned()),
                    Just("login".to_owned()),
                    Just("name".to_owned()),
                    Just("owner".to_owned()),
                    Just("statuses".to_owned()),
                    Just("id".to_owned()),
                    Just("state".to_owned()),
                    Just("head".to_owned()),
                    Just("repo".to_owned()),
                    ".{0,6}",
                ],
                inner,
                0..6
            )
            .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// Plausible web URLs (TS `fc.webUrl()`).
fn arb_web_url() -> impl Strategy<Value = String> {
    (
        prop_oneof![Just("http"), Just("https")],
        "[a-z0-9]([a-z0-9-]{0,8}[a-z0-9])?(\\.[a-z]{2,5}){0,2}",
        prop::option::of(1u16..65535),
        prop::collection::vec("[A-Za-z0-9_.~%-]{0,8}", 0..4),
        prop::option::of("[A-Za-z0-9=&]{0,8}"),
    )
        .prop_map(|(scheme, host, port, segments, query)| {
            let port = port.map(|p| format!(":{p}")).unwrap_or_default();
            let path: String = segments.iter().flat_map(|s| ["/", s.as_str()]).collect();
            let query = query.map(|q| format!("?{q}")).unwrap_or_default();
            format!("{scheme}://{host}{port}{path}{query}")
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    // --- input validation properties ----------------------------------------------------------

    #[test]
    fn repo_path_yields_two_safe_round_trippable_segments_or_an_error(owner in ".*", name in ".*") {
        let id = HostedRepoId { host: "h".to_owned(), owner: owner.clone(), name: name.clone() };
        match repo_path(&id) {
            Err(e) => prop_assert_eq!(e.code(), gitaverse_kernel::ErrorCode::InvalidArgument),
            Ok(p) => {
                let parts: Vec<&str> = p.split('/').collect();
                prop_assert_eq!(parts.len(), 2);
                prop_assert_eq!(decode_component(parts[0]), Some(owner.clone()));
                prop_assert_eq!(decode_component(parts[1]), Some(name.clone()));
                prop_assert!(!owner.chars().all(|c| c == '.'));
                prop_assert!(!name.chars().all(|c| c == '.'));
                prop_assert!(p.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.%-/".contains(&b)));
            }
        }
    }

    #[test]
    fn repo_path_accepts_every_well_formed_name(
        owner in "[A-Za-z0-9_][A-Za-z0-9_.-]{0,30}",
        name in "[A-Za-z0-9_][A-Za-z0-9_.-]{0,30}",
    ) {
        let id = HostedRepoId { host: "h".to_owned(), owner, name };
        prop_assert!(repo_path(&id).is_ok(), "{:?}", id);
    }

    #[test]
    fn check_ref_never_accepts_whitespace_control_characters_or_dot_dot(reference in "(?s).{0,40}") {
        if check_ref(&reference).is_ok() {
            let bad = reference.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}' || is_js_whitespace(c));
            prop_assert!(!bad, "{:?}", reference);
            prop_assert!(!reference.contains(".."));
        }
    }

    #[test]
    fn parse_cursor_round_trips_page_numbers_and_rejects_everything_else(n in 1u32..=999_999, s in ".{0,8}") {
        prop_assert_eq!(parse_cursor(Some(&n.to_string())).ok(), Some(n));
        if let Ok(v) = parse_cursor(Some(&s)) {
            prop_assert_eq!(v.to_string(), s);
        }
    }

    #[test]
    fn clamp_per_page_is_always_an_integer_in_1_100(n in prop::option::of(any::<u32>())) {
        let v = clamp_per_page(n);
        prop_assert!((1..=100).contains(&v));
    }

    #[test]
    fn resolve_endpoints_never_panics_and_keeps_the_api_under_the_origin(
        host in ".{0,20}",
        base in prop::option::of(arb_web_url()),
    ) {
        if let Ok(e) = resolve_endpoints(&host, base.as_deref()) {
            let prefix = format!("{}/", e.origin);
            prop_assert!(e.api.starts_with(&prefix), "{:?}", e);
            prop_assert!(e.api.ends_with("/api/v1"));
        }
    }

    // --- HTTP helper properties -----------------------------------------------------------------

    #[test]
    fn retry_after_ms_is_always_within_0_1_hour(ra in ".{0,30}", reset in ".{0,20}", now in 0u64..(1 << 41)) {
        let headers: BTreeMap<String, String> =
            [("retry-after".to_owned(), ra), ("x-ratelimit-reset".to_owned(), reset)].into();
        prop_assert!(retry_after_ms(&headers, now) <= 3_600_000);
    }

    #[test]
    fn next_page_of_never_panics_and_returns_a_plausible_page_or_none(link in ".{0,60}") {
        if let Some(p) = next_page_of(Some(&link)) {
            prop_assert!((1..=999_999).contains(&p));
        }
    }

    #[test]
    fn next_page_of_finds_the_page_in_well_formed_headers(n in 1u32..=999_999) {
        let link = format!("<https://h/a?page={n}&limit=5>; rel=\"next\"");
        prop_assert_eq!(next_page_of(Some(&link)), Some(n));
    }

    #[test]
    fn api_message_and_map_failure_are_total_over_arbitrary_bodies_and_statuses(
        body in prop::collection::vec(any::<u8>(), 0..2000),
        status in 100u16..=599,
    ) {
        let m = api_message(&body);
        let headers = BTreeMap::new();
        let _e = map_failure(
            &FailedResponse { status, headers: &headers, body: &body },
            FailureContext { what: "x", now_ms: 0 },
        );
        prop_assert!(utf16_len(&m.message) <= 303);
    }

    // --- mapper totality ------------------------------------------------------------------------

    #[test]
    fn every_mapper_returns_a_result_for_arbitrary_json_and_never_panics(j in arb_json()) {
        let _ = map_user(&j);
        let _ = map_repo(&j, CTX);
        let _ = map_pull(&j, CTX, None);
        let _ = map_issue(&j, CTX);
        let _ = map_ci_status(&j, CTX, "w");
        let _ = map_review(&j, CTX, HostedReviewEvent::Comment);
        let _ = map_ssh_key(&j, CTX);
    }

    #[test]
    fn map_pull_on_structurally_plausible_junk_keeps_its_invariants(
        number in 1u64..=1_000_000,
        login in ".{1,8}",
        title in ".{0,12}",
        state in prop_oneof![Just("open"), Just("closed"), Just("weird")],
        merged in any::<bool>(),
        draft in any::<bool>(),
        mergeable in prop::option::of(any::<bool>()),
        created_at in prop::option::of(".{0,24}"),
        sides in prop::collection::vec(
            (".{0,6}", ".{0,6}", prop::option::of((".{0,6}", ".{1,6}"))),
            2,
        ),
    ) {
        let side = |(r, sha, repo): &(String, String, Option<(String, String)>)| {
            json!({
                "ref": r,
                "sha": sha,
                "repo": repo.as_ref().map(|(name, owner)| json!({ "name": name, "owner": { "login": owner } })),
            })
        };
        let raw = json!({
            "number": number,
            "user": { "login": login },
            "title": title,
            "state": state,
            "merged": merged,
            "draft": draft,
            "mergeable": mergeable,
            "created_at": created_at,
            "head": side(&sides[0]),
            "base": side(&sides[1]),
        });
        let p = map_pull(&raw, CTX, None);
        prop_assert!(p.is_ok());
        let p = p.unwrap();
        prop_assert_eq!(p.number, number);
        prop_assert_eq!(p.state == HostedPrState::Open, state == "open");
        prop_assert!(p.state != HostedPrState::Merged || merged);
        prop_assert!(p.mergeable.is_none() || p.state == HostedPrState::Open);
        prop_assert!(p.created_at >= 0);
        prop_assert_eq!(p.checkout_ref, Some(format!("refs/pull/{number}/head")));
    }

    #[test]
    fn to_seconds_is_never_negative_for_arbitrary_text(s in ".{0,40}") {
        prop_assert!(to_seconds(Some(&s)) >= 0);
    }

    // --- WIP and review properties --------------------------------------------------------------

    #[test]
    fn add_wip_marks_a_title_as_wip_and_is_idempotent(t in "(?s).{0,20}") {
        prop_assert!(has_wip_prefix(&add_wip(&t)));
        prop_assert_eq!(add_wip(&add_wip(&t)), add_wip(&t));
    }

    #[test]
    fn aggregate_reviews_does_not_depend_on_the_order_of_the_list(
        list in prop::collection::vec(
            (
                prop_oneof![Just("APPROVED"), Just("REQUEST_CHANGES"), Just("COMMENT"), Just("PENDING")],
                any::<bool>(),
                prop_oneof![Just("a"), Just("b"), Just("c"), Just("D")],
            ),
            0..=12,
        ),
        reviewers in 0usize..=5,
    ) {
        let with_ids: Vec<Value> = list
            .iter()
            .enumerate()
            .map(|(i, (state, dismissed, login))| {
                json!({ "id": i + 1, "state": state, "dismissed": dismissed, "user": { "login": login } })
            })
            .collect();
        let mut shuffled = with_ids.clone();
        shuffled.reverse();
        prop_assert_eq!(
            aggregate_reviews(&with_ids, reviewers),
            aggregate_reviews(&shuffled, reviewers)
        );
    }
}

#[test]
fn a_request_for_changes_by_anyone_beats_approvals_latest_decisive_reviews() {
    assert_eq!(
        aggregate_reviews(
            &[
                json!({ "id": 1, "state": "APPROVED", "user": { "login": "a" } }),
                json!({ "id": 2, "state": "REQUEST_CHANGES", "user": { "login": "b" } }),
            ],
            0
        ),
        gitaverse_ports::HostedReviewState::ChangesRequested
    );
}
