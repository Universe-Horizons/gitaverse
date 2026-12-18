//! Rust addition (Architecture, ADR-0009): the default `BlobPort::ls_tree_recursive`, a
//! breadth-first walk over `ls_tree`, checked over a fake that only answers `ls_tree`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use gitaverse_domain::{
    Blob, BlobInfo, ObjectFormat, Oid, RepoId, RepoPath, RepoRelativePath, RepositoryInfo, Revspec,
    TreeEntry, TreeEntryType,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};

use crate::{BlobPort, BlobReadOptions, TreeListing};

const OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn repo() -> RepositoryInfo {
    RepositoryInfo {
        id: RepoId::parse("r").unwrap(),
        worktree: Some(RepoPath::parse("/w").unwrap()),
        git_dir: RepoPath::parse("/w/.git").unwrap(),
        common_dir: RepoPath::parse("/w/.git").unwrap(),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    }
}

fn entry(path: &str, entry_type: TreeEntryType) -> TreeEntry {
    let mode = match entry_type {
        TreeEntryType::Blob => "100644",
        TreeEntryType::Tree => "040000",
        TreeEntryType::Commit => "160000",
    };
    TreeEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        mode: mode.to_owned(),
        entry_type,
        oid: Oid::parse(OID).unwrap(),
        size: (entry_type == TreeEntryType::Blob).then_some(1),
    }
}

/// Answers `ls_tree` from a map of directory ("" for the root) to its entries, in the order
/// given, and records the directories asked for. `HEAD` is the only known revision.
struct TreeOnly {
    dirs: BTreeMap<String, Vec<TreeEntry>>,
    asked: Mutex<Vec<String>>,
    /// Cancelled after this many `ls_tree` calls.
    cancel_after: Option<(usize, CancellationToken)>,
}

impl TreeOnly {
    fn new(dirs: &[(&str, Vec<TreeEntry>)]) -> Self {
        Self {
            dirs: dirs
                .iter()
                .map(|(d, e)| ((*d).to_owned(), e.clone()))
                .collect(),
            asked: Mutex::new(Vec::new()),
            cancel_after: None,
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn unused<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T>> {
    Box::pin(async { panic!("only ls_tree is used by the default walk") })
}

impl BlobPort for TreeOnly {
    fn read<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a RepoRelativePath,
        _: &'a BlobReadOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        unused()
    }

    fn info<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a RepoRelativePath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        unused()
    }

    fn ls_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: Option<&'a RepoRelativePath>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        let dir = path.map_or("", RepoRelativePath::as_str).to_owned();
        let answer = if rev.as_str() == "HEAD" {
            let calls = {
                let mut asked = self.asked.lock().unwrap();
                asked.push(dir.clone());
                asked.len()
            };
            if let Some((n, token)) = &self.cancel_after
                && calls >= *n
            {
                token.cancel();
            }
            self.dirs.get(&dir).cloned().ok_or_else(|| {
                AppError::new(ErrorCode::NotFound, Message::new("k", "not a directory"))
            })
        } else {
            Err(AppError::new(
                ErrorCode::UnknownRevision,
                Message::new("k", "unknown revision"),
            ))
        };
        Box::pin(std::future::ready(answer))
    }
}

/// A root with a file, a submodule and two levels of directories, listed in an order that
/// is not the bytewise order of the full paths.
fn nested() -> TreeOnly {
    use TreeEntryType::{Blob, Commit, Tree};
    TreeOnly::new(&[
        (
            "",
            vec![
                entry("z.txt", Blob),
                entry("a", Tree),
                entry("a.b", Blob),
                entry("lib", Commit),
                entry("m", Tree),
            ],
        ),
        ("a", vec![entry("a/x", Tree), entry("a/one.rs", Blob)]),
        ("a/x", vec![entry("a/x/deep.rs", Blob)]),
        ("m", vec![entry("m/mod.rs", Blob)]),
    ])
}

fn walk(port: &TreeOnly, rev: &str, limit: Option<usize>) -> Result<TreeListing> {
    walk_with(port, rev, limit, &CallOptions::default())
}

fn walk_with(
    port: &TreeOnly,
    rev: &str,
    limit: Option<usize>,
    opts: &CallOptions,
) -> Result<TreeListing> {
    smol::block_on(port.ls_tree_recursive(&repo(), &Revspec::parse(rev).unwrap(), limit, opts))
}

fn paths(listing: &TreeListing) -> Vec<&str> {
    listing.entries.iter().map(|e| e.path.as_str()).collect()
}

#[test]
fn the_default_walks_nested_directories_breadth_first_and_returns_files_sorted_bytewise() {
    let port = nested();
    let listing = walk(&port, "HEAD", None).unwrap();
    assert_eq!(
        paths(&listing),
        ["a.b", "a/one.rs", "a/x/deep.rs", "lib", "m/mod.rs", "z.txt"]
    );
    assert!(!listing.truncated);
    assert!(
        listing
            .entries
            .iter()
            .all(|e| e.entry_type != TreeEntryType::Tree)
    );
    let lib = listing.entries.iter().find(|e| e.path.as_str() == "lib");
    assert_eq!(lib.map(|e| e.entry_type), Some(TreeEntryType::Commit));
    // Breadth first: the root, then its directories in order, then theirs.
    assert_eq!(port.asked(), ["", "a", "m", "a/x"]);
}

#[test]
fn the_default_honours_the_limit_and_says_when_entries_were_left_out() {
    let all = walk(&nested(), "HEAD", None).unwrap();
    let cut = walk(&nested(), "HEAD", Some(3)).unwrap();
    assert_eq!(cut.entries.len(), 3);
    assert!(cut.truncated);
    assert!(cut.entries.iter().all(|e| all.entries.contains(e)));
    assert!(cut.entries.windows(2).all(|w| w[0].path < w[1].path));
    let exact = walk(&nested(), "HEAD", Some(6)).unwrap();
    assert_eq!(exact, all);
    let none = walk(&nested(), "HEAD", Some(0)).unwrap();
    assert_eq!(none.entries, Vec::<TreeEntry>::new());
    assert!(none.truncated);
    let empty = walk(&TreeOnly::new(&[("", Vec::new())]), "HEAD", Some(0)).unwrap();
    assert_eq!(empty, TreeListing::default());
}

#[test]
fn the_default_checks_cancellation_before_each_directory() {
    let token = CancellationToken::new();
    let mut port = nested();
    port.cancel_after = Some((2, token.clone()));
    let r = walk_with(&port, "HEAD", None, &CallOptions::with_cancel(token));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    assert_eq!(port.asked(), ["", "a"]);
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let port = nested();
    let r = walk_with(&port, "HEAD", None, &CallOptions::with_cancel(cancelled));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    assert_eq!(port.asked(), Vec::<String>::new());
}

#[test]
fn the_default_passes_an_unknown_revision_on() {
    let r = walk(&nested(), "nope", None);
    assert_eq!(r.unwrap_err().code(), ErrorCode::UnknownRevision);
}

#[test]
fn a_listing_serialises_with_camel_case_keys() {
    let listing = TreeListing::sorted(vec![entry("b", TreeEntryType::Blob)], true);
    let v = serde_json::to_value(&listing).unwrap();
    assert_eq!(v["truncated"], serde_json::json!(true));
    assert_eq!(v["entries"][0]["path"], serde_json::json!("b"));
}
