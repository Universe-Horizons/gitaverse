//! Expected values are V8's (Node 22, `TZ=UTC` for the zone-less forms).

use proptest::prelude::*;

use super::*;

const DATES: &[(&str, Option<i64>)] = &[
    // ECMAScript format.
    ("2024-03-05T10:20:30.123Z", Some(1_709_634_030_123)),
    ("2024-03-05T10:20:30.1234567Z", Some(1_709_634_030_123)),
    ("2024-03-05T10:20:30.123456789Z", Some(1_709_634_030_123)),
    ("2024-03-05T10:20:30.123456+00:00", Some(1_709_634_030_123)),
    ("2024-03-05T10:20:30.1234+00:00", Some(1_709_634_030_123)),
    ("2024-03-05T10:20:30.5Z", Some(1_709_634_030_500)),
    ("2024-03-05T10:20:30+08:00", Some(1_709_605_230_000)),
    ("2024-03-05T10:20:30.5+01:00", Some(1_709_630_430_500)),
    ("2024-03-05", Some(1_709_596_800_000)),
    ("2024-03", Some(1_709_251_200_000)),
    ("2024", Some(1_704_067_200_000)),
    ("2024T10:20Z", Some(1_704_104_400_000)),
    ("2024-03T10:20Z", Some(1_709_288_400_000)),
    ("2024-03-05T10:20Z", Some(1_709_634_000_000)),
    ("2024-03-05T10:20:30", Some(1_709_634_030_000)),
    ("+002024-03-05T00:00:00Z", Some(1_709_596_800_000)),
    ("-000001-01-01T00:00:00Z", Some(-62_198_755_200_000)),
    ("0001-01-01T00:00:00Z", Some(-62_135_596_800_000)),
    ("2019-02-31", Some(1_551_571_200_000)),
    ("2024-02-30T00:00:00Z", Some(1_709_251_200_000)),
    ("2024-03-05T24:00:00Z", Some(1_709_683_200_000)),
    ("+275760-09-13T00:00:00.000Z", Some(8_640_000_000_000_000)),
    ("-000000-01-01T00:00:00Z", None),
    ("2024-13-01", None),
    ("2024-03-05T24:00:01Z", None),
    ("2024-03-05T10:20:30.Z", None),
    ("2024-03-05T10:20:30+24:00", None),
    ("2024-03-05T10:20:30+01", None),
    ("2024-03-05T10Z", None),
    ("+275760-09-13T00:00:00.001Z", None),
    ("275760-09-13T00:00:00Z", None),
    ("  2024-03-05T10:20:30Z  ", None),
    ("2024-03-05T10:20:30Z ", None),
    ("2015-10-21T07:28:00.000Z (x)", None),
    ("2024-03-05T10:20:30 +01:00", None),
    ("2024-03-05T10:20:30 GMT", None),
    ("2024-03-05 T10:20:30", None),
    // ECMAScript prefix continued by V8's legacy parser.
    ("2024-03-05t10:20:30z", Some(1_709_634_030_000)),
    ("2024-03-05T10:20:30z", Some(1_709_634_030_000)),
    ("2024-03-05t10:20:30+01:00", Some(1_709_630_430_000)),
    ("2024-03-05T10:20:30.123z", Some(1_709_634_030_123)),
    ("2024-03-05T10:20:30+0100", Some(1_709_630_430_000)),
    ("2024-03-05T10:20:30.123+0100", Some(1_709_630_430_123)),
    ("2024-03-05T10:20+0100", Some(1_709_630_400_000)),
    ("2024-03-05 10:20:30", Some(1_709_634_030_000)),
    ("2024-03-05 10:20:30Z", Some(1_709_634_030_000)),
    ("2024-03-05 10:20:30 +0100", Some(1_709_630_430_000)),
    ("2024-03-05 10:20:30 GMT+01:00", Some(1_709_630_430_000)),
    ("2024-03-05 10:20:30 (x)", Some(1_709_634_030_000)),
    ("2024-03-05 10:20:30.123456+00:00", Some(1_709_634_030_123)),
    ("2024-03-05  ", Some(1_709_596_800_000)),
    ("  2024-03-05 10:20:30", Some(1_709_634_030_000)),
    ("2024-3-5", Some(1_709_596_800_000)),
    ("2024-03-05 Foo", None),
    // Legacy forms.
    ("Sun, 06 Nov 1994 08:49:37 GMT", Some(784_111_777_000)),
    ("  Sun, 06 Nov 1994 08:49:37 GMT", Some(784_111_777_000)),
    ("Sunday, 06-Nov-94 08:49:37 GMT", Some(784_111_777_000)),
    ("Sun Nov  6 08:49:37 1994", Some(784_111_777_000)),
    ("Tue, 1 Jul 2003 10:52:37 +0200", Some(1_057_049_557_000)),
    ("Tue, 1 Jul 2003 10:52:37 +02", Some(1_057_049_557_000)),
    ("Tue, 1 Jul 2003 10:52:37 +2", Some(1_057_049_557_000)),
    ("Tue, 1 Jul 2003 10:52:37 +02:00", Some(1_057_049_557_000)),
    ("Tue, 1 Jul 2003 10:52:37 GMT+2", Some(1_057_049_557_000)),
    (
        "Wed Oct 21 2015 07:28:00 GMT+0200 (Central European Summer Time)",
        Some(1_445_405_280_000),
    ),
    ("21 Oct 2015 07:28:00 +0100 (CET)", Some(1_445_408_880_000)),
    ("Wed, 21 Oct 2015 07:28:00 EST", Some(1_445_430_480_000)),
    ("Wed, 21 Oct 2015 07:28:00 PDT", Some(1_445_437_680_000)),
    ("21 Oct 2015 07:28:00 PST", Some(1_445_441_280_000)),
    (
        "Wed, 21 Oct 2015 07:28:00 GMT-0130",
        Some(1_445_417_880_000),
    ),
    ("21 October 2015 07:28 UTC", Some(1_445_412_480_000)),
    ("2015 Oct 21 07:28:00 GMT", Some(1_445_412_480_000)),
    ("Wed, 21 Oct 2015", Some(1_445_385_600_000)),
    ("Oct 21, 2015", Some(1_445_385_600_000)),
    ("21 Oct 15", Some(1_445_385_600_000)),
    ("21 Oct 75", Some(183_081_600_000)),
    ("Wed, 21 Oct 2015 07:28:00 gmt", Some(1_445_412_480_000)),
    ("wed, 21 OCT 2015 07:28:00 GMT", Some(1_445_412_480_000)),
    ("Wed, 21 Oct 2015 7:28:00 GMT", Some(1_445_412_480_000)),
    ("Wed, 21 Oct 2015 07:28 GMT", Some(1_445_412_480_000)),
    ("Wed, 21 Oct 2015 07:28:00.5 GMT", Some(1_445_412_480_500)),
    (
        "Wed, 21 Oct 2015 07:28:00.123456 GMT",
        Some(1_445_412_480_123),
    ),
    ("Mon, 21 Oct 2015 07:28:00 GMT", Some(1_445_412_480_000)),
    ("Tuesday 21 Oct 2015 07:28:00 GMT", Some(1_445_412_480_000)),
    ("Foo, 21 Oct 2015 07:28:00 GMT", Some(1_445_412_480_000)),
    ("Foo 21 Oct 2015 07:28:00 GMT", Some(1_445_412_480_000)),
    ("21 Oct 2015 07:28:00 Z", Some(1_445_412_480_000)),
    ("21 Oct 2015 07:28:00 UT", Some(1_445_412_480_000)),
    ("Oct 21 2015 7:28 PM GMT", Some(1_445_455_680_000)),
    ("Oct 21 2015 12:28 AM GMT", Some(1_445_387_280_000)),
    ("Oct 21 2015 12:28 PM GMT", Some(1_445_430_480_000)),
    ("21 Oct 2015 07:28:00 XYZ", None),
    ("21 Oct 2015 07:28:00 GMT Foo", None),
    ("21 Foo Oct 2015", None),
    ("Oct 21 2015 Wed 07:28 GMT", None),
    ("Wed, 21 Oct 2015 25:28:00 GMT", None),
    ("Wed, 32 Oct 2015 07:28:00 GMT", None),
    ("", None),
    ("abc", None),
];

#[test]
fn date_parse_matches_v8_on_the_reference_table() {
    for (input, expected) in DATES {
        assert_eq!(date_parse(input), *expected, "Date.parse({input:?})");
    }
}

#[test]
fn date_parse_documents_the_unsupported_numeric_legacy_forms() {
    // V8 reads these as dates; the adapters never pass them (see the function docs).
    for input in ["-5", "120", "10/21/2015", "Wed, 21 Oct 2015 07 GMT"] {
        assert_eq!(date_parse(input), None, "{input:?}");
    }
}

#[test]
fn days_roll_over_like_make_day() {
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(days_from_civil(2000, 3, 1), 11_017);
    assert_eq!(days_from_civil(2019, 2, 31), days_from_civil(2019, 3, 3));
    assert_eq!(days_from_civil(-1, 1, 1), -719_893);
}

const NUMBERS: &[(&str, Option<f64>)] = &[
    ("", Some(0.0)),
    ("  ", Some(0.0)),
    ("12", Some(12.0)),
    (" 12 ", Some(12.0)),
    ("\u{a0}12\u{feff}", Some(12.0)),
    ("\u{2028}12\u{3000}", Some(12.0)),
    ("1.5", Some(1.5)),
    ("1.", Some(1.0)),
    (".5", Some(0.5)),
    ("1e3", Some(1000.0)),
    ("1e+3", Some(1000.0)),
    ("-1.5e-3", Some(-0.0015)),
    ("+5", Some(5.0)),
    ("00012", Some(12.0)),
    ("0x1F", Some(31.0)),
    ("0X1f", Some(31.0)),
    ("0o17", Some(15.0)),
    ("0b101", Some(5.0)),
    ("0x1fffffffffffffffff", Some(590_295_810_358_705_700_000.0)),
    ("Infinity", Some(f64::INFINITY)),
    ("+Infinity", Some(f64::INFINITY)),
    ("-Infinity", Some(f64::NEG_INFINITY)),
    ("1e400", Some(f64::INFINITY)),
    (".", None),
    ("1e", None),
    ("-0x10", None),
    ("0x", None),
    ("0b2", None),
    ("inf", None),
    ("NaN", None),
    ("1_000", None),
    ("\u{85} 1", None),
    ("12px", None),
    ("+-1", None),
];

#[test]
fn number_matches_javascript_on_the_reference_table() {
    for (input, expected) in NUMBERS {
        assert_eq!(number(input), *expected, "Number({input:?})");
    }
    assert!(number("-0").is_some_and(|v| v == 0.0 && v.is_sign_negative()));
}

#[test]
fn a_huge_hexadecimal_literal_keeps_its_magnitude() {
    let digits = "f".repeat(40);
    let v = number(&format!("0x{digits}")).unwrap();
    assert!((v - 16f64.powi(40)).abs() / v < 1e-12);
}

#[test]
fn encode_uri_component_matches_javascript() {
    assert_eq!(
        encode_uri_component("a b/c?d=e&f#g+h~i*j(k)l!m'n;o:p@q$r,s é€😀"),
        "a%20b%2Fc%3Fd%3De%26f%23g%2Bh~i*j(k)l!m'n%3Bo%3Ap%40q%24r%2Cs%20%C3%A9%E2%82%AC%F0%9F%98%80"
    );
    assert_eq!(encode_uri_component(""), "");
}

#[test]
fn decode_uri_component_matches_javascript() {
    // Rows checked against Node 22 `decodeURIComponent` (None = URIError: URI malformed).
    let rows: [(&str, Option<&str>); 14] = [
        ("", Some("")),
        ("plain", Some("plain")),
        ("jos%C3%A9", Some("josé")),
        ("a%2Fb", Some("a/b")),
        ("a%2fb", Some("a/b")),
        ("a+b", Some("a+b")),
        ("%F0%9F%98%80", Some("😀")),
        ("100%", None),
        ("%2", None),
        ("%zz", None),
        ("%+5", None),
        ("%-5", None),
        ("%C3", None),
        ("%FF", None),
    ];
    for (input, expected) in rows {
        assert_eq!(
            decode_uri_component(input).as_deref(),
            expected,
            "{input:?}"
        );
    }
}

#[test]
fn trim_removes_javascript_white_space_only() {
    assert_eq!(trim("  a b \t\n"), "a b");
    assert_eq!(trim("\u{feff}\u{a0}\u{2028}x\u{3000}"), "x");
    assert_eq!(trim("\u{85}x\u{85}"), "\u{85}x\u{85}");
    assert_eq!(trim(" \r\n "), "");
}

#[test]
fn utf16_lengths_and_prefixes_follow_javascript_strings() {
    assert_eq!(utf16_len("abc"), 3);
    assert_eq!(utf16_len("é😀"), 3);
    assert_eq!(utf16_prefix("abcdef", 3), "abc");
    assert_eq!(utf16_prefix("abc", 10), "abc");
    assert_eq!(utf16_prefix("ab😀c", 3), "ab");
    assert_eq!(utf16_prefix("ab😀c", 4), "ab😀");
    assert_eq!(utf16_prefix("😀", 0), "");
}

#[test]
fn decode_utf8_strips_one_bom_and_replaces_invalid_bytes() {
    assert_eq!(decode_utf8(b"\xEF\xBB\xBFhi"), "hi");
    assert_eq!(decode_utf8(b"\xEF\xBB\xBF\xEF\xBB\xBFhi"), "\u{feff}hi");
    assert_eq!(decode_utf8(b"a\xFFb"), "a\u{fffd}b");
    assert_eq!(decode_utf8(b"\xE2\x82"), "\u{fffd}");
}

proptest! {
    #[test]
    fn decode_uri_component_inverts_encode_uri_component(text in any::<String>()) {
        prop_assert_eq!(decode_uri_component(&encode_uri_component(&text)), Some(text));
    }

    #[test]
    fn iso_round_trips_every_representable_instant(ms in -8_640_000_000_000_000_i64..=8_640_000_000_000_000) {
        // Rebuild the ECMAScript string of `ms` (what `toISOString` prints) and parse it back.
        let days = ms.div_euclid(86_400_000);
        let rem = ms.rem_euclid(86_400_000);
        let (y, m, d) = civil_from_days(days);
        let year = if (0..=9999).contains(&y) { format!("{y:04}") } else if y < 0 { format!("-{:06}", -y) } else { format!("+{y:06}") };
        let text = format!(
            "{year}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
            rem / 3_600_000,
            rem / 60_000 % 60,
            rem / 1000 % 60,
            rem % 1000
        );
        prop_assert_eq!(date_parse(&text), Some(ms), "{}", text);
    }

    #[test]
    fn number_agrees_with_rust_on_plain_decimals(v in proptest::num::f64::NORMAL | proptest::num::f64::ZERO) {
        let text = format!("{v:e}");
        prop_assert_eq!(number(&text), Some(v));
    }

    #[test]
    fn encode_uri_component_output_is_ascii_and_decodes_back(text in "\\PC*") {
        let encoded = encode_uri_component(&text);
        prop_assert!(encoded.is_ascii());
        prop_assert_eq!(percent_decode(&encoded), text);
    }

    #[test]
    fn utf16_prefix_is_the_longest_fitting_prefix(text in "\\PC{0,20}", max in 0_usize..30) {
        let prefix = utf16_prefix(&text, max);
        prop_assert!(text.starts_with(prefix));
        prop_assert!(utf16_len(prefix) <= max);
        if let Some(next) = text[prefix.len()..].chars().next() {
            prop_assert!(utf16_len(prefix) + next.len_utf16() > max);
        }
    }
}

/// Hinnant's `civil_from_days`, the inverse of `days_from_civil`.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}
