//! Port of the `DirWatchSet` cases of `watch/node-file-watcher.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use super::super::test_fake::{FakeFsWatch, errno};
use super::*;
use std::sync::atomic::Ordering;

fn set(fake: &Arc<FakeFsWatch>, lost: Arc<Mutex<Vec<PathBuf>>>) -> DirWatchSet {
    DirWatchSet::new(
        fake.clone(),
        Box::new(|_, _, _, _| {}),
        Box::new(move |_, dir, _| lock(&lost).push(dir.to_path_buf())),
        Box::new(|| {}),
    )
}

#[test]
fn adds_once_treats_a_vanished_directory_as_false_rethrows_others_drops_lost_watchers() {
    let fake = FakeFsWatch::new();
    let lost = Arc::new(Mutex::new(Vec::new()));
    let s = set(&fake, Arc::clone(&lost));
    assert_eq!(s.add(Path::new("/a"), false), Ok(true));
    assert_eq!(s.add(Path::new("/a"), false), Ok(true));
    assert_eq!(s.len(), 1);
    fake.throw_for(|d| match d.to_str() {
        Some("/gone") => Some(errno("ENOENT")),
        Some("/full") => Some(errno("ENOSPC")),
        _ => None,
    });
    assert_eq!(s.add(Path::new("/gone"), false), Ok(false));
    let full = s.add(Path::new("/full"), false).unwrap_err();
    assert_eq!(full.errno, Some("ENOSPC"));
    fake.error(Path::new("/a"), errno("EPERM"));
    assert!(!s.has(Path::new("/a")));
    assert_eq!(*lock(&lost), [PathBuf::from("/a")]);
    s.close();
    assert_eq!(s.add(Path::new("/b"), false), Ok(true));
    assert_eq!(s.len(), 0);
    assert!(s.dirs().is_empty());
}

#[test]
fn logs_a_failing_close() {
    let logger = crate::internal::test_logs::logger();
    let _guard = logger.install();
    let fake = FakeFsWatch::new();
    fake.fail_close.store(true, Ordering::SeqCst);
    let s = set(&fake, Arc::default());
    s.add(Path::new("/x"), false).unwrap();
    s.close();
    assert!(logger.messages(None).iter().any(|m| m.contains("closing")));
}

#[test]
fn forwards_entry_and_overflow_events_until_closed() {
    let fake = FakeFsWatch::new();
    let entries = Arc::new(Mutex::new(Vec::new()));
    let overflows = Arc::new(Mutex::new(0));
    let (sink, count) = (Arc::clone(&entries), Arc::clone(&overflows));
    let s = DirWatchSet::new(
        fake.clone(),
        Box::new(move |_, dir, kind, name| {
            lock(&sink).push((dir.to_path_buf(), kind, name.map(Path::to_path_buf)));
        }),
        Box::new(|_, _, _| {}),
        Box::new(move || *lock(&count) += 1),
    );
    s.add(Path::new("/d"), false).unwrap();
    fake.fire(Path::new("/d"), DirEventKind::Change, Some("f"));
    fake.overflow(Path::new("/d"));
    assert_eq!(
        *lock(&entries),
        [(
            PathBuf::from("/d"),
            DirEventKind::Change,
            Some(PathBuf::from("f"))
        )]
    );
    assert_eq!(*lock(&overflows), 1);
    s.remove(Path::new("/d"));
    s.remove(Path::new("/d"));
    assert!(fake.open().is_empty());
}
