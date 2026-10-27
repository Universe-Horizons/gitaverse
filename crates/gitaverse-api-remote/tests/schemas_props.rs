//! Port of `src/schemas.prop.test.ts`: property tests of the wire schemas and DTO helpers.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test assertions")]

use std::collections::BTreeMap;

use gitaverse_api::{JsonValue, Method, Payload, TypedArray, decode_params, js_len};
use gitaverse_api_remote::dto::{redacted_json, to_json};
use gitaverse_api_remote::{has_control, methods as m};
use proptest::prelude::*;
use serde_json::{Value, json};

const REPO_ID: &str = "r-1";

fn valid<M: Method>(v: &Value) -> bool {
    decode_params::<M::Params>(Payload::Json(v.clone())).is_ok()
}

/// Decodes `v` as the parameters and as the result of `M`; only the absence of panics matters.
fn decode_both<M: Method>(v: &Value) {
    drop(decode_params::<M::Params>(Payload::Json(v.clone())));
    drop(serde_json::from_value::<M::Result>(v.clone()));
}

fn decode_everything(v: &Value) {
    decode_both::<m::RemoteList>(v);
    decode_both::<m::RemoteAdd>(v);
    decode_both::<m::RemoteRemove>(v);
    decode_both::<m::RemoteRename>(v);
    decode_both::<m::RemoteSetUrl>(v);
    decode_both::<m::RemoteRefs>(v);
    decode_both::<m::FetchRun>(v);
    decode_both::<m::AutoFetchConfigure>(v);
    decode_both::<m::AutoFetchStatus>(v);
    decode_both::<m::AutoFetchPause>(v);
    decode_both::<m::AutoFetchResume>(v);
    decode_both::<m::PullRun>(v);
    decode_both::<m::PushRun>(v);
    decode_both::<m::PushPreview>(v);
    decode_both::<m::PushTags>(v);
    decode_both::<m::PushDeleteRefs>(v);
    decode_both::<m::PushCommitAndPush>(v);
    decode_both::<m::CloneRun>(v);
    decode_both::<m::CredentialRespond>(v);
    decode_both::<m::CredentialPending>(v);
    decode_both::<m::CredentialRemembered>(v);
    decode_both::<m::CredentialForgetSession>(v);
    decode_both::<m::CredentialForgetAll>(v);
    decode_both::<m::ProxyGet>(v);
    decode_both::<m::ProxySet>(v);
    decode_both::<m::ProxyReadConfig>(v);
    decode_both::<m::ProxyWriteConfig>(v);
    decode_both::<m::LfsStatus>(v);
    decode_both::<m::LfsTrack>(v);
    decode_both::<m::LfsUntrack>(v);
}

/// Any JSON value (TS `fc.anything()`, restricted to what JSON carries).
fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|n| json!(n)),
        any::<f64>()
            .prop_filter("finite", |n| n.is_finite())
            .prop_map(|n| json!(n)),
        ".{0,12}".prop_map(Value::String),
        Just(json!(REPO_ID)),
    ];
    leaf.prop_recursive(4, 32, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            prop::collection::btree_map(
                prop_oneof![
                    Just("repoId".to_owned()),
                    Just("name".to_owned()),
                    Just("url".to_owned()),
                    Just("answer".to_owned()),
                    Just("settings".to_owned()),
                    "[a-zA-Z$_]{1,8}"
                ],
                inner,
                0..6
            )
            .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// Any value the TS codec carries (TS `fc.anything({ withBigInt, ... })`): special numbers,
/// bigints and binary data included.
fn any_wire_value() -> impl Strategy<Value = JsonValue> {
    let leaf = prop_oneof![
        Just(JsonValue::Null),
        any::<bool>().prop_map(JsonValue::Bool),
        any::<f64>().prop_map(JsonValue::Number),
        prop_oneof![
            Just(f64::NAN),
            Just(f64::INFINITY),
            Just(f64::NEG_INFINITY),
            Just(-0.0)
        ]
        .prop_map(JsonValue::Number),
        "-?[1-9][0-9]{0,30}".prop_map(JsonValue::BigInt),
        ".{0,12}".prop_map(JsonValue::String),
        prop::collection::vec(any::<u8>(), 0..6)
            .prop_map(|b| JsonValue::Binary(TypedArray::Uint8(b))),
    ];
    leaf.prop_recursive(5, 48, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(JsonValue::Array),
            prop::collection::btree_map(".{0,8}", inner, 0..6)
                .prop_map(|m: BTreeMap<String, JsonValue>| JsonValue::Object(m)),
        ]
    })
}

/// Plain JSON (TS `fc.jsonValue()`).
fn any_plain_json() -> impl Strategy<Value = JsonValue> {
    any_json().prop_map(JsonValue::from)
}

fn round_trip(v: &JsonValue) -> JsonValue {
    serde_json::from_str(&serde_json::to_string(v).unwrap()).unwrap()
}

proptest! {
    #[test]
    fn accept_every_control_free_name_that_does_not_start_with_a_dash_within_bounds(
        name in "\\PC{1,255}".prop_filter("control-free, no leading dash, at most 255 UTF-16 units",
            |s| !has_control(s) && !s.starts_with('-') && js_len(s) <= 255),
    ) {
        let params = json!({ "repoId": REPO_ID, "from": name, "to": "x" });
        prop_assert!(valid::<m::RemoteRename>(&params));
    }

    #[test]
    fn refuse_every_name_with_a_leading_dash_or_a_control_character(
        a in ".{0,40}",
        bad in prop::sample::select(vec!["-", "\0", "\n", "\r", "\t", "\x1f", "\x7f"]),
        b in ".{0,40}",
        leading in any::<bool>(),
    ) {
        let name = if leading && bad == "-" {
            format!("-{a}{b}")
        } else {
            format!("{a}{}{b}", if bad == "-" { "" } else { bad })
        };
        prop_assume!(!name.is_empty() && (name.starts_with('-') || has_control(&name)));
        let params = json!({ "repoId": REPO_ID, "name": name, "url": "https://h/r" });
        prop_assert!(!valid::<m::RemoteAdd>(&params));
    }

    #[test]
    fn refuse_every_url_with_a_control_character_or_a_leading_dash(
        a in ".{0,100}",
        b in ".{0,100}",
        bad in prop::sample::select(vec!["\0", "\n", "\r", "\t", "\x1f", "\x7f", "DASH"]),
    ) {
        let url = if bad == "DASH" { format!("-{a}{b}") } else { format!("{a}{bad}{b}") };
        let params = json!({ "repoId": REPO_ID, "name": "o", "url": url });
        prop_assert!(!valid::<m::RemoteSetUrl>(&params));
    }

}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]
    #[test]
    fn never_throw_whatever_the_input(v in any_json()) {
        decode_everything(&v);
    }
}

proptest! {
    #[test]
    fn always_produce_a_value_that_survives_json_stringify_unchanged(v in any_wire_value()) {
        let j = to_json(&v);
        prop_assert_eq!(round_trip(&j), j.clone());
        let r = redacted_json(&v);
        prop_assert_eq!(round_trip(&r), r.clone());
    }

    #[test]
    fn are_idempotent(v in any_plain_json()) {
        prop_assert_eq!(to_json(&to_json(&v)), to_json(&v));
        prop_assert_eq!(redacted_json(&redacted_json(&v)), redacted_json(&v));
    }

    #[test]
    fn never_leave_a_url_password_in_any_string_of_the_value(
        pw in "[a-z0-9]{8,16}",
        tail in ".{0,20}",
    ) {
        let v = JsonValue::object([(
            "a",
            JsonValue::Array(vec![JsonValue::String(format!("https://u:{pw}@h.test/{tail}"))]),
        )]);
        let text = serde_json::to_string(&redacted_json(&v)).unwrap();
        let needle = format!(":{pw}@");
        prop_assert!(!text.contains(&needle));
    }
}
