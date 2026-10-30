//! Port of `session/refresh-scheduler.test.ts`.

use std::path::Path;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::AtomicUsize;

use gitaverse_domain::{Oid, TreeEntry};
use gitaverse_kernel::LogLevel;
use gitaverse_kernel::{AppError, BoxFuture, Deferred, Message, Resolver, deferred};
use gitaverse_ports::{
    ExpectedOld, ReadTreeOptions, RefUpdatePort, RemoveOptions, UpdatableRef, WriteTreeOptions,
};
use gitaverse_testing::FileSystemOp;
use smol::{LocalExecutor, Task};

use super::*;
use crate::test_harness::{
    Harness, HarnessOptions, InfoOptions, make_info, ms, run_local, untracked,
};

use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::ErrorCode as Code;

fn rc(area: ChangeArea) -> RefreshChange {
    RefreshChange::area(area)
}

fn rp(area: ChangeArea, path: &str) -> RefreshChange {
    RefreshChange::area(area).with_path(path)
}

fn rr(area: ChangeArea, name: &str) -> RefreshChange {
    RefreshChange::area(area).with_ref(RefName::parse(name).unwrap())
}

fn rrp(area: ChangeArea, name: &str, path: &str) -> RefreshChange {
    rr(area, name).with_path(path)
}

const MAIN_REF: &str = "refs/heads/main";
const MAIN_PATH: &str = "/repo/.git/refs/heads/main";

use ChangeArea::{Config, Head, Index, Objects, OpState, Refs, Stash, Worktree};

fn options(f: impl FnOnce(&mut HarnessOptions)) -> HarnessOptions {
    let mut o = HarnessOptions::default();
    f(&mut o);
    o
}

async fn harness(ex: &'static LocalExecutor<'static>) -> Harness {
    Harness::new(ex, HarnessOptions::default()).await
}

/// A write whose body the test controls (TS `openWrite`).
struct OpenWrite {
    started: Deferred<()>,
    finish: Resolver<()>,
    done: Task<Result<()>>,
}

fn open_write(
    ex: &'static LocalExecutor<'static>,
    h: &Harness,
    touches: &[ChangeArea],
) -> OpenWrite {
    let (started_tx, started) = deferred::<()>();
    let (finish, finish_rx) = deferred::<()>();
    let lock = Arc::clone(&h.lock);
    let touches = RepoWriteOptions::touching(touches);
    let done = ex.spawn(async move {
        lock.write(
            move |_| async move {
                started_tx.resolve(());
                let _ = finish_rx.await;
                Ok(())
            },
            &touches,
            &CallOptions::default(),
        )
        .await
    });
    OpenWrite {
        started,
        finish,
        done,
    }
}

impl OpenWrite {
    async fn started(&mut self) {
        let _ = (&mut self.started).await;
    }

    async fn end(self, h: &Harness) {
        self.finish.resolve(());
        self.done.await.unwrap();
        h.settle().await;
    }
}

fn causes(h: &Harness) -> Vec<(Vec<ChangeArea>, RefreshCause)> {
    h.changed()
        .into_iter()
        .map(|c| (c.areas, c.cause))
        .collect()
}

// --- debounce ---------------------------------------------------------------------------------

#[test]
fn refreshes_on_the_trailing_edge_after_min_wait_ms() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rp(Worktree, "/repo/a.txt")]);
        h.advance(149).await;
        assert!(h.changed().is_empty());
        assert_eq!(h.refresh.stats().pending, [Worktree]);
        h.advance(1).await;
        h.settle().await;
        assert_eq!(causes(&h), [(vec![Worktree], RefreshCause::Watcher)]);
        assert_eq!(h.generations.current().worktree, 1);
        assert_eq!(h.refresh.stats().refreshes, 1);
    });
}

#[test]
fn coalesces_notifications_inside_the_window_into_one_event() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(100).await;
        h.refresh.notify(&[rc(Config), rc(Worktree)]);
        h.advance(100).await;
        h.refresh.notify(&[rc(OpState)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Worktree, Config, OpState]]);
    });
}

#[test]
fn never_waits_longer_than_max_wait_ms_after_the_first_pending_change() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        for _ in 0..20 {
            h.refresh.notify(&[rc(Worktree)]);
            h.advance(100).await;
        }
        h.settle().await;
        assert_eq!(h.changed().len(), 1);
        assert_eq!(h.clock.elapsed(), ms(2000));
    });
}

#[test]
fn adapts_the_wait_clamp_2_last_refresh_150_2000() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.status_delay = Some(ms(400)))).await;
        assert_eq!(h.refresh.stats().next_wait, ms(150));
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.advance(400).await;
        h.settle().await;
        assert_eq!(h.refresh.stats().last_refresh, ms(400));
        assert_eq!(h.refresh.stats().next_wait, ms(800));
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(799).await;
        assert_eq!(h.changed().len(), 1);
        h.advance(1).await;
        h.settle().await;
        assert_eq!(h.changed().len(), 2);
    });
}

#[test]
fn caps_the_adaptive_wait_at_max_wait_ms() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.status_delay = Some(ms(5000)))).await;
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.advance(5000).await;
        h.settle().await;
        assert_eq!(h.refresh.stats().last_refresh, ms(5000));
        assert_eq!(h.refresh.stats().next_wait, ms(2000));
    });
}

#[test]
fn ignores_empty_notifications_and_notifications_while_stopped() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.start = false)).await;
        h.refresh.notify(&[rc(Worktree)]);
        h.refresh.start().await.unwrap();
        h.refresh.notify(&[]);
        h.advance(5000).await;
        assert!(h.changed().is_empty());
    });
}

// --- writes -----------------------------------------------------------------------------------

#[test]
fn buffers_events_during_a_write_and_flushes_them_with_the_touches_on_write_end() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let mut w = open_write(ex, &h, &[Head, Refs]);
        w.started().await;
        h.refresh.notify(&[rc(Worktree)]);
        h.refresh.notify(&[rc(Config), rc(Worktree)]);
        h.advance(10_000).await;
        assert!(h.changed().is_empty());
        assert!(h.refresh.stats().writing);
        assert_eq!(h.refresh.stats().buffered_during_write, 3);
        w.end(&h).await;
        assert_eq!(
            causes(&h),
            [(vec![Refs, Head, Worktree, Config], RefreshCause::Command)]
        );
    });
}

#[test]
fn a_write_with_no_touches_still_flushes_what_was_buffered() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let mut w = open_write(ex, &h, &[]);
        w.started().await;
        h.refresh.notify(&[rc(OpState)]);
        w.end(&h).await;
        assert_eq!(causes(&h), [(vec![OpState], RefreshCause::Watcher)]);
    });
}

#[test]
fn a_write_with_nothing_to_refresh_emits_nothing() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let mut w = open_write(ex, &h, &[]);
        w.started().await;
        w.end(&h).await;
        assert!(h.changed().is_empty());
    });
}

#[test]
fn a_debounced_refresh_pending_when_the_write_starts_is_folded_into_the_flush() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(50).await;
        let mut w = open_write(ex, &h, &[Index]);
        w.started().await;
        h.advance(1000).await;
        assert!(h.changed().is_empty());
        w.end(&h).await;
        assert_eq!(h.changed_areas(), [vec![Index, Worktree]]);
    });
}

#[test]
fn a_force_refresh_inside_the_write_covers_earlier_buffered_changes_of_its_areas_only() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let mut w = open_write(ex, &h, &[Refs, Head]);
        w.started().await;
        h.refresh.notify(&[rc(Refs)]);
        h.refresh
            .force_refresh(&[Refs, Head], RefreshCause::Command)
            .await;
        assert_eq!(causes(&h), [(vec![Refs, Head], RefreshCause::Command)]);
        h.refresh.notify(&[rc(Index)]);
        w.end(&h).await;
        assert_eq!(h.changed_areas(), [vec![Refs, Head], vec![Index]]);
    });
}

#[test]
fn a_change_of_a_forced_area_after_the_forced_refresh_is_still_refreshed() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let mut w = open_write(ex, &h, &[Refs]);
        w.started().await;
        h.refresh
            .force_refresh(&[Refs], RefreshCause::Command)
            .await;
        h.refresh.notify(&[rr(Refs, "refs/heads/x")]);
        w.end(&h).await;
        assert_eq!(
            causes(&h),
            [
                (vec![Refs], RefreshCause::Command),
                (vec![Refs], RefreshCause::Watcher)
            ]
        );
    });
}

// --- echo detection by fingerprint ------------------------------------------------------------

#[test]
fn the_late_watcher_echo_of_a_refreshed_command_is_a_no_op() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let mut w = open_write(ex, &h, &[Refs, Head, Index]);
        w.started().await;
        // The command moves the branch and rewrites the index.
        h.seed(MAIN_PATH, format!("{}\n", "b".repeat(40)));
        h.seed("/repo/.git/index", "DIRC-index-v2");
        h.refresh
            .force_refresh(&[Refs, Head, Index], RefreshCause::Command)
            .await;
        h.refresh.record_fingerprint().await;
        w.end(&h).await;
        assert_eq!(h.changed().len(), 1);
        // The watcher reports the same files late.
        h.refresh.notify(&[
            rrp(Refs, MAIN_REF, MAIN_PATH),
            rp(Index, "/repo/.git/index"),
        ]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed().len(), 1);
        assert_eq!(h.refresh.stats().deduped_echoes, 1);
        // A real external change afterwards is refreshed.
        h.seed(MAIN_PATH, format!("{}\n", "c".repeat(40)));
        h.refresh.notify(&[rrp(Refs, MAIN_REF, MAIN_PATH)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(
            h.changed_areas(),
            [vec![Refs, Head, Index], vec![Refs, Head]]
        );
    });
}

#[test]
fn a_duplicate_notification_of_an_already_refreshed_file_state_is_dropped() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.seed("/repo/.git/config", "[core]\n\tbare = false\n");
        h.refresh.notify(&[rp(Config, "/repo/.git/config")]);
        h.advance(150).await;
        h.settle().await;
        h.refresh.notify(&[rp(Config, "/repo/.git/config")]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Config]]);
    });
}

#[test]
fn dropping_an_older_stash_rewrites_refs_stash_unchanged_and_is_still_refreshed() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let (stash, log) = ("/repo/.git/refs/stash", "/repo/.git/logs/refs/stash");
        let top = format!("{}\n", "a".repeat(40));
        h.seed(stash, top.clone());
        h.seed(log, "0 a stash@{1}\n0 a stash@{0}\n");
        let change = || rrp(Stash, "refs/stash", stash);
        h.refresh.notify(&[change()]);
        h.advance(150).await;
        h.settle().await;
        // The late echo of that state is dropped.
        h.refresh.notify(&[change()]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed().len(), 1);
        // `git stash drop stash@{1}`: `refs/stash` is rewritten with the same content, only the
        // reflog lost an entry. The stash list is refreshed; the refs did not change.
        h.seed(stash, top);
        h.seed(log, "0 a stash@{0}\n");
        h.refresh.notify(&[change()]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Refs, Stash], vec![Stash]]);
    });
}

#[test]
fn an_area_is_refreshed_when_only_some_of_its_files_are_known_head_implied_by_the_known_main_ref_is_not()
 {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.seed("/repo/.git/refs/heads/new", format!("{}\n", "d".repeat(40)));
        h.refresh.notify(&[
            rrp(Refs, MAIN_REF, MAIN_PATH),
            rrp(Refs, "refs/heads/new", "/repo/.git/refs/heads/new"),
        ]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Refs]]);
    });
}

#[test]
fn a_change_in_a_file_never_fingerprinted_refreshes_even_when_the_base_files_are_known() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.seed("/repo/.git/MERGE_HEAD", format!("{}\n", "e".repeat(40)));
        h.refresh.notify(&[rp(OpState, "/repo/.git/MERGE_HEAD")]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![OpState]]);
    });
}

#[test]
fn a_deleted_file_is_a_state_too_missing_to_missing_is_an_echo() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        for _ in 0..2 {
            h.refresh.notify(&[rp(OpState, "/repo/.git/MERGE_HEAD")]);
            h.advance(150).await;
            h.settle().await;
        }
        assert_eq!(h.changed().len(), 1);
    });
}

#[test]
fn an_io_error_while_fingerprinting_counts_as_a_real_change() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.fs.fail_next(FileSystemOp::Stat, Code::Io);
        h.refresh.notify(&[rrp(Refs, MAIN_REF, MAIN_PATH)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed().len(), 1);
    });
}

#[test]
fn large_files_are_fingerprinted_by_stat_directories_by_mtime() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.seed("/repo/.git/packed-refs", "x".repeat(10_000));
        h.fs.seed_dir("/repo/.git/rebase-merge");
        for _ in 0..2 {
            h.refresh.notify(&[
                rp(Refs, "/repo/.git/packed-refs"),
                rp(OpState, "/repo/.git/rebase-merge"),
            ]);
            h.advance(150).await;
            h.settle().await;
            assert_eq!(h.changed().len(), 1);
        }
    });
}

#[test]
fn a_change_wider_than_max_echo_paths_per_area_is_refreshed_without_an_echo_check() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let batch = |n: usize| -> Vec<RefreshChange> {
            (0..n)
                .map(|i| rp(Refs, &format!("/repo/.git/refs/tags/t{i}")))
                .collect()
        };
        // Within the cap, the repeated batch of (missing) files is an echo.
        for _ in 0..2 {
            h.refresh.notify(&batch(MAX_ECHO_PATHS_PER_AREA));
            h.advance(150).await;
            h.settle().await;
        }
        assert_eq!(h.changed().len(), 1);
        assert_eq!(h.refresh.stats().deduped_echoes, 1);
        // Beyond it, the batch is refreshed again without fingerprinting its files.
        let before = h.stat_calls();
        h.refresh.notify(&batch(MAX_ECHO_PATHS_PER_AREA + 1));
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed().len(), 2);
        assert_eq!(h.refresh.stats().deduped_echoes, 1);
        assert!(h.stat_calls() - before < MAX_ECHO_PATHS_PER_AREA);
    });
}

#[test]
fn working_tree_changes_are_never_treated_as_echoes() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        for _ in 0..2 {
            h.refresh.notify(&[rp(Worktree, "/repo/a.txt")]);
            h.advance(150).await;
            h.settle().await;
        }
        assert_eq!(h.changed().len(), 2);
    });
}

#[test]
fn record_fingerprint_skips_files_of_areas_with_an_unsettled_change() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        // An external index change arrives, then (before the debounce) someone records.
        h.seed("/repo/.git/index", "DIRC-external");
        h.refresh.notify(&[rp(Index, "/repo/.git/index")]);
        h.refresh.record_fingerprint().await;
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Index]]);
    });
}

// --- HEAD tracking ----------------------------------------------------------------------------

#[test]
fn a_move_of_the_branch_head_points_at_also_changes_head() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.seed(MAIN_PATH, format!("{}\n", "1".repeat(40)));
        h.refresh.notify(&[rrp(Refs, MAIN_REF, MAIN_PATH)]);
        h.refresh.notify(&[rr(Refs, "refs/heads/other")]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Refs, Head]]);
    });
}

#[test]
fn another_branch_only_changes_refs() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rr(Refs, "refs/heads/x")]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Refs]]);
    });
}

#[test]
fn a_stash_change_also_changes_refs() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rr(Stash, "refs/stash")]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Refs, Stash]]);
    });
}

#[test]
fn packed_refs_may_hold_the_current_branch_not_when_head_is_detached() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rc(Refs)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Refs, Head]]);
        h.seed("/repo/.git/HEAD", format!("{}\n", "a".repeat(40)));
        h.refresh.notify(&[rc(Head)]);
        h.advance(150).await;
        h.settle().await;
        h.refresh.notify(&[rc(Refs)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(
            h.changed_areas(),
            [vec![Refs, Head], vec![Head], vec![Refs]]
        );
    });
}

#[test]
fn follows_head_to_a_new_branch_after_a_checkout() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.seed("/repo/.git/HEAD", "ref: refs/heads/dev\n");
        h.refresh.notify(&[rp(Head, "/repo/.git/HEAD")]);
        h.advance(150).await;
        h.settle().await;
        h.refresh.notify(&[rr(Refs, "refs/heads/dev")]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Head], vec![Refs, Head]]);
    });
}

#[test]
fn tracks_a_current_branch_with_a_non_ascii_name() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.start = false)).await;
        h.seed("/repo/.git/HEAD", "ref: refs/heads/ünï\n");
        h.refresh.start().await.unwrap();
        h.refresh.notify(&[rr(Refs, "refs/heads/ünï")]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Refs, Head]]);
    });
}

#[test]
fn with_an_unreadable_head_every_branch_counts_as_possibly_current() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.start = false)).await;
        h.fs.remove(
            Path::new("/repo/.git/HEAD"),
            &RemoveOptions::default(),
            &CallOptions::default(),
        )
        .await
        .unwrap();
        h.refresh.start().await.unwrap();
        h.refresh.notify(&[rr(Refs, "refs/heads/any")]);
        h.refresh.notify(&[rr(Refs, "refs/tags/v1")]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Refs, Head]]);
    });
}

// --- visibility -------------------------------------------------------------------------------

#[test]
fn pauses_working_tree_refresh_while_hidden_and_resumes_when_visible() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.core.set_visibility(SessionVisibility::Hidden);
        h.refresh.notify(&[rc(Worktree), rc(Config)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Config]]);
        assert_eq!(h.refresh.stats().paused, [Worktree]);
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(5000).await;
        h.settle().await;
        assert_eq!(h.changed().len(), 1);
        h.core.set_visibility(SessionVisibility::Visible);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Config], vec![Worktree]]);
        assert!(h.refresh.stats().paused.is_empty());
    });
}

#[test]
fn background_sessions_are_paused_too_and_do_not_reload_status() {
    run_local(|ex| async move {
        let h = Harness::new(
            ex,
            options(|o| o.visibility = SessionVisibility::Background),
        )
        .await;
        h.refresh.notify(&[rc(Worktree), rc(Index)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Index]]);
        assert_eq!(h.status_calls(), 0);
    });
}

#[test]
fn becoming_visible_with_nothing_paused_does_nothing() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.visibility = SessionVisibility::Hidden)).await;
        h.core.set_visibility(SessionVisibility::Visible);
        h.advance(1000).await;
        assert!(h.changed().is_empty());
    });
}

// --- status reload ----------------------------------------------------------------------------

fn set_entries(h: &Harness, names: &[&str]) {
    let entries: Vec<_> = names.iter().map(|n| untracked(n)).collect();
    h.model.mutate(move |d| d.status.entries = entries);
}

#[test]
fn reloads_status_into_the_cache_after_a_working_tree_change() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        set_entries(&h, &["new.txt"]);
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.status_calls(), 1);
        let cached = h.caches.status.get().unwrap();
        let paths: Vec<&str> = cached
            .value
            .entries
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(paths, ["new.txt"]);
        assert_eq!(cached.generations, h.generations.current());
    });
}

#[test]
fn does_not_reload_for_areas_status_does_not_depend_on() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rc(Objects)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed().len(), 1);
        assert_eq!(h.status_calls(), 0);
    });
}

#[test]
fn can_be_disabled() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.refresh.prefetch_status = Some(false))).await;
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.status_calls(), 0);
    });
}

#[test]
fn a_failing_reload_emits_refresh_failed() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.model.fail_next(
            gitaverse_testing::read_model::ReadModelMethod::StatusStatus,
            Code::GitFailed,
        );
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        let failed = h.events_named("refresh.failed");
        assert_eq!(failed.len(), 1);
        let RepoEvent::RefreshFailed { error } = &failed[0] else {
            panic!("not refresh.failed");
        };
        assert_eq!(error.code(), Code::GitFailed);
        assert_eq!(h.refresh.stats().failures, 1);
    });
}

#[test]
fn a_superseded_reload_is_cancelled_without_refresh_failed() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.status_delay = Some(ms(1000)))).await;
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        h.refresh
            .force_refresh(&[Index], RefreshCause::Manual)
            .await;
        h.advance(2000).await;
        h.settle().await;
        assert!(h.events_named("refresh.failed").is_empty());
        assert_eq!(
            h.caches.status.get().unwrap().generations,
            h.generations.current()
        );
    });
}

#[test]
fn bare_repositories_never_reload_status() {
    run_local(|ex| async move {
        let info = make_info(&InfoOptions {
            bare: true,
            common_dir: Some("/repo/.git"),
            ..InfoOptions::default()
        });
        let h = Harness::new(ex, options(|o| o.info = Some(info))).await;
        h.refresh
            .force_refresh(&[Index], RefreshCause::Manual)
            .await;
        h.settle().await;
        assert_eq!(h.status_calls(), 0);
    });
}

#[test]
fn degrades_untracked_files_to_no_above_the_threshold() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.refresh.untracked_threshold = Some(3))).await;
        set_entries(&h, &["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"]);
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(
            h.events_named("repo.degraded"),
            [RepoEvent::Degraded {
                reason: "untrackedFilesOverThreshold".to_owned()
            }]
        );
        assert_eq!(h.refresh.untracked_mode(), UntrackedMode::No);
        assert_eq!(h.refresh.stats().untracked_mode, UntrackedMode::No);
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        let cached = h.caches.status.get().unwrap().value;
        assert_eq!(cached.untracked_mode, UntrackedMode::No);
        assert!(cached.entries.is_empty());
        assert_eq!(h.events_named("repo.degraded").len(), 1);
    });
}

#[test]
fn stays_at_the_threshold_without_degrading() {
    run_local(|ex| async move {
        let h = Harness::new(
            ex,
            options(|o| {
                o.refresh.untracked_threshold = Some(2);
                o.refresh.untracked_mode = Some(UntrackedMode::Normal);
            }),
        )
        .await;
        set_entries(&h, &["a", "b"]);
        h.refresh
            .force_refresh(&[Worktree], RefreshCause::Manual)
            .await;
        h.settle().await;
        assert_eq!(h.refresh.untracked_mode(), UntrackedMode::Normal);
    });
}

// --- forceRefresh -----------------------------------------------------------------------------

#[test]
fn refreshes_now_and_takes_pending_areas_along() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rc(Config)]);
        h.refresh.force_refresh(&[Refs], RefreshCause::Manual).await;
        assert_eq!(causes(&h), [(vec![Refs, Config], RefreshCause::Manual)]);
        h.advance(1000).await;
        assert_eq!(h.changed().len(), 1);
    });
}

#[test]
fn is_a_no_op_when_stopped() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.stop();
        h.refresh.force_refresh(&[Refs], RefreshCause::Manual).await;
        assert!(h.changed().is_empty());
    });
}

/// Rust addition (audit): `force_refresh` takes the request when called; a future dropped
/// unpolled (TS `void forceRefresh(...)`) hands the job, and the pending areas it took, to a
/// background task instead of leaving them waiting for a later notify.
#[test]
fn a_dropped_force_refresh_future_still_refreshes_in_the_background() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rc(Config)]);
        drop(h.refresh.force_refresh(&[Refs], RefreshCause::Manual));
        h.settle().await;
        assert_eq!(causes(&h), [(vec![Refs, Config], RefreshCause::Manual)]);
        h.advance(1000).await;
        assert_eq!(h.changed().len(), 1);
    });
}

#[test]
fn refreshes_run_one_at_a_time() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let a = h.refresh.force_refresh(&[Refs], RefreshCause::Manual);
        let b = h.refresh.force_refresh(&[Index], RefreshCause::Manual);
        let c = h.refresh.force_refresh(&[Config], RefreshCause::Manual);
        futures_lite::future::zip(futures_lite::future::zip(c, b), a).await;
        let gens: Vec<(u64, u64, u64)> = h
            .changed()
            .iter()
            .map(|e| {
                (
                    e.generations.refs,
                    e.generations.index,
                    e.generations.config,
                )
            })
            .collect();
        assert_eq!(gens, [(1, 0, 0), (1, 1, 0), (1, 1, 1)]);
    });
}

// --- lifecycle --------------------------------------------------------------------------------

#[test]
fn stop_drops_pending_changes_and_timers_start_works_again() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.notify(&[rc(Worktree)]);
        h.refresh.stop();
        h.refresh.stop();
        h.advance(5000).await;
        assert!(h.changed().is_empty());
        assert_eq!(h.clock.pending_timers(), 0);
        h.refresh.start().await.unwrap();
        h.refresh.start().await.unwrap();
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed().len(), 1);
    });
}

#[test]
fn stop_during_a_write_forgets_the_write() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let mut w = open_write(ex, &h, &[Refs]);
        w.started().await;
        h.refresh.notify(&[rc(Index)]);
        h.refresh.stop();
        w.end(&h).await;
        assert!(h.changed().is_empty());
        assert!(!h.refresh.stats().writing);
    });
}

/// TS logs a throwing `repo.changed` listener and keeps going; Rust listener panics are
/// defects that propagate (rust-coding-standards.md §5.6). What carries over: the scheduler's
/// state is consistent after the panic, so later refreshes still run.
#[test]
fn a_throwing_listener_is_logged_and_the_scheduler_keeps_going() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        let sub = h.core.events.on(|e| {
            if matches!(e, RepoEvent::Changed(_)) {
                panic!("listener defect");
            }
        });
        let first = futures_lite::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(
            h.refresh.force_refresh(&[Refs], RefreshCause::Manual),
        ))
        .await;
        assert!(first.is_err());
        drop(sub);
        h.refresh
            .force_refresh(&[Index], RefreshCause::Manual)
            .await;
        assert_eq!(h.changed().len(), 2);
    });
}

// --- idle update-index --refresh --------------------------------------------------------------

/// A `RefUpdatePort` whose `update_index_refresh` answers from a script (TS `scriptedPort`);
/// every other method is unexpected.
#[derive(Default)]
struct FakeRefUpdate {
    calls: AtomicUsize,
    results: StdMutex<Vec<Result<()>>>,
    hook: StdMutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl FakeRefUpdate {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

fn unexpected<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T>> {
    Box::pin(async {
        Err(AppError::new(
            Code::Unsupported,
            Message::new("test.unexpected", "unexpected call"),
        ))
    })
}

impl RefUpdatePort for FakeRefUpdate {
    fn update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpdatableRef,
        _: &'a Oid,
        _: &'a ExpectedOld,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unexpected()
    }

    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RefName,
        _: Option<&'a Oid>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unexpected()
    }

    fn symbolic_update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpdatableRef,
        _: &'a RefName,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unexpected()
    }

    fn write_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a WriteTreeOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unexpected()
    }

    fn read_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a gitaverse_domain::Revspec,
        _: &'a ReadTreeOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unexpected()
    }

    fn commit_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a [Oid],
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unexpected()
    }

    fn mktree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [TreeEntry],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unexpected()
    }

    fn hash_object<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [u8],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unexpected()
    }

    fn update_index_refresh<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(hook) = &*self.hook.lock().unwrap() {
            hook();
        }
        let mut results = self.results.lock().unwrap();
        let r = if results.is_empty() {
            Ok(())
        } else {
            results.remove(0)
        };
        Box::pin(std::future::ready(r))
    }
}

fn idle(port: &Arc<FakeRefUpdate>, after: u64) -> HarnessOptions {
    options(|o| {
        o.ref_update = Some(Arc::clone(port) as Arc<dyn RefUpdatePort>);
        o.refresh.idle_refresh_index = Some(ms(after));
    })
}

#[test]
fn runs_once_under_the_write_lock_after_the_idle_period_with_no_refresh() {
    run_local(|ex| async move {
        let port = Arc::new(FakeRefUpdate::default());
        let h = Harness::new(ex, idle(&port, 1000)).await;
        let writes: Arc<StdMutex<Vec<String>>> = Arc::default();
        let w = Arc::clone(&writes);
        let _sub = h.lock.events.on(move |e| {
            w.lock().unwrap().push(match e {
                RepoLockEvent::WriteStart { touches } => format!("start:{}", touches.len()),
                RepoLockEvent::WriteEnd { .. } => "end".to_owned(),
            });
        });
        h.advance(999).await;
        assert_eq!(port.calls(), 0);
        h.advance(1).await;
        h.settle().await;
        assert_eq!(port.calls(), 1);
        assert_eq!(*writes.lock().unwrap(), ["start:0", "end"]);
        h.advance(10_000).await;
        h.settle().await;
        assert_eq!(port.calls(), 1);
        assert!(h.changed().is_empty());
    });
}

#[test]
fn an_index_that_changed_before_the_restat_was_measured_is_refreshed_conservatively() {
    run_local(|ex| async move {
        let port = Arc::new(FakeRefUpdate::default());
        let h = Harness::new(ex, idle(&port, 500)).await;
        h.advance(499).await;
        let fs = Arc::clone(&h.fs);
        let seed_during = h.lock.events.on(move |e| {
            if matches!(e, RepoLockEvent::WriteStart { .. }) {
                fs.seed_file("/repo/.git/index", "DIRC-restat");
            }
        });
        h.advance(1).await;
        h.settle().await;
        drop(seed_during);
        h.refresh.notify(&[rp(Index, "/repo/.git/index")]);
        h.advance(150).await;
        h.settle().await;
        // The restat happened inside the write before the before-fingerprint was taken, so the
        // index state is new: refreshed (conservative), never swallowed.
        assert_eq!(h.changed_areas(), [vec![Index]]);
    });
}

#[test]
fn an_external_index_change_racing_with_the_idle_restat_is_not_swallowed() {
    run_local(|ex| async move {
        let port = Arc::new(FakeRefUpdate::default());
        let h = Harness::new(ex, idle(&port, 500)).await;
        // Someone runs `git add` just before the idle restat; its notification arrives late.
        h.seed("/repo/.git/index", "DIRC-external-add");
        h.advance(500).await;
        h.settle().await;
        h.refresh.notify(&[rp(Index, "/repo/.git/index")]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Index]]);
    });
}

#[test]
fn a_restat_of_a_known_index_is_remembered_so_its_echo_refreshes_nothing() {
    run_local(|ex| async move {
        let port = Arc::new(FakeRefUpdate::default());
        let h = Harness::new(ex, idle(&port, 500)).await;
        // A port that rewrites the index like `update-index --refresh` would.
        let fs = Arc::clone(&h.fs);
        *port.hook.lock().unwrap() = Some(Box::new(move || {
            fs.seed_file("/repo/.git/index", "DIRC-restat");
        }));
        h.advance(500).await;
        h.settle().await;
        assert_eq!(port.calls(), 1);
        h.refresh.notify(&[rp(Index, "/repo/.git/index")]);
        h.advance(150).await;
        h.settle().await;
        assert!(h.changed().is_empty());
    });
}

#[test]
fn re_arms_after_each_refresh_and_skips_hidden_sessions() {
    run_local(|ex| async move {
        let port = Arc::new(FakeRefUpdate::default());
        let h = Harness::new(ex, idle(&port, 1000)).await;
        h.refresh.notify(&[rc(Config)]);
        h.advance(900).await;
        h.settle().await;
        // The refresh at 150 ms re-armed the timer: nothing ran at 1000 ms.
        assert_eq!(port.calls(), 0);
        h.advance(300).await;
        h.settle().await;
        assert_eq!(port.calls(), 1);
        h.core.set_visibility(SessionVisibility::Hidden);
        h.refresh
            .force_refresh(&[Config], RefreshCause::Manual)
            .await;
        h.advance(5000).await;
        h.settle().await;
        assert_eq!(port.calls(), 1);
    });
}

#[test]
fn a_failure_is_only_logged() {
    run_local(|ex| async move {
        let port = Arc::new(FakeRefUpdate::default());
        port.results.lock().unwrap().push(Err(AppError::new(
            Code::IndexLocked,
            Message::new("k", "f"),
        )));
        let h = Harness::new(ex, idle(&port, 100)).await;
        h.advance(100).await;
        h.settle().await;
        assert!(
            h.logger
                .messages(Some(LogLevel::Debug))
                .contains(&"idle update-index --refresh failed".to_owned())
        );
        assert!(!h.lock.state().writer);
    });
}

#[test]
fn is_not_armed_without_a_ref_update_port_or_when_disabled() {
    run_local(|ex| async move {
        let h = Harness::new(
            ex,
            options(|o| o.refresh.idle_refresh_index = Some(ms(100))),
        )
        .await;
        h.advance(1000).await;
        assert_eq!(h.clock.pending_timers(), 0);
        let port = Arc::new(FakeRefUpdate::default());
        let disabled = Harness::new(ex, idle(&port, 0)).await;
        disabled.advance(1000).await;
        assert_eq!(disabled.clock.pending_timers(), 0);
    });
}

// --- Rust additions ---------------------------------------------------------------------------

#[test]
fn refresh_changes_serialise_with_the_typescript_keys() {
    let c = RefreshChange::classified(
        PathClassification {
            area: Refs,
            ref_name: Some(RefName::parse(MAIN_REF).unwrap()),
        },
        MAIN_PATH,
    );
    assert_eq!(
        serde_json::to_value(&c).unwrap(),
        serde_json::json!({ "area": "refs", "ref": MAIN_REF, "path": MAIN_PATH })
    );
}

// --- safety net: check ------------------------------------------------------------------------

#[test]
fn a_check_with_nothing_changed_refreshes_nothing_and_reads_no_status() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        assert!(h.refresh.check().await.is_empty());
        h.advance(2000).await;
        h.settle().await;
        assert!(h.changed().is_empty());
        assert_eq!(h.status_calls(), 0);
    });
}

#[test]
fn a_check_reports_a_ref_change_the_watcher_missed_once() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.seed(MAIN_PATH, format!("{}\n", "f".repeat(40)));
        h.refresh.check().await;
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Refs, Head]]);
        assert_eq!(h.changed()[0].cause, RefreshCause::Watcher);
        // Refreshed: the next check finds it known.
        h.refresh.check().await;
        h.advance(2000).await;
        h.settle().await;
        assert_eq!(h.changed().len(), 1);
    });
}

#[test]
fn a_check_merges_with_a_pending_watcher_change_into_one_refresh() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.seed("/repo/.git/index", "DIRC-index-v2");
        h.refresh.notify(&[rp(Index, "/repo/.git/index")]);
        h.refresh.check().await;
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas(), [vec![Index]]);
    });
}

#[test]
fn an_unwatched_worktree_and_a_focus_check_lead_to_exactly_one_status_reload() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh
            .force_refresh(&[Worktree], RefreshCause::Manual)
            .await;
        h.settle().await;
        assert_eq!(h.status_calls(), 1);
        h.refresh.set_watched(DEGRADED_WORKTREE_WATCH, false);
        assert_eq!(h.refresh.degraded(), [DEGRADED_WORKTREE_WATCH]);

        // Nothing changed: one status read, compared with the cached one.
        assert_eq!(h.refresh.check().await, [DEGRADED_WORKTREE_WATCH]);
        h.advance(2000).await;
        h.settle().await;
        assert_eq!(h.status_calls(), 2);
        assert_eq!(h.changed().len(), 1);

        // An edit the watcher could not see: one worktree refresh, one status reload.
        set_entries(&h, &["new.txt"]);
        h.refresh.check().await;
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.changed_areas()[1..], [vec![Worktree]]);
        assert_eq!(h.status_calls(), 4);
        let cached = h.caches.status.get().unwrap().value;
        assert_eq!(cached.entries.len(), 1);

        // Watched again: checks read no status.
        h.refresh.set_watched(DEGRADED_WORKTREE_WATCH, true);
        assert!(h.refresh.check().await.is_empty());
        h.settle().await;
        assert_eq!(h.status_calls(), 4);
    });
}

#[test]
fn a_check_of_a_hidden_session_reads_no_status() {
    run_local(|ex| async move {
        let h = Harness::new(ex, options(|o| o.visibility = SessionVisibility::Hidden)).await;
        h.refresh.set_watched(DEGRADED_WATCH, false);
        h.refresh.check().await;
        h.advance(2000).await;
        h.settle().await;
        assert_eq!(h.status_calls(), 0);
        assert!(h.changed().is_empty());
    });
}

#[test]
fn a_check_of_a_stopped_scheduler_does_nothing() {
    run_local(|ex| async move {
        let h = harness(ex).await;
        h.refresh.stop();
        h.seed(MAIN_PATH, format!("{}\n", "f".repeat(40)));
        h.refresh.check().await;
        h.advance(2000).await;
        h.settle().await;
        assert!(h.changed().is_empty());
    });
}

#[test]
fn degraded_untracked_status_is_counted_again_after_the_retry_time() {
    run_local(|ex| async move {
        let h = Harness::new(
            ex,
            options(|o| {
                o.refresh.untracked_threshold = Some(3);
                o.refresh.untracked_retry = Some(ms(10_000));
            }),
        )
        .await;
        set_entries(&h, &["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"]);
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.refresh.degraded(), [DEGRADED_UNTRACKED]);

        // Before the retry time, status keeps skipping untracked files.
        set_entries(&h, &["a.txt"]);
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.refresh.untracked_mode(), UntrackedMode::No);

        // Still above the threshold at the retry: degraded again, without a second event.
        set_entries(&h, &["a.txt", "b.txt", "c.txt", "d.txt"]);
        h.advance(10_000).await;
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.refresh.untracked_mode(), UntrackedMode::No);
        assert_eq!(h.events_named("repo.degraded").len(), 1);

        // Below it at the next retry: back to every untracked file.
        set_entries(&h, &["a.txt"]);
        h.advance(10_000).await;
        h.refresh.notify(&[rc(Worktree)]);
        h.advance(150).await;
        h.settle().await;
        assert_eq!(h.refresh.untracked_mode(), UntrackedMode::All);
        assert!(h.refresh.degraded().is_empty());
        assert_eq!(h.caches.status.get().unwrap().value.entries.len(), 1);
    });
}
