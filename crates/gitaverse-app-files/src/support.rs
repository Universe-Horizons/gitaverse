//! Errors of the working-file module (port of `files/support.ts`).

use std::borrow::Cow;

use gitaverse_kernel::{AppError, ErrorCode, Message};

/// An `AppError` with a `files.*` message key (TS `filesError`; keys are written out in full
/// because kernel message keys are static).
pub(crate) fn files_error(
    code: ErrorCode,
    key: &'static str,
    fallback: impl Into<Cow<'static, str>>,
) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

/// `InvalidArgument` `files.notAFile` for `path`.
pub(crate) fn not_a_file(path: &str) -> AppError {
    files_error(
        ErrorCode::InvalidArgument,
        "files.notAFile",
        "The path is not a regular file.",
    )
    .with_detail("path", path)
}

/// `files.tooLarge` with the size details.
pub(crate) fn too_large(
    code: ErrorCode,
    fallback: &'static str,
    path: &str,
    size: u64,
    max: u64,
) -> AppError {
    files_error(code, "files.tooLarge", fallback)
        .with_detail("path", path)
        .with_detail("size", size)
        .with_detail("max", max)
}

/// `InvalidArgument` for content above the cap (TS `files.tooLarge` of a save).
pub(crate) fn content_too_large(path: &str, size: u64, max: u64) -> AppError {
    too_large(
        ErrorCode::InvalidArgument,
        "The content is too large to be saved.",
        path,
        size,
        max,
    )
}

/// `PreconditionFailed` for a file above the cap (TS `files.tooLarge` of a read).
pub(crate) fn file_too_large(path: &str, size: u64, max: u64) -> AppError {
    too_large(
        ErrorCode::PreconditionFailed,
        "The file is too large to be edited.",
        path,
        size,
        max,
    )
}

/// A byte count as `u64` (lengths always fit).
pub(crate) fn len64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}
