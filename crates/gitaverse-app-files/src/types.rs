//! Public records of the working-file service (features F-144 backend, F-037). Port of
//! `files/types.ts`.

use gitaverse_domain::{EolStyle, LineEnding, TextEncodingName};
use gitaverse_kernel::CallOptions;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Encodings a file can be saved in (`binary` is read-only: it means "not text"; TS
/// `WritableEncoding`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WritableEncoding {
    /// UTF-8.
    #[serde(rename = "utf-8")]
    Utf8,
    /// UTF-16, little endian.
    #[serde(rename = "utf-16le")]
    Utf16Le,
    /// UTF-16, big endian.
    #[serde(rename = "utf-16be")]
    Utf16Be,
    /// ISO-8859-1.
    #[serde(rename = "latin1")]
    Latin1,
}

impl WritableEncoding {
    /// The TS name (`utf-8`, ...), accepted by the domain codecs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16Le => "utf-16le",
            Self::Utf16Be => "utf-16be",
            Self::Latin1 => "latin1",
        }
    }

    /// The writable encoding of a detected one (`None` for `binary`).
    pub const fn of(encoding: TextEncodingName) -> Option<Self> {
        match encoding {
            TextEncodingName::Utf8 => Some(Self::Utf8),
            TextEncodingName::Utf16Le => Some(Self::Utf16Le),
            TextEncodingName::Utf16Be => Some(Self::Utf16Be),
            TextEncodingName::Latin1 => Some(Self::Latin1),
            TextEncodingName::Binary => None,
        }
    }
}

/// The encodings [`WritableEncoding`] lists, for validation (TS `writableEncodings`).
pub const WRITABLE_ENCODINGS: [WritableEncoding; 4] = [
    WritableEncoding::Utf8,
    WritableEncoding::Utf16Le,
    WritableEncoding::Utf16Be,
    WritableEncoding::Latin1,
];

/// Line endings of a save: rewrite to LF or CRLF, or keep the content's endings as they are
/// (TS `WriteEol`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WriteEol {
    /// Rewrite to `\n`.
    Lf,
    /// Rewrite to `\r\n`.
    Crlf,
    /// Leave the endings untouched.
    Keep,
}

impl WriteEol {
    /// The line ending to rewrite to (`None` for [`Keep`](Self::Keep)).
    pub const fn line_ending(self) -> Option<LineEnding> {
        match self {
            Self::Lf => Some(LineEnding::Lf),
            Self::Crlf => Some(LineEnding::Crlf),
            Self::Keep => None,
        }
    }
}

/// The line-ending choices of [`WriteEol`], for validation (TS `writeEols`).
pub const WRITE_EOLS: [WriteEol; 3] = [WriteEol::Lf, WriteEol::Crlf, WriteEol::Keep];

/// What identifies the state of a file for stale-write detection: the modification time and the
/// size reported by the file system. Plain JSON (TS `FileVersion`).
///
/// `mtime_ms` is a JSON number as in TS (Node reports fractional milliseconds); a whole value
/// is written without a fraction (`1700000000000`, not `1700000000000.0`), so the JSON is the
/// one TS writes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileVersion {
    /// Last modification, milliseconds since the Unix epoch.
    #[serde(serialize_with = "serialize_ms")]
    pub mtime_ms: f64,
    /// Size in bytes.
    pub size: u64,
}

impl FileVersion {
    /// The version of a `stat` result.
    pub fn of(mtime_ms: i64, size: u64) -> Self {
        Self {
            mtime_ms: ms_to_f64(mtime_ms),
            size,
        }
    }
}

/// Milliseconds as a JSON number (exact below 2^53, which covers every real timestamp).
#[expect(
    clippy::cast_precision_loss,
    reason = "TS keeps mtimeMs as a double; timestamps are far below 2^53"
)]
pub(crate) fn ms_to_f64(ms: i64) -> f64 {
    ms as f64
}

/// Writes a whole number without a fraction, as JavaScript's `JSON.stringify` does.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature serde's serialize_with requires"
)]
fn serialize_ms<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    const SAFE: f64 = 9_007_199_254_740_991.0;
    if v.fract() == 0.0 && v.abs() <= SAFE {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "whole and within the safe integer range: exact"
        )]
        let whole = *v as i64;
        s.serialize_i64(whole)
    } else {
        s.serialize_f64(*v)
    }
}

/// The stale-write check of a save (TS `expected?: FileVersion | null`, zod
/// `.nullable().optional()`): omitted, `null` or a version. Serialised as `null` or the version;
/// [`Any`](Self::Any) is left out of the JSON (`skip_serializing_if = "ExpectedVersion::is_any"`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum ExpectedVersion {
    /// No check (TS omitted).
    #[default]
    Any,
    /// The file must not exist (TS `null`).
    Absent,
    /// The file must still have this version.
    Version(FileVersion),
}

impl ExpectedVersion {
    /// Whether no check is asked for (the field is then left out of the JSON).
    pub fn is_any(&self) -> bool {
        matches!(self, Self::Any)
    }
}

impl From<Option<FileVersion>> for ExpectedVersion {
    fn from(v: Option<FileVersion>) -> Self {
        v.map_or(Self::Absent, Self::Version)
    }
}

impl Serialize for ExpectedVersion {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Any | Self::Absent => s.serialize_none(),
            Self::Version(v) => s.serialize_some(v),
        }
    }
}

impl<'de> Deserialize<'de> for ExpectedVersion {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Option::<FileVersion>::deserialize(d).map(Self::from)
    }
}

/// A file of the worktree as read for editing (TS `WorkingFile`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of the file, as in TypeScript"
)]
pub struct WorkingFile {
    /// Repository-relative path with forward slashes.
    pub path: String,
    /// True when the bytes are not text (NUL bytes, mostly control characters): `content` is
    /// empty.
    pub binary: bool,
    /// The decoded text with its original line endings (`""` for a binary file).
    pub content: String,
    /// Detected (or hinted) encoding; `binary` for binary files.
    pub encoding: TextEncodingName,
    /// Whether the bytes started with a byte order mark (not part of `content`).
    pub bom: bool,
    /// Line endings found in `content`.
    pub eol: EolStyle,
    /// True when some bytes could not be represented and became U+FFFD: saving would change
    /// them.
    pub lossy: bool,
    /// True when the path is a symbolic link inside the worktree (such files cannot be written).
    pub symlink: bool,
    /// Pass it back as `expected` when saving to detect changes made in between.
    pub version: FileVersion,
}

/// Options of `WorkingFileService::read` (TS `ReadFileOptions`, which extends `CallOptions`).
#[derive(Debug, Clone, Default)]
pub struct ReadFileOptions {
    /// Preferred encoding, honoured when the bytes decode losslessly with it.
    pub encoding: Option<String>,
    /// Largest file read, in bytes (default [`DEFAULT_MAX_FILE_BYTES`]).
    pub max_bytes: Option<u64>,
    /// Cancellation and timeout of the file system calls.
    pub call: CallOptions,
}

impl From<CallOptions> for ReadFileOptions {
    fn from(call: CallOptions) -> Self {
        Self {
            call,
            ..Self::default()
        }
    }
}

/// Options of `WorkingFileService::write` (TS `WriteFileOptions`).
#[derive(Debug, Clone, PartialEq)]
pub struct WriteFileOptions {
    /// The encoding of the saved bytes.
    pub encoding: WritableEncoding,
    /// The line endings of the saved bytes.
    pub eol: WriteEol,
    /// Write a byte order mark (UTF-8 and UTF-16 only; default false).
    pub bom: Option<bool>,
    /// Stage the file after writing it (one undo step covers both). Default false.
    pub stage: Option<bool>,
    /// The version the editor loaded: the save fails with `Stale` when the file changed since.
    /// [`ExpectedVersion::Absent`] (TS `null`) means the file must not exist;
    /// [`ExpectedVersion::Any`] (TS omitted, the default): no check.
    pub expected: ExpectedVersion,
}

impl WriteFileOptions {
    /// Options with `encoding` and `eol` and every optional member unset.
    pub fn new(encoding: WritableEncoding, eol: WriteEol) -> Self {
        Self {
            encoding,
            eol,
            bom: None,
            stage: None,
            expected: ExpectedVersion::Any,
        }
    }
}

/// The value of a successful save (plain JSON, journaled for undo; TS `WrittenFile`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrittenFile {
    /// Repository-relative path.
    pub path: String,
    /// The file did not exist before.
    pub created: bool,
    /// False when the bytes were identical to the file's content (nothing was rewritten).
    pub changed: bool,
    /// Bytes written.
    pub bytes: u64,
    /// Whether the file was staged.
    pub staged: bool,
    /// Directories the save created, outermost first.
    pub created_dirs: Vec<String>,
    /// Fingerprint of the bytes before (`None`: the file did not exist).
    pub before: Option<String>,
    /// Fingerprint of the bytes after.
    pub after: String,
    /// Tree of the index after staging (`None` when not staged or not computable).
    pub index_after: Option<String>,
    /// The new version of the file, for the next `expected`.
    pub version: FileVersion,
}

/// How a file differs from a version seen earlier (TS `ExternalChange`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExternalChange {
    /// Same modification time and size.
    Unchanged,
    /// Different modification time or size.
    Modified,
    /// The file existed and is gone.
    Deleted,
    /// The file did not exist and does now.
    Created,
}

/// Default cap for reading and writing, in bytes (TS `defaultMaxFileBytes`).
pub const DEFAULT_MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// The command kind of a save (TS `fileWriteKind`).
pub const FILE_WRITE_KIND: &str = "file.write";

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn file_version_json_is_the_ts_json() {
        let v = FileVersion::of(1_700_000_000_123, 3);
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            r#"{"mtimeMs":1700000000123,"size":3}"#
        );
        let frac = FileVersion {
            mtime_ms: 1.5,
            size: 0,
        };
        assert_eq!(
            serde_json::to_value(frac).unwrap(),
            json!({ "mtimeMs": 1.5, "size": 0 })
        );
        let back: FileVersion =
            serde_json::from_str(r#"{"mtimeMs":1700000000123.456,"size":3}"#).unwrap();
        assert!((back.mtime_ms - 1_700_000_000_123.456).abs() < 1e-3);
    }

    #[test]
    fn enums_use_the_ts_strings() {
        assert_eq!(
            serde_json::to_value(WRITABLE_ENCODINGS).unwrap(),
            json!(["utf-8", "utf-16le", "utf-16be", "latin1"])
        );
        assert_eq!(
            serde_json::to_value(WRITE_EOLS).unwrap(),
            json!(["lf", "crlf", "keep"])
        );
        assert_eq!(
            serde_json::to_value(ExternalChange::Unchanged).unwrap(),
            json!("unchanged")
        );
        for e in WRITABLE_ENCODINGS {
            assert_eq!(serde_json::to_value(e).unwrap(), json!(e.as_str()));
        }
        assert_eq!(WritableEncoding::of(TextEncodingName::Binary), None);
        assert_eq!(
            WritableEncoding::of(TextEncodingName::Latin1),
            Some(WritableEncoding::Latin1)
        );
        assert_eq!(WriteEol::Keep.line_ending(), None);
        assert_eq!(DEFAULT_MAX_FILE_BYTES, 16_777_216);
        assert_eq!(FILE_WRITE_KIND, "file.write");
    }

    #[test]
    fn expected_version_keeps_absent_null_and_a_version_apart() {
        let v = FileVersion::of(5, 3);
        assert_eq!(
            serde_json::to_value(ExpectedVersion::Version(v)).unwrap(),
            json!({ "mtimeMs": 5, "size": 3 })
        );
        assert_eq!(
            serde_json::to_value(ExpectedVersion::Absent).unwrap(),
            Value::Null
        );
        assert_eq!(
            serde_json::from_value::<ExpectedVersion>(Value::Null).unwrap(),
            ExpectedVersion::Absent
        );
        assert_eq!(
            serde_json::from_value::<ExpectedVersion>(json!({ "mtimeMs": 5, "size": 3 })).unwrap(),
            ExpectedVersion::Version(v)
        );
        assert!(ExpectedVersion::default().is_any());
        assert!(!ExpectedVersion::Absent.is_any());
    }
}
