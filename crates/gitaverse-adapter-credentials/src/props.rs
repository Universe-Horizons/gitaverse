//! Port of `protocol.prop.test.ts`: credential framing properties.
//!
//! Every generated secret starts with `prop-`: `Secret::new` registers its value in the
//! process-wide redaction registry, and a short random secret would redact unrelated text in
//! concurrent tests.

use gitaverse_kernel::Secret;
use gitaverse_ports::GitCredential;
use proptest::prelude::*;

use crate::js::js_trim;
use crate::protocol::{
    credential_from_url, encode_credential, parse_credential_output, validate_credential,
};

fn safe_text() -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 0..40).prop_map(|chars| {
        chars
            .into_iter()
            .filter(|c| !matches!(c, '\0' | '\r' | '\n'))
            .collect()
    })
}

fn non_empty_safe_text() -> impl Strategy<Value = String> {
    safe_text().prop_filter("non-empty", |s| !s.is_empty())
}

fn unsafe_text() -> impl Strategy<Value = String> {
    (
        "[^\\x00]{0,10}",
        prop_oneof![Just("\n"), Just("\r"), Just("\0"), Just("\r\n")],
        "[^\\x00]{0,10}",
    )
        .prop_map(|(a, b, c)| format!("{a}{b}{c}"))
}

fn credential() -> impl Strategy<Value = GitCredential> {
    (
        prop_oneof![Just("https"), Just("http"), Just("ssh")],
        "[a-z0-9][a-z0-9.-]{0,20}(:[0-9]{1,5})?",
        proptest::option::of(non_empty_safe_text()),
        proptest::option::of(non_empty_safe_text()),
        proptest::option::of(safe_text().prop_filter("trimmed", |s| js_trim(s) == s.as_str())),
    )
        .prop_map(|(protocol, host, path, username, password)| GitCredential {
            protocol: protocol.to_owned(),
            host,
            path,
            username,
            password: password.map(|p| Secret::new(format!("prop-{p}"))),
            ..GitCredential::default()
        })
}

fn attribute_count(c: &GitCredential) -> usize {
    2 + usize::from(c.path.is_some())
        + usize::from(c.username.is_some())
        + usize::from(c.password.is_some())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn encode_then_parse_returns_the_credential(c in credential()) {
        let with_password = GitCredential {
            password: Some(c.password.clone().unwrap_or_else(|| Secret::new("prop-x"))),
            ..c.clone()
        };
        let parsed = parse_credential_output(&encode_credential(&with_password), &c);
        prop_assert_eq!(parsed, Some(with_password));
    }

    #[test]
    fn a_valid_credential_encodes_to_exactly_one_line_per_attribute_and_a_blank_terminator(
        c in credential()
    ) {
        prop_assert!(validate_credential(&c).is_ok());
        let text = encode_credential(&c);
        prop_assert!(text.ends_with("\n\n"));
        let lines: Vec<&str> = text[..text.len() - 2].split('\n').collect();
        prop_assert_eq!(lines.len(), attribute_count(&c));
        for line in lines {
            let key = line.split('=').next().unwrap_or("");
            prop_assert!(line.contains('='));
            prop_assert!(!key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        }
    }

    #[test]
    fn a_line_break_or_nul_in_any_free_text_field_is_always_refused_injection_safety(
        c in credential(),
        field in 0usize..4,
        bad in unsafe_text(),
    ) {
        let mut tainted = c;
        match field {
            0 => tainted.path = Some(bad),
            1 => tainted.username = Some(bad),
            2 => tainted.password = Some(Secret::new(format!("prop-{bad}"))),
            _ => tainted.oauth_refresh_token = Some(Secret::new(format!("prop-{bad}"))),
        }
        prop_assert!(validate_credential(&tainted).is_err());
    }

    #[test]
    fn credential_from_url_never_panics_and_never_yields_line_breaks(url in ".{0,120}") {
        if let Ok(c) = credential_from_url(&url) {
            let text = encode_credential(&c);
            prop_assert!(!text.contains('\r') && !text.contains('\0'));
            prop_assert_eq!(text.matches('\n').count(), attribute_count(&c) + 1);
        }
    }

    #[test]
    fn parse_credential_output_never_panics_on_arbitrary_text(text in ".{0,300}") {
        let fallback = GitCredential {
            protocol: "https".to_owned(),
            host: "h".to_owned(),
            ..GitCredential::default()
        };
        let _ = parse_credential_output(&text, &fallback);
    }
}

#[test]
fn credential_urls_with_line_breaks_in_any_spelling_never_reach_the_request() {
    // A targeted companion of the URL property (Rust-only): the TS property's random strings
    // practically never contain `%0A`.
    for url in [
        "https://h/%0A",
        "https://h/%0d",
        "https://u%0A@h/",
        "https://u:p%0A@h/",
        "https://h/%00",
    ] {
        assert!(credential_from_url(url).is_err(), "{url}");
    }
}
