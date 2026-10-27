//! Port of the `fingerprint` half of `session/internal/fingerprint.test.ts`.

use futures_lite::future::block_on;
use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};

use super::*;
use crate::test_harness::{InfoOptions, make_info};

fn linked_info() -> RepositoryInfo {
    make_info(&InfoOptions {
        root: Some("/wt/a"),
        git_dir: Some("/repo/.git/worktrees/a"),
        common_dir: Some("/repo/.git"),
        ..InfoOptions::default()
    })
}

fn rn(s: &str) -> RefName {
    RefName::parse(s).unwrap()
}

fn file(path: &str, areas: &[ChangeArea]) -> WatchedFile {
    WatchedFile {
        path: path.to_owned(),
        areas: areas.to_vec(),
    }
}

fn opts() -> CallOptions {
    CallOptions::default()
}

#[test]
fn lists_the_base_files_with_their_areas() {
    use ChangeArea::{Head, Index, Refs, Stash};
    let info = linked_info();
    let files = base_files(
        &info,
        &HeadTarget::Branch(rn("refs/heads/a")),
        &[rn("refs/heads/a"), rn("refs/stash")],
    );
    assert_eq!(
        files,
        [
            file("/repo/.git/worktrees/a/HEAD", &[Head]),
            file("/repo/.git/worktrees/a/index", &[Index]),
            file("/repo/.git/packed-refs", &[Refs]),
            file("/repo/.git/reftable/tables.list", &[Refs]),
            file("/repo/.git/refs/heads/a", &[Refs, Head]),
            file("/repo/.git/refs/stash", &[Stash, Refs]),
        ]
    );
    assert_eq!(index_path(&info), "/repo/.git/worktrees/a/index");
}

#[test]
fn places_per_worktree_refs_in_the_git_dir() {
    let info = linked_info();
    assert_eq!(
        ref_path(&info, &rn("refs/bisect/bad")),
        "/repo/.git/worktrees/a/refs/bisect/bad"
    );
    assert_eq!(
        ref_path(&info, &rn("refs/worktree/x")),
        "/repo/.git/worktrees/a/refs/worktree/x"
    );
    assert_eq!(
        ref_path(&info, &rn("refs/heads/x")),
        "/repo/.git/refs/heads/x"
    );
}

#[test]
fn observes_content_stat_directories_and_missing_files() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/r/small", "abc".to_owned()), ("/r/big", "x".repeat(5000))]);
    fs.seed_dir("/r/dir");
    let fp = block_on(fingerprint_paths(
        &fs,
        ["/r/small", "/r/big", "/r/dir", "/r/missing", "/r/small"],
        &opts(),
    ))
    .unwrap();
    assert_eq!(fp["/r/small"], format!("c:{}", hash_bytes(b"abc")));
    let big = &fp["/r/big"];
    assert!(big.starts_with("s:") && big.ends_with(":5000"), "{big}");
    assert!(fp["/r/dir"].starts_with("d:"));
    assert_eq!(fp["/r/missing"], "-");
    assert_eq!(fp.len(), 4);
}

#[test]
fn an_io_error_makes_the_fingerprint_unknown() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/r/a", "a")]);
    let run = |fs: &InMemoryFileSystem| block_on(fingerprint_paths(fs, ["/r/a"], &opts()));
    fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert!(run(&fs).is_none());
    fs.fail_next(FileSystemOp::ReadFile, ErrorCode::Io);
    assert!(run(&fs).is_none());
    fs.fail_next(FileSystemOp::ReadFile, ErrorCode::NotFound);
    assert_eq!(run(&fs).unwrap()["/r/a"], "-");
    fs.fail_next(FileSystemOp::Stat, ErrorCode::NotFound);
    assert_eq!(run(&fs).unwrap()["/r/a"], "-");
}

fn fp(entries: &[(&str, &str)]) -> Fingerprint {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn remembers_and_compares() {
    let mut remembered = Fingerprint::new();
    remember(&mut remembered, &fp(&[("a", "1")]));
    assert!(is_known(&fp(&[("a", "1")]), &remembered));
    assert!(!is_known(&fp(&[("a", "2")]), &remembered));
    assert!(!is_known(&fp(&[("b", "1")]), &remembered));
    let many: Fingerprint = (0..MAX_REMEMBERED_ENTRIES)
        .map(|i| (format!("k{i}"), "v".to_owned()))
        .collect();
    remember(&mut remembered, &many);
    assert!(!remembered.contains_key("a"));
    assert_eq!(remembered.len(), MAX_REMEMBERED_ENTRIES);
}

#[test]
fn hashes_content_and_length() {
    assert_ne!(hash_bytes(&[1, 2]), hash_bytes(&[2, 1]));
    assert!(hash_bytes(&[]).ends_with(":0"));
    // FNV-1a of the empty input is its offset basis.
    assert_eq!(hash_bytes(&[]), "811c9dc5:0");
}

#[test]
fn reads_head_targets() {
    let fs = InMemoryFileSystem::new();
    let main = make_info(&InfoOptions::default());
    let read = |fs: &InMemoryFileSystem| block_on(read_head_target(fs, &main, &opts()));
    assert_eq!(read(&fs), HeadTarget::Unknown);
    fs.seed([("/repo/.git/HEAD", "ref: refs/heads/main\n")]);
    assert_eq!(read(&fs), HeadTarget::Branch(rn("refs/heads/main")));
    // Branch names are UTF-8; the name must equal what the watcher's path decodes to.
    fs.seed([("/repo/.git/HEAD", "ref: refs/heads/feature/ünï-✓\r\n")]);
    assert_eq!(
        read(&fs),
        HeadTarget::Branch(rn("refs/heads/feature/ünï-✓"))
    );
    fs.seed([(
        "/repo/.git/HEAD",
        vec![0x72_u8, 0x65, 0x66, 0x3a, 0x20, 0xff, 0x0a],
    )]);
    assert_eq!(read(&fs), HeadTarget::Detached);
    fs.seed([("/repo/.git/HEAD", "ref: refs/heads/.invalid\n")]);
    assert_eq!(read(&fs), HeadTarget::Detached);
    fs.seed([("/repo/.git/HEAD", format!("{}\n", "a".repeat(40)))]);
    assert_eq!(read(&fs), HeadTarget::Detached);
}
