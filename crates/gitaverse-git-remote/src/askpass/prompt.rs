//! Classification of the prompts git and ssh pass to the askpass helper (port of
//! `classifyPrompt` in `remote/askpass-bridge.ts`).

use std::sync::LazyLock;

use gitaverse_kernel::redact;
use gitaverse_ports::{AskpassKind, AskpassRequest};
use regex::Regex;

use crate::validate::{matches, pattern};

/// Longest prompt kept, in UTF-16 code units (as in TypeScript).
pub(crate) const MAX_PROMPT_UNITS: usize = 4096;

/// Git writes `<what> for '<description>': ` without quoting the description. Older git (2.39)
/// does not percent-encode the user name in it, so the description may itself contain `'`: it is
/// everything up to the last `':`.
static GIT_PROMPT: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^(Username|Password) for '(.*)':\s*$"));
static HOST_OF: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^[A-Za-z][A-Za-z0-9+.-]*://(?:([^/?#@\s]*)@)?([^/?#:\s]+)"));
static USER_OF: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^[A-Za-z][A-Za-z0-9+.-]*://([^/?#@:\s]+)(?::[^/?#@\s]*)?@"));
static KEY_PROMPT: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"Enter passphrase for (?:key )?'([^']*)'"));
static ANY_PASSPHRASE: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"(?i)Enter passphrase"));
static SSH_PASSWORD: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"([^\s@']+)@([^\s']+)'s password:\s*$"));
static ANY_PASSWORD: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"(?i)password"));

fn capture(re: &LazyLock<Option<Regex>>, text: &str, group: usize) -> Option<String> {
    re.as_ref()?
        .captures(text)?
        .get(group)
        .map(|m| m.as_str().to_owned())
}

/// `text` cut to at most [`MAX_PROMPT_UNITS`] UTF-16 code units (never inside a character).
fn cap(text: &str) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > MAX_PROMPT_UNITS {
            return text.get(..at).unwrap_or(text);
        }
    }
    text
}

fn request(kind: AskpassKind, prompt: String) -> AskpassRequest {
    AskpassRequest {
        kind,
        prompt,
        url: None,
        host: None,
        username: None,
        key_path: None,
    }
}

/// Classifies a prompt from git (`Username for 'https://host': `, `Password for
/// 'https://user@host': `) or ssh (`Enter passphrase for key '/k': `, `user@host's password: `,
/// host key confirmation). Unknown prompts are `Other`. The prompt and the URL are redacted.
pub fn classify_prompt(prompt: &str) -> AskpassRequest {
    let p = cap(prompt);
    let shown = redact(p).into_owned();
    let trimmed = p.trim();
    if let Some(caps) = GIT_PROMPT.as_ref().and_then(|r| r.captures(trimmed)) {
        let kind = if caps.get(1).map(|m| m.as_str()) == Some("Username") {
            AskpassKind::Username
        } else {
            AskpassKind::Password
        };
        let raw = caps.get(2).map_or("", |m| m.as_str());
        return AskpassRequest {
            url: Some(redact(raw).into_owned()),
            host: capture(&HOST_OF, raw, 2),
            username: capture(&USER_OF, raw, 1),
            ..request(kind, shown)
        };
    }
    if let Some(key) = capture(&KEY_PROMPT, p, 1) {
        return AskpassRequest {
            key_path: Some(key),
            ..request(AskpassKind::Passphrase, shown)
        };
    }
    if matches(&ANY_PASSPHRASE, p) {
        return request(AskpassKind::Passphrase, shown);
    }
    if let Some(caps) = SSH_PASSWORD.as_ref().and_then(|r| r.captures(trimmed)) {
        return AskpassRequest {
            username: Some(caps.get(1).map_or("", |m| m.as_str()).to_owned()),
            host: Some(caps.get(2).map_or("", |m| m.as_str()).to_owned()),
            ..request(AskpassKind::Password, shown)
        };
    }
    if p.contains("continue connecting (yes/no") {
        return request(AskpassKind::HostKey, shown);
    }
    if matches(&ANY_PASSWORD, p) {
        return request(AskpassKind::Password, shown);
    }
    request(AskpassKind::Other, shown)
}

#[cfg(test)]
mod tests {
    //! The `classifyPrompt` cases of `remote/askpass-bridge.test.ts`.

    use gitaverse_kernel::REDACTED;

    use super::*;

    #[test]
    fn every_constant_pattern_compiles() {
        for re in [
            &GIT_PROMPT,
            &HOST_OF,
            &USER_OF,
            &KEY_PROMPT,
            &ANY_PASSPHRASE,
            &SSH_PASSWORD,
            &ANY_PASSWORD,
        ] {
            assert!(re.is_some());
        }
    }

    #[test]
    fn git_username_and_password_prompts_with_user_host_url_redacted() {
        assert_eq!(
            classify_prompt("Username for 'https://example.com': "),
            AskpassRequest {
                url: Some("https://example.com".to_owned()),
                host: Some("example.com".to_owned()),
                ..request(
                    AskpassKind::Username,
                    "Username for 'https://example.com': ".to_owned()
                )
            }
        );
        assert_eq!(
            classify_prompt("Password for 'https://bob@example.com:8443': "),
            AskpassRequest {
                url: Some(format!("https://{REDACTED}@example.com:8443")),
                host: Some("example.com".to_owned()),
                username: Some("bob".to_owned()),
                ..request(
                    AskpassKind::Password,
                    format!("Password for 'https://{REDACTED}@example.com:8443': ")
                )
            }
        );
    }

    #[test]
    fn ssh_passphrase_password_and_host_key_prompts() {
        let key = classify_prompt("Enter passphrase for key '/home/u/.ssh/id_ed25519': ");
        assert_eq!(key.kind, AskpassKind::Passphrase);
        assert_eq!(key.key_path.as_deref(), Some("/home/u/.ssh/id_ed25519"));
        assert_eq!(
            classify_prompt("Enter passphrase for /home/u/.ssh/id_rsa:").kind,
            AskpassKind::Passphrase
        );
        let ssh = classify_prompt("git@example.com's password: ");
        assert_eq!(ssh.kind, AskpassKind::Password);
        assert_eq!(ssh.username.as_deref(), Some("git"));
        assert_eq!(ssh.host.as_deref(), Some("example.com"));
        assert_eq!(
            classify_prompt(
                "The authenticity of host 'h (1.2.3.4)' can't be established.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? "
            )
            .kind,
            AskpassKind::HostKey
        );
        assert_eq!(
            classify_prompt("Proxy password: ").kind,
            AskpassKind::Password
        );
        assert_eq!(classify_prompt("Something else?").kind, AskpassKind::Other);
    }

    #[test]
    fn caps_very_long_prompts() {
        assert_eq!(classify_prompt(&"x".repeat(10_000)).prompt.len(), 4096);
    }
}
