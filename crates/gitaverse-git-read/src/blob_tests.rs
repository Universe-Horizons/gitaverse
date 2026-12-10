//! Port of `read/blob.test.ts`. The TS rows of `invalid arguments are refused` pass ill-typed
//! values (`maxBytes: -1`, `'-x' as Revspec`, `'' as RepoRelativePath`, `'HEAD\n' as
//! Revspec`); in Rust the domain parsers refuse them before any call, which the ported case
//! asserts.

use std::sync::Arc;

use gitaverse_domain::{RepoRelativePath, Revspec, TreeEntry};
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ErrorCode, Message};
use gitaverse_ports::BlobReadOptions;
use serde_json::json;

use crate::test_support::{ScriptedObject, ScriptedPool, dec, err_code, repo, unwrap};
use crate::test_util::{UnitEngine, UnitOpts, unit_engine};

const O: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TREE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SUB: &str = "cccccccccccccccccccccccccccccccccccccccc";

fn path(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn json<T: serde::Serialize>(x: &T) -> serde_json::Value {
    serde_json::to_value(x).unwrap()
}

fn max(n: u64) -> BlobReadOptions {
    BlobReadOptions { max_bytes: Some(n) }
}

fn read(
    u: &UnitEngine,
    r: &str,
    p: &str,
    opts: BlobReadOptions,
) -> gitaverse_kernel::Result<gitaverse_domain::Blob> {
    smol::block_on(u.engine.blob.read(&repo(), &rev(r), &path(p), &opts, &o()))
}

fn ls(u: &UnitEngine, r: &str, p: Option<&str>) -> gitaverse_kernel::Result<Vec<TreeEntry>> {
    let p = p.map(path);
    smol::block_on(u.engine.blob.ls_tree(&repo(), &rev(r), p.as_ref(), &o()))
}

fn scripted(pool: &Arc<ScriptedPool>) -> UnitEngine {
    unit_engine(UnitOpts {
        pool: Some(Arc::clone(pool)),
        ..UnitOpts::default()
    })
}

fn io_error() -> AppError {
    AppError::new(ErrorCode::Io, Message::new("k", "pipe"))
}

// --- with the real pool over the fake spawner -------------------------------------------------

#[test]
fn reads_a_small_blob_through_the_batch_process_no_extra_process() {
    let u = unit_engine(UnitOpts {
        inline_max_bytes: Some(1024),
        ..UnitOpts::default()
    });
    u.spawner
        .on(["cat-file", "--batch-command"])
        .stdout_chunks([format!("{O} blob 6\n"), format!("{O} blob 6\nhello\n\n")]);
    let b = unwrap(read(&u, "HEAD", "a b/ü.txt", BlobReadOptions::default()));
    assert_eq!(dec(&b.bytes), "hello\n");
    assert_eq!(b.oid.as_str(), O);
    assert_eq!((b.size, b.truncated), (6, false));
    assert_eq!(json(&b.info), json!({ "isBinary": false, "size": 6 }));
    assert_eq!(u.args(0), ["cat-file", "--batch-command"]);
    assert_eq!(u.calls().len(), 1);
    assert_eq!(
        u.calls()[0]
            .spec
            .env
            .get("GIT_OPTIONAL_LOCKS")
            .map(String::as_str),
        Some("0")
    );
}

#[test]
fn streams_a_blob_above_inline_max_bytes_with_a_dedicated_cat_file_capped_at_max_bytes() {
    let u = unit_engine(UnitOpts {
        inline_max_bytes: Some(16),
        ..UnitOpts::default()
    });
    u.spawner
        .on(["cat-file", "--batch-command"])
        .stdout(format!("{O} blob 100\n"));
    u.spawner
        .on(["cat-file", "--end-of-options", "blob", O])
        .stdout("x".repeat(100));
    let b = unwrap(read(&u, "HEAD", "big.bin", max(40)));
    assert_eq!(b.bytes.len(), 40);
    assert_eq!((b.size, b.truncated), (100, true));
    assert_eq!(u.args(1), ["cat-file", "--end-of-options", "blob", O]);
}

#[test]
fn small_blobs_are_cut_at_max_bytes_too() {
    let u = unit_engine(UnitOpts {
        inline_max_bytes: Some(1024),
        ..UnitOpts::default()
    });
    u.spawner
        .on(["cat-file", "--batch-command"])
        .stdout_chunks([format!("{O} blob 6\n"), format!("{O} blob 6\nhello\n\n")]);
    let b = unwrap(read(&u, "HEAD", "a", max(2)));
    assert_eq!(dec(&b.bytes), "he");
    assert!(b.truncated);
}

// --- with a scripted pool ---------------------------------------------------------------------

#[test]
fn binary_sniffing_mime_and_info() {
    let png = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 1];
    let pool = Arc::new(ScriptedPool::new());
    pool.add(
        ScriptedObject::new(O, "blob").with_body(png),
        &["HEAD:img.png"],
    );
    let u = scripted(&pool);
    let b = unwrap(read(&u, "HEAD", "img.png", BlobReadOptions::default()));
    assert_eq!(
        json(&b.info),
        json!({ "isBinary": true, "mime": "image/png", "size": 11 })
    );
    let info = unwrap(smol::block_on(u.engine.blob.info(
        &repo(),
        &rev("HEAD"),
        &path("img.png"),
        &o(),
    )));
    assert_eq!(info, b.info);
    assert_eq!(
        pool.requests().last().map(String::as_str),
        Some("read HEAD:img.png 8192")
    );
}

#[test]
fn a_missing_path_is_not_found_when_the_revision_exists_else_unknown_revision() {
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(TREE, "tree"), &["HEAD"]);
    let u = scripted(&pool);
    let none = BlobReadOptions::default();
    assert_eq!(
        err_code(read(&u, "HEAD", "nope", none)),
        ErrorCode::NotFound
    );
    assert_eq!(
        err_code(read(&u, "nope", "a", none)),
        ErrorCode::UnknownRevision
    );
    pool.add_ambiguous("abc");
    assert_eq!(
        err_code(read(&u, "abc", "a", none)),
        ErrorCode::UnknownRevision
    );
}

#[test]
fn trees_and_submodules_are_not_files() {
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(TREE, "tree"), &["HEAD:src"]);
    pool.add(ScriptedObject::new(SUB, "commit"), &["HEAD:vendor/lib"]);
    let u = scripted(&pool);
    assert_eq!(
        err_code(read(&u, "HEAD", "src", BlobReadOptions::default())),
        ErrorCode::NotFound
    );
    assert_eq!(
        err_code(smol::block_on(u.engine.blob.info(
            &repo(),
            &rev("HEAD"),
            &path("vendor/lib"),
            &o()
        ))),
        ErrorCode::NotFound
    );
}

#[test]
fn pool_errors_other_than_a_missing_object_propagate_aborts_are_cancelled() {
    let pool = Arc::new(ScriptedPool::new());
    pool.fail_next(io_error());
    let u = scripted(&pool);
    let none = BlobReadOptions::default();
    assert_eq!(err_code(read(&u, "HEAD", "a", none)), ErrorCode::Io);
    pool.fail_next(AppError::new(ErrorCode::NotFound, Message::new("k", "x")));
    pool.fail_next(AppError::cancelled());
    assert_eq!(err_code(read(&u, "HEAD", "a", none)), ErrorCode::Cancelled);
    let token = CancellationToken::new();
    token.cancel();
    let c = CallOptions::with_cancel(token);
    assert_eq!(
        err_code(smol::block_on(u.engine.blob.read(
            &repo(),
            &rev("HEAD"),
            &path("a"),
            &none,
            &c
        ))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(u.engine.blob.ls_tree(
            &repo(),
            &rev("HEAD"),
            None,
            &c
        ))),
        ErrorCode::Cancelled
    );
}

#[test]
fn invalid_arguments_are_refused() {
    let pool = Arc::new(ScriptedPool::new());
    let _u = scripted(&pool);
    // The ill-typed TS inputs are refused by the domain parsers before any call.
    for bad in ["-x", "HEAD\n"] {
        assert_eq!(
            Revspec::parse(bad).unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
    }
    assert_eq!(
        RepoRelativePath::parse("").unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    assert!(pool.requests().is_empty());
}

#[test]
fn a_path_with_a_line_break_is_resolved_by_rev_parse_then_read_by_id() {
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(O, "blob").with_body("lf\n"), &[]);
    pool.add(ScriptedObject::new(TREE, "tree"), &["HEAD"]);
    let u = scripted(&pool);
    u.spawner.on(["rev-parse"]).stdout(format!("{O}\n"));
    let b = unwrap(read(&u, "HEAD", "a\nb", BlobReadOptions::default()));
    assert_eq!(dec(&b.bytes), "lf\n");
    assert_eq!(
        u.args(0),
        [
            "rev-parse",
            "--verify",
            "-q",
            "--end-of-options",
            "HEAD:a\nb"
        ]
    );
    assert_eq!(pool.requests(), [format!("read {O} undefined")]);
    u.spawner.on(["rev-parse"]).exit(1);
    assert_eq!(
        err_code(read(&u, "HEAD", "x\ny", BlobReadOptions::default())),
        ErrorCode::NotFound
    );
    u.spawner.on(["rev-parse"]).exit(1);
    assert_eq!(
        err_code(read(&u, "gone", "x\ny", BlobReadOptions::default())),
        ErrorCode::UnknownRevision
    );
}

#[test]
fn ls_tree_the_root_tree_or_a_subtree_by_id_with_repository_relative_paths() {
    let pool = Arc::new(ScriptedPool::new());
    pool.add(
        ScriptedObject::new(TREE, "tree"),
        &["HEAD", "HEAD^{tree}", "HEAD:docs"],
    );
    pool.add(ScriptedObject::new(O, "blob"), &["HEAD:README.md"]);
    let u = scripted(&pool);
    u.spawner
        .on(["ls-tree"])
        .stdout(format!(
            "100644 blob {O}      12\tREADME.md\x00040000 tree {TREE}       -\tdocs\x00160000 commit {SUB}       -\tlib\x00"
        ))
        .times(2);
    let root = unwrap(ls(&u, "HEAD", None));
    let rows: Vec<serde_json::Value> = root
        .iter()
        .map(|e| json!([json(&e.entry_type), e.path.as_str(), e.size]))
        .collect();
    assert_eq!(
        rows,
        [
            json!(["blob", "README.md", 12]),
            json!(["tree", "docs", null]),
            json!(["commit", "lib", null])
        ]
    );
    assert_eq!(
        u.args(0),
        ["ls-tree", "-z", "--long", "--end-of-options", TREE]
    );
    let docs = unwrap(ls(&u, "HEAD", Some("docs")));
    let paths: Vec<&str> = docs.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["docs/README.md", "docs/docs", "docs/lib"]);
    assert_eq!(
        err_code(ls(&u, "HEAD", Some("README.md"))),
        ErrorCode::NotFound
    );
    assert_eq!(err_code(ls(&u, "gone", None)), ErrorCode::UnknownRevision);
    assert_eq!(err_code(ls(&u, "HEAD", Some("nope"))), ErrorCode::NotFound);
}

#[test]
fn ls_tree_propagates_git_and_parse_failures() {
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(TREE, "tree"), &["HEAD^{tree}"]);
    let u = scripted(&pool);
    u.spawner
        .on(["ls-tree"])
        .stderr("fatal: not a tree object\n")
        .exit(128);
    assert_eq!(err_code(ls(&u, "HEAD", None)), ErrorCode::GitFailed);
    u.spawner.on(["ls-tree"]).stdout("garbage");
    assert_eq!(err_code(ls(&u, "HEAD", None)), ErrorCode::ParseError);
    pool.fail_next(io_error());
    assert_eq!(err_code(ls(&u, "HEAD", None)), ErrorCode::Io);
}

// --- Rust addition (Architecture, ADR-0009): the recursive listing ----------------------------

fn ls_r(
    u: &UnitEngine,
    r: &str,
    limit: Option<usize>,
) -> gitaverse_kernel::Result<gitaverse_ports::TreeListing> {
    smol::block_on(
        u.engine
            .blob
            .ls_tree_recursive(&repo(), &rev(r), limit, &o()),
    )
}

/// `ls-tree -r -z --long` output in git's order, with a tree entry (as `-t` would add) that
/// the listing must drop, a submodule, and paths with a space, accents and a line break.
fn recursive_output() -> String {
    format!(
        "100644 blob {O}      12\tz.txt\x00\
         040000 tree {TREE}       -\ta\x00\
         100755 blob {O}       3\ta/run me.sh\x00\
         100644 blob {O}       5\ta/caf\u{e9}\nlf.md\x00\
         160000 commit {SUB}       -\tvendor/lib\x00\
         100644 blob {O}       1\ta.b\x00"
    )
}

#[test]
fn ls_tree_recursive_lists_the_whole_root_tree_with_one_git_process_sorted_without_trees() {
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(TREE, "tree"), &["HEAD^{tree}"]);
    let u = scripted(&pool);
    u.spawner.on(["ls-tree"]).stdout(recursive_output());
    let listing = unwrap(ls_r(&u, "HEAD", None));
    let rows: Vec<serde_json::Value> = listing
        .entries
        .iter()
        .map(|e| json!([json(&e.entry_type), e.path.as_str(), e.mode, e.size]))
        .collect();
    assert_eq!(
        rows,
        [
            json!(["blob", "a.b", "100644", 1]),
            json!(["blob", "a/caf\u{e9}\nlf.md", "100644", 5]),
            json!(["blob", "a/run me.sh", "100755", 3]),
            json!(["commit", "vendor/lib", "160000", null]),
            json!(["blob", "z.txt", "100644", 12]),
        ]
    );
    assert!(!listing.truncated);
    assert_eq!(
        u.args(0),
        ["ls-tree", "-r", "-z", "--long", "--end-of-options", TREE]
    );
    assert_eq!(u.calls().len(), 1);
    assert_eq!(
        u.calls()[0]
            .spec
            .env
            .get("GIT_OPTIONAL_LOCKS")
            .map(String::as_str),
        Some("0")
    );
    assert_eq!(pool.requests(), ["info HEAD^{tree}"]);
}

#[test]
fn ls_tree_recursive_of_an_unknown_revision_is_unknown_revision_without_git() {
    let pool = Arc::new(ScriptedPool::new());
    let u = scripted(&pool);
    assert_eq!(err_code(ls_r(&u, "gone", None)), ErrorCode::UnknownRevision);
    pool.add_ambiguous("abc");
    assert_eq!(err_code(ls_r(&u, "abc", None)), ErrorCode::UnknownRevision);
    assert_eq!(u.calls().len(), 0);
}

#[test]
fn ls_tree_recursive_keeps_at_most_limit_entries_and_says_when_more_were_left_out() {
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(TREE, "tree"), &["HEAD^{tree}"]);
    let u = scripted(&pool);
    u.spawner
        .on(["ls-tree"])
        .stdout(recursive_output())
        .times(4);
    let cut = unwrap(ls_r(&u, "HEAD", Some(2)));
    assert_eq!(cut.entries.len(), 2);
    assert!(cut.truncated);
    assert!(cut.entries.windows(2).all(|w| w[0].path < w[1].path));
    let all = unwrap(ls_r(&u, "HEAD", None));
    assert!(cut.entries.iter().all(|e| all.entries.contains(e)));
    let exact = unwrap(ls_r(&u, "HEAD", Some(5)));
    assert_eq!(exact, all);
    let none = unwrap(ls_r(&u, "HEAD", Some(0)));
    assert_eq!(none.entries, Vec::<TreeEntry>::new());
    assert!(none.truncated);
}

#[test]
fn ls_tree_recursive_maps_failures_as_ls_tree_does() {
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(TREE, "tree"), &["HEAD^{tree}"]);
    let u = scripted(&pool);
    u.spawner
        .on(["ls-tree"])
        .stderr("fatal: not a tree object\n")
        .exit(128);
    assert_eq!(err_code(ls_r(&u, "HEAD", None)), ErrorCode::GitFailed);
    u.spawner
        .on(["ls-tree"])
        .stderr("fatal: not a tree object\n")
        .exit(128);
    assert_eq!(err_code(ls(&u, "HEAD", None)), ErrorCode::GitFailed);
    u.spawner.on(["ls-tree"]).stdout("garbage");
    assert_eq!(err_code(ls_r(&u, "HEAD", None)), ErrorCode::ParseError);
    pool.fail_next(io_error());
    assert_eq!(err_code(ls_r(&u, "HEAD", None)), ErrorCode::Io);
    let token = CancellationToken::new();
    token.cancel();
    let c = CallOptions::with_cancel(token);
    assert_eq!(
        err_code(smol::block_on(u.engine.blob.ls_tree_recursive(
            &repo(),
            &rev("HEAD"),
            None,
            &c
        ))),
        ErrorCode::Cancelled
    );
}
