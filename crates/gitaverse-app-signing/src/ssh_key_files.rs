//! Checking the two halves of an SSH key pair a profile names (Rust addition, F-141 / F-050):
//! what each file is, the file next to it, and whether the two belong together. The profile
//! editor uses it to fill in the other half and to explain a wrong choice. File content is
//! never returned or logged; only the public part of a private key is looked at.

use std::path::Path;

use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{EnvPort, FileKind, FileSystemPort, Platform};

use crate::allowed_signers::{is_key_type, parse_public_key};
use crate::errors::check_cancelled;
use crate::paths::{is_absolute_native, join_native};
use crate::ssh_keys::{existing_file, parse_pub_file, stops};
use crate::text::js_trim;
use crate::types::{SshKeyFileCheck, SshKeyFileKind, SshKeyFiles};

/// Public key files larger than this are not keys (as in the key list).
const MAX_PUBLIC_BYTES: u64 = 16 * 1024;
/// Private key files larger than this are not keys (a 16384-bit RSA key is about 12 KiB).
const MAX_PRIVATE_BYTES: u64 = 256 * 1024;

const OPENSSH_BEGIN: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";
const OPENSSH_END: &str = "-----END OPENSSH PRIVATE KEY-----";
const OPENSSH_MAGIC: &[u8] = b"openssh-key-v1\0";

/// Which half of the pair a value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Private,
    Public,
}

/// Whether `value` is meant as a public key line (`ssh-ed25519 AAAA… [comment]`, optionally
/// `key::`): a known key type followed by a second word.
fn looks_like_key_line(value: &str) -> bool {
    let line = value.strip_prefix("key::").unwrap_or(value);
    let mut words = line.split_whitespace();
    words.next().is_some_and(|t| {
        is_key_type(t) || t.starts_with("ssh-") || t.starts_with("sk-") || t.starts_with("ecdsa-")
    }) && words.next().is_some()
}

/// `~/x` (and `~\x` on Windows) against the home folder; `~` alone is the home folder.
fn expand_home(platform: Platform, value: &str, home: &str) -> String {
    if value == "~" {
        return home.to_owned();
    }
    let rest = value.strip_prefix("~/").or_else(|| {
        (platform == Platform::Win32)
            .then(|| value.strip_prefix("~\\"))
            .flatten()
    });
    rest.map_or_else(|| value.to_owned(), |r| join_native(platform, home, &[r]))
}

fn check(path: String, kind: SshKeyFileKind) -> SshKeyFileCheck {
    SshKeyFileCheck {
        path,
        kind,
        key_type: None,
        comment: None,
    }
}

fn is_private_key_text(text: &str) -> bool {
    text.contains("-----BEGIN ") && text.contains("PRIVATE KEY-----")
}

/// One classified half; `blob` is the public key blob (base64) of a public key, and
/// `openssh_public` the public blob read from an OpenSSH private key: both stay here.
struct Classified {
    check: SshKeyFileCheck,
    blob: Option<String>,
    openssh_public: Option<Vec<u8>>,
}

impl Classified {
    fn plain(check: SshKeyFileCheck) -> Self {
        Self {
            check,
            blob: None,
            openssh_public: None,
        }
    }
}

async fn classify(
    fs: &dyn FileSystemPort,
    env: &dyn EnvPort,
    value: &str,
    role: Role,
    opts: &CallOptions,
) -> Result<Option<Classified>> {
    let value = js_trim(value);
    if value.is_empty() {
        return Ok(None);
    }
    if role == Role::Public && looks_like_key_line(value) {
        return Ok(Some(match parse_public_key(value) {
            Ok(k) => Classified {
                check: SshKeyFileCheck {
                    path: value.to_owned(),
                    kind: SshKeyFileKind::PublicKeyLine,
                    key_type: Some(k.key_type),
                    comment: Some(k.comment).filter(|c| !c.is_empty()),
                },
                blob: Some(k.key),
                openssh_public: None,
            },
            Err(_) => Classified::plain(check(value.to_owned(), SshKeyFileKind::NotAKey)),
        }));
    }
    let platform = env.platform();
    let path = expand_home(platform, value, &env.home_dir().to_string_lossy());
    if !is_absolute_native(&path) {
        return Ok(Some(Classified::plain(check(
            path,
            SshKeyFileKind::NotAbsolute,
        ))));
    }
    check_cancelled(opts)?;
    let limit = match role {
        Role::Private => MAX_PRIVATE_BYTES,
        Role::Public => MAX_PUBLIC_BYTES,
    };
    let stat = match fs.stat(Path::new(&path), opts).await {
        Ok(stat) => stat,
        Err(e) if stops(e.code()) => return Err(e),
        Err(_) => {
            return Ok(Some(Classified::plain(check(
                path,
                SshKeyFileKind::Unreadable,
            ))));
        }
    };
    let kind = match stat {
        None => Some(SshKeyFileKind::Missing),
        Some(st) if st.kind != FileKind::File => Some(SshKeyFileKind::NotAFile),
        Some(st) if st.size > limit => Some(SshKeyFileKind::NotAKey),
        Some(_) => None,
    };
    if let Some(kind) = kind {
        return Ok(Some(Classified::plain(check(path, kind))));
    }
    check_cancelled(opts)?;
    let text = match fs.read_text(Path::new(&path), opts).await {
        Ok(text) => text,
        Err(e) if stops(e.code()) => return Err(e),
        Err(_) => {
            return Ok(Some(Classified::plain(check(
                path,
                SshKeyFileKind::Unreadable,
            ))));
        }
    };
    if is_private_key_text(&text) {
        let openssh_public = openssh_public_blob(&text);
        return Ok(Some(Classified {
            check: check(path, SshKeyFileKind::PrivateKey),
            blob: None,
            openssh_public,
        }));
    }
    if let Some(k) = parse_pub_file(&path, "", &text) {
        return Ok(Some(Classified {
            check: SshKeyFileCheck {
                path,
                kind: SshKeyFileKind::PublicKey,
                key_type: Some(k.key_type),
                comment: Some(k.comment).filter(|c| !c.is_empty()),
            },
            blob: Some(k.key),
            openssh_public: None,
        }));
    }
    Ok(Some(Classified::plain(check(
        path,
        SshKeyFileKind::NotAKey,
    ))))
}

/// Whether a classified half was found at a usable absolute path.
fn resolved(c: &Classified) -> Option<&str> {
    match c.check.kind {
        SshKeyFileKind::NotAbsolute | SshKeyFileKind::PublicKeyLine => None,
        _ => Some(c.check.path.as_str()),
    }
}

/// Checks the two halves of an SSH key pair: what each value is (a `~/` path is expanded with
/// the home folder; a public key line is accepted for the public half), the file next to each
/// (`<private>.pub`, `<public>` without `.pub`), and, for an OpenSSH-format private key,
/// whether the two are the same key (its public part is never encrypted, so no passphrase is
/// needed). Blank values are not checked.
///
/// # Errors
///
/// `Cancelled`, `Timeout`. Other file errors are reported as [`SshKeyFileKind::Unreadable`].
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "as the key list: `id.PUB` is not a key file"
)]
pub(crate) async fn inspect_ssh_key_files(
    fs: &dyn FileSystemPort,
    env: &dyn EnvPort,
    private_key: Option<&str>,
    public_key: Option<&str>,
    opts: &CallOptions,
) -> Result<SshKeyFiles> {
    check_cancelled(opts)?;
    let private = match private_key {
        Some(v) => classify(fs, env, v, Role::Private, opts).await?,
        None => None,
    };
    let public = match public_key {
        Some(v) => classify(fs, env, v, Role::Public, opts).await?,
        None => None,
    };
    check_cancelled(opts)?;
    let sibling_public = match private.as_ref().and_then(resolved) {
        Some(p) if !p.ends_with(".pub") => existing_file(fs, &format!("{p}.pub"), opts).await?,
        _ => None,
    };
    let sibling_private = match public.as_ref().and_then(resolved) {
        Some(p) if p.len() > ".pub".len() && p.ends_with(".pub") => {
            existing_file(fs, &p[..p.len() - ".pub".len()], opts).await?
        }
        _ => None,
    };
    let same_key = match (&private, &public) {
        (Some(k), Some(p)) => match (&k.openssh_public, &p.blob) {
            (Some(inner), Some(blob)) => decode_base64(blob).map(|b| &b == inner),
            _ => None,
        },
        _ => None,
    };
    Ok(SshKeyFiles {
        private_key: private.map(|c| c.check),
        public_key: public.map(|c| c.check),
        sibling_private,
        sibling_public,
        same_key,
    })
}

/// The public key blob of the first key of an OpenSSH-format private key (`openssh-key-v1`):
/// magic, cipher name, KDF name, KDF options, key count, then the public key. `None` for any
/// other format or a malformed key.
fn openssh_public_blob(text: &str) -> Option<Vec<u8>> {
    let start = text.find(OPENSSH_BEGIN)? + OPENSSH_BEGIN.len();
    let end = start + text[start..].find(OPENSSH_END)?;
    let body: String = text[start..end]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let bytes = decode_base64(&body)?;
    let mut rest = bytes.strip_prefix(OPENSSH_MAGIC)?;
    for _ in 0..3 {
        let (_, tail) = read_string(rest)?;
        rest = tail;
    }
    let (count, tail) = read_u32(rest)?;
    if count == 0 {
        return None;
    }
    let (public, _) = read_string(tail)?;
    Some(public.to_vec())
}

fn read_u32(b: &[u8]) -> Option<(u32, &[u8])> {
    let (head, tail) = b.split_first_chunk::<4>()?;
    Some((u32::from_be_bytes(*head), tail))
}

fn read_string(b: &[u8]) -> Option<(&[u8], &[u8])> {
    let (len, tail) = read_u32(b)?;
    let len = usize::try_from(len).ok()?;
    (tail.len() >= len).then(|| tail.split_at(len))
}

/// Standard base64 (with or without `=` padding); `None` for anything else.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some(u32::from(c - b'A')),
            b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let body = text.trim_end_matches('=');
    if text.len() - body.len() > 2 || body.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for c in body.bytes() {
        acc = (acc << 6) | value(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
#[path = "ssh_key_files_tests.rs"]
mod tests;
