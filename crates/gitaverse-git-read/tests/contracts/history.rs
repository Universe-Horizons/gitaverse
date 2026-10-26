//! Contract of `FileHistoryPort`. Port of `read/contracts/history.contract.ts`. The TS row
//! `limit: 1.5` has no Rust input (`u32`).

use gitaverse_domain::{FileHistoryEntry, FileHistoryStatus, RepoRelativePath, Revspec};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{FileHistoryOptions, FileHistoryPort};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};
use serde_json::json;

use crate::support::{
    ReadSubject, aborted, collect, drain_ok, err_code, hex_length, is_unborn, json, o,
};

/// The maker of every case.
pub(crate) type Make = ContractMake<ReadSubject<dyn FileHistoryPort>>;

fn path(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn follow() -> FileHistoryOptions {
    FileHistoryOptions {
        follow: true,
        ..FileHistoryOptions::default()
    }
}

fn plain() -> FileHistoryOptions {
    FileHistoryOptions::default()
}

async fn history(
    s: &ReadSubject<dyn FileHistoryPort>,
    p: &str,
    opts: FileHistoryOptions,
) -> Vec<FileHistoryEntry> {
    drain_ok(s.port.history(&s.info, &path(p), &opts, &o())).await
}

fn subjects(h: &[FileHistoryEntry]) -> Vec<&str> {
    h.iter().map(|e| e.commit.subject.as_str()).collect()
}

/// `%s: README.md has a well-formed history`.
pub(crate) async fn readme_has_a_well_formed_history(make: &Make, scenario: S) {
    let s = make.make(scenario).await;
    let h = history(&s, "README.md", follow()).await;
    if is_unborn(scenario) {
        assert!(h.is_empty());
        return;
    }
    let times: Vec<i64> = h.iter().map(|e| e.commit.author.time).collect();
    // Newest first: fixture dates increase with every commit.
    let mut sorted = times.clone();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    assert_eq!(sorted, times);
    for e in &h {
        assert_eq!(e.commit.oid.as_str().len(), hex_length(&s.info));
        assert!(matches!(
            e.status,
            FileHistoryStatus::Added
                | FileHistoryStatus::Modified
                | FileHistoryStatus::Deleted
                | FileHistoryStatus::Renamed
                | FileHistoryStatus::Copied
                | FileHistoryStatus::TypeChanged
        ));
        assert_eq!(e.path.as_str(), "README.md");
        assert_eq!(e.previous_path, None);
    }
}

pub(crate) async fn lists_the_commits_that_touched_a_file_newest_first(make: &Make) {
    let s = make.make(S::Basic).await;
    let h = history(&s, "README.md", plain()).await;
    let rows: Vec<serde_json::Value> = h
        .iter()
        .map(|e| json!([e.commit.subject, json(&e.status), e.path.as_str()]))
        .collect();
    assert_eq!(
        rows,
        [
            json!(["b", "M", "README.md"]),
            json!(["a", "A", "README.md"])
        ]
    );
    assert_eq!(h[0].commit.oid, s.repo.oid("b"));
    assert_eq!(h[0].commit.parents, [s.repo.oid("a")]);
    assert_eq!(
        (
            h[0].commit.author.name.as_str(),
            h[0].commit.author.email.as_str()
        ),
        ("Fixture User", "fixture@example.com")
    );
}

pub(crate) async fn follows_a_rename_to_the_old_name_without_follow_the_history_stops_there(
    make: &Make,
) {
    let s = make.make(S::Renames).await;
    let followed = history(&s, "new-name.txt", follow()).await;
    let rows: Vec<serde_json::Value> = followed
        .iter()
        .map(|e| {
            json!([
                e.commit.subject,
                json(&e.status),
                e.path.as_str(),
                e.previous_path.as_ref().map(RepoRelativePath::as_str)
            ])
        })
        .collect();
    assert_eq!(
        rows,
        [
            json!(["rename file", "R", "new-name.txt", "old-name.txt"]),
            json!(["a", "A", "old-name.txt", null]),
        ]
    );
    assert_eq!(
        subjects(&history(&s, "new-name.txt", plain()).await),
        ["rename file"]
    );
    let dir = history(&s, "renamed-dir/one.txt", follow()).await;
    let rows: Vec<serde_json::Value> = dir
        .iter()
        .map(|e| json!([json(&e.status), e.path.as_str()]))
        .collect();
    assert_eq!(
        rows,
        [
            json!(["R", "renamed-dir/one.txt"]),
            json!(["A", "dir/one.txt"])
        ]
    );
}

pub(crate) async fn limit_skip_and_a_start_revision(make: &Make) {
    let s = make.make(S::Basic).await;
    let limited = FileHistoryOptions {
        limit: Some(1),
        ..follow()
    };
    assert_eq!(subjects(&history(&s, "README.md", limited).await), ["b"]);
    let skipped = FileHistoryOptions {
        skip: Some(1),
        ..follow()
    };
    assert_eq!(subjects(&history(&s, "README.md", skipped).await), ["a"]);
    let since = FileHistoryOptions {
        since: Some(Revspec::parse("HEAD~2").unwrap()),
        ..plain()
    };
    assert_eq!(subjects(&history(&s, "README.md", since).await), ["a"]);
}

pub(crate) async fn unicode_paths_an_untouched_path_has_no_history_unborn_head_is_empty(
    make: &Make,
) {
    let s = make.make(S::UnicodePaths).await;
    assert_eq!(
        subjects(&history(&s, "café.txt", follow()).await),
        ["b", "a"]
    );
    assert_eq!(
        subjects(&history(&s, "with space/file name.txt", plain()).await),
        ["a"]
    );
    assert!(history(&s, "nope.txt", plain()).await.is_empty());
    let empty = make.make(S::Empty).await;
    assert!(history(&empty, "x", follow()).await.is_empty());
}

pub(crate) async fn octopus_merge_commits_without_a_name_status_entry_are_skipped(make: &Make) {
    let s = make.make(S::Octopus).await;
    assert_eq!(subjects(&history(&s, "one.txt", plain()).await), ["b1"]);
}

pub(crate) async fn errors_unknown_start_revision_invalid_limit_aborted_signal(make: &Make) {
    let s = make.make(S::Basic).await;
    let unknown = FileHistoryOptions {
        since: Some(Revspec::parse("nope").unwrap()),
        ..plain()
    };
    let (_, done) = collect(s.port.history(&s.info, &path("README.md"), &unknown, &o())).await;
    assert_eq!(err_code(done), ErrorCode::UnknownRevision);
    let (_, done) = collect(
        s.port
            .history(&s.info, &path("README.md"), &follow(), &aborted()),
    )
    .await;
    assert_eq!(err_code(done), ErrorCode::Cancelled);
}
