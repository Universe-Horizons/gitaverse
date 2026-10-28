//! Port of the `fs-watch helpers` cases of `watch/node-file-watcher.test.ts`, plus the routing
//! of notify events (Rust only: TS had one `fs.watch` per directory).

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use super::*;
use notify::event::{CreateKind, DataChange, Flag, RemoveKind};

#[test]
fn recognises_watch_limit_errors_by_code_and_message() {
    assert!(WatchError::new(Some("ENOSPC"), "x").is_watch_limit());
    assert!(WatchError::new(Some("EMFILE"), "x").is_watch_limit());
    assert!(
        WatchError::new(None, "inotify_add_watch failed: No space left on device").is_watch_limit()
    );
    assert!(WatchError::new(None, "Too many open files").is_watch_limit());
    assert!(!WatchError::new(Some("EACCES"), "x").is_watch_limit());
    // notify's own kinds map to the libuv names.
    assert_eq!(
        WatchError::from(&notify::Error::new(notify::ErrorKind::MaxFilesWatch)).errno,
        Some("ENOSPC")
    );
    assert!(WatchError::from(&notify::Error::path_not_found()).is_vanished());
    assert_eq!(
        WatchError::from(&notify::Error::io(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied
        )))
        .errno,
        Some("EACCES")
    );
    assert_eq!(
        WatchError::from(&notify::Error::generic("boom")).errno,
        None
    );
    assert_eq!(
        WatchError::new(Some("ENOENT"), "gone").to_string(),
        "ENOENT: gone"
    );
    assert_eq!(WatchError::new(None, "plain").to_string(), "plain");
}

#[test]
fn event_path_joins_the_entry_name_or_returns_the_directory() {
    assert_eq!(
        event_path(Path::new("/d"), Some(Path::new("f"))),
        Path::new("/d").join("f")
    );
    assert_eq!(event_path(Path::new("/d"), None), Path::new("/d"));
    assert_eq!(
        event_path(Path::new("/d"), Some(Path::new(""))),
        Path::new("/d")
    );
}

type Seen = Arc<Mutex<Vec<DirEvent>>>;

fn register(registry: &mut Registry, dir: &str, recursive: bool) -> Seen {
    let seen: Seen = Arc::default();
    let sink = Arc::clone(&seen);
    let id = registry.next_id;
    registry.next_id += 1;
    registry.regs.insert(
        id,
        Registration {
            dir: PathBuf::from(dir),
            recursive,
            listener: Arc::new(move |e| lock(&sink).push(e)),
        },
    );
    registry
        .by_dir
        .entry(PathBuf::from(dir))
        .or_default()
        .push(id);
    seen
}

fn deliver(registry: &Registry, event: &notify::Result<notify::Event>) {
    for (listener, e) in route(registry, event) {
        listener(e);
    }
}

fn entry(kind: DirEventKind, name: &str) -> DirEvent {
    DirEvent::Entry {
        kind,
        name: Some(PathBuf::from(name)),
    }
}

#[test]
fn routes_notify_events_like_fs_watch_events() {
    let mut registry = Registry::default();
    let shallow = register(&mut registry, "/w/a", false);
    let deep = register(&mut registry, "/r", true);
    let event =
        |kind: EventKind, path: &str| Ok(notify::Event::new(kind).add_path(PathBuf::from(path)));
    deliver(
        &registry,
        &event(EventKind::Create(CreateKind::File), "/w/a/f"),
    );
    deliver(
        &registry,
        &event(
            EventKind::Modify(ModifyKind::Data(DataChange::Any)),
            "/w/a/f",
        ),
    );
    // Reads change nothing; a write that closes the file does.
    deliver(
        &registry,
        &event(
            EventKind::Access(AccessKind::Open(AccessMode::Any)),
            "/w/a/f",
        ),
    );
    deliver(
        &registry,
        &event(
            EventKind::Access(AccessKind::Close(AccessMode::Write)),
            "/w/a/g",
        ),
    );
    // Not a direct entry of the shallow watch.
    deliver(
        &registry,
        &event(EventKind::Create(CreateKind::File), "/w/a/sub/x"),
    );
    deliver(
        &registry,
        &event(EventKind::Create(CreateKind::File), "/r/src/a.ts"),
    );
    // The watched directory itself vanishes: the watch is lost.
    deliver(
        &registry,
        &event(EventKind::Remove(RemoveKind::Folder), "/w/a"),
    );
    assert_eq!(
        *lock(&shallow),
        [
            entry(DirEventKind::Rename, "f"),
            entry(DirEventKind::Change, "f"),
            entry(DirEventKind::Change, "g"),
            DirEvent::Lost(WatchError::new(Some("ENOENT"), "the directory vanished")),
        ]
    );
    assert_eq!(
        *lock(&deep),
        [entry(
            DirEventKind::Rename,
            &format!("src{}a.ts", std::path::MAIN_SEPARATOR)
        )]
    );
    // A rescan flag (queue overflow) and an error without paths reach every watch.
    deliver(
        &registry,
        &Ok(notify::Event::new(EventKind::Other).set_flag(Flag::Rescan)),
    );
    deliver(&registry, &Err(notify::Error::generic("lost events")));
    assert_eq!(lock(&deep).len(), 3);
    assert_eq!(lock(&deep)[1], DirEvent::Overflow);
    // An error naming a watched directory loses that watch only.
    deliver(
        &registry,
        &Err(notify::Error::generic("gone").add_path(PathBuf::from("/r"))),
    );
    assert!(matches!(lock(&deep).last(), Some(DirEvent::Lost(_))));
    assert_eq!(lock(&shallow).len(), 6);
}

#[test]
fn translates_canonical_paths_back_to_the_registered_form() {
    let mut registry = Registry::default();
    let seen = register(&mut registry, "/var/w", false);
    registry
        .canonical
        .insert(PathBuf::from("/private/var/w"), PathBuf::from("/var/w"));
    deliver(
        &registry,
        &Ok(notify::Event::new(EventKind::Create(CreateKind::File))
            .add_path(PathBuf::from("/private/var/w/f"))),
    );
    assert_eq!(*lock(&seen), [entry(DirEventKind::Rename, "f")]);
    assert_eq!(
        registered_form(&registry, Path::new("/private/var/w")),
        Path::new("/var/w")
    );
}

#[test]
fn a_generic_watch_failure_is_classified_by_the_directory_itself() {
    // notify's Windows backend reports a missing path as a generic error without an errno.
    let dir = tempfile::tempdir().unwrap();
    let generic = notify::Error::generic("Input watch path is neither a file nor a directory.");
    let missing = watch_failed(&dir.path().join("missing"), &generic);
    assert_eq!(missing.errno, Some("ENOENT"));
    assert!(missing.is_vanished());
    let file = dir.path().join("f");
    std::fs::write(&file, "x").unwrap();
    assert_eq!(watch_failed(&file, &generic).errno, Some("ENOTDIR"));
    assert_eq!(watch_failed(dir.path(), &generic).errno, None);
    // An errno notify already gave is kept.
    let io = notify::Error::io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    assert_eq!(watch_failed(dir.path(), &io), WatchError::from(&io));
}

#[test]
fn the_notify_hub_watches_and_unwatches_real_directories() {
    let dir = tempfile::tempdir().unwrap();
    let hub = NotifyFsWatch::new();
    let seen: Seen = Arc::default();
    let sink = Arc::clone(&seen);
    let listener: DirListener = Arc::new(move |e| lock(&sink).push(e));
    let first = hub.watch(dir.path(), false, Arc::clone(&listener)).unwrap();
    // A second registration of the same directory shares the OS watch.
    let second = hub.watch(dir.path(), true, listener).unwrap();
    first.close().unwrap();
    first.close().unwrap();
    second.close().unwrap();
    let missing = hub
        .watch(&dir.path().join("missing"), false, Arc::new(|_| {}))
        .err()
        .unwrap();
    assert!(missing.is_vanished(), "{missing:?}");
}
