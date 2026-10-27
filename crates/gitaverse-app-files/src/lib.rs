//! Gitaverse application layer (L3), working files: `WorkingFileService`, the backend of the
//! built-in editor. It reads and saves worktree files with encoding and line-ending
//! detection/choice, saves and stages as one undoable command, protects against path escapes and
//! symbolic links and detects external changes (features F-144 backend, F-037).
//!
//! Port of `packages/application/src/files` (TS module M-45). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crates `gitaverse-app-commands`, `gitaverse-app-local`,
//! `gitaverse-app-session` (rust-port-plan.md §3), and only on their public items. The TS
//! production code imports only `../commands/index.js` and `../session/index.js`; `local` is
//! used by the tests (its `__fixtures__`, through `gitaverse-application-testing`).
//!
//! This crate does no I/O: files go through `FileSystemPort` and git through the command
//! engine (`clippy.toml` bans the `std` I/O APIs).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `WorkingFileService`, `WorkingFileServiceDeps` | [`WorkingFileService`], [`WorkingFileServiceDeps`] |
//! | `registerWorkingFileHandlers`, `workingFileHandlers`, `WorkingFileHandlerDeps` | [`register_working_file_handlers`], [`working_file_handlers`], [`WorkingFileHandlerDeps`] |
//! | `fileWriteSchema` (zod), `FileWriteParams` | [`parse_file_write_params`] (serde + validation), [`FileWriteParams`] |
//! | `defaultMaxFileBytes`, `fileWriteKind`, `writableEncodings`, `writeEols` | [`DEFAULT_MAX_FILE_BYTES`], [`FILE_WRITE_KIND`], [`WRITABLE_ENCODINGS`], [`WRITE_EOLS`] |
//! | `ExternalChange`, `FileVersion`, `ReadFileOptions`, `WritableEncoding`, `WorkingFile`, `WriteEol`, `WriteFileOptions`, `WrittenFile` | same names |
//! | `resolveWorkingFilePath`, `WorktreePath` | [`resolve_working_file_path`], [`WorktreePath`] |
//! | `fileFingerprint` | [`file_fingerprint`] |
//! | `expected?: FileVersion \| null` | [`ExpectedVersion`] (`Any` / `Absent` / `Version`) |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! # Items other crates need beyond the TS barrel
//!
//! - [`files_internal`]: the codec (`decodeFile`, `encodeContent`), `locate` and the
//!   `file.write` handler itself (`fileWriteHandler`). Outside the TS barrel; public for the
//!   ported tests (integration tests, `tests/`), which TS imports from the module's files.
//! - [`ExpectedVersion`]: the Rust form of the TS `expected?: FileVersion | null` (no TS
//!   name).

mod codec;
mod fingerprint;
mod handler;
mod paths;
mod register;
mod service;
mod support;
mod types;

pub use fingerprint::fingerprint as file_fingerprint;
pub use handler::{FileWriteParams, parse_file_write_params};
pub use paths::{WorktreePath, resolve_worktree_path as resolve_working_file_path};
pub use register::{WorkingFileHandlerDeps, register_working_file_handlers, working_file_handlers};
pub use service::{WorkingFileService, WorkingFileServiceDeps};
pub use types::{
    DEFAULT_MAX_FILE_BYTES, ExpectedVersion, ExternalChange, FILE_WRITE_KIND, FileVersion,
    ReadFileOptions, WRITABLE_ENCODINGS, WRITE_EOLS, WorkingFile, WritableEncoding, WriteEol,
    WriteFileOptions, WrittenFile,
};

/// Items outside the TS barrel (TS `files/codec.ts`, `files/paths.ts` and
/// `files/handler.ts`), public for the ported tests and for hosts that need the same checks.
pub mod files_internal {
    pub use crate::codec::{DecodedFile, EncodeSpec, decode_file, encode_content};
    pub use crate::handler::{FileWriteHandler, file_write_handler};
    pub use crate::paths::{Located, locate};
    pub use crate::register::WorkingFileHandlerDeps as FileWriteDeps;
}
