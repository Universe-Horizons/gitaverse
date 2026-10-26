//! Port of `read/refs.test.ts`. The TS rows with an unknown field (`'bogus' as never`) or an
//! unparsable name (`'-x' as RefName`) have no Rust input: `RefEnrichField` is an enum and
//! `RefName::parse` refuses `-x` (asserted instead).

use gitaverse_domain::RefName;
use gitaverse_git_parsers::{FormatSpec, RefEnrichName};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{RefEnrichField, RefListOptions};
use gitaverse_testing::process::ArgvToken;
use serde_json::json;

use crate::engine::CapabilitiesOverride;
use crate::internal::format_caps;
use crate::test_support::{FakeRepoOptions, err_code, fake_installation, fake_repo, repo, unwrap};
use crate::test_util::{UnitEngine, UnitOpts, settle, unit, unit_engine};

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const T: &str = "7777777777777777777777777777777777777777";

#[derive(Default, Clone)]
struct RecordInit<'a> {
    name: &'a str,
    oid: Option<&'a str>,
    object_type: Option<&'a str>,
    peeled: Option<&'a str>,
    head: bool,
    upstream: Option<&'a str>,
    remote: Option<&'a str>,
    track: Option<&'a str>,
    worktree: Option<&'a str>,
    annotation: Option<[&'a str; 5]>,
    ahead_behind: Option<&'a str>,
}

fn named(name: &str) -> RecordInit<'_> {
    RecordInit {
        name,
        ..RecordInit::default()
    }
}

/// One `for-each-ref` record for the given enrichment.
fn record(r: &RecordInit<'_>, annotation: bool, ahead_behind: bool) -> String {
    let mut values: Vec<&str> = vec![
        r.name,
        r.oid.unwrap_or(A),
        r.object_type.unwrap_or("commit"),
        r.peeled.unwrap_or(""),
        if r.head { "*" } else { " " },
        r.upstream.unwrap_or(""),
        r.remote.unwrap_or(""),
        r.track.unwrap_or(""),
        r.worktree.unwrap_or(""),
    ];
    if annotation {
        values.extend(r.annotation.unwrap_or([""; 5]));
    }
    if ahead_behind {
        values.push(r.ahead_behind.unwrap_or(""));
    }
    format!("{}\0\x1e\n", values.join("\0"))
}

fn plain(r: &RecordInit<'_>) -> String {
    record(r, false, false)
}

fn ref_format(enrich: &[RefEnrichName]) -> String {
    FormatSpec::for_each_ref(
        &format_caps(&fake_installation("2.43.0").capabilities),
        enrich,
    )
    .format
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn names(xs: &[&str]) -> Vec<RefName> {
    xs.iter().map(|n| RefName::parse(n).unwrap()).collect()
}

fn json<T: serde::Serialize>(x: &T) -> serde_json::Value {
    serde_json::to_value(x).unwrap()
}

fn list(u: &UnitEngine, patterns: &[&str]) -> gitaverse_kernel::Result<Vec<gitaverse_domain::Ref>> {
    let opts = RefListOptions {
        patterns: patterns.iter().map(|p| (*p).to_owned()).collect(),
    };
    smol::block_on(u.engine.refs.list(&repo(), &opts, &o()))
}

/// `[name, aheadBehindHead]` pairs as JSON.
fn ahead_behind_pairs(refs: &[gitaverse_domain::Ref]) -> serde_json::Value {
    json(
        &refs
            .iter()
            .map(|r| (r.name.as_str().to_owned(), json(&r.ahead_behind_head)))
            .collect::<Vec<_>>(),
    )
}

// --- list -------------------------------------------------------------------------------------

#[test]
fn one_for_each_ref_with_the_base_atoms_patterns_after_end_of_options() {
    let u = unit();
    u.spawner.on(["for-each-ref"]).stdout_chunks([
        plain(&RecordInit {
            head: true,
            upstream: Some("refs/remotes/origin/main"),
            remote: Some("origin"),
            track: Some("ahead 1, behind 2"),
            worktree: Some("/repo"),
            ..named("refs/heads/main")
        }),
        plain(&RecordInit {
            oid: Some(T),
            object_type: Some("tag"),
            peeled: Some(A),
            ..named("refs/tags/v1")
        }),
    ]);
    let refs = unwrap(list(&u, &["refs/heads/", "refs/tags/"]));
    assert_eq!(
        u.args(0),
        [
            "for-each-ref".to_owned(),
            format!("--format={}", ref_format(&[])),
            "--end-of-options".to_owned(),
            "refs/heads/".to_owned(),
            "refs/tags/".to_owned(),
        ]
    );
    assert_eq!(
        json(&refs),
        json!([
            {
                "name": "refs/heads/main",
                "oid": A,
                "objectType": "commit",
                "isHead": true,
                "upstream": "refs/remotes/origin/main",
                "upstreamRemote": "origin",
                "track": { "ahead": 1, "behind": 2 },
                "worktreePath": "/repo",
            },
            { "name": "refs/tags/v1", "oid": T, "objectType": "tag", "isHead": false, "peeled": A },
        ])
    );
}

#[test]
fn never_returns_refs_gitaverse() {
    let u = unit();
    u.spawner.on(["for-each-ref"]).stdout_chunks([
        plain(&named("refs/gitaverse/undo")),
        plain(&named("refs/gitaverse/undo/1")),
        plain(&named("refs/heads/main")),
    ]);
    let refs = unwrap(list(&u, &[]));
    let listed: Vec<&str> = refs.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(listed, ["refs/heads/main"]);
    assert_eq!(
        u.args(0),
        [
            "for-each-ref".to_owned(),
            format!("--format={}", ref_format(&[]))
        ]
    );
}

#[test]
fn patterns_starting_with_dash_or_holding_control_characters_are_refused_before_spawning() {
    let u = unit();
    for p in ["--contains=HEAD", "refs/\theads", "refs/\nx", ""] {
        assert_eq!(
            err_code(list(&u, &[p])),
            ErrorCode::InvalidArgument,
            "{p:?}"
        );
    }
    assert!(u.calls().is_empty());
}

#[test]
fn git_failures_are_classified_and_malformed_output_is_parse_error() {
    let u = unit();
    u.spawner
        .on(["for-each-ref"])
        .stderr("fatal: not a git repository (or any of the parent directories): .git\n")
        .exit(128);
    assert_eq!(err_code(list(&u, &[])), ErrorCode::NotARepository);
    u.spawner
        .on(["for-each-ref"])
        .stdout("refs/heads/x\0only two\0\x1e\n");
    assert_eq!(err_code(list(&u, &[])), ErrorCode::ParseError);
}

// --- enrich -----------------------------------------------------------------------------------

#[test]
fn with_ahead_behind_head_git_2_41_one_for_each_ref_input_order_missing_omitted() {
    let u = unit_engine(UnitOpts {
        version: Some("2.43.0"),
        ..UnitOpts::default()
    });
    u.spawner.on(["rev-parse"]).stdout(format!("{A}\n"));
    u.spawner.on(["for-each-ref"]).stdout_chunks([
        record(
            &RecordInit {
                ahead_behind: Some("0 1"),
                ..named("refs/heads/feature")
            },
            false,
            true,
        ),
        record(
            &RecordInit {
                head: true,
                ahead_behind: Some("0 0"),
                ..named("refs/heads/main")
            },
            false,
            true,
        ),
    ]);
    let refs = unwrap(smol::block_on(u.engine.refs.enrich(
        &repo(),
        &names(&["refs/heads/main", "refs/heads/gone", "refs/heads/feature"]),
        &[RefEnrichField::AheadBehindHead],
        &o(),
    )));
    assert_eq!(
        ahead_behind_pairs(&refs),
        json!([
            ["refs/heads/main", { "ahead": 0, "behind": 0 }],
            ["refs/heads/feature", { "ahead": 0, "behind": 1 }],
        ])
    );
    assert_eq!(
        u.args(0),
        [
            "rev-parse",
            "--verify",
            "-q",
            "--end-of-options",
            "HEAD^{commit}"
        ]
    );
    assert_eq!(
        u.args(1),
        [
            "for-each-ref".to_owned(),
            format!("--format={}", ref_format(&[RefEnrichName::AheadBehindHead])),
            "--end-of-options".to_owned(),
            "refs/heads/main".to_owned(),
            "refs/heads/gone".to_owned(),
            "refs/heads/feature".to_owned(),
        ]
    );
    assert_eq!(u.calls().len(), 2);
}

#[test]
fn without_the_format_git_2_39_or_forced_off_lazy_rev_list_counts_at_background_priority() {
    let variants = [
        UnitOpts {
            version: Some("2.39.0"),
            ..UnitOpts::default()
        },
        UnitOpts {
            capabilities_override: CapabilitiesOverride {
                ahead_behind_format: Some(false),
                ..CapabilitiesOverride::default()
            },
            ..UnitOpts::default()
        },
    ];
    for opts in variants {
        let u = unit_engine(opts);
        assert!(!u.engine.capabilities.ahead_behind_format);
        u.spawner.on(["rev-parse"]).stdout(format!("{A}\n"));
        u.spawner.on(["for-each-ref"]).stdout_chunks([
            plain(&named("refs/heads/a")),
            plain(&RecordInit {
                oid: Some(B),
                ..named("refs/heads/b")
            }),
            plain(&RecordInit {
                oid: Some(T),
                object_type: Some("tree"),
                ..named("refs/tags/tree")
            }),
        ]);
        let count = |name: &str| -> Vec<ArgvToken> {
            [
                "rev-list".to_owned(),
                "--left-right".to_owned(),
                "--count".to_owned(),
                "--end-of-options".to_owned(),
                format!("{name}^{{commit}}...HEAD"),
            ]
            .into_iter()
            .map(ArgvToken::from)
            .collect()
        };
        u.spawner.on(count("refs/heads/a")).stdout("3\t4\n");
        u.spawner.on(count("refs/heads/b")).stdout("0\t0\n");
        u.spawner
            .on(count("refs/tags/tree"))
            .stderr("fatal: bad revision 'refs/tags/tree^{commit}...HEAD'\n")
            .exit(128);
        let refs = unwrap(smol::block_on(u.engine.refs.enrich(
            &repo(),
            &names(&["refs/heads/b", "refs/heads/a", "refs/tags/tree"]),
            &[RefEnrichField::AheadBehindHead],
            &o(),
        )));
        assert_eq!(
            ahead_behind_pairs(&refs),
            json!([
                ["refs/heads/b", { "ahead": 0, "behind": 0 }],
                ["refs/heads/a", { "ahead": 3, "behind": 4 }],
                ["refs/tags/tree", null],
            ])
        );
        assert_eq!(u.args(1)[1], format!("--format={}", ref_format(&[])));
        u.spawner.verify_all_consumed();
        smol::block_on(u.engine.dispose());
    }
}

#[test]
fn the_fallback_runs_at_most_4_counts_at_once_and_propagates_cancellation() {
    let u = unit_engine(UnitOpts {
        version: Some("2.40.0"),
        ..UnitOpts::default()
    });
    u.spawner.on(["rev-parse"]).stdout(format!("{A}\n"));
    let all: Vec<String> = (0..6).map(|i| format!("refs/heads/b{i}")).collect();
    u.spawner
        .on(["for-each-ref"])
        .stdout_chunks(all.iter().map(|n| plain(&named(n))));
    u.spawner.on(["rev-list"]).stdout("1\t1\n").hang().persist();
    let token = CancellationToken::new();
    let engine = u.engine.clone();
    let refs: Vec<RefName> = all.iter().map(|n| RefName::parse(n).unwrap()).collect();
    let c = CallOptions::with_cancel(token.clone());
    let ex = smol::LocalExecutor::new();
    let pending = ex.spawn(async move {
        engine
            .refs
            .enrich(&repo(), &refs, &[RefEnrichField::AheadBehindHead], &c)
            .await
    });
    settle(&ex);
    let running = u
        .calls()
        .iter()
        .filter(|c| c.args().iter().any(|a| a == "rev-list"))
        .count();
    assert!(running <= 4, "{running} counts at once");
    assert!(running > 0);
    token.cancel();
    settle(&ex);
    assert!(pending.is_finished());
    assert_eq!(err_code(smol::block_on(pending)), ErrorCode::Cancelled);
}

#[test]
fn an_unborn_head_skips_ahead_behind_annotation_adds_the_tag_atoms() {
    let u = unit();
    u.spawner.on(["rev-parse"]).exit(1);
    u.spawner.on(["for-each-ref"]).stdout(record(
        &RecordInit {
            oid: Some(T),
            object_type: Some("tag"),
            peeled: Some(A),
            annotation: Some([
                "Tagger",
                "<t@example.com>",
                "1700000000 +0100",
                "release",
                "notes\n",
            ]),
            ..named("refs/tags/v1")
        },
        true,
        false,
    ));
    let refs = unwrap(smol::block_on(u.engine.refs.enrich(
        &repo(),
        &names(&["refs/tags/v1"]),
        &[RefEnrichField::Annotation, RefEnrichField::AheadBehindHead],
        &o(),
    )));
    let tag = &refs[0];
    assert_eq!(tag.ahead_behind_head, None);
    assert_eq!(
        json(&tag.annotation),
        json!({
            "tagger": { "name": "Tagger", "email": "t@example.com", "time": 1_700_000_000, "offsetMinutes": 60 },
            "subject": "release",
            "body": "notes",
        })
    );
    assert_eq!(
        u.args(1)[1],
        format!("--format={}", ref_format(&[RefEnrichName::Annotation]))
    );
}

#[test]
fn many_refs_are_listed_without_patterns_and_filtered_internal_refs_are_dropped() {
    let u = unit();
    let tags: Vec<String> = (0..250).map(|i| format!("refs/tags/t{i}")).collect();
    let mut records: Vec<String> = tags
        .iter()
        .map(|n| record(&named(n), true, false))
        .collect();
    records.push(record(&named("refs/gitaverse/undo"), true, false));
    u.spawner.on(["for-each-ref"]).stdout_chunks(records);
    let mut requested: Vec<RefName> = tags.iter().map(|n| RefName::parse(n).unwrap()).collect();
    requested.push(RefName::parse("refs/gitaverse/undo").unwrap());
    let refs = unwrap(smol::block_on(u.engine.refs.enrich(
        &repo(),
        &requested,
        &[RefEnrichField::Annotation],
        &o(),
    )));
    assert_eq!(refs.len(), 250);
    assert_eq!(
        u.args(0),
        [
            "for-each-ref".to_owned(),
            format!("--format={}", ref_format(&[RefEnrichName::Annotation])),
        ]
    );
    assert!(
        unwrap(smol::block_on(u.engine.refs.enrich(
            &repo(),
            &names(&["refs/gitaverse/undo"]),
            &[RefEnrichField::Annotation],
            &o(),
        )))
        .is_empty()
    );
    assert_eq!(u.calls().len(), 1);
}

#[test]
fn unknown_fields_and_invalid_names_are_invalid_argument() {
    let u = unit();
    assert_eq!(
        RefName::parse("-x").unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    let token = CancellationToken::new();
    token.cancel();
    assert_eq!(
        err_code(smol::block_on(u.engine.refs.enrich(
            &repo(),
            &names(&["refs/heads/a"]),
            &[],
            &CallOptions::with_cancel(token),
        ))),
        ErrorCode::Cancelled
    );
    assert!(u.calls().is_empty());
}

// --- stashes ----------------------------------------------------------------------------------

#[test]
fn stash_list_z_with_the_stash_format_bare_repositories_have_none() {
    let u = unit();
    let s = "5".repeat(40);
    u.spawner.on(["stash", "list"]).stdout(format!(
        "\x1estash@{{0}}\0{s}\0{A} {B}\x001700000000\0On main: wip\0"
    ));
    let stashes = unwrap(smol::block_on(u.engine.refs.stashes(&repo(), &o())));
    assert_eq!(
        json(&stashes),
        json!([{ "index": 0, "oid": s, "baseOid": A, "indexOid": B, "message": "On main: wip", "time": 1_700_000_000 }])
    );
    assert_eq!(
        u.args(0),
        [
            "stash".to_owned(),
            "list".to_owned(),
            "-z".to_owned(),
            format!("--format={}", FormatSpec::stash_list().format),
        ]
    );
    let bare = fake_repo(FakeRepoOptions {
        bare: true,
        ..FakeRepoOptions::default()
    });
    assert!(unwrap(smol::block_on(u.engine.refs.stashes(&bare, &o()))).is_empty());
    assert_eq!(u.calls().len(), 1);
}
