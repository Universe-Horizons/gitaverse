//! File system port. Port of `packages/ports/src/os/file-system.ts`.
//!
//! Paths are native absolute paths (the port is used for repository files, application data and
//! temporary files alike).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use serde::{Deserialize, Serialize};

/// Kind of a file system entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// A symbolic link (never reported by [`FileSystemPort::stat`], which follows links).
    Symlink,
    /// Anything else (socket, device, FIFO).
    Other,
}

/// Metadata of a path. `stat` follows symbolic links, so `kind` is never `Symlink` there; a
/// dangling link is reported as missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileStat {
    /// Kind of the (link-resolved) entry.
    pub kind: FileKind,
    /// Size in bytes.
    pub size: u64,
    /// Last modification, milliseconds since the Unix epoch.
    pub mtime_ms: i64,
    /// POSIX permission bits (`0o755`); 0 where the platform has none.
    pub mode: u32,
    /// The inode number, which names the file on its volume while it exists: a file replaced by
    /// another (written beside it and renamed over it, or removed and created again) gets a new
    /// one, a file written in place keeps it. 0 where the platform does not say (Windows) and on
    /// file systems that have none (in-memory fakes). Rust addition.
    #[serde(default)]
    pub ino: u64,
}

/// One entry of a directory listing; `kind` does not follow symbolic links.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DirEntry {
    /// The entry's file name.
    pub name: OsString,
    /// Kind of the entry itself.
    pub kind: FileKind,
}

/// Options of [`FileSystemPort::remove`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RemoveOptions {
    /// Remove directories with their contents.
    pub recursive: bool,
}

/// Asynchronous file system access.
///
/// Every method converts OS errors: not found → `NotFound`, permission, busy and other failures
/// → `Io` (`retryable` for transient ones). `opts.cancel` aborts pending operations with
/// `Cancelled` where the OS allows it.
pub trait FileSystemPort: Send + Sync {
    /// The bytes of a file.
    ///
    /// # Errors
    ///
    /// `NotFound` when the file does not exist, `Io`.
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>>;

    /// Reads a UTF-8 file (a BOM is stripped; invalid sequences become U+FFFD).
    ///
    /// # Errors
    ///
    /// `NotFound` when the file does not exist, `Io`.
    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>>;

    /// Writes via a temporary sibling file and rename, so readers see the old or the new
    /// content, never a partial one. Text is passed as its UTF-8 bytes (no BOM is added).
    /// Parent directories must exist.
    ///
    /// # Errors
    ///
    /// `NotFound` when the parent directory does not exist, `Io`.
    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// [`write_file_atomic`](Self::write_file_atomic) for a file only the user may read or
    /// write (mode `0600` on Unix, also when it replaces a file with wider permissions). Rust
    /// addition for the document store. The default writes with the ordinary permissions, for
    /// file systems that have none (in-memory fakes).
    ///
    /// # Errors
    ///
    /// As [`write_file_atomic`](Self::write_file_atomic).
    fn write_file_atomic_private<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.write_file_atomic(path, data, opts)
    }

    /// Metadata of `path`, `None` when the path does not exist (not an error).
    ///
    /// # Errors
    ///
    /// `Io`.
    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>>;

    /// Entries of a directory, excluding `.` and `..`, in no particular order.
    ///
    /// # Errors
    ///
    /// `NotFound`, `Io`.
    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>>;

    /// Creates a directory and its missing parents; succeeds when it already exists.
    ///
    /// # Errors
    ///
    /// `Io`.
    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;

    /// Removes a file or directory; succeeds when the path is already gone.
    ///
    /// # Errors
    ///
    /// `Io` (for example a non-empty directory without `recursive`).
    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Canonical absolute path with symbolic links resolved.
    ///
    /// # Errors
    ///
    /// `NotFound`, `Io`.
    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>>;

    /// Renames `from` to `to`, replacing a file at `to`.
    ///
    /// # Errors
    ///
    /// `NotFound` when `from` does not exist, `Io`.
    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// True when the path exists; every failure (including permission errors) reads as
    /// `false`.
    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool>;
}
