//! Port of `urls.test.ts` and `urls.prop.test.ts`.

use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;

use super::*;
use crate::util::truncate;

fn root_of(host: &str, base: Option<&str>) -> String {
    resolve_server_base(host, base).unwrap().root
}

fn q(pairs: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
        .collect()
}

fn id(host: &str, owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: host.to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

// --- resolveServerBase ----------------------------------------------------------------------

#[test]
fn resolve_server_base_host_plus_base_gives_root() {
    let cases: [(&str, Option<&str>, &str); 13] = [
        ("git.example", None, "https://git.example"),
        ("git.example", Some(""), "https://git.example"),
        ("git.example:8443", None, "https://git.example:8443"),
        ("h", Some("https://git.example/"), "https://git.example"),
        (
            "h",
            Some("https://git.example/bitbucket"),
            "https://git.example/bitbucket",
        ),
        (
            "h",
            Some("https://git.example/bitbucket///"),
            "https://git.example/bitbucket",
        ),
        (
            "h",
            Some("https://git.example/bitbucket/rest/api/1.0"),
            "https://git.example/bitbucket",
        ),
        (
            "h",
            Some("https://git.example/bitbucket/rest/api/latest/"),
            "https://git.example/bitbucket",
        ),
        ("h", Some("https://git.example/rest"), "https://git.example"),
        (
            "h",
            Some("http://git.example:7990"),
            "http://git.example:7990",
        ),
        (
            "h",
            Some("https://user:pw@git.example/x"),
            "https://git.example/x",
        ),
        (
            "h",
            Some("  https://GIT.example/x  "),
            "https://git.example/x",
        ),
        (
            "h",
            Some("https://git.example//a//b"),
            "https://git.example/a/b",
        ),
    ];
    for (host, base, root) in cases {
        assert_eq!(root_of(host, base), root, "{host} + {base:?}");
    }
}

#[test]
fn resolve_server_base_rejects_bad_urls() {
    for base in [
        "not a url",
        "ftp://git.example",
        "file:///etc/passwd",
        "javascript:alert(1)",
    ] {
        let r = resolve_server_base("h", Some(base));
        assert_eq!(r.unwrap_err().code(), ErrorCode::InvalidArgument, "{base}");
    }
}

#[test]
fn never_keeps_credentials_from_the_base_url() {
    assert!(!root_of("h", Some("https://u:secret-pw@x.example/p")).contains("secret-pw"));
}

// --- familyUrl and queryString ----------------------------------------------------------------

#[test]
fn builds_the_rest_families_below_the_context_path() {
    let root = "https://h/ctx";
    assert_eq!(
        family_url(root, ApiFamily::Api, "/repos"),
        "https://h/ctx/rest/api/1.0/repos"
    );
    assert_eq!(
        family_url(root, ApiFamily::Ssh, "/keys"),
        "https://h/ctx/rest/ssh/1.0/keys"
    );
    assert_eq!(
        family_url(root, ApiFamily::Build, "/commits/x"),
        "https://h/ctx/rest/build-status/1.0/commits/x"
    );
    assert_eq!(
        family_url(root, ApiFamily::BranchUtils, "/b"),
        "https://h/ctx/rest/branch-utils/1.0/b"
    );
    assert_eq!(
        family_url(root, ApiFamily::Root, "/plugins/x"),
        "https://h/ctx/plugins/x"
    );
}

#[test]
fn encodes_values_skips_undefined() {
    assert_eq!(query_string(&[]), "");
    assert_eq!(query_string(&q(&[("a", None)])), "");
    assert_eq!(
        query_string(&q(&[
            ("q", Some("a b&c=d")),
            ("n", Some("3")),
            ("u", None),
            ("role.1", Some("X"))
        ])),
        "?q=a%20b%26c%3Dd&n=3&role.1=X"
    );
    assert_eq!(
        query_string(&q(&[("q", Some("ü日"))])),
        "?q=%C3%BC%E6%97%A5"
    );
}

// --- validSegment and repoPath ----------------------------------------------------------------

#[test]
fn valid_segment_accepts() {
    for s in ["PRJ", "~jdoe", "my.repo", "ü", "a b"] {
        assert!(valid_segment(s), "{s}");
    }
}

#[test]
fn valid_segment_rejects() {
    let long = "x".repeat(256);
    for s in [
        "",
        ".",
        "..",
        "a/b",
        "a\\b",
        "a\nb",
        "a\u{0}",
        long.as_str(),
    ] {
        assert!(!valid_segment(s), "{s:?}");
    }
}

#[test]
fn encodes_the_repository_path() {
    assert_eq!(
        repo_path(&id("h", "~jdoe", "my repo")).unwrap(),
        "/projects/~jdoe/repos/my%20repo"
    );
}

#[test]
fn refuses_injection_through_owner_or_name() {
    for i in [
        id("h", "../x", "a"),
        id("h", "A", "a/../../b"),
        id("h", "A?x=1", ".."),
    ] {
        match repo_path(&i) {
            Ok(p) => assert!(!p.contains("..") && !p.contains('?'), "{p}"),
            Err(e) => assert_eq!(e.code(), ErrorCode::InvalidArgument),
        }
    }
}

// --- stripUserinfo / sameServerHost -----------------------------------------------------------

#[test]
fn removes_user_and_password() {
    assert_eq!(
        strip_userinfo("https://ann:pw@h:8443/scm/a/b.git"),
        "https://h:8443/scm/a/b.git"
    );
    assert_eq!(
        strip_userinfo("ssh://git@h:7999/a/b.git"),
        "ssh://h:7999/a/b.git"
    );
    assert_eq!(strip_userinfo("https://h/x"), "https://h/x");
    assert_eq!(strip_userinfo("not a url"), "not a url");
}

#[test]
fn compares_hosts_without_ports_and_case() {
    assert!(same_server_host("Git.Example:7999", "git.example:8443"));
    assert!(same_server_host("git.example.", "git.example"));
    assert!(same_server_host("[::1]:7999", "[::1]"));
    assert!(!same_server_host("a.example", "b.example"));
}

// --- parseDcRemotePath ------------------------------------------------------------------------

fn p(path: &str, scheme: RemoteScheme) -> Option<HostedRepoId> {
    parse_dc_remote_path(&RemotePathInput {
        host: "h".to_owned(),
        path: path.to_owned(),
        scheme,
    })
}

#[test]
fn reads_scm_key_slug_over_https_with_and_without_a_context_path() {
    assert_eq!(
        p("scm/PRJ/app", RemoteScheme::Https),
        Some(id("h", "PRJ", "app"))
    );
    assert_eq!(
        p("bitbucket/scm/PRJ/app", RemoteScheme::Https),
        Some(id("h", "PRJ", "app"))
    );
    assert_eq!(
        p("a/b/SCM/~jdoe/app", RemoteScheme::Http),
        Some(id("h", "~jdoe", "app"))
    );
}

#[test]
fn reads_key_slug_over_ssh_and_git() {
    assert_eq!(p("PRJ/app", RemoteScheme::Ssh), Some(id("h", "PRJ", "app")));
    assert_eq!(
        p("~jdoe/app", RemoteScheme::Git),
        Some(id("h", "~jdoe", "app"))
    );
}

#[test]
fn paths_that_are_not_a_repository() {
    for (path, scheme) in [
        ("PRJ/app", RemoteScheme::Https),
        ("scm/PRJ", RemoteScheme::Https),
        ("scm/PRJ/app/extra", RemoteScheme::Https),
        ("x/PRJ/app", RemoteScheme::Https),
        ("a/b/c", RemoteScheme::Ssh),
        ("app", RemoteScheme::Ssh),
        ("scm//app", RemoteScheme::Https),
        ("scm/../app", RemoteScheme::Https),
    ] {
        assert_eq!(p(path, scheme), None, "{path} over {scheme:?}");
    }
}

// --- properties (urls.prop.test.ts) -----------------------------------------------------------

fn arb_scheme() -> impl Strategy<Value = RemoteScheme> {
    prop_oneof![
        Just(RemoteScheme::Https),
        Just(RemoteScheme::Http),
        Just(RemoteScheme::Ssh),
        Just(RemoteScheme::Git),
    ]
}

fn arb_seg() -> impl Strategy<Value = String> {
    "[A-Za-z0-9._~-]{1,20}".prop_filter("not a dot segment", |s| s != "." && s != "..")
}

/// `fc.webUrl({ validSchemes: ['http', 'https'] })`, roughly: host labels, an optional port, a
/// path of URL-safe and some escaped characters, an optional query.
fn arb_web_url(schemes: &'static [&'static str]) -> impl Strategy<Value = String> {
    (
        proptest::sample::select(schemes),
        proptest::collection::vec("[a-z0-9]([a-z0-9-]{0,8}[a-z0-9])?", 1..4),
        proptest::option::of(1u16..65535),
        proptest::collection::vec("[A-Za-z0-9._~!$&'()*+,;=:@%-]{0,8}", 0..5),
        proptest::option::of("[a-z0-9=&]{0,10}"),
    )
        .prop_map(|(scheme, labels, port, path, query)| {
            let port = port.map(|p| format!(":{p}")).unwrap_or_default();
            let path = path.iter().fold(String::new(), |mut acc, s| {
                acc.push('/');
                acc.push_str(s);
                acc
            });
            let query = query.map(|q| format!("?{q}")).unwrap_or_default();
            format!("{scheme}://{}{port}{path}{query}", labels.join("."))
        })
}

proptest! {
    #[test]
    fn parse_dc_remote_path_never_panics_and_only_returns_valid_segments(
        path in ".*",
        scheme in arb_scheme(),
    ) {
        if let Some(id) = p(&path, scheme) {
            prop_assert!(valid_segment(&id.owner));
            prop_assert!(valid_segment(&id.name));
        }
    }

    #[test]
    fn scm_paths_round_trip(
        k in arb_seg(),
        n in arb_seg(),
        ctx in proptest::collection::vec(
            arb_seg().prop_filter("not scm", |s| s.to_lowercase() != "scm"),
            0..=2,
        ),
    ) {
        let mut segs = ctx.clone();
        segs.extend(["scm".to_owned(), k.clone(), n.clone()]);
        prop_assert_eq!(p(&segs.join("/"), RemoteScheme::Https), Some(id("h", &k, &n)));
    }

    #[test]
    fn repo_path_output_has_exactly_the_fixed_structure_whatever_the_id(
        owner in ".*",
        name in ".*",
    ) {
        if let Ok(path) = repo_path(&id("h", &owner, &name)) {
            let rest = path.strip_prefix("/projects/").unwrap();
            let (key, slug) = rest.split_once("/repos/").unwrap();
            for part in [key, slug] {
                prop_assert!(!part.is_empty());
                prop_assert!(!part.contains(['/', '?', '#']), "{}", path);
            }
        }
    }

    #[test]
    fn query_string_round_trips_through_url_search_params(
        rec in proptest::collection::btree_map("[a-z.0-9]{1,8}", ".*", 0..6),
    ) {
        let pairs: Vec<(String, Option<String>)> =
            rec.iter().map(|(k, v)| (k.clone(), Some(v.clone()))).collect();
        let qs = query_string(&pairs);
        let parsed: Vec<(String, String)> =
            url::form_urlencoded::parse(qs.trim_start_matches('?').as_bytes())
                .into_owned()
                .collect();
        for (k, v) in &rec {
            let got = parsed.iter().find(|(pk, _)| pk == k).map(|(_, pv)| pv);
            prop_assert_eq!(got, Some(v));
        }
    }

    #[test]
    fn resolve_server_base_is_idempotent_on_its_own_root(url in arb_web_url(&["http", "https"])) {
        if let Ok(first) = resolve_server_base("h", Some(&url)) {
            let second = resolve_server_base("h", Some(&first.root)).unwrap();
            prop_assert_eq!(&second, &first);
            prop_assert!(!first.root.ends_with('/'));
        }
    }

    #[test]
    fn strip_userinfo_output_carries_no_credentials(
        url in arb_web_url(&["https", "ssh"]),
        pw in "[a-z]{3,8}",
    ) {
        let with_creds = url.replacen("://", &format!("://u:{pw}@"), 1);
        let out = strip_userinfo(&with_creds);
        if let Ok(u) = Url::parse(&out) {
            prop_assert_eq!(u.username(), "");
            prop_assert_eq!(u.password(), None);
        }
    }

    #[test]
    fn truncate_keeps_at_most_max_units_plus_the_ellipsis_and_never_splits_a_pair(
        s in ".*",
        max in 1usize..=40,
    ) {
        let t = truncate(&s, max);
        prop_assert!(utf16_len(&t) <= max + 1);
        if t != s {
            let body = t.strip_suffix('…').unwrap();
            prop_assert!(s.starts_with(body));
        }
    }
}
