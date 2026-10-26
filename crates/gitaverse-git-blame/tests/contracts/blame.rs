//! Contract of `BlamePort` (port-generic: only domain, kernel, ports and the testing harness).
//! Port of `blame/contracts/blame.contract.ts`.
//!
//! A binding provides a [`ContractMake`] of [`BlameSubject`]: the port, the repository it is
//! pointed at, and the scenario's commit labels. Cases are `async fn(&Make)`; the sweep case
//! takes the scenario too (TS `it.each(scenarios)`).

use std::rc::Rc;
use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_domain::{ObjectFormat, Oid, RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Result, ResultStream, StreamSummary,
};
use gitaverse_ports::{BlameHunk, BlameOptions, BlamePort, BlamePrevious};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S, ContractSubject};

/// The scenario's commit labels (TS `subject.oid(label)`).
pub(crate) trait Labels {
    /// The object id of a commit label.
    fn oid(&self, label: &str) -> Oid;
}

/// What a binding's factory returns (TS `BlameSubject`).
pub(crate) type BlameSubject = ContractSubject<Arc<dyn BlamePort>, Rc<dyn Labels>>;

/// The maker of every case.
pub(crate) type Make = ContractMake<BlameSubject>;

/// The scenarios of the sweep case.
pub(crate) const SCENARIOS: [S; 14] = [
    S::Basic,
    S::TrackedBranch,
    S::Detached,
    S::Bare,
    S::Shallow,
    S::Worktrees,
    S::Sha256,
    S::UnicodePaths,
    S::Crlf,
    S::Octopus,
    S::Orphan,
    S::Binary,
    S::Renames,
    S::Empty,
];

fn path(p: &str) -> RepoRelativePath {
    RepoRelativePath::parse(p).unwrap()
}

fn rev(r: &str) -> Revspec {
    Revspec::parse(r).unwrap()
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn blame(s: &BlameSubject, r: &str, p: &str, opts: BlameOptions) -> ResultStream<BlameHunk> {
    s.port.blame(&s.info, &rev(r), &path(p), &opts, &o())
}

async fn collect(mut s: ResultStream<BlameHunk>) -> (Vec<BlameHunk>, Result<StreamSummary>) {
    let mut items = Vec::new();
    while let Some(h) = s.next().await {
        items.push(h);
    }
    let completion = s.completion().await;
    (items, completion)
}

async fn hunks_of(s: ResultStream<BlameHunk>) -> Vec<BlameHunk> {
    let (items, completion) = collect(s).await;
    let summary = completion.unwrap_or_else(|e| panic!("blame failed: {}", e.code()));
    assert_eq!(
        summary,
        StreamSummary {
            count: u64::try_from(items.len()).unwrap(),
            partial: false
        }
    );
    items
}

fn error_of(r: Result<StreamSummary>) -> AppError {
    match r {
        Ok(v) => panic!("expected an error, got {v:?}"),
        Err(e) => e,
    }
}

/// Hunks cover lines 1..n exactly once, in order, with consistent counts.
fn expect_well_formed(hunks: &[BlameHunk], info: &RepositoryInfo) {
    let mut next = 1;
    let len = match info.object_format {
        ObjectFormat::Sha1 => 40,
        ObjectFormat::Sha256 => 64,
    };
    for h in hunks {
        assert_eq!(h.final_start, next);
        assert!(h.line_count >= 1);
        assert_eq!(h.lines.len(), h.line_count as usize);
        assert!(h.orig_start >= 1);
        assert_eq!(h.oid.as_str().len(), len);
        assert!(h.author.time > 0);
        assert!(h.committer.time > 0);
        assert!(!h.path.as_str().is_empty());
        assert!(h.previous.is_none() || !h.boundary);
        next += h.line_count;
    }
}

fn lines(hunks: &[BlameHunk]) -> Vec<String> {
    hunks.iter().flat_map(|h| h.lines.clone()).collect()
}

/// `%s: README.md blames to a well-formed cover or fails cleanly`.
pub(crate) async fn readme_blames_to_a_well_formed_cover_or_fails_cleanly(
    make: &Make,
    scenario: S,
) {
    let s = make.make(scenario).await;
    let (items, completion) =
        collect(blame(&s, "HEAD", "README.md", BlameOptions::default())).await;
    match completion {
        Ok(_) => expect_well_formed(&items, &s.info),
        Err(e) => {
            assert!(items.is_empty());
            assert!(
                matches!(e.code(), ErrorCode::NotFound | ErrorCode::UnknownRevision),
                "{scenario}: {}",
                e.code()
            );
        }
    }
}

pub(crate) async fn attributes_a_changed_line_to_the_commit_that_changed_it(make: &Make) {
    let s = make.make(S::Basic).await;
    let head = hunks_of(blame(&s, "HEAD", "README.md", BlameOptions::default())).await;
    assert_eq!(head.len(), 1);
    let h = &head[0];
    assert_eq!(h.oid, s.repo.oid("b"));
    assert_eq!((h.final_start, h.line_count), (1, 1));
    assert_eq!(h.summary, "b");
    assert!(!h.boundary);
    assert_eq!(h.lines, ["hello world"]);
    assert_eq!(h.path, "README.md");
    assert_eq!(
        (h.author.name.as_str(), h.author.email.as_str()),
        ("Fixture User", "fixture@example.com")
    );
    assert_eq!(
        h.previous,
        Some(BlamePrevious {
            oid: s.repo.oid("a"),
            path: path("README.md")
        })
    );
    let untouched = hunks_of(blame(&s, "HEAD", "src/index.ts", BlameOptions::default())).await;
    let u = &untouched[0];
    assert_eq!(u.oid, s.repo.oid("a"));
    assert!(u.boundary);
    assert_eq!(u.lines, ["export {};"]);
    assert_eq!(u.previous, None);
}

pub(crate) async fn blames_an_older_revision_branch_ancestor_expression_full_id(make: &Make) {
    let s = make.make(S::Basic).await;
    let a = s.repo.oid("a");
    for r in ["HEAD~2", a.as_str(), "feature~1"] {
        let h = hunks_of(blame(&s, r, "README.md", BlameOptions::default())).await;
        let shape: Vec<(Oid, Vec<String>)> = h.into_iter().map(|x| (x.oid, x.lines)).collect();
        assert_eq!(shape, [(a.clone(), vec!["hello".to_owned()])], "{r}");
    }
    let on_feature = hunks_of(blame(&s, "feature", "README.md", BlameOptions::default())).await;
    assert_eq!(on_feature[0].oid, s.repo.oid("b"));
}

pub(crate) async fn follows_renames_hunks_carry_the_file_name_at_their_commit(make: &Make) {
    let s = make.make(S::Renames).await;
    let a = s.repo.oid("a");
    let file = hunks_of(blame(&s, "HEAD", "new-name.txt", BlameOptions::default())).await;
    assert!(file.iter().all(|h| h.oid == a && h.path == "old-name.txt"));
    assert_eq!(file.iter().map(|h| h.line_count).sum::<u32>(), 10);
    let dir = hunks_of(blame(
        &s,
        "HEAD",
        "renamed-dir/one.txt",
        BlameOptions::default(),
    ))
    .await;
    assert!(dir.iter().all(|h| h.oid == a && h.path == "dir/one.txt"));
}

pub(crate) async fn unicode_and_spaced_paths(make: &Make) {
    let s = make.make(S::UnicodePaths).await;
    let cafe = hunks_of(blame(&s, "HEAD", "café.txt", BlameOptions::default())).await;
    assert_eq!(cafe[0].oid, s.repo.oid("b"));
    assert_eq!(cafe[0].lines, ["accent changed"]);
    assert_eq!(cafe[0].path, "café.txt");
    for p in [
        "日本語/ファイル.md",
        "with space/file name.txt",
        "[glob]{set}.txt",
        "emoji-😀.txt",
    ] {
        let h = hunks_of(blame(&s, "HEAD", p, BlameOptions::default())).await;
        assert_eq!(h[0].oid, s.repo.oid("a"), "{p}");
        assert_eq!(h[0].path, p);
    }
}

pub(crate) async fn keeps_the_cr_of_crlf_files(make: &Make) {
    let s = make.make(S::Crlf).await;
    let win = hunks_of(blame(&s, "HEAD", "windows.txt", BlameOptions::default())).await;
    assert_eq!(lines(&win), ["one\r", "two\r", "three\r"]);
    let mixed = hunks_of(blame(&s, "HEAD", "mixed.txt", BlameOptions::default())).await;
    assert_eq!(lines(&mixed), ["one\r", "two", "three\r"]);
}

pub(crate) async fn sha256_repositories_report_64_digit_ids(make: &Make) {
    let s = make.make(S::Sha256).await;
    let h = hunks_of(blame(&s, "HEAD", "README.md", BlameOptions::default())).await;
    assert_eq!(h[0].oid, s.repo.oid("b"));
    assert_eq!(h[0].oid.as_str().len(), 64);
}

pub(crate) async fn a_shallow_boundary_is_reported_as_boundary(make: &Make) {
    let s = make.make(S::Shallow).await;
    let head = hunks_of(blame(&s, "HEAD", "f.txt", BlameOptions::default())).await;
    assert_eq!(head.len(), 1);
    assert_eq!(head[0].oid, s.repo.oid("s5"));
    assert!(!head[0].boundary);
    assert_eq!(head[0].lines, ["rev 5"]);
    let edge = hunks_of(blame(&s, "HEAD~1", "f.txt", BlameOptions::default())).await;
    assert_eq!(edge[0].oid, s.repo.oid("s4"));
    assert!(edge[0].boundary);
    assert_eq!(edge[0].lines, ["rev 4"]);
}

pub(crate) async fn works_in_a_bare_repository(make: &Make) {
    let s = make.make(S::Bare).await;
    let (_, completion) = collect(blame(&s, "HEAD", "README.md", BlameOptions::default())).await;
    if let Err(e) = completion {
        assert_eq!(e.code(), ErrorCode::NotFound);
    }
}

pub(crate) async fn options_do_not_change_coverage_of_a_plain_file(make: &Make) {
    let s = make.make(S::Basic).await;
    let base = hunks_of(blame(&s, "HEAD", "README.md", BlameOptions::default())).await;
    let all = hunks_of(blame(
        &s,
        "HEAD",
        "README.md",
        BlameOptions {
            ignore_whitespace: true,
            moves: true,
            copies: true,
        },
    ))
    .await;
    assert_eq!(all, base);
}

pub(crate) async fn errors_missing_path_unborn_head_unknown_revision_directory_aborted_signal(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    let d = BlameOptions::default();
    let (items, done) = collect(blame(&s, "HEAD", "nope.txt", d)).await;
    assert!(items.is_empty());
    assert_eq!(error_of(done).code(), ErrorCode::NotFound);
    let (_, done) = collect(blame(&s, "no-such-rev", "README.md", d)).await;
    assert_eq!(error_of(done).code(), ErrorCode::UnknownRevision);
    let (_, done) = collect(blame(&s, "HEAD", "src", d)).await;
    assert!(done.is_err());
    let empty = make.make(S::Empty).await;
    let (_, done) = collect(blame(&empty, "HEAD", "x", d)).await;
    assert!(done.is_err());
    let token = CancellationToken::new();
    token.cancel();
    let aborted = s.port.blame(
        &s.info,
        &rev("HEAD"),
        &path("README.md"),
        &d,
        &CallOptions::with_cancel(token),
    );
    let (_, done) = collect(aborted).await;
    assert_eq!(error_of(done).code(), ErrorCode::Cancelled);
}

pub(crate) async fn a_path_that_is_a_hostile_option_is_just_a_missing_file(make: &Make) {
    let s = make.make(S::Basic).await;
    for p in ["--output=/dev/null", "-p", ":(top)README.md", "*"] {
        let (_, done) = collect(blame(&s, "HEAD", p, BlameOptions::default())).await;
        assert_eq!(error_of(done).code(), ErrorCode::NotFound, "{p}");
    }
}

pub(crate) async fn cancel_ends_the_stream_with_cancelled(make: &Make) {
    let s = make.make(S::Basic).await;
    let stream = blame(&s, "HEAD", "README.md", BlameOptions::default());
    stream.cancel();
    let (_, done) = collect(stream).await;
    assert_eq!(error_of(done).code(), ErrorCode::Cancelled);
}
