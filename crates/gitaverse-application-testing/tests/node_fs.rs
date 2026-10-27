//! Port of `node-fs.int.test.ts`: `node_file_system` against a temporary directory. Results are
//! `NotFound`/`Io` errors, never panics, and paths with spaces and non-ASCII characters work.
//! (Real file system, no git: not `real-git`.)

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use std::path::Path;

use gitaverse_application_testing::node_file_system;
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{DirEntry, FileKind, RemoveOptions};

fn code<T>(r: &Result<T>) -> Option<ErrorCode> {
    r.as_ref().err().map(gitaverse_kernel::AppError::code)
}

fn errno<T>(r: &Result<T>) -> Option<String> {
    r.as_ref()
        .err()
        .and_then(|e| e.details().get("errno"))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

fn remove(recursive: bool) -> RemoveOptions {
    RemoveOptions { recursive }
}

#[test]
fn writes_atomically_and_reads_back_bytes_and_text_crlf_intact() {
    smol::block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let fs = node_file_system();
        let o = CallOptions::default();
        let p = dir.path().join("só espaço ü.txt");
        fs.write_file_atomic(&p, b"one\r\ntwo\n", &o).await.unwrap();
        assert_eq!(fs.read_text(&p, &o).await.unwrap(), "one\r\ntwo\n");
        assert_eq!(fs.read_file(&p, &o).await.unwrap(), b"one\r\ntwo\n");
        assert!(fs.exists(&p, &o).await);
        let tmp_left = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(tmp_left, 1, "no temporary file is left behind");
    });
}

#[test]
fn stats_files_and_directories_and_reports_a_missing_path_as_none() {
    smol::block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let fs = node_file_system();
        let o = CallOptions::default();
        let p = dir.path().join("stat.txt");
        fs.write_file_atomic(&p, &[1, 2, 3], &o).await.unwrap();
        let file = fs.stat(&p, &o).await.unwrap().unwrap();
        assert_eq!(file.kind, FileKind::File);
        assert_eq!(file.size, 3);
        let d = fs.stat(dir.path(), &o).await.unwrap().unwrap();
        assert_eq!(d.kind, FileKind::Directory);
        assert!(
            fs.stat(&dir.path().join("missing"), &o)
                .await
                .unwrap()
                .is_none()
        );
    });
}

#[test]
fn answers_not_found_for_a_missing_file_and_io_for_other_failures_with_the_path() {
    smol::block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let fs = node_file_system();
        let o = CallOptions::default();
        let missing = dir.path().join("nope.txt");
        let r = fs.read_file(&missing, &o).await;
        assert_eq!(code(&r), Some(ErrorCode::NotFound));
        assert_eq!(
            r.as_ref().unwrap_err().details().path(),
            Some(missing.to_string_lossy().as_ref())
        );
        assert_eq!(errno(&r).as_deref(), Some("ENOENT"));
        assert_eq!(
            code(&fs.read_dir(&missing, &o).await),
            Some(ErrorCode::NotFound)
        );
        assert_eq!(
            code(&fs.realpath(&missing, &o).await),
            Some(ErrorCode::NotFound)
        );
        // Reading a directory as a file is EISDIR.
        let dir_read = fs.read_text(dir.path(), &o).await;
        assert_eq!(code(&dir_read), Some(ErrorCode::Io));
        assert_eq!(errno(&dir_read).as_deref(), Some("EISDIR"));
    });
}

#[cfg(unix)]
#[test]
fn lists_entries_with_their_kinds_without_following_symbolic_links() {
    smol::block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let fs = node_file_system();
        let o = CallOptions::default();
        let root = dir.path().join("list");
        fs.mkdirp(&root.join("sub").join("deep"), &o).await.unwrap();
        fs.write_file_atomic(&root.join("f.txt"), b"f", &o)
            .await
            .unwrap();
        std::os::unix::fs::symlink("f.txt", root.join("link")).unwrap();
        let mut entries: Vec<DirEntry> = fs.read_dir(&root, &o).await.unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let shape: Vec<(String, FileKind)> = entries
            .iter()
            .map(|e| (e.name.to_string_lossy().into_owned(), e.kind))
            .collect();
        assert_eq!(
            shape,
            [
                ("f.txt".to_owned(), FileKind::File),
                ("link".to_owned(), FileKind::Symlink),
                ("sub".to_owned(), FileKind::Directory),
            ]
        );
        let via_link = fs.stat(&root.join("link"), &o).await.unwrap().unwrap();
        assert_eq!(via_link.kind, FileKind::File);
        let real = fs.realpath(&root.join("link"), &o).await.unwrap();
        assert!(real.ends_with(Path::new("list").join("f.txt")));
    });
}

#[test]
fn renames_and_removes_recursively_when_asked() {
    smol::block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let fs = node_file_system();
        let o = CallOptions::default();
        let root = dir.path().join("rm");
        fs.mkdirp(&root.join("a"), &o).await.unwrap();
        fs.write_file_atomic(&root.join("a").join("x.txt"), b"x", &o)
            .await
            .unwrap();
        fs.rename(&root.join("a").join("x.txt"), &root.join("y.txt"), &o)
            .await
            .unwrap();
        assert!(fs.exists(&root.join("y.txt"), &o).await);
        fs.remove(&root.join("a"), &remove(false), &o)
            .await
            .unwrap();
        fs.remove(&root.join("missing"), &remove(false), &o)
            .await
            .unwrap();
        fs.mkdirp(&root.join("tree").join("inner"), &o)
            .await
            .unwrap();
        let not_empty = fs.remove(&root.join("tree"), &remove(false), &o).await;
        assert_eq!(code(&not_empty), Some(ErrorCode::Io));
        assert_eq!(errno(&not_empty).as_deref(), Some("ENOTEMPTY"));
        fs.remove(&root.join("tree"), &remove(true), &o)
            .await
            .unwrap();
        assert!(!fs.exists(&root.join("tree"), &o).await);
        fs.remove(&root.join("y.txt"), &remove(false), &o)
            .await
            .unwrap();
        assert!(!fs.exists(&root.join("y.txt"), &o).await);
    });
}
