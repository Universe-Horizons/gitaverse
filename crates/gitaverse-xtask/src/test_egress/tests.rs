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
fn flags_the_users_claude_in_tests() {
    let test = "\
#[test]
fn t() {
    let c = ClaudeCodeCli::new(spawner, env, clock);
    std::process::Command::new(\"claude\").arg(\"-p\");
}
";
    let found = scan("crates/x/tests/c.rs", test);
    let lines: Vec<usize> = found.iter().map(|f| f.line).collect();
    assert_eq!(lines, [3, 4], "{found:?}");

    let real = "\
let c = ClaudeCodeCli::with_options(Arc::new(OsProcessSpawner::new()), env, clock,
    ClaudeCodeOptions::default());
";
    let found = scan("crates/x/tests/d.rs", real);
    assert_eq!(found.len(), 2, "{found:?}");

    let injected = "\
let c = ClaudeCodeCli::with_options(Arc::new(OsProcessSpawner::new()), env, clock,
    ClaudeCodeOptions { search_path: Some(dir), ..ClaudeCodeOptions::default() });
";
    assert!(scan("crates/x/tests/e.rs", injected).is_empty());
    // A fake spawner runs nothing, whatever the options.
    let fake = "ClaudeCodeCli::with_options(Arc::new(FakeProcessSpawner::new()), e, c, ClaudeCodeOptions::default())";
    assert!(scan("crates/x/tests/f.rs", fake).is_empty());
}

#[test]
fn a_core_with_a_scripted_api_model_also_scripts_the_claude_code_backend() {
    let half = "o.overrides.features.language_model = Some(m as _);\n";
    let found = scan("crates/x/tests/g.rs", half);
    assert_eq!(found.len(), 1);
    assert!(found[0].rule.contains("claude_code"));
    let both = "o.overrides.features.language_model = Some(m as _);\no.overrides.features.claude_code = Some(c as _);\n";
    assert!(scan("crates/x/tests/g.rs", both).is_empty());
}

#[test]
fn this_repository_passes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let findings = check(&root).unwrap();
    assert!(findings.is_empty(), "{findings:#?}");
}
