//! Parsing and editing of OpenSSH allowed signers files (`ssh-keygen(1)`, ALLOWED SIGNERS):
//! `principals [options] keytype base64-key [comment]`, `#` comments, blank lines (port of
//! `signing/allowed-signers.ts`).
//!
//! Edits are textual: every line that is not the target of an edit (comments, blank lines,
//! lines this parser does not understand, option spelling, line endings) is kept byte for byte.

use gitaverse_kernel::{ErrorCode, Result};

use crate::errors::fail;
use crate::text::{is_control, is_js_space, js_trim, js_trim_start, utf16_len};
use crate::types::AllowedSigner;

/// TS `keyTypePattern`: `^(?:ssh-(?:ed25519|rsa|dss)|ecdsa-sha2-nistp(?:256|384|521)|
/// sk-ssh-ed25519|sk-ecdsa-sha2-nistp256)(?:-cert-v01)?(?:@openssh\.com)?$`.
pub(crate) fn is_key_type(s: &str) -> bool {
    let s = s.strip_suffix("@openssh.com").unwrap_or(s);
    let s = s.strip_suffix("-cert-v01").unwrap_or(s);
    matches!(
        s,
        "ssh-ed25519"
            | "ssh-rsa"
            | "ssh-dss"
            | "ecdsa-sha2-nistp256"
            | "ecdsa-sha2-nistp384"
            | "ecdsa-sha2-nistp521"
            | "sk-ssh-ed25519"
            | "sk-ecdsa-sha2-nistp256"
    )
}

/// TS `base64Pattern`: `^[A-Za-z0-9+/]+={0,2}$`.
pub(crate) fn is_base64(s: &str) -> bool {
    let body = s.trim_end_matches('=');
    s.len() - body.len() <= 2
        && !body.is_empty()
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    end: usize,
}

/// Splits on spaces and tabs outside double quotes.
fn tokenize(line: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    let mut quoted = false;
    let bytes = line.as_bytes();
    for i in 0..=bytes.len() {
        let c = bytes.get(i).copied().unwrap_or(b' ');
        let space = !quoted && (c == b' ' || c == b'\t');
        match start {
            None if !space => start = Some(i),
            Some(s) if space => {
                tokens.push(Token {
                    text: &line[s..i],
                    end: i,
                });
                start = None;
            }
            _ => {}
        }
        if c == b'"' {
            quoted = !quoted;
        }
    }
    tokens
}

fn unquote(s: &str) -> &str {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

struct ParsedLine<'a> {
    principals: Vec<String>,
    options: Option<String>,
    key_type: &'a str,
    key: &'a str,
    comment: Option<&'a str>,
    /// The line after the first token (principals), starting at the separating whitespace.
    rest: &'a str,
}

fn parse_line(raw: &str) -> Option<ParsedLine<'_>> {
    let trimmed = js_trim_start(raw);
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let tokens = tokenize(raw);
    let type_index = tokens
        .iter()
        .enumerate()
        .position(|(i, t)| i >= 1 && is_key_type(t.text))?;
    let first = tokens.first()?;
    let type_token = tokens.get(type_index)?;
    let key_token = tokens.get(type_index + 1)?;
    if !is_base64(key_token.text) {
        return None;
    }
    let principals: Vec<String> = unquote(first.text)
        .split(',')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    if principals.is_empty() {
        return None;
    }
    let options = tokens[1..type_index]
        .iter()
        .map(|t| t.text)
        .collect::<Vec<_>>()
        .join(" ");
    let comment = js_trim(&raw[key_token.end..]);
    Some(ParsedLine {
        principals,
        options: (!options.is_empty()).then_some(options),
        key_type: type_token.text,
        key: key_token.text,
        comment: (!comment.is_empty()).then_some(comment),
        rest: &raw[first.end..],
    })
}

struct Layout<'a> {
    lines: Vec<&'a str>,
    eol: &'static str,
    trailing_eol: bool,
}

/// Splits on `\r\n` or `\n`; a final empty line means the text ended with a newline.
fn split_lines(text: &str) -> Layout<'_> {
    if text.is_empty() {
        return Layout {
            lines: Vec::new(),
            eol: "\n",
            trailing_eol: false,
        };
    }
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // `split(/\r\n|\n/)`: a `\r` is part of the separator only right before a `\n`, so every
    // piece but the last loses a final `\r`.
    let pieces: Vec<&str> = text.split('\n').collect();
    let last = pieces.len() - 1;
    let mut lines: Vec<&str> = pieces
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if i < last {
                l.strip_suffix('\r').unwrap_or(l)
            } else {
                l
            }
        })
        .collect();
    let trailing_eol = lines.last().is_some_and(|l| l.is_empty());
    if trailing_eol {
        lines.pop();
    }
    Layout {
        lines,
        eol,
        trailing_eol,
    }
}

fn join(lines: &[impl AsRef<str>], eol: &str, trailing_eol: bool) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<&str>>()
        .join(eol);
    if trailing_eol {
        out.push_str(eol);
    }
    out
}

/// The entries of an allowed signers file; lines that are not entries are skipped (TS
/// `parseAllowedSigners`).
pub(crate) fn parse_allowed_signers(text: &str) -> Vec<AllowedSigner> {
    split_lines(text)
        .lines
        .iter()
        .enumerate()
        .filter_map(|(i, raw)| {
            parse_line(raw).map(|p| AllowedSigner {
                principals: p.principals,
                options: p.options,
                key_type: p.key_type.to_owned(),
                key: p.key.to_owned(),
                comment: p.comment.map(str::to_owned),
                line: i + 1,
            })
        })
        .collect()
}

/// A parsed public key line (`type base64 [comment]`; TS `PublicKeyLine`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublicKeyLine {
    pub(crate) key_type: String,
    pub(crate) key: String,
    pub(crate) comment: String,
}

fn not_a_key<T>() -> Result<T> {
    fail(
        ErrorCode::InvalidArgument,
        "signing.invalidKey",
        "Not an SSH public key.",
    )
}

/// Splits `^(\S+)[ \t]+(\S+)(?:[ \t]+(.*))?$` (JS semantics: `.` stops at line terminators).
fn split_key_line(text: &str) -> Option<(&str, &str, &str)> {
    let t1_end = text.find(is_js_space)?;
    if t1_end == 0 {
        return None;
    }
    let after1 = &text[t1_end..];
    let rest = after1.trim_start_matches([' ', '\t']);
    if rest.len() == after1.len() {
        return None;
    }
    let t2_end = rest.find(is_js_space).unwrap_or(rest.len());
    if t2_end == 0 {
        return None;
    }
    let key = &rest[..t2_end];
    let tail = &rest[t2_end..];
    if tail.is_empty() {
        return Some((&text[..t1_end], key, ""));
    }
    let comment = tail.strip_prefix([' ', '\t'])?;
    if comment.contains(['\u{2028}', '\u{2029}']) {
        return None;
    }
    Some((&text[..t1_end], key, comment))
}

/// Parses one public key; an optional `key::` prefix is accepted (TS `parsePublicKey`).
pub(crate) fn parse_public_key(line: &str) -> Result<PublicKeyLine> {
    let text = js_trim(line.strip_prefix("key::").unwrap_or(line));
    if text.contains(['\r', '\n', '\0']) {
        return fail(
            ErrorCode::InvalidArgument,
            "signing.invalidKey",
            "A public key is a single line.",
        );
    }
    let Some((key_type, key, comment)) = split_key_line(text) else {
        return not_a_key();
    };
    if !is_key_type(key_type) {
        return not_a_key();
    }
    if !is_base64(key) {
        return fail(
            ErrorCode::InvalidArgument,
            "signing.invalidKey",
            "The SSH public key is not valid base64.",
        );
    }
    Ok(PublicKeyLine {
        key_type: key_type.to_owned(),
        key: key.to_owned(),
        comment: js_trim(comment).to_owned(),
    })
}

/// Principals are patterns without whitespace, commas, quotes or control characters (TS
/// `validatePrincipal`).
pub(crate) fn validate_principal(principal: &str) -> Result<&str> {
    if principal.is_empty()
        || utf16_len(principal) > 256
        || principal
            .chars()
            .any(|c| is_js_space(c) || c == ',' || c == '"' || is_control(c))
    {
        return fail(
            ErrorCode::InvalidArgument,
            "signing.invalidPrincipal",
            "The signer identity is not usable.",
        );
    }
    Ok(principal)
}

/// The result of [`add_signer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Added {
    pub(crate) text: String,
    pub(crate) added: bool,
}

/// Appends an entry unless the principal already has this key (TS `addSigner`).
pub(crate) fn add_signer(text: &str, principal: &str, key: &PublicKeyLine) -> Added {
    let layout = split_lines(text);
    let present = layout.lines.iter().any(|raw| {
        parse_line(raw).is_some_and(|p| {
            p.principals.iter().any(|x| x == principal)
                && p.key_type == key.key_type
                && p.key == key.key
        })
    });
    if present {
        return Added {
            text: text.to_owned(),
            added: false,
        };
    }
    let comment = if key.comment.is_empty() {
        String::new()
    } else {
        format!(" {}", key.comment)
    };
    let entry = format!(
        "{principal} namespaces=\"git\" {} {}{comment}",
        key.key_type, key.key
    );
    let mut lines: Vec<&str> = layout.lines;
    lines.push(&entry);
    Added {
        text: join(&lines, layout.eol, true),
        added: true,
    }
}

/// The result of [`remove_signer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Removed {
    pub(crate) text: String,
    pub(crate) removed: usize,
}

/// Removes `principal` from every entry; an entry left without principals is deleted (TS
/// `removeSigner`).
pub(crate) fn remove_signer(text: &str, principal: &str) -> Removed {
    let layout = split_lines(text);
    let mut removed = 0;
    let mut lines: Vec<String> = Vec::with_capacity(layout.lines.len());
    for raw in &layout.lines {
        let Some(p) = parse_line(raw).filter(|p| p.principals.iter().any(|x| x == principal))
        else {
            lines.push((*raw).to_owned());
            continue;
        };
        removed += 1;
        let left: Vec<&str> = p
            .principals
            .iter()
            .map(String::as_str)
            .filter(|x| *x != principal)
            .collect();
        if left.is_empty() {
            continue;
        }
        let joined = left.join(",");
        let lead = &raw[..raw.len() - js_trim_start(raw).len()];
        let principals = if joined.contains(is_js_space) {
            format!("\"{joined}\"")
        } else {
            joined
        };
        lines.push(format!("{lead}{principals}{}", p.rest));
    }
    if removed == 0 {
        return Removed {
            text: text.to_owned(),
            removed,
        };
    }
    Removed {
        text: join(&lines, layout.eol, layout.trailing_eol),
        removed,
    }
}

#[cfg(test)]
#[path = "allowed_signers_tests.rs"]
mod tests;
