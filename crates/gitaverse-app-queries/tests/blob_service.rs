//! Port of `queries/blob-service.test.ts` (the `decorate` cases are unit tests in
//! `src/blob_service.rs`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; one-letter names as in the TS suites"
)]

mod support;

use gitaverse_app_queries::{BlobReadRequest, BlobService, BlobText};
use gitaverse_application_testing::queries::{QueryTestSession, repo_builder, session_of};
use gitaverse_domain::{EolStyle, RepoRelativePath, Revspec, TextEncodingName, encode_text};
use gitaverse_kernel::ErrorCode;
use gitaverse_testing::read_model::{ReadModelMethod, ScenarioBuilder, ScenarioCommit};
use support::{cancelled, code, o, run};

const PNG: [u8; 12] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d,
];

async fn open() -> (QueryTestSession, ScenarioBuilder) {
    let b = repo_builder()
        .commit(
            "a",
            ScenarioCommit::new()
                .file("utf8 é.txt", "héllo\nwörld\n")
                .file("crlf.txt", "a\r\nb\r\n")
                .file("mixed.txt", "a\r\nb\n")
                .file("utf16le.txt", encode_text("hi\nthere\n", "utf-16le", true))
                .file(
                    "utf16be-nobom.txt",
                    encode_text("hello world, this is UTF-16\n", "utf-16be", false),
                )
                .file("latin1.txt", [0x63_u8, 0x61, 0x66, 0xe9, 0x0a])
                .file("image", PNG)
                .file("empty.txt", ""),
        )
        .commit("b", ScenarioCommit::new().file("utf8 é.txt", "changed\n"));
    let s = session_of(b.build(), None).await;
    (s, b)
}

fn rev() -> Revspec {
    Revspec::parse("HEAD").unwrap()
}

fn p(x: &str) -> RepoRelativePath {
    RepoRelativePath::parse(x).unwrap()
}

fn cap(max_bytes: u64) -> BlobReadRequest {
    BlobReadRequest { max_bytes }
}

#[test]
fn decodes_utf8_paths_with_spaces_and_non_ascii_and_reports_eols() {
    run(async {
        let (s, _) = open().await;
        let blobs = BlobService::default();
        let r = blobs
            .read(
                &s,
                &Revspec::parse("HEAD~1").unwrap(),
                &p("utf8 é.txt"),
                &cap(1 << 20),
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(
            r.text,
            Some(BlobText {
                encoding: TextEncodingName::Utf8,
                eol: EolStyle::Lf,
                content: "héllo\nwörld\n".into(),
                lossy: false,
                bom: false,
            })
        );
        let crlf = blobs
            .read(&s, &rev(), &p("crlf.txt"), &cap(100), &o())
            .await
            .unwrap();
        let text = crlf.text.unwrap();
        assert_eq!(text.eol, EolStyle::Crlf);
        assert_eq!(text.content, "a\r\nb\r\n");
        let mixed = blobs
            .read(&s, &rev(), &p("mixed.txt"), &cap(100), &o())
            .await
            .unwrap();
        assert_eq!(mixed.text.unwrap().eol, EolStyle::Mixed);
        let empty = blobs
            .read(&s, &rev(), &p("empty.txt"), &cap(100), &o())
            .await
            .unwrap();
        let text = empty.text.unwrap();
        assert_eq!(text.content, "");
        assert_eq!(text.eol, EolStyle::None);
        s.dispose().await;
    });
}

#[test]
fn decodes_utf16_with_and_without_a_bom_and_latin1() {
    run(async {
        let (s, _) = open().await;
        let blobs = BlobService::default();
        let le = blobs
            .read(&s, &rev(), &p("utf16le.txt"), &cap(100), &o())
            .await
            .unwrap();
        let text = le.text.unwrap();
        assert_eq!(text.encoding, TextEncodingName::Utf16Le);
        assert_eq!(text.content, "hi\nthere\n");
        assert!(text.bom);
        let be = blobs
            .read(&s, &rev(), &p("utf16be-nobom.txt"), &cap(1000), &o())
            .await
            .unwrap();
        assert!(be.blob.info.is_binary);
        let text = be.text.unwrap();
        assert_eq!(text.encoding, TextEncodingName::Utf16Be);
        assert_eq!(text.content, "hello world, this is UTF-16\n");
        let latin = blobs
            .read(&s, &rev(), &p("latin1.txt"), &cap(100), &o())
            .await
            .unwrap();
        let text = latin.text.unwrap();
        assert_eq!(text.encoding, TextEncodingName::Latin1);
        assert_eq!(text.content, "café\n");
        s.dispose().await;
    });
}

#[test]
fn binary_content_has_no_text_and_gets_a_sniffed_mime_type() {
    run(async {
        let (s, _) = open().await;
        let r = BlobService::default()
            .read(&s, &rev(), &p("image"), &cap(100), &o())
            .await
            .unwrap();
        assert_eq!(r.text, None);
        assert_eq!(r.blob.info.mime.as_deref(), Some("image/png"));
        s.dispose().await;
    });
}

#[test]
fn caches_by_resolved_commit_path_and_byte_cap() {
    run(async {
        let (s, b) = open().await;
        let blobs = BlobService::default();
        blobs
            .read(&s, &rev(), &p("crlf.txt"), &cap(100), &o())
            .await
            .unwrap();
        blobs
            .read(
                &s,
                &Revspec::from(b.oid("b")),
                &p("crlf.txt"),
                &cap(100),
                &o(),
            )
            .await
            .unwrap();
        blobs
            .read(
                &s,
                &Revspec::parse("main").unwrap(),
                &p("crlf.txt"),
                &cap(100),
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::BlobRead), 1);
        blobs
            .read(&s, &rev(), &p("crlf.txt"), &cap(3), &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::BlobRead), 2);
        let cut = blobs
            .read(&s, &rev(), &p("crlf.txt"), &cap(3), &o())
            .await
            .unwrap();
        assert!(cut.blob.truncated);
        assert_eq!(cut.text.unwrap().content, "a\r\n");
        s.dispose().await;
    });
}

#[test]
fn rejects_bad_byte_caps_and_propagates_not_found_unknown_revision_and_cancellation() {
    run(async {
        let (s, _) = open().await;
        let blobs = BlobService::default();
        // TS also rejects -1, 1.5 and Infinity; a Rust cap is a `u64`, so 0 and values above
        // `Number.MAX_SAFE_INTEGER` remain.
        for max_bytes in [0, 1 << 53, u64::MAX] {
            assert_eq!(
                code(
                    blobs
                        .read(&s, &rev(), &p("crlf.txt"), &cap(max_bytes), &o())
                        .await
                ),
                ErrorCode::InvalidArgument
            );
        }
        assert_eq!(
            code(blobs.read(&s, &rev(), &p("missing"), &cap(10), &o()).await),
            ErrorCode::NotFound
        );
        assert_eq!(
            code(
                blobs
                    .read(
                        &s,
                        &Revspec::parse("nope").unwrap(),
                        &p("crlf.txt"),
                        &cap(10),
                        &o()
                    )
                    .await
            ),
            ErrorCode::UnknownRevision
        );
        assert_eq!(
            code(
                blobs
                    .read(&s, &rev(), &p("crlf.txt"), &cap(10), &cancelled())
                    .await
            ),
            ErrorCode::Cancelled
        );
        s.dispose().await;
    });
}
