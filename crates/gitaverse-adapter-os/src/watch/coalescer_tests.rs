//! Port of the `BatchCoalescer` cases of `watch/node-file-watcher.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use super::*;
use gitaverse_testing::FakeClock;
use std::sync::atomic::{AtomicUsize, Ordering};

fn recorder() -> (WatchCallback, Arc<Mutex<Vec<WatchBatch>>>) {
    let batches = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&batches);
    (Box::new(move |b| lock(&sink).push(b)), batches)
}

fn batch(paths: &[&str], overflow: bool) -> WatchBatch {
    WatchBatch {
        paths: paths.iter().map(PathBuf::from).collect(),
        overflow,
        created_dirs: Vec::new(),
    }
}

#[test]
fn delivers_one_de_duplicated_batch_per_window() {
    let clock = Arc::new(FakeClock::new());
    let (cb, batches) = recorder();
    let c = BatchCoalescer::new(cb, clock.clone(), Duration::from_millis(50), 10);
    c.add("/a".into());
    c.add("/b".into());
    c.add("/a".into());
    clock.advance_ms(49);
    assert!(lock(&batches).is_empty());
    clock.advance_ms(1);
    assert_eq!(*lock(&batches), [batch(&["/a", "/b"], false)]);
    c.add("/c".into());
    clock.advance_ms(50);
    assert_eq!(lock(&batches)[1], batch(&["/c"], false));
    clock.advance_ms(500);
    assert_eq!(lock(&batches).len(), 2);
}

#[test]
fn flags_overflow_beyond_max_paths_and_drops_paths() {
    let clock = Arc::new(FakeClock::new());
    let (cb, batches) = recorder();
    let c = BatchCoalescer::new(cb, clock.clone(), Duration::from_millis(10), 3);
    for i in 0..10 {
        c.add(PathBuf::from(format!("/p{i}")));
    }
    clock.advance_ms(10);
    assert_eq!(*lock(&batches), [batch(&[], true)]);
    c.add("/after".into());
    clock.advance_ms(10);
    assert_eq!(lock(&batches)[1], batch(&["/after"], false));
}

#[test]
fn mark_overflow_alone_produces_an_overflow_batch_flush_delivers_immediately() {
    let clock = Arc::new(FakeClock::new());
    let (cb, batches) = recorder();
    let c = BatchCoalescer::new(cb, clock.clone(), Duration::from_millis(10), 3);
    c.mark_overflow();
    c.flush();
    assert_eq!(*lock(&batches), [batch(&[], true)]);
    c.flush();
    assert_eq!(lock(&batches).len(), 1);
    assert_eq!(clock.pending_timers(), 0);
}

#[test]
fn dispose_stops_delivery() {
    // TS also logged a throwing callback and kept going; `WatchCallback`s must not panic in
    // Rust (no panic boundary here, coding standards §5.6), so only the disposal half is ported.
    let clock = Arc::new(FakeClock::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let c = BatchCoalescer::new(
        Box::new(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
        }),
        clock.clone(),
        Duration::from_millis(10),
        3,
    );
    c.add("/a".into());
    clock.advance_ms(10);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    c.add("/b".into());
    c.dispose();
    c.dispose();
    clock.advance_ms(10);
    c.add("/c".into());
    c.mark_overflow();
    clock.advance_ms(10);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(clock.pending_timers(), 0);
}
