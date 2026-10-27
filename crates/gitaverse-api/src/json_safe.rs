//! Conversion of diagnostic values (log fields, error details) into bounded, redacted JSON.
//! Port of `packages/api/src/internal/json-safe.ts` for the values Rust carries: kernel
//! [`DetailValue`]s (TS `unknown`; the JavaScript-only kinds, such as functions, symbols, class
//! instances, `Map`, `Set` and cycles, cannot occur).

use std::collections::BTreeMap;

use gitaverse_kernel::{DetailValue, redact_value};
use serde_json::{Map, Value};

use crate::error_dto::bound;

/// `value` as redacted, bounded JSON (TS `toJsonSafe`): credentials removed (registered
/// secrets, URL userinfo, values under credential-like keys), strings capped at 4 KB (process
/// output keeps its tail), nesting capped at 8 levels and arrays and objects at 256 entries.
pub fn to_json_safe(value: &DetailValue) -> Value {
    let redacted = redact_value(value);
    let json = serde_json::to_value(&redacted).unwrap_or(Value::Null);
    bound(json, None, 0)
}

/// [`to_json_safe`] for an object; anything else becomes `{}` (TS `toJsonObject`).
pub fn to_json_object(value: &DetailValue) -> Map<String, Value> {
    match to_json_safe(value) {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// [`to_json_object`] of a field map (log record fields).
pub(crate) fn fields_to_json(fields: &BTreeMap<String, DetailValue>) -> Map<String, Value> {
    to_json_object(&DetailValue::Map(fields.clone()))
}

#[cfg(test)]
mod tests {
    //! The representable cases of `dto.test.ts` › `toJsonSafe`.

    use gitaverse_kernel::STDERR_TAIL_MAX;
    use serde_json::json;

    use super::*;

    fn map(entries: Vec<(&str, DetailValue)>) -> DetailValue {
        DetailValue::Map(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        )
    }

    #[test]
    fn handles_every_kind_of_value() {
        let json = to_json_safe(&map(vec![
            ("n", DetailValue::Int(1)),
            ("b", DetailValue::Bool(true)),
            ("nil", DetailValue::Null),
            (
                "arr",
                DetailValue::List(vec![DetailValue::Int(1), DetailValue::Null]),
            ),
            ("nested", map(vec![("a", DetailValue::Int(1))])),
            ("password", DetailValue::from("hunter2")),
        ]));
        assert_eq!(
            json,
            json!({
                "n": 1, "b": true, "nil": null, "arr": [1, null], "nested": { "a": 1 },
                "password": "[REDACTED]"
            })
        );
    }

    #[test]
    fn caps_depth_and_entry_counts() {
        let mut deep = DetailValue::from("leaf");
        for _ in 0..20 {
            deep = map(vec![("d", deep)]);
        }
        assert!(to_json_safe(&deep).to_string().contains("[Truncated]"));
        let wide = DetailValue::Map(
            (0..1000)
                .map(|i| (format!("k{i}"), DetailValue::Int(i)))
                .collect(),
        );
        assert_eq!(to_json_object(&wide).len(), 256);
        let long = DetailValue::List((0..1000).map(|_| DetailValue::Int(1)).collect());
        assert_eq!(to_json_safe(&long).as_array().unwrap().len(), 256);
        assert!(to_json_object(&DetailValue::from("text")).is_empty());
        assert!(to_json_object(&DetailValue::List(vec![DetailValue::Int(1)])).is_empty());
    }

    #[test]
    fn does_not_cut_characters_when_bounding_strings() {
        let emoji = "😀".repeat(3000);
        let head = to_json_safe(&map(vec![("note", DetailValue::from(emoji.as_str()))]));
        let note = head["note"].as_str().unwrap();
        assert!(note.len() <= STDERR_TAIL_MAX);
        assert!(note.chars().all(|c| c == '😀'));
        let tail = to_json_safe(&map(vec![(
            "stderr",
            DetailValue::from(format!("x{emoji}")),
        )]));
        let stderr = tail["stderr"].as_str().unwrap();
        assert!(stderr.len() <= STDERR_TAIL_MAX);
        assert!(stderr.starts_with('😀'));
    }
}
