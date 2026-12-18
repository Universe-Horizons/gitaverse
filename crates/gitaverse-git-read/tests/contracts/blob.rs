//! Contract of `BlobPort` (file contents and trees at revisions). Port of
//! `read/contracts/blob.contract.ts`.

use gitaverse_domain::{RepoRelativePath, Revspec, TreeEntryType};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{BlobPort, BlobReadOptions};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};
use serde_json::json;

use crate::support::{ReadSubject, aborted, err_code, hex_length, is_unborn, json, o, ok, text};

/// The maker of every case.
pub(crate) type Make = ContractMake<ReadSubject<dyn BlobPort>>;

fn path(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn none() -> BlobReadOptions {
    BlobReadOptions::default()
}

fn max(n: u64) -> BlobReadOptions {
    BlobReadOptions { max_bytes: Some(n) }
}

async fn read(
    s: &ReadSubject<dyn BlobPort>,
    r: &str,
    p: &str,
    opts: BlobReadOptions,
) -> gitaverse_kernel::Result<gitaverse_domain::Blob> {
    s.port.read(&s.info, &rev(r), &path(p), &opts, &o()).await
}

/// `%s: the root tree of HEAD lists, and its files read back`.
pub(crate) async fn the_root_tree_of_head_lists_and_its_files_read_back(make: &Make, scenario: S) {
    let s = make.make(scenario).await;
    let (port, info) = (&s.port, &s.info);
    let root = port.ls_tree(info, &rev("HEAD"), None, &o()).await;
    if is_unborn(scenario) {
        assert_eq!(err_code(root), ErrorCode::UnknownRevision);
        assert_eq!(
            err_code(
                port.read(info, &rev("HEAD"), &path("README.md"), &none(), &o())
                    .await
            ),
            ErrorCode::UnknownRevision
        );
        return;
    }
    let entries = ok(root);
    assert!(!entries.is_empty());
    for e in &entries {
        assert_eq!(e.oid.as_str().len(), hex_length(info));
        assert!(matches!(
            e.entry_type,
            TreeEntryType::Blob | TreeEntryType::Tree | TreeEntryType::Commit
        ));
        assert!(!e.path.as_str().contains('/'));
    }
    for e in entries
        .iter()
        .filter(|x| x.entry_type == TreeEntryType::Blob)
    {
        let b = ok(port.read(info, &rev("HEAD"), &e.path, &none(), &o()).await);
        assert_eq!((&b.oid, Some(b.size), b.truncated), (&e.oid, e.size, false));
        assert_eq!(
            ok(port.info(info, &rev("HEAD"), &e.path, &o()).await),
            b.info
        );
    }
    for e in entries
        .iter()
        .filter(|x| x.entry_type == TreeEntryType::Tree)
    {
        let sub = ok(port.ls_tree(info, &rev("HEAD"), Some(&e.path), &o()).await);
        let prefix = format!("{}/", e.path);
        assert!(sub.iter().all(|x| x.path.as_str().starts_with(&prefix)));
    }
}

pub(crate) async fn reads_files_at_revisions(make: &Make) {
    let s = make.make(S::Basic).await;
    let readme = ok(s
        .port
        .read(&s.info, &rev("HEAD"), &path("README.md"), &none(), &o())
        .await);
    assert_eq!(text(&readme.bytes), "hello world\n");
    assert_eq!((readme.size, readme.truncated), (12, false));
    assert_eq!(json(&readme.info), json!({ "isBinary": false, "size": 12 }));
    assert_eq!(readme.oid.as_str().len(), hex_length(&s.info));
    let a = Revspec::from(s.repo.oid("a"));
    let old = ok(s
        .port
        .read(&s.info, &a, &path("README.md"), &none(), &o())
        .await);
    assert_eq!(text(&old.bytes), "hello\n");
    let nested = ok(s
        .port
        .read(
            &s.info,
            &rev("feature"),
            &path("src/index.ts"),
            &none(),
            &o(),
        )
        .await);
    assert_eq!(text(&nested.bytes), "export {};\n");
}

pub(crate) async fn max_bytes_truncates_and_keeps_the_full_size(make: &Make) {
    let s = make.make(S::Basic).await;
    let cut = ok(read(&s, "HEAD", "README.md", max(5)).await);
    assert_eq!(text(&cut.bytes), "hello");
    assert_eq!((cut.size, cut.truncated), (12, true));
    let none = ok(read(&s, "HEAD", "README.md", max(0)).await);
    assert!(none.bytes.is_empty());
    assert!(none.truncated);
    let exact = ok(read(&s, "HEAD", "README.md", max(12)).await);
    assert!(!exact.truncated);
}

pub(crate) async fn binary_sniffing_and_mime_types(make: &Make) {
    let s = make.make(S::Binary).await;
    let png = ok(s
        .port
        .read(&s.info, &rev("HEAD"), &path("image.png"), &none(), &o())
        .await);
    assert_eq!(
        json(&png.info),
        json!({ "isBinary": true, "mime": "image/png", "size": 18 })
    );
    assert_eq!(
        ok(s.port
            .info(&s.info, &rev("HEAD"), &path("image.png"), &o())
            .await),
        png.info
    );
    assert_eq!(
        json(&ok(s
            .port
            .info(&s.info, &rev("HEAD"), &path("text.txt"), &o())
            .await)),
        json!({ "isBinary": false, "size": 5 })
    );
}

pub(crate) async fn unicode_space_and_glob_character_paths_crlf_bytes_are_kept(make: &Make) {
    let s = make.make(S::UnicodePaths).await;
    for (p, content) in [
        ("café.txt", "accent changed\n"),
        ("日本語/ファイル.md", "japanese\n"),
        ("with space/file name.txt", "spaces\n"),
        ("emoji-😀.txt", "emoji\n"),
        ("[glob]{set}.txt", "glob characters\n"),
    ] {
        let b = ok(s
            .port
            .read(&s.info, &rev("HEAD"), &path(p), &none(), &o())
            .await);
        assert_eq!(text(&b.bytes), content, "{p}");
    }
    let crlf = make.make(S::Crlf).await;
    let w = ok(crlf
        .port
        .read(
            &crlf.info,
            &rev("HEAD"),
            &path("windows.txt"),
            &none(),
            &o(),
        )
        .await);
    assert_eq!(text(&w.bytes), "one\r\ntwo\r\nthree\r\n");
}

pub(crate) async fn missing_paths_are_not_found_unknown_revisions_unknown_revision_trees_not_files(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    assert_eq!(
        err_code(read(&s, "HEAD~2", "docs/guide.md", none()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        err_code(read(&s, "no-such-rev", "README.md", none()).await),
        ErrorCode::UnknownRevision
    );
    assert_eq!(
        err_code(read(&s, "HEAD", "src", none()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        err_code(
            s.port
                .info(&s.info, &rev("HEAD"), &path("nope"), &o())
                .await
        ),
        ErrorCode::NotFound
    );
}

pub(crate) async fn ls_tree_lists_one_level_with_repository_paths_sizes_for_blobs(make: &Make) {
    let s = make.make(S::Basic).await;
    let root = ok(s.port.ls_tree(&s.info, &rev("HEAD"), None, &o()).await);
    let rows: Vec<serde_json::Value> = root
        .iter()
        .map(|e| json!([json(&e.entry_type), e.path.as_str(), e.mode]))
        .collect();
    assert_eq!(
        rows,
        [
            json!(["blob", "README.md", "100644"]),
            json!(["tree", "docs", "040000"]),
            json!(["tree", "src", "040000"]),
        ]
    );
    assert_eq!(root[0].size, Some(12));
    let docs = ok(s
        .port
        .ls_tree(&s.info, &rev("HEAD"), Some(&path("docs")), &o())
        .await);
    let rows: Vec<serde_json::Value> = docs
        .iter()
        .map(|e| json!([json(&e.entry_type), e.path.as_str()]))
        .collect();
    assert_eq!(rows, [json!(["blob", "docs/guide.md"])]);
    for p in ["nope", "README.md"] {
        assert_eq!(
            err_code(
                s.port
                    .ls_tree(&s.info, &rev("HEAD"), Some(&path(p)), &o())
                    .await
            ),
            ErrorCode::NotFound,
            "{p}"
        );
    }
    assert_eq!(
        err_code(
            s.port
                .ls_tree(&s.info, &rev("no-such-rev"), None, &o())
                .await
        ),
        ErrorCode::UnknownRevision
    );
}

pub(crate) async fn submodule_entries_are_commits_in_trees(make: &Make) {
    let s = make.make(S::Submodules).await;
    let vendor = ok(s
        .port
        .ls_tree(&s.info, &rev("HEAD"), Some(&path("vendor")), &o())
        .await);
    let rows: Vec<serde_json::Value> = vendor
        .iter()
        .map(|e| json!([json(&e.entry_type), e.path.as_str(), e.mode]))
        .collect();
    assert_eq!(rows, [json!(["commit", "vendor/lib", "160000"])]);
    assert_eq!(
        err_code(
            s.port
                .read(&s.info, &rev("HEAD"), &path("vendor/lib"), &none(), &o())
                .await
        ),
        ErrorCode::NotFound
    );
}

pub(crate) async fn sha256_and_bare_repositories(make: &Make) {
    let sha = make.make(S::Sha256).await;
    let r = ok(sha
        .port
        .read(&sha.info, &rev("HEAD"), &path("README.md"), &none(), &o())
        .await);
    assert_eq!(r.oid.as_str().len(), 64);
    let bare = make.make(S::Bare).await;
    let b = ok(bare
        .port
        .read(
            &bare.info,
            &rev("v1.0.0"),
            &path("README.md"),
            &none(),
            &o(),
        )
        .await);
    assert_eq!(text(&b.bytes), "hello world\n");
}

pub(crate) async fn an_aborted_signal_is_cancelled(make: &Make) {
    let s = make.make(S::Basic).await;
    let c = aborted();
    assert_eq!(
        err_code(
            s.port
                .read(&s.info, &rev("HEAD"), &path("README.md"), &none(), &c)
                .await
        ),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(s.port.ls_tree(&s.info, &rev("HEAD"), None, &c).await),
        ErrorCode::Cancelled
    );
}

/// Every blob and submodule entry of `HEAD`, walking one directory per `ls_tree` call, sorted
/// by path bytewise.
async fn walk_with_ls_tree(s: &ReadSubject<dyn BlobPort>) -> Vec<gitaverse_domain::TreeEntry> {
    let mut files = Vec::new();
    let mut dirs: Vec<Option<RepoRelativePath>> = vec![None];
    while let Some(dir) = dirs.pop() {
        for e in ok(s
            .port
            .ls_tree(&s.info, &rev("HEAD"), dir.as_ref(), &o())
            .await)
        {
            if e.entry_type == TreeEntryType::Tree {
                dirs.push(Some(e.path));
            } else {
                files.push(e);
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// Rust addition (Architecture, ADR-0009): `ls_tree_recursive` equals the union of walking
/// with `ls_tree`, sorted by path; a limit cuts it and says so; an unknown revision is
/// `UnknownRevision` and a cancelled token `Cancelled`.
pub(crate) async fn ls_tree_recursive_equals_walking_with_ls_tree(make: &Make) {
    for scenario in [S::Basic, S::UnicodePaths, S::Submodules] {
        let s = make.make(scenario).await;
        let listing = ok(s
            .port
            .ls_tree_recursive(&s.info, &rev("HEAD"), None, &o())
            .await);
        assert!(!listing.truncated, "{scenario:?}");
        assert_eq!(listing.entries, walk_with_ls_tree(&s).await, "{scenario:?}");
        assert!(
            listing
                .entries
                .windows(2)
                .all(|w| w[0].path.as_str().as_bytes() < w[1].path.as_str().as_bytes()),
            "{scenario:?}"
        );
        assert!(listing.entries.len() > 1, "{scenario:?}");
        let cut = ok(s
            .port
            .ls_tree_recursive(&s.info, &rev("HEAD"), Some(1), &o())
            .await);
        assert_eq!(cut.entries.len(), 1, "{scenario:?}");
        assert!(cut.truncated, "{scenario:?}");
        assert!(listing.entries.contains(&cut.entries[0]), "{scenario:?}");
        let exact = ok(s
            .port
            .ls_tree_recursive(&s.info, &rev("HEAD"), Some(listing.entries.len()), &o())
            .await);
        assert_eq!(exact, listing, "{scenario:?}");
    }
    let s = make.make(S::Submodules).await;
    let lib = ok(s
        .port
        .ls_tree_recursive(&s.info, &rev("HEAD"), None, &o())
        .await)
    .entries
    .into_iter()
    .find(|e| e.path.as_str() == "vendor/lib")
    .map(|e| (e.entry_type, e.mode));
    assert_eq!(lib, Some((TreeEntryType::Commit, "160000".to_owned())));
    let u = make.make(S::UnicodePaths).await;
    let paths: Vec<String> = ok(u
        .port
        .ls_tree_recursive(&u.info, &rev("HEAD"), None, &o())
        .await)
    .entries
    .into_iter()
    .map(|e| e.path.as_str().to_owned())
    .collect();
    for p in [
        "日本語/ファイル.md",
        "with space/file name.txt",
        "emoji-😀.txt",
    ] {
        assert!(paths.iter().any(|x| x == p), "{p}");
    }
    assert_eq!(
        err_code(
            s.port
                .ls_tree_recursive(&s.info, &rev("no-such-rev"), None, &o())
                .await
        ),
        ErrorCode::UnknownRevision
    );
    assert_eq!(
        err_code(
            s.port
                .ls_tree_recursive(&s.info, &rev("HEAD"), None, &aborted())
                .await
        ),
        ErrorCode::Cancelled
    );
}
