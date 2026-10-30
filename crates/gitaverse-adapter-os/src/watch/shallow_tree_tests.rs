//! Port of the `ShallowTree` cases of `watch/node-file-watcher.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use super::super::test_fake::{FakeFsWatch, errno};
use super::*;
use crate::internal::lock;
use std::sync::Mutex;

fn tree(fake: &Arc<FakeFsWatch>, paths: Arc<Mutex<Vec<PathBuf>>>) -> ShallowTree {
    ShallowTree::new(
        fake.clone(),
        ShallowTreeOptions {
            is_ignored: Box::new(|_| false),
            max_dirs: 100,
            on_path: Box::new(move |p| lock(&paths).push(p)),
            on_dir_created: Box::new(|_| {}),
            on_overflow: Box::new(|| {}),
            on_error: Box::new(|_, _| {}),
        },
    )
}

#[test]
fn watches_each_directory_before_listing_it_and_skips_what_is_already_watched() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("a").join("b")).unwrap();
    let fake = FakeFsWatch::new();
    let paths = Arc::new(Mutex::new(Vec::new()));
    let t = tree(&fake, Arc::clone(&paths));
    t.add_tree(root, false).unwrap();
    assert_eq!(
        *lock(&fake.order),
        [root.to_path_buf(), root.join("a"), root.join("a").join("b")]
    );
    assert!(lock(&paths).is_empty());
    t.add_tree(&root.join("a"), true).unwrap();
    assert_eq!(lock(&fake.order).len(), 3);
    assert_eq!(t.len(), 3);
    assert!(t.dirs().contains(&root.join("a")));
    t.remove_tree(&root.join("a"));
    assert!(!t.has(&root.join("a")));
    assert!(!t.has(&root.join("a").join("b")));
    assert!(t.has(root));
    // A watcher that errors (for example its directory went away) is dropped.
    fake.error(root, errno("EPERM"));
    assert!(!t.has(root));
    t.close();
}

#[test]
fn skips_directories_that_vanished_or_are_files_and_stops_walking_once_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("file"), "x").unwrap();
    let fake = FakeFsWatch::new();
    let paths = Arc::new(Mutex::new(Vec::new()));
    let t = tree(&fake, Arc::clone(&paths));
    t.add_tree(&root.join("file"), true).unwrap();
    fake.throw_for(|_| Some(errno("ENOENT")));
    t.add_tree(&root.join("gone"), true).unwrap();
    assert!(lock(&paths).is_empty());
    assert_eq!(t.len(), 1);
    t.close();
    fake.stop_throwing();
    std::fs::create_dir(root.join("late")).unwrap();
    t.add_tree(&root.join("late"), true).unwrap();
    assert!(fake.open().is_empty());
    t.remove_tree(root);
}
