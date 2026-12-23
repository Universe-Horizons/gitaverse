//! `apps/desktop/src/state/store.test.ts`: the store over the demo repository, driven by a
//! manual clock (TS `ManualClock`, here `gitaverse_testing::FakeClock` at the demo's "now").

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::demo::{DEMO_NOW, lane, sha, short_sha};
use crate::graph::{head_of, lane_commits, max_col};
use crate::merge::{ConflictSide, take_all};
use crate::state::{
    AppState, ContextMenu, FileSource, Modal, PrForm, PullMode, RebaseState, SelectedFile,
    Selection, ThemeKind, Toast, ToastKind, ToastOptions, TodoItem,
};
use crate::store::{AppStore, CheckoutMode, StoreDeps, TOTAL_COMMITS, ViewHooks, snapshot_of};
use crate::test_support::ManualExecutor;
use crate::types::{Commit, FileStatus, StageState, Stash};
use crate::{RebaseAction, ResetMode};

struct Demo {
    clock: FakeClock,
    ex: ManualExecutor,
    store: Arc<AppStore>,
}

fn demo() -> Demo {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: None,
        spawn: ex.spawner(),
    });
    Demo { clock, ex, store }
}

impl Demo {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn last_toast(&self) -> Toast {
        self.st().toasts.last().cloned().expect("a toast")
    }

    fn advance(&self, ms: u64) {
        self.clock.advance_ms(ms);
        self.ex.settle();
    }

    fn set(&self, f: impl FnOnce(&mut AppState)) {
        self.store.update(|s| {
            f(s);
            true
        });
    }

    fn wip_st(&self, p: &str) -> Option<StageState> {
        self.st().wip.iter().find(|f| f.p == p).map(|f| f.st)
    }

    fn lane_of_sel(&self) -> Option<usize> {
        let s = self.st();
        s.sel
            .commit_id()
            .and_then(|id| s.commit(id))
            .map(|c| c.lane)
    }

    fn lane_ids(&self, lane: usize) -> Vec<String> {
        lane_commits(&self.st().commits, lane)
            .iter()
            .map(|c| c.id.clone())
            .collect()
    }

    fn last_commit(&self) -> Commit {
        self.st().commits.last().cloned().expect("a commit")
    }
}

fn wip_file(p: &str) -> SelectedFile {
    SelectedFile {
        p: p.to_owned(),
        s: FileStatus::Modified,
        src: FileSource::Wip,
        area: None,
    }
}

// ---------------------------------------------------------------- store plumbing

#[test]
fn notifies_subscribers_and_ignores_null_updates() {
    let d = demo();
    let n = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&n);
    let off = d.store.subscribe(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    d.set(|s| "x".clone_into(&mut s.search));
    d.store.update(|_| false);
    drop(off);
    d.set(|s| "y".clone_into(&mut s.search));
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

#[test]
fn snapshots_are_deep_copies() {
    let d = demo();
    let snap = snapshot_of(&d.st());
    assert_eq!(snap.commits, d.st().commits);
    // TS copied the arrays; the port shares them copy-on-write (`Shared`): an edit of the
    // state's commits after the snapshot copies them, and the snapshot keeps what it saw.
    d.set(|s| "edited".clone_into(&mut s.commits[0].msg));
    assert_ne!(snap.commits.as_ptr(), d.st().commits.as_ptr());
    assert_ne!(snap.commits, d.st().commits);
    assert_ne!(snap.commits[0].msg, "edited");
}

#[test]
fn toasts_auto_dismiss_errors_stay_at_most_four_are_kept() {
    let d = demo();
    d.store.toast("a", ToastOptions::default());
    d.store.toast(
        "boom",
        ToastOptions {
            kind: Some(ToastKind::Error),
            ..ToastOptions::default()
        },
    );
    d.advance(5300);
    assert_eq!(
        d.st()
            .toasts
            .iter()
            .map(|t| t.msg.as_str())
            .collect::<Vec<_>>(),
        ["boom"]
    );
    for i in 0..6 {
        d.store.toast(format!("t{i}"), ToastOptions::default());
    }
    assert_eq!(d.st().toasts.len(), 4);
    let first = d.st().toasts[0].id.clone();
    d.store.dismiss_toast(&first);
    assert_eq!(d.st().toasts.len(), 3);
}

// ---------------------------------------------------------------- undo / redo

#[test]
fn restores_the_repository_and_keeps_ui_state() {
    let d = demo();
    d.set(|s| "keep".clone_into(&mut s.search));
    d.store.stage_all();
    assert!(d.st().wip.iter().all(|f| f.st == StageState::Staged));
    d.store.undo();
    assert_eq!(
        d.wip_st("src/palette/Palette.tsx"),
        Some(StageState::Unstaged)
    );
    assert_eq!(d.st().search, "keep");
    assert_eq!(d.last_toast().msg, "Undone: stage all");
    d.store.redo();
    assert!(d.st().wip.iter().all(|f| f.st == StageState::Staged));
    assert_eq!(d.last_toast().msg, "Redone: stage all");
}

#[test]
fn reports_when_there_is_nothing_to_undo_or_redo() {
    let d = demo();
    d.store.undo();
    assert_eq!(d.last_toast().msg, "Nothing to undo");
    d.store.redo();
    assert_eq!(d.last_toast().msg, "Nothing to redo");
}

#[test]
fn a_new_action_clears_the_redo_stack_history_is_capped_at_60() {
    let d = demo();
    d.store.stage_all();
    d.store.undo();
    d.store.unstage_all();
    assert_eq!(d.st().fut, []);
    for _ in 0..70 {
        d.store.stage_all();
    }
    assert_eq!(d.st().hist.len(), 60);
}

// ---------------------------------------------------------------- selection and navigation

#[test]
fn selects_a_commit_with_its_first_file_and_scrolls_to_it() {
    let d = demo();
    let scrolled = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&scrolled);
    let off = d.store.register_view(ViewHooks {
        scroll_to: Some(Arc::new(move |target| {
            *sink.lock().unwrap() = Some(target.clone());
        })),
        ..ViewHooks::default()
    });
    d.store.select("c24");
    assert_eq!(d.st().sel, Selection::Commit("c24".to_owned()));
    assert_eq!(
        d.st().sel_file.as_ref().map(|f| f.src),
        Some(FileSource::Commit)
    );
    let there = Some(Selection::Commit("c24".to_owned()));
    assert_eq!(*scrolled.lock().unwrap(), there);
    drop(off);
    d.store.select("c5");
    assert_eq!(*scrolled.lock().unwrap(), there);
    d.store.select("nope");
    assert_eq!(d.st().sel, Selection::Commit("c5".to_owned()));
}

#[test]
fn selects_working_changes() {
    let d = demo();
    d.store.select("c24");
    d.store.select_wip();
    assert_eq!(d.st().sel, Selection::Wip);
    assert_eq!(
        d.st().sel_file.as_ref().map(|f| f.p.as_str()),
        Some("src/palette/rank.ts")
    );
}

#[test]
fn shift_down_and_up_walk_a_branch_and_step_onto_the_working_changes_at_its_top() {
    let d = demo();
    d.store.select("c17");
    d.store.step_branch(false);
    assert_eq!(d.st().sel, Selection::Commit("c22".to_owned()));
    d.store.step_branch(false);
    assert_eq!(d.st().sel, Selection::Wip);
    d.store.step_branch(true);
    assert_eq!(d.st().sel, Selection::Commit("c22".to_owned()));
}

#[test]
fn left_and_right_move_to_the_nearest_commit_on_the_neighbouring_visible_lane() {
    let d = demo();
    d.store.select("c22");
    d.store.step_lane(false);
    assert_eq!(d.lane_of_sel(), Some(lane::MAIN));
    d.store.step_lane(false);
    assert_eq!(d.lane_of_sel(), Some(lane::MAIN), "the first lane");
    d.store.step_lane(true);
    assert_eq!(d.lane_of_sel(), Some(lane::DEVELOP));
    // The topics stand in the order of their newest commits.
    for topic in [lane::CRLF, lane::OAUTH, lane::MINIMAP] {
        d.store.step_lane(true);
        assert_eq!(d.lane_of_sel(), Some(topic));
    }
    d.store.toggle_hidden(lane::OAUTH);
    d.store.step_lane(false);
    assert_eq!(d.lane_of_sel(), Some(lane::CRLF));
}

#[test]
fn toggles_line_selection() {
    let d = demo();
    d.store.toggle_line("0:3");
    assert_eq!(
        d.st().sel_lines.iter().cloned().collect::<Vec<_>>(),
        ["0:3"]
    );
    d.store.toggle_line("0:3");
    assert!(d.st().sel_lines.is_empty());
}

// ---------------------------------------------------------------- staging

#[test]
fn stages_and_unstages_a_file() {
    let d = demo();
    d.store.set_stage("src/graph/lanes.ts", StageState::Staged);
    assert_eq!(d.wip_st("src/graph/lanes.ts"), Some(StageState::Staged));
    d.store
        .set_stage("src/graph/lanes.ts", StageState::Unstaged);
    assert_eq!(d.wip_st("src/graph/lanes.ts"), Some(StageState::Unstaged));
}

#[test]
fn stages_hunks_partial_then_full() {
    let d = demo();
    d.set(|s| s.sel_file = Some(wip_file("src/graph/lanes.ts")));
    d.store.stage_hunk(0);
    assert_eq!(d.wip_st("src/graph/lanes.ts"), Some(StageState::Partial));
    d.store.stage_hunk(1);
    assert_eq!(d.wip_st("src/graph/lanes.ts"), Some(StageState::Staged));
    d.store.stage_hunk(0);
    d.store.stage_hunk(1);
    assert_eq!(d.wip_st("src/graph/lanes.ts"), Some(StageState::Unstaged));
}

#[test]
fn stages_selected_lines() {
    let d = demo();
    d.set(|s| {
        s.sel_file = Some(wip_file("src/graph/lanes.ts"));
        s.sel_lines = ["0:2".to_owned(), "0:3".to_owned()].into();
    });
    d.store.stage_lines();
    assert_eq!(d.wip_st("src/graph/lanes.ts"), Some(StageState::Partial));
    assert!(d.st().sel_lines.is_empty());
    assert_eq!(d.last_toast().msg, "Staged 2 lines of lanes.ts");
}

#[test]
fn discard_asks_first_and_is_undoable() {
    let d = demo();
    d.store.discard("src/graph/lanes.ts");
    assert_eq!(
        d.st().confirm.as_ref().map(|c| c.title.as_str()),
        Some("Discard changes to lanes.ts?")
    );
    assert_eq!(d.st().wip.len(), 6);
    d.store.run_confirm();
    assert!(d.wip_st("src/graph/lanes.ts").is_none());
    d.store.undo();
    assert!(d.wip_st("src/graph/lanes.ts").is_some());
}

// ---------------------------------------------------------------- commit

#[test]
fn needs_something_staged_and_a_summary() {
    let d = demo();
    d.store.unstage_all();
    d.store.commit(false);
    assert!(d.last_toast().msg.contains("Nothing staged"));
    d.store.stage_all();
    d.store.commit(false);
    assert_eq!(d.last_toast().msg, "Write a summary first");
}

#[test]
fn runs_the_pre_commit_hook_which_fails_once_then_commits_on_retry() {
    let d = demo();
    d.set(|s| "Palette ranking tweaks".clone_into(&mut s.summary));
    let before = d.st().commits.len();
    d.store.commit(false);
    assert_eq!(
        d.st().hook.map(|h| (h.running, h.failed)),
        Some((true, false))
    );
    d.advance(1100);
    assert_eq!(
        d.st().hook.map(|h| (h.running, h.failed)),
        Some((false, true))
    );
    d.store.retry_hook();
    d.advance(1100);
    assert!(d.st().hook.is_none());
    assert_eq!(d.st().commits.len(), before + 1);
    let c = d.last_commit();
    assert_eq!(c.msg, "Palette ranking tweaks");
    assert_eq!(c.lane, lane::DEVELOP);
    assert_eq!(
        c.files
            .unwrap()
            .iter()
            .map(|f| f.p.as_str())
            .collect::<Vec<_>>(),
        ["src/palette/rank.ts", "package.json"]
    );
    assert_eq!(d.wip_st("src/palette/rank.ts"), Some(StageState::Unstaged));
    assert!(d.wip_st("package.json").is_none());
    assert_eq!(d.st().lanes[lane::DEVELOP].ahead, 2);
    assert_eq!(d.st().summary, "");
}

#[test]
fn commits_immediately_with_no_verify_and_can_push_afterwards() {
    let d = demo();
    d.set(|s| {
        "x".clone_into(&mut s.summary);
        s.skip_hooks = true;
    });
    d.store.commit(true);
    assert_eq!(d.last_toast().kind, Some(ToastKind::Error));
    assert!(d.last_toast().msg.contains("Push rejected"));
}

#[test]
fn commit_with_no_verify_from_the_hook_failure() {
    let d = demo();
    d.set(|s| "y".clone_into(&mut s.summary));
    d.store.commit(false);
    d.advance(1100);
    d.store.commit_without_hooks();
    assert!(d.st().skip_hooks);
    assert_eq!(d.last_commit().msg, "y");
}

#[test]
fn amends_the_head_commit() {
    let d = demo();
    d.store.toggle_amend();
    assert_eq!(d.st().summary, "Command palette fuzzy ranking");
    d.set(|s| {
        "Fuzzy ranking v2".clone_into(&mut s.summary);
        s.skip_hooks = true;
    });
    let n = d.st().commits.len();
    d.store.commit(false);
    assert_eq!(d.st().commits.len(), n);
    assert_eq!(
        head_of(&d.st().commits, lane::DEVELOP).map(|c| c.msg.clone()),
        Some("Fuzzy ranking v2".to_owned())
    );
    assert_eq!(d.last_toast().msg, "Amended \"Fuzzy ranking v2\"");
    d.store.toggle_amend();
    d.store.toggle_amend();
    assert!(!d.st().amend);
    assert_eq!(d.st().summary, "");
}

#[test]
fn refuses_while_a_rebase_is_in_progress() {
    let d = demo();
    let snap = snapshot_of(&d.st());
    let pending = d.st().commits[0].clone();
    d.set(|s| {
        s.rebase = Some(Box::new(RebaseState {
            snap,
            pending,
            resolved: false,
        }));
    });
    d.store.commit(false);
    assert_eq!(d.last_toast().msg, "Finish or abort the rebase first");
}

// ---------------------------------------------------------------- remotes

#[test]
fn fetch_shows_progress_then_updates_last_fetch() {
    let d = demo();
    d.store.fetch();
    assert_eq!(
        d.st().op.as_ref().map(|o| o.label.as_str()),
        Some("Fetching origin, upstream")
    );
    d.advance(800);
    assert!(d.st().op.as_ref().unwrap().pct > 0);
    d.store.fetch();
    d.advance(1000);
    assert!(d.st().op.is_none());
    assert_eq!(d.st().last_fetch, "just now");
}

#[test]
fn operations_can_be_cancelled() {
    let d = demo();
    d.store.fetch();
    d.store.cancel_op();
    d.advance(5000);
    assert!(d.st().op.is_none());
    assert_eq!(d.st().last_fetch, "4 min ago");
}

#[test]
fn pull_brings_in_the_remote_commit_and_replays_local_work() {
    let d = demo();
    let local = lane_commits(&d.st().commits, lane::DEVELOP)
        .into_iter()
        .filter(|c| c.col > 17)
        .count();
    d.store.pull();
    d.advance(1400);
    assert_eq!(d.st().lanes[lane::DEVELOP].behind, 0);
    let st = d.st();
    let lane = lane_commits(&st.commits, lane::DEVELOP);
    let up = lane[lane.len() - 1 - local];
    assert_eq!(up.msg, "Palette: recent commands section");
    assert_eq!(up.parents, ["c17"]);
    assert_eq!(lane[lane.len() - 1].id, "c22");
    d.store.pull();
    d.advance(1000);
    assert_eq!(d.last_toast().msg, "develop is already up to date");
}

#[test]
fn push_is_rejected_when_behind_offering_pull_or_force_push() {
    let d = demo();
    d.store.push();
    let t = d.last_toast();
    assert_eq!(t.kind, Some(ToastKind::Error));
    assert_eq!(
        t.actions
            .iter()
            .map(|a| a.label.as_str())
            .collect::<Vec<_>>(),
        ["Pull (rebase)", "Force push with lease…"]
    );
    t.actions[1].run.run();
    assert_eq!(d.st().modal, Some(Modal::ForcePush));
    d.store.force_push();
    d.advance(1600);
    let l = d.st().lanes[lane::DEVELOP].clone();
    assert_eq!(
        (l.ahead, l.behind, l.remote.as_deref()),
        (0, 0, Some("c22"))
    );
    t.actions[0].run.run();
    assert!(
        d.st()
            .op
            .as_ref()
            .unwrap()
            .label
            .contains("Pulling develop")
    );
}

#[test]
fn push_sends_local_commits_when_up_to_date() {
    let d = demo();
    d.store.pull();
    d.advance(1400);
    d.store.push();
    d.advance(1600);
    assert_eq!(d.st().lanes[lane::DEVELOP].ahead, 0);
    d.store.push();
    assert_eq!(d.last_toast().msg, "develop is already pushed");
}

#[test]
fn a_branch_without_upstream_asks_where_to_push() {
    let d = demo();
    d.set(|s| {
        s.head = lane::CRLF;
        s.wip.clear();
    });
    d.store.push();
    assert_eq!(d.st().modal, Some(Modal::PushUpstream));
    assert_eq!(d.st().new_branch, "fix/crlf-diff");
    d.store.push_upstream();
    d.advance(1400);
    assert_eq!(
        d.st().lanes[lane::CRLF].up.as_deref(),
        Some("origin/fix/crlf-diff")
    );
}

#[test]
fn pull_mode_menu() {
    let d = demo();
    d.store.set_pull_mode(PullMode::Rebase, "Rebase");
    assert_eq!(d.st().pull_mode, PullMode::Rebase);
    assert_eq!(d.last_toast().msg, "Default pull: Rebase");
}

// ---------------------------------------------------------------- stash

#[test]
fn stashes_and_pops() {
    let d = demo();
    d.store.stash();
    assert_eq!(d.st().wip, []);
    assert_eq!(
        d.st().stashes[0].msg,
        "WIP on develop: Command palette fuzzy ranking"
    );
    d.store.stash();
    assert_eq!(d.last_toast().msg, "No local changes to stash");
    d.store.pop_top();
    assert_eq!(d.st().wip.len(), 6);
    assert_eq!(d.st().stashes.len(), 3);
}

#[test]
fn pop_on_an_empty_list_and_drop_with_confirmation() {
    let d = demo();
    d.set(|s| s.stashes.clear());
    d.store.pop(0);
    assert_eq!(d.last_toast().msg, "No stashes");
    d.set(|s| {
        s.stashes = vec![Stash {
            base: "c1".to_owned(),
            msg: "m".to_owned(),
            files: Vec::new(),
        }];
    });
    d.store.drop_stash(0);
    d.store.run_confirm();
    assert_eq!(d.st().stashes, []);
}

// ---------------------------------------------------------------- branches

#[test]
fn checkout_with_local_changes_asks_what_to_do() {
    let d = demo();
    d.store.checkout(lane::MAIN);
    assert_eq!(d.st().modal, Some(Modal::Checkout));
    d.store.do_checkout(CheckoutMode::Bring);
    assert_eq!(d.st().head, lane::MAIN);
    assert_eq!(d.st().wip.len(), 6);
}

#[test]
fn checkout_can_stash_the_changes() {
    let d = demo();
    d.store.checkout(lane::MAIN);
    d.store.do_checkout(CheckoutMode::Stash);
    assert_eq!(d.st().head, lane::MAIN);
    assert_eq!(d.st().wip, []);
    assert_eq!(d.st().stashes.len(), 4);
}

#[test]
fn checkout_of_a_clean_tree_is_immediate_same_branch_is_a_no_op() {
    let d = demo();
    d.set(|s| s.wip.clear());
    d.store.checkout(lane::DEVELOP);
    assert_eq!(d.st().hist, []);
    d.store.checkout(lane::MAIN);
    assert_eq!(d.st().head, lane::MAIN);
}

#[test]
fn creates_a_branch_at_the_selected_commit_or_head() {
    let d = demo();
    d.store.new_branch_here();
    assert_eq!(d.st().branch_at.as_deref(), Some("c22"));
    d.set(|s| "  ".clone_into(&mut s.new_branch));
    d.store.create_branch();
    assert_eq!(d.st().refs, []);
    d.set(|s| "feature/x".clone_into(&mut s.new_branch));
    d.store.create_branch();
    assert_eq!(d.st().refs.len(), 1);
    assert_eq!(
        (d.st().refs[0].name.as_str(), d.st().refs[0].at.as_str()),
        ("feature/x", "c22")
    );
    d.store.select("c5");
    d.store.new_branch_here();
    assert_eq!(d.st().branch_at.as_deref(), Some("c5"));
}

#[test]
fn merges_one_lane_into_another() {
    let d = demo();
    d.store.merge(lane::MINIMAP, lane::DEVELOP);
    let m = d.last_commit();
    assert_eq!(m.parents, ["c22", "c23"]);
    assert_eq!(m.msg, "Merge feature/graph-minimap into develop");
}

#[test]
fn rebases_a_lane_onto_another() {
    let d = demo();
    d.store.rebase_onto(lane::MINIMAP, lane::MAIN);
    let st = d.st();
    let lane = lane_commits(&st.commits, lane::MINIMAP);
    assert_eq!(lane[0].parents, ["c24"]);
    assert!(lane[0].col > 26);
}

// ---------------------------------------------------------------- scripted conflict rebase

fn start_conflict(d: &Demo) {
    d.store.rebase_onto(lane::CRLF, lane::MAIN);
    d.advance(1000);
}

#[test]
fn stops_on_a_conflict_with_the_merge_tool_open() {
    let d = demo();
    start_conflict(&d);
    assert_eq!(d.st().rebase.as_ref().map(|r| r.resolved), Some(false));
    assert_eq!(d.st().bottom, crate::state::BottomPane::Merge);
    assert_eq!(d.lane_ids(lane::CRLF), ["c15", "c21"]);
    d.store.start_conflict_rebase();
    d.store.continue_rebase();
    assert_eq!(
        d.last_toast().msg,
        "Resolve src/diff/eol.ts before continuing"
    );
}

#[test]
fn resolve_then_continue_replays_the_last_commit() {
    let d = demo();
    start_conflict(&d);
    d.store.mark_resolved();
    assert_eq!(d.last_toast().msg, "Choose a side for every conflict first");
    d.set(|s| s.mc = take_all(ConflictSide::Incoming));
    d.store.mark_resolved();
    assert_eq!(d.st().rebase.as_ref().map(|r| r.resolved), Some(true));
    d.store.continue_rebase();
    assert!(d.st().rebase.is_none());
    assert_eq!(d.lane_ids(lane::CRLF), ["c15", "c21", "c26"]);
    assert!(d.st().lanes[lane::CRLF].conflict.is_none());
    assert_eq!(d.st().sel, Selection::Commit("c26".to_owned()));
}

#[test]
fn abort_restores_the_branch_exactly() {
    let d = demo();
    let before: Vec<Commit> = lane_commits(&d.st().commits, lane::CRLF)
        .into_iter()
        .cloned()
        .collect();
    start_conflict(&d);
    d.store.abort_rebase();
    assert!(d.st().rebase.is_none());
    let after: Vec<Commit> = lane_commits(&d.st().commits, lane::CRLF)
        .into_iter()
        .cloned()
        .collect();
    assert_eq!(after, before);
}

#[test]
fn skip_drops_the_conflicting_commit() {
    let d = demo();
    start_conflict(&d);
    d.store.skip_rebase();
    assert!(d.st().rebase.is_none());
    assert_eq!(d.st().lanes[lane::CRLF].ahead, 2);
}

#[test]
fn blocks_checkout_pull_and_push_meanwhile() {
    let d = demo();
    start_conflict(&d);
    d.store.checkout(lane::MAIN);
    assert_eq!(d.last_toast().msg, "Finish or abort the rebase first");
    d.store.pull();
    d.store.push();
    assert!(d.st().op.is_none());
}

// ---------------------------------------------------------------- interactive rebase

#[test]
fn opens_with_every_commit_picked_applies_the_plan() {
    let d = demo();
    d.store
        .open_interactive_rebase(lane::MINIMAP, lane::DEVELOP);
    assert_eq!(
        d.st().ir.iter().map(|r| r.action).collect::<Vec<_>>(),
        [RebaseAction::Pick; 4]
    );
    d.set(|s| {
        s.ir =
            s.ir.iter()
                .enumerate()
                .map(|(i, r)| TodoItem {
                    action: match i {
                        1 => RebaseAction::Squash,
                        3 => RebaseAction::Drop,
                        _ => r.action,
                    },
                    ..r.clone()
                })
                .collect();
    });
    d.store.run_interactive_rebase();
    let st = d.st();
    let lane = lane_commits(&st.commits, lane::MINIMAP);
    assert_eq!(
        lane.iter().map(|c| c.msg.as_str()).collect::<Vec<_>>(),
        [
            "Minimap: canvas activity strip + Minimap: click to jump",
            "Minimap: heat colouring by commit density",
        ]
    );
    assert_eq!(lane[0].parents, ["c22"]);
    assert!(st.modal.is_none());
}

// ---------------------------------------------------------------- commit actions

#[test]
fn cherry_picks_onto_head() {
    let d = demo();
    d.store.cherry_pick("c24");
    let c = d.last_commit();
    assert_eq!(c.lane, lane::DEVELOP);
    assert_eq!(c.parents, ["c22"]);
    assert_eq!(c.msg, "Update Electron to 38");
}

#[test]
fn reverts_after_confirmation() {
    let d = demo();
    d.store.revert("c24");
    assert!(
        d.st()
            .confirm
            .as_ref()
            .unwrap()
            .body
            .contains(&sha("c24", 40))
    );
    d.store.run_confirm();
    assert_eq!(d.last_commit().msg, "Revert \"Update Electron to 38\"");
}

#[test]
fn drops_a_commit_and_relinks_its_children() {
    let d = demo();
    d.store.drop_commit("c21");
    d.store.run_confirm();
    assert!(d.st().commit("c21").is_none());
    assert_eq!(d.st().commit("c26").unwrap().parents, ["c15"]);
}

#[test]
fn resets_soft_mixed_and_hard() {
    let d = demo();
    d.store.open_reset("c11");
    let target = d.st().commit("c11").cloned();
    assert_eq!(
        d.store
            .reset_lost(target.as_ref())
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["c17", "c22"]
    );
    d.set(|s| s.reset_mode = ResetMode::Soft);
    d.store.do_reset();
    assert_eq!(
        head_of(&d.st().commits, lane::DEVELOP).map(|c| c.id.clone()),
        Some("c11".to_owned())
    );
    assert!(d.st().wip.len() > 6);
    d.store.undo();
    d.store.open_reset("c11");
    d.set(|s| s.reset_mode = ResetMode::Hard);
    d.store.do_reset();
    assert_eq!(d.st().wip, []);
    assert!(d.last_toast().msg.contains("Hard reset develop"));
}

#[test]
fn copies_a_sha() {
    let d = demo();
    let copied = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&copied);
    let _hooks = d.store.register_view(ViewHooks {
        copy_text: Some(Arc::new(move |text: &str| {
            text.clone_into(&mut sink.lock().unwrap());
        })),
        ..ViewHooks::default()
    });
    d.store.copy_sha("c24");
    assert_eq!(d.last_toast().msg, format!("Copied {}", short_sha("c24")));
    assert_eq!(*copied.lock().unwrap(), sha("c24", 40));
}

// ---------------------------------------------------------------- pull requests and clone

#[test]
fn creates_a_draft_pr() {
    let d = demo();
    d.store.open_pull_request_form(lane::CRLF, Some(lane::MAIN));
    assert_eq!(
        d.st().pr_form,
        PrForm {
            src: lane::CRLF,
            dst: lane::MAIN,
            title: String::new(),
            draft: true
        }
    );
    d.store.create_pull_request();
    assert_eq!(d.st().lanes[lane::CRLF].pr, Some(45));
    assert_eq!(d.last_toast().msg, "Opened draft PR #45: fix/crlf-diff");
}

#[test]
fn merging_pr_42_warns_about_the_failing_check() {
    let d = demo();
    d.store.merge_pull_request();
    assert!(
        d.st()
            .confirm
            .as_ref()
            .unwrap()
            .title
            .contains("failing check")
    );
    d.store.run_confirm();
    assert_eq!(
        d.last_commit().msg,
        "Merge feature/oauth-login into develop"
    );
}

#[test]
fn validates_the_clone_url_and_reports_progress() {
    let d = demo();
    d.store.open_modal(Modal::Clone);
    // The URL starts empty (the dialog shows an example as the hint), which is no Git URL.
    assert_eq!(d.st().clone.url, "");
    d.store.start_clone();
    assert_eq!(d.last_toast().kind, Some(ToastKind::Error));
    assert!(d.st().clone.pct.is_none());
    d.set(|s| "not a url".clone_into(&mut s.clone.url));
    d.store.start_clone();
    assert_eq!(d.last_toast().kind, Some(ToastKind::Error));
    d.set(|s| "git@github.com:a/b.git".clone_into(&mut s.clone.url));
    d.store.start_clone();
    d.advance(1100);
    // Progress ticks every 80 ms over 2.2 s: the last tick before 1.1 s is at 1.04 s (47%).
    assert_eq!(d.st().clone.pct, Some(47));
    d.advance(1200);
    assert!(d.st().clone.pct.is_none());
    assert!(d.st().modal.is_none());
    d.set(|s| s.active = 1);
    d.last_toast().actions[0].run.run();
    assert_eq!(d.st().active, 0);
}

// ---------------------------------------------------------------- layout and palette

#[test]
fn tabs_open_and_close_keeping_one() {
    let d = demo();
    d.store.new_tab();
    assert_eq!(d.st().tabs.len(), 3);
    assert_eq!(d.st().active, 2);
    d.store.close_tab(2);
    d.store.close_tab(1);
    d.store.close_tab(0);
    assert_eq!(d.st().tabs.len(), 1);
}

#[test]
fn cycles_themes() {
    let d = demo();
    d.store.cycle_theme();
    assert_eq!(d.st().theme, ThemeKind::Light);
    d.store.cycle_theme();
    assert_eq!(d.st().theme, ThemeKind::HighContrast);
    d.store.cycle_theme();
    assert_eq!(d.st().theme, ThemeKind::Dark);
}

#[test]
fn loads_older_commits_up_to_the_total() {
    let d = demo();
    d.set(|s| s.loaded = TOTAL_COMMITS - 100);
    d.store.load_more();
    assert_eq!(d.st().loaded, TOTAL_COMMITS);
}

#[test]
fn hides_and_solos_lanes() {
    let d = demo();
    d.set(|s| s.focus_head = true);
    d.store.toggle_hidden(1);
    assert_eq!(d.st().hidden.get(&1), Some(&true));
    assert!(!d.st().focus_head);
    d.store.toggle_solo(2);
    assert_eq!(d.st().solo, Some(2));
    d.store.toggle_solo(2);
    assert!(d.st().solo.is_none());
}

#[test]
fn closes_menus_and_overlays() {
    let d = demo();
    d.set(|s| {
        s.ctx = Some(ContextMenu {
            x: 1.0,
            y: 1.0,
            id: Some("c1".to_owned()),
            lane: None,
        });
        s.pull_menu = true;
    });
    d.store.close_menus();
    assert!(d.st().ctx.is_none());
    assert!(!d.store.close_all_overlays());
    d.set(|s| s.palette = true);
    assert!(d.store.close_all_overlays());
    assert!(!d.st().palette);
}

#[test]
fn palette_items_run_their_command_and_close_the_palette() {
    let d = demo();
    d.store.open_palette();
    let items = d.store.palette_items();
    assert!(items.iter().any(|i| i.label == "Checkout main"));
    assert!(
        items
            .iter()
            .any(|i| i.section == "Files" && i.label == "package.json")
    );
    let theme = items.iter().find(|i| i.label == "Theme: Light").unwrap();
    d.store.run_palette_item(theme);
    assert!(!d.st().palette);
    assert_eq!(d.st().theme, ThemeKind::Light);
}

#[test]
fn every_palette_command_runs_without_throwing() {
    let d = demo();
    for it in d.store.palette_items() {
        it.run.run();
        d.advance(3000);
        d.store.close_all_overlays();
    }
    assert!(max_col(&d.st().commits) >= 26);
}

#[test]
fn dispose_stops_timers_and_listeners() {
    let d = demo();
    let n = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&n);
    let _guard = d.store.subscribe(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    d.store.fetch();
    d.store.dispose();
    d.advance(5000);
    assert_eq!(n.load(Ordering::SeqCst), 1);
    assert_eq!(d.clock.pending_timers(), 0);
}

// ---------------------------------------------------------------- initial states

#[test]
fn initial_states_match_ts() {
    let with_bridge = crate::store::initial_state(true);
    assert_eq!(with_bridge, AppState::start_screen());
    let demo = crate::store::initial_state(false);
    assert_eq!(
        demo.tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["demo", "linux"]
    );
    assert_eq!(demo.commits.len(), 27);
    assert_eq!(demo.head, lane::DEVELOP);
    assert_eq!(demo.last_fetch, "4 min ago");
    assert_eq!(demo.loaded, 2000);
}
