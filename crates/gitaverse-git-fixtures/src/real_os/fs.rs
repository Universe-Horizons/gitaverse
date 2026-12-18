//! `RealFileSystem` (port of `RealFileSystem` in `write/__fixtures__/real-os.ts`, which is a
//! superset of the read engine's `realFs`).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{DirEntry, FileKind, FileStat, FileSystemPort, RemoveOptions};

fn ready<'a, T: Send + 'a>(value: T) -> BoxFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

fn fs_error(e: &io::Error, path: &Path) -> AppError {
    let code = if matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) {
        ErrorCode::NotFound
    } else {
        ErrorCode::Io
    };
    AppError::new(
        code,
        Message::new("test.fs.error", "fs error {code}")
            .with_param("code", format!("{:?}", e.kind())),
    )
    .with_path(path.to_string_lossy())
    .with_cause(e)
}

fn attempt<T>(path: &Path, r: io::Result<T>) -> Result<T> {
    r.map_err(|e| fs_error(&e, path))
}

fn kind_of(t: std::fs::FileType) -> FileKind {
    if t.is_symlink() {
        FileKind::Symlink
    } else if t.is_file() {
        FileKind::File
    } else if t.is_dir() {
        FileKind::Directory
    } else {
        FileKind::Other
    }
}

#[cfg(unix)]
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o777
}

/// Windows has no permission bits, so `mode` is 0 there (as in the OS adapter).
#[cfg(not(unix))]
fn mode_of(_meta: &std::fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn ino_of(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    meta.ino()
}

/// Windows gives no inode number through the standard library, so `ino` is 0 there (as in the
/// OS adapter).
#[cfg(not(unix))]
fn ino_of(_meta: &std::fs::Metadata) -> u64 {
    0
}

fn mtime_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A complete [`FileSystemPort`] over `std::fs`. `stat` follows symbolic links (so it never
/// reports [`FileKind::Symlink`]); `read_dir` and `exists` do not; `read_text` drops a leading
/// byte order mark.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealFileSystem;

impl FileSystemPort for RealFileSystem {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        ready(attempt(path, std::fs::read(path)))
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        ready(attempt(path, std::fs::read(path)).map(|bytes| {
            let text = String::from_utf8_lossy(&bytes);
            text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
        }))
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        let tmp = dir.join(format!(".tmp-{}-{n}", std::process::id()));
        let r = attempt(path, std::fs::write(&tmp, data))
            .and_then(|()| attempt(path, std::fs::rename(&tmp, path)));
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        ready(r)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        let r = match std::fs::metadata(path) {
            Ok(meta) => Ok(Some(FileStat {
                kind: kind_of(meta.file_type()),
                size: meta.len(),
                mtime_ms: mtime_ms(&meta),
                mode: mode_of(&meta),
                ino: ino_of(&meta),
            })),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(fs_error(&e, path)),
        };
        ready(r)
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        let r = attempt(path, std::fs::read_dir(path)).and_then(|entries| {
            entries
                .map(|entry| {
                    let entry = attempt(path, entry)?;
                    let kind = attempt(path, entry.file_type()).map(kind_of)?;
                    Ok(DirEntry {
                        name: entry.file_name(),
                        kind,
                    })
                })
                .collect()
        });
        ready(r)
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, _opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        ready(attempt(path, std::fs::create_dir_all(path)))
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let r = match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(meta) if meta.is_dir() && remove.recursive => std::fs::remove_dir_all(path),
            Ok(meta) if meta.is_dir() => std::fs::remove_dir(path),
            Ok(_) => std::fs::remove_file(path),
        };
        ready(attempt(path, r))
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        ready(attempt(path, std::fs::canonicalize(path)))
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(attempt(from, std::fs::rename(from, to)))
    }

    fn exists<'a>(&'a self, path: &'a Path, _opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        ready(std::fs::symlink_metadata(path).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_lite::future::block_on;

    #[test]
    fn reads_writes_lists_renames_and_removes_files() {
        let dir = tempfile::tempdir().unwrap();
        let fs = RealFileSystem;
        let o = CallOptions::default();
        let root = dir.path();
        let file = root.join("a/b/f.txt");
        block_on(fs.mkdirp(&root.join("a/b"), &o)).unwrap();
        block_on(fs.write_file_atomic(&file, b"\xef\xbb\xbfhello", &o)).unwrap();
        assert_eq!(block_on(fs.read_text(&file, &o)).unwrap(), "hello");
        assert_eq!(
            block_on(fs.read_file(&file, &o)).unwrap(),
            b"\xef\xbb\xbfhello"
        );
        let st = block_on(fs.stat(&file, &o)).unwrap().unwrap();
        assert_eq!(st.kind, FileKind::File);
        assert_eq!(st.size, 8);
        assert!(st.mtime_ms > 0);
        if cfg!(unix) {
            assert_ne!(st.mode, 0);
        }
        let entries = block_on(fs.read_dir(&root.join("a/b"), &o)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "f.txt");
        assert_eq!(entries[0].kind, FileKind::File);
        let moved = root.join("a/g.txt");
        block_on(fs.rename(&file, &moved, &o)).unwrap();
        assert!(!block_on(fs.exists(&file, &o)));
        assert!(block_on(fs.exists(&moved, &o)));
        assert_eq!(
            block_on(fs.realpath(&moved, &o)).unwrap(),
            std::fs::canonicalize(&moved).unwrap()
        );
        // A non-empty directory needs `recursive`; missing paths are fine.
        let not_recursive = RemoveOptions { recursive: false };
        assert!(block_on(fs.remove(&root.join("a"), &not_recursive, &o)).is_err());
        block_on(fs.remove(&root.join("a"), &RemoveOptions { recursive: true }, &o)).unwrap();
        block_on(fs.remove(&root.join("a"), &not_recursive, &o)).unwrap();
    }

    #[test]
    fn missing_paths_are_not_found_and_stat_reports_none() {
        let dir = tempfile::tempdir().unwrap();
        let fs = RealFileSystem;
        let o = CallOptions::default();
        let missing = dir.path().join("missing");
        let e = block_on(fs.read_file(&missing, &o)).unwrap_err();
        assert_eq!(e.code(), ErrorCode::NotFound);
        assert_eq!(e.details().path(), Some(missing.to_string_lossy().as_ref()));
        assert_eq!(block_on(fs.stat(&missing, &o)).unwrap(), None);
        let file = dir.path().join("f");
        std::fs::write(&file, "x").unwrap();
        // A path under a file is not a directory: NotFound too.
        assert_eq!(block_on(fs.stat(&file.join("x"), &o)).unwrap(), None);
        let dir_stat = block_on(fs.stat(dir.path(), &o)).unwrap().unwrap();
        assert_eq!(dir_stat.kind, FileKind::Directory);
        let e = block_on(fs.read_dir(&file, &o)).unwrap_err();
        assert_eq!(e.code(), ErrorCode::NotFound);
        let e = block_on(fs.write_file_atomic(&missing.join("x/y"), b"z", &o)).unwrap_err();
        assert_eq!(e.code(), ErrorCode::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn read_dir_reports_symbolic_links_and_stat_follows_them() {
        let dir = tempfile::tempdir().unwrap();
        let fs = RealFileSystem;
        let o = CallOptions::default();
        std::fs::write(dir.path().join("target"), "x").unwrap();
        std::os::unix::fs::symlink("target", dir.path().join("link")).unwrap();
        let mut entries = block_on(fs.read_dir(dir.path(), &o)).unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(entries[0].kind, FileKind::Symlink);
        let st = block_on(fs.stat(&dir.path().join("link"), &o))
            .unwrap()
            .unwrap();
        assert_eq!(st.kind, FileKind::File);
        std::os::unix::fs::symlink("nowhere", dir.path().join("dangling")).unwrap();
        assert!(block_on(fs.exists(&dir.path().join("dangling"), &o)));
    }
}
