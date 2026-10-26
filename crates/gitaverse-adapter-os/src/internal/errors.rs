//! Conversion of OS errors (`ENOENT`, `EBUSY`, ...) to `AppError` (port of
//! `internal/node-errors.ts`).
//!
//! TypeScript read Node's `code` strings. Rust reads the raw OS error and names it the way libuv
//! does, so messages, details (`errno`) and the retry rules keep the TypeScript vocabulary on
//! every platform.

use std::io;

use gitaverse_kernel::{AppError, ErrorCode, Message, MessageParam};

/// File system operation names used in messages and `details.op`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FsOp {
    Read,
    Write,
    Stat,
    ReadDir,
    Mkdir,
    Remove,
    Realpath,
    Rename,
    Append,
    Watch,
}

impl FsOp {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Stat => "stat",
            Self::ReadDir => "readDir",
            Self::Mkdir => "mkdir",
            Self::Remove => "remove",
            Self::Realpath => "realpath",
            Self::Rename => "rename",
            Self::Append => "append",
            Self::Watch => "watch",
        }
    }
}

/// An `io::Error` that carries a libuv errno name, for tests that inject failures (the TS
/// tests' `Object.assign(new Error(..), { code })`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Errno(pub(crate) &'static str);

impl std::fmt::Display for Errno {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: simulated", self.0)
    }
}

impl std::error::Error for Errno {}

#[cfg(test)]
impl Errno {
    /// The error as an `io::Error` (its kind follows the name where one fits).
    pub(crate) fn io(self) -> io::Error {
        let kind = match self.0 {
            "ENOENT" => io::ErrorKind::NotFound,
            "ENOTDIR" => io::ErrorKind::NotADirectory,
            "EACCES" | "EPERM" => io::ErrorKind::PermissionDenied,
            "EEXIST" => io::ErrorKind::AlreadyExists,
            _ => io::ErrorKind::Other,
        };
        io::Error::new(kind, self)
    }
}

/// The libuv name of an OS error (`ENOENT`), if it has one we know.
pub(crate) fn errno_name(e: &io::Error) -> Option<&'static str> {
    if let Some(Errno(name)) = e.get_ref().and_then(|inner| inner.downcast_ref::<Errno>()) {
        return Some(name);
    }
    if let Some(name) = e.raw_os_error().and_then(raw_errno_name) {
        return Some(name);
    }
    kind_errno_name(e.kind())
}

#[cfg(unix)]
fn raw_errno_name(raw: i32) -> Option<&'static str> {
    use rustix::io::Errno as E;
    let table = [
        (E::NOENT, "ENOENT"),
        (E::NOTDIR, "ENOTDIR"),
        (E::BUSY, "EBUSY"),
        (E::AGAIN, "EAGAIN"),
        (E::MFILE, "EMFILE"),
        (E::NFILE, "ENFILE"),
        (E::TIMEDOUT, "ETIMEDOUT"),
        (E::PERM, "EPERM"),
        (E::ACCESS, "EACCES"),
        (E::NOTEMPTY, "ENOTEMPTY"),
        (E::EXIST, "EEXIST"),
        (E::NOSPC, "ENOSPC"),
        (E::IO, "EIO"),
        (E::ISDIR, "EISDIR"),
        (E::XDEV, "EXDEV"),
        (E::ROFS, "EROFS"),
        (E::LOOP, "ELOOP"),
        (E::NAMETOOLONG, "ENAMETOOLONG"),
        (E::INVAL, "EINVAL"),
        (E::NOEXEC, "ENOEXEC"),
        (E::TXTBSY, "ETXTBSY"),
        (E::PIPE, "EPIPE"),
        (E::CONNREFUSED, "ECONNREFUSED"),
        (E::CONNRESET, "ECONNRESET"),
    ];
    table
        .iter()
        .find(|(errno, _)| errno.raw_os_error() == raw)
        .map(|(_, name)| *name)
}

/// Windows system error codes mapped as libuv maps them (`uv_translate_sys_error`).
#[cfg(windows)]
fn raw_errno_name(raw: i32) -> Option<&'static str> {
    Some(match raw {
        2 | 3 | 15 | 53 | 123 | 161 => "ENOENT",
        4 => "EMFILE",
        5 => "EPERM",
        32 | 33 | 170 | 231 => "EBUSY",
        80 | 183 => "EEXIST",
        112 => "ENOSPC",
        145 => "ENOTEMPTY",
        206 => "ENAMETOOLONG",
        267 => "ENOTDIR",
        1225 => "ECONNREFUSED",
        _ => return None,
    })
}

#[cfg(not(any(unix, windows)))]
fn raw_errno_name(_raw: i32) -> Option<&'static str> {
    None
}

fn kind_errno_name(kind: io::ErrorKind) -> Option<&'static str> {
    Some(match kind {
        io::ErrorKind::NotFound => "ENOENT",
        io::ErrorKind::NotADirectory => "ENOTDIR",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::AlreadyExists => "EEXIST",
        io::ErrorKind::IsADirectory => "EISDIR",
        io::ErrorKind::DirectoryNotEmpty => "ENOTEMPTY",
        io::ErrorKind::ResourceBusy => "EBUSY",
        io::ErrorKind::StorageFull => "ENOSPC",
        io::ErrorKind::WouldBlock => "EAGAIN",
        io::ErrorKind::TimedOut => "ETIMEDOUT",
        _ => return None,
    })
}

const NOT_FOUND_CODES: [&str; 2] = ["ENOENT", "ENOTDIR"];
const TRANSIENT_CODES: [&str; 5] = ["EBUSY", "EAGAIN", "EMFILE", "ENFILE", "ETIMEDOUT"];

/// Whether `errno` names a missing path (`ENOENT`, `ENOTDIR`).
pub(crate) fn is_not_found(errno: Option<&str>) -> bool {
    errno.is_some_and(|code| NOT_FOUND_CODES.contains(&code))
}

/// Maps a file system error to `NotFound` (`ENOENT`, `ENOTDIR`) or `Io` (everything else;
/// `retryable` for transient codes such as `EBUSY`, or as `transient` says when given).
pub(crate) fn fs_error(e: &io::Error, op: FsOp, path: &str, transient: Option<bool>) -> AppError {
    fs_error_named(errno_name(e), op, path, transient).with_cause(e)
}

/// [`fs_error`] for a known errno name (no underlying `io::Error`).
pub(crate) fn fs_error_named(
    errno: Option<&str>,
    op: FsOp,
    path: &str,
    transient: Option<bool>,
) -> AppError {
    if let Some(code) = errno.filter(|c| NOT_FOUND_CODES.contains(c)) {
        return AppError::new(
            ErrorCode::NotFound,
            Message::new("error.fs.notFound", "Path not found: {path}").with_param("path", path),
        )
        .with_path(path)
        .with_detail("op", op.as_str())
        .with_detail("errno", code);
    }
    let retryable =
        transient.unwrap_or_else(|| errno.is_some_and(|c| TRANSIENT_CODES.contains(&c)));
    let mut error = AppError::new(
        ErrorCode::Io,
        Message::new(
            "error.fs.io",
            "File system operation \"{op}\" failed on {path} ({errno}).",
        )
        .with_param("op", op.as_str())
        .with_param("path", path)
        .with_param("errno", errno.unwrap_or("unknown")),
    )
    .retryable(retryable)
    .with_path(path)
    .with_detail("op", op.as_str());
    if let Some(code) = errno {
        error = error.with_detail("errno", code);
    }
    error
}

/// `InvalidArgument` with a message key, English fallback and parameters.
pub(crate) fn invalid_argument(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
) -> AppError {
    let mut message = Message::new(key, fallback);
    for (name, value) in params {
        message = message.with_param(name, value.clone());
    }
    AppError::new(ErrorCode::InvalidArgument, message)
}

#[cfg(test)]
#[path = "errors_tests.rs"]
mod tests;
