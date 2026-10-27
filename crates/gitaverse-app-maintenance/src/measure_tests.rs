//! Port of `maintenance/measure.test.ts`.

use std::path::Path;

use gitaverse_kernel::{CallOptions, CancellationToken};
use gitaverse_testing::InMemoryFileSystem;

use crate::measure::{MAX_MEASURED_ENTRIES, directory_size};

fn size(fs: &InMemoryFileSystem, dir: &str, o: &CallOptions) -> Option<u64> {
    smol::block_on(directory_size(fs, Path::new(dir), o)).unwrap()
}

#[test]
fn sums_nested_files() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/o/a", "123"), ("/o/d/b", "12345"), ("/o/d/e/c", "1")]);
    assert_eq!(size(&fs, "/o", &CallOptions::default()), Some(9));
}

#[test]
fn is_zero_for_an_empty_directory() {
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/o");
    assert_eq!(size(&fs, "/o", &CallOptions::default()), Some(0));
}

#[test]
fn is_null_for_a_missing_directory() {
    assert_eq!(
        size(&InMemoryFileSystem::new(), "/nope", &CallOptions::default()),
        None
    );
}

#[test]
fn is_null_once_aborted() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/o/a", "1")]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(size(&fs, "/o", &CallOptions::with_cancel(cancel)), None);
}

#[test]
fn gives_up_on_huge_trees_instead_of_walking_them() {
    let fs = InMemoryFileSystem::new();
    fs.seed((0..50).map(|i| (format!("/o/f{i}"), "x")));
    assert_eq!(size(&fs, "/o", &CallOptions::default()), Some(50));
    const { assert!(MAX_MEASURED_ENTRIES > 50) };
}

#[test]
fn stops_past_the_entry_limit() {
    // Rust-only: the limit itself (TS only checks it is above the small tree).
    let fs = InMemoryFileSystem::new();
    fs.seed((0..=MAX_MEASURED_ENTRIES).map(|i| (format!("/o/f{i}"), "")));
    assert_eq!(size(&fs, "/o", &CallOptions::default()), None);
}
