//! Port of `config.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use super::*;
use crate::test_util::{code, fail, val};

fn id(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "h".to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

// --- resolveEndpoints -------------------------------------------------------------------------

#[test]
fn derives_https_host_api_v1_without_a_base_url() {
    assert_eq!(
        val(resolve_endpoints("Codeberg.ORG", None)),
        Endpoints {
            api: "https://codeberg.org/api/v1".to_owned(),
            web: "https://codeberg.org".to_owned(),
            origin: "https://codeberg.org".to_owned(),
        }
    );
    assert_eq!(
        val(resolve_endpoints("git.example.test:8443", None)).api,
        "https://git.example.test:8443/api/v1"
    );
    assert_eq!(
        val(resolve_endpoints("git.example.test.", None)).api,
        "https://git.example.test/api/v1"
    );
}

#[test]
fn accepts_web_and_api_base_urls_sub_paths_http_and_ports() {
    let r = |base: &str| val(resolve_endpoints("h", Some(base)));
    assert_eq!(r("https://g.test/").api, "https://g.test/api/v1");
    assert_eq!(r("https://g.test/api/v1").api, "https://g.test/api/v1");
    assert_eq!(r("https://g.test/api/v1/").web, "https://g.test");
    assert_eq!(r("https://g.test/api/swagger").web, "https://g.test");
    assert_eq!(
        r("https://g.test/gitea//").api,
        "https://g.test/gitea/api/v1"
    );
    assert_eq!(r("https://g.test/gitea/api/v1").web, "https://g.test/gitea");
    assert_eq!(r("http://10.0.0.5:3000").origin, "http://10.0.0.5:3000");
    assert_eq!(r("https://G.TEST/Git").web, "https://g.test/Git");
}

#[test]
fn rejects_bad_hosts_and_base_urls() {
    for host in ["", " ", "a b", "a/b", "a@b", "a?b", "a#b", "a\\b"] {
        assert_eq!(
            code(&resolve_endpoints(host, None)),
            "InvalidArgument",
            "{host}"
        );
    }
    for base in [
        "nope",
        "ftp://x",
        "file:///etc",
        "javascript:alert(1)",
        "https://u:p@g.test",
    ] {
        assert_eq!(
            code(&resolve_endpoints("h", Some(base))),
            "InvalidArgument",
            "{base}"
        );
    }
}

#[test]
fn never_echoes_credentials_from_a_rejected_base_url() {
    let e = fail(resolve_endpoints("h", Some("https://user:hunter2@g.test")));
    let json = serde_json::to_string(&e).unwrap();
    assert!(!json.contains("hunter2"), "{json}");
}

// --- normalizeHost ----------------------------------------------------------------------------

#[test]
fn normalize_host_lower_cases_trims_and_drops_trailing_dots() {
    assert_eq!(normalize_host(" Git.Example.TEST "), "git.example.test");
    assert_eq!(normalize_host("a.b."), "a.b");
    assert_eq!(normalize_host("a.b.:3000"), "a.b:3000");
}

// --- repoPath ---------------------------------------------------------------------------------

#[test]
fn repo_path_encodes_each_segment() {
    assert_eq!(val(repo_path(&id("o", "n"))), "o/n");
    assert_eq!(
        val(repo_path(&id("My.Org_1-x", ".profile"))),
        "My.Org_1-x/.profile"
    );
}

#[test]
fn repo_path_rejects_separators_dots_only_spaces_unicode_control_characters_and_long_names() {
    let long = "x".repeat(256);
    let bad = [
        "", ".", "..", "...", "a/b", "a\\b", "a b", "a%2fb", "a?b", "a#b", "é", "a\0b", "a\nb",
        &long,
    ];
    for s in bad {
        assert_eq!(code(&repo_path(&id(s, "n"))), "InvalidArgument", "{s:?}");
        assert_eq!(code(&repo_path(&id("o", s))), "InvalidArgument", "{s:?}");
        assert_eq!(code(&check_owner(s)), "InvalidArgument", "{s:?}");
    }
}

// --- input validators -------------------------------------------------------------------------

#[test]
fn input_validators_logins() {
    for l in ["ann", "a_b", "a.b-c", "_x", "X9"] {
        assert!(valid_login(l), "{l}");
    }
    let long = "x".repeat(256);
    for l in [
        "", "-a", ".a", "a b", "a/b", "a&b", "a=b", "é", &long, "a\nb",
    ] {
        assert!(!valid_login(l), "{l:?}");
        assert_eq!(code(&check_login(l, "user")), "InvalidArgument");
    }
    assert_eq!(val(check_login("ok", "user")), "ok");
}

#[test]
fn input_validators_numbers() {
    assert_eq!(val(check_number(1)), 1);
    // TS also refuses -1, 0.5, NaN and Infinity, which `u64` cannot hold.
    for n in [0, 1 << 53] {
        assert_eq!(code(&check_number(n)), "InvalidArgument", "{n}");
    }
    assert_eq!(val(check_number(MAX_SAFE_INTEGER)), MAX_SAFE_INTEGER);
}

#[test]
fn input_validators_refs_and_branches() {
    for r in ["main", "feature/x", "release-1.0", "ünï", "a@b"] {
        assert_eq!(val(check_ref(r)), r);
        assert_eq!(val(check_branch(r)), r);
    }
    let long = "x".repeat(1025);
    for r in [
        "", "a b", "a..b", "/a", "a/", "a~1", "a^", "a:b", "a?b", "a*", "a[", "a\\b", "a\tb",
        "a\0", &long,
    ] {
        assert_eq!(code(&check_ref(r)), "InvalidArgument", "{r:?}");
    }
}

#[test]
fn input_validators_encode_path_keeps_slashes_and_encodes_the_rest() {
    assert_eq!(encode_path("a b/c#d/é"), "a%20b/c%23d/%C3%A9");
    assert_eq!(encode_path("plain"), "plain");
}

#[test]
fn input_validators_clamp_per_page() {
    assert_eq!(clamp_per_page(None), 30);
    // TS NaN, Infinity, -5 and 5.9 have no `u32` counterpart.
    assert_eq!(clamp_per_page(Some(0)), 1);
    assert_eq!(clamp_per_page(Some(5)), 5);
    assert_eq!(clamp_per_page(Some(1000)), 100);
}

#[test]
fn input_validators_parse_cursor() {
    assert_eq!(val(parse_cursor(None)), 1);
    assert_eq!(val(parse_cursor(Some("12"))), 12);
    for c in [
        "",
        "0",
        "01",
        "-1",
        "1.5",
        "a",
        "1234567",
        " 1",
        "http://evil",
    ] {
        assert_eq!(code(&parse_cursor(Some(c))), "InvalidArgument", "{c}");
    }
}
