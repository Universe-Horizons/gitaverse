//! The blocking file operations [`OsFileSystem`](super::OsFileSystem) runs (TS `FsOps`),
//! replaceable per method in tests to inject failures.

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use gitaverse_ports::{DirEntry, FileKind, FileStat};

fn kind_of(t: std::fs::FileType) -> FileKind {
    if t.is_file() {
        FileKind::File
    } else if t.is_dir() {
        FileKind::Directory
    } else if t.is_symlink() {
        FileKind::Symlink
    } else {
        FileKind::Other
    }
}

#[cfg(unix)]
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn mode_of(_meta: &std::fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn ino_of(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    meta.ino()
}

/// Windows names a file by its file index, which the standard library does not give yet.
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

/// Windows refuses to open a directory as a file with `ERROR_ACCESS_DENIED`; libuv (and so TS)
/// reported `EISDIR` there, as on POSIX.
fn directory_read_error(path: &Path, e: io::Error) -> io::Error {
    if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied && path.is_dir() {
        io::Error::from(io::ErrorKind::IsADirectory)
    } else {
        e
    }
}

/// Blocking file operations; every method defaults to `std::fs`.
pub(crate) trait FsOps: Send + Sync {
    fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path).map_err(|e| directory_read_error(path, e))
    }

    /// Creates `path`, which must not exist (`O_EXCL`), with permission bits `mode` (before
    /// the umask; ignored on Windows).
    fn create_new(&self, path: &Path, mode: u32) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(mode);
        }
        #[cfg(not(unix))]
        let _ = mode;
        options.open(path)
    }

    /// Writes `data` to a freshly created file and syncs it.
    fn write_data(&self, file: &mut File, data: &[u8]) -> io::Result<()> {
        file.write_all(data)?;
        file.sync_all()
    }

    fn open_append(&self, path: &Path) -> io::Result<File> {
        OpenOptions::new().append(true).create(true).open(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    /// Metadata following symbolic links.
    fn stat(&self, path: &Path) -> io::Result<FileStat> {
        let meta = std::fs::metadata(path)?;
        Ok(FileStat {
            kind: kind_of(meta.file_type()),
            size: meta.len(),
            mtime_ms: mtime_ms(&meta),
            mode: mode_of(&meta),
            ino: ino_of(&meta),
        })
    }

    /// Whether `path` itself (not following a link) is a directory.
    fn lstat_is_dir(&self, path: &Path) -> io::Result<bool> {
        Ok(std::fs::symlink_metadata(path)?.is_dir())
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntry>> {
        std::fs::read_dir(path)?
            .map(|entry| {
                let entry = entry?;
                Ok(DirEntry {
                    name: entry.file_name(),
                    kind: kind_of(entry.file_type()?),
                })
            })
            .collect()
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_dir(path)
    }

    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_dir_all(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }

    /// Whether `path` exists (following links); any failure reads as `false`.
    fn exists(&self, path: &Path) -> bool {
        std::fs::metadata(path).is_ok()
    }

    /// Syncs a directory, so a rename in it is durable (POSIX).
    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        File::open(dir)?.sync_all()
    }
}

/// The real operations.
pub(crate) struct LiveOps;

impl FsOps for LiveOps {}
