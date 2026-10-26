//! Port of `colons.prop.test.ts`.

use proptest::prelude::*;

use super::{parse_colons, unescape_colons};

fn record_like_line() -> impl Strategy<Value = String> {
    (
        prop::sample::select(vec![
            "sec", "ssb", "fpr", "uid", "pub", "sub", "grp", "tru", "",
        ]),
        prop::collection::vec("[A-Za-z0-9\\\\x -]{0,12}", 0..=20),
    )
        .prop_map(|(t, fields)| {
            let mut parts = vec![t.to_owned()];
            parts.extend(fields);
            parts.join(":")
        })
}

/// Escapes like gpg does, and every byte >= 0x80 as well, so the escaped text is pure ASCII.
fn escape_all(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b == 0x3a || b == 0x5c || !(0x20..0x80).contains(&b) {
                format!("\\x{b:02x}")
            } else {
                char::from(b).to_string()
            }
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn never_throws_on_arbitrary_text(text in ".{0,400}") {
        let _ = parse_colons(&text);
    }

    #[test]
    fn never_throws_on_structured_garbage_made_of_record_like_lines(
        lines in prop::collection::vec(record_like_line(), 0..=30),
    ) {
        if let Ok(keys) = parse_colons(&lines.join("\n")) {
            for k in keys {
                prop_assert!(!k.fingerprint.is_empty(), "empty fingerprint");
            }
        }
    }

    #[test]
    fn is_invariant_under_crlf_conversion(
        lines in prop::collection::vec(prop::sample::select(vec![
            "sec:u:255:22:0123456789ABCDEF:1700000000:::u:::sc:::+::ed25519:::0:",
            "fpr:::::::::0123456789ABCDEF0123456789ABCDEF01234567:",
            "uid:u::::1::H::Name <n@x.org>::::::::::0:",
            "ssb:u:255:18:FFFF000011112222:1::::::s:::+::cv25519::",
        ]), 0..=12),
    ) {
        prop_assert_eq!(parse_colons(&lines.join("\n")), parse_colons(&lines.join("\r\n")));
    }

    // TextDecoder drops a leading BOM, so a string starting with U+FEFF cannot round-trip: the
    // generator strips it (the TS property has the same hole; fast-check rarely generates one).
    #[test]
    fn unescape_colons_round_trips_any_string_escaped_like_gpg_does(
        s in "(?s).{0,60}".prop_map(|s| s.trim_start_matches('\u{FEFF}').to_owned()),
    ) {
        prop_assert_eq!(unescape_colons(&escape_all(&s)), s);
    }
}
