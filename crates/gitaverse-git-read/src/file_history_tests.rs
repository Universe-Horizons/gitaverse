//! Port of `read/file-history.test.ts`. The validation rows with ill-typed values (`limit:
//! -1`, `skip: 0.5`, an empty path) have no Rust input: the counts are `u32` and
//! `RepoRelativePath::parse` refuses an empty path (asserted instead).

use gitaverse_domain::{RepoRelativePath, Revspec};
use gitaverse_git_parsers::FormatSpec;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::FileHistoryOptions;
use serde_json::json;

use crate::internal::format_caps;
use crate::test_support::{collect, err_code, fake_installation, repo, unwrap};
use crate::test_util::unit;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const C: &str = "cccccccccccccccccccccccccccccccccccccccc";

fn path(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn format() -> String {
    FormatSpec::file_history(&format_caps(&fake_installation("2.43.0").capabilities)).format
}

fn entry(oid: &str, parents: &[&str], subject: &str, status: &str, paths: &[&str]) -> String {
    let head = [
        oid,
        &parents.join(" "),
        "Ann",
        "ann@example.com",
        "1700000000",
        "2023-11-14T22:13:20+00:00",
        subject,
    ]
    .join("\0");
    let tail = paths.iter().fold(String::new(), |mut out, p| {
        out.push_str(p);
        out.push('\0');
        out
    });
    format!("\x1e{head}\0\n{status}\0{tail}")
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn strings(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn follow_follow_m_limit_and_skip_applied_to_the_produced_entries() {
    let u = unit();
    u.spawner.on(["log"]).stdout_chunks([
        entry(C, &[B], "c", "M", &["new.txt"]),
        entry(B, &[A], "b", "R100", &["old.txt", "new.txt"]),
        entry(A, &[], "a", "A", &["old.txt"]),
    ]);
    let opts = FileHistoryOptions {
        follow: true,
        skip: Some(1),
        limit: Some(1),
        since: None,
    };
    let (h, _) = smol::block_on(collect(u.engine.history.history(
        &repo(),
        &path("new.txt"),
        &opts,
        &o(),
    )));
    let rows: Vec<serde_json::Value> = h
        .iter()
        .map(|e| {
            json!([
                e.commit.subject,
                e.status,
                e.path.as_str(),
                e.previous_path.as_ref().map(RepoRelativePath::as_str)
            ])
        })
        .collect();
    assert_eq!(rows, [json!(["b", "R", "new.txt", "old.txt"])]);
    assert_eq!(
        u.args(0),
        strings(&[
            "log",
            "-z",
            "--name-status",
            &format!("--format={}", format()),
            "--follow",
            "--find-renames",
            "--end-of-options",
            "HEAD",
            "--",
            "new.txt",
        ])
    );
    assert!(
        u.calls()[0]
            .args()
            .iter()
            .any(|a| a == "log.showSignature=false")
    );
}

#[test]
fn without_follow_git_pages_with_max_count_skip_from_a_start_revision() {
    let u = unit();
    u.spawner
        .on(["log"])
        .stdout(entry(A, &[], "a", "A", &["x y.txt"]));
    let opts = FileHistoryOptions {
        follow: false,
        limit: Some(5),
        skip: Some(2),
        since: Some(Revspec::parse("v1").unwrap()),
    };
    let (h, _) = smol::block_on(collect(u.engine.history.history(
        &repo(),
        &path("x y.txt"),
        &opts,
        &o(),
    )));
    assert_eq!(h.len(), 1);
    assert_eq!(
        u.args(0),
        strings(&[
            "log",
            "-z",
            "--name-status",
            &format!("--format={}", format()),
            "--max-count=5",
            "--skip=2",
            "--end-of-options",
            "v1",
            "--",
            "x y.txt",
        ])
    );
}

#[test]
fn an_unborn_head_is_an_empty_history_an_unknown_start_revision_is_not() {
    let u = unit();
    let unknown =
        "fatal: ambiguous argument 'HEAD': unknown revision or path not in the working tree.\n";
    u.spawner.on(["log"]).stderr(unknown).exit(128).times(2);
    let follow = FileHistoryOptions {
        follow: true,
        ..FileHistoryOptions::default()
    };
    let (items, done) = smol::block_on(collect(u.engine.history.history(
        &repo(),
        &path("a"),
        &follow,
        &o(),
    )));
    assert!(items.is_empty());
    assert_eq!(unwrap(done).count, 0);
    let from_head = FileHistoryOptions {
        since: Some(Revspec::parse("HEAD").unwrap()),
        ..follow
    };
    let (_, done) = smol::block_on(collect(u.engine.history.history(
        &repo(),
        &path("a"),
        &from_head,
        &o(),
    )));
    assert_eq!(err_code(done), ErrorCode::UnknownRevision);
}

#[test]
fn validation_parse_errors_and_cancellation() {
    let u = unit();
    assert_eq!(
        RepoRelativePath::parse("").unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    assert!(u.calls().is_empty());
    u.spawner
        .on(["log"])
        .stdout(format!("{}\x1etruncated", entry(A, &[], "a", "A", &["a"])));
    let plain = FileHistoryOptions::default();
    let (items, done) = smol::block_on(collect(u.engine.history.history(
        &repo(),
        &path("a"),
        &plain,
        &o(),
    )));
    assert_eq!(items.len(), 1);
    assert_eq!(err_code(done), ErrorCode::ParseError);
    let token = CancellationToken::new();
    token.cancel();
    let (_, done) = smol::block_on(collect(u.engine.history.history(
        &repo(),
        &path("a"),
        &plain,
        &CallOptions::with_cancel(token),
    )));
    assert_eq!(err_code(done), ErrorCode::Cancelled);
}
