//! Readers for decoded Bitbucket JSON (TS `json.ts`) that `gitaverse_hosting_common::json` does
//! not already provide: timestamps in Unix seconds, record ids and the JavaScript text of a
//! number.

use gitaverse_hosting_common::js::date_parse;
use gitaverse_hosting_common::json::{JsonExt, JsonObject};

/// The largest integer JavaScript represents exactly (`Number.MAX_SAFE_INTEGER`).
pub(crate) const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Unix seconds of an ISO-8601 timestamp; `0` when absent or malformed (TS `seconds`).
pub(crate) fn seconds(iso: Option<&str>) -> i64 {
    iso.and_then(date_parse).map_or(0, |ms| ms.div_euclid(1000))
}

/// The record id at `key`: a non-negative integer number that JavaScript represents exactly.
/// TS reads ids with `num` and accepts any finite number; a fractional or negative id names no
/// Bitbucket record (see `PARITY.md`).
pub(crate) fn id_of(o: &JsonObject, key: &str) -> Option<u64> {
    o.uint(key).filter(|&n| n <= MAX_SAFE_INTEGER)
}

/// `String(n)` for a finite JSON number as Bitbucket sends ids: integers without a fraction.
pub(crate) fn number_text(o: &JsonObject, key: &str) -> Option<String> {
    let value = o.get(key)?;
    if !value.is_number() {
        return None;
    }
    Some(
        value
            .as_i64()
            .map(|n| n.to_string())
            .or_else(|| value.as_u64().map(|n| n.to_string()))
            .unwrap_or_else(|| value.to_string()),
    )
}

#[cfg(test)]
mod tests {
    //! Port of `json.test.ts`. The guards themselves live in `gitaverse-hosting-common`; these
    //! cases pin the behaviour the adapter relies on.

    use gitaverse_hosting_common::json::parse_json;
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn only_accept_the_right_primitive_types() {
        // TS also had `nan: NaN` and `inf: Infinity`, which JSON cannot carry (`num` is
        // `None` for them in TS); a JSON number is always finite.
        let o = json!({
            "s": "x",
            "n": 1,
            "b": false,
            "o": { "a": 1 },
            "a": [{ "x": 1 }, 2, null, "z"],
        });
        assert_eq!(o.str("s"), Some("x"));
        assert_eq!(o.str("n"), None);
        assert_eq!(o.num("n"), Some(1.0));
        assert_eq!(o.num("s"), None);
        assert_eq!(o.bool("b"), Some(false));
        assert_eq!(o.bool("s"), None);
        assert_eq!(o.obj("o"), json!({ "a": 1 }).as_object());
        assert_eq!(o.obj("a"), None);
        assert_eq!(o.objects("a"), vec![json!({ "x": 1 }).as_object().unwrap()]);
        assert_eq!(o.objects("s").len(), 0);
        let missing: Option<&JsonObject> = None;
        assert_eq!(missing.and_then(|m| m.str("s")), None);
    }

    #[test]
    fn is_obj_rejects_null_arrays_and_primitives() {
        for v in [Value::Null, json!([]), json!(1), json!("a")] {
            assert!(v.as_obj().is_none(), "{v}");
        }
        assert!(json!({}).as_obj().is_some());
    }

    #[test]
    fn seconds_parses_iso_timestamps_with_microseconds_and_offsets() {
        assert_eq!(
            seconds(Some("2024-05-01T10:00:00.123456+00:00")),
            1_714_557_600
        );
        assert_eq!(seconds(Some("2024-05-01T12:00:00+02:00")), 1_714_557_600);
        assert_eq!(seconds(Some("garbage")), 0);
        assert_eq!(seconds(None), 0);
        // Before the epoch, seconds round down (TS `Math.floor`).
        assert_eq!(seconds(Some("1969-12-31T23:59:59.500Z")), -1);
    }

    #[test]
    fn parse_json_returns_none_for_empty_or_invalid_bytes_and_decodes_utf8() {
        assert_eq!(parse_json(b""), None);
        assert_eq!(parse_json(b"{oops"), None);
        assert_eq!(
            parse_json("{\"a\":\"é\u{1F600}\"}".as_bytes()),
            Some(json!({ "a": "é\u{1F600}" }))
        );
        assert_eq!(parse_json(&[0xff, 0xfe]), None);
    }

    #[test]
    fn ids_are_exact_non_negative_integers_and_print_like_javascript() {
        let o = json!({ "a": 7, "b": -1, "c": 1.5, "d": 9_007_199_254_740_992_u64, "e": "7" });
        let o = o.as_object().unwrap();
        assert_eq!(id_of(o, "a"), Some(7));
        assert_eq!(id_of(o, "b"), None);
        assert_eq!(id_of(o, "c"), None);
        assert_eq!(id_of(o, "d"), None);
        assert_eq!(id_of(o, "e"), None);
        assert_eq!(number_text(o, "a").as_deref(), Some("7"));
        assert_eq!(number_text(o, "b").as_deref(), Some("-1"));
        assert_eq!(number_text(o, "c").as_deref(), Some("1.5"));
        assert_eq!(number_text(o, "e"), None);
    }
}
