//! The store half of the whole-window tests `apps/desktop/src/App.test.tsx` and
//! `AppReal.test.tsx`: the same user flows, driven through store actions and the keyboard map
//! instead of the DOM, with the checks on state that the views render. The view crates own
//! those cases (their `PARITY.md` rows) and port them as GPUI view tests; these supplements
//! pin the view model the views are built on.

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::{GitBridge, OperationKind, RepoOp, RepoOperation, RepoSnapshot};
use crate::demo::{DEMO_NOW, lane, make_commits, short_sha};
use crate::fuzzy::FUZZY_LIMIT;
use crate::graph::matches_search;
use crate::keyboard::{KeyInput, handle_key, palette_results};
use crate::merge::{ConflictSide, take_all, unresolved_count};
use crate::rebase::plan_rebase;
use crate::state::{AppState, BottomPane, Modal, PullMode, RebaseAction, ThemeKind, TodoItem};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, oid, snapshot};
use crate::types::StageState;

struct Window {
    clock: FakeClock,
    ex: ManualExecutor,
    store: Arc<AppStore>,
}

fn window(bridge: Option<Arc<FakeBridge>>) -> Window {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: bridge.map(|b| b as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    Window { clock, ex, store }
}

impl Window {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn toast_msgs(&self) -> Vec<String> {
        self.st().toasts.iter().map(|t| t.msg.clone()).collect()
    }

    fn advance(&self, ms: u64) {
        self.clock.advance_ms(ms);
        self.ex.settle();
    }

    fn press(&self, e: &KeyInput) {
        handle_key(&self.store, e);
    }

    fn staged_count(&self) -> usize {
        self.st()
            .wip
            .iter()
            .filter(|f| f.st != StageState::Unstaged)
            .count()
    }
}

/// App.test.tsx `stages a file and undoes it from the toast` ("Commit 3 files", then 2).
#[test]
fn stages_a_file_and_undoes_it() {
    let w = window(None);
    assert_eq!(w.staged_count(), 2);
    w.store.set_stage("src/graph/lanes.ts", StageState::Staged);
    assert_eq!(w.staged_count(), 3);
    w.store.undo();
    assert_eq!(w.staged_count(), 2);
}

/// App.test.tsx `commit runs the hook, shows the failure, then commits with --no-verify`.
#[test]
fn commit_runs_the_hook_shows_the_failure_then_commits_with_no_verify() {
    let w = window(None);
    w.store.update(|s| {
        "Rank palette results".clone_into(&mut s.summary);
        true
    });
    assert_eq!(w.st().summary.chars().count(), 20);
    w.store.commit(false);
    assert!(w.st().hook.is_some_and(|h| h.running));
    w.advance(1100);
    assert!(w.st().hook.is_some_and(|h| h.failed));
    w.store.commit_without_hooks();
    assert!(
        w.toast_msgs()
            .contains(&"Committed \"Rank palette results\"".to_owned())
    );
}

/// App.test.tsx `fetch shows progress in the status bar and can be cancelled`.
#[test]
fn fetch_shows_progress_and_can_be_cancelled() {
    let w = window(None);
    w.store.fetch();
    w.advance(800);
    assert_eq!(
        w.st().op.as_ref().map(|o| o.label.as_str()),
        Some("Fetching origin, upstream")
    );
    w.store.cancel_op();
    assert!(
        w.toast_msgs()
            .contains(&"Operation cancelled — nothing changed".to_owned())
    );
}

/// App.test.tsx `pull options menu sets the default mode`.
#[test]
fn pull_options_menu_sets_the_default_mode() {
    let w = window(None);
    w.store.update(|s| {
        s.pull_menu = true;
        true
    });
    w.store.set_pull_mode(PullMode::FfOnly, "Fast-forward only");
    assert!(!w.st().pull_menu);
    assert!(
        w.toast_msgs()
            .contains(&"Default pull: Fast-forward only".to_owned())
    );
}

/// App.test.tsx `resolves in the merge tool and continues` and `abort puts the branch back`.
#[test]
fn resolves_in_the_merge_tool_and_continues_or_aborts() {
    let w = window(None);
    w.store.rebase_onto(lane::CRLF, lane::MAIN);
    w.advance(1000);
    let blocks = crate::demo::merge_blocks();
    assert_eq!(w.st().bottom, BottomPane::Merge);
    assert_eq!(unresolved_count(&blocks, &w.st().mc), 2);
    w.store.update(|s| {
        s.mc = take_all(ConflictSide::Incoming);
        true
    });
    assert_eq!(unresolved_count(&blocks, &w.st().mc), 0);
    w.store.mark_resolved();
    w.store.continue_rebase();
    assert!(w.st().rebase.is_none());
    assert!(
        w.toast_msgs()
            .contains(&"Rebased fix/crlf-diff onto main — 3 commits replayed".to_owned())
    );

    let w = window(None);
    w.store.rebase_onto(lane::CRLF, lane::MAIN);
    w.advance(1000);
    w.store.abort_rebase();
    assert!(
        w.toast_msgs()
            .contains(&"Rebase aborted — fix/crlf-diff is back where it was".to_owned())
    );
    assert_eq!(w.st().lanes[lane::CRLF].conflict.as_deref(), Some("main"));
}

/// App.test.tsx `Ctrl+P opens the palette and runs the chosen command` and `palette shows
/// "No matches"`.
#[test]
fn ctrl_p_opens_the_palette_and_runs_the_chosen_command() {
    let w = window(None);
    w.press(&KeyInput::new("p").ctrl());
    assert!(w.st().palette);
    w.store.update(|s| {
        "qqqqqq".clone_into(&mut s.pq);
        true
    });
    assert_eq!(palette_results(&w.store).len(), 0);
    w.store.update(|s| {
        "high contrast".clone_into(&mut s.pq);
        true
    });
    w.press(&KeyInput::new("Enter"));
    assert!(!w.st().palette);
    assert_eq!(w.st().theme, ThemeKind::HighContrast);
    assert!(palette_results(&w.store).len() <= FUZZY_LIMIT);
}

/// App.test.tsx `interactive rebase dialog previews the result`.
#[test]
fn interactive_rebase_dialog_previews_the_result() {
    let w = window(None);
    w.press(&KeyInput::new("p").ctrl());
    w.store.update(|s| {
        "interactive rebase".clone_into(&mut s.pq);
        true
    });
    w.press(&KeyInput::new("Enter"));
    assert_eq!(w.st().modal, Some(Modal::InteractiveRebase));
    w.store.update(|s| {
        let reword = TodoItem {
            action: RebaseAction::Reword,
            msg: "Minimap: jump on click".to_owned(),
            ..s.ir[1].clone()
        };
        let fixup = TodoItem {
            action: RebaseAction::Fixup,
            ..s.ir[2].clone()
        };
        s.ir[1] = reword;
        s.ir[2] = fixup;
        true
    });
    let plan = plan_rebase(&w.st().ir);
    assert_eq!(plan[1].n, Some(2));
    assert_eq!(plan[1].msg, "Minimap: jump on click");
    w.store.run_interactive_rebase();
    assert!(
        w.toast_msgs()
            .iter()
            .any(|m| m.starts_with("Rebased feature/graph-minimap onto develop — 3 commits"))
    );
}

/// App.test.tsx `create PR dialog`.
#[test]
fn create_pr_dialog() {
    let w = window(None);
    w.store.open_pull_request_form(lane::CRLF, None);
    assert_eq!(w.st().modal, Some(Modal::PullRequest));
    assert_eq!(w.st().pr_form.dst, lane::DEVELOP);
    w.store.update(|s| {
        s.pr_form.dst = lane::MAIN;
        true
    });
    w.store.create_pull_request();
    assert!(
        w.toast_msgs()
            .contains(&"Opened draft PR #45: fix/crlf-diff".to_owned())
    );
}

/// App.test.tsx `branch dialog creates a ref pill on the graph`.
#[test]
fn branch_dialog_creates_a_ref_pill() {
    let w = window(None);
    w.press(&KeyInput::new("b").ctrl());
    assert_eq!(w.st().modal, Some(Modal::Branch));
    w.store.update(|s| {
        "spike/stars".clone_into(&mut s.new_branch);
        true
    });
    w.store.create_branch();
    assert!(w.st().refs.iter().any(|r| r.name == "spike/stars"));
    assert!(w.st().modal.is_none());
}

/// App.test.tsx `search counts matches` ("4 found").
#[test]
fn search_counts_matches() {
    let s = window(None).st();
    let found = make_commits()
        .iter()
        .filter(|c| matches_search(c, "oauth", short_sha, |a: &str| s.author(a).name))
        .count();
    assert_eq!(found, 4);
}

/// AppReal.test.tsx `a real repository in a merge shows the operation banner` and `the commit
/// menu offers only connected actions`.
#[test]
fn a_real_repository_in_a_merge_aborts_and_checks_out_commits_through_the_core() {
    let bridge = FakeBridge::new();
    bridge.lock().snap = RepoSnapshot {
        operation: RepoOperation {
            kind: OperationKind::Merge,
            current: None,
            total: None,
            onto: None,
        },
        conflicted: vec!["src/cart.ts".to_owned()],
        ..snapshot()
    };
    let w = window(Some(Arc::clone(&bridge)));
    w.ex.run(w.store.open_repository("/home/ana/code/shop"));
    assert_eq!(w.st().repo.as_ref().map(|r| r.conflicted.len()), Some(1));
    w.store.abort_rebase();
    w.store.checkout_commit(&oid(2));
    w.ex.settle();
    assert_eq!(
        bridge.ops(),
        [
            RepoOp::Abort,
            RepoOp::Checkout {
                target: oid(2),
                policy: None,
                detach: Some(true)
            }
        ]
    );
}

/// AppReal.test.tsx `the demo is still one click away`.
#[test]
fn the_demo_is_still_one_click_away() {
    let w = window(Some(FakeBridge::new()));
    w.store.open_demo();
    assert_eq!(w.st().tabs[0].id, "demo");
    assert_eq!(w.st().lanes[lane::CRLF].conflict.as_deref(), Some("main"));
}
