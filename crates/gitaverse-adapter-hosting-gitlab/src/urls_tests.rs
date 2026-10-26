//! Port of `urls.test.ts` (each `it.each` row is its own test).

use super::*;
use crate::test_harness::{code, value};

fn id(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "h".to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

fn page(cursor: Option<&str>, per_page: Option<u32>) -> HostedPageQuery {
    HostedPageQuery {
        cursor: cursor.map(str::to_owned),
        per_page,
    }
}

fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

// --- resolveBases ---------------------------------------------------------------------------------

#[test]
fn defaults_to_https_on_the_host() {
    assert_eq!(
        value(resolve_bases("GitLab.com", None)),
        Bases {
            web: "https://gitlab.com".to_owned(),
            api: "https://gitlab.com/api/v4".to_owned(),
        }
    );
    assert_eq!(
        value(resolve_bases("git.corp:8443", None)).api,
        "https://git.corp:8443/api/v4"
    );
    assert_eq!(
        value(resolve_bases("[::1]:8080", None)).web,
        "https://[::1]:8080"
    );
}

#[test]
fn accepts_instance_roots_relative_url_roots_and_the_api_root_itself() {
    assert_eq!(
        value(resolve_bases("h", Some("https://git.corp/"))).web,
        "https://git.corp"
    );
    assert_eq!(
        value(resolve_bases("h", Some("https://git.corp/gitlab/"))).api,
        "https://git.corp/gitlab/api/v4"
    );
    assert_eq!(
        value(resolve_bases("h", Some("https://git.corp/gitlab/api/v4/"))).web,
        "https://git.corp/gitlab"
    );
    assert_eq!(
        value(resolve_bases("h", Some("http://10.0.0.5:8080"))).web,
        "http://10.0.0.5:8080"
    );
}

macro_rules! refuses_base_url {
    ($($name:ident: $base:expr;)+) => {$(
        #[test]
        fn $name() {
            assert_eq!(code(&resolve_bases("h", Some($base))), "InvalidArgument");
        }
    )+};
}

refuses_base_url! {
    refuses_base_url_not_a_url: "not a url";
    refuses_base_url_ftp_git_corp: "ftp://git.corp";
    refuses_base_url_https_user_pw_git_corp: "https://user:pw@git.corp";
    refuses_base_url_https_git_corp_x_1: "https://git.corp/?x=1";
    refuses_base_url_https_git_corp_frag: "https://git.corp/#frag";
    refuses_base_url_javascript_alert_1: "javascript:alert(1)";
}

macro_rules! refuses_host {
    ($($name:ident: $host:expr;)+) => {$(
        #[test]
        fn $name() {
            assert_eq!(code(&resolve_bases($host, None)), "InvalidArgument");
        }
    )+};
}

refuses_host! {
    refuses_host_empty: "";
    refuses_host_bad_host: "bad host";
    refuses_host_a_b: "a/b";
    refuses_host_x_at_y: "x@y";
    refuses_host_host_99999x: "host:99999x";
    refuses_host_dash_dollar: "-$";
}

#[test]
fn web_base_is_undefined_for_invalid_input() {
    assert_eq!(
        web_base("gitlab.com", None).as_deref(),
        Some("https://gitlab.com")
    );
    assert_eq!(web_base("x y", None), None);
}

// --- project paths --------------------------------------------------------------------------------

#[test]
fn encodes_nested_group_paths_into_one_segment() {
    assert_eq!(
        value(project_path(&id("a/b/c", "r.js"))),
        "projects/a%2Fb%2Fc%2Fr.js"
    );
}

#[test]
fn encodes_query_fragment_percent_and_unicode_characters() {
    assert_eq!(
        value(project_path(&id("o?x#y", "n%2F é"))),
        // encodeURIComponent('o?x#y/n%2F é')
        "projects/o%3Fx%23y%2Fn%252F%20%C3%A9"
    );
}

macro_rules! refuses_repo {
    ($($name:ident: $owner:expr, $repo:expr;)+) => {$(
        #[test]
        fn $name() {
            assert_eq!(code(&check_repo_id(&id($owner, $repo))), "InvalidArgument");
        }
    )+};
}

refuses_repo! {
    refuses_empty_owner: "", "n";
    refuses_empty_name: "o", "";
    refuses_dot_dot_owner: "..", "n";
    refuses_dot_dot_name: "o", "..";
    refuses_empty_owner_segment: "a//b", "n";
    refuses_leading_slash_owner: "/o", "n";
    refuses_trailing_slash_name: "o", "n/";
    refuses_backslash_owner: "o\\p", "n";
    refuses_nul_name: "o", "n\u{0}";
    refuses_newline_name: "o", "a\nb";
    refuses_dot_segment_owner: "a/./b", "n";
}

#[test]
fn refuses_a_name_containing_a_slash() {
    assert_eq!(code(&check_repo_id(&id("o", "a/b"))), "InvalidArgument");
}

#[test]
fn splits_a_full_path_at_the_last_slash() {
    assert_eq!(split_full_path("h", "a/b/c"), Some(id("a/b", "c")));
    assert_eq!(split_full_path("h", "solo"), None);
    assert_eq!(split_full_path("h", "/x"), None);
    assert_eq!(split_full_path("h", "x/"), None);
}

// --- withQuery ------------------------------------------------------------------------------------

#[test]
fn skips_undefined_and_empty_values_and_encodes_the_rest() {
    let query = [
        ("a", Some("1".to_owned())),
        ("b", None),
        ("c", Some(String::new())),
        ("d", Some("x y&z".to_owned())),
        ("e", Some("false".to_owned())),
    ];
    assert_eq!(with_query("p", &query), "p?a=1&d=x+y%26z&e=false");
    assert_eq!(with_query("p", &[]), "p");
}

// --- cursors and paging ---------------------------------------------------------------------------

#[test]
fn round_trips_and_rejects_foreign_cursors() {
    assert_eq!(encode_cursor(3), "p3");
    assert_eq!(decode_cursor("p3"), Some(3));
    for bad in [
        "", "p0", "p01", "3", "p-1", "p1e3", "p1000000", "P3", "p3 ", "p3\n",
    ] {
        assert_eq!(decode_cursor(bad), None, "{bad:?}");
    }
}

#[test]
fn page_params_defaults_clamps_and_reports_a_bad_cursor() {
    assert_eq!(
        value(page_params(&page(None, None))),
        PageParams {
            page: 1,
            per_page: 30
        }
    );
    assert_eq!(value(page_params(&page(None, Some(0)))).per_page, 1);
    assert_eq!(value(page_params(&page(None, Some(1000)))).per_page, 100);
    // TS `perPage: 12.9` and `NaN` have no Rust input (`per_page` is a `u32`).
    assert_eq!(value(page_params(&page(None, Some(12)))).per_page, 12);
    assert_eq!(value(page_params(&page(Some("p4"), None))).page, 4);
    assert_eq!(
        code(&page_params(&page(Some("junk"), None))),
        "InvalidArgument"
    );
}

#[test]
fn next_cursor_reads_x_next_page_strictly() {
    assert_eq!(
        next_cursor(&headers(&[("x-next-page", "2")])).as_deref(),
        Some("p2")
    );
    assert_eq!(
        next_cursor(&headers(&[("x-next-page", " 7 ")])).as_deref(),
        Some("p7")
    );
    assert_eq!(next_cursor(&headers(&[("x-next-page", "")])), None);
    assert_eq!(next_cursor(&headers(&[])), None);
    assert_eq!(next_cursor(&headers(&[("x-next-page", "0")])), None);
    assert_eq!(next_cursor(&headers(&[("x-next-page", "2; drop")])), None);
    assert_eq!(next_cursor(&headers(&[("x-next-page", "99999999")])), None);
}
