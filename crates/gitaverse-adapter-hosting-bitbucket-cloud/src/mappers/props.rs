//! Port of `mappers.prop.test.ts`.

use proptest::prelude::*;
use serde_json::{Map, Value};

use super::*;

const KEYS: [&str; 25] = [
    "id",
    "title",
    "state",
    "source",
    "destination",
    "links",
    "user",
    "nickname",
    "participants",
    "reviewers",
    "full_name",
    "hash",
    "branch",
    "commit",
    "repository",
    "role",
    "approved",
    "clone",
    "href",
    "name",
    "key",
    "draft",
    "author",
    "created_on",
    "updated_on",
];

/// Hostile JSON (TS `fc.letrec` over null, booleans, doubles, strings, arrays and objects whose
/// keys are mostly the ones the mappers read).
fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<f64>()
            .prop_filter_map("finite", serde_json::Number::from_f64)
            .prop_map(Value::Number),
        any::<i64>().prop_map(Value::from),
        ".{0,6}".prop_map(Value::String),
        prop::sample::select(
            &[
                "2024-01-01T00:00:00Z",
                "OPEN",
                "MERGED",
                "REVIEWER",
                "approved",
                "changes_requested",
                "acme/app",
                "https://ann:pw@h/x.git",
            ][..]
        )
        .prop_map(|s| Value::String(s.to_owned())),
    ];
    leaf.prop_recursive(3, 24, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::vec((arb_key(), inner), 0..6)
                .prop_map(|kv| Value::Object(kv.into_iter().collect::<Map<_, _>>())),
        ]
    })
}

fn arb_key() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => prop::sample::select(&KEYS[..]).prop_map(str::to_owned),
        1 => ".{0,4}",
    ]
}

fn arb_obj() -> impl Strategy<Value = JsonObject> {
    prop::collection::vec((arb_key(), arb_json()), 0..6)
        .prop_map(|kv| kv.into_iter().collect::<Map<_, _>>())
}

fn arb_ci_state() -> impl Strategy<Value = HostedCiState> {
    prop::sample::select(
        &[
            HostedCiState::Success,
            HostedCiState::Failure,
            HostedCiState::Pending,
            HostedCiState::Error,
        ][..],
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    /// TS `every mapper returns a record or undefined`: no mapper panics on hostile JSON.
    #[test]
    fn every_mapper_returns_a_record_or_undefined(o in arb_obj()) {
        let _ = map_user(Some(&o));
        let _ = map_repo("h", &o);
        let _ = map_pull_request("h", &o);
        let repo = HostedRepoId { host: "h".into(), owner: "o".into(), name: "n".into() };
        let _ = map_issue("h", &repo, &o);
        let _ = map_ci_status("s", &[&o, &o], "u");
        let _ = review_state_of(&[&o]);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// TS `maps pull requests with a positive id to a complete record`.
    #[test]
    fn maps_pull_requests_with_a_positive_id_to_a_complete_record(
        id in 1u64..=1_000_000_000,
        mut rest in arb_obj(),
    ) {
        rest.insert("id".to_owned(), Value::from(id));
        let pr = map_pull_request("h", &rest).unwrap();
        prop_assert_eq!(pr.number, id);
        prop_assert!(pr.created_at >= -8_640_000_000_000);
    }
}

proptest! {
    /// TS `combineCi follows the precedence and ignores order`.
    #[test]
    fn combine_ci_follows_the_precedence_and_ignores_order(
        list in prop::collection::vec(arb_ci_state(), 1..=8),
    ) {
        let checks: Vec<HostedCiCheck> = list
            .iter()
            .enumerate()
            .map(|(i, state)| HostedCiCheck {
                name: format!("c{i}"),
                state: *state,
                url: None,
                description: None,
            })
            .collect();
        let expected = [HostedCiState::Failure, HostedCiState::Error, HostedCiState::Pending]
            .into_iter()
            .find(|s| list.contains(s))
            .unwrap_or(HostedCiState::Success);
        prop_assert_eq!(combine_ci(&checks), expected);
        let reversed: Vec<HostedCiCheck> = checks.into_iter().rev().collect();
        prop_assert_eq!(combine_ci(&reversed), expected);
    }

    /// TS `stripUserInfo output never has credentials and is idempotent`.
    #[test]
    fn strip_user_info_output_never_has_credentials_and_is_idempotent(
        u in "[a-z]{1,8}",
        p in "[A-Za-z0-9]{1,8}",
        path in "[a-z]{1,8}",
    ) {
        let out = strip_user_info(&format!("https://{u}:{p}@bitbucket.org/{path}.git"));
        prop_assert_eq!(&out, &format!("https://bitbucket.org/{path}.git"));
        prop_assert_eq!(strip_user_info(&out), out);
    }

    /// TS `reviewStateOf is changesRequested whenever any participant requested changes`.
    #[test]
    fn review_state_of_is_changes_requested_whenever_any_participant_requested_changes(
        ps in prop::collection::vec(
            (
                prop::sample::select(&["REVIEWER", "PARTICIPANT"][..]),
                any::<bool>(),
                prop::sample::select(&[Some("approved"), Some("changes_requested"), None][..]),
            ),
            0..8,
        ),
    ) {
        let values: Vec<Value> = ps
            .iter()
            .map(|(role, approved, state)| {
                serde_json::json!({ "role": role, "approved": approved, "state": state })
            })
            .collect();
        let objs: Vec<&JsonObject> = values.iter().filter_map(Value::as_object).collect();
        let r = review_state_of(&objs);
        prop_assert_eq!(
            r == HostedReviewState::ChangesRequested,
            ps.iter().any(|(_, _, s)| *s == Some("changes_requested"))
        );
    }
}
