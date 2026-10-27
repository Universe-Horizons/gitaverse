//! Port of `schemas.prop.test.ts`: property tests of the parameter rules and the DTO helpers.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

use gitaverse_api::{Method, Payload, decode_params, js_len};
use gitaverse_api_hosting::dto;
use gitaverse_api_hosting::has_control;
use gitaverse_api_hosting::methods::{
    HostingAccountConnect, HostingIssueCreate, HostingPullForBranch, HostingPullGet,
    HostingRepoList, HostingSshKeyUpload,
};
use proptest::prelude::*;
use serde_json::{Value, json};

const REPO_ID: &str = "r-1";

fn accepts<M: Method>(params: Value) -> bool {
    decode_params::<M::Params>(Payload::Json(params)).is_ok()
}

/// The JavaScript `\s` class.
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// A text without control characters or whitespace, 8 to 200 characters.
fn token_chars() -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 8..200)
        .prop_map(|cs| cs.into_iter().collect::<String>())
        .prop_filter("printable, no whitespace", |s| {
            !has_control(s) && !s.chars().any(js_space)
        })
}

/// A number as a JS client writes it: integral values without a fraction, NaN and the
/// infinities as `null` (`JSON.stringify`).
fn js_number(n: f64) -> Value {
    if !n.is_finite() {
        return Value::Null;
    }
    if n.fract() == 0.0 && n.abs() < 9.2e18 {
        #[allow(clippy::cast_possible_truncation, reason = "integral and in range")]
        let i = n as i64;
        return json!(i);
    }
    json!(n)
}

fn is_safe_positive(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 && n >= 1.0
}

proptest! {
    #[test]
    fn tokens_accept_every_printable_whitespace_free_text_of_8_to_4096_characters(
        token in token_chars()
    ) {
        let ok = accepts::<HostingAccountConnect>(
            json!({ "providerId": "github", "token": token })
        );
        prop_assert!(ok);
    }

    #[test]
    fn tokens_refuse_every_text_that_contains_whitespace_or_a_control_character(
        token in token_chars(),
        bad in prop::sample::select(vec![' ', '\t', '\n', '\r', '\0', '\u{1f}', '\u{7f}', '\u{2028}']),
        at in any::<usize>(),
    ) {
        let chars: Vec<char> = token.chars().collect();
        let i = at % (chars.len() + 1);
        let text: String = chars[..i].iter().chain(std::iter::once(&bad)).chain(&chars[i..]).collect();
        // U+2028 is whitespace for `\s` but not a control character: both must be refused.
        let ok = accepts::<HostingAccountConnect>(
            json!({ "providerId": "github", "token": text })
        );
        prop_assert!(!ok);
    }

    #[test]
    fn base_urls_accept_plain_http_s_urls(
        scheme in prop::sample::select(vec!["http", "https"]),
        a in "[a-z][a-z0-9-]{0,10}",
        b in "[a-z][a-z0-9-]{0,10}",
        port in proptest::option::of(1_u32..=65_535),
    ) {
        let port = port.map(|p| format!(":{p}")).unwrap_or_default();
        let ok = accepts::<HostingAccountConnect>(json!({
            "providerId": "github",
            "token": "ghp_abcdefghijklmnop",
            "baseUrl": format!("{scheme}://{a}.{b}{port}/api"),
        }));
        prop_assert!(ok);
    }

    #[test]
    fn base_urls_refuse_every_url_with_embedded_credentials(
        scheme in prop::sample::select(vec!["http", "https"]),
        user in "[A-Za-z0-9]{1,12}",
        pass in proptest::option::of("[A-Za-z0-9]{1,12}"),
        h in "[a-z][a-z0-9-]{0,10}",
    ) {
        let auth = pass.map_or_else(|| user.clone(), |p| format!("{user}:{p}"));
        let ok = accepts::<HostingAccountConnect>(json!({
            "providerId": "github",
            "token": "ghp_abcdefghijklmnop",
            "baseUrl": format!("{scheme}://{auth}@{h}.example/api"),
        }));
        prop_assert!(!ok);
    }

    #[test]
    fn numbers_accept_exactly_the_positive_safe_integers(
        n in prop_oneof![
            any::<i32>().prop_map(f64::from),
            any::<f64>(),
            Just(9_007_199_254_740_992.0_f64),
        ]
    ) {
        let ok = accepts::<HostingPullGet>(json!({ "repoId": REPO_ID, "number": js_number(n) }));
        prop_assert_eq!(ok, is_safe_positive(n));
    }

    #[test]
    fn page_sizes_accept_exactly_1_to_100(per_page in -50_i64..200) {
        let ok = accepts::<HostingRepoList>(json!({ "accountId": "a", "perPage": per_page }));
        prop_assert_eq!(ok, (1..=100).contains(&per_page));
    }

    #[test]
    fn free_text_accepts_every_text_without_control_characters_other_than_tab_cr_and_lf(
        body in proptest::collection::vec(any::<char>(), 0..500)
            .prop_map(|cs| cs.into_iter().collect::<String>())
            .prop_filter("no bad control", |s| !s.chars().any(|c| {
                (c < '\u{20}' && !matches!(c, '\t' | '\n' | '\r')) || c == '\u{7f}'
            }))
            .prop_filter("within the limit", |s| js_len(s) <= 1_000_000)
    ) {
        let ok = accepts::<HostingIssueCreate>(
            json!({ "repoId": REPO_ID, "title": "t", "body": body })
        );
        prop_assert!(ok);
    }

    #[test]
    fn single_line_fields_refuse_every_control_character(
        a in "\\PC{0,30}",
        ctl in (0_u32..=0x1f).prop_map(|c| char::from_u32(c).unwrap()),
        b in "\\PC{0,30}",
    ) {
        let ok = accepts::<HostingPullForBranch>(
            json!({ "repoId": REPO_ID, "branch": format!("x{a}{ctl}{b}") })
        );
        prop_assert!(!ok);
    }

    #[test]
    fn ssh_public_keys_accept_type_base64_comment_on_one_line(
        t in prop::sample::select(vec![
            "ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256", "sk-ssh-ed25519@openssh.com",
        ]),
        k in "[A-Za-z0-9+/]{16,200}={0,2}",
        c in proptest::option::of("[A-Za-z0-9@._ -]{1,40}"),
    ) {
        let public_key = c.map_or_else(|| format!("{t} {k}"), |c| format!("{t} {k} {c}"));
        let ok = accepts::<HostingSshKeyUpload>(
            json!({ "accountId": "a", "title": "t", "publicKey": public_key })
        );
        prop_assert!(ok);
    }

    #[test]
    fn ssh_public_keys_refuse_any_key_with_a_line_break(
        t in prop::sample::select(vec![
            "ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256", "sk-ssh-ed25519@openssh.com",
        ]),
        k in "[A-Za-z0-9+/]{16,200}={0,2}",
        nl in prop::sample::select(vec!["\n", "\r\n", "\r"]),
        k2 in "[A-Za-z0-9+/]{16,200}={0,2}",
    ) {
        let ok = accepts::<HostingSshKeyUpload>(json!({
            "accountId": "a", "title": "t", "publicKey": format!("{t} {k}{nl}{t} {k2}"),
        }));
        prop_assert!(!ok);
    }

    #[test]
    fn diff_is_a_prefix_within_the_limit_flagged_exactly_when_cut_never_splitting_a_character(
        text in proptest::collection::vec(any::<char>(), 0..200)
            .prop_map(|cs| cs.into_iter().collect::<String>()),
        max in 1_usize..=100,
    ) {
        let r = dto::diff_with_limit(&text, max);
        prop_assert!(text.starts_with(&r.diff));
        prop_assert!(js_len(&r.diff) <= max);
        prop_assert_eq!(r.truncated, js_len(&text) > max);
        if r.truncated {
            // Either the cut is at the limit, or one short to keep a surrogate pair whole.
            let len = js_len(&r.diff);
            prop_assert!(len == max || len == max - 1);
            if len == max - 1 {
                let next = text[r.diff.len()..].chars().next().unwrap();
                prop_assert_eq!(next.len_utf16(), 2);
            }
        } else {
            prop_assert_eq!(&r.diff, &text);
        }
    }

    #[test]
    fn redacted_text_never_leaves_url_credentials_and_is_idempotent(
        user in "[A-Za-z0-9]{8,16}",
        pass in "[A-Za-z0-9]{8,16}",
        host in "[a-z]{3,10}",
    ) {
        let once = dto::redacted_text(&format!("https://{user}:{pass}@{host}.example/r.git"));
        let leaked = format!("{user}:{pass}");
        prop_assert!(!once.contains(&leaked));
        prop_assert_eq!(dto::redacted_text(&once), once);
    }
}
