//! Smoke contract of the read side of a git engine on the `basic` scenario (port of
//! `read-model/read-engine-smoke.contract.ts`):
//!
//! ```text
//! a: README.md "hello\n", src/index.ts "export {};\n"
//! b: README.md "hello world\n"            <- refs/heads/feature
//! c: docs/guide.md "# Guide\n"            <- refs/heads/main, HEAD
//! ```
//!
//! TypeScript binds it to `InMemoryReadModel` built by `scenarioBuilder` (unit) and built from
//! a `RepoFixture` snapshot of the real scenario (integration), so the fake and real git agree
//! on the scenario. Bind it with [`read_engine_smoke_contract!`](crate::read_engine_smoke_contract)
//! and a factory `|scenario| async move { ContractSubject::new(engine, info, ()) }`.

use futures_lite::StreamExt;
use gitaverse_domain::{
    CommitSummary, DiffOptions, HeadKind, Oid, RefName, RepoRelativePath, RepositoryOperationState,
    Revspec, UntrackedMode,
};
use gitaverse_graph::GraphOrder;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Result, ResultStream};
use gitaverse_ports::{
    BlobReadOptions, CommitQuery, ContainingRefKind, DiffSpec, FileHistoryOptions, GraphQuery,
    ReadEngine, RefEnrichField, RefListOptions, StatusOptions,
};

use crate::contract::{ContractMake, ContractScenarioName, ContractSubject};

/// The suite name (TS `defineContract` name).
pub const NAME: &str = "ReadEngine smoke";

/// The cases, in TypeScript order.
pub const CASES: [&str; 8] = [
    "head_is_the_main_branch_at_the_newest_commit",
    "lists_branches_feature_is_head_1",
    "log_newest_first_commit_details_ancestry",
    "graph_stream_three_commits_in_one_columnar_batch",
    "blobs_and_trees_at_revisions",
    "diffs_of_commits",
    "file_history_and_a_clean_status",
    "an_aborted_signal_is_cancelled",
];

/// The subject of every case.
pub type Subject = ContractSubject<ReadEngine>;

fn o() -> CallOptions {
    CallOptions::default()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).expect("a valid revision")
}

fn path(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).expect("a valid path")
}

fn ok<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| {
        panic!(
            "expected Ok, got Err({:?}): {}",
            e.code(),
            e.message().fallback
        )
    })
}

fn code<T>(r: Result<T>) -> ErrorCode {
    match r {
        Ok(_) => panic!("expected Err, got Ok"),
        Err(e) => e.code(),
    }
}

async fn drain<T: Send + 'static>(s: ResultStream<T>) -> Vec<T> {
    let completion = s.completion();
    let items = s.collect::<Vec<T>>().await;
    ok(completion.await);
    items
}

async fn basic(make: &ContractMake<Subject>) -> Subject {
    make.make(ContractScenarioName::Basic).await
}

/// TS `HEAD is the main branch at the newest commit`.
pub async fn head_is_the_main_branch_at_the_newest_commit(make: &ContractMake<Subject>) {
    let s = basic(make).await;
    let head = ok(s.port.discovery.head(&s.info, &o()).await);
    assert_eq!(head.kind, HeadKind::Branch);
    assert_eq!(
        head.ref_name.as_ref().map(RefName::as_str),
        Some("refs/heads/main")
    );
    assert_eq!(
        Some(ok(s.port.log.rev_parse(&s.info, &rev("HEAD"), &o()).await)),
        head.oid
    );
    assert_eq!(
        ok(s.port.discovery.operation_state(&s.info, &o()).await),
        RepositoryOperationState::None
    );
}

/// TS `lists branches; feature is HEAD~1`.
pub async fn lists_branches_feature_is_head_1(make: &ContractMake<Subject>) {
    let s = basic(make).await;
    let heads = RefListOptions {
        patterns: vec!["refs/heads/".to_owned()],
    };
    let refs = ok(s.port.refs.list(&s.info, &heads, &o()).await);
    let names: Vec<&str> = refs.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["refs/heads/feature", "refs/heads/main"]);
    assert!(
        refs.iter()
            .any(|r| r.name.as_str() == "refs/heads/main" && r.is_head)
    );
    let feature = refs
        .iter()
        .find(|r| r.name.as_str() == "refs/heads/feature")
        .map(|r| r.oid.clone());
    assert_eq!(
        feature,
        Some(ok(s
            .port
            .log
            .rev_parse(&s.info, &rev("HEAD~1"), &o())
            .await))
    );
    let enriched = ok(s
        .port
        .refs
        .enrich(
            &s.info,
            &[RefName::parse("refs/heads/feature").expect("a valid ref")],
            &[RefEnrichField::AheadBehindHead],
            &o(),
        )
        .await);
    let ab = enriched[0].ahead_behind_head.expect("ahead/behind HEAD");
    assert_eq!((ab.ahead, ab.behind), (0, 1));
    assert!(ok(s.port.refs.stashes(&s.info, &o()).await).is_empty());
}

/// TS `log: newest first, commit details, ancestry`.
pub async fn log_newest_first_commit_details_ancestry(make: &ContractMake<Subject>) {
    let s = basic(make).await;
    let all: Vec<CommitSummary> =
        drain(s.port.log.search(&s.info, &CommitQuery::default(), &o())).await;
    let subjects: Vec<&str> = all.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["c", "b", "a"]);
    assert_eq!(all[0].parents, [all[1].oid.clone()]);
    assert!(all[2].parents.is_empty());
    let oids: Vec<Oid> = all.iter().map(|c| c.oid.clone()).collect();
    let full = ok(s.port.log.commits(&s.info, &oids, &o()).await);
    let subjects: Vec<&str> = full.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["c", "b", "a"]);
    assert_eq!(full[0].author.name, "Fixture User");
    assert_eq!(full[0].author.email, "fixture@example.com");
    assert_eq!(full[0].tree.as_str().len(), 40);
    let (c, b, a) = (&oids[0], &oids[1], &oids[2]);
    assert_eq!(
        ok(s.port
            .log
            .merge_base(&s.info, &rev("main"), &rev("feature"), &o())
            .await),
        Some(b.clone())
    );
    assert!(ok(s
        .port
        .log
        .is_ancestor(&s.info, &rev("feature"), &rev("main"), &o())
        .await));
    assert!(!ok(s
        .port
        .log
        .is_ancestor(&s.info, &rev("main"), &rev("feature"), &o())
        .await));
    let containing = |names: Vec<RefName>| -> Vec<String> {
        names.into_iter().map(|n| n.as_str().to_owned()).collect()
    };
    assert_eq!(
        containing(ok(s
            .port
            .log
            .containing_refs(&s.info, a, ContainingRefKind::Branch, &o())
            .await)),
        ["refs/heads/feature", "refs/heads/main"]
    );
    assert_eq!(
        containing(ok(s
            .port
            .log
            .containing_refs(&s.info, c, ContainingRefKind::Branch, &o())
            .await)),
        ["refs/heads/main"]
    );
    assert_eq!(
        code(
            s.port
                .log
                .rev_parse(&s.info, &rev("no-such-branch"), &o())
                .await
        ),
        ErrorCode::UnknownRevision
    );
}

/// TS `graph stream: three commits in one columnar batch`.
pub async fn graph_stream_three_commits_in_one_columnar_batch(make: &ContractMake<Subject>) {
    let s = basic(make).await;
    let q = GraphQuery {
        include: vec![rev("HEAD")],
        order: GraphOrder::Topo,
        ..GraphQuery::default()
    };
    let batches = drain(s.port.graph.stream(&s.info, &q, &o())).await;
    assert_eq!(batches.iter().map(|b| b.count).sum::<usize>(), 3);
    let first = &batches[0];
    assert_eq!(first.subjects[0], "c");
    let head = ok(s.port.log.rev_parse(&s.info, &rev("HEAD"), &o()).await);
    assert_eq!(
        Oid::from_bytes(&first.oids[..first.oid_len()]).expect("a raw object id"),
        head
    );
    let excluded = GraphQuery {
        include: vec![rev("main")],
        exclude: vec![rev("feature")],
        order: GraphOrder::Date,
        ..GraphQuery::default()
    };
    let batches = drain(s.port.graph.stream(&s.info, &excluded, &o())).await;
    let subjects: Vec<&str> = batches
        .iter()
        .flat_map(|b| b.subjects.iter().map(String::as_str))
        .collect();
    assert_eq!(subjects, ["c"]);
}

/// TS `blobs and trees at revisions`.
pub async fn blobs_and_trees_at_revisions(make: &ContractMake<Subject>) {
    let s = basic(make).await;
    let none = BlobReadOptions::default();
    let readme = ok(s
        .port
        .blob
        .read(&s.info, &rev("HEAD"), &path("README.md"), &none, &o())
        .await);
    assert_eq!(readme.bytes, b"hello world\n");
    assert!(!readme.info.is_binary);
    let old = ok(s
        .port
        .blob
        .read(&s.info, &rev("HEAD~2"), &path("README.md"), &none, &o())
        .await);
    assert_eq!(old.bytes, b"hello\n");
    let root = ok(s.port.blob.ls_tree(&s.info, &rev("HEAD"), None, &o()).await);
    let lines: Vec<String> = root
        .iter()
        .map(|e| {
            let kind = serde_json::to_value(e.entry_type).expect("serialisable");
            format!("{} {}", kind.as_str().unwrap_or_default(), e.path)
        })
        .collect();
    assert_eq!(lines, ["blob README.md", "tree docs", "tree src"]);
    assert_eq!(root[0].oid, readme.oid);
    assert_eq!(
        code(
            s.port
                .blob
                .read(&s.info, &rev("HEAD~2"), &path("docs/guide.md"), &none, &o())
                .await
        ),
        ErrorCode::NotFound
    );
}

/// TS `diffs of commits`.
#[expect(
    clippy::many_single_char_names,
    reason = "b and c are the scenario's commits"
)]
pub async fn diffs_of_commits(make: &ContractMake<Subject>) {
    let s = basic(make).await;
    let c = ok(s.port.log.rev_parse(&s.info, &rev("HEAD"), &o()).await);
    let b = ok(s.port.log.rev_parse(&s.info, &rev("HEAD~1"), &o()).await);
    let d = DiffOptions::default();
    let summary = ok(s
        .port
        .diff
        .summary(
            &s.info,
            &DiffSpec::Commit {
                oid: c,
                parent: None,
            },
            &d,
            &o(),
        )
        .await);
    let files: Vec<(char, String, Option<u32>, Option<u32>)> = summary
        .files
        .iter()
        .map(|f| {
            (
                f.status.as_char(),
                f.path.as_str().to_owned(),
                f.additions,
                f.deletions,
            )
        })
        .collect();
    assert_eq!(files, [('A', "docs/guide.md".to_owned(), Some(1), Some(0))]);
    let file = ok(s
        .port
        .diff
        .file(
            &s.info,
            &DiffSpec::Commit {
                oid: b,
                parent: None,
            },
            &path("README.md"),
            &d,
            &o(),
        )
        .await);
    let lines: Vec<String> = file
        .hunks
        .iter()
        .flat_map(|h| h.lines.iter())
        .map(|l| {
            let kind = serde_json::to_value(l.kind).expect("serialisable");
            format!("{}:{}", kind.as_str().unwrap_or_default(), l.text)
        })
        .collect();
    assert_eq!(lines, ["del:hello", "add:hello world"]);
    let range = DiffSpec::Range {
        from: rev("HEAD~2"),
        to: rev("HEAD"),
    };
    let r = ok(s.port.diff.summary(&s.info, &range, &d, &o()).await);
    let paths: Vec<&str> = r.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["README.md", "docs/guide.md"]);
}

/// TS `file history and a clean status`.
pub async fn file_history_and_a_clean_status(make: &ContractMake<Subject>) {
    let s = basic(make).await;
    let follow = FileHistoryOptions {
        follow: true,
        ..FileHistoryOptions::default()
    };
    let history = drain(
        s.port
            .history
            .history(&s.info, &path("README.md"), &follow, &o()),
    )
    .await;
    let got: Vec<(String, char)> = history
        .iter()
        .map(|h| {
            let status = serde_json::to_value(h.status).expect("serialisable");
            (
                h.commit.subject.clone(),
                status
                    .as_str()
                    .and_then(|s| s.chars().next())
                    .unwrap_or('?'),
            )
        })
        .collect();
    assert_eq!(got, [("b".to_owned(), 'M'), ("a".to_owned(), 'A')]);
    let status = ok(s
        .port
        .status
        .status(
            &s.info,
            &StatusOptions {
                untracked: UntrackedMode::All,
                ignored: false,
                paths: vec![],
            },
            &o(),
        )
        .await);
    assert!(status.entries.is_empty());
    assert_eq!(
        status.head.ref_name.as_ref().map(RefName::as_str),
        Some("refs/heads/main")
    );
}

/// TS `an aborted signal is Cancelled`.
pub async fn an_aborted_signal_is_cancelled(make: &ContractMake<Subject>) {
    let s = basic(make).await;
    let token = CancellationToken::new();
    token.cancel();
    let r = s
        .port
        .refs
        .list(
            &s.info,
            &RefListOptions::default(),
            &CallOptions::with_cancel(token),
        )
        .await;
    assert_eq!(code(r), ErrorCode::Cancelled);
}

/// Binds the read-engine smoke contract: expands to a module `$label` with one `#[test]` per
/// case. `$make` is a factory `|scenario: ContractScenarioName| async move { .. }` returning a
/// [`ContractSubject<ReadEngine>`](crate::contract::ContractSubject) for the `basic` scenario.
/// Attributes before the label (`#[ignore = "real-git"]` for a real-git binding) go on every
/// test.
#[macro_export]
macro_rules! read_engine_smoke_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        $crate::bind_contract!(
            $(#[$attr])*
            $label,
            $crate::contracts::read_engine_smoke,
            $make;
            head_is_the_main_branch_at_the_newest_commit,
            lists_branches_feature_is_head_1,
            log_newest_first_commit_details_ancestry,
            graph_stream_three_commits_in_one_columnar_batch,
            blobs_and_trees_at_revisions,
            diffs_of_commits,
            file_history_and_a_clean_status,
            an_aborted_signal_is_cancelled,
        );
    };
}
