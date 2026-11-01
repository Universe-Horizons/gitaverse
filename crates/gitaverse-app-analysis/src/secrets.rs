//! Credential detection for everything that might be sent: the path rules, the content rules
//! over diff lines, and the choke point over the whole rendered prompt.
//!
//! A hit reports the rule's name and a line number, never the matched text. The token shapes
//! are precise (prefixes that only credentials use); the assignment rule is broader and skips
//! obvious placeholders. The kernel's `redact` and the diagnostics sanitizer of app-maintenance
//! cover the same token families for logs; these rules are copied and extended here (module
//! crates do not share code sideways).

use std::sync::OnceLock;

use regex::Regex;

/// A content rule that matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretHit {
    /// The rule's name.
    pub rule: &'static str,
    /// The 1-based line of the scanned text (or the diff line number the caller passed).
    pub line: u32,
}

/// The token shapes: (rule, pattern).
const TOKEN_RULES: [(&str, &str); 7] = [
    ("anthropic-key", r"sk-ant-[A-Za-z0-9_-]{20,}"),
    ("aws-access-key", r"AKIA[0-9A-Z]{16}"),
    ("github-token", r"gh[pousr]_[A-Za-z0-9]{36}"),
    ("github-pat", r"github_pat_[A-Za-z0-9_]{22,}"),
    ("gitlab-token", r"glpat-[A-Za-z0-9_-]{20,}"),
    ("slack-token", r"xox[abprs]-[A-Za-z0-9-]{10,}"),
    ("private-key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
];

/// `password = "..."` and friends with a quoted value of at least 8 characters.
const ASSIGNMENT_RULE: &str = "credential-assignment";

fn token_regexes() -> &'static [(&'static str, Regex)] {
    static RES: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    RES.get_or_init(|| {
        TOKEN_RULES
            .iter()
            .filter_map(|(name, pattern)| Regex::new(pattern).ok().map(|re| (*name, re)))
            .collect()
    })
}

fn assignment_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:password|secret|token|api_key)\s*[:=]\s*['"]([^'"\s]{8,})['"]"#).ok()
    })
    .as_ref()
}

/// True for an obvious placeholder value: one repeated character, or a word that marks an
/// example.
fn is_placeholder(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let mut chars = value.chars();
    let first = chars.next();
    first.is_some_and(|c| chars.all(|d| d == c))
        || [
            "example",
            "dummy",
            "placeholder",
            "xxx",
            "changeme",
            "<",
            "${",
            "{{",
        ]
        .iter()
        .any(|w| lower.contains(w))
}

/// The first rule that matches one line of text.
pub fn scan_line(text: &str) -> Option<&'static str> {
    for (name, re) in token_regexes() {
        if re.is_match(text) {
            return Some(name);
        }
    }
    let re = assignment_regex()?;
    re.captures_iter(text)
        .filter_map(|c| c.get(1))
        .any(|m| !is_placeholder(m.as_str()))
        .then_some(ASSIGNMENT_RULE)
}

/// The first hit in `text`, line by line (1-based line numbers).
pub fn scan_text(text: &str) -> Option<SecretHit> {
    text.lines().enumerate().find_map(|(i, line)| {
        scan_line(line).map(|rule| SecretHit {
            rule,
            line: u32::try_from(i + 1).unwrap_or(u32::MAX),
        })
    })
}

/// The path rules: a path whose file name usually holds secrets, or `None`.
pub fn secret_path_rule(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let exact = [".env", ".netrc", ".npmrc", ".pypirc"];
    let suffixes = [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks", ".kdbx"];
    if exact.contains(&name.as_str()) || name.starts_with(".env.") {
        Some("secret-path")
    } else if suffixes.iter().any(|s| name.ends_with(s)) {
        Some("secret-file-type")
    } else if name.starts_with("id_") {
        Some("ssh-key-name")
    } else if name.contains("credentials") {
        Some("credentials-name")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fake credential shapes assembled at run time, so this file never holds a literal token.
    fn fake(prefix: &str, body: char, n: usize) -> String {
        format!("{prefix}{}", body.to_string().repeat(n))
    }

    #[test]
    fn every_token_shape_is_found_with_its_rule_and_line() {
        let cases = [
            (
                format!("key = {}", fake("sk-ant-", 'a', 24)),
                "anthropic-key",
            ),
            (fake("AKIA", 'Q', 16), "aws-access-key"),
            (fake("ghp_", 'b', 36), "github-token"),
            (fake("github_pat_", 'c', 30), "github-pat"),
            (fake("glpat-", 'd', 20), "gitlab-token"),
            (fake("xoxb-", '1', 12), "slack-token"),
            (
                format!("-----BEGIN {} KEY-----", "RSA PRIVATE"),
                "private-key",
            ),
        ];
        for (text, rule) in cases {
            let hit = scan_text(&format!("first line\n{text}\n")).unwrap();
            assert_eq!(hit, SecretHit { rule, line: 2 }, "{text}");
        }
        assert_eq!(scan_text("fn main() {}\n// just code\n"), None);
        assert_eq!(scan_line("sk-ant-short"), None);
    }

    #[test]
    fn assignments_need_a_real_looking_value() {
        assert_eq!(
            scan_line(r#"password = "hunter2hunter2""#),
            Some(ASSIGNMENT_RULE)
        );
        assert_eq!(scan_line("API_KEY: 'q8Zr0pLm2vX'"), Some(ASSIGNMENT_RULE));
        for placeholder in [
            r#"password = "xxxxxxxxxx""#,
            r#"token = "your-token-example""#,
            r#"secret = "<insert-secret>""#,
            r#"api_key = "${API_KEY_VALUE}""#,
            r#"password = "{{ vault.pw }}""#,
            r#"password = "changeme123""#,
            r#"token = "dummy-value-1""#,
            r#"password = "short""#,
        ] {
            assert_eq!(scan_line(placeholder), None, "{placeholder}");
        }
    }

    #[test]
    fn secret_paths_match_by_file_name_case_insensitively() {
        for (path, rule) in [
            (".env", "secret-path"),
            ("app/.env.production", "secret-path"),
            ("certs/server.PEM", "secret-file-type"),
            ("tls/private.key", "secret-file-type"),
            ("keystore/app.jks", "secret-file-type"),
            ("home/.ssh/id_ed25519", "ssh-key-name"),
            ("config/aws_credentials.json", "credentials-name"),
            (".netrc", "secret-path"),
            ("vault.kdbx", "secret-file-type"),
        ] {
            assert_eq!(secret_path_rule(path), Some(rule), "{path}");
        }
        for path in ["src/env.rs", "monkey.rs", "docs/keys.md", "src/identity.rs"] {
            assert_eq!(secret_path_rule(path), None, "{path}");
        }
    }
}
