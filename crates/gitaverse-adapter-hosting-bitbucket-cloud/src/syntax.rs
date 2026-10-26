//! Input validation and the small text formats the provider sends (TS helpers at the top of
//! `provider.ts`): query-language literals, path segments, slugs and the id, sha and SSH key
//! shapes. The TypeScript regular expressions are written out by hand (this crate has no regex
//! dependency); each function names the expression it implements.

pub(crate) use gitaverse_hosting_common::js::trim as js_trim;
use gitaverse_hosting_common::js::{encode_uri_component, utf16_prefix};
use gitaverse_kernel::{AppError, DetailValue, ErrorCode, Message, Result};

/// An `AppError` with `code`, the static message `key` and `fallback`, and `details` (TS
/// `fail`, which sets no message parameters).
pub(crate) fn fail(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
    details: &[(&str, DetailValue)],
) -> AppError {
    details.iter().fold(
        AppError::new(code, Message::new(key, fallback)),
        |error, (k, v)| error.with_detail(*k, v.clone()),
    )
}

/// `"` and `\` escaped, line breaks flattened: a Bitbucket query-language string literal (TS
/// `quote`).
pub(crate) fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    let mut in_break = false;
    for c in text.chars() {
        if c == '\r' || c == '\n' {
            if !in_break {
                out.push(' ');
            }
            in_break = true;
            continue;
        }
        in_break = false;
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// TS `/^[A-Za-z0-9._~{}-]+$/`.
fn is_segment(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~{}-".contains(&b))
}

/// One path segment, validated (no separators, no dot segments) and encoded (TS `segment`).
///
/// # Errors
///
/// `InvalidArgument` (`badSegment`) for anything else.
pub(crate) fn segment(value: &str, what: &str) -> Result<String> {
    if !is_segment(value) || value == "." || value == ".." {
        return Err(fail(
            ErrorCode::InvalidArgument,
            "hosting.bitbucketCloud.badSegment",
            "The {what} \"{value}\" is not a valid name.",
            &[
                ("what", what.into()),
                ("value", utf16_prefix(value, 80).into()),
            ],
        ));
    }
    Ok(encode_uri_component(value))
}

/// The slug Bitbucket derives from a repository name (TS `slugOf`): trimmed, lower case, every
/// run of characters outside `a-z 0-9 . _ -` replaced by `-`, and `-._` stripped at both ends.
pub(crate) fn slug_of(name: &str) -> String {
    let lower = js_trim(name).to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut in_run = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('-');
            in_run = true;
        }
    }
    out.trim_matches(['-', '.', '_']).to_owned()
}

fn is_hex(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// TS `/^[0-9a-f]{7,40}$/i`: a full or abbreviated commit id.
pub(crate) fn is_sha_like(s: &str) -> bool {
    (7..=40).contains(&s.len()) && is_hex(s)
}

/// TS `/^[0-9a-f]{40}$/i`.
pub(crate) fn is_full_sha(s: &str) -> bool {
    s.len() == 40 && is_hex(s)
}

/// `[0-9a-f-]{36}` (case-insensitive).
fn is_uuid_body(s: &str) -> bool {
    s.len() == 36 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// TS `uuidPattern`, `/^\{[0-9a-f-]{36}\}$/i`.
pub(crate) fn is_uuid_ref(s: &str) -> bool {
    s.strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .is_some_and(is_uuid_body)
}

/// TS `accountIdPattern`, `/^(?:[0-9a-f]{24}|\d+:[0-9a-f-]{36})$/i`.
pub(crate) fn is_account_id(s: &str) -> bool {
    if s.len() == 24 && is_hex(s) {
        return true;
    }
    s.split_once(':').is_some_and(|(digits, rest)| {
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) && is_uuid_body(rest)
    })
}

const SSH_KEY_TYPES: [&str; 8] = [
    "ssh-ed25519",
    "ssh-rsa",
    "ssh-dss",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
    "sk-ecdsa-sha2-nistp256@openssh.com",
];

/// TS `sshKeyPattern`: one OpenSSH public key line, `<type> <base64>[ <comment>]`, where the
/// base64 is `[A-Za-z0-9+/]+={0,3}` and the comment holds no line break.
pub(crate) fn is_ssh_public_key(key: &str) -> bool {
    let Some((kind, rest)) = key.split_once(' ') else {
        return false;
    };
    if !SSH_KEY_TYPES.contains(&kind) {
        return false;
    }
    let data_len = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
        .count();
    if data_len == 0 {
        return false;
    }
    let after_data = rest.get(data_len..).unwrap_or_default();
    let padding = after_data.bytes().take_while(|&b| b == b'=').count();
    if padding > 3 {
        return false;
    }
    let tail = after_data.get(padding..).unwrap_or_default();
    tail.is_empty() || (tail.starts_with(' ') && !tail.contains(['\r', '\n']))
}

/// Whether two (possibly abbreviated) commit ids name the same commit (TS `shaMatches`).
pub(crate) fn sha_matches(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let x = a.to_lowercase();
    let y = b.to_lowercase();
    x.starts_with(&y) || y.starts_with(&x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_escapes_and_flattens_line_breaks() {
        assert_eq!(quote("a\"b\\c\nd"), r#""a\"b\\c d""#);
        assert_eq!(quote("x\r\n\r\ny"), "\"x y\"");
        assert_eq!(quote(""), "\"\"");
    }

    #[test]
    fn segments_refuse_separators_and_dot_segments() {
        assert_eq!(segment("{abc}", "workspace").unwrap(), "%7Babc%7D");
        for bad in ["", ".", "..", "a/b", "a b", "a?x=1", "é"] {
            assert_eq!(
                segment(bad, "workspace").unwrap_err().code(),
                ErrorCode::InvalidArgument,
                "{bad}"
            );
        }
    }

    #[test]
    fn slugs_follow_the_ts_rules() {
        assert_eq!(slug_of("My New Repo!"), "my-new-repo");
        assert_eq!(slug_of(" !! "), "");
        assert_eq!(slug_of("a__b..c"), "a__b..c");
        assert_eq!(slug_of("-x-"), "x");
    }

    #[test]
    fn id_shapes() {
        assert!(is_uuid_ref("{11111111-2222-3333-4444-555555555555}"));
        assert!(!is_uuid_ref("11111111-2222-3333-4444-555555555555"));
        assert!(is_account_id("557058:aaaaaaaa-1111-2222-3333-444444444444"));
        assert!(is_account_id("0123456789abcdef01234567"));
        assert!(!is_account_id("bob"));
        assert!(!is_account_id(":aaaaaaaa-1111-2222-3333-444444444444"));
        assert!(is_sha_like("ABCDEF1"));
        assert!(!is_sha_like("abcdef"));
        assert!(!is_sha_like("main"));
    }

    #[test]
    fn ssh_keys_follow_the_ts_pattern() {
        assert!(is_ssh_public_key("ssh-ed25519 AAAAC3Nza comment here"));
        assert!(is_ssh_public_key("ssh-rsa AAAA=="));
        assert!(is_ssh_public_key("sk-ssh-ed25519@openssh.com AAAA x"));
        for bad in [
            "",
            "ssh-ed25519",
            "ssh-ed25519 ",
            "ssh-foo AAAA",
            "ssh-ed25519 AA$$",
            "ssh-ed25519 AAAA====",
            "ssh-ed25519 AAAA\nssh-rsa BBBB",
            "ssh-ed25519 AAAA x\ry",
        ] {
            assert!(!is_ssh_public_key(bad), "{bad:?}");
        }
    }

    #[test]
    fn sha_matching_accepts_prefixes_either_way() {
        assert!(sha_matches("ABCDEF1234", "abcdef1"));
        assert!(sha_matches("abc1234", "ABC1234567"));
        assert!(!sha_matches("", "abc"));
        assert!(!sha_matches("abc1234", "abd1234"));
    }
}
