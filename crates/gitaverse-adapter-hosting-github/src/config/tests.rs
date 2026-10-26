//! Port of `config.test.ts` and `config.prop.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use gitaverse_hosting_common::js::encode_uri_component;
use proptest::prelude::*;

use super::*;
use crate::test_util::render;

fn eps(host: &str, base: Option<&str>) -> Endpoints {
    resolve_endpoints(host, base).unwrap_or_else(|e| panic!("unexpected Err {:?}", e.code()))
}

fn id(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "github.com".to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

// ---- resolveEndpoints ------------------------------------------------------------------------

#[test]
fn github_com_and_its_aliases_use_api_github_com() {
    for h in [
        "github.com",
        "GitHub.com",
        "www.github.com",
        "api.github.com",
        "github.com.",
    ] {
        assert_eq!(
            eps(h, None),
            Endpoints {
                rest: "https://api.github.com".to_owned(),
                graphql: "https://api.github.com/graphql".to_owned(),
                web: "https://github.com".to_owned(),
                origin: "https://api.github.com".to_owned(),
            },
            "{h}"
        );
    }
}

#[test]
fn github_enterprise_cloud_with_data_residency_uses_api_host() {
    let e = eps("octocorp.ghe.com", None);
    assert_eq!(e.rest, "https://api.octocorp.ghe.com");
    assert_eq!(e.graphql, "https://api.octocorp.ghe.com/graphql");
    assert_eq!(e.web, "https://octocorp.ghe.com");
}

#[test]
fn github_enterprise_server_uses_api_v3_and_api_graphql_on_the_host() {
    let e = eps("ghe.example.com:8443", None);
    assert_eq!(e.rest, "https://ghe.example.com:8443/api/v3");
    assert_eq!(e.graphql, "https://ghe.example.com:8443/api/graphql");
    assert_eq!(e.origin, "https://ghe.example.com:8443");
}

#[test]
fn base_url_gives_rest_base() {
    for (base, rest) in [
        ("https://ghe.example.com", "https://ghe.example.com/api/v3"),
        ("https://ghe.example.com/", "https://ghe.example.com/api/v3"),
        (
            "https://ghe.example.com/api/v3",
            "https://ghe.example.com/api/v3",
        ),
        (
            "https://ghe.example.com/api/v3///",
            "https://ghe.example.com/api/v3",
        ),
        (
            "https://ghe.example.com/api/graphql",
            "https://ghe.example.com/api/v3",
        ),
        (
            "https://ghe.example.com/git/api/v3",
            "https://ghe.example.com/git/api/v3",
        ),
        (
            "https://ghe.example.com/git",
            "https://ghe.example.com/git/api/v3",
        ),
        ("http://127.0.0.1:3000", "http://127.0.0.1:3000/api/v3"),
    ] {
        assert_eq!(eps("ghe.example.com", Some(base)).rest, rest, "{base}");
    }
}

#[test]
fn a_base_url_for_api_github_com_uses_the_graphql_form() {
    let e = eps("github.com", Some("https://api.github.com"));
    assert_eq!(e.graphql, "https://api.github.com/graphql");
    assert_eq!(e.web, "https://github.com");
}

#[test]
fn a_base_url_for_api_x_ghe_com_derives_the_web_origin() {
    let e = eps("x.ghe.com", Some("https://api.x.ghe.com"));
    assert_eq!(e.web, "https://x.ghe.com");
    assert_eq!(e.graphql, "https://api.x.ghe.com/graphql");
}

#[test]
fn rejects_base_url() {
    for base in [
        "ftp://ghe.example.com",
        "not a url",
        "https://user:pw@ghe.example.com",
        "file:///etc",
    ] {
        let e = resolve_endpoints("ghe.example.com", Some(base)).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{base}");
    }
}

#[test]
fn rejects_host() {
    for h in [
        "",
        "a b",
        "host/path",
        "user@host",
        "host?x",
        "host#x",
        "a\\b",
    ] {
        assert!(resolve_endpoints(h, None).is_err(), "{h:?}");
    }
}

#[test]
fn never_puts_credentials_of_a_rejected_base_url_into_the_error() {
    let e =
        resolve_endpoints("x.example.com", Some("https://user:hunter2@x.example.com")).unwrap_err();
    assert!(!serde_json::to_string(&e).unwrap().contains("hunter2"));
}

// ---- host helpers ----------------------------------------------------------------------------

#[test]
fn normalizes_and_classifies_hosts() {
    assert_eq!(normalize_host("  GitHub.COM. "), "github.com");
    assert!(is_dot_com("ssh.github.com"));
    assert!(!is_dot_com("gist.github.com"));
    assert!(is_ghe_cloud("a.ghe.com"));
    assert!(!is_ghe_cloud("ghe.com"));
}

// ---- repoPath --------------------------------------------------------------------------------

#[test]
fn encodes_and_joins_owner_and_name() {
    assert_eq!(repo_path(&id("acme", "app.js")).unwrap(), "acme/app.js");
}

#[test]
fn rejects_owner_name() {
    for (owner, name) in [
        ("", "app"),
        ("ac/me", "app"),
        ("..", "app"),
        ("acme", ".."),
        ("acme", "."),
        ("acme", ""),
        ("acme", "a/b"),
        ("acme", "a b"),
        ("acme", "app?x=1"),
        ("acme", "app#frag"),
        ("acme", "%2e%2e"),
        ("-acme", "app"),
        ("acme..evil", "app"),
        ("acme.", "app"),
        ("acmé", "app"),
        ("acme", "app\n"),
    ] {
        let e = repo_path(&id(owner, name)).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{owner:?} {name:?}");
    }
}

#[test]
fn accepts_dots_dashes_and_underscores() {
    assert!(repo_path(&id("my-org", ".github")).is_ok());
    assert!(repo_path(&id("a1", "my_repo-2.0")).is_ok());
}

// ---- logins, numbers, refs -------------------------------------------------------------------

#[test]
fn valid_login_accepts_and_refuses() {
    for ok in ["octocat", "a", "dependabot[bot]", "a-b-c", "X9"] {
        assert!(valid_login(ok), "{ok}");
    }
    let long = "x".repeat(101);
    for bad in ["", "-a", "a b", "a\nb", "a:b", "a\"b", "a/b", &long, "é"] {
        assert!(!valid_login(bad), "{bad:?}");
    }
}

#[test]
fn check_login_names_the_purpose() {
    let e = check_login("a b", "reviewer").unwrap_err();
    assert!(render(&e).contains("reviewer"));
}

#[test]
fn check_number_accepts_positive_safe_integers_only() {
    assert!(check_number(1).is_ok());
    assert!(check_number(MAX_SAFE_INTEGER).is_ok());
    // TS also refuses -1, 1.5, NaN and Infinity, which a `u64` cannot hold.
    for n in [0, 1 << 60, MAX_SAFE_INTEGER + 1] {
        assert!(check_number(n).is_err(), "{n}");
    }
}

#[test]
fn check_ref_refuses_control_chars_spaces_traversal_and_git_illegal_characters() {
    let max = "a".repeat(1024);
    for ok in [
        "main",
        "feature/x",
        "release-1.0",
        "ünï",
        &max,
        "6dcb09b5b57875f334f61aebed695e2e4193db5e",
    ] {
        assert!(check_ref(ok).is_ok(), "{ok}");
    }
    let too_long = "a".repeat(1025);
    for bad in [
        "", "a b", "a\tb", "a\nb", "a..b", "/a", "a/", "a~1", "a^", "a:b", "a?b", "a*b", "a[b",
        "a\\b", "a\u{0}b", &too_long,
    ] {
        assert!(check_ref(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn encode_path_encodes_each_segment_and_keeps_slashes() {
    assert_eq!(encode_path("feature/a b/c#d"), "feature/a%20b/c%23d");
    assert_eq!(encode_path("ünï"), "%C3%BCn%C3%AF");
}

// ---- paging inputs ---------------------------------------------------------------------------

#[test]
fn clamps_per_page_to_1_100_with_default_30() {
    assert_eq!(clamp_per_page(None), 30);
    assert_eq!(clamp_per_page(Some(0)), 1);
    assert_eq!(clamp_per_page(Some(500)), 100);
    assert_eq!(clamp_per_page(Some(10)), 10);
    // TS also maps -5, 10.9, NaN and Infinity, which a `u32` cannot hold.
}

#[test]
fn parses_cursors_as_page_numbers_only() {
    assert_eq!(parse_cursor(None).unwrap(), 1);
    assert_eq!(parse_cursor(Some("12")).unwrap(), 12);
    for bad in [
        "0",
        "-1",
        "1.5",
        "abc",
        "https://evil.example/?page=2",
        "1234567",
        "",
        " 2",
    ] {
        assert!(parse_cursor(Some(bad)).is_err(), "{bad:?}");
    }
}

// ---- config properties (config.prop.test.ts) -------------------------------------------------

/// `decodeURIComponent` of a segment produced by `encodeURIComponent`.
fn decode_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
            out.push(u8::from_str_radix(hex, 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn web_url() -> impl Strategy<Value = String> {
    (
        prop_oneof![Just("http"), Just("https")],
        "[a-z][a-z0-9-]{0,10}(\\.[a-z][a-z0-9-]{0,8}){0,3}",
        proptest::option::of(1u16..65535),
        "(/[A-Za-z0-9._~%!$&'()*+,;=:@-]{0,8}){0,4}/?",
        proptest::option::of("[A-Za-z0-9=&]{0,10}"),
    )
        .prop_map(|(scheme, host, port, path, query)| {
            let port = port.map(|p| format!(":{p}")).unwrap_or_default();
            let query = query.map(|q| format!("?{q}")).unwrap_or_default();
            format!("{scheme}://{host}{port}{path}{query}")
        })
}

proptest! {
    #[test]
    fn repo_path_output_never_has_more_than_one_slash_or_a_dot_segment(
        owner in any::<String>(),
        name in any::<String>(),
    ) {
        if let Ok(p) = repo_path(&id(&owner, &name)) {
            let parts: Vec<&str> = p.split('/').collect();
            prop_assert_eq!(parts.len(), 2);
            prop_assert!(parts.iter().all(|s| *s != "." && *s != ".." && !s.is_empty()));
            prop_assert!(p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._%-/".contains(&b)));
        }
    }

    #[test]
    fn repo_path_accepts_names_of_the_allowed_alphabet(
        owner in "[A-Za-z0-9][A-Za-z0-9_-]{0,20}",
        name in "[A-Za-z0-9._-]{1,20}",
    ) {
        prop_assume!(name != "." && name != "..");
        prop_assert_eq!(repo_path(&id(&owner, &name)).unwrap(), format!("{owner}/{name}"));
    }

    #[test]
    fn encode_path_round_trips_through_decode_uri_component_per_segment(
        segments in proptest::collection::vec(any::<String>(), 1..=5),
    ) {
        let clean: Vec<String> = segments.iter().map(|s| s.replace('/', "_")).collect();
        let enc = encode_path(&clean.join("/"));
        let decoded: Vec<String> = enc.split('/').map(decode_component).collect();
        prop_assert_eq!(&decoded, &clean);
        prop_assert!(!enc.chars().any(|c| c.is_whitespace() || c == '?' || c == '#'));
        for s in &clean {
            prop_assert_eq!(encode_uri_component(s), encode_path(s));
        }
    }

    #[test]
    fn accepted_refs_never_contain_characters_that_break_a_url_path_or_search_query(
        reference in any::<String>(),
    ) {
        if check_ref(&reference).is_ok() {
            prop_assert!(!reference.chars().any(|c| is_js_whitespace(c)
                || matches!(c, ':' | '?' | '*' | '[' | '\\' | '^' | '~')));
        }
    }

    #[test]
    fn parse_cursor_accepts_exactly_canonical_page_numbers(s in any::<String>(), n in 1u32..=999_999) {
        if let Ok(page) = parse_cursor(Some(&s)) {
            prop_assert_eq!(page.to_string(), s);
        }
        prop_assert_eq!(parse_cursor(Some(&n.to_string())).unwrap(), n);
    }

    #[test]
    fn resolve_endpoints_never_throws_and_keeps_every_url_inside_one_origin(
        host in any::<String>(),
        base in proptest::option::of(web_url()),
    ) {
        if let Ok(e) = resolve_endpoints(&host, base.as_deref()) {
            let inside = format!("{}/", e.origin);
            prop_assert!(e.rest.starts_with(&inside) || e.rest == e.origin, "{:?}", e);
            prop_assert!(e.graphql.starts_with(&inside), "{:?}", e);
        }
    }
}
