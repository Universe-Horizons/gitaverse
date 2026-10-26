//! Port of `blame/cache.test.ts`.

use std::collections::HashSet;
use std::sync::Arc;

use futures_lite::StreamExt;
use futures_lite::future::poll_once;
use gitaverse_domain::{RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_read::test_support::{FakeRepoOptions, collect, err_code, fake_repo, repo};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{BlameHunk, BlameOptions, BlamePort, KillMode};

use crate::cache::{BlameCache, estimate_hunks_bytes};
use crate::test_util::{UnitBlame, hunk, porcelain, unit_blame};

fn a() -> String {
    "a".repeat(40)
}
fn b() -> String {
    "b".repeat(40)
}
fn c() -> String {
    "c".repeat(40)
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

fn other_repo() -> RepositoryInfo {
    fake_repo(FakeRepoOptions {
        id: "other",
        ..FakeRepoOptions::default()
    })
}

fn ws() -> BlameOptions {
    BlameOptions {
        ignore_whitespace: true,
        ..BlameOptions::default()
    }
}

fn one(lines: &[&str]) -> Arc<[BlameHunk]> {
    vec![hunk(&a(), 1, lines)].into()
}

// --- BlameCache -------------------------------------------------------------------------------

#[test]
fn keys_distinguish_repository_commit_path_and_every_option() {
    let r = repo();
    let key = |oid: &str, p: &str, o: BlameOptions| BlameCache::key(&r, oid, &path(p), &o);
    let d = BlameOptions::default();
    let keys: HashSet<String> = [
        key(&a(), "f", d),
        key(&b(), "f", d),
        key(&a(), "g", d),
        key(&a(), "f", ws()),
        key(&a(), "f", BlameOptions { moves: true, ..d }),
        key(&a(), "f", BlameOptions { copies: true, ..d }),
        BlameCache::key(&other_repo(), &a(), &path("f"), &d),
    ]
    .into_iter()
    .collect();
    assert_eq!(keys.len(), 7);
    // TS `{ moves: false }` and `{}` are the same `BlameOptions` in Rust.
    assert_eq!(
        key(&a(), "f", BlameOptions { moves: false, ..d }),
        key(&a(), "f", d)
    );
}

#[test]
fn stores_and_returns_hunks_refreshing_recency() {
    let c = BlameCache::new(1_000_000);
    let hs = one(&["x"]);
    assert!(c.set("k", "r", Arc::clone(&hs)));
    assert!(Arc::ptr_eq(&c.get("k").unwrap(), &hs));
    assert!(c.get("missing").is_none());
    assert_eq!(c.len(), 1);
    assert_eq!(c.bytes(), estimate_hunks_bytes(&hs));
}

#[test]
fn evicts_least_recently_used_entries_when_over_capacity() {
    let one = one(&[&"x".repeat(100)]);
    let size = estimate_hunks_bytes(&one);
    let c = BlameCache::new(size * 2 + 10);
    c.set("a", "r", Arc::clone(&one));
    c.set("b", "r", Arc::clone(&one));
    c.get("a");
    c.set("c", "r", Arc::clone(&one));
    assert!(c.get("b").is_none());
    assert!(Arc::ptr_eq(&c.get("a").unwrap(), &one));
    assert!(Arc::ptr_eq(&c.get("c").unwrap(), &one));
    assert!(c.bytes() <= size * 2 + 10);
}

#[test]
fn does_not_store_a_result_larger_than_the_capacity_and_drops_the_old_entry() {
    let c = BlameCache::new(100);
    assert!(!c.set("k", "r", one(&["x"])));
    assert_eq!(c.len(), 0);
    let big = BlameCache::new(estimate_hunks_bytes(&one(&["x"])));
    big.set("k", "r", one(&["x"]));
    assert!(!big.set("k", "r", one(&[&"y".repeat(10_000)])));
    assert!(big.get("k").is_none());
    assert_eq!(big.bytes(), 0);
}

#[test]
fn replaces_an_entry_under_the_same_key_without_double_counting() {
    let c = BlameCache::new(1_000_000);
    c.set("k", "r", one(&["x"]));
    let bytes = c.bytes();
    c.set("k", "r", one(&["x"]));
    assert_eq!(c.bytes(), bytes);
    assert_eq!(c.len(), 1);
}

#[test]
fn invalidate_repo_and_clear() {
    let c = BlameCache::new(1_000_000);
    c.set("a", "r1", one(&["x"]));
    c.set("b", "r2", one(&["x"]));
    c.invalidate_repo("r1");
    assert!(c.get("a").is_none());
    assert!(c.get("b").is_some());
    c.clear();
    assert_eq!((c.len(), c.bytes()), (0, 0));
    assert!(c.is_empty());
}

/// TS rows `0` and `-5`; a negative capacity cannot be a `usize`.
#[test]
fn a_zero_capacity_stores_nothing() {
    let c = BlameCache::new(0);
    assert!(!c.set("k", "r", one(&["x"])));
}

#[test]
fn estimates_grow_with_content() {
    assert!(
        estimate_hunks_bytes(&one(&[&"x".repeat(1000)]))
            > estimate_hunks_bytes(&one(&["x"])) + 1500
    );
    assert_eq!(estimate_hunks_bytes(&[]), 0);
}

// --- CachingBlamePort -------------------------------------------------------------------------

fn blame_at(
    u: &UnitBlame,
    r: &str,
    p: &str,
    o: BlameOptions,
    info: &RepositoryInfo,
) -> Vec<BlameHunk> {
    let s = u
        .blame
        .blame(info, &rev(r), &path(p), &o, &CallOptions::default());
    smol::block_on(collect(s)).0
}

fn blame(u: &UnitBlame, r: &str) -> Vec<BlameHunk> {
    blame_at(u, r, "f.txt", BlameOptions::default(), &repo())
}

fn completion_of(u: &UnitBlame, r: &str) -> ErrorCode {
    let s = u.blame.blame(
        &repo(),
        &rev(r),
        &path("f.txt"),
        &BlameOptions::default(),
        &CallOptions::default(),
    );
    err_code(smol::block_on(collect(s)).1)
}

#[test]
fn resolves_the_revision_then_serves_the_second_call_from_the_cache() {
    let u = unit_blame(None);
    u.spawner
        .on(["rev-parse"])
        .stdout(format!("{}\n", c()))
        .persist();
    u.spawner.on(["blame"]).stdout(text());
    let first = blame(&u, "HEAD");
    let second = blame(&u, "HEAD");
    assert_eq!(second, first);
    assert_eq!(
        u.all_args(),
        [
            vec!["rev-parse", "--verify", "--end-of-options", "HEAD^{commit}"],
            vec!["blame", "--porcelain", c().as_str(), "--", "f.txt"],
            vec!["rev-parse", "--verify", "--end-of-options", "HEAD^{commit}"],
        ]
    );
    assert_eq!(u.blame.cache().len(), 1);
    u.spawner.verify_all_consumed();
}

#[test]
fn a_moving_ref_is_never_stale_a_new_commit_id_means_a_new_blame() {
    let u = unit_blame(None);
    u.spawner.on(["rev-parse"]).stdout(format!("{}\n", a()));
    u.spawner.on(["rev-parse"]).stdout(format!("{}\n", b()));
    u.spawner
        .on(["blame"])
        .stdout(porcelain(&[hunk(&a(), 1, &["old"])]));
    u.spawner
        .on(["blame"])
        .stdout(porcelain(&[hunk(&b(), 1, &["new"])]));
    assert_eq!(blame(&u, "HEAD")[0].lines, ["old"]);
    assert_eq!(blame(&u, "HEAD")[0].lines, ["new"]);
    assert_eq!(u.blame.cache().len(), 2);
}

#[test]
fn a_full_object_id_skips_the_resolution() {
    let u = unit_blame(None);
    u.spawner.on(["blame"]).stdout(text());
    blame(&u, &a());
    blame(&u, &a());
    assert_eq!(
        u.all_args(),
        [vec!["blame", "--porcelain", a().as_str(), "--", "f.txt"]]
    );
    let s = "d".repeat(64);
    u.spawner
        .on(["blame"])
        .stdout(porcelain(&[hunk(&s, 1, &["q"])]));
    blame(&u, &s);
    blame(&u, &s);
    assert_eq!(u.spawner.calls().len(), 2);
}

#[test]
fn options_paths_and_repositories_are_separate_cache_entries() {
    let u = unit_blame(None);
    u.spawner.on(["blame"]).stdout(text()).persist();
    let d = BlameOptions::default();
    blame_at(&u, &a(), "f.txt", d, &repo());
    blame_at(&u, &a(), "f.txt", ws(), &repo());
    blame_at(&u, &a(), "g.txt", d, &repo());
    blame_at(&u, &a(), "f.txt", d, &other_repo());
    assert_eq!(u.spawner.calls().len(), 4);
    // TS `{ ignoreWhitespace: false }` is the default options value.
    blame_at(
        &u,
        &a(),
        "f.txt",
        BlameOptions {
            ignore_whitespace: false,
            ..d
        },
        &repo(),
    );
    assert_eq!(u.spawner.calls().len(), 4);
}

#[test]
fn does_not_cache_failures_parse_errors_or_cancelled_runs() {
    let u = unit_blame(None);
    u.spawner
        .on(["blame"])
        .stderr("fatal: no such path 'f.txt' in HEAD\n")
        .exit(128);
    u.spawner
        .on(["blame"])
        .stdout(format!("{}garbage\n", text()));
    u.spawner.on(["blame"]).stdout(text());
    assert_eq!(completion_of(&u, &a()), ErrorCode::NotFound);
    assert_eq!(completion_of(&u, &a()), ErrorCode::ParseError);
    assert_eq!(u.blame.cache().len(), 0);
    assert_eq!(blame(&u, &a()).len(), 2);
    assert_eq!(u.blame.cache().len(), 1);
}

#[test]
fn a_cancelled_run_is_not_cached_and_kills_git() {
    let u = unit_blame(None);
    u.spawner.on(["blame"]).stdout(text()).hang();
    let mut s = u.blame.blame(
        &repo(),
        &rev(&a()),
        &path("f.txt"),
        &BlameOptions::default(),
        &CallOptions::default(),
    );
    smol::block_on(async {
        assert!(s.next().await.is_some());
        s.cancel();
        assert_eq!(err_code(s.completion().await), ErrorCode::Cancelled);
    });
    assert_eq!(u.blame.cache().len(), 0);
    assert_eq!(u.spawner.calls()[0].killed(), Some(KillMode::Tree));
}

#[test]
fn an_abort_signal_before_resolution_cancels_without_spawning_blame() {
    let u = unit_blame(None);
    u.spawner
        .on(["rev-parse"])
        .stdout(format!("{}\n", a()))
        .hang();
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
        while s.next().await.is_some() {}
        assert_eq!(err_code(s.completion().await), ErrorCode::Cancelled);
    });
    assert!(!u.all_args().iter().any(|a| a[0] == "blame"));
}

#[test]
fn cancelling_while_replaying_a_cached_result_reports_cancelled() {
    let u = unit_blame(None);
    u.spawner.on(["blame"]).stdout(text());
    blame(&u, &a());
    let mut s = u.blame.blame(
        &repo(),
        &rev(&a()),
        &path("f.txt"),
        &BlameOptions::default(),
        &CallOptions::default(),
    );
    smol::block_on(async {
        assert!(s.next().await.is_some());
        s.cancel();
        assert_eq!(err_code(s.completion().await), ErrorCode::Cancelled);
    });
    assert_eq!(u.spawner.calls().len(), 1);
}

#[test]
fn propagates_resolution_failures_and_unexpected_rev_parse_output() {
    let u = unit_blame(None);
    u.spawner
        .on(["rev-parse"])
        .stderr("fatal: Needed a single revision\n")
        .exit(128);
    assert_eq!(completion_of(&u, "nope"), ErrorCode::UnknownRevision);
    let u2 = unit_blame(None);
    u2.spawner.on(["rev-parse"]).stdout("not an id\n");
    assert_eq!(completion_of(&u2, "HEAD"), ErrorCode::ParseError);
    assert!(!u2.all_args().iter().any(|a| a[0] == "blame"));
}

/// TS passes `'--x' as never`; `Revspec` refuses it before any port call.
#[test]
fn rejects_revisions_that_cannot_be_peeled_safely() {
    let u = unit_blame(None);
    assert_eq!(err_code(Revspec::parse("--x")), ErrorCode::InvalidArgument);
    assert!(u.spawner.calls().is_empty());
}

#[test]
fn results_larger_than_the_cache_are_streamed_but_not_stored() {
    let u = unit_blame(Some(200));
    u.spawner.on(["blame"]).stdout(text()).persist();
    assert_eq!(blame(&u, &a()).len(), 2);
    assert_eq!(blame(&u, &a()).len(), 2);
    assert_eq!(u.spawner.calls().len(), 2);
    assert_eq!(u.blame.cache().len(), 0);
}

#[test]
fn streams_hunks_before_git_finishes_cache_fill_happens_on_completion_only() {
    let u = unit_blame(None);
    u.spawner.on(["blame"]).stdout(text());
    let mut s = u.blame.blame(
        &repo(),
        &rev(&a()),
        &path("f.txt"),
        &BlameOptions::default(),
        &CallOptions::default(),
    );
    smol::block_on(async {
        assert!(s.next().await.is_some());
        while s.next().await.is_some() {}
    });
    assert_eq!(u.blame.cache().len(), 1);
}
