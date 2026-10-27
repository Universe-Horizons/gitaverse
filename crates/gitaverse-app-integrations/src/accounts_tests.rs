//! Rust-only checks of the account validators (TS covers them through `connect`).

use super::*;

#[test]
fn base_urls_hosts_and_stored_urls_are_validated_like_the_ts_regexes() {
    assert!(valid_base_url("https://ghe.example.com/api/v3"));
    assert!(valid_base_url("HTTP://h"));
    assert!(!valid_base_url("ftp://x"));
    assert!(!valid_base_url("https://u:p@x/"));
    assert!(!valid_base_url("https://h/a b"));
    assert!(!valid_base_url("https://h/?q"));
    assert!(valid_account_host("git.example:7999"));
    assert!(valid_account_host("例え.jp"));
    assert!(valid_account_host("[::1]:22"));
    assert!(!valid_account_host("a b"));
    assert!(!valid_account_host("h:123456"));
    assert!(looks_like_url("https://h/x"));
    assert!(looks_like_url("mailto:x"));
    assert!(!looks_like_url("https://"));
    assert!(!looks_like_url("no scheme"));
}

#[test]
fn owners_are_trimmed_deduplicated_and_validated() {
    let owners = |l: &[&str]| clean_owners(&l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    assert_eq!(owners(&[" /acme/ ", "ACME", ""]).unwrap(), ["acme"]);
    assert!(owners(&["a b"]).is_err());
    assert!(owners(&[&"x".repeat(256)]).is_err());
}
