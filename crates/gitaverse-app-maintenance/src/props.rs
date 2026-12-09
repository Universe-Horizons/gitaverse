//! Ports of `maintenance/tasks.prop.test.ts` and `maintenance/sanitize.prop.test.ts`.

use std::collections::BTreeSet;

use proptest::prelude::*;
use serde_json::{Map, Number, Value, json};

use crate::{
    MAINTENANCE_TASKS, MaintenanceTask, SanitizeLimits, SanitizeOptions, is_valid_prune,
    normalize_tasks, sanitize,
};

fn task() -> impl Strategy<Value = MaintenanceTask> {
    prop::sample::select(MAINTENANCE_TASKS.to_vec())
}

/// Any JSON value (TS `fc.anything()` restricted to what JSON can hold).
fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|n| Value::Number(n.into())),
        any::<i32>().prop_filter_map("finite", |n| Number::from_f64(f64::from(n) / 4.0)
            .map(Value::Number)),
        any::<String>().prop_map(Value::String),
    ];
    leaf.prop_recursive(4, 64, 8, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..8).prop_map(Value::Array),
            prop::collection::btree_map(any::<String>(), inner, 0..8)
                .prop_map(|m| Value::Object(m.into_iter().collect::<Map<_, _>>())),
        ]
    })
}

proptest! {
    #[test]
    fn normalize_tasks_is_idempotent_canonical_duplicate_free_and_keeps_exactly_the_requested_set(
        tasks in prop::collection::vec(task(), 1..=12),
    ) {
        let once = normalize_tasks(&tasks).unwrap();
        let wanted: BTreeSet<_> = tasks.iter().copied().collect();
        prop_assert_eq!(once.iter().copied().collect::<BTreeSet<_>>(), wanted.clone());
        prop_assert_eq!(once.len(), wanted.len());
        let idx: Vec<usize> = once.iter().map(|t| t.rank()).collect();
        let mut sorted = idx.clone();
        sorted.sort_unstable();
        prop_assert_eq!(sorted, idx);
        prop_assert_eq!(normalize_tasks(&once).unwrap(), once);
    }

    #[test]
    fn normalize_tasks_does_not_depend_on_input_order(
        tasks in prop::sample::subsequence(MAINTENANCE_TASKS.to_vec(), 1..=4).prop_shuffle(),
    ) {
        let mut reversed = tasks.clone();
        reversed.reverse();
        prop_assert_eq!(normalize_tasks(&tasks).unwrap(), normalize_tasks(&reversed).unwrap());
    }

    #[test]
    fn is_valid_prune_never_accepts_text_that_could_be_read_as_an_option_or_contains_whitespace(
        s in any::<String>(),
    ) {
        if is_valid_prune(&s) {
            prop_assert!(!s.starts_with('-'));
            prop_assert!(!s.chars().any(char::is_whitespace));
        }
    }

    #[test]
    fn is_valid_prune_accepts_every_well_formed_expiry(
        n in 0u32..=999_999,
        unit in prop::sample::select(vec!["second", "minute", "hour", "day", "week", "month", "year"]),
        plural in any::<bool>(),
    ) {
        let s = format!("{n}.{unit}{}.ago", if plural { "s" } else { "" });
        prop_assert!(is_valid_prune(&s));
    }

    #[test]
    fn sanitize_always_returns_json_serialisable_data_that_round_trips(v in any_json()) {
        let out = sanitize(&v, &SanitizeOptions::default());
        let text = serde_json::to_string(&out).unwrap();
        prop_assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), out);
    }

    #[test]
    fn sanitize_bounds_every_string_by_max_string_plus_the_truncation_note(
        s in ".{0,5000}",
    ) {
        let out = sanitize(
            &Value::String(s),
            &SanitizeOptions {
                home: None,
                limits: SanitizeLimits { max_string: 100, ..SanitizeLimits::default() },
            },
        );
        let Value::String(out) = out else { panic!("a string") };
        prop_assert!(out.encode_utf16().count() <= 100 + 30);
    }

    #[test]
    fn sanitize_never_leaves_a_known_fake_token_in_the_output(
        a in ".{0,40}",
        b in ".{0,40}",
    ) {
        // GitHub's token format, built at run time so that the source holds no token.
        let token: &str = &format!("ghp_{}", "0123456789abcdefghijklmnopqrstuvwxyz");
        let v = json!({ "log": format!("{a} token={token} {b}"), "token": token });
        let out = serde_json::to_string(&sanitize(&v, &SanitizeOptions::default())).unwrap();
        prop_assert!(!out.contains(token));
    }
}
