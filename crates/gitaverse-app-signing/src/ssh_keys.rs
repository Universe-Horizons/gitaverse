//! Reading `~/.ssh/*.pub` (F-050; port of `signing/ssh-keys.ts`).

use std::path::Path;

use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{EnvPort, FileKind, FileSystemPort};

use crate::allowed_signers::parse_public_key;
use crate::errors::check_cancelled;
use crate::paths::join_native;
use crate::text::{js_cmp, js_trim};
use crate::types::SshPublicKey;

/// Public key files larger than this are not keys.
const MAX_PUB_FILE_BYTES: u64 = 16 * 1024;

/// Parses the first key line of a `.pub` file (TS `parsePubFile`).
pub(crate) fn parse_pub_file(path: &str, name: &str, text: &str) -> Option<SshPublicKey> {
    for line in text.split('\n') {
        let t = js_trim(line);
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let k = parse_public_key(t).ok()?;
        let public_key = if k.comment.is_empty() {
            format!("{} {}", k.key_type, k.key)
        } else {
            format!("{} {} {}", k.key_type, k.key, k.comment)
        };
        return Some(SshPublicKey {
            path: path.to_owned(),
            name: name.to_owned(),
            key_type: k.key_type,
            key: k.key,
            comment: k.comment,
            public_key,
            private_key: None,
        });
    }
    None
}

pub(crate) fn stops(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::Cancelled | ErrorCode::Timeout)
}

/// `Some(path)` when `path` is a file (a link to a file counts); `None` when it is missing,
/// something else or cannot be checked. Cancellation and timeouts are errors.
pub(crate) async fn existing_file(
    fs: &dyn FileSystemPort,
    path: &str,
    opts: &CallOptions,
) -> Result<Option<String>> {
    match fs.stat(Path::new(path), opts).await {
        Ok(Some(st)) if st.kind == FileKind::File => Ok(Some(path.to_owned())),
        Err(e) if stops(e.code()) => Err(e),
        Ok(_) | Err(_) => Ok(None),
    }
}

/// Lists the usable public keys of `<home>/.ssh`, sorted by name (TS `listSshPublicKeys`). A
/// missing directory is an empty list; unreadable, oversized or malformed `.pub` files are
/// skipped; cancellation and timeouts stop the walk. Each key names the private key next to it
/// when that file exists (Rust addition).
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "as TS `endsWith('.pub')`: `id.PUB` is not a key file"
)]
pub(crate) async fn list_ssh_public_keys(
    fs: &dyn FileSystemPort,
    env: &dyn EnvPort,
    opts: &CallOptions,
) -> Result<Vec<SshPublicKey>> {
    let platform = env.platform();
    let dir = join_native(platform, &env.home_dir().to_string_lossy(), &[".ssh"]);
    let entries = match fs.read_dir(Path::new(&dir), opts).await {
        Ok(entries) => entries,
        Err(e) if e.code() == ErrorCode::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names: Vec<String> = entries
        .into_iter()
        .filter(|e| matches!(e.kind, FileKind::File | FileKind::Symlink))
        // A name that is not UTF-8 cannot be a key path in git's config.
        .filter_map(|e| e.name.into_string().ok())
        .filter(|n| n.ends_with(".pub"))
        .collect();
    names.sort_by(|a, b| js_cmp(a, b));
    let mut keys = Vec::new();
    for file in names {
        check_cancelled(opts)?;
        let path = join_native(platform, &dir, &[&file]);
        let stat = match fs.stat(Path::new(&path), opts).await {
            Ok(stat) => stat,
            Err(e) if stops(e.code()) => return Err(e),
            Err(_) => continue,
        };
        match stat {
            Some(st) if st.kind == FileKind::File && st.size <= MAX_PUB_FILE_BYTES => {}
            _ => continue,
        }
        let text = match fs.read_text(Path::new(&path), opts).await {
            Ok(text) => text,
            Err(e) if stops(e.code()) => return Err(e),
            Err(_) => continue,
        };
        let name = &file[..file.len() - ".pub".len()];
        if let Some(mut key) = parse_pub_file(&path, name, &text) {
            key.private_key = existing_file(fs, &path[..path.len() - ".pub".len()], opts).await?;
            keys.push(key);
        }
    }
    Ok(keys)
}

#[cfg(test)]
#[path = "ssh_keys_tests.rs"]
mod tests;
