//! Total readers over untrusted API JSON.
//!
//! Port of the narrowing helpers the TypeScript adapters copy (`azure/src/json.ts`,
//! `bitbucket-cloud/src/json.ts`, `bitbucket-dc/src/util.ts`, the `isRecord` checks of the
//! GitHub and Gitea mappers): every reader is total, so a missing or mistyped field is `None`
//! (or empty), never a panic. Required fields stay the adapter's business, because each one
//! reports a malformed payload with its own error and message key.

use serde_json::{Map, Value};

use crate::js::decode_utf8;

/// A JSON object (TS `Readonly<Record<string, unknown>>`).
pub type JsonObject = Map<String, Value>;

/// Decodes a response body as JavaScript does (`TextDecoder`, then `JSON.parse`): `None` for
/// an empty body or anything that is not JSON.
///
/// Difference from `JSON.parse`: a string holding an unpaired UTF-16 surrogate escape
/// (`"\ud800"`) is refused, because Rust strings cannot hold it. Numbers keep their exact
/// integer value where `JSON.parse` rounds above 2^53; [`JsonExt::num`] returns the `f64`
/// JavaScript would see.
pub fn parse_json(body: &[u8]) -> Option<Value> {
    if body.is_empty() {
        return None;
    }
    serde_json::from_str(&decode_utf8(body)).ok()
}

/// Field readers on any JSON value; a non-object reads as an object without fields.
pub trait JsonExt {
    /// The value as an object (TS `asObject`/`asRec`/`isObj`): `None` for arrays, `null` and
    /// primitives.
    fn as_obj(&self) -> Option<&JsonObject>;

    /// The string at `key` (TS `str`/`optStr`).
    fn str(&self, key: &str) -> Option<&str>;

    /// The number at `key` as JavaScript sees it (TS `num`/`optNum`: finite numbers only;
    /// JSON numbers are always finite).
    fn num(&self, key: &str) -> Option<f64>;

    /// The number at `key` when it is a non-negative integer that fits a `u64` exactly (ids,
    /// counts). TS reads these with `num`, which agrees up to 2^53.
    fn uint(&self, key: &str) -> Option<u64>;

    /// The boolean at `key` (TS `bool`/`optBool`).
    fn bool(&self, key: &str) -> Option<bool>;

    /// The object at `key` (TS `obj`).
    fn obj(&self, key: &str) -> Option<&JsonObject>;

    /// The array at `key`, or an empty slice (TS `asArray(o[key])`).
    fn array(&self, key: &str) -> &[Value];

    /// The object elements of the array at `key`; other elements are skipped (TS `objects`,
    /// `objs`).
    fn objects(&self, key: &str) -> Vec<&JsonObject>;
}

impl JsonExt for Value {
    fn as_obj(&self) -> Option<&JsonObject> {
        self.as_object()
    }

    fn str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Value::as_str)
    }

    fn num(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Value::as_f64)
    }

    fn uint(&self, key: &str) -> Option<u64> {
        self.get(key).and_then(Value::as_u64)
    }

    fn bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(Value::as_bool)
    }

    fn obj(&self, key: &str) -> Option<&JsonObject> {
        self.get(key).and_then(Value::as_object)
    }

    fn array(&self, key: &str) -> &[Value] {
        self.get(key)
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    fn objects(&self, key: &str) -> Vec<&JsonObject> {
        self.array(key)
            .iter()
            .filter_map(Value::as_object)
            .collect()
    }
}

impl JsonExt for JsonObject {
    fn as_obj(&self) -> Option<&JsonObject> {
        Some(self)
    }

    fn str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Value::as_str)
    }

    fn num(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Value::as_f64)
    }

    fn uint(&self, key: &str) -> Option<u64> {
        self.get(key).and_then(Value::as_u64)
    }

    fn bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(Value::as_bool)
    }

    fn obj(&self, key: &str) -> Option<&JsonObject> {
        self.get(key).and_then(Value::as_object)
    }

    fn array(&self, key: &str) -> &[Value] {
        self.get(key)
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    fn objects(&self, key: &str) -> Vec<&JsonObject> {
        self.array(key)
            .iter()
            .filter_map(Value::as_object)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn readers_are_total_and_typed() {
        let v = json!({
            "s": "x", "n": 1.5, "i": 7, "neg": -1, "b": true, "o": { "k": 1 },
            "a": [1, { "x": 1 }, null, { "y": 2 }], "nul": null
        });
        assert_eq!(v.str("s"), Some("x"));
        assert_eq!(v.str("n"), None);
        assert_eq!(v.num("n"), Some(1.5));
        assert_eq!(v.num("s"), None);
        assert_eq!(v.uint("i"), Some(7));
        assert_eq!(v.uint("neg"), None);
        assert_eq!(v.uint("n"), None);
        assert_eq!(v.bool("b"), Some(true));
        assert_eq!(v.bool("nul"), None);
        assert_eq!(v.obj("o").and_then(|o| o.num("k")), Some(1.0));
        assert_eq!(v.obj("a"), None);
        assert_eq!(v.array("a").len(), 4);
        assert_eq!(v.array("o"), &[] as &[Value]);
        assert_eq!(v.array("missing"), &[] as &[Value]);
        assert_eq!(v.objects("a").len(), 2);
        assert!(json!([1, 2]).as_obj().is_none());
        assert!(json!(null).str("s").is_none());
        assert_eq!(json!("text").objects("a"), Vec::<&JsonObject>::new());
    }

    #[test]
    fn object_readers_match_value_readers() {
        let v = json!({ "s": "x", "n": 2, "b": false, "o": {}, "a": [{}] });
        let o = v.as_obj().unwrap();
        assert_eq!(o.as_obj().map(Map::len), Some(5));
        assert_eq!(o.str("s"), v.str("s"));
        assert_eq!(o.num("n"), v.num("n"));
        assert_eq!(o.uint("n"), Some(2));
        assert_eq!(o.bool("b"), Some(false));
        assert!(o.obj("o").is_some());
        assert_eq!(o.array("a").len(), 1);
        assert_eq!(o.objects("a").len(), 1);
    }

    #[test]
    fn parse_json_decodes_like_text_decoder_and_json_parse() {
        assert_eq!(parse_json(b""), None);
        assert_eq!(parse_json(b"not json"), None);
        assert_eq!(
            parse_json(b"\xEF\xBB\xBF{\"a\":1}"),
            Some(json!({ "a": 1 }))
        );
        assert_eq!(parse_json(b"{\"a\":1,\"a\":2}"), Some(json!({ "a": 2 })));
        assert_eq!(parse_json(b" [1] "), Some(json!([1])));
        assert_eq!(parse_json(br#""\ud800""#), None);
    }
}
