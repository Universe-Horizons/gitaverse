//! Port of `read/commit-log.test.ts`. TS rows passing ill-typed values (`'xyz' as Oid`,
//! `'-x' as Oid`, `limit: -1`, `since: 1.5`, `'-x' as Revspec`, the kind `'other'`) have no
//! Rust input: `Oid`, `Revspec`, `u32`, `i64` and `ContainingRefKind` rule them out.

use std::sync::Arc;

use gitaverse_domain::{Oid, RefName, Revspec};
use gitaverse_git_parsers::FormatSpec;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Message, MessageParam,
};
use gitaverse_ports::{
    CommitQuery, CommitRefs, CommitTextField, ContainingRefKind, KillMode, Pathspec, Pickaxe,
};

use crate::internal::format_caps;
use crate::test_support::{
    ScriptedObject, ScriptedPool, collect, dec, err_code, fake_installation, repo, unwrap,
};
use crate::test_util::{UnitEngine, UnitOpts, unit, unit_engine};

fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

const T: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

fn commit_format() -> String {
    FormatSpec::commit_full(
        &format_caps(&fake_installation("2.43.0").capabilities),
        false,
    )
    .format
}

#[derive(Default, Clone, Copy)]
struct Rec<'a> {
    body: &'a str,
    author: Option<&'a str>,
    committer: Option<&'a str>,
}

/// One full commit record (`FormatSpec::commit_full`, 13 fields).
fn record(oid: &Oid, parents: &[&Oid], subject: &str, o: Rec<'_>) -> String {
    let date = "2023-11-14T22:13:20+00:00";
    let parents: Vec<&str> = parents.iter().map(|p| p.as_str()).collect();
    format!(
        "\x1e{}\0",
        [
            oid.as_str(),
            T,
            &parents.join(" "),
            o.author.unwrap_or("Ann"),
            "ann@example.com",
            "1700000000",
            date,
            o.committer.unwrap_or("Cid"),
            "cid@example.com",
            "1700000000",
            date,
            subject,
            o.body,
        ]
        .join("\0")
    )
}

fn rec(oid: &Oid, parents: &[&Oid], subject: &str) -> String {
    record(oid, parents, subject, Rec::default())
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn strings(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| (*s).to_owned()).collect()
}

fn with_pool(pool: &Arc<ScriptedPool>) -> UnitEngine {
    unit_engine(UnitOpts {
        pool: Some(Arc::clone(pool)),
        ..UnitOpts::default()
    })
}

fn commit_err(u: &UnitEngine, id: &Oid) -> ErrorCode {
    err_code(smol::block_on(u.engine.log.commit(&repo(), id, &o())))
}

// --- commit/commits ---------------------------------------------------------------------------

#[test]
fn reads_every_id_through_one_log_stdin_in_request_order_with_duplicates() {
    let (a, b) = (oid('a'), oid('b'));
    let u = unit();
    u.spawner
        .on(["log"])
        .stdout_chunks([rec(&b, &[&a], "b"), rec(&a, &[], "a")]);
    let commits = unwrap(smol::block_on(u.engine.log.commits(
        &repo(),
        &[b.clone(), a.clone(), b.clone()],
        &o(),
    )));
    let subjects: Vec<&str> = commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["b", "a", "b"]);
    assert_eq!(
        u.args(0),
        strings(&[
            "log",
            "--no-walk=unsorted",
            "-z",
            &format!("--format={}", commit_format()),
            "--stdin",
        ])
    );
    assert_eq!(dec(&u.calls()[0].stdin()), format!("{b}\n{a}\n"));
    let first = &commits[0];
    assert_eq!(first.oid, b);
    assert_eq!(first.tree.as_str(), T);
    assert_eq!(first.parents, [a]);
    assert_eq!(first.author.name, "Ann");
    assert_eq!(first.committer.name, "Cid");
}

#[test]
fn commit_is_a_single_id_commits_no_ids_means_no_process() {
    let (b, c) = (oid('b'), oid('c'));
    let u = unit();
    u.spawner.on(["log"]).stdout(record(
        &c,
        &[&b],
        "c",
        Rec {
            body: "body text\n\nSigned-off-by: X <x@y>",
            ..Rec::default()
        },
    ));
    let commit = unwrap(smol::block_on(u.engine.log.commit(&repo(), &c, &o())));
    assert!(commit.body.contains("body text"));
    assert!(unwrap(smol::block_on(u.engine.log.commits(&repo(), &[], &o()))).is_empty());
    assert_eq!(u.calls().len(), 1);
}

#[test]
fn a_failing_log_names_the_first_missing_id_via_the_object_pool_not_found() {
    let (a, b) = (oid('a'), oid('b'));
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(a.as_str(), "commit"), &[]);
    let u = with_pool(&pool);
    u.spawner
        .on(["log"])
        .stderr(format!("fatal: bad object {b}\n"))
        .exit(128);
    let e =
        smol::block_on(u.engine.log.commits(&repo(), &[a.clone(), b.clone()], &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
    assert_eq!(
        e.message().param("oid"),
        Some(&MessageParam::Text(b.as_str().to_owned()))
    );
    assert_eq!(pool.requests(), [format!("info {a}"), format!("info {b}")]);
}

#[test]
fn a_non_commit_id_is_not_found_an_unexplained_failure_keeps_the_git_error() {
    let a = oid('a');
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(a.as_str(), "tree"), &[]);
    let u = with_pool(&pool);
    u.spawner
        .on(["log"])
        .stderr("error: object is a tree\n")
        .exit(128);
    assert_eq!(commit_err(&u, &a), ErrorCode::NotFound);
    pool.add(ScriptedObject::new(a.as_str(), "commit"), &[]);
    u.spawner
        .on(["log"])
        .stderr("fatal: something odd\n")
        .exit(128);
    assert_eq!(commit_err(&u, &a), ErrorCode::GitFailed);
}

#[test]
fn pool_failures_other_than_a_missing_object_propagate() {
    let a = oid('a');
    let pool = Arc::new(ScriptedPool::new());
    pool.fail_next(AppError::new(ErrorCode::Io, Message::new("k", "pipe")));
    let u = with_pool(&pool);
    u.spawner
        .on(["log"])
        .stderr(format!("fatal: bad object {a}\n"))
        .exit(128);
    assert_eq!(commit_err(&u, &a), ErrorCode::Io);
}

#[test]
fn a_log_that_omits_a_requested_id_is_not_found_garbage_output_is_parse_error() {
    let (a, b) = (oid('a'), oid('b'));
    let pool = Arc::new(ScriptedPool::new());
    pool.add(ScriptedObject::new(a.as_str(), "commit"), &[]);
    let u = with_pool(&pool);
    u.spawner.on(["log"]).stdout(rec(&a, &[], "a"));
    let both = [a.clone(), b.clone()];
    assert_eq!(
        err_code(smol::block_on(u.engine.log.commits(&repo(), &both, &o()))),
        ErrorCode::NotFound
    );
    u.spawner.on(["log"]).stdout(rec(&a, &[], "a"));
    pool.add(ScriptedObject::new(b.as_str(), "commit"), &[]);
    assert_eq!(
        err_code(smol::block_on(u.engine.log.commits(&repo(), &both, &o()))),
        ErrorCode::ParseError
    );
    u.spawner.on(["log"]).stdout("not a record");
    assert_eq!(commit_err(&u, &a), ErrorCode::ParseError);
}

// --- search -----------------------------------------------------------------------------------

/// The argv (without the global prefix) of a search over `stdout`.
fn search(q: &CommitQuery, stdout: Vec<String>) -> Vec<String> {
    let u = unit();
    u.spawner.on(["log"]).stdout_chunks(stdout);
    let _ = smol::block_on(collect(u.engine.log.search(&repo(), q, &o())));
    u.args(0)
}

fn base() -> Vec<String> {
    strings(&[
        "log",
        "-z",
        &format!("--format={}", commit_format()),
        "--date-order",
        "--extended-regexp",
    ])
}

fn with_base(rest: &[&str]) -> Vec<String> {
    let mut v = base();
    v.extend(strings(rest));
    v
}

#[test]
fn defaults_to_head_with_nothing_else() {
    assert_eq!(
        search(&CommitQuery::default(), Vec::new()),
        with_base(&["--end-of-options", "HEAD", "--"])
    );
}

#[test]
fn maps_message_text_escaped_authors_pickaxe_dates_and_paging_to_git() {
    let q = CommitQuery {
        text: Some("fix (a.b)*".to_owned()),
        authors: vec!["^Ann".to_owned(), "Bob".to_owned()],
        pickaxe: Some(Pickaxe {
            text: "needle".to_owned(),
            regex: false,
        }),
        since: Some(10),
        until: Some(20),
        limit: Some(5),
        skip: Some(2),
        refs: Some(CommitRefs::Revs(vec![rev("main"), rev("topic")])),
        paths: vec![Pathspec::new("src/x.ts")],
        ..CommitQuery::default()
    };
    assert_eq!(
        search(&q, Vec::new()),
        with_base(&[
            "--grep=fix \\(a\\.b\\)\\*",
            "--author=^Ann",
            "--author=Bob",
            "-S",
            "needle",
            "--since=@10",
            "--until=@20",
            "--max-count=5",
            "--skip=2",
            "--end-of-options",
            "main",
            "topic",
            "--",
            "src/x.ts",
        ])
    );
}

#[test]
fn a_regex_grep_is_passed_as_is_g_for_a_regex_pickaxe_all_excludes_internal_refs() {
    let q = CommitQuery {
        text: Some("fix.*bug".to_owned()),
        grep_regex: true,
        pickaxe: Some(Pickaxe {
            text: "a+b".to_owned(),
            regex: true,
        }),
        refs: Some(CommitRefs::All),
        ..CommitQuery::default()
    };
    assert_eq!(
        search(&q, Vec::new()),
        with_base(&[
            "--grep=fix.*bug",
            "-G",
            "a+b",
            "--exclude=refs/gitaverse/*",
            "--exclude=refs/notes/*",
            "--exclude=refs/prefetch/*",
            "--all",
            "--",
        ])
    );
}

#[test]
fn author_committer_text_and_id_prefixes_filter_client_side_with_limit_skip_applied_here() {
    let (a, b, c) = (oid('a'), oid('b'), oid('c'));
    let records = || {
        vec![
            record(
                &c,
                &[&b],
                "c",
                Rec {
                    author: Some("Bob"),
                    ..Rec::default()
                },
            ),
            record(
                &b,
                &[&a],
                "b",
                Rec {
                    author: Some("Ann"),
                    ..Rec::default()
                },
            ),
            record(
                &a,
                &[],
                "a",
                Rec {
                    author: Some("Ann"),
                    committer: Some("Bob"),
                    ..Rec::default()
                },
            ),
        ]
    };
    let q = CommitQuery {
        text: Some("Bob".to_owned()),
        text_in: Some(vec![CommitTextField::Author, CommitTextField::Committer]),
        limit: Some(1),
        skip: Some(1),
        ..CommitQuery::default()
    };
    assert_eq!(
        search(&q, records()),
        with_base(&["--end-of-options", "HEAD", "--"])
    );

    let u = unit();
    u.spawner.on(["log"]).stdout_chunks(records());
    let (hits, _) = smol::block_on(collect(u.engine.log.search(&repo(), &q, &o())));
    let subjects: Vec<&str> = hits.iter().map(|h| h.subject.as_str()).collect();
    assert_eq!(subjects, ["a"]);

    let u = unit();
    u.spawner
        .on(["log"])
        .stdout_chunks([rec(&c, &[&b], "c"), rec(&b, &[&a], "b")]);
    let prefixed = CommitQuery {
        sha_prefix: Some("BBB".to_owned()),
        ..CommitQuery::default()
    };
    let (hits, _) = smol::block_on(collect(u.engine.log.search(&repo(), &prefixed, &o())));
    let oids: Vec<&Oid> = hits.iter().map(|h| &h.oid).collect();
    assert_eq!(oids, [&b]);
}

#[test]
fn stops_git_once_the_client_side_limit_is_reached() {
    let (a, b, c) = (oid('a'), oid('b'), oid('c'));
    let u = unit();
    u.spawner
        .on(["log"])
        .stdout_chunks([rec(&c, &[&b], "c"), rec(&b, &[&a], "b")])
        .hang();
    let q = CommitQuery {
        sha_prefix: Some("c".to_owned()),
        limit: Some(1),
        ..CommitQuery::default()
    };
    let (hits, done) = smol::block_on(collect(u.engine.log.search(&repo(), &q, &o())));
    let oids: Vec<&Oid> = hits.iter().map(|h| &h.oid).collect();
    assert_eq!(oids, [&c]);
    let summary = unwrap(done);
    assert_eq!((summary.count, summary.partial), (1, false));
    assert_eq!(u.calls()[0].killed(), Some(KillMode::Tree));
}

#[test]
fn validates_queries_before_spawning() {
    let u = unit();
    let queries = [
        CommitQuery {
            sha_prefix: Some("g".to_owned()),
            ..CommitQuery::default()
        },
        CommitQuery {
            text: Some("[".to_owned()),
            grep_regex: true,
            ..CommitQuery::default()
        },
        CommitQuery {
            pickaxe: Some(Pickaxe {
                text: "(".to_owned(),
                regex: true,
            }),
            ..CommitQuery::default()
        },
        CommitQuery {
            authors: vec!["(".to_owned()],
            ..CommitQuery::default()
        },
        CommitQuery {
            text: Some("(".to_owned()),
            text_in: Some(vec![CommitTextField::Author]),
            grep_regex: true,
            ..CommitQuery::default()
        },
    ];
    for q in &queries {
        let (_, done) = smol::block_on(collect(u.engine.log.search(&repo(), q, &o())));
        assert_eq!(err_code(done), ErrorCode::InvalidArgument, "{q:?}");
    }
    assert!(u.calls().is_empty());
}

#[test]
fn an_unborn_default_head_is_an_empty_result_an_explicit_unknown_ref_is_not() {
    let u = unit();
    let unknown =
        "fatal: ambiguous argument 'HEAD': unknown revision or path not in the working tree.\n";
    u.spawner.on(["log"]).stderr(unknown).exit(128).times(2);
    let (items, done) = smol::block_on(collect(u.engine.log.search(
        &repo(),
        &CommitQuery::default(),
        &o(),
    )));
    assert!(items.is_empty());
    assert_eq!(unwrap(done).count, 0);
    let explicit = CommitQuery {
        refs: Some(CommitRefs::Revs(vec![rev("HEAD")])),
        ..CommitQuery::default()
    };
    let (_, done) = smol::block_on(collect(u.engine.log.search(&repo(), &explicit, &o())));
    assert_eq!(err_code(done), ErrorCode::UnknownRevision);
}

// --- revParse, mergeBase, isAncestor, containingRefs ------------------------------------------

#[test]
fn rev_parse_peels_to_a_commit_exit_1_is_unknown_revision() {
    let c = oid('c');
    let u = unit();
    u.spawner.on(["rev-parse"]).stdout(format!("{c}\n"));
    let log = &u.engine.log;
    assert_eq!(
        unwrap(smol::block_on(log.rev_parse(&repo(), &rev("v1.0"), &o()))),
        c
    );
    assert_eq!(
        u.args(0),
        [
            "rev-parse",
            "--verify",
            "-q",
            "--end-of-options",
            "v1.0^{commit}"
        ]
    );
    u.spawner.on(["rev-parse"]).exit(1);
    assert_eq!(
        err_code(smol::block_on(log.rev_parse(&repo(), &rev("nope"), &o()))),
        ErrorCode::UnknownRevision
    );
    u.spawner.on(["rev-parse"]).stdout("garbage\n");
    assert_eq!(
        err_code(smol::block_on(log.rev_parse(&repo(), &rev("x"), &o()))),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        Revspec::parse("-x").unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn merge_base_an_id_or_none_for_exit_1_is_ancestor_exit_0_1() {
    let a = oid('a');
    let u = unit();
    let log = &u.engine.log;
    u.spawner
        .on(["merge-base", "--end-of-options"])
        .stdout(format!("{a}\n"));
    assert_eq!(
        unwrap(smol::block_on(log.merge_base(
            &repo(),
            &rev("a"),
            &rev("b"),
            &o()
        ))),
        Some(a)
    );
    assert_eq!(
        u.args(0),
        ["merge-base", "--end-of-options", "a^{commit}", "b^{commit}"]
    );
    u.spawner.on(["merge-base", "--end-of-options"]).exit(1);
    assert_eq!(
        unwrap(smol::block_on(log.merge_base(
            &repo(),
            &rev("a"),
            &rev("b"),
            &o()
        ))),
        None
    );
    u.spawner.on(["merge-base", "--is-ancestor"]).exit(0);
    u.spawner.on(["merge-base", "--is-ancestor"]).exit(1);
    assert!(unwrap(smol::block_on(log.is_ancestor(
        &repo(),
        &rev("a"),
        &rev("b"),
        &o()
    ))));
    assert!(!unwrap(smol::block_on(log.is_ancestor(
        &repo(),
        &rev("a"),
        &rev("b"),
        &o()
    ))));
    u.spawner
        .on(["merge-base"])
        .stderr("fatal: Not a valid object name nope\n")
        .exit(128);
    assert_eq!(
        err_code(smol::block_on(log.is_ancestor(
            &repo(),
            &rev("nope"),
            &rev("b"),
            &o()
        ))),
        ErrorCode::UnknownRevision
    );
}

#[test]
fn containing_refs_for_each_ref_contains_per_kind_skipping_symrefs_and_internal_refs() {
    let a = oid('a');
    let u = unit();
    u.spawner.on(["for-each-ref"]).stdout(
        "refs/remotes/origin/HEAD\0refs/remotes/origin/main\nrefs/remotes/origin/main\0\nrefs/gitaverse/x\0\n",
    );
    let refs = unwrap(smol::block_on(u.engine.log.containing_refs(
        &repo(),
        &a,
        ContainingRefKind::Remote,
        &o(),
    )));
    assert_eq!(refs, [RefName::parse("refs/remotes/origin/main").unwrap()]);
    assert_eq!(
        u.args(0),
        strings(&[
            "for-each-ref",
            "--format=%(refname)%00%(symref)",
            &format!("--contains={a}"),
            "--end-of-options",
            "refs/remotes/",
        ])
    );
    u.spawner.on(["for-each-ref"]).stdout("");
    unwrap(smol::block_on(u.engine.log.containing_refs(
        &repo(),
        &a,
        ContainingRefKind::Tag,
        &o(),
    )));
    assert_eq!(u.args(1).last().map(String::as_str), Some("refs/tags/"));
}

#[test]
fn unreferenced_commits_are_counted_without_the_branch_that_goes() {
    let a = oid('a');
    let u = unit();
    u.spawner.on(["rev-list"]).stdout("3\n").times(2);
    let count = |without: Option<&RefName>| {
        unwrap(smol::block_on(u.engine.log.count_unreferenced(
            &repo(),
            &a,
            without,
            &o(),
        )))
    };
    assert_eq!(count(None), 3);
    assert_eq!(count(Some(&RefName::parse("refs/heads/x").unwrap())), 3);
    let line = |exclude: &[&str]| {
        let mut args = vec!["rev-list", "--count", "--not"];
        args.extend(exclude);
        args.extend(["--glob=refs/heads/*", "--remotes", "--tags", "--not"]);
        args.extend(["--end-of-options", a.as_str()]);
        strings(&args)
    };
    assert_eq!(u.args(0), line(&[]));
    assert_eq!(u.args(1), line(&["--exclude=refs/heads/x"]));
    u.spawner.on(["rev-list"]).stdout("odd\n");
    assert_eq!(
        err_code(smol::block_on(u.engine.log.count_unreferenced(
            &repo(),
            &a,
            None,
            &o()
        ))),
        ErrorCode::Internal
    );
}

#[test]
fn aborted_signals_are_cancelled_before_spawning() {
    let u = unit();
    let token = CancellationToken::new();
    token.cancel();
    let c = CallOptions::with_cancel(token);
    assert_eq!(
        err_code(smol::block_on(u.engine.log.rev_parse(
            &repo(),
            &rev("HEAD"),
            &c
        ))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(u.engine.log.commit(&repo(), &oid('a'), &c))),
        ErrorCode::Cancelled
    );
    assert!(u.calls().is_empty());
}
