//! `BlobService`: file content at a revision, decoded to text when it is text (F-035, F-039).
//! Port of `queries/blob-service.ts`.

use std::sync::Arc;

use gitaverse_domain::{
    Blob, EolStyle, RepoRelativePath, Revspec, TextEncodingName, decode_text, detect_encoding,
    detect_eol, sniff_mime,
};
use gitaverse_kernel::{CallOptions, Priority, Result, TimerSource};
use gitaverse_ports::BlobReadOptions;
use serde::{Deserialize, Serialize};

use crate::internal::call::{invalid_argument, scoped};
use crate::internal::revs::{oid_revspec, resolve_rev};
use crate::session_view::QuerySession;
use crate::types::QueryServiceDeps;

/// Largest byte cap accepted (JavaScript's `Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Decoded text of a blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobText {
    /// The encoding (never `Binary`).
    pub encoding: TextEncodingName,
    /// Line endings of the text.
    pub eol: EolStyle,
    /// The decoded text (without a byte order mark).
    pub content: String,
    /// Some bytes could not be decoded (replaced with U+FFFD), e.g. a cut multi-byte sequence.
    pub lossy: bool,
    /// The bytes started with a byte order mark (not part of `content`).
    pub bom: bool,
}

/// A blob plus its text when it is not binary (TS `Blob & { text? }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobView {
    /// The blob (`info.mime` filled from the content and the path when the engine had none).
    #[serde(flatten)]
    pub blob: Blob,
    /// The decoded text; `None` for binary content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<BlobText>,
}

/// Options of [`BlobService::read`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobReadRequest {
    /// Read at most this many bytes (a positive integer); `truncated` reports a cut.
    pub max_bytes: u64,
}

/// Reads blobs (Facade over `BlobPort` and the text codecs).
///
/// `rev` is resolved to a commit id under a snapshot read, so the cache key (commit, path, byte
/// cap) names immutable content; blobs are cached in `SessionCaches::blobs` (byte-bounded,
/// shared session budget). Binary content (NUL bytes, control characters, the engine's binary
/// sniff, unless the bytes are recognisably UTF-16) gets no `text`; `info.mime` is filled from
/// the content and the path when the engine reports none (image diffs, F-039).
pub struct BlobService {
    clock: Option<Arc<dyn TimerSource>>,
}

impl std::fmt::Debug for BlobService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlobService").finish_non_exhaustive()
    }
}

impl Default for BlobService {
    fn default() -> Self {
        Self::new(QueryServiceDeps::default())
    }
}

impl BlobService {
    /// A service with `deps`.
    pub fn new(deps: QueryServiceDeps) -> Self {
        Self { clock: deps.clock }
    }

    /// The content of `path` at `rev`.
    ///
    /// # Errors
    ///
    /// `NotFound` when `path` does not exist at `rev`, `UnknownRevision` for `rev`,
    /// `InvalidArgument` for a `max_bytes` that is not a positive safe integer; engine errors;
    /// `Cancelled`/`Timeout`.
    pub async fn read(
        &self,
        session: &QuerySession,
        rev: &Revspec,
        path: &RepoRelativePath,
        opts: &BlobReadRequest,
        o: &CallOptions,
    ) -> Result<BlobView> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Interactive,
            |scope| async move {
                if opts.max_bytes < 1 || opts.max_bytes > MAX_SAFE_INTEGER {
                    return Err(invalid_argument(
                        "error.blob.maxBytes",
                        "The byte limit must be a positive integer.",
                        &[],
                    ));
                }
                let oid = resolve_rev(session, rev, &scope).await?;
                let key = format!("blob:{oid}:{}:{path}", opts.max_bytes);
                if let Some(cached) = session.caches.blobs.get(&key) {
                    return Ok(with_text(cached));
                }
                let at = oid_revspec(oid.as_str())?;
                let blob = session
                    .engine
                    .blob
                    .read(
                        &session.info,
                        &at,
                        path,
                        &BlobReadOptions {
                            max_bytes: Some(opts.max_bytes),
                        },
                        &scope,
                    )
                    .await?;
                let blob = with_mime(blob, path.as_str());
                session.caches.blobs.set(&key, blob.clone());
                Ok(with_text(blob))
            },
        )
        .await
    }
}

/// Fills `info.mime` from the content and the path when the engine reported none.
fn with_mime(mut blob: Blob, path: &str) -> Blob {
    if blob.info.mime.is_none() {
        blob.info.mime = sniff_mime(&blob.bytes, Some(path)).map(str::to_owned);
    }
    blob
}

/// Adds the decoded text to a blob whose MIME type is already filled in.
fn with_text(blob: Blob) -> BlobView {
    let detected = detect_encoding(&blob.bytes, None);
    if detected.encoding == TextEncodingName::Binary {
        return BlobView { blob, text: None };
    }
    // Git's NUL sniff calls BOM-less UTF-16 binary; the encoding detector recognises it.
    let utf16 = matches!(
        detected.encoding,
        TextEncodingName::Utf16Le | TextEncodingName::Utf16Be
    );
    if blob.info.is_binary && !utf16 {
        return BlobView { blob, text: None };
    }
    let decoded = decode_text(&blob.bytes, detected.encoding.as_str());
    let text = BlobText {
        encoding: detected.encoding,
        eol: detect_eol(&decoded.text),
        content: decoded.text,
        lossy: decoded.lossy,
        bom: detected.bom,
    };
    BlobView {
        blob,
        text: Some(text),
    }
}

/// Adds the MIME sniff and the decoded text to a blob (TS `decorate`).
#[cfg(test)]
pub(crate) fn decorate(blob: Blob, path: &str) -> BlobView {
    with_text(with_mime(blob, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_domain::{BlobInfo, Oid};

    fn blob(bytes: Vec<u8>, info: BlobInfo) -> Blob {
        Blob {
            oid: Oid::parse(&"a".repeat(40)).unwrap(),
            size: bytes.len() as u64,
            bytes,
            truncated: false,
            info,
        }
    }

    #[test]
    fn keeps_an_engine_mime_type_and_leaves_binary_blobs_without_text() {
        let d = decorate(
            blob(
                vec![1, 0, 2],
                BlobInfo {
                    is_binary: true,
                    mime: Some("application/x-foo".into()),
                    size: 3,
                },
            ),
            "x",
        );
        assert_eq!(d.blob.info.mime.as_deref(), Some("application/x-foo"));
        assert_eq!(d.text, None);
    }

    #[test]
    fn control_character_noise_is_binary_even_when_the_engine_said_text() {
        let noise: Vec<u8> = (0..64).map(|i| if i % 2 == 0 { 1 } else { 2 }).collect();
        let d = decorate(
            blob(
                noise,
                BlobInfo {
                    is_binary: false,
                    mime: None,
                    size: 64,
                },
            ),
            "n",
        );
        assert_eq!(d.text, None);
    }

    #[test]
    fn invalid_utf8_cut_in_the_middle_falls_back_to_latin1_or_reports_lossy() {
        let d = decorate(
            blob(
                vec![0x68, 0xc3],
                BlobInfo {
                    is_binary: false,
                    mime: None,
                    size: 2,
                },
            ),
            "cut.txt",
        );
        let text = d.text.unwrap();
        assert_eq!(text.content.encode_utf16().count(), 2);
    }
}
