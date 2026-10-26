//! Port of `read/internal/context.test.ts`.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_lite::StreamExt;
use gitaverse_git_exec::{GitCommand, GitCommandBuilder};
use gitaverse_git_parsers::StreamingParser;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, DetailValue, ErrorCode, Message, MessageParam,
    Result, ResultStream, StreamSummary,
};
use gitaverse_ports::KillMode;

use crate::internal::{
    StreamPipeline, aborted_result, forward_stream, is_abort, lines, map_limit, settled_stream,
    stream_parsed,
};
use crate::read_engine_error;
use crate::test_support::{collect, drain, err_code, fake_installation, repo, unwrap};
use crate::test_util::unit;

/// A parser of LF-separated words; `bad` latches a parse error; the rest is emitted by `end`
/// (or `end` fails when `tail_fails`).
struct WordParser {
    error: Option<AppError>,
    rest: String,
    tail_fails: bool,
}

impl WordParser {
    fn new(tail_fails: bool) -> Self {
        Self {
            error: None,
            rest: String::new(),
            tail_fails,
        }
    }
}

fn parse_error(fallback: &'static str) -> AppError {
    AppError::new(ErrorCode::ParseError, Message::new("p", fallback))
}

impl StreamingParser for WordParser {
    type Record = String;

    fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        let text = format!("{}{}", self.rest, String::from_utf8_lossy(chunk));
        let mut parts: Vec<String> = text.split('\n').map(str::to_owned).collect();
        self.rest = parts.pop().unwrap_or_default();
        if let Some(at) = parts.iter().position(|p| p == "bad") {
            self.error = Some(parse_error("bad"));
            parts.truncate(at);
        }
        parts
    }

    fn end(self) -> Result<Vec<String>> {
        if self.tail_fails {
            return Err(parse_error("tail"));
        }
        Ok(if self.rest.is_empty() {
            Vec::new()
        } else {
            vec![self.rest]
        })
    }

    fn error(&self) -> Option<&AppError> {
        self.error.as_ref()
    }

    fn parse_all(mut self, bytes: &[u8]) -> Result<Vec<String>> {
        let mut out = self.push(bytes);
        out.extend(self.end()?);
        Ok(out)
    }
}

fn cmd() -> Result<GitCommand> {
    GitCommandBuilder::new(Some(&repo()), &fake_installation("2.43.0"))
        .sub("log")
        .read_only()
        .try_build()
}

fn words() -> StreamPipeline<String, String> {
    StreamPipeline::identity()
}

fn summary(count: u64) -> StreamSummary {
    StreamSummary {
        count,
        partial: false,
    }
}

#[test]
fn stream_parsed_maps_skips_and_limits_client_side_a_full_stream_kills_git_and_completes_ok() {
    let u = unit();
    u.spawner
        .on(["log"])
        .stdout_chunks(["a\nb\nc\n", "d\ne\n"])
        .hang();
    let mut pipeline = StreamPipeline::new(|w: String| (w != "b").then(|| w.to_uppercase()));
    pipeline.skip = Some(1);
    pipeline.limit = Some(2);
    let mut s = stream_parsed(
        &u.ctx(),
        cmd,
        WordParser::new(false),
        pipeline,
        &CallOptions::default(),
    );
    smol::block_on(async {
        assert_eq!(drain(&mut s).await, ["C", "D"]);
        assert_eq!(unwrap(s.completion().await), summary(2));
    });
    assert_eq!(u.calls()[0].killed(), Some(KillMode::Tree));
}

#[test]
fn stream_parsed_a_limit_of_0_completes_without_spawning_end_records_are_emitted() {
    let u = unit();
    let mut zero = words();
    zero.limit = Some(0);
    let s = stream_parsed(
        &u.ctx(),
        cmd,
        WordParser::new(false),
        zero,
        &CallOptions::default(),
    );
    let (items, done) = smol::block_on(collect(s));
    assert!(items.is_empty());
    assert_eq!(unwrap(done), summary(0));
    assert!(u.calls().is_empty());
    u.spawner.on(["log"]).stdout("x\ny");
    let s = stream_parsed(
        &u.ctx(),
        cmd,
        WordParser::new(false),
        words(),
        &CallOptions::default(),
    );
    assert_eq!(smol::block_on(collect(s)).0, ["x", "y"]);
}

#[test]
fn stream_parsed_build_failures_parse_errors_mid_stream_and_at_end_and_git_errors_end_the_stream() {
    let u = unit();
    let invalid = stream_parsed(
        &u.ctx(),
        || GitCommandBuilder::new(None, &fake_installation("2.43.0")).try_build(),
        WordParser::new(false),
        words(),
        &CallOptions::default(),
    );
    assert_eq!(
        err_code(smol::block_on(collect(invalid)).1),
        ErrorCode::InvalidArgument
    );

    u.spawner.on(["log"]).stdout("a\nbad\nc\n").hang();
    let midway = stream_parsed(
        &u.ctx(),
        cmd,
        WordParser::new(false),
        words(),
        &CallOptions::default(),
    );
    let (items, done) = smol::block_on(collect(midway));
    assert_eq!(items, ["a"]);
    let e = done.unwrap_err();
    assert_eq!(e.code(), ErrorCode::ParseError);
    assert_eq!(e.details().get("partial"), Some(&DetailValue::Bool(true)));

    u.spawner.on(["log"]).stdout("a\n");
    let tail = stream_parsed(
        &u.ctx(),
        cmd,
        WordParser::new(true),
        words(),
        &CallOptions::default(),
    );
    let (items, done) = smol::block_on(collect(tail));
    assert_eq!(items, ["a"]);
    assert_eq!(err_code(done), ErrorCode::ParseError);

    u.spawner
        .on(["log"])
        .stderr("fatal: bad revision 'x'\n")
        .exit(128)
        .times(2);
    let failing = stream_parsed(
        &u.ctx(),
        cmd,
        WordParser::new(false),
        words(),
        &CallOptions::default(),
    );
    assert_eq!(
        err_code(smol::block_on(collect(failing)).1),
        ErrorCode::UnknownRevision
    );
    let mut replacing = words();
    replacing.on_git_error = Some(Box::new(|e, delivered| {
        (e.code() == ErrorCode::UnknownRevision && delivered == 0).then_some(Ok(summary(0)))
    }));
    let replaced = stream_parsed(
        &u.ctx(),
        cmd,
        WordParser::new(false),
        replacing,
        &CallOptions::default(),
    );
    assert_eq!(unwrap(smol::block_on(collect(replaced)).1), summary(0));
}

#[test]
fn stream_parsed_an_abort_while_git_runs_is_cancelled_with_the_delivered_count() {
    let u = unit();
    u.spawner.on(["log"]).stdout_chunks(["a\n", "b\n"]).hang();
    let token = CancellationToken::new();
    let mut s = stream_parsed(
        &u.ctx(),
        cmd,
        WordParser::new(false),
        words(),
        &CallOptions::with_cancel(token.clone()),
    );
    let mut got = Vec::new();
    smol::block_on(async {
        while let Some(w) = s.next().await {
            got.push(w);
            token.cancel();
        }
        assert_eq!(got, ["a"]);
        assert_eq!(err_code(s.completion().await), ErrorCode::Cancelled);
    });
}

fn numbers(items: Vec<i32>) -> ResultStream<i32> {
    ResultStream::new(move |push, _token| async move {
        let n = items.len();
        for i in items {
            push.push(i).await;
        }
        Ok(summary(u64::try_from(n).unwrap()))
    })
}

#[test]
fn forward_stream_forwards_items_and_the_outcome_an_open_failure_completes_the_stream() {
    let inner = numbers(vec![1, 2]);
    let s = forward_stream(
        move |_call| async move { Ok(inner) },
        &CallOptions::default(),
    );
    let (items, done) = smol::block_on(collect(s));
    assert_eq!(items, [1, 2]);
    assert_eq!(unwrap(done), summary(2));
    let failed = forward_stream::<i32, _, _>(
        |_call| async { Err(read_engine_error!(ErrorCode::NotFound, "k", "x")) },
        &CallOptions::default(),
    );
    let (items, done) = smol::block_on(collect(failed));
    assert!(items.is_empty());
    assert_eq!(err_code(done), ErrorCode::NotFound);
    let inner_fail = forward_stream::<i32, _, _>(
        |_call| async {
            Ok(settled_stream(Err(read_engine_error!(
                ErrorCode::Io,
                "k",
                "x"
            ))))
        },
        &CallOptions::default(),
    );
    assert_eq!(
        err_code(smol::block_on(collect(inner_fail)).1),
        ErrorCode::Io
    );
}

#[test]
fn forward_stream_cancelling_the_outer_stream_cancels_the_source() {
    let source_cancelled = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&source_cancelled);
    let source = ResultStream::new(move |push, token| async move {
        let _watch = token.on_cancel(move |_| flag.store(true, Ordering::SeqCst));
        for i in 0..100 {
            if token.is_cancelled() {
                break;
            }
            push.push(i).await;
        }
        Ok(summary(100))
    });
    let mut s = forward_stream(
        move |_call| async move { Ok(source) },
        &CallOptions::default(),
    );
    smol::block_on(async {
        while let Some(x) = s.next().await {
            if x == 1 {
                // TS `break` out of `for await` cancels the stream.
                s.cancel();
                break;
            }
        }
        assert_eq!(err_code(s.completion().await), ErrorCode::Cancelled);
    });
    assert!(source_cancelled.load(Ordering::SeqCst));

    let token = CancellationToken::new();
    let late_token = token.clone();
    let late = forward_stream::<i32, _, _>(
        move |_call| async move {
            late_token.cancel();
            Ok(settled_stream(Ok(summary(0))))
        },
        &CallOptions::with_cancel(token),
    );
    assert_eq!(
        err_code(smol::block_on(collect(late)).1),
        ErrorCode::Cancelled
    );
}

#[test]
fn map_limit_keeps_order_respects_the_limit_and_stops_at_the_first_error() {
    let running = Cell::new(0);
    let peak = Cell::new(0);
    let items = [5, 1, 4, 2, 3];
    let r = smol::block_on(map_limit(&items, 2, |n, _| {
        let (running, peak) = (&running, &peak);
        async move {
            running.set(running.get() + 1);
            peak.set(peak.get().max(running.get()));
            // A task of "duration" n: n yields to the other workers.
            for _ in 0..*n {
                futures_lite::future::yield_now().await;
            }
            running.set(running.get() - 1);
            Ok(n * 10)
        }
    }));
    assert_eq!(unwrap(r), [50, 10, 40, 20, 30]);
    assert_eq!(peak.get(), 2);
    let started = Cell::new(0);
    let items = [1, 2, 3, 4, 5, 6];
    let failed = smol::block_on(map_limit(&items, 1, |n, _| {
        started.set(started.get() + 1);
        let n = *n;
        async move {
            if n == 2 {
                Err(read_engine_error!(ErrorCode::Io, "k", "x"))
            } else {
                Ok(n)
            }
        }
    }));
    assert_eq!(err_code(failed), ErrorCode::Io);
    assert_eq!(started.get(), 2);
    let empty: [i32; 0] = [];
    let none = smol::block_on(map_limit(&empty, 4, |_, _| async { Ok(1) }));
    assert!(unwrap(none).is_empty());
}

#[test]
fn small_helpers_aborted_result_is_abort_lines_engine_error() {
    assert!(aborted_result(&CallOptions::default()).is_ok());
    let token = CancellationToken::new();
    token.cancel();
    assert_eq!(
        err_code(aborted_result(&CallOptions::with_cancel(token))),
        ErrorCode::Cancelled
    );
    assert!(is_abort(&AppError::cancelled()));
    assert!(is_abort(&AppError::timeout(Duration::from_millis(5))));
    assert!(!is_abort(&read_engine_error!(ErrorCode::Io, "k", "x")));
    assert_eq!(lines("a\r\nb\n\nc"), ["a", "b", "c"]);
    let e = read_engine_error!(ErrorCode::NotFound, "key", "Missing {x}", x = "y").with_path("/p");
    assert_eq!(e.message().key, "error.readEngine.key");
    assert_eq!(e.message().fallback, "Missing {x}");
    assert_eq!(
        e.message().param("x"),
        Some(&MessageParam::Text("y".to_owned()))
    );
    assert_eq!(e.details().path(), Some("/p"));
}
