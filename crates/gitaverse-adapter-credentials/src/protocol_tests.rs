//! Port of `protocol.test.ts`.

use super::*;

fn code_of<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

fn field_of<T>(r: &Result<T>) -> Option<String> {
    r.as_ref()
        .err()
        .and_then(|e| e.details().get("field"))
        .and_then(|v| v.as_str().map(str::to_owned))
}

fn base(protocol: &str, host: &str) -> GitCredential {
    GitCredential {
        protocol: protocol.to_owned(),
        host: host.to_owned(),
        ..GitCredential::default()
    }
}

// --- credentialFromUrl -------------------------------------------------------------------

#[test]
fn splits_protocol_host_and_path() {
    let c = credential_from_url("https://github.com/acme/repo.git").unwrap();
    assert_eq!(
        c,
        GitCredential {
            path: Some("acme/repo.git".to_owned()),
            ..base("https", "github.com")
        }
    );
}

#[test]
fn keeps_the_port_and_lower_cases_scheme_and_host() {
    let c = credential_from_url("HTTPS://Git.Example.ORG:8443/x").unwrap();
    assert_eq!(c.protocol, "https");
    assert_eq!(c.host, "git.example.org:8443");
}

#[test]
fn handles_ipv6_literals() {
    let c = credential_from_url("http://[::1]:3000/r").unwrap();
    assert_eq!(c.host, "[::1]:3000");
}

#[test]
fn omits_an_empty_path() {
    assert_eq!(
        credential_from_url("https://example.org").unwrap().path,
        None
    );
    assert_eq!(
        credential_from_url("https://example.org/").unwrap().path,
        None
    );
}

#[test]
fn carries_user_and_password_of_the_url_percent_decoded_password_as_a_secret() {
    let c = credential_from_url("https://ann%40corp:p%40ss%3Aw%2Frd@example.org/r").unwrap();
    assert_eq!(c.username.as_deref(), Some("ann@corp"));
    assert_eq!(c.password.as_ref().map(Secret::expose), Some("p@ss:w/rd"));
}

#[test]
fn decodes_unicode_paths() {
    let c = credential_from_url("https://example.org/%E6%97%A5%E6%9C%AC/r").unwrap();
    assert_eq!(c.path.as_deref(), Some("日本/r"));
}

#[test]
fn rejects() {
    let too_long = format!("https://example.org/{}", "a".repeat(MAX_URL_LENGTH));
    for (label, url) in [
        ("empty", ""),
        ("no scheme", "example.org/x"),
        ("file url (no host)", "file:///tmp/repo"),
        ("newline injection", "https://example.org/x\nhost=evil.org"),
        ("carriage return", "https://example.org/x\rhost=evil.org"),
        ("NUL", "https://example.org/x\0y"),
        ("bad percent encoding", "https://u%zz@example.org/"),
        (
            "bad percent encoding in path",
            "https://example.org/%E0%A4%A",
        ),
        ("too long", too_long.as_str()),
    ] {
        assert_eq!(
            code_of(&credential_from_url(url)),
            "InvalidArgument",
            "{label}"
        );
    }
}

#[test]
fn never_leaks_the_password_of_a_rejected_url_into_the_error() {
    let r = credential_from_url("https://ann:hunter2-secret@example.org/x\ny");
    let e = r.unwrap_err();
    assert!(
        !serde_json::to_string(&e)
            .unwrap()
            .contains("hunter2-secret")
    );
    assert!(!format!("{e:?}").contains("hunter2-secret"));
}

#[test]
fn scp_like_git_urls_are_not_urls() {
    assert_eq!(
        code_of(&credential_from_url("git@github.com:acme/repo.git")),
        "InvalidArgument"
    );
}

#[test]
fn percent_encoded_line_breaks_are_refused_after_decoding() {
    // Rust-only: TS decoded `%0A` into the attribute value, which would start a new attribute
    // of the request (credential injection).
    for url in [
        "https://example.org/x%0Ahost=evil.org",
        "https://a%0Dhost=evil@example.org/x",
        "https://ann:p%00w@example.org/x",
    ] {
        assert_eq!(
            code_of(&credential_from_url(url)),
            "InvalidArgument",
            "{url}"
        );
    }
}

#[test]
fn drops_the_default_port_and_converts_international_hosts_like_whatwg() {
    // Rust-only: values of `new URL(...).host` in Node 22.
    assert_eq!(
        credential_from_url("https://example.org:443/x")
            .unwrap()
            .host,
        "example.org"
    );
    assert_eq!(
        credential_from_url("https://例え.jp/x").unwrap().host,
        "xn--r8jz45g.jp"
    );
    assert_eq!(
        credential_from_url("ssh://Git@Host.COM:22/x").unwrap().host,
        "host.com:22"
    );
}

// --- encodeCredential --------------------------------------------------------------------

#[test]
fn writes_attributes_in_git_order_and_ends_with_a_blank_line() {
    let text = encode_credential(&GitCredential {
        path: Some("a/b".to_owned()),
        username: Some("ann".to_owned()),
        password: Some(Secret::new("protocol-test-pw")),
        password_expiry_utc: Some(1_900_000_000),
        oauth_refresh_token: Some(Secret::new("protocol-test-rt")),
        ..base("https", "example.org")
    });
    assert_eq!(
        text,
        "protocol=https\nhost=example.org\npath=a/b\nusername=ann\npassword=protocol-test-pw\npassword_expiry_utc=1900000000\noauth_refresh_token=protocol-test-rt\n\n"
    );
}

#[test]
fn writes_only_protocol_and_host_when_nothing_else_is_known() {
    assert_eq!(
        encode_credential(&base("https", "h")),
        "protocol=https\nhost=h\n\n"
    );
}

#[test]
fn keeps_equals_and_unicode_inside_values() {
    let t = encode_credential(&GitCredential {
        username: Some("a=b".to_owned()),
        password: Some(Secret::new("pä=ß日本-protocol")),
        ..base("https", "h")
    });
    assert!(t.contains("username=a=b\n"));
    assert!(t.contains("password=pä=ß日本-protocol\n"));
}

// --- validateCredential ------------------------------------------------------------------

#[test]
fn accepts_a_minimal_credential() {
    assert_eq!(
        code_of(&validate_credential(&base("https", "example.org"))),
        "ok"
    );
}

#[test]
fn rejects_a_bad_field() {
    let b = || base("https", "example.org");
    let cases: Vec<(&str, GitCredential)> = vec![
        (
            "protocol",
            GitCredential {
                protocol: "ht tp".into(),
                ..b()
            },
        ),
        (
            "protocol",
            GitCredential {
                protocol: String::new(),
                ..b()
            },
        ),
        (
            "protocol",
            GitCredential {
                protocol: "https\nhost=evil".into(),
                ..b()
            },
        ),
        (
            "host",
            GitCredential {
                host: String::new(),
                ..b()
            },
        ),
        (
            "host",
            GitCredential {
                host: "a b".into(),
                ..b()
            },
        ),
        (
            "host",
            GitCredential {
                host: "a/b".into(),
                ..b()
            },
        ),
        (
            "host",
            GitCredential {
                host: "u@h".into(),
                ..b()
            },
        ),
        (
            "host",
            GitCredential {
                host: "h\nprotocol=ssh".into(),
                ..b()
            },
        ),
        (
            "path",
            GitCredential {
                path: Some("a\nb".into()),
                ..b()
            },
        ),
        (
            "username",
            GitCredential {
                username: Some("a\r\npassword=x".into()),
                ..b()
            },
        ),
        (
            "password",
            GitCredential {
                password: Some(Secret::new("protocol-bad\npw")),
                ..b()
            },
        ),
        (
            "password",
            GitCredential {
                password: Some(Secret::new("protocol-bad\0pw")),
                ..b()
            },
        ),
        (
            "oauthRefreshToken",
            GitCredential {
                oauth_refresh_token: Some(Secret::new("protocol-bad\nrt")),
                ..b()
            },
        ),
        (
            "passwordExpiryUtc",
            GitCredential {
                password_expiry_utc: Some(-1),
                ..b()
            },
        ),
        // TS `passwordExpiryUtc: 1.5` has no Rust input (`i64`); the upper bound replaces it.
        (
            "passwordExpiryUtc",
            GitCredential {
                password_expiry_utc: Some(MAX_SAFE_INTEGER + 1),
                ..b()
            },
        ),
    ];
    for (field, cred) in cases {
        let r = validate_credential(&cred);
        assert_eq!(code_of(&r), "InvalidArgument", "{field}");
        assert_eq!(field_of(&r).as_deref(), Some(field));
    }
}

#[test]
fn does_not_put_the_offending_secret_into_the_error() {
    let r = validate_credential(&GitCredential {
        password: Some(Secret::new("sup3r-s3cret\nx")),
        ..base("https", "example.org")
    });
    let e = r.unwrap_err();
    assert!(!serde_json::to_string(&e).unwrap().contains("sup3r-s3cret"));
}

// --- parseCredentialOutput ---------------------------------------------------------------

fn fallback() -> GitCredential {
    GitCredential {
        path: Some("a/b".to_owned()),
        ..base("https", "example.org")
    }
}

fn password_of(c: Option<&GitCredential>) -> Option<&str> {
    c.and_then(|c| c.password.as_ref()).map(Secret::expose)
}

#[test]
fn parses_a_typical_response() {
    let c = parse_credential_output(
        "protocol=https\nhost=example.org\nusername=ann\npassword=protocol-pw-typical\n",
        &fallback(),
    );
    assert_eq!(
        c,
        Some(GitCredential {
            path: Some("a/b".to_owned()),
            username: Some("ann".to_owned()),
            password: Some(Secret::new("protocol-pw-typical")),
            ..base("https", "example.org")
        })
    );
}

#[test]
fn returns_none_without_a_password() {
    let fb = fallback();
    assert_eq!(
        parse_credential_output("protocol=https\nhost=h\nusername=ann\n", &fb),
        None
    );
    assert_eq!(parse_credential_output("password=\n", &fb), None);
    assert_eq!(parse_credential_output("", &fb), None);
}

#[test]
fn keeps_equals_inside_the_password_and_a_trailing_space() {
    let c = parse_credential_output("username=u\npassword=a=b= \n", &fallback());
    assert_eq!(password_of(c.as_ref()), Some("a=b= "));
}

#[test]
fn the_last_duplicate_wins_and_unknown_keys_are_ignored() {
    let c = parse_credential_output(
        "password=protocol-one\ncapability[]=authtype\nwwwauth[]=Basic realm=x\nquit=1\npassword=protocol-two\n",
        &fallback(),
    );
    assert_eq!(password_of(c.as_ref()), Some("protocol-two"));
}

#[test]
fn reads_expiry_and_refresh_token_ignores_a_malformed_expiry() {
    let c = parse_credential_output(
        "password=protocol-p\npassword_expiry_utc=1900000000\noauth_refresh_token=protocol-rt\n",
        &fallback(),
    )
    .unwrap();
    assert_eq!(c.password_expiry_utc, Some(1_900_000_000));
    assert_eq!(
        c.oauth_refresh_token.as_ref().map(Secret::expose),
        Some("protocol-rt")
    );
    let malformed = parse_credential_output(
        "password=protocol-p\npassword_expiry_utc=soon\n",
        &fallback(),
    )
    .unwrap();
    assert_eq!(malformed.password_expiry_utc, None);
}

#[test]
fn ignores_lines_without_a_key_and_tolerates_a_missing_final_newline() {
    let c = parse_credential_output("=x\njunk\npassword=protocol-p", &fallback());
    assert_eq!(password_of(c.as_ref()), Some("protocol-p"));
}

#[test]
fn takes_protocol_and_host_from_the_fallback_when_git_did_not_echo_them() {
    let c = parse_credential_output("password=protocol-p\n", &fallback()).unwrap();
    assert_eq!(c.protocol, "https");
    assert_eq!(c.host, "example.org");
}

#[test]
fn registers_the_password_as_a_secret_redaction() {
    let c = parse_credential_output("password=very-unique-pw-123\n", &fallback());
    assert_eq!(password_of(c.as_ref()), Some("very-unique-pw-123"));
    assert_eq!(
        gitaverse_kernel::redact("leaked very-unique-pw-123"),
        format!("leaked {}", gitaverse_kernel::REDACTED)
    );
}

// --- hostKey -----------------------------------------------------------------------------

#[test]
fn is_protocol_host() {
    assert_eq!(host_key("https", "h:1"), "https://h:1");
}
