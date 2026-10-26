//! Port of `json.test.ts`. The narrowing helpers (`asObject`, `str`, `num`, `bool`, `obj`,
//! `objects`, `parseJson`) live in `gitaverse_hosting_common::json`; their TS cases run here
//! against those readers, as the provider uses them.

use gitaverse_hosting_common::json::{JsonExt, parse_json};
use proptest::prelude::*;
use serde_json::{Value, json};

use crate::json::{escape_html, html_to_text, iso_seconds, text_to_html};

#[test]
fn reads_typed_fields_and_ignores_everything_else() {
    // `NaN` has no JSON form; the other fields are the TS fixture.
    let o =
        json!({ "s": "x", "n": 3, "b": false, "o": { "a": 1 }, "arr": [{ "a": 1 }, 2, null, [1]] });
    let o = o.as_obj().unwrap();
    assert_eq!(o.str("s"), Some("x"));
    assert_eq!(o.str("n"), None);
    assert_eq!(o.num("n"), Some(3.0));
    assert_eq!(o.num("nan"), None);
    assert_eq!(o.bool("b"), Some(false));
    assert_eq!(o.obj("o"), json!({ "a": 1 }).as_object());
    assert_eq!(o.objects("arr"), [json!({ "a": 1 }).as_object().unwrap()]);
    let missing: Option<&serde_json::Map<String, Value>> = None;
    assert_eq!(missing.and_then(|m| m.str("s")), None);
}

#[test]
fn rejects_arrays_null_and_primitives_as_objects() {
    for x in [json!(null), json!([]), json!(1), json!("a"), json!(true)] {
        assert!(x.as_obj().is_none(), "{x}");
    }
    assert!(json!({ "x": "x" }).array("x").is_empty());
}

#[test]
fn parse_json_returns_none_for_malformed_text_and_never_panics() {
    assert_eq!(parse_json(br#"{"a":1}"#), Some(json!({ "a": 1 })));
    assert_eq!(parse_json(b"{oops"), None);
    assert_eq!(parse_json(b""), None);
    proptest!(|(s in any::<String>())| {
        let _ = parse_json(s.as_bytes());
    });
}

#[test]
fn iso_seconds_reads_the_timestamps_azure_writes() {
    for (text, seconds) in [
        ("1970-01-01T00:00:00Z", 0),
        ("2024-01-01T00:00:00Z", 1_704_067_200),
        ("2024-03-05T10:20:30.123Z", 1_709_634_030),
        ("2024-03-05T10:20:30.1234567Z", 1_709_634_030),
        ("2024-03-05T12:20:30+02:00", 1_709_634_030),
        ("2024-03-05T08:50:30-01:30", 1_709_634_030),
        ("2024-03-05T10:20:30", 1_709_634_030),
        ("2000-02-29T23:59:59Z", 951_868_799),
    ] {
        assert_eq!(iso_seconds(Some(text)), seconds, "{text}");
    }
}

#[test]
fn iso_seconds_is_0_for_unset_and_unparsable_values() {
    for text in ["0001-01-01T00:00:00Z", "garbage", "", "2024-13-45"] {
        assert_eq!(iso_seconds(Some(text)), 0, "{text}");
    }
    // TS `undefined`, `null` and `5`: the provider reads the field with `str`, so a
    // non-string is `None`.
    assert_eq!(iso_seconds(None), 0);
    assert_eq!(iso_seconds(json!(null).as_str()), 0);
    assert_eq!(iso_seconds(json!(5).as_str()), 0);
}

/// `Date.prototype.toISOString` of `ms` since the epoch (non-negative).
fn to_iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    // Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

proptest! {
    #[test]
    fn iso_seconds_agrees_with_date_for_arbitrary_instants(ms in 0_i64..7_258_118_400_000) {
        prop_assert_eq!(iso_seconds(Some(&to_iso(ms))), ms.div_euclid(1000));
    }
}

#[test]
fn converts_breaks_blocks_lists_and_entities_to_text() {
    assert_eq!(
        html_to_text("<div>It <b>crashes</b><br>always &amp; ever</div>"),
        "It crashes\nalways & ever"
    );
    assert_eq!(html_to_text("<p>a</p><p>b</p>"), "a\nb");
    assert_eq!(
        html_to_text("<ul><li>one</li><li>two</li></ul>"),
        "- one\n- two"
    );
    assert_eq!(
        html_to_text("&lt;tag&gt; &quot;q&quot; &#65;&#x42; &unknown; &#0; &#xD800;"),
        "<tag> \"q\" AB &unknown; &#0; &#xD800;"
    );
    assert_eq!(html_to_text(""), "");
    assert_eq!(html_to_text("a\r\n\r\n\r\n\r\nb"), "a\n\nb");
}

#[test]
fn escapes_and_converts_plain_text_to_html() {
    assert_eq!(
        escape_html(r#"<a href="x">&</a>"#),
        "&lt;a href=&quot;x&quot;&gt;&amp;&lt;/a&gt;"
    );
    assert_eq!(text_to_html("a\nb"), "<div>a<br>b</div>");
    assert_eq!(text_to_html(""), "");
    assert_eq!(text_to_html("<script>"), "<div>&lt;script&gt;</div>");
}

/// `s.replace(/\n{3,}/g, '\n\n').replace(/^\n+|\n+$/g, '')`.
fn squeeze(s: &str) -> String {
    let mut out = String::new();
    let mut run = 0;
    for c in s.chars() {
        if c == '\n' {
            run += 1;
            if run <= 2 {
                out.push(c);
            }
        } else {
            run = 0;
            out.push(c);
        }
    }
    out.trim_matches('\n').to_owned()
}

/// Whether `html` has a `<` that does not start `<div>`, `</div>` or `<br>`.
fn has_foreign_markup(html: &str) -> bool {
    html.match_indices('<').any(|(i, _)| {
        let rest = &html[i..];
        !(rest.starts_with("<div>") || rest.starts_with("</div>") || rest.starts_with("<br>"))
    })
}

proptest! {
    #[test]
    fn round_trips_plain_text_through_html(s in any::<String>().prop_filter("no CR", |s| !s.contains('\r'))) {
        prop_assert_eq!(html_to_text(&text_to_html(&s)), squeeze(&s));
    }

    #[test]
    fn keeps_unicode_and_never_emits_markup_from_text(s in any::<String>()) {
        prop_assert!(!has_foreign_markup(&text_to_html(&s)));
    }
}
