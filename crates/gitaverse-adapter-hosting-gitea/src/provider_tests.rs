//! Rust-only tests of the hand-written matchers that replace the TypeScript regular
//! expressions of `provider.ts` (the behaviour tests are in `tests/provider.rs`).

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use super::*;

#[test]
fn the_merge_message_matchers_follow_the_typescript_patterns() {
    // /work in progress|\bwip\b|draft/i
    assert!(says_draft("This pull request is a Work In Progress"));
    assert!(says_draft("is WIP"));
    assert!(says_draft("wip: x"));
    assert!(says_draft("a DRAFT"));
    assert!(!says_draft("wiped"));
    assert!(!says_draft("swip"));
    assert!(!says_draft("Pull request is not mergeable"));
    // /head|out.?of.?date|mismatch|changed/i
    assert!(says_head_changed("Head commit does not match"));
    assert!(says_head_changed("branch is out of date"));
    assert!(says_head_changed("OUTOFDATE"));
    assert!(says_head_changed("out-of_date"));
    assert!(!says_head_changed("out\nof date"));
    assert!(!says_head_changed("out  of date"));
    assert!(says_head_changed("sha MISMATCH"));
    assert!(says_head_changed("it changed"));
    assert!(!says_head_changed("Merge Conflict"));
    // /already|has been used|exists/i
    assert!(says_exists("Key content has been used as non-deploy key"));
    assert!(says_exists("ALREADY there"));
    assert!(says_exists("key exists"));
    assert!(!says_exists("Validation Error"));
}

#[test]
fn the_openssh_key_matcher_follows_the_typescript_pattern() {
    for ok in [
        "ssh-ed25519 AAAAC3Nz me@laptop",
        "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQ==",
        "ecdsa-sha2-nistp256 AAAA= c",
        "sk-ssh-ed25519@openssh.com AAAA",
        "ssh-rsa AAAA ",
    ] {
        assert!(is_openssh_key(ok), "{ok}");
    }
    for bad in [
        "ssh-rsa",
        "ssh- AAAA",
        "ssh-RSA AAAA",
        "ecdsa-sha2-nistp AAAA",
        "ssh-rsa AAAA====",
        "ssh-rsa !!!",
        "ssh-rsa  AAAA",
        "ssh-rsa AAAA x\ny",
        "ssh-rsa AAAA x\r",
        "rsa AAAA",
    ] {
        assert!(!is_openssh_key(bad), "{bad:?}");
    }
}

#[test]
fn template_names_match_case_insensitively() {
    assert!(is_template_file("PULL_REQUEST_TEMPLATE"));
    assert!(is_template_file("pull_request_template.MD"));
    assert!(is_template_file("Pull_Request_Template.markdown"));
    assert!(is_template_file("pull_request_template.txt"));
    assert!(!is_template_file("pull_request_template.yml"));
    assert!(!is_template_file("x_pull_request_template.md"));
    assert!(is_template_in_dir("bugfix.MD"));
    assert!(!is_template_in_dir("config.yml"));
}
