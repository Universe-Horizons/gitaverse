//! Port of `packages/api/src/wire-json.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::expect_used,
    clippy::assert_is_empty,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::type_complexity,
    reason = "test code"
)]

use gitaverse_api::wire::{self, from_base64, to_base64};
use gitaverse_api::{
    Envelope, JsonValue, Payload, TypedArray, WireJson, decode_payload, envelope_from_json,
    envelope_to_json,
};
use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[test]
fn matches_the_rfc_4648_test_vectors() {
    let vectors = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    for (plain, b64) in vectors {
        assert_eq!(to_base64(plain.as_bytes()), b64);
        assert_eq!(from_base64(b64).unwrap(), plain.as_bytes());
    }
    assert_eq!(to_base64(&[0xfb, 0xff]), "+/8=");
}

#[test]
fn rejects_malformed_input() {
    for bad in ["Zg=", "Z===", "Zm9v!", "Zm 9", "é===", "=Zm9", "Zg==Zg=="] {
        assert_eq!(from_base64(bad), None, "{bad}");
    }
}

proptest! {
    #[test]
    fn round_trips_any_bytes(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(from_base64(&to_base64(&bytes)).unwrap(), bytes);
    }
}

fn payload_of(frame: &Envelope) -> JsonValue {
    match frame {
        Envelope::Response { result: p, .. } | Envelope::Event { payload: p, .. } => {
            decode_payload::<JsonValue>(p.clone()).unwrap()
        }
        other => panic!("no payload in {other:?}"),
    }
}

#[test]
fn encodes_typed_arrays_as_base64_markers_keeping_their_type() {
    let result = JsonValue::object([
        ("view", JsonValue::Binary(TypedArray::Uint8(vec![1, 2, 3]))),
        (
            "lanes",
            JsonValue::Binary(TypedArray::Uint32(vec![1, 0xffff_ffff])),
        ),
    ]);
    let frame = Envelope::Response {
        id: "1".into(),
        result: Payload::value(result.clone()),
    };
    let text = envelope_to_json(&frame).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).unwrap(),
        json!({
            "kind": "response",
            "id": "1",
            "result": {
                "view": { "$bin": "Uint8Array", "b64": "AQID" },
                "lanes": { "$bin": "Uint32Array", "b64": "AQAAAP////8=" },
            },
        })
    );
    let back = envelope_from_json(&text).unwrap();
    assert_eq!(back.id(), Some("1"));
    assert_eq!(payload_of(&back), result);
}

#[derive(Debug, Serialize)]
struct Skips {
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<u32>,
}

#[test]
fn keeps_special_numbers_bigints_and_escapes_dollar_keys() {
    let payload = JsonValue::object([
        (
            "nums",
            JsonValue::Array(vec![
                JsonValue::Number(f64::NAN),
                JsonValue::Number(f64::INFINITY),
                JsonValue::Number(f64::NEG_INFINITY),
                JsonValue::Number(-0.0),
                JsonValue::Number(1.5),
            ]),
        ),
        ("big", JsonValue::BigInt("12345678901234567890".into())),
        ("$bin", JsonValue::from("user data")),
        ("$$x", JsonValue::Number(1.0)),
        (
            "nested",
            JsonValue::Array(vec![JsonValue::object([("$num", JsonValue::from("NaN"))])]),
        ),
    ]);
    let frame = Envelope::Event {
        event: "e".into(),
        payload: Payload::value(payload.clone()),
    };
    let text = envelope_to_json(&frame).unwrap();
    let back = payload_of(&envelope_from_json(&text).unwrap());
    assert_eq!(back, payload);
    let JsonValue::Array(nums) = back.get("nums").unwrap() else {
        panic!("not an array");
    };
    let minus_zero = nums[3].as_f64().unwrap();
    assert!(minus_zero == 0.0 && minus_zero.is_sign_negative());
    assert_eq!(back.get("$bin"), Some(&JsonValue::from("user data")));
    assert_eq!(back.get("$$x"), Some(&JsonValue::Number(1.0)));
    // TS `undefined` fields have no Rust value; a skipped `Option` is absent as in TS.
    let text = envelope_to_json(&Envelope::Event {
        event: "e".into(),
        payload: Payload::value(Skips { skipped: None }),
    })
    .unwrap();
    assert!(text.ends_with(r#""payload":{}}"#), "{text}");
}

#[test]
fn keeps_a_proto_key_as_plain_data() {
    let text = r#"{"kind":"event","event":"e","payload":{"__proto__":{"polluted":true}}}"#;
    let back = payload_of(&envelope_from_json(text).unwrap());
    let JsonValue::Object(map) = back else {
        panic!("not an object");
    };
    assert_eq!(map.keys().collect::<Vec<_>>(), ["__proto__"]);
}

#[test]
fn answers_parse_error_for_malformed_text_markers_and_non_envelopes() {
    let cases = [
        "not json",
        r#"{"kind":"event","event":"e","payload":{"$bin":"Nope","b64":""}}"#,
        r#"{"kind":"event","event":"e","payload":{"$bin":"Uint32Array","b64":"AQI="}}"#,
        r#"{"kind":"event","event":"e","payload":{"$bin":"Uint8Array","b64":"!!!!"}}"#,
        r#"{"kind":"event","event":"e","payload":{"$bin":"Uint8Array","b64":5}}"#,
        r#"{"kind":"event","event":"e","payload":{"$num":"zero"}}"#,
        r#"{"kind":"event","event":"e","payload":{"$big":"1.5"}}"#,
        r#"{"kind":"event","event":"e","payload":{"$unknown":1}}"#,
        r#"{"kind":"nothing"}"#,
        "[1,2]",
    ];
    for text in cases {
        let e = WireJson.decode(text).unwrap_err();
        assert_eq!(e.code(), ErrorCode::ParseError, "{text}");
        assert_eq!(e.message().key, "error.api.json");
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Bytes {
    #[serde(with = "gitaverse_api::wire::bin")]
    bytes: Vec<u8>,
}

#[test]
fn encodes_byte_columns_as_uint8_array() {
    // Adapted: TS encodes a `DataView` as `Uint8Array`; a Rust byte column is a `Vec<u8>`.
    let text = WireJson
        .encode(&Envelope::Event {
            event: "e".into(),
            payload: Payload::value(Bytes { bytes: vec![2, 3] }),
        })
        .unwrap();
    assert!(
        text.contains(r#"{"$bin":"Uint8Array","b64":"AgM="}"#),
        "{text}"
    );
    let back = WireJson.decode(&text).unwrap();
    let Envelope::Event { payload, .. } = back else {
        panic!("not an event");
    };
    assert_eq!(
        decode_payload::<Bytes>(payload).unwrap(),
        Bytes { bytes: vec![2, 3] }
    );
    // A typed column refuses another array type (TS `z.instanceof(Uint8Array)`).
    assert!(
        wire::from_wire::<Bytes>(json!({ "bytes": { "$bin": "Uint16Array", "b64": "AgM=" } }))
            .is_err()
    );
    assert!(wire::from_wire::<Bytes>(json!({ "bytes": [2, 3] })).is_err());
}

#[test]
fn free_form_maps_escape_their_keys() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Keyed {
        #[serde(with = "gitaverse_api::wire::keyed")]
        data: std::collections::BTreeMap<String, u32>,
    }
    let value = Keyed {
        data: [("$x".to_owned(), 1), ("y".to_owned(), 2)]
            .into_iter()
            .collect(),
    };
    let wire_form = wire::to_wire(&value).unwrap();
    assert_eq!(wire_form, json!({ "data": { "$$x": 1, "y": 2 } }));
    assert_eq!(wire::from_wire::<Keyed>(wire_form).unwrap(), value);
    assert!(wire::from_wire::<Keyed>(json!({ "data": { "$x": 1 } })).is_err());
}

#[test]
fn numbers_are_written_as_json_stringify_writes_them() {
    // ECMAScript `Number::toString`: shortest digits, decimal from 1e-6 to below 1e21.
    let cases: [(f64, &str); 22] = [
        (0.0, "0"),
        (-0.0, "0"),
        (1.0, "1"),
        (-1.0, "-1"),
        (1.5, "1.5"),
        (0.1, "0.1"),
        (0.1 + 0.2, "0.30000000000000004"),
        (1e-6, "0.000001"),
        (1.234e-6, "0.000001234"),
        (1e-7, "1e-7"),
        (1.5e-7, "1.5e-7"),
        (1.23e-18, "1.23e-18"),
        (5e-324, "5e-324"),
        (1_700_000_000.0, "1700000000"),
        (9_007_199_254_740_991.0, "9007199254740991"),
        (9_007_199_254_740_992.0, "9007199254740992"),
        (1_152_921_504_606_846_976.0, "1152921504606847000"),
        (1e20, "100000000000000000000"),
        (123_456_789_012_345_680_000.0, "123456789012345680000"),
        (1e21, "1e+21"),
        (-1.5e300, "-1.5e+300"),
        (f64::MAX, "1.7976931348623157e+308"),
    ];
    for (n, text) in cases {
        assert_eq!(wire::js_number_text(n), text, "{n:e}");
        // Every text reads back as its value (`-0` as `0`, which compares equal).
        assert_eq!(text.parse::<f64>().unwrap(), n);
    }
    assert_eq!(wire::js_number_text(f64::NAN), "NaN");
    assert_eq!(wire::js_number_text(f64::NEG_INFINITY), "-Infinity");

    // The envelope text: free-form numbers and DTO `f64` fields alike.
    let values = JsonValue::Array(
        [9_007_199_254_740_992.0, 1e20, 1e-6, 1e21, 2.5, 3.0]
            .into_iter()
            .map(JsonValue::Number)
            .collect(),
    );
    let text = envelope_to_json(&Envelope::Event {
        event: "e".into(),
        payload: Payload::value(values.clone()),
    })
    .unwrap();
    assert_eq!(
        text,
        r#"{"kind":"event","event":"e","payload":[9007199254740992,100000000000000000000,0.000001,1e+21,2.5,3]}"#
    );
    let back = envelope_from_json(&text).unwrap();
    let Envelope::Event { payload, .. } = back else {
        panic!("not an event");
    };
    assert_eq!(decode_payload::<JsonValue>(payload).unwrap(), values);
    let row = gitaverse_api::dto::GraphRowDto {
        row: 0,
        oid: "a".repeat(40),
        lane: 0,
        color: 0,
        author_id: 0,
        author: None,
        time: 1_700_000_000.0,
        subject: "s".into(),
        is_merge: false,
        edges: Vec::new(),
        labels: Vec::new(),
        synthetic: None,
    };
    let wire_form = wire::to_wire(&row).unwrap();
    assert_eq!(wire_form["time"], json!(1_700_000_000));
    assert!(
        wire::to_js_json(&row)
            .unwrap()
            .contains(r#""time":1700000000,"#)
    );
}

proptest! {
    #[test]
    fn number_text_reads_back_as_the_number(bits in any::<u64>()) {
        let n = f64::from_bits(bits);
        prop_assume!(n.is_finite());
        let text = wire::js_number_text(n);
        prop_assert_eq!(text.parse::<f64>().unwrap(), n);
        // Valid JSON, and never `1.0` for `1`.
        prop_assert!(!text.ends_with(".0"));
        prop_assert!(serde_json::from_str::<f64>(&text).is_ok());
    }
}

#[test]
fn error_message_params_escape_dollar_keys_at_every_depth() {
    // TS escapes `$` keys in every object of an envelope; the message parameters too.
    let mut dto = gitaverse_api::ErrorDto::new(ErrorCode::Internal, "k", "f");
    dto.message.params = Some(
        [
            ("$x".to_owned(), json!(1)),
            ("y".to_owned(), json!({ "$z": [{ "$w": true }], "v": "s" })),
        ]
        .into_iter()
        .collect(),
    );
    dto.details = json!({ "d": { "$e": 2 } }).as_object().unwrap().clone();
    let wire_form = wire::to_wire(&dto).unwrap();
    assert_eq!(
        wire_form["message"]["params"],
        json!({ "$$x": 1, "y": { "$$z": [{ "$$w": true }], "v": "s" } })
    );
    assert_eq!(wire_form["details"], json!({ "d": { "$$e": 2 } }));
    assert_eq!(
        wire::from_wire::<gitaverse_api::ErrorDto>(wire_form).unwrap(),
        dto
    );
    // An unescaped `$` key is an unknown marker.
    let mut bad = wire::to_wire(&dto).unwrap();
    bad["message"]["params"] = json!({ "y": { "$z": 1 } });
    assert!(wire::from_wire::<gitaverse_api::ErrorDto>(bad).is_err());
}
