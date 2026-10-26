//! Contract of `StatusPort` (porcelain v2 status plus operation state). Port of
//! `read/contracts/status.contract.ts`. The TS row with an unknown untracked mode (`'some' as
//! 'all'`) has no Rust input: `UntrackedMode` is an enum.

use gitaverse_domain::{HeadKind, StatusEntry, UntrackedMode};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{Pathspec, StatusOptions, StatusPort};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};
use serde_json::json;

use crate::support::{ReadSubject, aborted, err_code, json, o, ok};

/// The maker of every case.
pub(crate) type Make = ContractMake<ReadSubject<dyn StatusPort>>;

fn brief(e: &StatusEntry) -> String {
    format!("{}{} {}", e.index.as_char(), e.worktree.as_char(), e.path)
}

fn opts(untracked: UntrackedMode) -> StatusOptions {
    StatusOptions {
        untracked,
        ignored: false,
        paths: Vec::new(),
    }
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

fn strings(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| (*s).to_owned()).collect()
}

/// `%s: status matches HEAD and the operation state`.
pub(crate) async fn status_matches_head_and_the_operation_state(make: &Make, scenario: S) {
    let s = make.make(scenario).await;
    let r = s
        .port
        .status(&s.info, &opts(UntrackedMode::All), &o())
        .await;
    if scenario == S::Bare {
        assert_eq!(err_code(r), ErrorCode::Unsupported);
        return;
    }
    let st = ok(r);
    assert_eq!(st.untracked_mode, UntrackedMode::All);
    assert!(!st.truncated);
    let expected_kind = if scenario == S::Conflict {
        "merge"
    } else {
        "none"
    };
    assert_eq!(json(&st.operation)["kind"], json!(expected_kind));
    match scenario {
        S::Empty => assert_eq!(
            json(&st.head),
            json!({ "kind": "unborn", "ref": "refs/heads/main" })
        ),
        S::Detached => assert_eq!(st.head.kind, HeadKind::Detached),
        _ => assert_eq!(st.head.kind, HeadKind::Branch),
    }
    let clean = [
        S::Basic,
        S::Detached,
        S::Sha256,
        S::UnicodePaths,
        S::Crlf,
        S::Octopus,
        S::Orphan,
        S::LargeTags,
        S::HooksReject,
        S::IndexLocked,
        S::Binary,
        S::Renames,
        S::Shallow,
        S::Empty,
        S::TrackedBranch,
        S::Submodules,
        S::Worktrees,
    ];
    if clean.contains(&scenario) {
        assert!(
            st.entries.is_empty(),
            "{:?}",
            st.entries.iter().map(brief).collect::<Vec<_>>()
        );
    }
}

pub(crate) async fn dirty_tree_every_kind_of_change_untracked_and_ignored_files(make: &Make) {
    let s = make.make(S::DirtyTree).await;
    let all = ok(s
        .port
        .status(
            &s.info,
            &StatusOptions {
                ignored: true,
                ..opts(UntrackedMode::All)
            },
            &o(),
        )
        .await);
    assert_eq!(
        sorted(all.entries.iter().map(brief).collect()),
        sorted(strings(&[
            "A. added.txt",
            "D. gone.txt",
            ".D deleted.txt",
            "M. staged.txt",
            ".M tracked.txt",
            "?? .gitignore",
            "?? untracked.txt",
            "!! ignored.log",
        ]))
    );
    let no_untracked = ok(s.port.status(&s.info, &opts(UntrackedMode::No), &o()).await);
    assert_eq!(no_untracked.untracked_mode, UntrackedMode::No);
    assert_eq!(
        sorted(no_untracked.entries.iter().map(brief).collect()),
        sorted(strings(&[
            "A. added.txt",
            "D. gone.txt",
            ".D deleted.txt",
            "M. staged.txt",
            ".M tracked.txt",
        ]))
    );
    let scoped = ok(s
        .port
        .status(
            &s.info,
            &StatusOptions {
                paths: vec![Pathspec::new("tracked.txt")],
                ..opts(UntrackedMode::All)
            },
            &o(),
        )
        .await);
    let got: Vec<String> = scoped.entries.iter().map(brief).collect();
    assert_eq!(got, [".M tracked.txt"]);
    let modes = &all
        .entries
        .iter()
        .find(|e| e.path.as_str() == "tracked.txt")
        .unwrap()
        .modes;
    assert_eq!(
        json(modes),
        json!({ "head": "100644", "index": "100644", "worktree": "100644" })
    );
}

pub(crate) async fn conflict_an_unmerged_entry_with_its_conflict_kind_and_the_merge_in_progress(
    make: &Make,
) {
    let s = make.make(S::Conflict).await;
    let st = ok(s
        .port
        .status(&s.info, &opts(UntrackedMode::Normal), &o())
        .await);
    let rows: Vec<serde_json::Value> = st
        .entries
        .iter()
        .map(|e| json!([e.path.as_str(), json(&e.conflict)]))
        .collect();
    assert_eq!(rows, [json!(["conflict.txt", "bothModified"])]);
    assert_eq!(
        json(&st.operation),
        json!({ "kind": "merge", "heads": [s.repo.oid("conflict-theirs").as_str()] })
    );
}

pub(crate) async fn tracked_branch_upstream_with_ahead_behind(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let st = ok(s
        .port
        .status(&s.info, &opts(UntrackedMode::All), &o())
        .await);
    assert_eq!(
        json(&st.upstream),
        json!({ "ref": "refs/remotes/origin/main", "ahead": 1, "behind": 0 })
    );
    assert_eq!(
        json(&st.head),
        json!({ "kind": "branch", "ref": "refs/heads/main", "oid": s.repo.oid("c").as_str() })
    );
}

pub(crate) async fn index_locked_status_still_reads_while_index_lock_is_held(make: &Make) {
    let s = make.make(S::IndexLocked).await;
    let st = ok(s
        .port
        .status(&s.info, &opts(UntrackedMode::All), &o())
        .await);
    assert_eq!(st.head.kind, HeadKind::Branch);
}

pub(crate) async fn an_unknown_untracked_mode_is_invalid_argument_an_aborted_signal_is_cancelled(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    assert_eq!(
        err_code(
            s.port
                .status(&s.info, &opts(UntrackedMode::All), &aborted())
                .await
        ),
        ErrorCode::Cancelled
    );
}
