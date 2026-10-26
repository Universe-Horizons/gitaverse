//! Port of `blame/blame-cli.test.ts` (the port with the cache disabled, over a fake spawner).

use futures_lite::StreamExt;
use futures_lite::future::poll_once;
use gitaverse_domain::{RepoRelativePath, Revspec};
use gitaverse_git_read::test_support::{collect, err_code, repo, unwrap};
use gitaverse_kernel::{CallOptions, CancellationToken, DetailValue, ErrorCode, StreamSummary};
use gitaverse_ports::{BlameHunk, BlameOptions, BlamePort, KillMode};

use crate::test_util::{UnitBlame, hunk, porcelain, unit_blame};

fn a() -> String {
    "a".repeat(40)
}
fn b() -> String {
    "b".repeat(40)
}

fn text() -> String {
    porcelain(&[hunk(&a(), 1, &["x", "y"]), hunk(&b(), 3, &["z"])])
}

fn path(p: &str) -> RepoRelativePath {
    RepoRelativePath::parse(p).unwrap()
}

fn rev(r: &str) -> Revspec {
    Revspec::parse(r).unwrap()
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn plain() -> UnitBlame {
    unit_blame(Some(0))
}

fn run(u: &UnitBlame, r: &str, p: &str, opts: BlameOptions) -> Vec<BlameHunk> {
    let s = u.blame.blame(&repo(), &rev(r), &path(p), &opts, &o());
    smol::block_on(collect(s)).0
}

fn summary(count: u64) -> StreamSummary {
    StreamSummary {
        count,
        partial: false,
    }
}

// --- argv -------------------------------------------------------------------------------------

#[test]
fn runs_blame_porcelain_rev_path_read_only_without_end_of_options() {
    let u = plain();
    u.spawner.on(["blame"]).stdout(text());
    let got = run(&u, "v1.0", "src/a b.ts", BlameOptions::default());
    let lines: Vec<Vec<String>> = got.into_iter().map(|h| h.lines).collect();
    assert_eq!(lines, [vec!["x", "y"], vec!["z"]]);
    assert_eq!(
        u.args(0),
        ["blame", "--porcelain", "v1.0", "--", "src/a b.ts"]
    );
    let call = &u.spawner.calls()[0];
    assert!(call.args().iter().any(|a| a == "--literal-pathspecs"));
    assert_eq!(
        call.spec.env.get("GIT_OPTIONAL_LOCKS").map(String::as_str),
        Some("0")
    );
    u.spawner.verify_all_consumed();
}

#[test]
fn maps_options_to_flags() {
    let opts = |w, m, c| BlameOptions {
        ignore_whitespace: w,
        moves: m,
        copies: c,
    };
    let rows: [(BlameOptions, &[&str]); 5] = [
        (opts(true, false, false), &["-w"]),
        (opts(false, true, false), &["-M"]),
        (opts(false, false, true), &["-C"]),
        (opts(true, true, true), &["-w", "-M", "-C"]),
        (opts(false, false, false), &[]),
    ];
    for (row, flags) in rows {
        let u = plain();
        u.spawner.on(["blame"]).stdout("");
        run(&u, "HEAD", "f", row);
        let mut expected = vec!["blame", "--porcelain"];
        expected.extend_from_slice(flags);
        expected.extend_from_slice(&["HEAD", "--", "f"]);
        assert_eq!(u.args(0), expected, "{row:?}");
        u.spawner.verify_all_consumed();
    }
}

#[test]
fn keeps_hostile_paths_after_double_dash_and_literal() {
    let u = plain();
    u.spawner.on(["blame"]).stdout("").persist();
    for p in [
        "--output=/tmp/x",
        "-p",
        ":(top)x",
        "$(rm -rf)",
        "a\nb",
        "*.ts",
        "-",
    ] {
        run(&u, "HEAD", p, BlameOptions::default());
    }
    for a in u.all_args() {
        let sep = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(sep, a.len() - 2);
        assert_eq!(a[..sep], ["blame", "--porcelain", "HEAD"]);
    }
    assert_eq!(u.args(0).last().unwrap(), "--output=/tmp/x");
    // :(top) would be pathspec magic; the engine runs with --literal-pathspecs.
    assert!(
        u.spawner
            .calls()
            .iter()
            .all(|c| c.args().iter().any(|a| a == "--literal-pathspecs"))
    );
    u.spawner.verify_all_consumed();
}

/// TS passes `'--output=x' as never` revisions; `Revspec` refuses them before any port call.
#[test]
fn refuses_option_looking_revisions_and_nul_before_spawning() {
    let u = plain();
    for bad in ["--output=x", "-p", "a\0b", ""] {
        assert_eq!(err_code(Revspec::parse(bad)), ErrorCode::InvalidArgument);
    }
    assert!(u.spawner.calls().is_empty());
}

/// TS passes `'' as never`; `RepoRelativePath` refuses an empty path.
#[test]
fn refuses_an_empty_path_before_spawning() {
    let u = plain();
    assert_eq!(
        err_code(RepoRelativePath::parse("")),
        ErrorCode::InvalidArgument
    );
    assert!(u.spawner.calls().is_empty());
}

#[test]
fn does_not_spawn_when_the_signal_is_already_aborted() {
    let u = plain();
    let token = CancellationToken::new();
    token.cancel();
    let s = u.blame.blame(
        &repo(),
        &rev("HEAD"),
        &path("f"),
        &BlameOptions::default(),
        &CallOptions::with_cancel(token),
    );
    let (_, done) = smol::block_on(collect(s));
    assert_eq!(err_code(done), ErrorCode::Cancelled);
    assert!(u.spawner.calls().is_empty());
}

// --- results and failures ---------------------------------------------------------------------

#[test]
fn is_lazy_nothing_is_spawned_before_the_first_read() {
    let u = plain();
    let _s = u.blame.blame(
        &repo(),
        &rev("HEAD"),
        &path("f"),
        &BlameOptions::default(),
        &o(),
    );
    assert!(u.spawner.calls().is_empty());
}

#[test]
fn streams_hunks_across_arbitrary_stdout_chunking() {
    let u = plain();
    let text = text();
    let chunks: Vec<&[u8]> = text.as_bytes().chunks(7).collect();
    u.spawner.on(["blame"]).stdout_chunks(chunks);
    let s = u.blame.blame(
        &repo(),
        &rev("HEAD"),
        &path("f.txt"),
        &BlameOptions::default(),
        &o(),
    );
    let (items, done) = smol::block_on(collect(s));
    let starts: Vec<u32> = items.iter().map(|h| h.final_start).collect();
    assert_eq!(starts, [1, 3]);
    assert_eq!(unwrap(done), summary(2));
}

#[test]
fn an_empty_file_yields_an_empty_stream() {
    let u = plain();
    u.spawner.on(["blame"]).stdout("");
    let s = u.blame.blame(
        &repo(),
        &rev("HEAD"),
        &path("f"),
        &BlameOptions::default(),
        &o(),
    );
    let (items, done) = smol::block_on(collect(s));
    assert!(items.is_empty());
    assert_eq!(unwrap(done), summary(0));
}

#[test]
fn classifies_git_failures() {
    for (stderr, code) in [
        ("fatal: no such path 'x' in HEAD\n", ErrorCode::NotFound),
        ("fatal: no such ref: nope\n", ErrorCode::UnknownRevision),
    ] {
        let u = plain();
        u.spawner.on(["blame"]).stderr(stderr).exit(128);
        let s = u.blame.blame(
            &repo(),
            &rev("HEAD"),
            &path("x"),
            &BlameOptions::default(),
            &o(),
        );
        let (items, done) = smol::block_on(collect(s));
        assert!(items.is_empty());
        assert_eq!(err_code(done), code, "{stderr}");
    }
}

#[test]
fn a_parse_error_stops_the_stream_with_parse_error_and_partial() {
    let u = plain();
    u.spawner
        .on(["blame"])
        .stdout(format!("{}garbage\n", text()))
        .hang();
    let s = u.blame.blame(
        &repo(),
        &rev("HEAD"),
        &path("f.txt"),
        &BlameOptions::default(),
        &o(),
    );
    let (items, done) = smol::block_on(collect(s));
    assert_eq!(items.len(), 2);
    let e = done.unwrap_err();
    assert_eq!(e.code(), ErrorCode::ParseError);
    assert_eq!(e.details().get("partial"), Some(&DetailValue::Bool(true)));
    assert_eq!(u.spawner.calls()[0].killed(), Some(KillMode::Tree));
}

#[test]
fn truncated_output_git_killed_is_a_parse_error_not_a_short_file() {
    let u = plain();
    let text = text();
    u.spawner.on(["blame"]).stdout(&text[..text.len() - 5]);
    let s = u.blame.blame(
        &repo(),
        &rev("HEAD"),
        &path("f.txt"),
        &BlameOptions::default(),
        &o(),
    );
    assert_eq!(
        err_code(smol::block_on(collect(s)).1),
        ErrorCode::ParseError
    );
}

#[test]
fn cancel_kills_git() {
    let u = plain();
    u.spawner.on(["blame"]).stdout(text()).hang();
    let mut s = u.blame.blame(
        &repo(),
        &rev("HEAD"),
        &path("f.txt"),
        &BlameOptions::default(),
        &o(),
    );
    smol::block_on(async {
        assert!(s.next().await.is_some());
        s.cancel();
        assert_eq!(err_code(s.completion().await), ErrorCode::Cancelled);
    });
    assert_eq!(u.spawner.calls()[0].killed(), Some(KillMode::Tree));
}

#[test]
fn an_abort_signal_during_the_run_is_reported_as_cancelled() {
    let u = plain();
    u.spawner.on(["blame"]).hang();
    let token = CancellationToken::new();
    let mut s = u.blame.blame(
        &repo(),
        &rev("HEAD"),
        &path("f"),
        &BlameOptions::default(),
        &CallOptions::with_cancel(token.clone()),
    );
    smol::block_on(async {
        assert!(poll_once(s.next()).await.is_none());
        token.cancel();
        assert_eq!(err_code(s.completion().await), ErrorCode::Cancelled);
    });
}

#[test]
fn breaking_out_of_the_iteration_stops_git() {
    let u = plain();
    u.spawner.on(["blame"]).stdout(text()).hang();
    let mut s = u.blame.blame(
        &repo(),
        &rev("HEAD"),
        &path("f.txt"),
        &BlameOptions::default(),
        &o(),
    );
    smol::block_on(async {
        let first = s.next().await.unwrap();
        assert_eq!(first.final_start, 1);
        let done = s.completion();
        drop(s);
        assert_eq!(err_code(done.await), ErrorCode::Cancelled);
    });
    assert_eq!(u.spawner.calls()[0].killed(), Some(KillMode::Tree));
}
