//! Environment variables that never reach a child process (Rust addition, ADR-0007): the
//! Anthropic credentials the app reads for "Analyse with Claude". Git children get an allowlist
//! anyway; terminals and other tools inherit the user's environment, so every spawn site
//! removes these names explicitly.

use std::collections::BTreeMap;

/// The variables removed from every child environment.
pub const SCRUBBED_VARS: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

/// True when `name` is one of [`SCRUBBED_VARS`], compared ASCII case-insensitively (Windows
/// environment names are case-insensitive, and no other platform has a second spelling worth
/// keeping).
pub fn is_scrubbed_var(name: &str) -> bool {
    SCRUBBED_VARS.iter().any(|v| v.eq_ignore_ascii_case(name))
}

/// Removes every [`SCRUBBED_VARS`] entry from `env`.
pub fn scrub_env(env: &mut BTreeMap<String, String>) {
    env.retain(|name, _| !is_scrubbed_var(name));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_the_anthropic_credentials_in_any_case_and_keeps_the_rest() {
        let mut env: BTreeMap<String, String> = [
            ("ANTHROPIC_API_KEY", "a"),
            ("anthropic_auth_token", "b"),
            ("ANTHROPIC_MODEL", "c"),
            ("PATH", "/bin"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        scrub_env(&mut env);
        assert_eq!(
            env.keys().map(String::as_str).collect::<Vec<_>>(),
            ["ANTHROPIC_MODEL", "PATH"]
        );
        assert!(is_scrubbed_var("Anthropic_Api_Key"));
        assert!(!is_scrubbed_var("ANTHROPIC_API_KEY_FILE"));
    }
}
