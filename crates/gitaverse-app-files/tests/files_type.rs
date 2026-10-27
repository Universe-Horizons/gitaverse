//! Port of `files/files.type.test.ts`: shapes of the public API of the working-file module.
//! TS checks them with `expectTypeOf`; here each check is a function that only compiles when
//! the signatures are the expected ones (never called: compiling is the check).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

use std::sync::Arc;

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_files::{
    ExpectedVersion, ExternalChange, FileVersion, ReadFileOptions, WorkingFile, WorkingFileService,
    WritableEncoding, WriteEol, WriteFileOptions, WrittenFile,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::Result;

#[expect(dead_code, reason = "a compile-time check: never called")]
async fn read_and_write_signatures(s: &WorkingFileService, session: &Arc<RepositorySession>) {
    let _read: Result<WorkingFile> = s.read(session, "a", &ReadFileOptions::default()).await;
    let options = WriteFileOptions::new(WritableEncoding::Utf8, WriteEol::Lf);
    let _write: Result<CommandResult<WrittenFile>> = s
        .write(session, "a", "x", &options, &RunOptions::default())
        .await;
}

#[expect(dead_code, reason = "a compile-time check: never called")]
async fn change_detection_signatures(s: &WorkingFileService, session: &Arc<RepositorySession>) {
    let seen = FileVersion {
        mtime_ms: 0.0,
        size: 0,
    };
    let _changed: Result<ExternalChange> = s
        .changed_since(session, "a", Some(&seen), &ReadFileOptions::default())
        .await;
    let _version: Result<Option<FileVersion>> =
        s.version(session, "a", &ReadFileOptions::default()).await;
}

#[test]
fn has_the_sketched_read_and_write_signatures() {
    // The check is `read_and_write_signatures` compiling.
    let f: fn(&WorkingFileService, &Arc<RepositorySession>) = |_, _| {};
    let _ = f;
}

#[test]
fn offers_external_change_detection() {
    // The check is `change_detection_signatures` compiling.
    assert_eq!(
        serde_json::to_value(ExternalChange::Created).unwrap(),
        "created"
    );
}

#[test]
fn requires_encoding_and_eol_when_writing_the_rest_is_optional() {
    let o = WriteFileOptions::new(WritableEncoding::Latin1, WriteEol::Keep);
    assert_eq!(o.encoding, WritableEncoding::Latin1);
    let stage: Option<bool> = o.stage;
    let expected: ExpectedVersion = o.expected;
    assert_eq!((stage, expected, o.bom), (None, ExpectedVersion::Any, None));
}
