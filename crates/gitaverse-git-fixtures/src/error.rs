//! How fixture failures map onto the kernel [`AppError`].
//!
//! TypeScript throws three kinds of error: `GitFixtureError` (git exited non-zero where success
//! was required), `RangeError` (an invalid argument, such as a duplicate label or a name that
//! starts with `-`) and plain `Error` (a step whose precondition does not hold, such as a stash
//! with nothing to stash). They map onto these codes:
//!
//! | TypeScript | [`ErrorCode`] | Details |
//! |---|---|---|
//! | `GitFixtureError` | [`ErrorCode::GitFailed`] | `command` (the argv), `exitCode` (-1 on timeout), `stderrTail` |
//! | `RangeError` | [`ErrorCode::InvalidArgument`] | |
//! | `Error` | [`ErrorCode::PreconditionFailed`] | |
//! | file system errors | [`ErrorCode::Io`] (or [`ErrorCode::NotFound`] when spawning a missing executable) | `path`, `ioKind`, cause |
//!
//! The fallback message carries the TypeScript message text, so `err.to_string()` contains it.

use std::io;
use std::path::Path;

use gitaverse_kernel::{AppError, ErrorCode, Message};

/// True when `error` is what TypeScript calls a `GitFixtureError`.
///
/// | TypeScript | [`ErrorCode`] | Details |
/// |---|---|---|
/// | `GitFixtureError` | [`ErrorCode::GitFailed`] | `command`, `exitCode` (-1 on timeout), `stderrTail` |
/// | `RangeError` | [`ErrorCode::InvalidArgument`] | |
/// | `Error` | [`ErrorCode::PreconditionFailed`] | |
/// | file system errors | [`ErrorCode::Io`], [`ErrorCode::NotFound`] | `path`, `ioKind`, cause |
///
/// In detail: `error` is a `GitFixtureError`: git exited non-zero (or timed
/// out) where the fixture required success. Its details carry the argv
/// ([`ErrorDetails::command`](gitaverse_kernel::ErrorDetails::command)), the exit code (`-1`
/// on timeout) and the stderr tail.
pub fn is_git_fixture_error(error: &AppError) -> bool {
    error.code() == ErrorCode::GitFailed
}

/// An invalid argument (TypeScript `RangeError`).
pub(crate) fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new("fixture.invalidArgument", message.into()),
    )
}

/// A step whose precondition does not hold (TypeScript `Error`).
pub(crate) fn precondition(message: impl Into<String>) -> AppError {
    AppError::new(
        ErrorCode::PreconditionFailed,
        Message::new("fixture.precondition", message.into()),
    )
}

/// git exited non-zero where success was required (TypeScript `GitFixtureError`).
pub(crate) fn git_failed(
    message: impl Into<String>,
    args: &[&str],
    code: i32,
    stderr: &str,
) -> AppError {
    AppError::new(
        ErrorCode::GitFailed,
        Message::new("fixture.gitFailed", message.into()),
    )
    .with_command(args)
    .with_exit_code(code)
    .with_stderr_tail(stderr)
}

/// A file system operation on `path` failed.
pub(crate) fn io_error(action: &str, path: &Path, error: &io::Error) -> AppError {
    let code = if error.kind() == io::ErrorKind::NotFound {
        ErrorCode::NotFound
    } else {
        ErrorCode::Io
    };
    AppError::new(
        code,
        Message::new(
            "fixture.io",
            format!("{action} {}: {error}", path.display()),
        ),
    )
    .with_path(path.to_string_lossy())
    .with_detail("ioKind", format!("{:?}", error.kind()))
    .with_cause(error)
}

/// `std::fs` result to a fixture result.
pub(crate) trait IoContext<T> {
    fn ctx(self, action: &str, path: &Path) -> Result<T, AppError>;
}

impl<T> IoContext<T> for io::Result<T> {
    fn ctx(self, action: &str, path: &Path) -> Result<T, AppError> {
        self.map_err(|e| io_error(action, path, &e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_failures_carry_the_command_exit_code_and_stderr() {
        let e = git_failed(
            "git frobnicate failed",
            &["frobnicate"],
            1,
            "no such command",
        );
        assert!(is_git_fixture_error(&e));
        assert_eq!(e.details().command(), Some(&["frobnicate".to_owned()][..]));
        assert_eq!(e.details().exit_code(), Some(1));
        assert_eq!(e.details().stderr_tail(), Some("no such command"));
        assert!(e.to_string().contains("git frobnicate failed"));
    }

    #[test]
    fn invalid_arguments_and_preconditions_are_not_git_failures() {
        assert_eq!(invalid("x").code(), ErrorCode::InvalidArgument);
        assert_eq!(precondition("x").code(), ErrorCode::PreconditionFailed);
        assert!(!is_git_fixture_error(&invalid("x")));
    }

    #[test]
    fn io_errors_name_the_path_and_the_kind() {
        let missing = io::Error::from(io::ErrorKind::NotFound);
        let e = io_error("read", Path::new("/x"), &missing);
        assert_eq!(e.code(), ErrorCode::NotFound);
        assert_eq!(e.details().path(), Some("/x"));
        let busy = io::Error::from(io::ErrorKind::ResourceBusy);
        let e: Result<(), AppError> = Err(busy).ctx("remove", Path::new("/y"));
        let e = e.unwrap_err();
        assert_eq!(e.code(), ErrorCode::Io);
        assert_eq!(
            e.details().get("ioKind").and_then(|v| v.as_str()),
            Some("ResourceBusy")
        );
    }
}
