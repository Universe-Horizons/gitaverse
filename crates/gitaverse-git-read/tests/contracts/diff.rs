//! Contract of `DiffPort` (two-phase diffs). Port of `read/contracts/diff.contract.ts`. The
//! TS rows with ill-typed options (`stash index -1`, `context: -1`) have no Rust input:
//! `DiffSpec::Stash::index` and `DiffOptions::context` are unsigned.

use gitaverse_domain::{DiffOptions, FileDiff, FileDiffSummary, RepoRelativePath, Revspec};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{DiffParent, DiffPort, DiffSpec};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};
use serde_json::json;

use crate::support::{ReadSubject, aborted, collect, drain_ok, err_code, is_unborn, json, o, ok};

/// The maker of every case.
pub(crate) type Make = ContractMake<ReadSubject<dyn DiffPort>>;

fn path(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn none() -> DiffOptions {
    DiffOptions::default()
}

fn row(f: &FileDiffSummary) -> serde_json::Value {
    json!([
        json(&f.status),
        f.path.as_str(),
        f.orig_path.as_ref().map(RepoRelativePath::as_str),
        f.additions,
        f.deletions,
        f.binary
    ])
}

fn status_path(f: &FileDiffSummary) -> serde_json::Value {
    json!([json(&f.status), f.path.as_str()])
}

fn paths(files: &[FileDiffSummary]) -> Vec<&str> {
    files.iter().map(|f| f.path.as_str()).collect()
}

fn line_texts(f: &FileDiff) -> Vec<String> {
    f.hunks
        .iter()
        .flat_map(|h| {
            h.lines
                .iter()
                .map(|l| format!("{}:{}", json(&l.kind).as_str().unwrap(), l.text))
        })
        .collect()
}

fn commit(s: &ReadSubject<dyn DiffPort>, label: &str) -> DiffSpec {
    DiffSpec::Commit {
        oid: s.repo.oid(label),
        parent: None,
    }
}

fn range(from: &str, to: &str) -> DiffSpec {
    DiffSpec::Range {
        from: rev(from),
        to: rev(to),
    }
}

/// `%s: HEAD against itself is empty; working-tree diffs need a working tree`.
pub(crate) async fn head_against_itself_is_empty_working_tree_diffs_need_a_working_tree(
    make: &Make,
    scenario: S,
) {
    let s = make.make(scenario).await;
    let same = s
        .port
        .summary(&s.info, &range("HEAD", "HEAD"), &none(), &o())
        .await;
    if is_unborn(scenario) {
        assert_eq!(err_code(same), ErrorCode::UnknownRevision);
    } else {
        assert_eq!(json(&ok(same)), json!({ "files": [], "truncated": false }));
    }
    for spec in [DiffSpec::Worktree, DiffSpec::Index, DiffSpec::Head] {
        let r = s.port.summary(&s.info, &spec, &none(), &o()).await;
        if scenario == S::Bare {
            assert_eq!(err_code(r), ErrorCode::Unsupported);
        } else {
            assert!(!ok(r).truncated);
        }
    }
}

pub(crate) async fn commit_against_its_first_parent_a_root_commit_against_the_empty_tree(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    let c = ok(s
        .port
        .summary(&s.info, &commit(&s, "c"), &none(), &o())
        .await);
    assert!(!c.truncated);
    assert_eq!(c.files.len(), 1);
    let f = &c.files[0];
    assert_eq!(f.path.as_str(), "docs/guide.md");
    assert_eq!(json(&f.status), json!("A"));
    assert_eq!(
        (f.additions, f.deletions, f.binary),
        (Some(1), Some(0), false)
    );
    assert_eq!(f.mode_new.as_deref(), Some("100644"));
    let a = ok(s
        .port
        .summary(&s.info, &commit(&s, "a"), &none(), &o())
        .await);
    let rows: Vec<serde_json::Value> = a.files.iter().map(row).collect();
    assert_eq!(
        rows,
        [
            json!(["A", "README.md", null, 1, 0, false]),
            json!(["A", "src/index.ts", null, 1, 0, false]),
        ]
    );
}

pub(crate) async fn file_hunks_with_line_numbers_range_summaries(make: &Make) {
    let s = make.make(S::Basic).await;
    let f = ok(s
        .port
        .file(&s.info, &commit(&s, "b"), &path("README.md"), &none(), &o())
        .await);
    assert_eq!(json(&f.summary.status), json!("M"));
    assert_eq!(line_texts(&f), ["del:hello", "add:hello world"]);
    let h = &f.hunks[0].header;
    assert_eq!(
        (h.old_start, h.old_lines, h.new_start, h.new_lines),
        (1, 1, 1, 1)
    );
    assert_eq!(json(&f.eol), json!("lf"));
    assert!(!f.truncated);
    let r = ok(s
        .port
        .summary(&s.info, &range("HEAD~2", "HEAD"), &none(), &o())
        .await);
    assert_eq!(paths(&r.files), ["README.md", "docs/guide.md"]);
    assert_eq!(
        err_code(
            s.port
                .file(&s.info, &commit(&s, "b"), &path("nope.txt"), &none(), &o())
                .await
        ),
        ErrorCode::NotFound
    );
}

pub(crate) async fn a_given_parent_and_context_lines(make: &Make) {
    let s = make.make(S::Basic).await;
    let spec = DiffSpec::Commit {
        oid: s.repo.oid("c"),
        parent: Some(DiffParent::Oid(s.repo.oid("a"))),
    };
    let sum = ok(s.port.summary(&s.info, &spec, &none(), &o()).await);
    assert_eq!(paths(&sum.files), ["README.md", "docs/guide.md"]);
    let zero = DiffOptions {
        context: Some(0),
        ..DiffOptions::default()
    };
    let f = ok(s
        .port
        .file(&s.info, &spec, &path("README.md"), &zero, &o())
        .await);
    assert_eq!(line_texts(&f), ["del:hello", "add:hello world"]);
}

pub(crate) async fn dirty_tree_worktree_index_and_head_diffs(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let summary = |spec: DiffSpec| {
        let (port, info) = (&s.port, &s.info);
        async move { ok(port.summary(info, &spec, &none(), &o()).await) }
    };
    let worktree = summary(DiffSpec::Worktree).await;
    let rows: Vec<serde_json::Value> = worktree.files.iter().map(status_path).collect();
    assert_eq!(
        rows,
        [json!(["D", "deleted.txt"]), json!(["M", "tracked.txt"])]
    );
    let index = summary(DiffSpec::Index).await;
    let rows: Vec<serde_json::Value> = index.files.iter().map(status_path).collect();
    assert_eq!(
        rows,
        [
            json!(["A", "added.txt"]),
            json!(["D", "gone.txt"]),
            json!(["M", "staged.txt"])
        ]
    );
    let head = summary(DiffSpec::Head).await;
    let rows: Vec<serde_json::Value> = head.files.iter().map(status_path).collect();
    assert_eq!(
        rows,
        [
            json!(["A", "added.txt"]),
            json!(["D", "deleted.txt"]),
            json!(["D", "gone.txt"]),
            json!(["M", "staged.txt"]),
            json!(["M", "tracked.txt"]),
        ]
    );
    let tracked = ok(s
        .port
        .file(
            &s.info,
            &DiffSpec::Worktree,
            &path("tracked.txt"),
            &none(),
            &o(),
        )
        .await);
    assert_eq!(line_texts(&tracked), ["context:one", "add:unstaged change"]);
    let vs = summary(DiffSpec::CommitVsWorktree {
        oid: s.repo.oid("a"),
    })
    .await;
    assert!(paths(&vs.files).contains(&"tracked.txt"));
}

pub(crate) async fn renames_detected_by_default_paired_in_file_diffs_off_on_request(make: &Make) {
    let s = make.make(S::Renames).await;
    let b = ok(s
        .port
        .summary(&s.info, &commit(&s, "b"), &none(), &o())
        .await);
    let rows: Vec<serde_json::Value> = b
        .files
        .iter()
        .map(|f| {
            json!([
                json(&f.status),
                f.orig_path.as_ref().map(RepoRelativePath::as_str),
                f.path.as_str(),
                f.similarity
            ])
        })
        .collect();
    assert_eq!(rows, [json!(["R", "old-name.txt", "new-name.txt", 100])]);
    let f = ok(s
        .port
        .file(
            &s.info,
            &commit(&s, "b"),
            &path("new-name.txt"),
            &none(),
            &o(),
        )
        .await);
    assert_eq!(json(&f.summary.status), json!("R"));
    assert_eq!(
        f.summary.orig_path.as_ref().map(RepoRelativePath::as_str),
        Some("old-name.txt")
    );
    assert!(f.hunks.is_empty());
    let no_renames = DiffOptions {
        renames: Some(false),
        ..DiffOptions::default()
    };
    let off = ok(s
        .port
        .summary(&s.info, &commit(&s, "b"), &no_renames, &o())
        .await);
    let rows: Vec<serde_json::Value> = off.files.iter().map(status_path).collect();
    assert_eq!(
        rows,
        [json!(["A", "new-name.txt"]), json!(["D", "old-name.txt"])]
    );
    let dir = ok(s
        .port
        .summary(&s.info, &commit(&s, "c"), &none(), &o())
        .await);
    let rows: Vec<serde_json::Value> = dir
        .files
        .iter()
        .map(|f| {
            json!([
                json(&f.status),
                f.orig_path.as_ref().map(RepoRelativePath::as_str),
                f.path.as_str()
            ])
        })
        .collect();
    assert_eq!(
        rows,
        [
            json!(["R", "dir/one.txt", "renamed-dir/one.txt"]),
            json!(["R", "dir/two.txt", "renamed-dir/two.txt"]),
        ]
    );
}

pub(crate) async fn binary_files_have_no_counts_and_no_hunks(make: &Make) {
    let s = make.make(S::Binary).await;
    let b = ok(s
        .port
        .summary(&s.info, &commit(&s, "b"), &none(), &o())
        .await);
    let rows: Vec<serde_json::Value> = b.files.iter().map(row).collect();
    assert_eq!(rows, [json!(["M", "image.png", null, null, null, true])]);
    let f = ok(s
        .port
        .file(&s.info, &commit(&s, "b"), &path("image.png"), &none(), &o())
        .await);
    assert!(f.summary.binary);
    assert!(f.hunks.is_empty());
}

pub(crate) async fn unicode_and_space_paths_round_trip_through_summaries_and_patches(make: &Make) {
    let s = make.make(S::UnicodePaths).await;
    let a = ok(s
        .port
        .summary(&s.info, &commit(&s, "a"), &none(), &o())
        .await);
    let mut got: Vec<&str> = paths(&a.files);
    got.sort_unstable();
    let mut expected = vec![
        "apostrophe'and#hash.txt",
        "café.txt",
        "emoji-😀.txt",
        "with space/file name.txt",
        "[glob]{set}.txt",
        "日本語/ファイル.md",
    ];
    expected.sort_unstable();
    assert_eq!(got, expected);
    for f in &a.files {
        let d = ok(s
            .port
            .file(&s.info, &commit(&s, "a"), &f.path, &none(), &o())
            .await);
        assert_eq!(d.summary.path, f.path);
        assert_eq!(json(&d.summary.status), json!("A"));
    }
    let patches = drain_ok(s.port.patch(&s.info, &commit(&s, "a"), &[], &none(), &o())).await;
    assert_eq!(patches.len(), 6);
}

pub(crate) async fn crlf_content_keeps_its_line_endings(make: &Make) {
    let s = make.make(S::Crlf).await;
    let w = ok(s
        .port
        .file(
            &s.info,
            &commit(&s, "a"),
            &path("windows.txt"),
            &none(),
            &o(),
        )
        .await);
    assert_eq!(json(&w.eol), json!("crlf"));
    assert_eq!(line_texts(&w), ["add:one\r", "add:two\r", "add:three\r"]);
    let m = ok(s
        .port
        .file(&s.info, &commit(&s, "a"), &path("mixed.txt"), &none(), &o())
        .await);
    assert_eq!(json(&m.eol), json!("mixed"));
}

pub(crate) async fn max_bytes_truncates_a_file_diff_but_still_counts_its_lines(make: &Make) {
    let s = make.make(S::Renames).await;
    let opts = DiffOptions {
        max_bytes: Some(10),
        ..DiffOptions::default()
    };
    let f = ok(s
        .port
        .file(
            &s.info,
            &commit(&s, "a"),
            &path("old-name.txt"),
            &opts,
            &o(),
        )
        .await);
    assert!(f.truncated);
    assert_eq!(f.summary.additions, Some(10));
}

pub(crate) async fn patch_streams_the_requested_files_in_diff_order(make: &Make) {
    let s = make.make(S::Basic).await;
    let spec = range("HEAD~2", "HEAD");
    let all = drain_ok(s.port.patch(&s.info, &spec, &[], &none(), &o())).await;
    let got: Vec<&str> = all.iter().map(|f| f.summary.path.as_str()).collect();
    assert_eq!(got, ["README.md", "docs/guide.md"]);
    let one = drain_ok(
        s.port
            .patch(&s.info, &spec, &[path("docs/guide.md")], &none(), &o()),
    )
    .await;
    let got: Vec<&str> = one.iter().map(|f| f.summary.path.as_str()).collect();
    assert_eq!(got, ["docs/guide.md"]);
    let none_found = drain_ok(s.port.patch(&s.info, &spec, &[path("nope")], &none(), &o())).await;
    assert!(none_found.is_empty());
}

pub(crate) async fn merges_first_parent_by_default_every_parent_with_all_combined_summary(
    make: &Make,
) {
    let s = make.make(S::Octopus).await;
    let first = ok(s
        .port
        .summary(&s.info, &commit(&s, "octopus"), &none(), &o())
        .await);
    assert_eq!(paths(&first.files), ["one.txt", "three.txt", "two.txt"]);
    let all_spec = DiffSpec::Commit {
        oid: s.repo.oid("octopus"),
        parent: Some(DiffParent::All),
    };
    let all = ok(s.port.summary(&s.info, &all_spec, &none(), &o()).await);
    // Every file of the octopus merge comes from exactly one side: none differs from all parents.
    assert!(all.files.is_empty());
    let combined = ok(s
        .port
        .combined_summary(&s.info, &[s.repo.oid("octopus")], &none(), &o())
        .await);
    assert_eq!(paths(&combined.files), ["one.txt", "three.txt", "two.txt"]);
    let multi = ok(s
        .port
        .combined_summary(
            &s.info,
            &[s.repo.oid("b2"), s.repo.oid("m"), s.repo.oid("b1")],
            &none(),
            &o(),
        )
        .await);
    assert_eq!(paths(&multi.files), ["main.txt", "one.txt", "two.txt"]);
    let empty = ok(s.port.combined_summary(&s.info, &[], &none(), &o()).await);
    assert!(empty.files.is_empty());
}

pub(crate) async fn conflict_unmerged_paths_appear_in_worktree_and_index_diffs(make: &Make) {
    let s = make.make(S::Conflict).await;
    let w = ok(s
        .port
        .summary(&s.info, &DiffSpec::Worktree, &none(), &o())
        .await);
    assert!(
        w.files
            .iter()
            .any(|f| f.path.as_str() == "conflict.txt" && json(&f.status) == json!("U"))
    );
    let f = ok(s
        .port
        .file(
            &s.info,
            &DiffSpec::Worktree,
            &path("conflict.txt"),
            &none(),
            &o(),
        )
        .await);
    assert_eq!(f.summary.path.as_str(), "conflict.txt");
    let i = ok(s
        .port
        .summary(&s.info, &DiffSpec::Index, &none(), &o())
        .await);
    let rows: Vec<serde_json::Value> = i.files.iter().map(status_path).collect();
    assert_eq!(rows, [json!(["U", "conflict.txt"])]);
}

pub(crate) async fn an_unborn_head_diffs_against_the_empty_tree(make: &Make) {
    let s = make.make(S::Empty).await;
    assert!(
        ok(s.port
            .summary(&s.info, &DiffSpec::Head, &none(), &o())
            .await)
        .files
        .is_empty()
    );
    assert!(
        ok(s.port
            .summary(&s.info, &DiffSpec::Index, &none(), &o())
            .await)
        .files
        .is_empty()
    );
}

pub(crate) async fn errors_unknown_revisions_stash_entries_and_invalid_options(make: &Make) {
    let s = make.make(S::Basic).await;
    assert_eq!(
        err_code(
            s.port
                .summary(&s.info, &range("nope", "HEAD"), &none(), &o())
                .await
        ),
        ErrorCode::UnknownRevision
    );
    assert_eq!(
        err_code(
            s.port
                .summary(&s.info, &DiffSpec::Stash { index: 0 }, &none(), &o())
                .await
        ),
        ErrorCode::UnknownRevision
    );
    let (_, done) = collect(
        s.port
            .patch(&s.info, &range("nope", "HEAD"), &[], &none(), &o()),
    )
    .await;
    assert_eq!(err_code(done), ErrorCode::UnknownRevision);
}

pub(crate) async fn an_aborted_signal_is_cancelled(make: &Make) {
    let s = make.make(S::Basic).await;
    let c = aborted();
    let spec = commit(&s, "b");
    assert_eq!(
        err_code(s.port.summary(&s.info, &spec, &none(), &c).await),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(
            s.port
                .file(&s.info, &spec, &path("README.md"), &none(), &c)
                .await
        ),
        ErrorCode::Cancelled
    );
    let (_, done) = collect(s.port.patch(&s.info, &spec, &[], &none(), &c)).await;
    assert_eq!(err_code(done), ErrorCode::Cancelled);
}
