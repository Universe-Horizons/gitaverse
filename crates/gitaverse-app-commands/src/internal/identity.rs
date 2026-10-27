//! Repository identity for journals (port of `commands/internal/identity.ts`):
//! `realpath(commonDir)` until the first write, then the id pinned in `<commonDir>/gitaverse/id`
//! (which survives moving the repository). The pinned id is the hash of the realpath at that
//! moment, so the journal's name does not change when it is pinned.

use std::path::{Path, PathBuf};

use gitaverse_domain::{RepoRelativePath, RepositoryInfo};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::FileSystemPort;

use super::support::{is_abort, stable_hash};

/// A pinned id: one document-name segment (`^(?!\.+$)[A-Za-z0-9._-]{1,128}$`), so never
/// `.`/`..` (the store rejects such names).
fn is_valid_id(id: &str) -> bool {
    let len = id.len();
    (1..=128).contains(&len)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !id.bytes().all(|b| b == b'.')
}

/// `<commonDir>/gitaverse` and `<commonDir>/gitaverse/id`.
fn id_file(info: &RepositoryInfo) -> (PathBuf, PathBuf) {
    let rel = |s: &str| RepoRelativePath::parse(s).ok();
    let join = |r: Option<RepoRelativePath>| match r {
        Some(r) => PathBuf::from(info.common_dir.join(&r).as_str()),
        None => PathBuf::from(info.common_dir.as_str()),
    };
    (join(rel("gitaverse")), join(rel("gitaverse/id")))
}

/// Normalises a path for hashing: forward slashes, no trailing slash, case-folded on Windows
/// (drive or UNC paths).
pub fn normalize_for_identity(path: &str) -> String {
    let slashed = path.replace('\\', "/");
    let slashed = slashed.trim_end_matches('/');
    let mut chars = slashed.chars();
    let drive = matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(d), Some(':'), Some('/')) if d.is_ascii_alphabetic()
    );
    if drive || slashed.starts_with("//") {
        slashed.to_lowercase()
    } else {
        slashed.to_owned()
    }
}

/// The identity derived from the real path of the common git dir (`r-<hash>`).
///
/// # Errors
///
/// `Cancelled`/`Timeout` from `opts`; a failing `realpath` falls back to the recorded path.
pub async fn derived_identity(
    fs: &dyn FileSystemPort,
    info: &RepositoryInfo,
    opts: &CallOptions,
) -> Result<String> {
    let common = Path::new(info.common_dir.as_str());
    let path = match fs.realpath(common, opts).await {
        Ok(real) => real.to_string_lossy().into_owned(),
        Err(e) if is_abort(&e) => return Err(e),
        Err(_) => info.common_dir.as_str().to_owned(),
    };
    Ok(format!("r-{}", stable_hash(&normalize_for_identity(&path))))
}

/// The pinned id when `<commonDir>/gitaverse/id` exists and is valid, else the derived one.
///
/// # Errors
///
/// `Cancelled`/`Timeout` from `opts`.
pub async fn read_identity(
    fs: &dyn FileSystemPort,
    info: &RepositoryInfo,
    opts: &CallOptions,
) -> Result<String> {
    let (_, file) = id_file(info);
    match fs.read_text(&file, opts).await {
        Ok(text) => {
            let id = text.trim();
            if is_valid_id(id) {
                return Ok(id.to_owned());
            }
        }
        Err(e) if is_abort(&e) => return Err(e),
        Err(_) => {}
    }
    derived_identity(fs, info, opts).await
}

/// Pins `identity` in `<commonDir>/gitaverse/id` unless a valid id is already there. Called on
/// the first write operation only (opening a repository never writes into it).
///
/// # Errors
///
/// The file system error (a read failure other than `NotFound`, `mkdirp`, the write).
pub(crate) async fn pin_identity(
    fs: &dyn FileSystemPort,
    info: &RepositoryInfo,
    identity: &str,
    opts: &CallOptions,
) -> Result<()> {
    let (dir, file) = id_file(info);
    match fs.read_text(&file, opts).await {
        Ok(text) if is_valid_id(text.trim()) => return Ok(()),
        Err(e) if e.code() != ErrorCode::NotFound => return Err(e),
        Ok(_) | Err(_) => {}
    }
    fs.mkdirp(&dir, opts).await?;
    fs.write_file_atomic(&file, format!("{identity}\n").as_bytes(), opts)
        .await
}

/// Key of the worktree inside a repository's journal: `main` for the main worktree, otherwise
/// the linked worktree's admin directory name (`.git/worktrees/<name>`, stable when the worktree
/// moves), mapped into the allowed document-name alphabet and suffixed with a hash.
pub fn worktree_key(info: &RepositoryInfo) -> String {
    let git_dir = normalize_for_identity(info.git_dir.as_str());
    let common_dir = normalize_for_identity(info.common_dir.as_str());
    if git_dir == common_dir {
        return "main".to_owned();
    }
    let name = git_dir.rsplit('/').next().unwrap_or_default();
    // `/[^A-Za-z0-9._-]/g` replaces each UTF-16 code unit, so a character outside the BMP
    // becomes two underscores, as in TypeScript.
    let mut safe = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            safe.push(c);
        } else {
            for _ in 0..c.len_utf16() {
                safe.push('_');
            }
        }
    }
    let dots = safe.bytes().take_while(|b| *b == b'.').count();
    if dots > 0 {
        safe = format!("_{}", &safe[dots..]);
    }
    // ASCII only by now, so a byte cut is a character cut.
    safe.truncate(64);
    let hash = stable_hash(name);
    format!("wt-{safe}-{}", &hash[..8])
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::{ObjectFormat, RepoId, RepoPath};

    use super::*;

    fn info(git_dir: &str, common_dir: &str) -> RepositoryInfo {
        RepositoryInfo {
            id: RepoId::parse("x").unwrap(),
            worktree: Some(RepoPath::parse("/w").unwrap()),
            git_dir: RepoPath::parse(git_dir).unwrap(),
            common_dir: RepoPath::parse(common_dir).unwrap(),
            is_bare: false,
            is_shallow: false,
            object_format: ObjectFormat::Sha1,
        }
    }

    #[test]
    fn normalises_separators_trailing_slashes_and_windows_case() {
        assert_eq!(
            normalize_for_identity("/home/u/repo/.git/"),
            "/home/u/repo/.git"
        );
        assert_eq!(
            normalize_for_identity("C:\\Users\\Me\\Repo\\.git"),
            "c:/users/me/repo/.git"
        );
        assert_eq!(
            normalize_for_identity("\\\\Server\\Share\\Repo"),
            "//server/share/repo"
        );
        assert_eq!(normalize_for_identity("/Case/Sensitive"), "/Case/Sensitive");
    }

    #[test]
    fn keys_the_main_worktree_main_and_linked_ones_by_their_admin_directory() {
        assert_eq!(worktree_key(&info("/r/.git", "/r/.git")), "main");
        assert_eq!(worktree_key(&info("C:\\r\\.git", "c:/r/.git/")), "main");
        let linked = worktree_key(&info("/r/.git/worktrees/feature x", "/r/.git"));
        let rest = linked.strip_prefix("wt-feature_x-").unwrap();
        assert!(rest.len() == 8 && rest.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(
            worktree_key(&info("/r/.git/worktrees/..hidden", "/r/.git")).starts_with("wt-_hidden-")
        );
        assert!(
            worktree_key(&info("C:\\r\\.git\\worktrees\\WT", "C:\\r\\.git")).starts_with("wt-wt-")
        );
        assert_ne!(
            linked,
            worktree_key(&info("/r/.git/worktrees/feature_x", "/r/.git"))
        );
    }

    #[test]
    fn worktree_key_replaces_each_utf16_unit_and_caps_the_length() {
        let key = worktree_key(&info("/r/.git/worktrees/a😀b", "/r/.git"));
        assert!(key.starts_with("wt-a__b-"), "{key}");
        let long = "x".repeat(100);
        let key = worktree_key(&info(&format!("/r/.git/worktrees/{long}"), "/r/.git"));
        assert_eq!(key.len(), 3 + 64 + 1 + 8);
    }

    #[test]
    fn valid_ids_are_one_document_name_segment() {
        for good in ["pinned-id_1.0", "r-0123456789abcdef", "a", ".a", "a."] {
            assert!(is_valid_id(good), "{good}");
        }
        for bad in ["not valid!", ".", "..", "...", "", &"x".repeat(129), "ü"] {
            assert!(!is_valid_id(bad), "{bad}");
        }
    }
}
