//! Port of the `node errors` cases of `internal/internal.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use super::*;
use gitaverse_kernel::DetailValue;

#[test]
fn reads_errno_codes_defensively() {
    // TS read `code` off unknown values; Rust reads it off an `io::Error`: the injected name,
    // the raw OS error, or the error kind, and nothing for an error without one.
    assert_eq!(errno_name(&Errno("ENOENT").io()), Some("ENOENT"));
    assert_eq!(
        errno_name(&io::Error::from(io::ErrorKind::NotFound)),
        Some("ENOENT")
    );
    assert_eq!(errno_name(&io::Error::other("no code")), None);
    #[cfg(unix)]
    assert_eq!(
        errno_name(&io::Error::from_raw_os_error(
            rustix::io::Errno::BUSY.raw_os_error()
        )),
        Some("EBUSY")
    );
}

#[test]
fn recognises_abort_errors() {
    // TS recognised `AbortError`s thrown by Node APIs; Rust cancellation is a token checked by
    // the adapter (no abort exception exists), so the check is the token's state.
    let token = gitaverse_kernel::CancellationToken::new();
    assert!(!token.is_cancelled());
    token.cancel();
    assert_eq!(token.reason().map(|e| e.code()), Some(ErrorCode::Cancelled));
}

#[test]
fn maps_each_code_to_its_error_and_retryable_flag() {
    for (code, expected, retryable) in [
        ("ENOENT", ErrorCode::NotFound, false),
        ("ENOTDIR", ErrorCode::NotFound, false),
        ("EBUSY", ErrorCode::Io, true),
        ("EMFILE", ErrorCode::Io, true),
        ("EACCES", ErrorCode::Io, false),
        ("EEXIST", ErrorCode::Io, false),
    ] {
        let e = fs_error(&Errno(code).io(), FsOp::Read, "/x y/ü", None);
        assert_eq!(e.code(), expected, "{code}");
        assert_eq!(e.is_retryable(), retryable, "{code}");
        assert_eq!(e.details().path(), Some("/x y/ü"));
        assert_eq!(
            e.details().get("errno"),
            Some(&DetailValue::Text(code.to_owned()))
        );
    }
}

#[test]
fn maps_unknown_exceptions_to_io_and_honours_an_explicit_transient_flag() {
    let e = fs_error(&io::Error::other("boom"), FsOp::Write, "/p", None);
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(
        e.message().param("errno"),
        Some(&MessageParam::Text("unknown".into()))
    );
    assert!(e.details().get("errno").is_none());
    assert!(fs_error(&Errno("EPERM").io(), FsOp::Rename, "/p", Some(true)).is_retryable());
}

#[test]
fn builds_invalid_argument_with_and_without_params() {
    assert!(invalid_argument("k", "f", &[]).message().params.is_empty());
    let e = invalid_argument("k", "f {a}", &[("a", MessageParam::Number(1))]);
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(e.message().param("a"), Some(&MessageParam::Number(1)));
}

#[test]
fn op_names_are_the_typescript_strings() {
    let names: Vec<&str> = [
        FsOp::Read,
        FsOp::Write,
        FsOp::Stat,
        FsOp::ReadDir,
        FsOp::Mkdir,
        FsOp::Remove,
        FsOp::Realpath,
        FsOp::Rename,
        FsOp::Append,
        FsOp::Watch,
    ]
    .iter()
    .map(|op| op.as_str())
    .collect();
    assert_eq!(
        names,
        [
            "read", "write", "stat", "readDir", "mkdir", "remove", "realpath", "rename", "append",
            "watch"
        ]
    );
    assert!(is_not_found(Some("ENOTDIR")));
    assert!(!is_not_found(None));
}
