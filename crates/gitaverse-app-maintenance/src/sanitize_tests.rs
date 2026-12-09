//! Port of `maintenance/sanitize.test.ts`.

use gitaverse_kernel::Secret;
use serde_json::{Value, json};

use crate::sanitize::redact_string;
use crate::{SanitizeLimits, SanitizeOptions, home_scrubber, sanitize, truncate};

fn plain(v: &Value) -> Value {
    sanitize(v, &SanitizeOptions::default())
}

fn with_home(v: &Value, home: &str) -> Value {
    sanitize(
        v,
        &SanitizeOptions {
            home: Some(home.to_owned()),
            ..SanitizeOptions::default()
        },
    )
}

fn with_limits(v: &Value, limits: SanitizeLimits) -> Value {
    sanitize(v, &SanitizeOptions { home: None, limits })
}

// --- homeScrubber --------------------------------------------------------------------------------

#[test]
fn replaces_the_home_directory_on_path_boundaries_only() {
    let f = home_scrubber(Some("/home/ana"));
    assert_eq!(f.scrub("/home/ana/repo and /home/ana"), "~/repo and ~");
    assert_eq!(f.scrub("/home/anabel/repo"), "/home/anabel/repo");
    assert_eq!(f.scrub("cwd=\"/home/ana\""), "cwd=\"~\"");
}

#[test]
fn handles_windows_spellings_case_insensitively_with_trailing_separators() {
    let f = home_scrubber(Some("C:\\Users\\Ana\\"));
    assert_eq!(f.scrub("C:\\Users\\Ana\\repo"), "~\\repo");
    assert_eq!(f.scrub("c:/users/ana/repo"), "~/repo");
}

#[test]
fn is_the_identity_without_a_home_or_with_a_trivial_one() {
    assert_eq!(home_scrubber(None).scrub("/a/b"), "/a/b");
    assert_eq!(home_scrubber(Some("/")).scrub("/a/b"), "/a/b");
    assert_eq!(home_scrubber(Some("")).scrub("/a/b"), "/a/b");
}

#[test]
fn escapes_regular_expression_characters_in_the_home_path() {
    let f = home_scrubber(Some("/home/a.b+(c)"));
    assert_eq!(
        f.scrub("/home/a.b+(c)/x /home/aXb+(c)/x"),
        "~/x /home/aXb+(c)/x"
    );
}

// --- truncate ------------------------------------------------------------------------------------

#[test]
fn leaves_short_strings_and_cuts_long_ones_noting_the_loss() {
    assert_eq!(truncate("abc", 5), "abc");
    assert_eq!(truncate("abcdef", 3), "abc… [+3 chars]");
}

#[test]
fn never_splits_a_surrogate_pair() {
    let s = format!("a{}", "😀".repeat(3)); // 1 + 6 UTF-16 units
    let out = truncate(&s, 2);
    assert_eq!(out, "a… [+6 chars]");
}

// --- sanitize ------------------------------------------------------------------------------------

#[test]
fn normalises_minus_zero_so_the_output_round_trips_through_json() {
    assert_eq!(plain(&json!(-0.0)), json!(0));
    assert_eq!(
        serde_json::to_string(&plain(&json!({ "n": -0.0 }))).unwrap(),
        r#"{"n":0}"#
    );
}

#[test]
fn passes_plain_json_through_unchanged() {
    let v = json!({ "a": 1, "b": ["x", true, null], "c": { "d": "é😀" } });
    assert_eq!(plain(&v), v);
}

#[test]
fn redacts_secrets_by_key_by_brand_and_inside_text() {
    let branded = Secret::new("very-secret-value");
    // In GitHub's token format, built at run time so that the source holds no token (GitHub
    // reports tokens found in public repositories to their issuer).
    let token = format!("ghp_{}", "abcdefghijklmnopqrstuvwxyz0123456789");
    let out = serde_json::to_string(&plain(&json!({
        "token": token,
        "password": "hunter2hunter2",
        "nested": { "authorization": "Bearer abcdefghijklmnop" },
        "branded": branded.expose(),
        "url": "fetch https://bob:s3cr3tpass@example.com/r.git failed",
    })))
    .unwrap();
    for leak in [
        "ghp_abcdef",
        "hunter2",
        "abcdefghijklmnop",
        "very-secret",
        "s3cr3tpass",
    ] {
        assert!(!out.contains(leak), "{leak} in {out}");
    }
}

#[test]
fn scrubs_the_home_directory_in_values_and_keys() {
    let out = with_home(
        &json!({ "path": "/home/ana/repo", "/home/ana/k": 1 }),
        "/home/ana",
    );
    assert_eq!(out, json!({ "path": "~/repo", "~/k": 1 }));
}

#[test]
fn bounds_strings_arrays_keys_and_depth() {
    let out = with_limits(
        &json!({
            "s": "x".repeat(50),
            "a": [1, 2, 3, 4, 5],
            "o": { "k1": 1, "k2": 2, "k3": 3 },
            "deep": { "a": { "b": { "c": 1 } } },
        }),
        SanitizeLimits {
            max_string: 10,
            max_array: 2,
            max_keys: 2,
            max_depth: 3,
            ..SanitizeLimits::default()
        },
    );
    let deep = with_limits(
        &json!({ "a": { "b": { "c": 1 } } }),
        SanitizeLimits {
            max_depth: 2,
            ..SanitizeLimits::default()
        },
    );
    let out = out.as_object().unwrap();
    // Keys are visited in sorted order (`serde_json::Map`), TS in insertion order: `a` and
    // `deep` are kept here.
    assert_eq!(out["a"], json!([1, 2, "[+3 more]"]));
    assert_eq!(out.len(), 3); // two keys and the marker
    assert_eq!(out["…"], json!("[+more keys]"));
    assert!(serde_json::to_string(&deep).unwrap().contains("too deep"));
    let s = with_limits(
        &json!({ "s": "x".repeat(50) }),
        SanitizeLimits {
            max_string: 10,
            ..SanitizeLimits::default()
        },
    );
    assert_eq!(s["s"], json!(format!("{}… [+40 chars]", "x".repeat(10))));
}

#[test]
fn handles_shared_values() {
    // TS `handles cycles, shared references, and a __proto__ key`: JSON values are trees (no
    // cycles) without prototypes, so the shared values and the `__proto__` key as plain data
    // apply.
    let shared = json!({ "x": 1 });
    assert_eq!(
        plain(&json!({ "p": shared, "q": shared })),
        json!({ "p": { "x": 1 }, "q": { "x": 1 } })
    );
    let evil: Value = serde_json::from_str(r#"{"__proto__": {"polluted": true}}"#).unwrap();
    assert_eq!(plain(&evil), json!({ "__proto__": { "polluted": true } }));
}

#[test]
fn bounds_the_total_work_on_a_wide_graph() {
    // 1 + 50 + 2 500 + 125 000 containers, more than the default 50 000.
    let leaf = json!({ "v": 1 });
    let layer = |child: &Value| Value::Array(vec![child.clone(); 50]);
    let g = layer(&layer(&layer(&leaf)));
    let out = serde_json::to_string(&with_limits(
        &g,
        SanitizeLimits {
            max_depth: 10,
            ..SanitizeLimits::default()
        },
    ))
    .unwrap();
    assert!(out.contains("too large"));
}

#[test]
fn keeps_unicode_and_crlf_text_intact() {
    assert_eq!(
        plain(&json!("línea1\r\nlínea2 😀")),
        json!("línea1\r\nlínea2 😀")
    );
}

#[test]
fn redacts_well_known_token_formats_and_assignments_in_free_text() {
    // Tokens in GitHub's and GitLab's formats and AWS's documented example key id, built at run
    // time so that the source holds none (GitHub reports them to their issuers once the
    // repository is public).
    let github = format!("ghp_{}", "0123456789abcdefghijklmnopqrstuvwxyz");
    let gitlab = format!("glpat-{}", "abcdefghijklmnopqrst");
    let aws = format!("AKIA{}", "IOSFODNN7EXAMPLE");
    let text = [
        format!("using {github} now"),
        gitlab,
        "password=hunter2 and token: \"abc def\" and API_KEY = zzz".to_owned(),
        aws,
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijk".to_owned(),
    ]
    .join("\n");
    let out = redact_string(&text);
    for leak in [
        "ghp_0123",
        "glpat-abc",
        "hunter2",
        "abc def",
        "zzz",
        "AKIAIOS",
        "eyJhbGci",
    ] {
        assert!(!out.contains(leak), "{leak} in {out}");
    }
    assert!(out.contains("password=[REDACTED]"));
    assert!(out.contains("using [REDACTED] now"));
}

#[test]
fn does_not_mangle_ordinary_words_that_merely_contain_a_keyword() {
    assert_eq!(
        redact_string("secretary tokenizer passwords-policy"),
        "secretary tokenizer passwords-policy"
    );
}

#[test]
fn redact_string_redacts_bearer_tokens() {
    assert!(
        !redact_string("Authorization: Bearer abcdefghijklmnopqrstuv")
            .contains("abcdefghijklmnopqrstuv")
    );
}

// --- Rust-only -----------------------------------------------------------------------------------

#[test]
fn credential_keys_keep_null_and_empty_values() {
    assert_eq!(
        plain(&json!({ "token": null, "password": "", "secret": 5 })),
        json!({ "token": null, "password": "", "secret": "[REDACTED]" })
    );
}

#[test]
fn containers_past_the_kernel_redaction_depth_are_truncated() {
    let mut v = json!(1);
    for _ in 0..20 {
        v = json!([v]);
    }
    let out = with_limits(
        &v,
        SanitizeLimits {
            max_depth: 30,
            ..SanitizeLimits::default()
        },
    );
    assert!(
        serde_json::to_string(&out)
            .unwrap()
            .contains("\"[Truncated]\"")
    );
}
