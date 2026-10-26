//! Reading `~/.ssh`: public key parsing, fingerprints and private key protection detection.
//! Port of `ssh-keys.ts`.

use std::path::{Path, PathBuf};

use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{EnvPort, FileKind, FileSystemPort, Platform};

use crate::js::{
    base64_decode_lenient, base64_encode, is_js_whitespace, is_line_terminator, js_trim, sha256,
    utf16_cmp,
};
use crate::types::SshKeyInfo;

/// Public key files larger than this are not keys.
const MAX_PUB_BYTES: u64 = 16 * 1024;
/// Private key files larger than this are not inspected.
const MAX_PRIVATE_BYTES: u64 = 256 * 1024;

/// Joins native path segments for `platform` (no normalisation beyond the separator): trailing
/// separators of the first part and surrounding separators of the others are dropped.
pub(crate) fn join_native(platform: Platform, parts: &[&str]) -> String {
    let sep = if platform == Platform::Win32 {
        "\\"
    } else {
        "/"
    };
    let is_sep = |c: char| c == '/' || c == '\\';
    parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if i == 0 {
                p.trim_end_matches(is_sep)
            } else {
                p.trim_matches(is_sep)
            }
        })
        .collect::<Vec<_>>()
        .join(sep)
}

/// `SHA256:` fingerprint of a base64 key blob, or `None` when it is not base64.
pub fn fingerprint_of(key_base64: &str) -> Option<String> {
    let body = key_base64.trim_end_matches('=');
    let padding = key_base64.len() - body.len();
    let valid = !body.is_empty()
        && padding <= 2
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/');
    if !valid {
        return None;
    }
    let digest = base64_encode(&sha256(&base64_decode_lenient(key_base64)));
    Some(format!("SHA256:{}", digest.trim_end_matches('=')))
}

/// `ssh-...`, `ecdsa-sha2-nistp{256,384,521}`, `sk-...` and `rsa-sha2-{256,512}`, ASCII
/// case-insensitive.
fn is_key_type(t: &str) -> bool {
    let lower = t.to_ascii_lowercase();
    let tail_is = |prefix: &str, allowed: fn(u8) -> bool| {
        lower
            .strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(allowed))
    };
    tail_is("ssh-", |b| b.is_ascii_lowercase() || b.is_ascii_digit())
        || matches!(
            lower.as_str(),
            "ecdsa-sha2-nistp256"
                | "ecdsa-sha2-nistp384"
                | "ecdsa-sha2-nistp521"
                | "rsa-sha2-256"
                | "rsa-sha2-512"
        )
        || tail_is("sk-", |b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'@' | b'.' | b'-')
        })
}

/// One parsed public key line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPublicKey {
    /// Key type (`ssh-ed25519`).
    pub key_type: String,
    /// Base64 key blob.
    pub key: String,
    /// The comment, trimmed (may be empty).
    pub comment: String,
}

/// Lines split as `/\r\n|\n|\r/` does.
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'\n' || b == b'\r' {
            lines.push(&text[start..i]);
            i += if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            start = i;
        } else {
            i += 1;
        }
    }
    lines.push(&text[start..]);
    lines
}

/// `^(\S+)\s+(\S+)(?:\s+(.*))?$` on a trimmed line.
fn split_key_line(line: &str) -> Option<(&str, &str, &str)> {
    let type_end = line.find(is_js_whitespace)?;
    let (key_type, rest) = line.split_at(type_end);
    let rest = rest.trim_start_matches(is_js_whitespace);
    let key_end = rest.find(is_js_whitespace).unwrap_or(rest.len());
    let (key, rest) = rest.split_at(key_end);
    if key.is_empty() {
        return None;
    }
    let comment = rest.trim_start_matches(is_js_whitespace);
    // `.` does not match a line terminator, so a comment holding one fails the whole match.
    if comment.contains(is_line_terminator) {
        return None;
    }
    Some((key_type, key, comment))
}

/// Parses the first key line of a `.pub` file (CRLF and BOM tolerant; `#` comments and blank
/// lines skipped; leading `authorized_keys` options are not accepted).
pub fn parse_pub_file(text: &str) -> Option<ParsedPublicKey> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for raw in split_lines(text) {
        let line = js_trim(raw);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key_type, key, comment) = split_key_line(line)?;
        if !is_key_type(key_type) || fingerprint_of(key).is_none() {
            return None;
        }
        return Some(ParsedPublicKey {
            key_type: key_type.to_owned(),
            key: key.to_owned(),
            comment: js_trim(comment).to_owned(),
        });
    }
    None
}

const OPENSSH_BEGIN: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";
const OPENSSH_END: &str = "-----END OPENSSH PRIVATE KEY-----";
const OPENSSH_MAGIC: &[u8] = b"openssh-key-v1\0";

/// `/^Proc-Type:\s*4,ENCRYPTED/m`.
fn has_encrypted_proc_type(text: &str) -> bool {
    text.match_indices("Proc-Type:").any(|(at, needle)| {
        let line_start = text[..at]
            .chars()
            .next_back()
            .is_none_or(is_line_terminator);
        line_start
            && text[at + needle.len()..]
                .trim_start_matches(is_js_whitespace)
                .starts_with("4,ENCRYPTED")
    })
}

fn openssh_cipher_is_encrypted(body: &str) -> Option<bool> {
    let compact: String = body.chars().filter(|c| !is_js_whitespace(*c)).collect();
    let bytes = base64_decode_lenient(&compact);
    let magic_end = OPENSSH_MAGIC.len();
    if bytes.len() < magic_end + 4 || bytes.get(..magic_end) != Some(OPENSSH_MAGIC) {
        return None;
    }
    let len_bytes: [u8; 4] = bytes.get(magic_end..magic_end + 4)?.try_into().ok()?;
    let len = usize::try_from(u32::from_be_bytes(len_bytes)).ok()?;
    if len > 64 {
        return None;
    }
    let cipher = bytes.get(magic_end + 4..magic_end + 4 + len)?;
    Some(cipher != b"none")
}

/// Whether a private key file is passphrase protected: OpenSSH format (cipher other than
/// `none`), PKCS#8 `ENCRYPTED PRIVATE KEY` and legacy PEM `Proc-Type: 4,ENCRYPTED`. `None` for
/// anything else (`PuTTY` `.ppk`, binary, garbage).
pub fn is_private_key_encrypted(text: &str) -> Option<bool> {
    if text.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----") {
        return Some(true);
    }
    if let Some(begin) = text.find(OPENSSH_BEGIN) {
        let after = &text[begin + OPENSSH_BEGIN.len()..];
        if let Some(end) = after.find(OPENSSH_END) {
            return openssh_cipher_is_encrypted(&after[..end]);
        }
    }
    if [
        "-----BEGIN RSA PRIVATE KEY-----",
        "-----BEGIN DSA PRIVATE KEY-----",
        "-----BEGIN EC PRIVATE KEY-----",
    ]
    .iter()
    .any(|h| text.contains(h))
    {
        return Some(has_encrypted_proc_type(text));
    }
    if text.contains("-----BEGIN PRIVATE KEY-----") {
        return Some(false);
    }
    None
}

fn is_cancel(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::Cancelled | ErrorCode::Timeout)
}

/// Describes the key pair named `name` in `dir`, or `None` when it has no usable `.pub`.
///
/// # Errors
///
/// Only `Cancelled` / `Timeout`: unreadable files make the key unusable (`None`) or its
/// protection unknown.
pub(crate) async fn describe_key(
    fs: &dyn FileSystemPort,
    platform: Platform,
    dir: &str,
    name: &str,
    opts: &CallOptions,
) -> Result<Option<SshKeyInfo>> {
    let public_path = join_native(platform, &[dir, &format!("{name}.pub")]);
    let path = join_native(platform, &[dir, name]);
    let stat = match fs.stat(Path::new(&public_path), opts).await {
        Ok(stat) => stat,
        Err(e) if is_cancel(e.code()) => return Err(e),
        Err(_) => return Ok(None),
    };
    if !stat.is_some_and(|s| s.kind == FileKind::File && s.size <= MAX_PUB_BYTES) {
        return Ok(None);
    }
    let text = match fs.read_text(Path::new(&public_path), opts).await {
        Ok(text) => text,
        Err(e) if is_cancel(e.code()) => return Err(e),
        Err(_) => return Ok(None),
    };
    let Some(parsed) = parse_pub_file(&text) else {
        return Ok(None);
    };
    let Some(fingerprint) = fingerprint_of(&parsed.key) else {
        return Ok(None);
    };
    let private = match fs.stat(Path::new(&path), opts).await {
        Ok(stat) => stat,
        Err(e) if is_cancel(e.code()) => return Err(e),
        Err(_) => None,
    };
    let has_private_key = private.is_some_and(|s| s.kind == FileKind::File);
    let mut encrypted = None;
    if has_private_key && private.is_some_and(|s| s.size <= MAX_PRIVATE_BYTES) {
        match fs.read_text(Path::new(&path), opts).await {
            Ok(body) => encrypted = is_private_key_encrypted(&body),
            Err(e) if is_cancel(e.code()) => return Err(e),
            Err(_) => {}
        }
    }
    let public_key = if parsed.comment.is_empty() {
        format!("{} {}", parsed.key_type, parsed.key)
    } else {
        format!("{} {} {}", parsed.key_type, parsed.key, parsed.comment)
    };
    Ok(Some(SshKeyInfo {
        name: name.to_owned(),
        path: PathBuf::from(path),
        public_path: PathBuf::from(public_path),
        key_type: parsed.key_type,
        key: parsed.key,
        comment: parsed.comment,
        public_key,
        fingerprint,
        has_private_key,
        encrypted,
    }))
}

/// Lists the usable key pairs of `<home>/.ssh`, sorted by name (UTF-16 order, as TS sorted). A
/// missing directory is an empty list; unreadable, oversized or malformed `.pub` files are
/// skipped.
///
/// # Errors
///
/// A listing failure other than `NotFound` (`Io`), `Cancelled` / `Timeout`.
pub(crate) async fn list_ssh_keys(
    fs: &dyn FileSystemPort,
    env: &dyn EnvPort,
    opts: &CallOptions,
) -> Result<Vec<SshKeyInfo>> {
    let platform = env.platform();
    let home = env.home_dir().to_string_lossy();
    let dir = join_native(platform, &[&home, ".ssh"]);
    let entries = match fs.read_dir(Path::new(&dir), opts).await {
        Ok(entries) => entries,
        Err(e) if e.code() == ErrorCode::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names: Vec<String> = entries
        .iter()
        .filter(|e| matches!(e.kind, FileKind::File | FileKind::Symlink))
        .filter_map(|e| {
            e.name
                .to_string_lossy()
                .strip_suffix(".pub")
                .map(str::to_owned)
        })
        .filter(|n| !n.is_empty())
        .collect();
    names.sort_by(|a, b| utf16_cmp(a, b));
    let mut keys = Vec::new();
    for name in names {
        opts.cancel.check()?;
        if let Some(key) = describe_key(fs, platform, &dir, &name, opts).await? {
            keys.push(key);
        }
    }
    Ok(keys)
}

#[cfg(test)]
#[path = "ssh_keys_tests.rs"]
mod tests;
