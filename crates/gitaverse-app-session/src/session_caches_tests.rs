//! Port of `session/session-caches.test.ts`.

use std::cell::Cell;
use std::pin::Pin;
use std::rc::Rc;

use futures_lite::future::{block_on, poll_once, zip};
use gitaverse_domain::{
    BlobInfo, DiffLine, DiffLineKind, DiffStatus, FileDiffSummary, FileEol, HeadKind, HeadState,
    Hunk, HunkHeader, NoNewlineAtEof, RefName, RefObjectType, RepoRelativePath,
};
use gitaverse_kernel::{AppError, ByteBudget, ErrorCode, Message};

use super::*;
use crate::test_harness::scenario;

fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

fn reference(name: &str) -> Ref {
    Ref {
        name: RefName::parse(name).unwrap(),
        oid: oid('a'),
        object_type: RefObjectType::Commit,
        peeled: None,
        is_head: false,
        upstream: None,
        upstream_remote: None,
        track: None,
        worktree_path: None,
        annotation: None,
        ahead_behind_head: None,
    }
}

fn status(n: u32) -> WorkingTreeStatus {
    WorkingTreeStatus {
        head: HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(RefName::parse("refs/heads/main").unwrap()),
            oid: Some(oid('a')),
        },
        upstream: None,
        entries: Vec::new(),
        stash_count: Some(n),
        operation: RepositoryOperationState::None,
        untracked_mode: UntrackedMode::All,
        truncated: false,
    }
}

fn blob(bytes: usize) -> Blob {
    Blob {
        oid: oid('b'),
        size: bytes as u64,
        bytes: vec![0; bytes],
        truncated: false,
        info: BlobInfo {
            is_binary: true,
            mime: None,
            size: bytes as u64,
        },
    }
}

fn summary(path: &str, orig: Option<&str>, status: DiffStatus) -> FileDiffSummary {
    FileDiffSummary {
        path: RepoRelativePath::parse(path).unwrap(),
        orig_path: orig.map(|o| RepoRelativePath::parse(o).unwrap()),
        status,
        similarity: None,
        additions: None,
        deletions: None,
        binary: false,
        mode_old: None,
        mode_new: None,
        submodule: None,
    }
}

fn file_diff(lines: u32) -> DiffValue {
    DiffValue::File(FileDiff {
        summary: summary("src/a.ts", None, DiffStatus::Modified),
        hunks: vec![Hunk {
            header: HunkHeader {
                old_start: 1,
                old_lines: lines,
                new_start: 1,
                new_lines: lines,
                section: Some("fn".to_owned()),
            },
            lines: (0..lines)
                .map(|i| DiffLine {
                    kind: DiffLineKind::Context,
                    text: format!("l{i}"),
                    old_no: None,
                    new_no: None,
                    no_newline: None,
                })
                .collect(),
        }],
        eol: FileEol::Lf,
        truncated: false,
        no_newline_at_eof: NoNewlineAtEof::default(),
    })
}

fn details() -> CommitDetails {
    scenario().commits[0].clone()
}

struct Made {
    generations: Arc<GenerationClock>,
    slice: ByteBudgetSlice,
    caches: SessionCaches,
}

fn make(total_bytes: u64) -> Made {
    let generations = Arc::new(GenerationClock::new());
    let budget = ByteBudget::new(total_bytes);
    let slice = budget.reserve("s", 1);
    let caches = SessionCaches::new(
        Arc::clone(&generations),
        &slice,
        SessionCachesOptions {
            details_max: Some(2),
            details_max_bytes: None,
        },
    );
    Made {
        generations,
        slice,
        caches,
    }
}

// --- load (compare-and-set by area) ----------------------------------------------------------

#[test]
fn loads_once_and_serves_hits_while_the_areas_are_unchanged() {
    block_on(async {
        let Made {
            caches,
            generations,
            ..
        } = make(100_000);
        let mut calls = 0;
        let mut loader = || {
            calls += 1;
            async { Ok(vec![reference("refs/heads/main")]) }
        };
        assert_eq!(
            caches.load_refs(&mut loader).await.unwrap(),
            [reference("refs/heads/main")]
        );
        assert_eq!(
            caches.load_refs(&mut loader).await.unwrap(),
            [reference("refs/heads/main")]
        );
        // A worktree change does not touch refs.
        generations.bump(&[ChangeArea::Worktree]);
        caches.load_refs(&mut loader).await.unwrap();
        assert_eq!(
            caches.stats(),
            SessionCachesStats {
                hits: 2,
                loads: 1,
                cas_rejected: 0,
                joined: 0
            }
        );
        generations.bump(&[ChangeArea::Refs]);
        caches.load_refs(&mut loader).await.unwrap();
        drop(loader);
        assert_eq!(calls, 2);
    });
}

#[test]
fn a_status_read_spanning_an_index_bump_is_discarded_and_retried_once() {
    block_on(async {
        let Made {
            caches,
            generations,
            ..
        } = make(100_000);
        let mut calls = 0;
        let result = caches
            .load_status(UntrackedMode::All, || {
                calls += 1;
                if calls == 1 {
                    generations.bump(&[ChangeArea::Index]);
                }
                let n = calls;
                async move { Ok(status(n)) }
            })
            .await
            .unwrap();
        assert_eq!(result, status(2));
        assert_eq!(calls, 2);
        let cached = caches.status.get().unwrap();
        assert_eq!(cached.value, status(2));
        assert_eq!(cached.generations.index, 1);
        assert_eq!(caches.stats().cas_rejected, 1);
    });
}

/// A loader of `status(n)` that counts its runs in `runs` and completes once `gate` settles
/// (`Err` when the gate is dropped unsettled).
fn gated(
    runs: &Rc<Cell<u32>>,
    n: u32,
    gate: Deferred<bool>,
) -> impl FnMut() -> Pin<Box<dyn Future<Output = Result<WorkingTreeStatus>>>> + use<> {
    let runs = Rc::clone(runs);
    let mut gate = Some(gate);
    move || {
        runs.set(runs.get() + 1);
        let gate = gate.take();
        Box::pin(async move {
            let opened = match gate {
                Some(g) => g.await == Some(true),
                None => false,
            };
            if opened {
                Ok(status(n))
            } else {
                Err(AppError::internal("leader failed"))
            }
        })
    }
}

#[test]
fn a_status_load_joins_the_run_in_flight_at_the_same_generations() {
    block_on(async {
        let Made { caches, .. } = make(100_000);
        let runs = Rc::new(Cell::new(0));
        let (open, gate) = deferred();
        let (_, never) = deferred();
        let leader = caches.load_status(UntrackedMode::All, gated(&runs, 1, gate));
        let joiner = caches.load_status(UntrackedMode::All, gated(&runs, 2, never));
        let ((a, b), ()) = zip(zip(leader, joiner), async {
            open.resolve(true);
        })
        .await;
        assert_eq!((a.unwrap(), b.unwrap()), (status(1), status(1)));
        assert_eq!(runs.get(), 1);
        assert_eq!(caches.stats().joined, 1);
        assert_eq!(caches.stats().loads, 1);
    });
}

#[test]
fn a_status_load_in_another_mode_does_not_join() {
    block_on(async {
        let Made { caches, .. } = make(100_000);
        let runs = Rc::new(Cell::new(0));
        let (open, gate) = deferred();
        let (open_other, gate_other) = deferred();
        let all = caches.load_status(UntrackedMode::All, gated(&runs, 1, gate));
        let no = caches.load_status(UntrackedMode::No, gated(&runs, 2, gate_other));
        let ((all, no), ()) = zip(zip(all, no), async {
            open.resolve(true);
            open_other.resolve(true);
        })
        .await;
        assert_eq!((all.unwrap(), no.unwrap()), (status(1), status(2)));
        assert_eq!(runs.get(), 2);
        assert_eq!(caches.stats().joined, 0);
    });
}

#[test]
fn a_status_load_after_a_bump_does_not_join_the_older_run_whose_retry_joins_the_newer() {
    block_on(async {
        let Made {
            caches,
            generations,
            ..
        } = make(100_000);
        let runs = Rc::new(Cell::new(0));
        let (open, gate) = deferred();
        let (open_newer, gate_newer) = deferred();
        let mut older = Box::pin(caches.load_status(UntrackedMode::All, gated(&runs, 1, gate)));
        assert!(poll_once(&mut older).await.is_none());
        generations.bump(&[ChangeArea::Worktree]);
        let newer = caches.load_status(UntrackedMode::All, gated(&runs, 2, gate_newer));
        let ((older, newer), ()) = zip(zip(older, newer), async {
            open.resolve(true);
            open_newer.resolve(true);
        })
        .await;
        // The older read raced the bump; instead of re-running it waits for the newer run.
        assert_eq!((older.unwrap(), newer.unwrap()), (status(2), status(2)));
        assert_eq!(runs.get(), 2);
        let stats = caches.stats();
        assert_eq!((stats.loads, stats.cas_rejected, stats.joined), (2, 1, 1));
        assert_eq!(caches.status.get().unwrap().generations.worktree, 1);
    });
}

#[test]
fn a_joiner_loads_itself_when_the_run_it_joined_fails_or_is_dropped() {
    block_on(async {
        let Made { caches, .. } = make(100_000);
        let runs = Rc::new(Cell::new(0));
        let (fail, gate) = deferred::<bool>();
        let (open, gate_joiner) = deferred();
        let leader = caches.load_status(UntrackedMode::All, gated(&runs, 1, gate));
        let joiner = caches.load_status(UntrackedMode::All, gated(&runs, 2, gate_joiner));
        let ((a, b), ()) = zip(zip(leader, joiner), async {
            drop(fail);
            open.resolve(true);
        })
        .await;
        assert_eq!(a.unwrap_err().code(), ErrorCode::Internal);
        assert_eq!(b.unwrap(), status(2));
        assert_eq!(runs.get(), 2);

        // A leader dropped mid-run (cancelled) hands its joiner `None` too.
        caches.status.invalidate();
        let (_kept, gate) = deferred::<bool>();
        let (open, gate_joiner) = deferred();
        let mut leader = Box::pin(caches.load_status(UntrackedMode::All, gated(&runs, 3, gate)));
        assert!(poll_once(&mut leader).await.is_none());
        let mut joiner =
            Box::pin(caches.load_status(UntrackedMode::All, gated(&runs, 4, gate_joiner)));
        assert!(poll_once(&mut joiner).await.is_none());
        assert_eq!(runs.get(), 3);
        drop(leader);
        open.resolve(true);
        assert_eq!(joiner.await.unwrap(), status(4));
        assert_eq!(runs.get(), 4);
        assert_eq!(caches.stats().joined, 0);
    });
}

#[test]
fn a_retry_that_races_again_is_returned_but_not_cached() {
    block_on(async {
        let Made {
            caches,
            generations,
            ..
        } = make(100_000);
        let mut calls = 0;
        let result = caches
            .load_status(UntrackedMode::All, || {
                calls += 1;
                generations.bump(&[ChangeArea::Worktree]);
                let n = calls;
                async move { Ok(status(n)) }
            })
            .await
            .unwrap();
        assert_eq!(result, status(2));
        assert_eq!(calls, 2);
        assert!(caches.status.get().is_none());
        assert_eq!(caches.stats().cas_rejected, 2);
    });
}

#[test]
fn a_change_in_an_unrelated_area_does_not_reject_the_write() {
    block_on(async {
        let Made {
            caches,
            generations,
            ..
        } = make(100_000);
        let mut calls = 0;
        caches
            .load_op_state(|| {
                calls += 1;
                generations.bump(&[ChangeArea::Worktree, ChangeArea::Refs]);
                async { Ok(RepositoryOperationState::None) }
            })
            .await
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(
            caches.op_state.get().unwrap().value,
            RepositoryOperationState::None
        );
    });
}

#[test]
fn passes_loader_errors_through_and_caches_nothing() {
    block_on(async {
        let Made { caches, .. } = make(100_000);
        let e = AppError::new(ErrorCode::GitFailed, Message::new("k", "f"));
        let r = caches
            .load_refs(|| {
                let e = e.clone();
                async move { Err(e) }
            })
            .await;
        assert_eq!(r.unwrap_err(), e);
        assert!(caches.refs.get().is_none());
    });
}

// --- invalidate -------------------------------------------------------------------------------

const LIVE_DIFF: &str = "live:worktree:src/a.ts";
const LIVE_BLOB: &str = "live:worktree:a.bin";

fn filled() -> Made {
    let m = make(100_000);
    block_on(async {
        m.caches
            .load_refs(|| async { Ok(vec![reference("refs/heads/main")]) })
            .await
            .unwrap();
        m.caches
            .load_status(UntrackedMode::All, || async { Ok(status(0)) })
            .await
            .unwrap();
        m.caches
            .load_op_state(|| async { Ok(RepositoryOperationState::None) })
            .await
            .unwrap();
    });
    m.caches.details.set(oid('c'), details());
    m.caches.diffs.set("commit:abc", file_diff(2));
    m.caches.diffs.set(LIVE_DIFF, file_diff(2));
    m.caches.blobs.set("blob:abc", blob(10));
    m.caches.blobs.set(LIVE_BLOB, blob(10));
    m
}

#[test]
fn a_working_tree_edit_drops_status_and_live_entries_only() {
    let Made { caches, .. } = filled();
    caches.invalidate(&[ChangeArea::Worktree]);
    assert!(caches.refs.get().is_some());
    assert!(caches.op_state.get().is_some());
    assert!(caches.status.get().is_none());
    assert_eq!(caches.details.len(), 1);
    assert!(caches.diffs.has("commit:abc"));
    assert!(!caches.diffs.has(LIVE_DIFF));
    assert!(caches.blobs.has("blob:abc"));
    assert!(!caches.blobs.has(LIVE_BLOB));
}

#[test]
fn a_refs_change_drops_refs_and_status_upstream_tracking_but_keeps_op_state() {
    let Made { caches, .. } = filled();
    caches.invalidate(&[ChangeArea::Refs]);
    assert!(caches.refs.get().is_none());
    assert!(caches.status.get().is_none());
    assert!(caches.op_state.get().is_some());
    assert!(caches.diffs.has(LIVE_DIFF));
}

#[test]
fn op_state_drops_op_state_and_status() {
    let Made { caches, .. } = filled();
    caches.invalidate(&[ChangeArea::OpState]);
    assert!(caches.op_state.get().is_none());
    assert!(caches.status.get().is_none());
    assert!(caches.refs.get().is_some());
}

#[test]
fn objects_and_an_empty_list_drop_nothing() {
    let Made { caches, .. } = filled();
    caches.invalidate(&[]);
    caches.invalidate(&[ChangeArea::Objects]);
    assert!(caches.refs.get().is_some());
    assert!(caches.status.get().is_some());
    assert_eq!(caches.diffs.len(), 2);
}

#[test]
fn a_live_key_overwritten_with_an_immutable_key_is_no_longer_tracked_as_live() {
    let Made { caches, .. } = make(100_000);
    let key = format!("{LIVE_CACHE_KEY_PREFIX}x");
    caches.diffs.set(&key, file_diff(1));
    caches.diffs.delete(&key);
    caches.diffs.set("commit:x", file_diff(1));
    caches.invalidate(&[ChangeArea::Index]);
    assert!(caches.diffs.has("commit:x"));
}

// --- byte budget ------------------------------------------------------------------------------

#[test]
fn diffs_and_blobs_share_the_slice_and_evict_least_recently_used_entries() {
    let Made { caches, slice, .. } = make(2000);
    assert!(caches.blobs.set("blob:1", blob(700)));
    assert!(caches.blobs.set("blob:2", blob(700)));
    assert!(caches.blobs.set("blob:3", blob(700)));
    assert!(!caches.blobs.has("blob:1"));
    assert!(slice.used() <= slice.limit());
    assert!(!caches.blobs.set("huge", blob(5000)));
}

#[test]
fn evicted_live_entries_are_forgotten_too() {
    let Made { caches, .. } = make(1000);
    caches
        .blobs
        .set(&format!("{LIVE_CACHE_KEY_PREFIX}1"), blob(600));
    caches.blobs.set("blob:2", blob(600));
    assert!(!caches.blobs.has(&format!("{LIVE_CACHE_KEY_PREFIX}1")));
    caches.invalidate(&[ChangeArea::Worktree]);
    assert!(caches.blobs.has("blob:2"));
}

#[test]
fn details_are_bounded_by_count() {
    let Made { caches, .. } = make(100_000);
    caches.details.set(oid('1'), details());
    caches.details.set(oid('2'), details());
    caches.details.set(oid('3'), details());
    assert_eq!(caches.details.len(), 2);
    assert!(!caches.details.has(&oid('1')));
    assert!(caches.details.get(&oid('3')).is_some());
    assert!(caches.details.delete(&oid('3')));
    assert!(!caches.details.is_empty());
}

fn sized(body_len: usize) -> CommitDetails {
    CommitDetails {
        body: "b".repeat(body_len),
        ..details()
    }
}

#[test]
fn details_are_bounded_by_bytes() {
    let one = details_bytes(&sized(1000));
    let caches = CommitDetailsCache::new(512, one * 2 + one / 2);
    caches.set(oid('1'), sized(1000));
    caches.set(oid('2'), sized(1000));
    assert_eq!(caches.bytes(), one * 2);
    assert!(
        caches.get(&oid('1')).is_some(),
        "touch 1: 2 is now the oldest"
    );
    caches.set(oid('3'), sized(1000));
    assert_eq!(caches.len(), 2);
    assert!(!caches.has(&oid('2')));
    assert!(caches.has(&oid('1')) && caches.has(&oid('3')));
    assert_eq!(caches.bytes(), one * 2);
}

#[test]
fn details_larger_than_the_byte_capacity_are_not_cached() {
    let caches = CommitDetailsCache::new(512, details_bytes(&sized(10)) + 100);
    caches.set(oid('1'), sized(10));
    caches.set(oid('2'), sized(10_000));
    assert!(caches.has(&oid('1')));
    assert!(!caches.has(&oid('2')));
    // Overwriting a cached entry with a too large one drops the old one.
    caches.set(oid('1'), sized(10_000));
    assert!(caches.is_empty());
    assert_eq!(caches.bytes(), 0);
}

#[test]
fn details_bytes_follow_overwrite_delete_and_clear() {
    let caches = CommitDetailsCache::new(512, DETAILS_MAX_BYTES);
    caches.set(oid('1'), sized(100));
    caches.set(oid('1'), sized(300));
    assert_eq!(caches.bytes(), details_bytes(&sized(300)));
    caches.set(oid('2'), sized(10));
    assert!(caches.delete(&oid('1')));
    assert!(!caches.delete(&oid('1')));
    assert_eq!(caches.bytes(), details_bytes(&sized(10)));
    caches.clear();
    assert_eq!((caches.len(), caches.bytes()), (0, 0));
}

#[test]
fn details_bytes_count_the_text() {
    let base = details_bytes(&sized(0));
    assert_eq!(details_bytes(&sized(5000)), base + 5000);
    assert!(base >= 256);
}

#[test]
fn dispose_empties_everything_and_returns_the_bytes() {
    let Made { caches, slice, .. } = make(100_000);
    block_on(caches.load_refs(|| async { Ok(Vec::new()) })).unwrap();
    caches.blobs.set("blob:1", blob(100));
    caches.diffs.set("d", file_diff(3));
    caches.details.set(oid('1'), details());
    caches.dispose();
    assert_eq!(slice.used(), 0);
    assert!(caches.refs.get().is_none());
    assert_eq!(caches.details.len(), 0);
    assert!(!caches.blobs.set("blob:2", blob(1)));
}

// --- size estimates ---------------------------------------------------------------------------

#[test]
fn grow_with_content() {
    assert!(diff_bytes(&file_diff(10)) > diff_bytes(&file_diff(1)));
    let small = DiffValue::Diff(Diff {
        files: Vec::new(),
        truncated: false,
    });
    let big = DiffValue::Diff(Diff {
        files: vec![
            summary("a", None, DiffStatus::Modified),
            summary("b", Some("c"), DiffStatus::Renamed),
        ],
        truncated: false,
    });
    assert!(diff_bytes(&big) > diff_bytes(&small));
    assert_eq!(blob_bytes(&blob(1000)), 1256);
}

#[test]
fn count_headers_without_a_section_and_unicode_text() {
    let DiffValue::File(mut d) = file_diff(1) else {
        unreachable!()
    };
    d.summary.orig_path = Some(RepoRelativePath::parse("old name ü.ts").unwrap());
    d.hunks = vec![Hunk {
        header: HunkHeader {
            old_start: 1,
            old_lines: 1,
            new_start: 1,
            new_lines: 1,
            section: None,
        },
        lines: Vec::new(),
    }];
    assert!(diff_bytes(&DiffValue::File(d)) > 0);
}

#[test]
fn live_key_lru_reports_its_contents() {
    let Made { caches, .. } = make(100_000);
    assert!(caches.blobs.is_empty());
    caches.blobs.set("live:x", blob(1));
    assert_eq!(caches.blobs.peek("live:x"), Some(blob(1)));
    assert_eq!(caches.blobs.get("live:x"), Some(blob(1)));
    assert!(caches.blobs.bytes() > 0);
    caches.blobs.clear();
    assert!(caches.blobs.is_empty());
    assert!(format!("{caches:?} {:?} {:?}", caches.blobs, caches.status).contains("SessionCaches"));
}
