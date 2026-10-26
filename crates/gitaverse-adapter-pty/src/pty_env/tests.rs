//! Port of `pty-env.test.ts`.

use std::collections::BTreeMap;

use gitaverse_kernel::ErrorCode;
use gitaverse_ports::Platform;
use gitaverse_testing::{FakeEnv, FakeEnvOptions};
use proptest::prelude::*;

use super::*;

fn env_of(platform: Platform, vars: &[(&str, &str)]) -> FakeEnv {
    FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        vars: vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect(),
        ..FakeEnvOptions::default()
    })
}

fn linux(vars: &[(&str, &str)]) -> FakeEnv {
    env_of(Platform::Linux, vars)
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn passes_the_allowlist_and_drops_everything_else_tokens_credentials() {
    let r = build_pty_env(
        &linux(&[
            ("PATH", "/usr/bin"),
            ("HOME", "/home/a"),
            ("LANG", "en_US.UTF-8"),
            ("LC_ALL", "C"),
            ("GITHUB_TOKEN", "ghp_fake"),
            ("AWS_SECRET_ACCESS_KEY", "fake"),
            ("SSH_AUTH_SOCK", "/tmp/agent"),
            ("GPG_TTY", "/dev/pts/1"),
            ("GIT_ASKPASS", "/x"),
            ("TERM", "dumb"),
        ]),
        &BTreeMap::new(),
    );
    assert_eq!(
        r.unwrap(),
        map(&[
            ("PATH", "/usr/bin"),
            ("HOME", "/home/a"),
            ("LANG", "en_US.UTF-8"),
            ("LC_ALL", "C"),
            ("TERM", "xterm-256color"),
        ])
    );
}

#[test]
fn adds_extras_on_top_and_lets_them_override_inherited_values() {
    let r = build_pty_env(
        &linux(&[("PATH", "/a")]),
        &map(&[("PATH", "/b"), ("FOO", "bar"), ("TERM", "vt100")]),
    );
    assert_eq!(
        r.unwrap(),
        map(&[("PATH", "/b"), ("FOO", "bar"), ("TERM", "vt100")])
    );
}

#[test]
fn windows_names_are_case_insensitive_extras_replace_inherited_spellings() {
    let e = env_of(
        Platform::Win32,
        &[
            ("Path", "C:\\a"),
            ("SystemRoot", "C:\\Windows"),
            ("Secret", "x"),
        ],
    );
    let r = build_pty_env(&e, &map(&[("PATH", "C:\\b")]));
    assert_eq!(
        r.unwrap(),
        map(&[
            ("SystemRoot", "C:\\Windows"),
            ("TERM", "xterm-256color"),
            ("PATH", "C:\\b"),
        ])
    );
}

/// `it.each` with 4 rows: empty name, `=` in the name, NUL in the name, NUL in the value.
#[test]
fn rejects_s_without_echoing_the_value() {
    for (label, name, value) in [
        ("empty name", "", "x"),
        ("equals in name", "A=B", "x"),
        ("NUL in name", "A\0", "x"),
        ("NUL in value", "A", "x\0y"),
    ] {
        let err = build_pty_env(&linux(&[]), &map(&[(name, value)])).unwrap_err();
        assert_eq!(err.code(), ErrorCode::InvalidArgument, "{label}");
        let shown = format!("{err:?}");
        assert!(
            !shown.contains("x\0y") && !shown.contains("x\\0y"),
            "{label}"
        );
    }
}

proptest! {
    #[test]
    fn property_no_inherited_variable_outside_the_allowlist_ever_reaches_the_shell(
        vars in prop::collection::btree_map("[^=\\x00]{1,12}", "[^\\x00]{0,20}", 0..12)
    ) {
        let pairs: Vec<(&str, &str)> =
            vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let r = build_pty_env(&linux(&pairs), &BTreeMap::new());
        prop_assert!(r.is_ok());
        let out = r.unwrap();
        prop_assert!(out.keys().all(|k| k == "TERM" || is_allowed_inherited(k, false)));
    }
}

#[test]
fn lc_prefix_is_allowed_lc_lowercase_is_not_on_posix() {
    assert!(is_allowed_inherited("LC_TIME", false));
    assert!(!is_allowed_inherited("lc_time", false));
    assert!(is_allowed_inherited("lc_time", true));
}

#[test]
fn posix_names_are_case_sensitive_a_lowercase_spelling_of_an_allowed_name_is_dropped() {
    assert!(!is_allowed_inherited("path", false));
    assert!(!is_allowed_inherited("Home", false));
    assert!(is_allowed_inherited("Path", true));
    let r = build_pty_env(
        &linux(&[("PATH", "/bin"), ("path", "/evil"), ("SystemRoot", "x")]),
        &BTreeMap::new(),
    );
    assert_eq!(
        r.unwrap(),
        map(&[("PATH", "/bin"), ("TERM", "xterm-256color")])
    );
}
