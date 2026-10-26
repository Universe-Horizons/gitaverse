//! Port of `remote/internal/validate.test.ts`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gitaverse_kernel::{ErrorCode, REDACTED, Secret};
use gitaverse_ports::ProxySettings;

use super::*;

fn reason(e: &AppError) -> Option<&str> {
    e.details().get("reason").and_then(DetailValue::as_str)
}

#[test]
fn every_constant_pattern_compiles() {
    for re in [
        &HELPER_TRANSPORT,
        &USERINFO,
        &SSH_SCHEME,
        &URL_WITH_USERINFO,
        &PROXY_URL,
    ] {
        assert!(re.is_some());
    }
}

// checkRemoteName

#[test]
fn accepts_git_remote_names_including_dots_slashes_and_unicode() {
    for n in ["origin", "up-stream", "my.fork", "team/fork", "ünï"] {
        assert!(check_remote_name(n).is_ok(), "{n}");
    }
}

#[test]
fn refuses_empty_dash_whitespace_control_characters_and_invalid_ref_syntax() {
    let long = "x".repeat(MAX_ARG_LENGTH + 1);
    for n in [
        "", "-x", "a b", "a\tb", "a\nb", "a..b", "a:b", "a~1", "a^", "x.lock/y", "/x", "x/",
        "a@{1}", &long,
    ] {
        let e = check_remote_name(n).expect_err(n);
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{n:?}");
    }
    // TS `checkRemoteName(42)`: a non-string cannot be passed to a `&str` parameter.
}

// checkUrl

#[test]
fn accepts_transports_git_supports_and_local_paths() {
    for u in [
        "https://example.com/team/repo.git",
        "http://127.0.0.1:8080/r.git",
        "ssh://example.com:2222/repo.git",
        "git@example.com:team/repo.git",
        "git://127.0.0.1:9418/r.git",
        "file:///tmp/r.git",
        "/tmp/r.git",
        "../r.git",
        "C:\\repos\\r.git",
        "https://example.com/ünïcødé.git",
    ] {
        assert!(check_url(u).is_ok(), "{u}");
    }
}

#[test]
fn refuses_program_running_transports_dashes_control_characters_and_spaces_in_front() {
    for u in [
        "ext::sh -c touch% /tmp/pwned",
        "EXT::x",
        "fd::17",
        "-oProxyCommand=x",
        " https://x",
        "https://x\n",
        "a\u{0}b",
        "",
    ] {
        assert!(check_url(u).is_err(), "{u:?}");
    }
}

#[test]
fn refuses_userinfo_credentials_or_a_user_name_with_a_reason() {
    for u in [
        "https://user:pass@example.com/r.git",
        "https://user@example.com/r.git",
        "ssh://git:pw@example.com/r.git",
        "ssh://@example.com/r.git",
        "sshx://git@example.com/r.git",
    ] {
        let e = check_url(u).expect_err(u);
        assert_eq!(reason(&e), Some("urlUserinfo"));
        let json = serde_json::to_string(&e).expect("serialisable");
        assert!(!json.contains("pass"), "{json}");
    }
}

#[test]
fn accepts_a_bare_ssh_login_name_custom_ports_need_the_ssh_form() {
    for u in [
        "ssh://git@example.com/r.git",
        "ssh://git@example.com:7999/p/r.git",
        "git+ssh://git@example.com/r.git",
        "SSH+GIT://git@example.com/r.git",
    ] {
        assert_eq!(check_url(u).ok(), Some(u));
    }
}

#[test]
fn refuses_credential_query_parameters_and_registered_secrets() {
    let e = check_url("https://example.com/r.git?access_token=abc").expect_err("refused");
    assert_eq!(reason(&e), Some("urlSecret"));
    let s = Secret::new("fake-secret-in-url-0123456789");
    assert!(check_url(&format!("https://example.com/{}/r.git", s.expose())).is_err());
}

// checkRemoteOrUrl

#[test]
fn treats_plain_names_as_remotes_and_anything_with_colon_slash_backslash_as_a_url() {
    assert_eq!(check_remote_or_url("origin").ok(), Some("origin"));
    assert!(check_remote_or_url("/tmp/r.git").is_ok());
    assert!(check_remote_or_url("team/fork").is_ok());
    assert!(check_remote_or_url("ext::sh").is_err());
    assert!(check_remote_or_url("-x").is_err());
}

// displayUrl

#[test]
fn hides_passwords_but_keeps_user_names() {
    assert_eq!(
        display_url("https://user:pa55@example.com/r.git"),
        DisplayUrl {
            url: format!("https://user:{REDACTED}@example.com/r.git"),
            credentials: true
        }
    );
    assert_eq!(
        display_url("ssh://git@example.com/r.git"),
        DisplayUrl {
            url: "ssh://git@example.com/r.git".to_owned(),
            credentials: true
        }
    );
    assert_eq!(
        display_url("git@example.com:r.git"),
        DisplayUrl {
            url: "git@example.com:r.git".to_owned(),
            credentials: false
        }
    );
    assert_eq!(
        display_url("https://example.com/r.git?token=abc"),
        DisplayUrl {
            url: format!("https://example.com/r.git?token={REDACTED}"),
            credentials: true
        }
    );
    assert_eq!(
        display_url("https://u:p@h/x?token=abc").url,
        format!("https://u:{REDACTED}@h/x?token={REDACTED}")
    );
}

// checkRefspec

#[test]
fn accepts_fetch_and_push_refspecs() {
    let oid = "a".repeat(40);
    for s in [
        "main",
        "HEAD",
        "HEAD:refs/heads/topic",
        "+refs/heads/*:refs/remotes/origin/*",
        "refs/tags/v1:refs/tags/v1",
        ":refs/heads/gone",
        "^refs/heads/skip*",
        &oid,
        "abc1234:refs/heads/x",
        "feature/ünï",
        "refs/heads/main:",
    ] {
        assert!(check_refspec(s).is_ok(), "{s}");
    }
}

#[test]
fn refuses_malformed_refspecs() {
    for s in [
        "",
        ":",
        "-x",
        "+-x",
        "a b",
        "a:b:c",
        "refs/heads/*:refs/remotes/x",
        "a..b",
        "^a:b",
        "a\nb",
        "+",
    ] {
        assert!(check_refspec(s).is_err(), "{s:?}");
    }
}

// checkRemoteRef / checkBranchName / checkPositiveInt

#[test]
fn validates_remote_refs_optionally_with_patterns() {
    assert!(check_remote_ref("refs/heads/main", false).is_ok());
    assert!(check_remote_ref("main", false).is_ok());
    assert!(check_remote_ref("feat*", false).is_err());
    assert!(check_remote_ref("feat*", true).is_ok());
    assert!(check_remote_ref("a:b", false).is_err());
    assert!(check_remote_ref("-a", false).is_err());
}

#[test]
fn validates_branch_names() {
    assert!(check_branch_name("release/1.0").is_ok());
    assert!(check_branch_name("v1.0").is_ok());
    assert!(check_branch_name("a b").is_err());
    assert!(check_branch_name("a..b").is_err());
    assert!(check_branch_name("-b").is_err());
}

#[test]
fn accepts_positive_safe_integers_only() {
    assert_eq!(check_positive_int(1, "depth").ok(), Some(1));
    // TS also tries -1, 1.5, NaN, Infinity and '3': the `u64` parameter rules them out.
    for v in [0, 1 << 60] {
        assert!(check_positive_int(v, "depth").is_err(), "{v}");
    }
}

// checkSparsePaths

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn normalises_slashes_and_accepts_unicode_directories() {
    assert_eq!(
        check_sparse_paths(&strings(&["/src/", "docs", "ünï/x"])).ok(),
        Some(strings(&["src", "docs", "ünï/x"]))
    );
}

#[test]
fn refuses_empty_lists_traversal_newlines_dashes_and_non_strings() {
    for list in [
        &[][..],
        &["../x"],
        &["a/../b"],
        &["a\nb"],
        &["-x"],
        &[""],
        &["/"],
    ] {
        assert!(check_sparse_paths(&strings(list)).is_err(), "{list:?}");
    }
    // TS `[3]`: a non-string cannot be passed.
}

// checkAskpassEnv / proxyEnv

fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn allows_only_askpass_variables() {
    assert!(
        check_askpass_env(&env(&[
            ("GIT_ASKPASS", "/x"),
            ("SSH_ASKPASS", "/x"),
            ("SSH_ASKPASS_REQUIRE", "force"),
            ("GITAVERSE_ASKPASS_SOCKET", "/s"),
            ("GITAVERSE_ASKPASS_TOKEN", "ab"),
            ("GITAVERSE_ASKPASS_TIMEOUT_MS", "310000"),
        ]))
        .is_ok()
    );
    for e in [
        env(&[("GIT_SSH_COMMAND", "evil")]),
        env(&[("GIT_ASKPASS", "a\0b")]),
        env(&[("PATH", "/tmp")]),
    ] {
        assert_eq!(
            check_askpass_env(&e).map_err(|e| e.code()).err(),
            Some(ErrorCode::InvalidArgument)
        );
    }
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn maps_proxy_settings_to_environment_variables() {
    assert_eq!(
        proxy_env(&ProxySettings {
            url: Some("http://proxy.local:3128".to_owned()),
            no_proxy: Some("localhost,.corp".to_owned()),
            ca_info: Some(PathBuf::from("/etc/ca.pem")),
        })
        .ok(),
        Some(pairs(&[
            ("http_proxy", "http://proxy.local:3128"),
            ("https_proxy", "http://proxy.local:3128"),
            ("no_proxy", "localhost,.corp"),
            ("GIT_SSL_CAINFO", "/etc/ca.pem"),
        ]))
    );
    assert_eq!(proxy_env(&ProxySettings::default()).ok(), Some(Vec::new()));
    assert!(
        proxy_env(&ProxySettings {
            url: Some("socks5h://127.0.0.1:1080".to_owned()),
            ..ProxySettings::default()
        })
        .is_ok()
    );
}

#[test]
fn refuses_proxy_credentials_and_malformed_values() {
    let url = |u: &str| ProxySettings {
        url: Some(u.to_owned()),
        ..ProxySettings::default()
    };
    for p in [
        url("http://user:pw@proxy:3128"),
        url("http://user@proxy:3128"),
        url("ftp://proxy"),
        url("http://proxy/path"),
        url("-x"),
        ProxySettings {
            no_proxy: Some("a\nb".to_owned()),
            ..ProxySettings::default()
        },
        ProxySettings {
            ca_info: Some(PathBuf::new()),
            ..ProxySettings::default()
        },
    ] {
        assert!(proxy_env(&p).is_err(), "{p:?}");
    }
}
