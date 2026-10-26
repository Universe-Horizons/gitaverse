//! Port of `read/graph-source.test.ts`. Rows of the TS validation cases that pass values of the
//! wrong JavaScript type (`limit: -1`, `skip: 1.5`, `since: NaN`, `until: Infinity`, an
//! include of `-x`) cannot be written: the query fields are `u32`/`i64` and the tips are
//! validated `Revspec`s.

use futures_lite::StreamExt;
use gitaverse_domain::{ObjectFormat, Oid, Revspec};
use gitaverse_git_parsers::FormatSpec;
use gitaverse_graph::GraphOrder;
use gitaverse_kernel::{CallOptions, CancellationToken, DetailValue, ErrorCode};
use gitaverse_ports::{GraphQuery, KillMode, Pathspec, PathspecMagic};

use crate::internal::format_caps;
use crate::test_support::{
    FakeRepoOptions, collect, err_code, fake_installation, fake_repo, repo, unwrap,
};
use crate::test_util::{UnitOpts, unit, unit_engine};

fn a() -> String {
    "a".repeat(40)
}
fn b() -> String {
    "b".repeat(40)
}
fn c() -> String {
    "c".repeat(40)
}

/// One `log -z --format=<graph>` record.
fn record(oid: &str, parents: &[&str], subject: &str) -> String {
    format!(
        "\x1e{}\0",
        [
            oid,
            &parents.join(" "),
            "1700000000",
            "Ann",
            "ann@example.com",
            subject
        ]
        .join("\0")
    )
}

fn graph_format() -> String {
    FormatSpec::graph(&format_caps(&fake_installation("2.43.0").capabilities)).format
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn q() -> GraphQuery {
    GraphQuery {
        include: vec![rev("HEAD")],
        exclude: Vec::new(),
        order: GraphOrder::Topo,
        ..GraphQuery::default()
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

#[test]
fn builds_the_minimal_walk_and_parses_records_into_one_batch() {
    let u = unit();
    u.spawner.on(["log"]).stdout_chunks([
        record(&c(), &[&b()], "c"),
        record(&b(), &[&a()], "b"),
        record(&a(), &[], "a"),
    ]);
    let (batches, _) = smol::block_on(collect(u.engine.graph.stream(&repo(), &q(), &o())));
    assert_eq!(
        u.args(0),
        [
            "log".to_owned(),
            "-z".to_owned(),
            format!("--format={}", graph_format()),
            "--topo-order".to_owned(),
            "--end-of-options".to_owned(),
            "HEAD".to_owned(),
            "--".to_owned(),
        ]
    );
    let call = &u.calls()[0];
    assert!(call.args().iter().any(|x| x == "log.showSignature=false"));
    assert_eq!(
        call.spec.env.get("GIT_OPTIONAL_LOCKS").map(String::as_str),
        Some("0")
    );
    assert_eq!(batches.len(), 1);
    let batch = &batches[0];
    assert_eq!(batch.count, 3);
    assert_eq!(batch.subjects, ["c", "b", "a"]);
    assert_eq!(
        unwrap(Oid::from_bytes(&batch.oids[..20])).as_str(),
        c().as_str()
    );
    assert_eq!(batch.parent_offsets, [0, 1, 2, 2]);
}

#[test]
fn composes_every_option_date_order_first_parent_paging_dates_authors_excludes_pathspec_magic() {
    let u = unit();
    u.spawner.on(["log"]).stdout("");
    let query = GraphQuery {
        include: vec![rev("main"), rev("topic")],
        exclude: vec![rev("origin/main")],
        order: GraphOrder::Date,
        first_parent: true,
        limit: Some(50),
        skip: Some(10),
        since: Some(1_600_000_000),
        until: Some(1_700_000_000),
        authors: vec!["Ann".to_owned(), "Bob".to_owned()],
        paths: vec![
            Pathspec::with_magic("src", PathspecMagic::Glob),
            Pathspec::new("a b.txt"),
        ],
    };
    let _ = smol::block_on(collect(u.engine.graph.stream(&repo(), &query, &o())));
    let expected: Vec<String> = [
        "log",
        "-z",
        &format!("--format={}", graph_format()),
        "--date-order",
        "--first-parent",
        "--max-count=50",
        "--skip=10",
        "--since=@1600000000",
        "--until=@1700000000",
        "--extended-regexp",
        "--author=Ann",
        "--author=Bob",
        "--end-of-options",
        "main",
        "topic",
        "^origin/main",
        "--",
        ":(glob)src",
        ":(literal)a b.txt",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    assert_eq!(u.args(0), expected);
    // Pathspec magic drops the global --literal-pathspecs.
    assert!(
        !u.calls()[0]
            .args()
            .iter()
            .any(|x| x == "--literal-pathspecs")
    );
}

#[test]
fn keeps_literal_pathspecs_for_plain_paths_and_sends_skip_0_as_nothing() {
    let u = unit();
    u.spawner.on(["log"]).stdout("");
    let query = GraphQuery {
        skip: Some(0),
        paths: vec![Pathspec::new("*.ts")],
        ..q()
    };
    let _ = smol::block_on(collect(u.engine.graph.stream(&repo(), &query, &o())));
    assert!(
        u.calls()[0]
            .args()
            .iter()
            .any(|x| x == "--literal-pathspecs")
    );
    assert_eq!(
        u.args(0),
        [
            "log".to_owned(),
            "-z".to_owned(),
            format!("--format={}", graph_format()),
            "--topo-order".to_owned(),
            "--end-of-options".to_owned(),
            "HEAD".to_owned(),
            "--".to_owned(),
            "*.ts".to_owned(),
        ]
    );
}

#[test]
fn first_parent_keeps_one_parent_per_commit_and_the_merge_flag() {
    let u = unit();
    let d = "d".repeat(40);
    u.spawner
        .on(["log"])
        .stdout(record(&d, &[&c(), &b()], "merge"));
    let query = GraphQuery {
        first_parent: true,
        ..q()
    };
    let (batches, _) = smol::block_on(collect(u.engine.graph.stream(&repo(), &query, &o())));
    assert!(batches[0].is_merge[0]);
    assert_eq!(batches[0].parent_offsets, [0, 1]);
}

#[test]
fn batches_by_the_configured_size_sha256_ids_are_32_bytes() {
    let u = unit_engine(UnitOpts {
        graph_batch_size: Some(2),
        ..UnitOpts::default()
    });
    let (x, y, z) = ("1".repeat(64), "2".repeat(64), "3".repeat(64));
    u.spawner.on(["log"]).stdout_chunks([
        record(&x, &[&y], "x"),
        record(&y, &[&z], "y"),
        record(&z, &[], "z"),
    ]);
    let sha256 = fake_repo(FakeRepoOptions {
        object_format: ObjectFormat::Sha256,
        ..FakeRepoOptions::default()
    });
    let (batches, _) = smol::block_on(collect(u.engine.graph.stream(&sha256, &q(), &o())));
    let counts: Vec<usize> = batches.iter().map(|b| b.count).collect();
    assert_eq!(counts, [2, 1]);
    assert_eq!(batches[0].object_format, ObjectFormat::Sha256);
    assert_eq!(batches[0].oids.len(), 2 * 32);
}

#[test]
fn an_empty_include_and_invalid_options_never_spawn() {
    let u = unit();
    let empty = GraphQuery {
        include: Vec::new(),
        ..q()
    };
    let (items, done) = smol::block_on(collect(u.engine.graph.stream(&repo(), &empty, &o())));
    assert!(items.is_empty());
    let summary = unwrap(done);
    assert_eq!((summary.count, summary.partial), (0, false));
    // The invalid-option rows are type-level in Rust (see the module docs).
    assert!(u.calls().is_empty());
}

#[test]
fn classifies_git_failures_unknown_tip_and_reports_parse_errors_with_partial_results() {
    let u = unit_engine(UnitOpts {
        graph_batch_size: Some(1),
        ..UnitOpts::default()
    });
    u.spawner
        .on(["log"])
        .stderr("fatal: bad revision 'nope'\n")
        .exit(128);
    let bad = GraphQuery {
        include: vec![rev("nope")],
        ..q()
    };
    let (items, done) = smol::block_on(collect(u.engine.graph.stream(&repo(), &bad, &o())));
    assert!(items.is_empty());
    assert_eq!(err_code(done), ErrorCode::UnknownRevision);

    u.spawner.on(["log"]).stdout_chunks([
        record(&c(), &[&b()], "c"),
        "garbage-without-sentinel\0".to_owned(),
    ]);
    let (got, done) = smol::block_on(collect(u.engine.graph.stream(&repo(), &q(), &o())));
    assert_eq!(got.len(), 1);
    let e = done.unwrap_err();
    assert_eq!(e.code(), ErrorCode::ParseError);
    assert_eq!(e.details().get("partial"), Some(&DetailValue::Bool(true)));
}

#[test]
fn a_pre_aborted_signal_is_cancelled_without_spawning_cancel_kills_a_running_walk() {
    let u = unit_engine(UnitOpts {
        graph_batch_size: Some(1),
        ..UnitOpts::default()
    });
    let token = CancellationToken::new();
    token.cancel();
    let aborted = u
        .engine
        .graph
        .stream(&repo(), &q(), &CallOptions::with_cancel(token));
    assert_eq!(
        err_code(smol::block_on(collect(aborted)).1),
        ErrorCode::Cancelled
    );
    assert!(u.calls().is_empty());

    u.spawner
        .on(["log"])
        .stdout_chunks([record(&c(), &[&b()], "c"), record(&b(), &[&a()], "b")])
        .hang();
    let mut running = u.engine.graph.stream(&repo(), &q(), &o());
    smol::block_on(async {
        let first = running.next().await.unwrap();
        assert_eq!(first.count, 1);
        running.cancel();
        assert_eq!(err_code(running.completion().await), ErrorCode::Cancelled);
    });
    assert_eq!(u.calls()[0].killed(), Some(KillMode::Tree));
}
