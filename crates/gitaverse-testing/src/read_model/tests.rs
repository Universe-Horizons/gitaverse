//! Port of `read-model/in-memory-read-model.test.ts`.

use std::fmt::Write as _;
use std::path::Path;

use futures_lite::StreamExt;
use futures_lite::future::block_on;
use gitaverse_domain::{
    ConfigScope as DomainScope, DiffOptions, DiffStatus, FileDiffSummary, FileEol,
    FileHistoryStatus, HeadKind, IgnoreWhitespace, ObjectFormat, Oid, Ref, RefName, RefObjectType,
    RepoId, RepoPath, RepoRelativePath, RepositoryInfo, RepositoryOperationState, Revspec,
    StatusCode, StatusEntry, StatusModes, UntrackedMode,
};
use gitaverse_graph::GraphOrder;
use gitaverse_kernel::{
    CallOptions, CancellationToken, ErrorCode, Result, ResultStream, StreamSummary,
};
use gitaverse_ports::{
    BlobReadOptions, ColumnarBatch, CommitQuery, CommitRefs, CommitTextField, ConfigScope,
    ContainingRefKind, DiffParent, DiffSpec, FileHistoryOptions, GraphQuery, InitOptions, Pathspec,
    PathspecMagic, Pickaxe, RefEnrichField, RefListOptions, StatusOptions,
};

use super::*;

fn o() -> CallOptions {
    CallOptions::default()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn p(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.expect_err("expected Err").code()
}

fn drain<T: Send + 'static>(s: ResultStream<T>) -> (Vec<T>, Result<StreamSummary>) {
    let completion = s.completion();
    let items = block_on(s.collect::<Vec<T>>());
    (items, block_on(completion))
}

/// The `basic` fixture recipe plus a merge, a tag, a stash and a remote.
fn rich() -> ScenarioBuilder {
    ScenarioBuilder::new()
        .commit(
            "a",
            files(&[("README.md", "hello\n"), ("src/index.ts", "export {};\n")]),
        )
        .commit("b", files(&[("README.md", "hello world\n")]))
        .commit("c", files(&[("docs/guide.md", "# Guide\n")]))
        .branch("feature", Some("b"), true)
        .commit(
            "f1",
            files(&[("src/feature.ts", "export const f = 1;\n")])
                .message("Add feature\n\nLonger body line.")
                .author(gitaverse_domain::Identity::new("Bob", "bob@example.com")),
        )
        .checkout("main")
        .merge("m", &["feature"], None)
        .tag("v1.0.0", Some("b"), Some("release 1.0"))
        .tag("light", Some("a"), None)
        .remote_branch("origin", "main", Some("c"))
        .upstream("main", "origin", None)
        .stash(Some("wip"), changes(&[("README.md", Some("dirty\n"))]))
        .config("user.name", "Fixture User", None)
        .config("core.autocrlf", "false", Some(DomainScope::Global))
}

struct Model {
    m: InMemoryReadModel,
    info: RepositoryInfo,
    data: ScenarioData,
    b: ScenarioBuilder,
}

fn model(b: ScenarioBuilder) -> Model {
    let data = b.build();
    Model {
        m: InMemoryReadModel::new(&data),
        info: data.repo.clone(),
        data,
        b,
    }
}

fn batch_oids(batch: &ColumnarBatch) -> Vec<Oid> {
    let len = batch.oid_len();
    (0..batch.count)
        .map(|i| Oid::from_bytes(&batch.oids[i * len..(i + 1) * len]).unwrap())
        .collect()
}

fn graph(include: &[&str], exclude: &[&str], order: GraphOrder) -> GraphQuery {
    GraphQuery {
        include: include.iter().map(|r| rev(r)).collect(),
        exclude: exclude.iter().map(|r| rev(r)).collect(),
        order,
        ..GraphQuery::default()
    }
}

fn graph_oids(m: &InMemoryReadModel, info: &RepositoryInfo, q: &GraphQuery) -> Vec<Oid> {
    let (batches, done) = drain(m.graph.stream(info, q, &o()));
    done.unwrap();
    batches.iter().flat_map(batch_oids).collect()
}

fn cancelled() -> CallOptions {
    let t = CancellationToken::new();
    t.cancel();
    CallOptions::with_cancel(t)
}

fn refs_list(m: &Model) -> Result<Vec<Ref>> {
    block_on(m.m.refs.list(&m.info, &RefListOptions::default(), &o()))
}

fn rev_parse(m: &InMemoryReadModel, info: &RepositoryInfo, r: &str) -> Result<Oid> {
    block_on(m.log.rev_parse(info, &rev(r), &o()))
}

// --- infrastructure ---------------------------------------------------------------------------

#[test]
fn uses_git_2_43_capabilities_by_default_overridable() {
    let Model { data, .. } = model(rich());
    assert_eq!(
        InMemoryReadModel::new(&data).capabilities,
        default_capabilities()
    );
    let mut caps = default_capabilities();
    caps.reftable = true;
    caps.executable = "C:\\git\\git.exe".into();
    let m = InMemoryReadModel::with_options(
        &data,
        InMemoryReadModelOptions {
            capabilities: Some(caps),
            batch_size: None,
        },
    );
    assert!(m.capabilities.reftable);
    assert_eq!(m.capabilities.executable, Path::new("C:\\git\\git.exe"));
    assert_eq!(m.capabilities.version.minor, 43);
    assert_eq!(m.engine().capabilities, m.capabilities);
}

#[test]
fn copies_the_scenario_later_changes_to_the_input_do_not_leak_in() {
    let mut x = model(rich());
    x.data.refs.clear();
    assert!(!refs_list(&x).unwrap().is_empty());
    let mut copy = x.m.data();
    copy.commits.clear();
    assert!(!x.m.data().commits.is_empty());
}

#[test]
fn rejects_a_repository_info_of_another_repository() {
    let x = model(rich());
    let other = RepositoryInfo {
        id: RepoId::parse("other").unwrap(),
        ..x.info.clone()
    };
    let list = block_on(x.m.refs.list(&other, &RefListOptions::default(), &o()));
    assert_eq!(code(list), ErrorCode::NotARepository);
    assert_eq!(
        code(rev_parse(&x.m, &other, "HEAD")),
        ErrorCode::NotARepository
    );
}

#[test]
fn every_method_honours_an_aborted_signal_streams_end_with_cancelled() {
    let x = model(rich());
    let c = cancelled();
    assert_eq!(
        code(block_on(x.m.discovery.head(&x.info, &c))),
        ErrorCode::Cancelled
    );
    let status = StatusOptions {
        untracked: UntrackedMode::All,
        ignored: false,
        paths: vec![],
    };
    assert_eq!(
        code(block_on(x.m.status.status(&x.info, &status, &c))),
        ErrorCode::Cancelled
    );
    let (_, done) = drain(x.m.log.search(&x.info, &CommitQuery::default(), &c));
    assert_eq!(code(done), ErrorCode::Cancelled);
}

#[test]
fn fail_next_queues_failures_per_method_calls_and_call_count_record_usage() {
    let x = model(rich());
    x.m.fail_next(ReadModelMethod::RefsList, ErrorCode::Io);
    x.m.fail_next(ReadModelMethod::RefsList, ErrorCode::GitFailed);
    assert_eq!(code(refs_list(&x)), ErrorCode::Io);
    assert_eq!(code(refs_list(&x)), ErrorCode::GitFailed);
    assert!(refs_list(&x).is_ok());
    x.m.fail_next(ReadModelMethod::GraphStream, ErrorCode::Timeout);
    let (items, done) = drain(x.m.graph.stream(
        &x.info,
        &graph(&["HEAD"], &[], GraphOrder::Topo),
        &o(),
    ));
    assert!(items.is_empty());
    assert_eq!(code(done), ErrorCode::Timeout);
    assert_eq!(x.m.call_count(Some(ReadModelMethod::RefsList)), 3);
    assert_eq!(x.m.call_count(None), 4);
    assert_eq!(x.m.calls().last(), Some(&ReadModelMethod::GraphStream));
    assert_eq!(ReadModelMethod::GraphStream.as_str(), "graph.stream");
}

#[test]
fn mutate_changes_what_later_calls_see() {
    let x = model(rich());
    let c = x.b.oid("c");
    x.m.mutate(|d| {
        if let Some(main) = d
            .refs
            .iter_mut()
            .find(|r| r.name.as_str() == "refs/heads/main")
        {
            main.oid = c.clone();
        }
        d.status.head = gitaverse_domain::HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(RefName::parse("refs/heads/main").unwrap()),
            oid: Some(c.clone()),
        };
    });
    assert_eq!(rev_parse(&x.m, &x.info, "main").unwrap(), c);
    assert_eq!(rev_parse(&x.m, &x.info, "HEAD").unwrap(), c);
}

// --- discovery --------------------------------------------------------------------------------

fn discover(m: &InMemoryReadModel, path: &str) -> Result<RepositoryInfo> {
    block_on(m.discovery.discover(Path::new(path), &o()))
}

#[test]
fn discovers_from_the_worktree_subdirectories_and_the_git_dir() {
    let x = model(rich());
    assert_eq!(discover(&x.m, "/repo").unwrap(), x.info);
    assert_eq!(discover(&x.m, "/repo/src/deep/").unwrap(), x.info);
    assert_eq!(discover(&x.m, "/repo/.git").unwrap(), x.info);
    assert_eq!(
        code(discover(&x.m, "/repository-other")),
        ErrorCode::NotARepository
    );
    assert_eq!(code(discover(&x.m, "/")), ErrorCode::NotARepository);
}

#[test]
fn discovers_windows_paths_with_either_separator() {
    let mut data = ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("C:\\Users\\dev\\My Repo".into()),
        ..ScenarioBuilderOptions::default()
    })
    .build();
    data.repo.git_dir = data.repo.worktree.clone().unwrap();
    data.repo.common_dir = data.repo.git_dir.clone();
    let m = InMemoryReadModel::new(&data);
    assert!(discover(&m, "C:\\Users\\dev\\My Repo\\src").is_ok());
    assert!(discover(&m, "C:\\Users\\dev\\My Repo/src").is_ok());
    assert_eq!(
        code(discover(&m, "C:\\Users\\dev\\My Repo2")),
        ErrorCode::NotARepository
    );
}

#[test]
fn reports_head_and_the_operation_state_init_is_unsupported() {
    let x = model(rich());
    let head = block_on(x.m.discovery.head(&x.info, &o())).unwrap();
    assert_eq!(head.kind, HeadKind::Branch);
    assert_eq!(
        head.ref_name.as_ref().map(RefName::as_str),
        Some("refs/heads/main")
    );
    assert_eq!(head.oid, Some(x.b.oid("m")));
    assert_eq!(
        block_on(x.m.discovery.operation_state(&x.info, &o())).unwrap(),
        RepositoryOperationState::None
    );
    let init = block_on(
        x.m.discovery
            .init(Path::new("/x"), &InitOptions::default(), &o()),
    );
    assert_eq!(code(init), ErrorCode::Unsupported);
}

#[test]
fn reports_an_operation_in_progress() {
    let data = ScenarioBuilder::new()
        .commit("a", ScenarioCommit::new())
        .operation(RepositoryOperationState::Merge {
            heads: vec![Oid::parse(&"f".repeat(40)).unwrap()],
        })
        .build();
    let m = InMemoryReadModel::new(&data);
    let state = block_on(m.discovery.operation_state(&data.repo, &o())).unwrap();
    assert!(matches!(state, RepositoryOperationState::Merge { .. }));
}

// --- log --------------------------------------------------------------------------------------

#[test]
fn reads_commits_by_oid_in_the_requested_order_not_found_for_unknown_ids() {
    let x = model(rich());
    let c = block_on(x.m.log.commit(&x.info, &x.b.oid("f1"), &o())).unwrap();
    assert_eq!(c.subject, "Add feature");
    assert_eq!(c.body, "Longer body line.");
    assert_eq!(c.author.name, "Bob");
    assert_eq!(c.parents, [x.b.oid("b")]);
    let list = block_on(
        x.m.log
            .commits(&x.info, &[x.b.oid("c"), x.b.oid("a")], &o()),
    )
    .unwrap();
    let subjects: Vec<&str> = list.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["c", "a"]);
    let missing = Oid::parse(&"0".repeat(40)).unwrap();
    assert_eq!(
        code(block_on(x.m.log.commit(&x.info, &missing, &o()))),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(block_on(x.m.log.commits(
            &x.info,
            &[x.b.oid("a"), missing],
            &o()
        ))),
        ErrorCode::NotFound
    );
}

#[test]
fn rev_parse_handles_head_at_refs_short_names_peeled_tags_ancestry_and_abbreviations() {
    let x = model(rich());
    let c7 = x.b.oid("c").as_str()[..7].to_owned();
    let full_c = x.b.oid("c").as_str().to_owned();
    let cases = [
        ("HEAD", "m"),
        ("@", "m"),
        ("main", "m"),
        ("refs/heads/feature", "f1"),
        ("heads/feature", "f1"),
        ("origin/main", "c"),
        ("v1.0.0", "b"),
        ("v1.0.0^{}", "b"),
        ("v1.0.0^{commit}", "b"),
        ("light", "a"),
        ("HEAD~1", "c"),
        ("HEAD^2", "f1"),
        ("HEAD^2~1", "b"),
        ("HEAD~~", "b"),
        ("HEAD^^^", "a"),
        ("HEAD^0", "m"),
        (full_c.as_str(), "c"),
        (c7.as_str(), "c"),
        (&c7.to_uppercase(), "c"),
    ];
    for (r, label) in cases {
        assert_eq!(rev_parse(&x.m, &x.info, r).unwrap(), x.b.oid(label), "{r}");
    }
    let stash0 = x.m.data().stashes[0].oid.clone();
    assert_eq!(rev_parse(&x.m, &x.info, "stash@{0}").unwrap(), stash0);
    assert_eq!(rev_parse(&x.m, &x.info, "stash").unwrap(), stash0);
}

#[test]
fn rev_parse_fails_with_unknown_revision() {
    let x = model(rich());
    for r in [
        "nope",
        "HEAD~10",
        "HEAD^3",
        "main..feature",
        "HEAD:README.md",
        "stash@{5}",
        "v1.0.0^{tree}",
        "abc",
    ] {
        assert_eq!(
            code(rev_parse(&x.m, &x.info, r)),
            ErrorCode::UnknownRevision,
            "{r}"
        );
    }
}

#[test]
fn rev_parse_reports_an_ambiguous_abbreviation() {
    let mut data = ScenarioBuilder::new()
        .commit("a", ScenarioCommit::new())
        .build();
    let one = data.commits[0].clone();
    let twin_id = format!("{}{}", &one.oid.as_str()[..6], "0".repeat(34));
    let twin = gitaverse_domain::Commit {
        oid: Oid::parse(&twin_id).unwrap(),
        ..one.clone()
    };
    data.commits.push(twin);
    let m = InMemoryReadModel::new(&data);
    let e = rev_parse(&m, &data.repo, &one.oid.as_str()[..6]).unwrap_err();
    assert_eq!(e.code(), ErrorCode::UnknownRevision);
    assert_eq!(e.message().key, "testing.revision.ambiguous");
}

#[test]
fn rev_parse_of_head_in_an_unborn_repository_is_unknown_revision() {
    let data = ScenarioBuilder::new().build();
    let m = InMemoryReadModel::new(&data);
    assert_eq!(
        code(rev_parse(&m, &data.repo, "HEAD")),
        ErrorCode::UnknownRevision
    );
}

#[test]
fn rev_parse_prefers_a_ref_spelled_like_a_hex_prefix_over_the_abbreviation_as_git_does() {
    let b = ScenarioBuilder::new()
        .commit("a", ScenarioCommit::new())
        .commit("b", ScenarioCommit::new());
    // A branch named after the first 7 hex digits of commit b, pointing at a.
    let spelled_like_b = b.oid("b").as_str()[..7].to_owned();
    let b = b.branch(&spelled_like_b, Some("a"), false);
    let data = b.build();
    let m = InMemoryReadModel::new(&data);
    assert_eq!(
        rev_parse(&m, &data.repo, &spelled_like_b).unwrap(),
        b.oid("a")
    );
    assert_eq!(
        rev_parse(&m, &data.repo, &b.oid("b").as_str()[..8]).unwrap(),
        b.oid("b")
    );
    assert_eq!(
        rev_parse(&m, &data.repo, b.oid("b").as_str()).unwrap(),
        b.oid("b")
    );
}

#[test]
fn rev_parse_resolves_the_full_ids_of_stash_commits() {
    let b = ScenarioBuilder::new()
        .commit("a", ScenarioCommit::new())
        .stash(None, changes(&[("x.txt", Some("x\n"))]));
    let data = b.build();
    let m = InMemoryReadModel::new(&data);
    let stash = &data.stashes[0];
    assert_eq!(
        rev_parse(&m, &data.repo, stash.oid.as_str()).unwrap(),
        stash.oid
    );
    assert_eq!(
        rev_parse(&m, &data.repo, &format!("{}^", stash.index_oid)).unwrap(),
        b.oid("a")
    );
}

#[test]
fn merge_base_and_is_ancestor() {
    let x = model(rich());
    let mb = |a: &str, b: &str| block_on(x.m.log.merge_base(&x.info, &rev(a), &rev(b), &o()));
    let anc = |a: &str, b: &str| block_on(x.m.log.is_ancestor(&x.info, &rev(a), &rev(b), &o()));
    assert_eq!(
        mb(x.b.oid("c").as_str(), "feature").unwrap(),
        Some(x.b.oid("b"))
    );
    assert!(anc(x.b.oid("a").as_str(), "HEAD").unwrap());
    assert!(anc("HEAD", "HEAD").unwrap());
    assert!(!anc("feature", x.b.oid("c").as_str()).unwrap());
    assert_eq!(code(mb("nope", "HEAD")), ErrorCode::UnknownRevision);
    assert_eq!(code(mb("HEAD", "nope")), ErrorCode::UnknownRevision);
    assert_eq!(code(anc("nope", "HEAD")), ErrorCode::UnknownRevision);
    assert_eq!(code(anc("HEAD", "nope")), ErrorCode::UnknownRevision);
}

#[test]
fn merge_base_of_unrelated_histories_is_null() {
    let b = ScenarioBuilder::new()
        .commit("a", ScenarioCommit::new())
        .commit("orphan", ScenarioCommit::new().parents(&[]))
        .branch("lonely", Some("orphan"), false);
    let data = b.build();
    let m = InMemoryReadModel::new(&data);
    let r = block_on(
        m.log
            .merge_base(&data.repo, &rev(b.oid("a").as_str()), &rev("lonely"), &o()),
    );
    assert_eq!(r.unwrap(), None);
}

#[test]
fn containing_refs_lists_branches_remote_branches_and_tags_containing_a_commit() {
    let x = model(rich());
    let names = |label: &str, kind: ContainingRefKind| -> Vec<String> {
        block_on(
            x.m.log
                .containing_refs(&x.info, &x.b.oid(label), kind, &o()),
        )
        .unwrap()
        .into_iter()
        .map(|n| n.as_str().to_owned())
        .collect()
    };
    assert_eq!(
        names("b", ContainingRefKind::Branch),
        ["refs/heads/feature", "refs/heads/main"]
    );
    assert_eq!(
        names("f1", ContainingRefKind::Branch),
        ["refs/heads/feature", "refs/heads/main"]
    );
    assert_eq!(names("c", ContainingRefKind::Branch), ["refs/heads/main"]);
    assert_eq!(
        names("c", ContainingRefKind::Remote),
        ["refs/remotes/origin/main"]
    );
    assert_eq!(
        names("a", ContainingRefKind::Tag),
        ["refs/tags/light", "refs/tags/v1.0.0"]
    );
}

fn subjects(x: &Model, q: &CommitQuery) -> Vec<String> {
    let (items, done) = drain(x.m.log.search(&x.info, q, &o()));
    done.unwrap();
    items.into_iter().map(|c| c.subject).collect()
}

#[test]
fn search_walks_head_newest_first_by_default() {
    let x = model(rich());
    let (all, _) = drain(x.m.log.search(&x.info, &CommitQuery::default(), &o()));
    let s: Vec<&str> = all.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(s, ["Merge 'feature'", "Add feature", "c", "b", "a"]);
    assert_eq!(all[0].parents.len(), 2);
}

#[test]
fn search_filters_by_message_text_fixed_string_or_regex_and_by_author_committer() {
    let x = model(rich());
    let text = |t: &str| CommitQuery {
        text: Some(t.to_owned()),
        ..CommitQuery::default()
    };
    assert_eq!(subjects(&x, &text("Longer body")), ["Add feature"]);
    assert_eq!(
        subjects(
            &x,
            &CommitQuery {
                grep_regex: true,
                ..text("^[ab]$")
            }
        ),
        ["b", "a"]
    );
    assert!(subjects(&x, &text("^[ab]$")).is_empty());
    let authors = |a: &[&str]| CommitQuery {
        authors: a.iter().map(|s| (*s).to_owned()).collect(),
        ..CommitQuery::default()
    };
    assert_eq!(subjects(&x, &authors(&["^Bob"])), ["Add feature"]);
    assert_eq!(
        subjects(&x, &authors(&["bob@", "(unclosed"])),
        ["Add feature"]
    );
    let in_field = |f: CommitTextField| CommitQuery {
        text_in: Some(vec![f]),
        ..text("Bob")
    };
    assert_eq!(
        subjects(&x, &in_field(CommitTextField::Author)),
        ["Add feature"]
    );
    assert!(subjects(&x, &in_field(CommitTextField::Committer)).is_empty());
}

#[test]
fn search_rejects_an_invalid_regex_with_invalid_argument() {
    let x = model(rich());
    let q = CommitQuery {
        text: Some("(".into()),
        grep_regex: true,
        ..CommitQuery::default()
    };
    let (items, done) = drain(x.m.log.search(&x.info, &q, &o()));
    assert!(items.is_empty());
    assert_eq!(code(done), ErrorCode::InvalidArgument);
    let q2 = CommitQuery {
        pickaxe: Some(Pickaxe {
            text: "[".into(),
            regex: true,
        }),
        ..CommitQuery::default()
    };
    let (_, done) = drain(x.m.log.search(&x.info, &q2, &o()));
    assert_eq!(code(done), ErrorCode::InvalidArgument);
}

#[test]
fn search_filters_by_paths_dates_sha_prefix_with_limit_and_skip() {
    let x = model(rich());
    let paths = |specs: Vec<Pathspec>| CommitQuery {
        paths: specs,
        ..CommitQuery::default()
    };
    assert_eq!(
        subjects(&x, &paths(vec![Pathspec::new("README.md")])),
        ["b", "a"]
    );
    assert_eq!(
        subjects(&x, &paths(vec![Pathspec::new("src")])),
        ["Add feature", "a"]
    );
    assert_eq!(
        subjects(
            &x,
            &paths(vec![Pathspec::with_magic("src/*.ts", PathspecMagic::Glob)])
        ),
        ["Add feature", "a"]
    );
    let tb = block_on(x.m.log.commit(&x.info, &x.b.oid("b"), &o()))
        .unwrap()
        .committer
        .time;
    assert_eq!(
        subjects(
            &x,
            &CommitQuery {
                since: Some(tb),
                until: Some(tb),
                ..CommitQuery::default()
            }
        ),
        ["b"]
    );
    assert_eq!(
        subjects(
            &x,
            &CommitQuery {
                sha_prefix: Some(x.b.oid("c").as_str()[..8].to_uppercase()),
                ..CommitQuery::default()
            }
        ),
        ["c"]
    );
    assert_eq!(
        subjects(
            &x,
            &CommitQuery {
                limit: Some(2),
                ..CommitQuery::default()
            }
        ),
        ["Merge 'feature'", "Add feature"]
    );
    assert_eq!(
        subjects(
            &x,
            &CommitQuery {
                skip: Some(3),
                limit: Some(1),
                ..CommitQuery::default()
            }
        ),
        ["b"]
    );
}

#[test]
fn search_searches_from_given_refs_or_all_refs() {
    let x = model(rich());
    let refs = |r: CommitRefs| CommitQuery {
        refs: Some(r),
        ..CommitQuery::default()
    };
    assert_eq!(
        subjects(&x, &refs(CommitRefs::Revs(vec![rev("feature")]))),
        ["Add feature", "b", "a"]
    );
    assert!(subjects(&x, &refs(CommitRefs::All)).len() >= 5);
    let (_, done) = drain(x.m.log.search(
        &x.info,
        &refs(CommitRefs::Revs(vec![rev("nope")])),
        &o(),
    ));
    assert_eq!(code(done), ErrorCode::UnknownRevision);
}

#[test]
fn search_pickaxe_s_counts_occurrences_g_matches_changed_lines() {
    let x = model(rich());
    let pick = |text: &str, regex: bool| CommitQuery {
        pickaxe: Some(Pickaxe {
            text: text.to_owned(),
            regex,
        }),
        ..CommitQuery::default()
    };
    assert_eq!(subjects(&x, &pick("world", false)), ["b"]);
    assert_eq!(subjects(&x, &pick("hello", false)), ["a"]);
    assert_eq!(subjects(&x, &pick("^hello", true)), ["b", "a"]);
    assert!(subjects(&x, &pick("", false)).is_empty());
}

#[test]
fn search_stops_pushing_when_cancelled_mid_stream() {
    let x = model(rich());
    let token = CancellationToken::new();
    let mut s = x.m.log.search(
        &x.info,
        &CommitQuery::default(),
        &CallOptions::with_cancel(token.clone()),
    );
    let completion = s.completion();
    let mut seen = Vec::new();
    while let Some(c) = block_on(s.next()) {
        seen.push(c.subject);
        token.cancel();
    }
    assert!(seen.len() < 5);
    assert_eq!(code(block_on(completion)), ErrorCode::Cancelled);
}

// --- graph ------------------------------------------------------------------------------------

#[test]
fn streams_columnar_batches_with_parents_times_authors_and_merge_flags() {
    let x = model(rich());
    let (batches, _) = drain(x.m.graph.stream(
        &x.info,
        &graph(&["HEAD"], &[], GraphOrder::Date),
        &o(),
    ));
    assert_eq!(batches.len(), 1);
    let batch = &batches[0];
    assert_eq!(batch.count, 5);
    assert_eq!(batch.oid_len(), 20);
    let expected: Vec<Oid> = ["m", "f1", "c", "b", "a"]
        .iter()
        .map(|l| x.b.oid(l))
        .collect();
    assert_eq!(batch_oids(batch), expected);
    assert_eq!(batch.parent_offsets, [0, 2, 3, 4, 5, 5]);
    assert_eq!(
        Oid::from_bytes(&batch.parent_oids[..20]).unwrap(),
        x.b.oid("c")
    );
    assert_eq!(
        Oid::from_bytes(&batch.parent_oids[20..40]).unwrap(),
        x.b.oid("f1")
    );
    assert_eq!(batch.is_merge, [true, false, false, false, false]);
    assert_eq!(
        batch.subjects,
        ["Merge 'feature'", "Add feature", "c", "b", "a"]
    );
    assert_eq!(batch.author_names[1], "Bob");
    assert_eq!(batch.author_emails[1], "bob@example.com");
    assert!(batch.author_times[0] > batch.author_times[4]);
}

#[test]
fn topo_order_keeps_each_line_of_history_together_children_before_parents() {
    let b = ScenarioBuilder::new()
        .commit("base", ScenarioCommit::new())
        .branch("side", None, true)
        .commit("s1", ScenarioCommit::new())
        .checkout("main")
        .commit("m1", ScenarioCommit::new())
        .checkout("side")
        .commit("s2", ScenarioCommit::new())
        .checkout("main")
        .commit("m2", ScenarioCommit::new())
        .merge("merge", &["side"], None);
    let data = b.build();
    let m = InMemoryReadModel::new(&data);
    let name = |oid: &Oid| {
        ["base", "s1", "m1", "s2", "m2", "merge"]
            .into_iter()
            .find(|l| &b.oid(l) == oid)
            .unwrap_or("?")
    };
    let topo = graph_oids(&m, &data.repo, &graph(&["HEAD"], &[], GraphOrder::Topo));
    let date = graph_oids(&m, &data.repo, &graph(&["HEAD"], &[], GraphOrder::Date));
    assert_eq!(
        date.iter().map(name).collect::<Vec<_>>(),
        ["merge", "m2", "s2", "m1", "s1", "base"]
    );
    assert_eq!(
        topo.iter().map(name).collect::<Vec<_>>(),
        ["merge", "m2", "m1", "s2", "s1", "base"]
    );
}

#[test]
fn honours_exclude_first_parent_limit_skip_authors_paths_and_dates() {
    let x = model(rich());
    let names = |q: GraphQuery| -> Vec<&'static str> {
        graph_oids(&x.m, &x.info, &q)
            .iter()
            .map(|o| {
                ["m", "f1", "c", "b", "a"]
                    .into_iter()
                    .find(|l| &x.b.oid(l) == o)
                    .unwrap_or("?")
            })
            .collect()
    };
    let q = || graph(&["HEAD"], &[], GraphOrder::Date);
    assert_eq!(
        names(graph(&["HEAD"], &["feature"], GraphOrder::Date)),
        ["m", "c"]
    );
    assert_eq!(
        names(GraphQuery {
            first_parent: true,
            ..q()
        }),
        ["m", "c", "b", "a"]
    );
    assert_eq!(
        names(GraphQuery {
            limit: Some(2),
            skip: Some(1),
            ..q()
        }),
        ["f1", "c"]
    );
    assert_eq!(
        names(GraphQuery {
            authors: vec!["Bob".into()],
            ..q()
        }),
        ["f1"]
    );
    assert_eq!(
        names(GraphQuery {
            paths: vec![Pathspec::new("docs")],
            ..q()
        }),
        ["c"]
    );
    assert_eq!(
        names(GraphQuery {
            paths: vec![Pathspec::with_magic("README.md", PathspecMagic::Exclude)],
            limit: Some(3),
            ..q()
        }),
        ["m", "f1", "c"]
    );
    let tc = block_on(x.m.log.commit(&x.info, &x.b.oid("c"), &o()))
        .unwrap()
        .committer
        .time;
    assert_eq!(
        names(GraphQuery {
            since: Some(tc),
            ..q()
        }),
        ["m", "f1", "c"]
    );
    assert_eq!(
        names(GraphQuery {
            until: Some(tc - 1),
            ..q()
        }),
        ["b", "a"]
    );
    assert!(names(graph(&[], &[], GraphOrder::Date)).is_empty());
}

#[test]
fn first_parent_batches_carry_only_first_parents_but_keep_the_merge_flag() {
    let x = model(rich());
    let q = GraphQuery {
        first_parent: true,
        ..graph(&["HEAD"], &[], GraphOrder::Topo)
    };
    let (batches, _) = drain(x.m.graph.stream(&x.info, &q, &o()));
    assert_eq!(batches[0].parent_offsets[1], 1);
    assert!(batches[0].is_merge[0]);
}

#[test]
fn splits_into_batches_of_batch_size_and_stops_on_cancellation_mid_stream() {
    let mut b = ScenarioBuilder::new();
    for i in 0..25 {
        b = b.commit(&format!("c{i}"), ScenarioCommit::new());
    }
    let data = b.build();
    let m = InMemoryReadModel::with_options(
        &data,
        InMemoryReadModelOptions {
            capabilities: None,
            batch_size: Some(10),
        },
    );
    let q = graph(&["HEAD"], &[], GraphOrder::Topo);
    let (batches, _) = drain(m.graph.stream(&data.repo, &q, &o()));
    let sizes: Vec<usize> = batches.iter().map(|x| x.count).collect();
    assert_eq!(sizes, [10, 10, 5]);
    let token = CancellationToken::new();
    let mut s = m
        .graph
        .stream(&data.repo, &q, &CallOptions::with_cancel(token.clone()));
    let completion = s.completion();
    let mut seen = 0;
    while let Some(batch) = block_on(s.next()) {
        seen += batch.count;
        token.cancel();
    }
    assert_eq!(seen, 10);
    assert_eq!(code(block_on(completion)), ErrorCode::Cancelled);
}

#[test]
fn unknown_tips_end_the_stream_with_unknown_revision() {
    let x = model(rich());
    for q in [
        graph(&["nope"], &[], GraphOrder::Topo),
        graph(&["HEAD"], &["nope"], GraphOrder::Topo),
    ] {
        let (items, done) = drain(x.m.graph.stream(&x.info, &q, &o()));
        assert!(items.is_empty());
        assert_eq!(code(done), ErrorCode::UnknownRevision);
    }
}

#[test]
fn sha256_repositories_use_32_byte_oids() {
    let b = ScenarioBuilder::with_options(ScenarioBuilderOptions {
        object_format: Some(ObjectFormat::Sha256),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", ScenarioCommit::new())
    .commit("b", ScenarioCommit::new());
    let data = b.build();
    assert_eq!(b.oid("a").as_str().len(), 64);
    let m = InMemoryReadModel::new(&data);
    let (batches, _) = drain(m.graph.stream(
        &data.repo,
        &graph(&["HEAD"], &[], GraphOrder::Topo),
        &o(),
    ));
    assert_eq!(batches[0].oid_len(), 32);
    assert_eq!(batch_oids(&batches[0]), [b.oid("b"), b.oid("a")]);
}

// --- refs -------------------------------------------------------------------------------------

#[test]
fn lists_refs_sorted_by_name_without_the_enrich_only_fields() {
    let x = model(rich());
    let refs = refs_list(&x).unwrap();
    let names: Vec<&str> = refs.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "refs/heads/feature",
            "refs/heads/main",
            "refs/remotes/origin/main",
            "refs/stash",
            "refs/tags/light",
            "refs/tags/v1.0.0"
        ]
    );
    assert!(
        refs.iter()
            .all(|r| r.annotation.is_none() && r.ahead_behind_head.is_none())
    );
    let main = refs
        .iter()
        .find(|r| r.name.as_str() == "refs/heads/main")
        .unwrap();
    assert!(main.is_head);
    assert_eq!(
        main.upstream.as_ref().map(RefName::as_str),
        Some("refs/remotes/origin/main")
    );
    let track = main.track.unwrap();
    assert_eq!((track.ahead, track.behind), (2, 0));
    let tag = refs
        .iter()
        .find(|r| r.name.as_str() == "refs/tags/v1.0.0")
        .unwrap();
    assert_eq!(tag.object_type, RefObjectType::Tag);
    assert!(tag.peeled.is_some());
}

#[test]
fn filters_by_for_each_ref_patterns_and_rejects_unsafe_patterns() {
    let x = model(rich());
    let list = |patterns: &[&str]| {
        block_on(x.m.refs.list(
            &x.info,
            &RefListOptions {
                patterns: patterns.iter().map(|p| (*p).to_owned()).collect(),
            },
            &o(),
        ))
    };
    let names = |patterns: &[&str]| -> Vec<String> {
        list(patterns)
            .unwrap()
            .into_iter()
            .map(|r| r.name.as_str().to_owned())
            .collect()
    };
    assert_eq!(
        names(&["refs/heads/"]),
        ["refs/heads/feature", "refs/heads/main"]
    );
    assert_eq!(
        names(&["refs/heads"]),
        ["refs/heads/feature", "refs/heads/main"]
    );
    assert_eq!(names(&["refs/tags/v*"]), ["refs/tags/v1.0.0"]);
    assert_eq!(
        names(&["refs/heads/ma?n", "refs/stash"]),
        ["refs/heads/main", "refs/stash"]
    );
    assert!(names(&["refs/he"]).is_empty());
    assert_eq!(code(list(&["--all"])), ErrorCode::InvalidArgument);
    assert_eq!(code(list(&["refs/\nx"])), ErrorCode::InvalidArgument);
}

#[test]
fn never_returns_internal_refs() {
    let x = model(rich());
    let a = x.b.oid("a");
    x.m.mutate(|d| {
        d.refs.push(Ref {
            name: RefName::parse("refs/gitaverse/undo/1").unwrap(),
            oid: a.clone(),
            object_type: RefObjectType::Commit,
            peeled: None,
            is_head: false,
            upstream: None,
            upstream_remote: None,
            track: None,
            worktree_path: None,
            annotation: None,
            ahead_behind_head: None,
        });
    });
    assert!(
        !refs_list(&x)
            .unwrap()
            .iter()
            .any(|r| r.name.as_str().starts_with("refs/gitaverse/"))
    );
    let enriched = block_on(x.m.refs.enrich(
        &x.info,
        &[RefName::parse("refs/gitaverse/undo/1").unwrap()],
        &[RefEnrichField::Annotation],
        &o(),
    ))
    .unwrap();
    assert!(enriched.is_empty());
}

#[test]
fn enrich_fills_annotation_and_ahead_behind_head_in_input_order_skipping_missing_refs() {
    let x = model(rich());
    let names = [
        "refs/tags/v1.0.0",
        "refs/heads/gone",
        "refs/heads/feature",
        "refs/tags/light",
    ]
    .map(|n| RefName::parse(n).unwrap());
    let out = block_on(x.m.refs.enrich(
        &x.info,
        &names,
        &[RefEnrichField::Annotation, RefEnrichField::AheadBehindHead],
        &o(),
    ))
    .unwrap();
    let got: Vec<&str> = out.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        got,
        ["refs/tags/v1.0.0", "refs/heads/feature", "refs/tags/light"]
    );
    assert_eq!(
        out[0].annotation.as_ref().map(|a| a.subject.as_str()),
        Some("release 1.0")
    );
    let ab = out[0].ahead_behind_head.unwrap();
    assert_eq!((ab.ahead, ab.behind), (0, 3));
    let ab = out[1].ahead_behind_head.unwrap();
    assert_eq!((ab.ahead, ab.behind), (0, 2));
    assert!(out[2].annotation.is_none());
    let only = block_on(x.m.refs.enrich(
        &x.info,
        &[RefName::parse("refs/tags/v1.0.0").unwrap()],
        &[RefEnrichField::Annotation],
        &o(),
    ))
    .unwrap();
    assert!(only[0].ahead_behind_head.is_none());
}

#[test]
fn lists_stashes_stash_0_first() {
    let x = model(rich().stash(Some("second"), changes(&[("x.txt", Some("x\n"))])));
    let stashes = block_on(x.m.refs.stashes(&x.info, &o())).unwrap();
    let got: Vec<(u32, &str)> = stashes
        .iter()
        .map(|s| (s.index, s.message.as_str()))
        .collect();
    assert_eq!(got, [(0, "On main: second"), (1, "On main: wip")]);
}

// --- status -----------------------------------------------------------------------------------

fn status(
    x: &Model,
    untracked: UntrackedMode,
    ignored: bool,
    paths: Vec<Pathspec>,
) -> Result<gitaverse_domain::WorkingTreeStatus> {
    block_on(x.m.status.status(
        &x.info,
        &StatusOptions {
            untracked,
            ignored,
            paths,
        },
        &o(),
    ))
}

#[test]
fn derives_status_entries_from_head_index_and_worktree_contents() {
    let b = rich()
        .index(changes(&[
            ("staged.txt", Some("new\n")),
            ("README.md", Some("staged\n")),
        ]))
        .worktree(changes(&[
            ("README.md", Some("worktree\n")),
            ("untracked.txt", Some("u\n")),
            ("src/index.ts", None),
        ]));
    let x = model(b);
    let s = status(&x, UntrackedMode::All, false, vec![]).unwrap();
    let lines: Vec<String> = s
        .entries
        .iter()
        .map(|e| format!("{}{} {}", e.index.as_char(), e.worktree.as_char(), e.path))
        .collect();
    assert_eq!(
        lines,
        [
            "MM README.md",
            ".D src/index.ts",
            "A. staged.txt",
            "?? untracked.txt"
        ]
    );
    assert_eq!(s.untracked_mode, UntrackedMode::All);
    assert_eq!(s.head.kind, HeadKind::Branch);
    let up = s.upstream.unwrap();
    assert_eq!(
        (up.ref_name.as_str(), up.ahead, up.behind),
        ("refs/remotes/origin/main", 2, 0)
    );
    assert_eq!(s.stash_count, Some(1));
}

fn entry(path: &str, index: StatusCode, worktree: StatusCode, mode: &str) -> StatusEntry {
    StatusEntry {
        path: p(path),
        orig_path: None,
        index,
        worktree,
        submodule: None,
        modes: StatusModes {
            head: mode.into(),
            index: mode.into(),
            worktree: mode.into(),
        },
        conflict: None,
        path_lossy: false,
    }
}

#[test]
fn filters_untracked_ignored_and_paths() {
    use StatusCode::{Ignored, Modified, Unmodified, Untracked};
    let b = ScenarioBuilder::new()
        .commit("a", files(&[("a.txt", "1\n"), ("dir/b.txt", "2\n")]))
        .status_entries(vec![
            entry("a.txt", Modified, Unmodified, "100644"),
            entry("dir/b.txt", Unmodified, Modified, "100644"),
            entry("new file.txt", Untracked, Untracked, "000000"),
            entry("build/out.o", Ignored, Ignored, "000000"),
        ]);
    let x = model(b);
    let paths = |u: UntrackedMode, ignored: bool, specs: Vec<Pathspec>| -> Vec<String> {
        status(&x, u, ignored, specs)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.path.as_str().to_owned())
            .collect()
    };
    assert_eq!(
        paths(UntrackedMode::All, false, vec![]),
        ["a.txt", "dir/b.txt", "new file.txt"]
    );
    assert_eq!(
        paths(UntrackedMode::No, false, vec![]),
        ["a.txt", "dir/b.txt"]
    );
    assert_eq!(
        paths(UntrackedMode::Normal, true, vec![]),
        ["a.txt", "dir/b.txt", "new file.txt", "build/out.o"]
    );
    assert_eq!(
        paths(UntrackedMode::All, false, vec![Pathspec::new("dir")]),
        ["dir/b.txt"]
    );
    assert_eq!(
        paths(
            UntrackedMode::All,
            false,
            vec![Pathspec::with_magic("NEW FILE.TXT", PathspecMagic::Icase)]
        ),
        ["new file.txt"]
    );
}

#[test]
fn a_bare_repository_has_no_status() {
    let data = ScenarioBuilder::with_options(ScenarioBuilderOptions {
        bare: true,
        path: Some("/srv/repo.git".into()),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", ScenarioCommit::new())
    .build();
    assert_eq!(data.repo.worktree, None);
    assert_eq!(data.repo.git_dir.as_str(), "/srv/repo.git");
    let m = InMemoryReadModel::new(&data);
    let s = block_on(m.status.status(
        &data.repo,
        &StatusOptions {
            untracked: UntrackedMode::All,
            ignored: false,
            paths: vec![],
        },
        &o(),
    ));
    assert_eq!(code(s), ErrorCode::Unsupported);
}

// --- diff -------------------------------------------------------------------------------------

fn commit_spec(oid: Oid) -> DiffSpec {
    DiffSpec::Commit { oid, parent: None }
}

fn summary(x: &Model, spec: &DiffSpec, opts: &DiffOptions) -> Result<gitaverse_domain::Diff> {
    block_on(x.m.diff.summary(&x.info, spec, opts, &o()))
}

fn diff_file(
    x: &Model,
    spec: &DiffSpec,
    path: &str,
    opts: &DiffOptions,
) -> Result<gitaverse_domain::FileDiff> {
    block_on(x.m.diff.file(&x.info, spec, &p(path), opts, &o()))
}

fn status_paths(files: &[FileDiffSummary]) -> Vec<String> {
    files
        .iter()
        .map(|f| format!("{} {}", f.status.as_char(), f.path))
        .collect()
}

#[test]
fn commit_diffs_against_the_first_parent_with_numstat_and_hunks() {
    let x = model(rich());
    let d = summary(&x, &commit_spec(x.b.oid("b")), &DiffOptions::default()).unwrap();
    assert_eq!(
        d,
        gitaverse_domain::Diff {
            files: vec![FileDiffSummary {
                path: p("README.md"),
                orig_path: None,
                status: DiffStatus::Modified,
                similarity: None,
                additions: Some(1),
                deletions: Some(1),
                binary: false,
                mode_old: Some("100644".into()),
                mode_new: Some("100644".into()),
                submodule: None,
            }],
            truncated: false,
        }
    );
    let f = diff_file(
        &x,
        &commit_spec(x.b.oid("b")),
        "README.md",
        &DiffOptions::default(),
    )
    .unwrap();
    let json = serde_json::to_value(&f.hunks).unwrap();
    assert_eq!(
        json,
        serde_json::json!([{
            "header": { "oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1 },
            "lines": [
                { "kind": "del", "text": "hello", "oldNo": 1 },
                { "kind": "add", "text": "hello world", "newNo": 1 }
            ]
        }])
    );
    assert_eq!(f.eol, FileEol::Lf);
    assert!(!f.no_newline_at_eof.old && !f.no_newline_at_eof.new);
}

#[test]
fn a_root_commit_adds_every_file() {
    let x = model(rich());
    let d = summary(&x, &commit_spec(x.b.oid("a")), &DiffOptions::default()).unwrap();
    assert_eq!(status_paths(&d.files), ["A README.md", "A src/index.ts"]);
}

#[test]
fn merges_first_parent_a_given_parent_or_all_parents() {
    let x = model(rich());
    let files_for = |parent: Option<DiffParent>| -> Vec<String> {
        summary(
            &x,
            &DiffSpec::Commit {
                oid: x.b.oid("m"),
                parent,
            },
            &DiffOptions::default(),
        )
        .unwrap()
        .files
        .into_iter()
        .map(|f| f.path.as_str().to_owned())
        .collect()
    };
    assert_eq!(files_for(None), ["src/feature.ts"]);
    assert_eq!(files_for(Some(DiffParent::First)), ["src/feature.ts"]);
    assert_eq!(
        files_for(Some(DiffParent::Oid(x.b.oid("f1")))),
        ["docs/guide.md"]
    );
    assert!(files_for(Some(DiffParent::All)).is_empty());
    let not_parent = DiffSpec::Commit {
        oid: x.b.oid("m"),
        parent: Some(DiffParent::Oid(x.b.oid("a"))),
    };
    assert_eq!(
        code(summary(&x, &not_parent, &DiffOptions::default())),
        ErrorCode::InvalidArgument
    );
    let zero = commit_spec(Oid::parse(&"0".repeat(40)).unwrap());
    assert_eq!(
        code(summary(&x, &zero, &DiffOptions::default())),
        ErrorCode::UnknownRevision
    );
}

#[test]
fn range_stash_and_commit_vs_worktree_diffs() {
    let x = model(rich().worktree(changes(&[("README.md", Some("edited\n"))])));
    let range = DiffSpec::Range {
        from: rev("light"),
        to: rev("HEAD"),
    };
    let d = summary(&x, &range, &DiffOptions::default()).unwrap();
    assert_eq!(
        status_paths(&d.files),
        ["M README.md", "A docs/guide.md", "A src/feature.ts"]
    );
    let stash = summary(&x, &DiffSpec::Stash { index: 0 }, &DiffOptions::default()).unwrap();
    assert_eq!(stash.files.len(), 1);
    assert_eq!(stash.files[0].path.as_str(), "README.md");
    assert_eq!(
        code(summary(
            &x,
            &DiffSpec::Stash { index: 3 },
            &DiffOptions::default()
        )),
        ErrorCode::UnknownRevision
    );
    let vs = summary(
        &x,
        &DiffSpec::CommitVsWorktree { oid: x.b.oid("a") },
        &DiffOptions::default(),
    )
    .unwrap();
    let paths: Vec<&str> = vs.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["README.md", "docs/guide.md", "src/feature.ts"]);
    let zero = Oid::parse(&"0".repeat(40)).unwrap();
    assert_eq!(
        code(summary(
            &x,
            &DiffSpec::CommitVsWorktree { oid: zero },
            &DiffOptions::default()
        )),
        ErrorCode::UnknownRevision
    );
    let bad_from = DiffSpec::Range {
        from: rev("x"),
        to: rev("HEAD"),
    };
    let bad_to = DiffSpec::Range {
        from: rev("HEAD"),
        to: rev("x"),
    };
    assert_eq!(
        code(summary(&x, &bad_from, &DiffOptions::default())),
        ErrorCode::UnknownRevision
    );
    assert_eq!(
        code(summary(&x, &bad_to, &DiffOptions::default())),
        ErrorCode::UnknownRevision
    );
}

#[test]
fn worktree_index_and_head_diffs_from_file_contents() {
    let x = model(
        ScenarioBuilder::new()
            .commit("a", files(&[("a.txt", "one\n"), ("b.txt", "two\n")]))
            .index(changes(&[("a.txt", Some("one staged\n"))]))
            .worktree(changes(&[("b.txt", Some("two edited\n"))])),
    );
    let paths = |spec: DiffSpec| -> Vec<String> {
        summary(&x, &spec, &DiffOptions::default())
            .unwrap()
            .files
            .into_iter()
            .map(|f| f.path.as_str().to_owned())
            .collect()
    };
    assert_eq!(paths(DiffSpec::Index), ["a.txt"]);
    assert_eq!(paths(DiffSpec::Worktree), ["b.txt"]);
    assert_eq!(paths(DiffSpec::Head), ["a.txt", "b.txt"]);
}

#[test]
fn without_file_contents_worktree_index_diffs_come_from_status_entries() {
    use StatusCode::{Deleted, Modified, Renamed, Unmodified, Untracked};
    let mut renamed = entry("new.txt", Renamed, Unmodified, "100644");
    renamed.orig_path = Some(p("old.txt"));
    let x = model(
        ScenarioBuilder::new()
            .commit("a", files(&[("a.txt", "1\n")]))
            .status_entries(vec![
                entry("z.txt", Modified, Unmodified, "100644"),
                entry("y.txt", Unmodified, Deleted, "100644"),
                renamed,
                entry("u.txt", Untracked, Untracked, "000000"),
            ]),
    );
    let lines = |spec: DiffSpec| -> Vec<String> {
        summary(&x, &spec, &DiffOptions::default())
            .unwrap()
            .files
            .into_iter()
            .map(|f| {
                let orig = f.orig_path.map(|o| format!(" <- {o}")).unwrap_or_default();
                format!("{} {}{orig}", f.status.as_char(), f.path)
            })
            .collect()
    };
    assert_eq!(lines(DiffSpec::Index), ["R new.txt <- old.txt", "M z.txt"]);
    assert_eq!(lines(DiffSpec::Worktree), ["D y.txt"]);
    assert_eq!(
        lines(DiffSpec::Head),
        ["R new.txt <- old.txt", "D y.txt", "M z.txt"]
    );
}

#[test]
fn detects_exact_renames_and_not_with_renames_false_type_changes_and_modes() {
    let mut data = ScenarioBuilder::new()
        .commit(
            "a",
            files(&[("old name.txt", "same\n"), ("link", "target")]),
        )
        .commit(
            "b",
            ScenarioCommit::new()
                .delete("old name.txt")
                .file("new name.txt", "same\n"),
        )
        .build();
    let first = data.commits[0].oid.clone();
    data.modes
        .insert(blob_key(first.as_str(), "link"), "120000".into());
    let m = InMemoryReadModel::new(&data);
    let b2 = commit_spec(data.commits[1].oid.clone());
    let renamed = block_on(
        m.diff
            .summary(&data.repo, &b2, &DiffOptions::default(), &o()),
    )
    .unwrap();
    let got: Vec<(char, String, Option<String>, Option<u8>)> = renamed
        .files
        .iter()
        .map(|f| {
            (
                f.status.as_char(),
                f.path.as_str().to_owned(),
                f.orig_path.as_ref().map(|o| o.as_str().to_owned()),
                f.similarity,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ('T', "link".to_owned(), None, None),
            (
                'R',
                "new name.txt".to_owned(),
                Some("old name.txt".to_owned()),
                Some(100)
            ),
        ]
    );
    let plain = block_on(m.diff.summary(
        &data.repo,
        &b2,
        &DiffOptions {
            renames: Some(false),
            ..DiffOptions::default()
        },
        &o(),
    ))
    .unwrap();
    assert_eq!(
        status_paths(&plain.files),
        ["T link", "A new name.txt", "D old name.txt"]
    );
}

#[test]
fn binary_files_have_no_hunks_and_no_line_counts() {
    let b = ScenarioBuilder::new()
        .commit(
            "a",
            ScenarioCommit::new().file("img.png", [0x89u8, 0x50, 0x4e, 0x47, 0, 1, 2]),
        )
        .commit(
            "b",
            ScenarioCommit::new().file("img.png", [0x89u8, 0x50, 0x4e, 0x47, 0, 9, 9]),
        );
    let x = model(b);
    let f = diff_file(
        &x,
        &commit_spec(x.b.oid("b")),
        "img.png",
        &DiffOptions::default(),
    )
    .unwrap();
    assert!(f.summary.binary);
    assert!(f.hunks.is_empty());
    assert_eq!(f.summary.additions, None);
}

#[test]
fn context_whitespace_options_crlf_missing_final_newline_and_max_bytes_truncation() {
    let before = (0..30).fold(String::new(), |mut s, i| {
        let _ = writeln!(s, "line {i}");
        s
    });
    let after = before
        .replace("line 2\n", "line 2 changed\n")
        .replace("line 25\n", "line  25\n");
    let b = ScenarioBuilder::new()
        .commit(
            "a",
            files(&[
                ("f.txt", before.as_str()),
                ("crlf.txt", "a\r\nb\r\n"),
                ("eof.txt", "x\ny"),
            ]),
        )
        .commit(
            "b",
            files(&[
                ("f.txt", after.as_str()),
                ("crlf.txt", "a\r\nc\r\n"),
                ("eof.txt", "x\nz"),
            ]),
        );
    let x = model(b);
    let spec = commit_spec(x.b.oid("b"));
    let with = |opts: DiffOptions| diff_file(&x, &spec, "f.txt", &opts).unwrap();
    let f = with(DiffOptions::default());
    assert_eq!(f.hunks.len(), 2);
    let h = &f.hunks[0].header;
    assert_eq!(
        (h.old_start, h.old_lines, h.new_start, h.new_lines),
        (1, 6, 1, 6)
    );
    let ctx0 = with(DiffOptions {
        context: Some(0),
        ..DiffOptions::default()
    });
    let h = &ctx0.hunks[0].header;
    assert_eq!(
        (h.old_start, h.old_lines, h.new_start, h.new_lines),
        (3, 1, 3, 1)
    );
    let ws = with(DiffOptions {
        ignore_whitespace: Some(IgnoreWhitespace::Change),
        ..DiffOptions::default()
    });
    assert_eq!(ws.hunks.len(), 1);
    let additions = |mode: IgnoreWhitespace| {
        summary(
            &x,
            &spec,
            &DiffOptions {
                ignore_whitespace: Some(mode),
                ..DiffOptions::default()
            },
        )
        .unwrap()
        .files
        .into_iter()
        .find(|f| f.path.as_str() == "f.txt")
        .and_then(|f| f.additions)
    };
    assert_eq!(additions(IgnoreWhitespace::All), Some(1));
    assert_eq!(additions(IgnoreWhitespace::Eol), Some(2));
    let crlf = diff_file(&x, &spec, "crlf.txt", &DiffOptions::default()).unwrap();
    assert_eq!(crlf.eol, FileEol::Crlf);
    let texts: Vec<&str> = crlf.hunks[0]
        .lines
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    assert_eq!(texts, ["a\r", "b\r", "c\r"]);
    let eof = diff_file(&x, &spec, "eof.txt", &DiffOptions::default()).unwrap();
    assert!(eof.no_newline_at_eof.old && eof.no_newline_at_eof.new);
    let last = eof.hunks[0].lines.last().unwrap();
    assert_eq!(
        (last.kind, last.text.as_str(), last.no_newline),
        (gitaverse_domain::DiffLineKind::Add, "z", Some(true))
    );
    let cut = with(DiffOptions {
        max_bytes: Some(80),
        ..DiffOptions::default()
    });
    assert!(cut.truncated);
    assert!(cut.hunks.len() < 2);
}

#[test]
fn file_is_not_found_for_a_path_outside_the_diff() {
    let x = model(rich());
    assert_eq!(
        code(diff_file(
            &x,
            &commit_spec(x.b.oid("b")),
            "docs/guide.md",
            &DiffOptions::default()
        )),
        ErrorCode::NotFound
    );
}

#[test]
fn patch_streams_selected_or_all_files_in_diff_order() {
    let x = model(rich());
    let spec = DiffSpec::Range {
        from: rev("light"),
        to: rev("HEAD"),
    };
    let (all, _) = drain(
        x.m.diff
            .patch(&x.info, &spec, &[], &DiffOptions::default(), &o()),
    );
    let paths: Vec<&str> = all.iter().map(|f| f.summary.path.as_str()).collect();
    assert_eq!(paths, ["README.md", "docs/guide.md", "src/feature.ts"]);
    let (some, _) = drain(x.m.diff.patch(
        &x.info,
        &spec,
        &[p("src/feature.ts")],
        &DiffOptions::default(),
        &o(),
    ));
    assert_eq!(some.len(), 1);
    assert_eq!(some[0].summary.path.as_str(), "src/feature.ts");
    assert_eq!(
        serde_json::to_value(&some[0].hunks[0].lines).unwrap(),
        serde_json::json!([{ "kind": "add", "text": "export const f = 1;", "newNo": 1 }])
    );
    let (_, done) = drain(x.m.diff.patch(
        &x.info,
        &DiffSpec::Stash { index: 9 },
        &[],
        &DiffOptions::default(),
        &o(),
    ));
    assert_eq!(code(done), ErrorCode::UnknownRevision);
}

#[test]
fn combined_summary_unions_files_of_several_commits() {
    let x = model(rich());
    let oids = [x.b.oid("c"), x.b.oid("f1"), x.b.oid("b")];
    let d = block_on(
        x.m.diff
            .combined_summary(&x.info, &oids, &DiffOptions::default(), &o()),
    )
    .unwrap();
    let paths: Vec<&str> = d.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["README.md", "docs/guide.md", "src/feature.ts"]);
    let zero = [Oid::parse(&"0".repeat(40)).unwrap()];
    assert_eq!(
        code(block_on(x.m.diff.combined_summary(
            &x.info,
            &zero,
            &DiffOptions::default(),
            &o()
        ))),
        ErrorCode::UnknownRevision
    );
}

// --- blob -------------------------------------------------------------------------------------

fn read_blob(
    x: &Model,
    r: &str,
    path: &str,
    max_bytes: Option<u64>,
) -> Result<gitaverse_domain::Blob> {
    block_on(x.m.blob.read(
        &x.info,
        &rev(r),
        &p(path),
        &BlobReadOptions { max_bytes },
        &o(),
    ))
}

#[test]
fn reads_content_with_the_git_blob_id_sniffed_info_and_truncation() {
    let x = model(rich());
    let blob = read_blob(&x, "HEAD", "README.md", None).unwrap();
    assert_eq!(blob.bytes, b"hello world\n");
    assert_eq!(blob.oid, blob_oid(ObjectFormat::Sha1, b"hello world\n"));
    assert_eq!(blob.size, 12);
    assert!(!blob.truncated);
    assert!(!blob.info.is_binary);
    let cut = read_blob(&x, "HEAD", "README.md", Some(5)).unwrap();
    assert_eq!(cut.bytes, b"hello");
    assert!(cut.truncated);
    assert_eq!(cut.size, 12);
    let info = block_on(x.m.blob.info(&x.info, &rev("light"), &p("README.md"), &o())).unwrap();
    assert_eq!(info.size, 6);
}

#[test]
fn not_found_for_a_missing_path_unknown_revision_for_a_bad_revision() {
    let x = model(rich());
    assert_eq!(
        code(read_blob(&x, "HEAD", "nope", None)),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(read_blob(&x, "nope", "README.md", None)),
        ErrorCode::UnknownRevision
    );
    assert_eq!(
        code(block_on(x.m.blob.info(
            &x.info,
            &rev("light"),
            &p("docs/guide.md"),
            &o()
        ))),
        ErrorCode::NotFound
    );
}

#[test]
fn ls_tree_lists_one_level_with_git_modes_types_and_ids() {
    let x = model(rich());
    let ls = |r: &str, path: Option<&str>| {
        let path = path.map(p);
        block_on(x.m.blob.ls_tree(&x.info, &rev(r), path.as_ref(), &o()))
    };
    let root = ls("HEAD", None).unwrap();
    let lines: Vec<String> = root
        .iter()
        .map(|e| {
            let kind = serde_json::to_value(e.entry_type).unwrap();
            format!("{} {} {}", e.mode, kind.as_str().unwrap(), e.path)
        })
        .collect();
    assert_eq!(
        lines,
        [
            "100644 blob README.md",
            "040000 tree docs",
            "040000 tree src"
        ]
    );
    assert_eq!(root[0].size, Some(12));
    let src = ls("HEAD", Some("src")).unwrap();
    let paths: Vec<&str> = src.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["src/feature.ts", "src/index.ts"]);
    assert_eq!(code(ls("HEAD", Some("missing"))), ErrorCode::NotFound);
    assert_eq!(code(ls("bad", None)), ErrorCode::UnknownRevision);
    // The root tree id is the commit's tree id: both computed as git does.
    let head = rev_parse(&x.m, &x.info, "HEAD").unwrap();
    let commit = block_on(x.m.log.commit(&x.info, &head, &o())).unwrap();
    assert_eq!(commit.tree.as_str().len(), 40);
}

#[test]
fn ls_tree_reports_gitlinks_and_executables() {
    let mut data = ScenarioBuilder::new()
        .commit(
            "a",
            files(&[("run.sh", "#!/bin/sh\n"), ("vendor/lib", "x")]),
        )
        .build();
    let oid = data.commits[0].oid.as_str().to_owned();
    data.modes.insert(blob_key(&oid, "run.sh"), "100755".into());
    data.modes
        .insert(blob_key(&oid, "vendor/lib"), "160000".into());
    let m = InMemoryReadModel::new(&data);
    let root = block_on(m.blob.ls_tree(&data.repo, &rev("HEAD"), None, &o())).unwrap();
    let lines: Vec<String> = root
        .iter()
        .map(|e| format!("{} {:?} {}", e.mode, e.entry_type, e.path))
        .collect();
    assert_eq!(lines, ["100755 Blob run.sh", "040000 Tree vendor"]);
    let vendor = block_on(
        m.blob
            .ls_tree(&data.repo, &rev("HEAD"), Some(&p("vendor")), &o()),
    )
    .unwrap();
    assert_eq!(
        (
            vendor[0].mode.as_str(),
            vendor[0].entry_type,
            vendor[0].path.as_str()
        ),
        (
            "160000",
            gitaverse_domain::TreeEntryType::Commit,
            "vendor/lib"
        )
    );
}

// --- history ----------------------------------------------------------------------------------

fn renamed() -> ScenarioBuilder {
    ScenarioBuilder::new()
        .commit("add", files(&[("old.txt", "v1\n")]))
        .commit("edit", files(&[("old.txt", "v2\n")]))
        .commit(
            "move",
            ScenarioCommit::new()
                .delete("old.txt")
                .file("new.txt", "v2\n"),
        )
        .commit("other", files(&[("unrelated.txt", "x\n")]))
        .commit("edit2", files(&[("new.txt", "v3\n")]))
}

fn history(
    x: &Model,
    path: &str,
    opts: &FileHistoryOptions,
) -> (
    Vec<gitaverse_domain::FileHistoryEntry>,
    Result<StreamSummary>,
) {
    drain(x.m.history.history(&x.info, &p(path), opts, &o()))
}

#[test]
fn follows_renames_on_request() {
    use FileHistoryStatus::{Added, Modified, Renamed};
    let x = model(renamed());
    let follow = FileHistoryOptions {
        follow: true,
        ..FileHistoryOptions::default()
    };
    let (followed, _) = history(&x, "new.txt", &follow);
    let got: Vec<(String, FileHistoryStatus, String, Option<String>)> = followed
        .into_iter()
        .map(|e| {
            (
                e.commit.subject,
                e.status,
                e.path.as_str().to_owned(),
                e.previous_path.map(|p| p.as_str().to_owned()),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("edit2".to_owned(), Modified, "new.txt".to_owned(), None),
            (
                "move".to_owned(),
                Renamed,
                "new.txt".to_owned(),
                Some("old.txt".to_owned())
            ),
            ("edit".to_owned(), Modified, "old.txt".to_owned(), None),
            ("add".to_owned(), Added, "old.txt".to_owned(), None),
        ]
    );
    let (plain, _) = history(&x, "new.txt", &FileHistoryOptions::default());
    let got: Vec<(String, FileHistoryStatus)> = plain
        .into_iter()
        .map(|e| (e.commit.subject, e.status))
        .collect();
    assert_eq!(
        got,
        [("edit2".to_owned(), Modified), ("move".to_owned(), Added)]
    );
}

#[test]
fn limit_skip_since_and_deletions() {
    let b = renamed().commit("rm", ScenarioCommit::new().delete("new.txt"));
    let edit = b.oid("edit");
    let x = model(b);
    let (all, _) = history(
        &x,
        "new.txt",
        &FileHistoryOptions {
            follow: true,
            skip: Some(1),
            limit: Some(2),
            since: None,
        },
    );
    let s: Vec<String> = all.into_iter().map(|e| e.commit.subject).collect();
    assert_eq!(s, ["edit2", "move"]);
    let (del, _) = history(
        &x,
        "new.txt",
        &FileHistoryOptions {
            limit: Some(1),
            ..FileHistoryOptions::default()
        },
    );
    assert_eq!(del[0].status, FileHistoryStatus::Deleted);
    let (since, _) = history(
        &x,
        "old.txt",
        &FileHistoryOptions {
            since: Some(Revspec::from(edit)),
            ..FileHistoryOptions::default()
        },
    );
    let s: Vec<String> = since.into_iter().map(|e| e.commit.subject).collect();
    assert_eq!(s, ["edit", "add"]);
    let (_, done) = history(
        &x,
        "x",
        &FileHistoryOptions {
            since: Some(rev("nope")),
            ..FileHistoryOptions::default()
        },
    );
    assert_eq!(code(done), ErrorCode::UnknownRevision);
}

#[test]
fn history_is_empty_in_an_unborn_repository() {
    let x = model(ScenarioBuilder::new());
    let (items, done) = history(&x, "a", &FileHistoryOptions::default());
    assert!(items.is_empty());
    done.unwrap();
}

// --- config -----------------------------------------------------------------------------------

#[test]
fn lists_gets_last_value_wins_case_insensitive_section_and_name() {
    let x = model(
        rich()
            .config("user.name", "Override", Some(DomainScope::Local))
            .config("remote.Origin.url", "x", None),
    );
    let get = |k: &str| block_on(x.m.config.get(&x.info, k, &o())).unwrap();
    assert_eq!(get("USER.NAME").as_deref(), Some("Override"));
    assert_eq!(get("remote.Origin.URL").as_deref(), Some("x"));
    assert_eq!(get("remote.origin.url"), None);
    assert_eq!(get("missing.key"), None);
    assert_eq!(
        block_on(x.m.config.list(Some(&x.info), &o()))
            .unwrap()
            .len(),
        4
    );
    let global: Vec<String> = block_on(x.m.config.list(None, &o()))
        .unwrap()
        .into_iter()
        .map(|e| e.key)
        .collect();
    assert_eq!(global, ["core.autocrlf"]);
}

#[test]
fn set_replaces_values_of_the_scope_unset_removes_them_both_validate_keys() {
    let x = model(rich());
    let set = |k: &str, v: &str, s: ConfigScope| block_on(x.m.config.set(&x.info, k, v, s, &o()));
    let unset = |k: &str, s: ConfigScope| block_on(x.m.config.unset(&x.info, k, s, &o()));
    set("core.editor", "vim", ConfigScope::Local).unwrap();
    set("Core.Editor", "nano", ConfigScope::Local).unwrap();
    set("core.editor", "emacs", ConfigScope::Worktree).unwrap();
    set("core.editor", "ed", ConfigScope::Global).unwrap();
    let entries: Vec<(String, DomainScope, String)> =
        block_on(x.m.config.list(Some(&x.info), &o()))
            .unwrap()
            .into_iter()
            .filter(|e| e.key.to_lowercase() == "core.editor")
            .map(|e| (e.value, e.scope, e.origin))
            .collect();
    assert_eq!(
        entries,
        [
            (
                "nano".to_owned(),
                DomainScope::Local,
                "file:/repo/.git/config".to_owned()
            ),
            (
                "emacs".to_owned(),
                DomainScope::Worktree,
                "file:/repo/.git/config.worktree".to_owned()
            ),
            (
                "ed".to_owned(),
                DomainScope::Global,
                "file:~/.gitconfig".to_owned()
            ),
        ]
    );
    unset("core.editor", ConfigScope::Worktree).unwrap();
    unset("never.set", ConfigScope::Local).unwrap();
    assert_eq!(
        block_on(x.m.config.get(&x.info, "core.editor", &o()))
            .unwrap()
            .as_deref(),
        Some("ed")
    );
    for bad in [
        "-c",
        "nodot",
        "a.",
        ".a",
        "sec.1name",
        "sec.na me\n",
        "se c.name",
    ] {
        assert_eq!(
            code(block_on(x.m.config.get(&x.info, bad, &o()))),
            ErrorCode::InvalidArgument,
            "{bad}"
        );
        assert_eq!(
            code(set(bad, "v", ConfigScope::Local)),
            ErrorCode::InvalidArgument,
            "{bad}"
        );
        assert_eq!(
            code(unset(bad, ConfigScope::Local)),
            ErrorCode::InvalidArgument,
            "{bad}"
        );
    }
}

#[test]
fn origins_use_backslashes_for_windows_repositories() {
    let mut data = ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("C:\\r".into()),
        ..ScenarioBuilderOptions::default()
    })
    .build();
    data.repo.git_dir = RepoPath::parse("C:\\r\\.git").unwrap();
    data.repo.common_dir = RepoPath::parse("C:\\r\\.git").unwrap();
    let m = InMemoryReadModel::new(&data);
    block_on(
        m.config
            .set(&data.repo, "a.b", "c", ConfigScope::Local, &o()),
    )
    .unwrap();
    let list = block_on(m.config.list(Some(&data.repo), &o())).unwrap();
    assert_eq!(list[0].origin, "file:C:\\r\\.git\\config");
}
