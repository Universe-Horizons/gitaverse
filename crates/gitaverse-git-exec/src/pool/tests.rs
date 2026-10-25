//! Port of `pool/cat-file-pool.test.ts` (including the `ByteReader` cases).

use std::sync::Arc;
use std::time::Duration;

use futures_lite::stream;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Result};
use gitaverse_ports::{KillMode, ProcessStdin};
use smol::Task;

use super::byte_reader::{ByteReader, DEFAULT_MAX_LINE};
use super::cat_file_pool::{
    CatFileBatchPool, CatFileBatchPoolOptions, ObjectContent, ObjectInfo, ObjectReadOptions,
};
use crate::command::GitCommandBuilder;
use crate::exec::{GitRunner, RunOptions};
use crate::test_support::{
    Controllable, ControllableProcessSpawner, ExecOpts, FakeClock, InstOpts, Stack, TestEx, dec,
    fake_installation, fake_repo, make_executor, unwrap_err,
};

const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const OID2: &str = "fedcba9876543210fedcba9876543210fedcba98";

fn sha256() -> String {
    "a".repeat(64)
}

struct Setup {
    pool: CatFileBatchPool,
    spawner: ControllableProcessSpawner,
    clock: FakeClock,
    ex: TestEx,
}

fn options(clock: &FakeClock) -> CatFileBatchPoolOptions {
    CatFileBatchPoolOptions {
        max: 2,
        idle: Duration::from_millis(1000),
        inline_max_bytes: 64,
        installation: fake_installation(InstOpts::default()),
        clock: Arc::new(clock.clone()),
        max_body_bytes: None,
    }
}

fn setup(patch: impl FnOnce(&mut CatFileBatchPoolOptions)) -> Setup {
    let spawner = ControllableProcessSpawner::exiting_on_kill();
    let clock = FakeClock::new();
    let Stack { executor, .. } = make_executor(
        Arc::new(spawner.clone()),
        ExecOpts {
            clock: Some(clock.clone()),
            max_concurrent: 8,
            ..ExecOpts::default()
        },
    );
    let mut o = options(&clock);
    patch(&mut o);
    let pool = CatFileBatchPool::new(Arc::new(executor), &fake_repo("repo-1", false), o).unwrap();
    Setup {
        pool,
        spawner,
        clock,
        ex: TestEx::new(),
    }
}

fn info(s: &Setup, spec: &str, opts: CallOptions) -> Task<Result<ObjectInfo>> {
    let pool = s.pool.clone();
    let spec = spec.to_owned();
    s.ex.spawn(async move { pool.info(&spec, &opts).await })
}

fn read(
    s: &Setup,
    spec: &str,
    read: ObjectReadOptions,
    opts: CallOptions,
) -> Task<Result<ObjectContent>> {
    let pool = s.pool.clone();
    let spec = spec.to_owned();
    s.ex.spawn(async move { pool.read(&spec, read, &opts).await })
}

fn read_plain(s: &Setup, spec: &str) -> Task<Result<ObjectContent>> {
    read(
        s,
        spec,
        ObjectReadOptions::default(),
        CallOptions::default(),
    )
}

fn info_plain(s: &Setup, spec: &str) -> Task<Result<ObjectInfo>> {
    info(s, spec, CallOptions::default())
}

/// The complete stdin lines `proc` received (at least `n`).
fn lines(ex: &TestEx, proc: &Controllable, n: usize) -> Vec<String> {
    ex.settle();
    let text = proc.stdin_text();
    let mut all: Vec<String> = text.split('\n').map(str::to_owned).collect();
    all.pop();
    assert!(all.len() >= n, "process got {text:?}");
    all
}

fn next(s: &Setup) -> Controllable {
    s.ex.settle();
    s.spawner.next()
}

fn cancel_opts() -> (CancellationToken, CallOptions) {
    let token = CancellationToken::new();
    (token.clone(), CallOptions::with_cancel(token))
}

#[test]
fn spawns_cat_file_batch_command_with_an_open_stdin_and_answers_info() {
    let s = setup(|_| {});
    let p = info_plain(&s, "HEAD");
    let proc = next(&s);
    let args = &proc.spec().args;
    assert!(args.iter().any(|a| a == "--batch-command"));
    assert_eq!(args[args.len() - 2..], ["cat-file", "--batch-command"]);
    assert_eq!(proc.spec().stdin, ProcessStdin::Pipe);
    assert_eq!(proc.spec().env["GIT_OPTIONAL_LOCKS"], "0");
    assert_eq!(lines(&s.ex, &proc, 1), ["info HEAD"]);
    proc.emit_stdout(format!("{OID} commit 123\n"));
    let r = s.ex.finish(p).unwrap();
    assert_eq!(
        (r.oid.as_str(), r.object_type.as_str(), r.size),
        (OID, "commit", 123)
    );
    let stats = s.pool.stats();
    assert_eq!((stats.processes, stats.busy, stats.spawned), (1, 0, 1));
}

#[test]
fn reads_small_objects_inline_whatever_the_chunking() {
    let s = setup(|_| {});
    let p = read_plain(&s, "HEAD:a.txt");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blo"));
    proc.emit_stdout("b 11\n");
    assert_eq!(
        lines(&s.ex, &proc, 2),
        ["info HEAD:a.txt".to_owned(), format!("contents {OID}")]
    );
    let body = format!("{OID} blob 11\nhello\nworld\n");
    for ch in body.chars() {
        proc.emit_stdout(ch.to_string());
    }
    let r = s.ex.finish(p).unwrap();
    assert_eq!(dec(&r.body), "hello\nworld");
    assert_eq!(
        (r.oid.as_str(), r.object_type.as_str(), r.size, r.truncated),
        (OID, "blob", 11, false)
    );
    // The same process serves the next request.
    let p2 = info_plain(&s, OID2);
    lines(&s.ex, &proc, 3);
    proc.emit_stdout(format!("{OID2} tree 0\n"));
    assert_eq!(s.ex.finish(p2).unwrap().object_type, "tree");
    assert_eq!(s.spawner.processes().len(), 1);
}

#[test]
fn handles_empty_and_binary_bodies_and_sha256_ids() {
    let s = setup(|_| {});
    let p = read_plain(&s, "e");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{} blob 0\n", sha256()));
    lines(&s.ex, &proc, 2);
    proc.emit_stdout(format!("{} blob 0\n\n", sha256()));
    let r = s.ex.finish(p).unwrap();
    assert_eq!(r.body, Vec::<u8>::new());
    assert_eq!(r.oid.as_str(), sha256());
    let p2 = read_plain(&s, "bin");
    lines(&s.ex, &proc, 3);
    proc.emit_stdout(format!("{OID} blob 4\n"));
    lines(&s.ex, &proc, 4);
    let mut bytes = format!("{OID} blob 4\n").into_bytes();
    bytes.extend([0u8, 10, 255, 13, 10]);
    proc.emit_stdout(bytes);
    assert_eq!(s.ex.finish(p2).unwrap().body, [0, 10, 255, 13]);
}

#[test]
fn maps_missing_and_ambiguous_objects_without_evicting_the_process() {
    let s = setup(|_| {});
    let p = info_plain(&s, "nope");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout("nope missing\n");
    assert_eq!(unwrap_err(s.ex.finish(p)).code(), ErrorCode::NotFound);
    let p2 = read_plain(&s, "abc");
    lines(&s.ex, &proc, 2);
    proc.emit_stdout("abc ambiguous\n");
    assert_eq!(
        unwrap_err(s.ex.finish(p2)).code(),
        ErrorCode::UnknownRevision
    );
    let stats = s.pool.stats();
    assert_eq!((stats.processes, stats.evicted), (1, 0));
}

#[test]
fn evicts_a_process_that_answers_garbage() {
    let s = setup(|_| {});
    let p = info_plain(&s, "x");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout("what is this\n");
    assert_eq!(unwrap_err(s.ex.finish(p)).code(), ErrorCode::ParseError);
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
    let stats = s.pool.stats();
    assert_eq!((stats.processes, stats.evicted), (0, 1));
    let p2 = read_plain(&s, "y");
    let proc2 = next(&s);
    lines(&s.ex, &proc2, 1);
    proc2.emit_stdout(format!("{OID} blob 3\n"));
    lines(&s.ex, &proc2, 2);
    proc2.emit_stdout(format!("{OID2} blob 3\nabc\n"));
    assert_eq!(unwrap_err(s.ex.finish(p2)).code(), ErrorCode::ParseError);
    let p3 = read_plain(&s, "z");
    let proc3 = next(&s);
    lines(&s.ex, &proc3, 1);
    proc3.emit_stdout(format!("{OID} blob 3\n"));
    lines(&s.ex, &proc3, 2);
    proc3.emit_stdout(format!("{OID} blob 3\nabcX"));
    assert_eq!(unwrap_err(s.ex.finish(p3)).code(), ErrorCode::ParseError);
}

#[test]
fn refuses_invalid_specs_without_spawning() {
    let s = setup(|_| {});
    for bad in ["", "a\nb", "a\rb", "a\0b"] {
        assert_eq!(
            unwrap_err(s.ex.finish(info_plain(&s, bad))).code(),
            ErrorCode::InvalidArgument
        );
    }
    assert!(s.spawner.processes().is_empty());
}

#[test]
fn avoids_head_of_line_blocking_a_slow_request_does_not_delay_the_next_one() {
    let s = setup(|o| o.max = 2);
    let slow = info_plain(&s, "slow");
    let p1 = next(&s);
    lines(&s.ex, &p1, 1);
    let fast = info_plain(&s, "fast");
    let p2 = next(&s);
    assert_eq!(lines(&s.ex, &p2, 1), ["info fast"]);
    p2.emit_stdout(format!("{OID2} blob 1\n"));
    assert_eq!(s.ex.finish(fast).unwrap().oid.as_str(), OID2);
    s.ex.assert_pending(&slow);
    p1.emit_stdout(format!("{OID} blob 2\n"));
    assert_eq!(s.ex.finish(slow).unwrap().oid.as_str(), OID);
}

#[test]
fn queues_beyond_max_fifo_and_hands_freed_processes_to_waiters() {
    let s = setup(|o| o.max = 1);
    let a = info_plain(&s, "a");
    let proc = next(&s);
    let b = info_plain(&s, "b");
    let c = info_plain(&s, "c");
    s.ex.settle();
    assert_eq!(s.pool.stats().waiting, 2);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(a).unwrap();
    assert_eq!(lines(&s.ex, &proc, 2), ["info a", "info b"]);
    proc.emit_stdout(format!("{OID} blob 2\n"));
    s.ex.finish(b).unwrap();
    lines(&s.ex, &proc, 3);
    proc.emit_stdout(format!("{OID} blob 3\n"));
    assert_eq!(s.ex.finish(c).unwrap().size, 3);
    assert_eq!(s.spawner.processes().len(), 1);
}

#[test]
fn a_request_cancelled_while_queued_leaves_the_queue() {
    let s = setup(|o| o.max = 1);
    let a = info_plain(&s, "a");
    let proc = next(&s);
    let (token, o) = cancel_opts();
    let b = info(&s, "b", o);
    s.ex.settle();
    token.cancel();
    assert_eq!(unwrap_err(s.ex.finish(b)).code(), ErrorCode::Cancelled);
    assert_eq!(s.pool.stats().waiting, 0);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(a).unwrap();
    let (token, o) = cancel_opts();
    token.cancel();
    assert_eq!(
        unwrap_err(s.ex.finish(info(&s, "c", o))).code(),
        ErrorCode::Cancelled
    );
    assert_eq!(proc.stdin_text(), "info a\n");
}

#[test]
fn kills_and_evicts_the_process_when_a_request_is_cancelled_mid_body() {
    let s = setup(|_| {});
    let (token, o) = cancel_opts();
    let p = read(&s, "big", ObjectReadOptions::default(), o);
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 50\n"));
    lines(&s.ex, &proc, 2);
    proc.emit_stdout(format!("{OID} blob 50\n0123456789"));
    s.ex.settle();
    token.cancel();
    assert_eq!(unwrap_err(s.ex.finish(p)).code(), ErrorCode::Cancelled);
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
    let stats = s.pool.stats();
    assert_eq!((stats.processes, stats.evicted), (0, 1));
    // A fresh process serves the next request.
    let n = info_plain(&s, "x");
    let proc2 = next(&s);
    lines(&s.ex, &proc2, 1);
    proc2.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(n).unwrap();
}

#[test]
fn a_request_deadline_evicts_the_process_with_timeout() {
    let s = setup(|_| {});
    let p = info(
        &s,
        "slow",
        CallOptions {
            timeout: Some(Duration::from_millis(100)),
            ..CallOptions::default()
        },
    );
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    s.clock.advance(100);
    assert_eq!(unwrap_err(s.ex.finish(p)).code(), ErrorCode::Timeout);
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
}

#[test]
fn stops_idle_processes_after_idle_ms_eof_on_stdin() {
    let s = setup(|o| o.idle = Duration::from_millis(500));
    let p = info_plain(&s, "a");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(p).unwrap();
    s.clock.advance(499);
    assert!(!proc.stdin_closed());
    s.clock.advance(1);
    s.ex.settle();
    assert!(proc.stdin_closed());
    assert_eq!(proc.kill_mode(), None);
    assert_eq!(s.pool.stats().processes, 0);
    proc.exit(0);
    let q = info_plain(&s, "b");
    let proc2 = next(&s);
    lines(&s.ex, &proc2, 1);
    proc2.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(q).unwrap();
}

#[test]
fn reuse_cancels_the_idle_timer() {
    let s = setup(|o| o.idle = Duration::from_millis(500));
    let p = info_plain(&s, "a");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(p).unwrap();
    s.clock.advance(400);
    let q = info_plain(&s, "b");
    lines(&s.ex, &proc, 2);
    s.clock.advance(400);
    assert!(!proc.stdin_closed());
    proc.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(q).unwrap();
}

#[test]
fn routes_objects_above_inline_max_bytes_to_a_streaming_cat_file_with_a_byte_cap() {
    let s = setup(|o| o.inline_max_bytes = 4);
    let p = read(
        &s,
        "HEAD:big.bin",
        ObjectReadOptions { max_bytes: Some(6) },
        CallOptions::default(),
    );
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 10\n"));
    let big = next(&s);
    let args = &big.spec().args;
    assert_eq!(
        args[args.len() - 4..],
        ["cat-file", "--end-of-options", "blob", OID]
    );
    assert_eq!(big.spec().stdin, ProcessStdin::Ignore);
    big.emit_stdout("0123");
    big.emit_stdout("4567");
    let r = s.ex.finish(p).unwrap();
    assert_eq!(dec(&r.body), "012345");
    assert_eq!((r.size, r.truncated), (10, true));
    assert_eq!(big.kill_mode(), Some(KillMode::Tree));
    // The batch process was released before the stream and is reused.
    assert_eq!(proc.stdin_text(), "info HEAD:big.bin\n");
    assert_eq!(s.pool.stats().busy, 0);
}

#[test]
fn streams_a_big_object_completely_when_it_fits_the_cap() {
    let s = setup(|o| {
        o.inline_max_bytes = 4;
        o.max_body_bytes = Some(1024);
    });
    let p = read_plain(&s, "x");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 10\n"));
    let big = next(&s);
    big.emit_stdout("01234");
    big.emit_stdout("56789");
    big.exit(0);
    let r = s.ex.finish(p).unwrap();
    assert_eq!(dec(&r.body), "0123456789");
    assert!(!r.truncated);
}

#[test]
fn reports_a_failing_or_short_streaming_read() {
    let s = setup(|o| o.inline_max_bytes = 4);
    let p = read_plain(&s, "x");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 10\n"));
    let big = next(&s);
    big.emit_stderr(format!("fatal: Not a valid object name {OID}\n"));
    big.exit(128);
    assert_eq!(
        unwrap_err(s.ex.finish(p)).code(),
        ErrorCode::UnknownRevision
    );
    let p2 = read_plain(&s, "y");
    lines(&s.ex, &proc, 2);
    proc.emit_stdout(format!("{OID} blob 10\n"));
    let big2 = next(&s);
    big2.emit_stdout("012");
    big2.exit(0);
    assert_eq!(unwrap_err(s.ex.finish(p2)).code(), ErrorCode::Io);
    let p3 = read(
        &s,
        "z",
        ObjectReadOptions { max_bytes: Some(0) },
        CallOptions::default(),
    );
    lines(&s.ex, &proc, 3);
    proc.emit_stdout(format!("{OID} blob 10\n"));
    next(&s);
    let r = s.ex.finish(p3).unwrap();
    assert!(r.truncated);
    assert_eq!(r.body, Vec::<u8>::new());
}

#[test]
fn cancelling_a_streaming_read_returns_cancelled() {
    let s = setup(|o| o.inline_max_bytes = 4);
    let (token, o) = cancel_opts();
    let p = read(&s, "x", ObjectReadOptions::default(), o);
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 10\n"));
    let big = next(&s);
    big.emit_stdout("01");
    s.ex.settle();
    token.cancel();
    assert_eq!(unwrap_err(s.ex.finish(p)).code(), ErrorCode::Cancelled);
    assert_eq!(big.kill_mode(), Some(KillMode::Tree));
}

#[test]
fn a_process_that_dies_is_evicted_with_io_and_replaced() {
    let s = setup(|_| {});
    let p = info_plain(&s, "a");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.exit(1);
    assert_eq!(unwrap_err(s.ex.finish(p)).code(), ErrorCode::Io);
    assert_eq!(s.pool.stats().processes, 0);
    let q = info_plain(&s, "b");
    let proc2 = next(&s);
    lines(&s.ex, &proc2, 1);
    proc2.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(q).unwrap();
}

#[test]
fn dispose_stops_every_process_fails_waiters_and_later_calls_and_is_idempotent() {
    let s = setup(|o| o.max = 2);
    let idle = info_plain(&s, "idle");
    let p1 = next(&s);
    lines(&s.ex, &p1, 1);
    p1.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(idle).unwrap();
    let busy = info_plain(&s, "busy");
    lines(&s.ex, &p1, 2);
    let busy2 = info_plain(&s, "busy2");
    let p2 = next(&s);
    lines(&s.ex, &p2, 1);
    let waiter = info_plain(&s, "waiter");
    s.ex.settle();
    assert_eq!(s.pool.stats().waiting, 1);
    let pool = s.pool.clone();
    let disposed = s.ex.spawn(async move { pool.dispose().await });
    s.ex.settle();
    assert_eq!(unwrap_err(s.ex.finish(waiter)).code(), ErrorCode::Cancelled);
    assert_eq!(p1.kill_mode(), Some(KillMode::Tree));
    assert_eq!(p2.kill_mode(), Some(KillMode::Tree));
    s.ex.finish(disposed);
    assert!(s.ex.finish(busy).is_err());
    assert!(s.ex.finish(busy2).is_err());
    assert_eq!(
        unwrap_err(s.ex.finish(read_plain(&s, "after"))).code(),
        ErrorCode::Cancelled
    );
    let pool = s.pool.clone();
    s.ex.run(async move { pool.dispose().await });
    assert_eq!(s.pool.stats().processes, 0);
}

#[test]
fn dispose_closes_stdin_of_idle_processes_and_waits_for_their_exit() {
    let s = setup(|_| {});
    let p = info_plain(&s, "a");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    proc.emit_stdout(format!("{OID} blob 1\n"));
    s.ex.finish(p).unwrap();
    let pool = s.pool.clone();
    let d = s.ex.spawn(async move { pool.dispose().await });
    s.ex.settle();
    assert!(proc.stdin_closed());
    assert!(!d.is_finished());
    proc.exit(0);
    s.ex.finish(d);
}

#[test]
fn dispose_drops_a_process_still_queued_in_the_scheduler_without_ever_spawning_it() {
    let spawner = ControllableProcessSpawner::exiting_on_kill();
    let clock = FakeClock::new();
    let stack = make_executor(
        Arc::new(spawner.clone()),
        ExecOpts {
            clock: Some(clock.clone()),
            max_concurrent: 1,
            reserved_interactive: 0,
            ..ExecOpts::default()
        },
    );
    let ex = TestEx::new();
    let executor = stack.executor.clone();
    let blocker = ex.spawn(async move {
        let cmd = GitCommandBuilder::new(
            Some(&fake_repo("repo-1", false)),
            &fake_installation(InstOpts::default()),
        )
        .sub("status")
        .read_only()
        .build();
        executor
            .run(&cmd, RunOptions::default(), &CallOptions::default())
            .await
    });
    ex.settle();
    let first = spawner.next();
    let runner: Arc<dyn GitRunner> = Arc::new(stack.executor.clone());
    let pool = CatFileBatchPool::new(
        runner,
        &fake_repo("repo-1", false),
        CatFileBatchPoolOptions {
            max: 1,
            ..options(&clock)
        },
    )
    .unwrap();
    let p = pool.clone();
    let req = ex.spawn(async move { p.info("HEAD", &CallOptions::default()).await });
    ex.settle();
    let stats = pool.stats();
    assert_eq!((stats.processes, stats.spawned), (1, 1));
    assert_eq!(stack.scheduler.stats().queued, 1);
    let p = pool.clone();
    ex.run(async move { p.dispose().await });
    assert_eq!(unwrap_err(ex.finish(req)).code(), ErrorCode::Cancelled);
    assert_eq!(stack.scheduler.stats().queued, 0);
    first.exit(0);
    ex.finish(blocker).unwrap();
    ex.settle();
    assert_eq!(spawner.processes().len(), 1);
    assert_eq!(pool.stats().processes, 0);
}

#[test]
fn validates_its_options() {
    let clock = FakeClock::new();
    let Stack { executor, .. } = make_executor(
        Arc::new(ControllableProcessSpawner::new()),
        ExecOpts::default(),
    );
    let runner: Arc<dyn GitRunner> = Arc::new(executor);
    let base = || CatFileBatchPoolOptions {
        max: 1,
        idle: Duration::from_millis(1),
        inline_max_bytes: 0,
        ..options(&clock)
    };
    let repo = fake_repo("repo-1", false);
    for o in [
        CatFileBatchPoolOptions { max: 0, ..base() },
        CatFileBatchPoolOptions {
            idle: Duration::ZERO,
            ..base()
        },
    ] {
        assert_eq!(
            CatFileBatchPool::new(Arc::clone(&runner), &repo, o)
                .unwrap_err()
                .code(),
            ErrorCode::Internal
        );
    }
    assert!(CatFileBatchPool::new(runner, &repo, base()).is_ok());
}

// ---- ByteReader ----

fn chunks(parts: &[&str]) -> ByteReader<impl futures_lite::Stream<Item = Vec<u8>> + Unpin + use<>> {
    let owned: Vec<Vec<u8>> = parts.iter().map(|p| p.as_bytes().to_vec()).collect();
    ByteReader::new(stream::iter(owned))
}

#[test]
fn reads_lines_and_exact_byte_counts_across_chunks() {
    futures_lite::future::block_on(async {
        let mut r = chunks(&["ab", "c\nde", "", "f\n", "ghij"]);
        assert_eq!(dec(&r.read_line(DEFAULT_MAX_LINE).await.unwrap()), "abc");
        assert_eq!(dec(&r.read_exact(2).await.unwrap()), "de");
        assert_eq!(dec(&r.read_line(DEFAULT_MAX_LINE).await.unwrap()), "f");
        assert_eq!(dec(&r.read_exact(3).await.unwrap()), "ghi");
        assert_eq!(r.buffered(), 1);
        assert!(r.read_exact(2).await.is_none());
        assert!(r.read_line(DEFAULT_MAX_LINE).await.is_none());
    });
}

#[test]
fn gives_up_on_overlong_lines_and_can_be_closed() {
    futures_lite::future::block_on(async {
        let mut r = chunks(&[&"x".repeat(10), &"y".repeat(10)]);
        assert!(r.read_line(5).await.is_none());
        let mut r2 = chunks(&["a\n"]);
        r2.close();
        assert!(r2.read_line(DEFAULT_MAX_LINE).await.is_none());
    });
}

// ---- Rust-only ----

#[test]
fn the_background_reaper_releases_the_slot_of_an_idle_stopped_process() {
    let spawner = ControllableProcessSpawner::exiting_on_kill();
    let clock = FakeClock::new();
    let stack = make_executor(
        Arc::new(spawner.clone()),
        ExecOpts {
            clock: Some(clock.clone()),
            ..ExecOpts::default()
        },
    );
    let ex = TestEx::new();
    let runner: Arc<dyn GitRunner> = Arc::new(stack.executor.clone());
    let pool = CatFileBatchPool::new(
        runner,
        &fake_repo("repo-1", false),
        CatFileBatchPoolOptions {
            idle: Duration::from_millis(10),
            ..options(&clock)
        },
    )
    .unwrap();
    let stop = CancellationToken::new();
    let reaper = ex.spawn(pool.run(&stop));
    let p = pool.clone();
    let req = ex.spawn(async move { p.info("HEAD", &CallOptions::default()).await });
    ex.settle();
    let proc = spawner.next();
    proc.emit_stdout(format!("{OID} blob 1\n"));
    ex.finish(req).unwrap();
    assert_eq!(stack.scheduler.stats().running, 1);
    clock.advance(10);
    assert!(proc.stdin_closed());
    proc.exit(0);
    ex.settle();
    // Nobody called stats() or made a request: the reaper observed the exit.
    assert_eq!(stack.scheduler.stats().running, 0);
    stop.cancel();
    ex.finish(reaper);
}

#[test]
fn dropping_a_request_mid_response_evicts_its_process() {
    let s = setup(|_| {});
    let p = info_plain(&s, "a");
    let proc = next(&s);
    lines(&s.ex, &proc, 1);
    drop(p);
    s.ex.settle();
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
    let stats = s.pool.stats();
    assert_eq!((stats.processes, stats.evicted), (0, 1));
}

#[test]
fn executor_commands_still_get_a_slot_when_the_pool_stopped_an_idle_process() {
    // One scheduler slot shared by the pool and the executor, and no reaper task: the pool's
    // own timer must observe the exit of its idle-stopped process (as the TS timer did).
    let spawner = ControllableProcessSpawner::exiting_on_kill();
    let clock = FakeClock::new();
    let stack = make_executor(
        Arc::new(spawner.clone()),
        ExecOpts {
            clock: Some(clock.clone()),
            max_concurrent: 1,
            reserved_interactive: 0,
            ..ExecOpts::default()
        },
    );
    let ex = TestEx::new();
    let runner: Arc<dyn GitRunner> = Arc::new(stack.executor.clone());
    let pool = CatFileBatchPool::new(
        runner,
        &fake_repo("repo-1", false),
        CatFileBatchPoolOptions {
            idle: Duration::from_millis(10),
            ..options(&clock)
        },
    )
    .unwrap();
    let p = pool.clone();
    let req = ex.spawn(async move { p.info("HEAD", &CallOptions::default()).await });
    ex.settle();
    let cat_file = spawner.next();
    cat_file.emit_stdout(format!("{OID} blob 1\n"));
    ex.finish(req).unwrap();
    assert_eq!(stack.scheduler.stats().running, 1);

    // The idle timer stops the process; it exits on EOF, but nobody touches the pool again.
    clock.advance(10);
    assert!(cat_file.stdin_closed());
    cat_file.exit(0);
    let executor = stack.executor.clone();
    let status = ex.spawn(async move {
        let cmd = GitCommandBuilder::new(
            Some(&fake_repo("repo-1", false)),
            &fake_installation(InstOpts::default()),
        )
        .sub("status")
        .read_only()
        .build();
        executor
            .run(&cmd, RunOptions::default(), &CallOptions::default())
            .await
    });
    ex.settle();
    assert_eq!(stack.scheduler.stats().queued, 1);

    // The reap timer observes the exit and frees the slot for the queued command.
    clock.advance(5);
    ex.settle();
    assert_eq!(stack.scheduler.stats().queued, 0);
    let git_status = spawner.next();
    git_status.emit_stdout("clean\n");
    git_status.exit(0);
    let out = ex.finish(status).unwrap();
    assert_eq!(out.stdout, b"clean\n");
    assert_eq!(stack.scheduler.stats().running, 0);
}

#[test]
fn the_reap_timer_backs_off_while_a_stopped_process_keeps_running() {
    let spawner = ControllableProcessSpawner::exiting_on_kill();
    let clock = FakeClock::new();
    let stack = make_executor(
        Arc::new(spawner.clone()),
        ExecOpts {
            clock: Some(clock.clone()),
            ..ExecOpts::default()
        },
    );
    let ex = TestEx::new();
    let runner: Arc<dyn GitRunner> = Arc::new(stack.executor.clone());
    let pool = CatFileBatchPool::new(
        runner,
        &fake_repo("repo-1", false),
        CatFileBatchPoolOptions {
            idle: Duration::from_millis(10),
            ..options(&clock)
        },
    )
    .unwrap();
    let p = pool.clone();
    let req = ex.spawn(async move { p.info("HEAD", &CallOptions::default()).await });
    ex.settle();
    let cat_file = spawner.next();
    cat_file.emit_stdout(format!("{OID} blob 1\n"));
    ex.finish(req).unwrap();
    clock.advance(10);
    assert!(cat_file.stdin_closed());
    // git ignores the EOF for a while: the timer keeps retrying (5, 10, 20, ... ms, at most
    // 1 s apart) without the slot being released early.
    clock.advance(5_000);
    assert_eq!(stack.scheduler.stats().running, 1);
    cat_file.exit(0);
    clock.advance(1_000);
    assert_eq!(stack.scheduler.stats().running, 0);
    // Nothing is left to reap: the timer is not re-armed.
    clock.advance(10_000);
    assert_eq!(pool.stats().processes, 0);
}
