//! Port of the `validateRepoName` cases of `repos.test.ts` (the provider-level cases are in
//! `tests/repos.rs`).

use crate::repos::validate_repo_name;

#[test]
fn accepts_valid_names() {
    for name in ["app", "my-repo_1", "Ünï", "a b", &"x".repeat(64)] {
        assert!(validate_repo_name(name).is_ok(), "{name:?}");
    }
}

#[test]
fn rejects_invalid_names() {
    let long = "x".repeat(65);
    for name in [
        "",
        " ",
        "a/b",
        "a\\b",
        "a:b",
        "a*",
        "a?",
        "a\"b",
        "a<b",
        "a|b",
        "a;b",
        "a#b",
        "a$b",
        "a{b",
        "a,b",
        "a+b",
        "a=b",
        "a[b",
        ".hidden",
        "trailing.",
        " lead",
        "trail ",
        "a\u{1}b",
        &long,
    ] {
        let e = validate_repo_name(name).unwrap_err();
        assert_eq!(e.code().as_str(), "InvalidArgument", "{name:?}");
    }
}
