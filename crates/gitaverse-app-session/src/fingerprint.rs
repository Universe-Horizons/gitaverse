//! Per-file fingerprints: what lets the refresh scheduler recognise the late watcher echo of a
//! change it has already refreshed (architecture.md §9.4: fingerprints, not timers). Port of
//! `session/internal/fingerprint.ts`.
//!
//! A fingerprint maps a file's comparison key to what was observed: `-` (missing), `d:<mtime>`
//! (directory), `c:<hash>` (content of a small file: HEAD, loose refs, state files, so coarse
//! mtime resolution cannot hide a change) or `s:<mtime>:<size>` (stat of a large file such as
//! the index or packed-refs).

use std::collections::HashMap;
use std::path::Path;

use gitaverse_domain::{ChangeArea, RefName, RepoPath, RepoRelativePath, RepositoryInfo};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{FileKind, FileSystemPort};

use crate::paths::path_key;

/// Comparison key → observed value.
pub(crate) type Fingerprint = HashMap<String, String>;

/// Files up to this size are fingerprinted by content.
pub(crate) const CONTENT_FINGERPRINT_MAX_BYTES: u64 = 4096;

/// Upper bound of remembered entries; beyond it the memory is reset (only costs a refresh).
pub(crate) const MAX_REMEMBERED_ENTRIES: usize = 4096;

/// Where `HEAD` points (TS `RefName | null | undefined`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HeadTarget {
    /// `HEAD` could not be read (TS `undefined`): any branch may be the current one.
    Unknown,
    /// Detached, or not a valid branch such as the reftable stub `refs/heads/.invalid` (TS
    /// `null`).
    Detached,
    /// The branch `HEAD` points at.
    Branch(RefName),
}

/// A git-dir file that is fingerprinted when its areas are refreshed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchedFile {
    pub(crate) path: String,
    pub(crate) areas: Vec<ChangeArea>,
}

/// The files whose state identifies the refs/HEAD/index state: HEAD, the index, packed-refs, the
/// reftable list, the loose ref HEAD points at and the loose `refs`.
pub(crate) fn base_files(
    info: &RepositoryInfo,
    head_target: &HeadTarget,
    refs: &[RefName],
) -> Vec<WatchedFile> {
    let mut files = vec![
        WatchedFile {
            path: join(&info.git_dir, "HEAD"),
            areas: vec![ChangeArea::Head],
        },
        WatchedFile {
            path: index_path(info),
            areas: vec![ChangeArea::Index],
        },
        WatchedFile {
            path: join(&info.common_dir, "packed-refs"),
            areas: vec![ChangeArea::Refs],
        },
        WatchedFile {
            path: join(&info.common_dir, "reftable/tables.list"),
            areas: vec![ChangeArea::Refs],
        },
    ];
    let mut seen: Vec<String> = Vec::new();
    let mut add_ref = |r: &RefName, areas: Vec<ChangeArea>, files: &mut Vec<WatchedFile>| {
        if seen.iter().any(|s| s == r.as_str()) {
            return;
        }
        seen.push(r.as_str().to_owned());
        files.push(WatchedFile {
            path: ref_path(info, r),
            areas,
        });
    };
    if let HeadTarget::Branch(head) = head_target {
        add_ref(head, vec![ChangeArea::Refs, ChangeArea::Head], &mut files);
    }
    for r in refs {
        let areas = if r.as_str() == "refs/stash" {
            vec![ChangeArea::Stash, ChangeArea::Refs]
        } else {
            vec![ChangeArea::Refs]
        };
        add_ref(r, areas, &mut files);
    }
    files
}

/// Reads the fingerprint of `paths`.
///
/// Returns `None` when a file could not be inspected (an I/O error other than "missing"): the
/// caller must then treat the change as real.
pub(crate) async fn fingerprint_paths<'p>(
    fs: &dyn FileSystemPort,
    paths: impl IntoIterator<Item = &'p str>,
    opts: &CallOptions,
) -> Option<Fingerprint> {
    let mut unique: Vec<(String, &str)> = Vec::new();
    for p in paths {
        let key = path_key(p);
        match unique.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = p,
            None => unique.push((key, p)),
        }
    }
    let mut out = Fingerprint::with_capacity(unique.len());
    for (key, path) in unique {
        let value = observe(fs, path, opts).await?;
        out.insert(key, value);
    }
    Some(out)
}

/// Whether every entry of `current` was already observed with the same value.
pub(crate) fn is_known(current: &Fingerprint, remembered: &Fingerprint) -> bool {
    current
        .iter()
        .all(|(key, value)| remembered.get(key) == Some(value))
}

/// Adds `current` to `remembered`, resetting it first when it grew too large.
pub(crate) fn remember(remembered: &mut Fingerprint, current: &Fingerprint) {
    if remembered.len() + current.len() > MAX_REMEMBERED_ENTRIES {
        remembered.clear();
    }
    for (key, value) in current {
        remembered.insert(key.clone(), value.clone());
    }
}

/// Native path of the stash reflog. Dropping an older entry (`git stash drop stash@{1}`)
/// rewrites `refs/stash` with the same content and only this file differs, so it is
/// fingerprinted with every `refs/stash` change.
pub(crate) fn stash_log_path(info: &RepositoryInfo) -> String {
    join(&info.common_dir, "logs/refs/stash")
}

/// Native path of the worktree's index.
pub(crate) fn index_path(info: &RepositoryInfo) -> String {
    join(&info.git_dir, "index")
}

/// Native path of a loose ref: per-worktree refs live in the git dir, the rest in common.
pub(crate) fn ref_path(info: &RepositoryInfo, r: &RefName) -> String {
    let name = r.as_str();
    let per_worktree = name.starts_with("refs/bisect/") || name.starts_with("refs/worktree/");
    join(
        if per_worktree {
            &info.git_dir
        } else {
            &info.common_dir
        },
        name,
    )
}

/// Reads `HEAD` of the git dir: the branch it points at, [`HeadTarget::Detached`] when detached
/// (or not a valid branch, e.g. the reftable stub `refs/heads/.invalid`),
/// [`HeadTarget::Unknown`] when unreadable.
pub(crate) async fn read_head_target(
    fs: &dyn FileSystemPort,
    info: &RepositoryInfo,
    opts: &CallOptions,
) -> HeadTarget {
    let head = join(&info.git_dir, "HEAD");
    let Ok(bytes) = fs.read_file(Path::new(&head), opts).await else {
        return HeadTarget::Unknown;
    };
    // `HEAD` is UTF-8 (branch names may be non-ASCII); invalid bytes become U+FFFD.
    let text = String::from_utf8_lossy(&bytes);
    let text = js_trim(&text);
    let Some(target) = text.strip_prefix("ref:") else {
        return HeadTarget::Detached;
    };
    match RefName::parse(js_trim(target)) {
        Ok(name) => HeadTarget::Branch(name),
        Err(_) => HeadTarget::Detached,
    }
}

/// JavaScript `String.prototype.trim` (Unicode white space plus the BOM).
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

async fn observe(fs: &dyn FileSystemPort, path: &str, opts: &CallOptions) -> Option<String> {
    let native = Path::new(path);
    let stat = match fs.stat(native, opts).await {
        Ok(stat) => stat,
        Err(e) => return (e.code() == ErrorCode::NotFound).then(|| "-".to_owned()),
    };
    let Some(s) = stat else {
        return Some("-".to_owned());
    };
    if s.kind == FileKind::Directory {
        return Some(format!("d:{}", s.mtime_ms));
    }
    if s.size > CONTENT_FINGERPRINT_MAX_BYTES {
        return Some(format!("s:{}:{}", s.mtime_ms, s.size));
    }
    match fs.read_file(native, opts).await {
        Ok(content) => Some(format!("c:{}", hash_bytes(&content))),
        // Deleted between stat and read.
        Err(e) => (e.code() == ErrorCode::NotFound).then(|| "-".to_owned()),
    }
}

/// 32-bit FNV-1a plus the length. Two different contents of equal length collide with
/// probability 2^-32; a collision would hide one change until the next one.
pub(crate) fn hash_bytes(bytes: &[u8]) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for b in bytes {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{h:x}:{}", bytes.len())
}

fn join(base: &RepoPath, rel: &str) -> String {
    // Callers pass fixed names and validated ref names, which are valid relative paths.
    match RepoRelativePath::parse(rel) {
        Ok(parsed) => base.join(&parsed).into_string(),
        Err(_) => format!("{base}/{rel}"),
    }
}

#[cfg(test)]
#[path = "fingerprint_tests.rs"]
mod tests;
