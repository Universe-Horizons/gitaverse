#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests"
)]

use super::*;

#[test]
fn flags_the_keychain_real_http_next_to_claude_and_the_key_from_the_environment() {
    let test = "\
use x::KeyringSecretStore;
#[test]
fn t() {
    let s = KeyringSecretStore::new();
    let http = OsHttpClient::new(opts);
    let c = ClaudeClient::new(Arc::new(http), clock, ClaudeOptions::default());
    let k = std::env::var(\"ANTHROPIC_API_KEY\");
}
";
    let found = scan("crates/x/tests/a.rs", test);
    let rules: Vec<(usize, &str)> = found.iter().map(|f| (f.line, f.rule)).collect();
    assert_eq!(rules.len(), 3, "{rules:?}");
    assert_eq!(rules[0].0, 4);
    assert!(rules[1].1.contains("ClaudeClient"));
    assert!(rules[2].1.contains("FakeEnv"));
}

#[test]
fn source_files_are_checked_only_after_their_test_module() {
    let src = "\
pub fn production() { let s = KeyringSecretStore::new(); }
#[cfg(test)]
mod tests {
    fn t() { let s = KeyringSecretStore::new(); }
}
";
    let found = scan("crates/x/src/lib.rs", src);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 4);
    assert!(
        scan(
            "crates/x/src/plain.rs",
            "fn f() { KeyringSecretStore::new(); }"
        )
        .is_empty()
    );
}

#[test]
fn loopback_and_reserved_hosts_are_fine_remote_ones_are_not() {
    let ok = "let c = OsHttpClient::new(o); get(\"http://127.0.0.1:9/x\"); get(\"https://a.invalid/\"); \
              get(\"http://user:pw@127.0.0.1:1/\"); get(\"http://x/\");";
    assert!(scan("crates/x/tests/h.rs", ok).is_empty());
    let bad = "let c = OsHttpClient::new(o);\nget(\"https://api.anthropic.com/v1/messages\");";
    let found = scan("crates/x/tests/h.rs", bad);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 2);
    // A fake HTTP client may name any host.
    assert!(
        scan(
            "crates/x/tests/f.rs",
            "FakeHttpClient::new(); \"https://api.github.com\""
        )
        .is_empty()
    );
}

#[test]
fn this_repository_passes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let findings = check(&root).unwrap();
    assert!(findings.is_empty(), "{findings:#?}");
}
