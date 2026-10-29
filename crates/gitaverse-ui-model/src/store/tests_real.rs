//! `apps/desktop/src/state/real.test.ts`: the store in the desktop app, with real repositories
//! behind a fake bridge.

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::{
    CheckoutPolicy, CredentialAnswer, CredentialKind, CredentialPrompt, DiffTarget, FileDiff,
    GitBridge, HunkSelection, JournalEntry, OpOutcome, OperationKind, PathSet, PullStrategy,
    Remember, RepoOp, RepoOperation, RepoSnapshot, ResetMode, SetUpstream,
};
use crate::demo::DEMO_NOW;
use crate::shared::Shared;
use crate::state::{
    AppState, FileArea, FileSource, HistoryEntry, Modal, Operation, PullMode, SelectedFile,
    Selection, Tab, TabKind, Toast, ToastKind,
};
use crate::store::{AppStore, CheckoutMode, RealRepo, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, bridge_error, oid, snapshot};
use crate::types::{Churn, FileChange, FileStatus, Lane, LaneKind, StageState};

const SHOP: &str = "/home/ana/code/shop";

struct Real {
    clock: FakeClock,
    ex: ManualExecutor,
    bridge: Arc<FakeBridge>,
    store: Arc<AppStore>,
}

fn real() -> Real {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    Real {
        clock,
        ex,
        bridge,
        store,
    }
}

/// A store with `shop` open.
fn shop() -> Real {
    let r = real();
    r.open_shop();
    r
}

impl Real {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn last_toast(&self) -> Toast {
        self.st().toasts.last().cloned().expect("a toast")
    }

    fn settle(&self) {
        self.ex.settle();
    }

    fn open_shop(&self) {
        self.ex.run(self.store.open_repository(SHOP));
    }

    fn set(&self, f: impl FnOnce(&mut AppState)) {
        self.store.update(|s| {
            f(s);
            true
        });
    }

    fn ops(&self) -> Vec<RepoOp> {
        self.bridge.ops()
    }

    fn last_op(&self) -> RepoOp {
        self.ops().last().cloned().expect("an operation")
    }

    fn tab_ids(&self) -> Vec<String> {
        self.st().tabs.iter().map(|t| t.id.clone()).collect()
    }
}

fn paths(p: &[&str]) -> PathSet {
    PathSet::Paths(p.iter().map(|s| (*s).to_owned()).collect())
}

fn hunk(hunk: usize, lines: Option<Vec<usize>>) -> HunkSelection {
    HunkSelection { hunk, lines }
}

fn checkout(target: &str, policy: CheckoutPolicy) -> RepoOp {
    RepoOp::Checkout {
        target: target.to_owned(),
        policy: Some(policy),
        detach: None,
    }
}

fn merge_snapshot() -> RepoSnapshot {
    RepoSnapshot {
        operation: RepoOperation {
            kind: OperationKind::Merge,
            current: None,
            total: None,
            onto: None,
        },
        conflicted: vec!["src/cart.ts".to_owned()],
        ..snapshot()
    }
}

// ---------------------------------------------------------------- startup and opening

#[test]
fn starts_on_a_start_tab_and_loads_recent_repositories() {
    let r = real();
    assert!(r.store.has_bridge());
    assert_eq!(
        r.st().tabs,
        [Tab {
            id: "start".to_owned(),
            name: "New tab".to_owned(),
            kind: TabKind::Start,
            path: None,
            repo_id: None,
        }]
    );
    assert_eq!(r.st().commits, []);
    r.ex.run(r.store.start());
    assert_eq!(
        r.st()
            .recents
            .as_ref()
            .map(|l| l.iter().map(|x| x.name.clone()).collect::<Vec<_>>()),
        Some(vec!["shop".to_owned()])
    );
}

#[test]
fn opens_repositories_named_on_the_command_line() {
    let r = real();
    r.bridge.lock().launch = vec![SHOP.to_owned()];
    r.ex.run(r.store.start());
    assert_eq!(
        r.st().tabs,
        [Tab {
            id: "repo:r1".to_owned(),
            name: "shop".to_owned(),
            kind: TabKind::Repo,
            path: Some(SHOP.to_owned()),
            repo_id: Some("r1".to_owned()),
        }]
    );
}

#[test]
fn opening_replaces_the_start_tab_and_shows_the_snapshot() {
    let r = shop();
    assert_eq!(r.st().tabs.len(), 1);
    assert_eq!(r.st().active, 0);
    assert_eq!(
        r.store.real(),
        Some(RealRepo {
            repo_id: "r1".to_owned(),
            path: SHOP.to_owned()
        })
    );
    assert_eq!(
        r.st()
            .commits
            .iter()
            .map(|c| c.msg.as_str())
            .collect::<Vec<_>>(),
        ["Initial commit", "Add cart", "Topic work", "Fix totals"]
    );
    assert_eq!(
        r.st().repo.as_ref().map(|m| m.head_name.as_str()),
        Some("main")
    );
    assert_eq!(r.st().sel, Selection::Wip);
    assert_eq!(
        r.st().sel_file,
        Some(SelectedFile {
            p: "src/cart.ts".to_owned(),
            s: FileStatus::Modified,
            src: FileSource::Wip,
            area: None,
        })
    );
    assert_eq!(
        r.st()
            .diff
            .as_ref()
            .and_then(|d| d.data.as_ref())
            .map(|d| d.hunks.len()),
        Some(1)
    );
    assert_eq!(r.st().author("ana@example.dev").name, "Ana Ruiz");
    // Commit sizes load in the background.
    assert_ne!(r.bridge.lock().churn_calls.len(), 0);
    let st = r.st();
    assert!(st.commits.iter().all(|c| st.loaded_churn(&c.id).is_some()));
}

#[test]
fn opening_the_same_folder_again_switches_to_its_tab() {
    let r = shop();
    r.store.new_tab();
    assert_eq!(r.st().tabs.len(), 2);
    r.ex.run(r.store.open_repository(SHOP));
    assert_eq!(r.st().tabs.len(), 2);
    assert_eq!(r.st().active, 0);
    assert_eq!(r.bridge.lock().opened.len(), 1);
}

#[test]
fn a_folder_that_is_not_a_repository_shows_an_error() {
    let r = real();
    r.bridge.lock().open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
    assert_eq!(
        r.ex.run(r.store.open_repository("/tmp/nothing")),
        Some(false)
    );
    let t = r.last_toast();
    assert_eq!(t.kind, Some(ToastKind::Error));
    assert_eq!(t.msg, "Could not open /tmp/nothing");
    assert_eq!(t.fix.as_deref(), Some("Not a git repository"));
    assert_eq!(r.st().tabs[0].kind, TabKind::Start);
    assert_eq!(r.st().opening, None);
    assert_eq!(r.st().op, None);
}

#[test]
fn an_open_names_its_folder_until_it_ends_and_refuses_another_meanwhile() {
    let r = real();
    let first = r.store.open_repository(SHOP);
    assert_eq!(r.st().opening.as_deref(), Some(SHOP));
    assert_eq!(
        r.st().op,
        Some(Operation {
            label: format!("Opening {SHOP}"),
            pct: -1
        })
    );
    // A second click, drop or pick while it runs.
    assert_eq!(
        r.ex.run(r.store.open_repository("/home/ana/code/other")),
        Some(false)
    );
    assert_eq!(r.last_toast().msg, "Still opening shop");
    assert_eq!(r.bridge.lock().opened, [SHOP]);
    assert_eq!(r.ex.run(first), Some(true));
    assert_eq!(r.st().opening, None);
    assert_eq!(r.st().op, None);
    assert_eq!(r.st().tabs[0].repo_id.as_deref(), Some("r1"));
    // Once it ended, the next open runs.
    r.store.new_tab();
    assert_eq!(
        r.ex.run(r.store.open_repository("/home/ana/code/other")),
        Some(true)
    );
    assert_eq!(r.bridge.lock().opened.len(), 2);
}

#[test]
fn pick_and_drop_open_folders() {
    let r = real();
    r.ex.run(r.store.pick_repository());
    assert!(r.bridge.lock().pick_folder_calls > 0);
    assert_eq!(r.st().tabs[0].repo_id.as_deref(), Some("r1"));
    r.bridge.lock().folder = None;
    r.ex.run(r.store.pick_repository());
    assert_eq!(r.bridge.lock().opened.len(), 1);
    r.ex.run(r.store.open_dropped(vec!["/dropped/other-repo".to_owned()]));
    assert_eq!(
        r.bridge.lock().opened.last().map(String::as_str),
        Some("/dropped/other-repo")
    );
}

#[test]
fn the_demo_opens_next_to_real_repositories() {
    let r = shop();
    r.store.open_demo();
    assert_eq!(r.tab_ids(), ["repo:r1", "demo"]);
    assert!(r.store.real().is_none());
    assert_eq!(r.st().commits.len(), 27);
    r.store.activate_tab(0);
    assert_eq!(r.st().commits.len(), 4);
    r.store.open_demo();
    assert_eq!(r.st().active, 1);
}

#[test]
fn without_a_bridge_opening_a_folder_explains_the_desktop_app_is_needed() {
    let r = real();
    let browser = AppStore::new(StoreDeps {
        clock: Arc::new(r.clock.clone()),
        bridge: None,
        spawn: r.ex.spawner(),
    });
    r.ex.run(browser.pick_repository());
    assert!(
        browser
            .state()
            .toasts
            .last()
            .unwrap()
            .msg
            .contains("desktop app")
    );
    assert_eq!(r.ex.run(browser.open_repository("/x")), Some(false));
}

// ---------------------------------------------------------------- tabs keep their own state

#[test]
fn switching_saves_and_restores_selection_message_and_filters() {
    let r = shop();
    r.set(|s| {
        "half-written".clone_into(&mut s.summary);
        "cart".clone_into(&mut s.search);
    });
    r.store.open_demo();
    assert_eq!(r.st().summary, "");
    assert_eq!(r.st().search, "");
    r.set(|s| "demo text".clone_into(&mut s.summary));
    r.store.activate_tab(0);
    assert_eq!(r.st().summary, "half-written");
    assert_eq!(r.st().search, "cart");
    r.store.activate_tab(1);
    assert_eq!(r.st().summary, "demo text");
}

#[test]
fn closing_a_real_tab_closes_the_session_the_last_tab_becomes_a_start_tab() {
    let r = shop();
    r.store.open_demo();
    r.store.close_tab(0);
    r.settle();
    assert_eq!(r.bridge.lock().closed, ["r1"]);
    assert_eq!(r.tab_ids(), ["demo"]);
    assert_eq!(r.st().commits.len(), 27);
    r.store.close_tab(0);
    assert_eq!(r.st().tabs[0].kind, TabKind::Start);
}

#[test]
fn closing_the_active_tab_restores_its_neighbour() {
    let r = real();
    r.store.open_demo();
    r.open_shop();
    r.store.activate_tab(0);
    r.store.close_tab(0);
    assert_eq!(r.tab_ids(), ["repo:r1"]);
    assert_eq!(r.st().commits.len(), 4);
}

// ---------------------------------------------------------------- changes on disk

#[test]
fn refreshes_the_active_repository_once_per_burst_of_watcher_events() {
    let r = shop();
    r.bridge.lock().snap = RepoSnapshot {
        wip: Vec::new(),
        ..snapshot()
    };
    r.bridge.emit_changed("r1");
    r.bridge.emit_changed("r1");
    r.clock.advance_ms(300);
    r.settle();
    assert_eq!(r.bridge.lock().refreshes.len(), 1);
    assert_eq!(r.st().wip, []);
    assert!(r.st().sel_file.is_none());
}

#[test]
fn a_refresh_keeps_the_loaded_details_of_the_commits_it_keeps() {
    let r = shop();
    r.store.select(&oid(4));
    r.settle();
    assert!(r.st().extras.get(&oid(4)).is_some());
    let sized = r.st().extras.len();
    // Commit 4 is still there after the first refresh, gone after the second.
    r.bridge.emit_changed("r1");
    r.clock.advance_ms(300);
    r.settle();
    assert_eq!(
        r.st().extras.get(&oid(4)).map(|e| e.body.as_str()),
        Some("Body text")
    );
    assert_eq!(r.st().extras.len(), sized);
    r.bridge.lock().snap = RepoSnapshot {
        commits: snapshot()
            .commits
            .into_iter()
            .filter(|c| c.id != oid(4))
            .collect(),
        ..snapshot()
    };
    r.bridge.emit_changed("r1");
    r.clock.advance_ms(300);
    r.settle();
    let st = r.st();
    assert!(st.extras.get(&oid(4)).is_none());
    assert!(st.extras.iter().all(|(id, _)| st.commit(id).is_some()));
}

#[test]
fn a_background_tab_refreshes_when_it_is_shown_again() {
    let r = shop();
    r.store.open_demo();
    r.bridge.emit_changed("r1");
    r.clock.advance_ms(300);
    r.settle();
    assert_eq!(r.bridge.lock().refreshes, []);
    r.store.activate_tab(0);
    r.settle();
    assert_eq!(r.bridge.lock().refreshes.len(), 1);
}

#[test]
fn progress_events_update_the_running_operation() {
    let r = shop();
    r.set(|s| {
        s.op = Some(Operation {
            label: "Fetching".to_owned(),
            pct: -1,
        });
    });
    r.bridge.emit_progress("r1", "Receiving objects", 40);
    assert_eq!(
        r.st().op,
        Some(Operation {
            label: "Receiving objects".to_owned(),
            pct: 40
        })
    );
}

// ---------------------------------------------------------------- operations go through the core

#[test]
fn stage_unstage_stage_all_discard() {
    let r = shop();
    r.store.set_stage("src/cart.ts", StageState::Staged);
    r.store.set_stage("README.md", StageState::Unstaged);
    r.store.stage_all();
    r.store.unstage_all();
    r.settle();
    r.store.discard("src/cart.ts");
    r.store.run_confirm();
    r.settle();
    assert_eq!(
        r.ops(),
        [
            RepoOp::Stage {
                paths: paths(&["src/cart.ts"])
            },
            RepoOp::Unstage {
                paths: paths(&["README.md"])
            },
            RepoOp::Stage {
                paths: PathSet::All
            },
            RepoOp::Unstage {
                paths: PathSet::All
            },
            RepoOp::Discard {
                paths: vec!["src/cart.ts".to_owned()]
            },
        ]
    );
}

#[test]
fn hunks_and_lines() {
    let r = shop();
    r.store.stage_hunk(0);
    r.set(|s| s.sel_lines = ["0:1".to_owned(), "0:2".to_owned()].into());
    r.store.stage_lines();
    r.store.select_file(
        &FileChange {
            p: "README.md".to_owned(),
            s: FileStatus::Modified,
        },
        FileSource::Wip,
        Some(FileArea::Staged),
    );
    r.store.stage_hunk(0);
    r.store.discard_hunk(0);
    r.store.run_confirm();
    r.settle();
    assert_eq!(
        r.ops(),
        [
            RepoOp::StageHunks {
                path: "src/cart.ts".to_owned(),
                hunks: vec![hunk(0, None)]
            },
            RepoOp::StageHunks {
                path: "src/cart.ts".to_owned(),
                hunks: vec![hunk(0, Some(vec![1, 2]))]
            },
            RepoOp::UnstageHunks {
                path: "README.md".to_owned(),
                hunks: vec![hunk(0, None)]
            },
            RepoOp::DiscardHunks {
                path: "README.md".to_owned(),
                hunks: vec![hunk(0, None)]
            },
        ]
    );
}

#[test]
fn commit_sends_summary_and_description_then_clears_the_commit_form() {
    let r = shop();
    r.set(|s| {
        "Fix tax".clone_into(&mut s.summary);
        "Rounding was off.".clone_into(&mut s.desc);
        s.skip_hooks = true;
    });
    r.store.commit(false);
    r.settle();
    assert_eq!(
        r.ops(),
        [RepoOp::Commit {
            message: "Fix tax\n\nRounding was off.".to_owned(),
            amend: false,
            no_verify: true
        }]
    );
    assert_eq!(r.st().summary, "");
    let t = r.last_toast();
    assert_eq!(t.msg, "Committed \"Fix tax\"");
    assert!(t.undo);
}

#[test]
fn commit_failure_keeps_the_message_and_shows_the_error() {
    let r = shop();
    r.bridge.lock().next_run = Some(Err(bridge_error("HookFailed", "pre-commit hook failed")));
    r.set(|s| "Fix tax".clone_into(&mut s.summary));
    r.store.commit(false);
    r.settle();
    assert_eq!(r.st().summary, "Fix tax");
    let t = r.last_toast();
    assert_eq!(t.kind, Some(ToastKind::Error));
    assert_eq!(t.msg, "pre-commit hook failed");
}

#[test]
fn commit_and_push() {
    let r = shop();
    r.set(|s| "x".clone_into(&mut s.summary));
    r.store.commit(true);
    r.settle();
    let ops = r.ops();
    assert!(matches!(
        ops.as_slice(),
        [RepoOp::Commit { .. }, RepoOp::Push { .. }]
    ));
}

#[test]
fn undo_and_redo_use_the_journal_labels() {
    let r = shop();
    r.bridge.lock().snap = RepoSnapshot {
        journal: vec![
            JournalEntry {
                id: "j1".to_owned(),
                label: "Commit \"Fix tax\"".to_owned(),
                undone: false,
            },
            JournalEntry {
                id: "j2".to_owned(),
                label: "Stage src/cart.ts".to_owned(),
                undone: true,
            },
        ],
        ..snapshot()
    };
    r.ex.run(r.store.refresh(None));
    let label = |l: &str| HistoryEntry {
        label: l.to_owned(),
        snap: None,
    };
    assert_eq!(r.st().hist, [label("Commit \"Fix tax\"")]);
    assert_eq!(r.st().fut, [label("Stage src/cart.ts")]);
    r.store.undo();
    r.store.redo();
    r.settle();
    assert_eq!(r.ops(), [RepoOp::Undo, RepoOp::Redo]);
}

#[test]
fn fetch_pull_by_mode_and_push() {
    let r = shop();
    r.store.fetch();
    r.settle();
    assert_eq!(r.st().last_fetch, "just now");
    r.store.set_pull_mode(PullMode::Rebase, "Rebase");
    r.store.pull();
    r.store.push();
    r.settle();
    assert_eq!(
        r.ops(),
        [
            RepoOp::Fetch,
            RepoOp::Pull {
                mode: PullStrategy::Rebase
            },
            RepoOp::Push {
                force: false,
                set_upstream: None
            },
        ]
    );
}

#[test]
fn a_rejected_push_offers_pull_and_force_push() {
    let r = shop();
    r.bridge.lock().next_run = Some(Err(bridge_error("PushRejected", "non-fast-forward")));
    r.store.push();
    r.settle();
    let t = r.last_toast();
    assert_eq!(t.kind, Some(ToastKind::Error));
    assert_eq!(t.fix.as_deref(), Some("non-fast-forward"));
    t.actions[1].run.run();
    assert_eq!(r.st().modal, Some(Modal::ForcePush));
    r.store.force_push();
    r.settle();
    assert_eq!(
        r.last_op(),
        RepoOp::Push {
            force: true,
            set_upstream: None
        }
    );
}

#[test]
fn a_branch_without_upstream_pushes_to_the_chosen_remote() {
    let r = shop();
    let lane = Lane {
        up: None,
        ..snapshot().lanes[0].clone()
    };
    r.bridge.lock().snap = RepoSnapshot {
        lanes: vec![lane],
        ..snapshot()
    };
    r.ex.run(r.store.refresh(None));
    r.store.push();
    assert_eq!(r.st().modal, Some(Modal::PushUpstream));
    r.store.push_upstream();
    r.settle();
    assert_eq!(
        r.last_op(),
        RepoOp::Push {
            force: false,
            set_upstream: Some(SetUpstream {
                remote: "origin".to_owned(),
                branch: "main".to_owned()
            })
        }
    );
}

#[test]
fn pull_without_upstream_explains() {
    let r = shop();
    r.set(|s| {
        let lane = Lane {
            up: None,
            ..s.lanes[0].clone()
        };
        s.lanes = vec![lane].into();
    });
    r.store.pull();
    assert!(r.last_toast().msg.contains("no upstream"));
}

#[test]
fn checkout_remote_lanes_check_out_their_local_name_local_changes_ask_first() {
    let r = shop();
    r.store.checkout(1);
    assert_eq!(r.st().modal, Some(Modal::Checkout));
    r.store.do_checkout(CheckoutMode::Bring);
    r.settle();
    assert_eq!(r.last_op(), checkout("topic", CheckoutPolicy::Autostash));
    r.store.checkout(1);
    r.store.do_checkout(CheckoutMode::Stash);
    r.settle();
    let ops = r.ops();
    assert_eq!(
        ops[ops.len() - 2..],
        [
            RepoOp::StashPush { message: None },
            checkout("topic", CheckoutPolicy::Refuse)
        ]
    );
    r.set(|s| s.wip.clear());
    r.store.checkout(1);
    r.settle();
    assert_eq!(r.last_op(), checkout("topic", CheckoutPolicy::Refuse));
}

#[test]
fn merged_history_rows_cannot_be_checked_out() {
    let r = shop();
    r.set(|s| {
        s.lanes.push(Lane {
            name: "merged branches".to_owned(),
            color: "#777".to_owned(),
            kind: Some(LaneKind::Merged),
            ..Lane::default()
        });
    });
    r.store.checkout(2);
    assert!(r.last_toast().msg.contains("merged history"));
}

#[test]
fn merge_and_rebase_only_move_the_checked_out_branch() {
    let r = shop();
    r.store.merge(1, 0);
    r.store.rebase_onto(0, 1);
    r.settle();
    assert_eq!(
        r.ops(),
        [
            RepoOp::Merge {
                source: "origin/topic".to_owned()
            },
            RepoOp::Rebase {
                onto: "origin/topic".to_owned()
            },
        ]
    );
    r.store.merge(0, 1);
    assert!(r.last_toast().msg.contains("Check out origin/topic first"));
    r.store.rebase_onto(1, 0);
    assert!(r.last_toast().msg.contains("Check out origin/topic first"));
}

#[test]
fn conflicts_after_an_operation_are_reported_continue_skip_and_abort() {
    let r = shop();
    r.bridge.lock().next_run = Some(Ok(OpOutcome {
        message: String::new(),
        warnings: vec!["Auto-merging src/cart.ts".to_owned()],
        conflicts: true,
        snapshot: merge_snapshot(),
    }));
    r.store.merge(1, 0);
    r.settle();
    assert_eq!(
        r.st().repo.as_ref().map(|m| m.operation.kind),
        Some(OperationKind::Merge)
    );
    assert!(
        r.st()
            .toasts
            .iter()
            .any(|t| t.msg.starts_with("Stopped on conflicts"))
    );
    assert_eq!(r.last_toast().msg, "Auto-merging src/cart.ts");
    r.store.continue_rebase();
    r.store.skip_rebase();
    r.store.abort_rebase();
    r.settle();
    let ops = r.ops();
    assert_eq!(
        ops[ops.len() - 3..],
        [RepoOp::Continue, RepoOp::Skip, RepoOp::Abort]
    );
}

#[test]
fn commit_actions_cherry_pick_revert_reset_detached_checkout() {
    let r = shop();
    r.store.cherry_pick(&oid(3));
    r.store.revert(&oid(2));
    r.store.run_confirm();
    r.store.open_reset(&oid(2));
    r.set(|s| s.reset_mode = ResetMode::Hard);
    r.store.do_reset();
    r.store.checkout_commit(&oid(1));
    r.settle();
    assert_eq!(
        r.ops(),
        [
            RepoOp::CherryPick { oid: oid(3) },
            RepoOp::Revert { oid: oid(2) },
            RepoOp::Reset {
                oid: oid(2),
                mode: ResetMode::Hard
            },
            RepoOp::Checkout {
                target: oid(1),
                policy: None,
                detach: Some(true)
            },
        ]
    );
}

#[test]
fn branches_create_at_a_commit_delete_with_confirmation() {
    let r = shop();
    r.store.open_branch_at(&oid(2));
    r.set(|s| "feature/tax".clone_into(&mut s.new_branch));
    r.store.create_branch();
    r.store.delete_branch("old");
    r.store.run_confirm();
    r.settle();
    assert_eq!(
        r.ops(),
        [
            RepoOp::CreateBranch {
                name: "feature/tax".to_owned(),
                at: oid(2),
                checkout: false
            },
            RepoOp::DeleteBranch {
                name: "old".to_owned(),
                force: true
            },
        ]
    );
}

#[test]
fn stashes_push_pop_drop() {
    let r = shop();
    r.store.stash();
    r.store.pop(0);
    r.store.drop_stash(0);
    r.store.run_confirm();
    r.settle();
    assert_eq!(
        r.ops(),
        [
            RepoOp::StashPush { message: None },
            RepoOp::StashPop { index: 0 },
            RepoOp::StashDrop { index: 0 },
        ]
    );
}

#[test]
fn not_yet_connected_features_say_so() {
    let r = shop();
    r.store.open_interactive_rebase(0, 1);
    assert!(r.st().modal.is_none());
    assert!(r.last_toast().msg.contains("isn't connected"));
    r.store.drop_commit(&oid(2));
    r.store.open_pull_request_form(0, None);
    r.set(|s| "https://example.com/a.git".clone_into(&mut s.clone.url));
    r.store.start_clone();
    assert!(
        r.st()
            .toasts
            .iter()
            .filter(|t| t.msg.contains("isn't connected"))
            .count()
            >= 3
    );
}

// ---------------------------------------------------------------- selection, details and diffs

#[test]
fn selecting_a_commit_loads_its_details_and_the_first_file_diff() {
    let r = shop();
    let before = r.st().commits.clone();
    r.store.select(&oid(4));
    r.settle();
    assert_eq!(r.bridge.lock().details_calls, [("r1".to_owned(), oid(4))]);
    // The details go beside the history: the commit list is the same list, not a copy.
    assert!(Shared::ptr_eq(&before, &r.st().commits));
    assert_eq!(r.st().commit(&oid(4)).unwrap().body, "");
    let st = r.st();
    let c = st.detailed(st.commit(&oid(4)).unwrap()).into_owned();
    assert_eq!(c.body, "Body text");
    assert_eq!(c.signed, Some(true));
    assert_eq!(c.co, ["kenji@example.dev"]);
    assert_eq!(
        c.churn,
        Some(Churn {
            add: 12,
            del: 3,
            files: 1
        })
    );
    assert_eq!(
        r.st().sel_file,
        Some(SelectedFile {
            p: "src/cart.ts".to_owned(),
            s: FileStatus::Modified,
            src: FileSource::Commit,
            area: None,
        })
    );
    assert_eq!(
        r.bridge.lock().diff_calls.last().cloned(),
        Some((
            "r1".to_owned(),
            DiffTarget::Commit { oid: oid(4) },
            "src/cart.ts".to_owned()
        ))
    );
    assert_eq!(r.st().author("kenji@example.dev").name, "Kenji Mori");
    // Selecting again uses the loaded details.
    r.store.select_wip();
    r.store.select(&oid(4));
    r.settle();
    assert_eq!(r.bridge.lock().details_calls.len(), 1);
}

#[test]
fn staged_files_show_the_staged_side() {
    let r = shop();
    r.store.select_file(
        &FileChange {
            p: "README.md".to_owned(),
            s: FileStatus::Modified,
        },
        FileSource::Wip,
        Some(FileArea::Staged),
    );
    r.settle();
    assert_eq!(
        r.bridge.lock().diff_calls.last().cloned(),
        Some(("r1".to_owned(), DiffTarget::Staged, "README.md".to_owned()))
    );
}

#[test]
fn a_cut_diff_reloads_whole_on_request_and_stays_whole_for_the_same_file() {
    let r = shop();
    let file = |p: &str| FileChange {
        p: p.to_owned(),
        s: FileStatus::Modified,
    };
    r.bridge.lock().next_diff = Some(Ok(FileDiff {
        truncated: true,
        note: Some("Diff truncated".to_owned()),
        ..FakeBridge::default_diff("src/cart.ts")
    }));
    r.store
        .select_file(&file("src/cart.ts"), FileSource::Wip, None);
    r.settle();
    let d = r.st().diff.clone().unwrap();
    assert!(!d.full && d.data.is_some_and(|d| d.truncated));
    assert_eq!(r.bridge.lock().diff_full.last(), Some(&false));

    r.store.show_full_diff();
    r.settle();
    let d = r.st().diff.clone().unwrap();
    assert!(d.full && d.data.is_some_and(|d| !d.truncated));
    assert_eq!(r.bridge.lock().diff_full.last(), Some(&true));
    // Asked twice: nothing more to load.
    let calls = r.bridge.lock().diff_full.len();
    r.store.show_full_diff();
    r.settle();
    assert_eq!(r.bridge.lock().diff_full.len(), calls);
    // A reload of the same file (a refresh) stays whole; another file starts cut again.
    r.ex.run(r.store.load_diff());
    assert_eq!(r.bridge.lock().diff_full.last(), Some(&true));
    r.store
        .select_file(&file("README.md"), FileSource::Wip, None);
    r.settle();
    assert_eq!(r.bridge.lock().diff_full.last(), Some(&false));
    assert!(!r.st().diff.clone().unwrap().full);
}

#[test]
fn a_failed_diff_shows_its_error() {
    let r = shop();
    r.bridge.lock().next_diff = Some(Err(bridge_error("Io", "disk error")));
    r.store.select_file(
        &FileChange {
            p: "src/cart.ts".to_owned(),
            s: FileStatus::Modified,
        },
        FileSource::Wip,
        None,
    );
    r.settle();
    let diff = r.st().diff.clone().unwrap();
    assert!(!diff.loading);
    assert_eq!(diff.error.as_deref(), Some("disk error"));
}

#[test]
fn load_older_asks_for_more_commits_a_complete_history_says_so() {
    let r = shop();
    r.store.load_more();
    assert_eq!(r.last_toast().msg, "The whole history is already loaded");
    r.bridge.lock().snap = RepoSnapshot {
        complete: false,
        ..snapshot()
    };
    r.ex.run(r.store.refresh(None));
    r.store.load_more();
    r.settle();
    assert_eq!(
        r.bridge.lock().refreshes.last().cloned(),
        Some(("r1".to_owned(), Some(1004)))
    );
    assert_eq!(r.last_toast().msg, "Loaded 4 commits");
}

#[test]
fn credential_prompts_open_a_dialog_and_answers_go_back_to_git() {
    let r = shop();
    r.bridge.emit_credential(CredentialPrompt {
        request_id: "q1".to_owned(),
        kind: CredentialKind::Password,
        prompt: "Password for https://ana@host".to_owned(),
        host: None,
        username: None,
    });
    assert_eq!(r.st().modal, Some(Modal::Credential));
    let answer = CredentialAnswer::Credentials {
        username: Some("ana".to_owned()),
        password: Some("s3cret".to_owned()),
        remember: Some(Remember::Never),
    };
    r.ex.run(r.store.respond_credential(answer.clone()));
    assert_eq!(
        r.bridge.lock().credential_answers,
        [("q1".to_owned(), answer)]
    );
    assert!(r.st().modal.is_none());
    r.bridge.emit_credential(CredentialPrompt {
        request_id: "q2".to_owned(),
        kind: CredentialKind::Passphrase,
        prompt: "Passphrase".to_owned(),
        host: None,
        username: None,
    });
    r.store.close_all_overlays();
    r.settle();
    assert_eq!(
        r.bridge.lock().credential_answers.last().cloned(),
        Some(("q2".to_owned(), CredentialAnswer::Decline))
    );
}

#[test]
fn the_terminal_opens_in_the_repository_folder() {
    let r = shop();
    r.store.open_terminal();
    r.settle();
    assert_eq!(r.bridge.lock().terminals, [SHOP]);
    assert!(r.last_toast().msg.contains(SHOP));
}

#[test]
fn the_palette_lists_real_branches_and_open_repositories_without_demo_scripts() {
    let r = shop();
    let labels: Vec<String> = r
        .store
        .palette_items()
        .into_iter()
        .map(|i| i.label)
        .collect();
    assert!(labels.iter().any(|l| l == "Checkout main"));
    assert!(labels.iter().any(|l| l == "shop"));
    assert!(labels.iter().any(|l| l == "Open repository…"));
    assert!(!labels.iter().any(|l| l == "Rebase fix/crlf-diff onto main"));
}

// ---------------------------------------------------------------- cancellation (Rust tests)
//
// rust-coding-standards.md §15.4: every bridge call carries a token; superseded diff, details
// and churn loads are cancelled, and so is everything when the store is disposed. TS had no
// cancellation (stale results were dropped by key).

/// `shop` with `n` commits on one lane, none of them with a known size.
fn long_history(n: u64) -> RepoSnapshot {
    let commits = (1..=n)
        .map(|k| crate::types::Commit {
            id: oid(k),
            parents: if k == 1 { Vec::new() } else { vec![oid(k - 1)] },
            msg: format!("Commit {k}"),
            author: "ana@example.dev".to_owned(),
            col: u32::try_from(k - 1).unwrap(),
            ..crate::types::Commit::default()
        })
        .collect();
    RepoSnapshot {
        commits,
        ..snapshot()
    }
}

#[test]
fn selecting_another_commit_cancels_the_details_load_of_the_previous_one() {
    let r = shop();
    r.store.select(&oid(4));
    r.store.select(&oid(2));
    let tokens = r.bridge.lock().tokens_of("details");
    assert_eq!(tokens.len(), 2);
    assert!(tokens[0].is_cancelled());
    assert!(!tokens[1].is_cancelled());
    r.settle();
    // The cancelled load's result is dropped; the current one is applied.
    assert!(
        r.st()
            .extras
            .get(&oid(4))
            .is_none_or(|e| e.files.is_none() && e.body.is_empty())
    );
    assert_eq!(
        r.st().extras.get(&oid(2)).map(|e| e.body.as_str()),
        Some("Body text")
    );
    assert!(
        r.st()
            .toasts
            .iter()
            .all(|t| t.kind != Some(ToastKind::Error))
    );
}

#[test]
fn a_newer_diff_load_cancels_the_previous_one_and_clearing_the_file_cancels_it_too() {
    let r = shop();
    r.store.select(&oid(4));
    r.settle();
    let first = r.store.load_diff();
    let second = r.store.load_diff();
    let tokens = r.bridge.lock().tokens_of("diff");
    let n = tokens.len();
    assert!(tokens[n - 2].is_cancelled());
    assert!(!tokens[n - 1].is_cancelled());
    r.ex.run(first);
    r.ex.run(second);
    let diff = r.st().diff.clone().unwrap();
    assert!(!diff.loading);
    assert!(diff.data.is_some());
    assert!(diff.error.is_none());

    let pending = r.store.load_diff();
    let running = r.bridge.lock().tokens_of("diff").last().cloned().unwrap();
    r.set(|s| s.sel_file = None);
    r.ex.run(r.store.load_diff());
    assert!(running.is_cancelled());
    r.ex.run(pending);
    assert!(r.st().diff.is_none());
}

#[test]
fn a_new_churn_load_supersedes_the_running_one_without_asking_twice() {
    let r = shop();
    let snap = long_history(100);
    r.bridge.lock().churn_calls.clear();
    r.store.apply_snapshot("r1", &snap);
    r.store.apply_snapshot("r1", &snap);
    r.settle();
    let calls = r.bridge.lock().churn_calls.clone();
    // The superseded load stopped before its first request; the new one asked for every
    // commit once, newest first, in chunks (the four of the first snapshot were asked when
    // `shop` opened).
    assert_eq!(
        calls.iter().map(|(_, c)| c.len()).collect::<Vec<_>>(),
        [40, 40, 16]
    );
    let mut asked: Vec<String> = calls.into_iter().flat_map(|(_, c)| c).collect();
    assert_eq!(asked.first(), Some(&oid(100)));
    asked.sort();
    asked.dedup();
    assert_eq!(asked.len(), 96);
    assert!(
        r.bridge
            .lock()
            .tokens_of("churn")
            .iter()
            .all(|t| !t.is_cancelled())
    );
    assert!((5..=100).all(|k| r.st().loaded_churn(&oid(k)).is_some()));
}

#[test]
fn closing_a_tab_cancels_its_churn_load() {
    let r = shop();
    r.bridge.lock().churn_calls.clear();
    r.store.apply_snapshot("r1", &long_history(100));
    r.store.close_tab(0);
    r.settle();
    assert_eq!(r.bridge.lock().closed, ["r1"]);
    assert_eq!(r.bridge.lock().churn_calls, []);
}

#[test]
fn closing_a_tab_forgets_its_churn_requests_and_its_authors() {
    let r = shop();
    let other = long_history(3);
    let commits = other
        .commits
        .iter()
        .map(|c| crate::types::Commit {
            author: "bo@example.dev".to_owned(),
            ..c.clone()
        })
        .collect();
    r.bridge.lock().snap = RepoSnapshot {
        repo_id: "r2".to_owned(),
        commits,
        authors: [(
            "bo@example.dev".to_owned(),
            crate::types::Author {
                name: "Bo".to_owned(),
                color: "#8FD3B6".to_owned(),
                initials: None,
            },
        )]
        .into(),
        ..other
    };
    r.ex.run(r.store.open_repository("/home/ana/code/other"));
    r.settle();
    assert_eq!(r.tab_ids(), ["repo:r1", "repo:r2"]);
    assert!(r.store.inner().churn_asked.contains_key("r1"));
    let keys = |r: &Real| r.st().authors.keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&r), ["ana@example.dev", "bo@example.dev"]);

    r.store.close_tab(0);
    r.settle();
    assert!(!r.store.inner().churn_asked.contains_key("r1"));
    assert_eq!(keys(&r), ["bo@example.dev"]);

    r.store.close_tab(0);
    r.settle();
    assert!(r.store.inner().churn_asked.is_empty());
    assert!(r.st().authors.is_empty());
}

#[test]
fn dispose_cancels_the_running_loads_and_later_calls_start_cancelled() {
    let r = shop();
    let opened = r.bridge.lock().tokens_of("open");
    assert!(!opened[0].is_cancelled());
    r.store.select(&oid(4));
    r.store.dispose();
    assert!(opened[0].is_cancelled());
    assert!(r.bridge.lock().tokens_of("details")[0].is_cancelled());
    r.settle();
    assert!(
        r.st()
            .extras
            .get(&oid(4))
            .is_none_or(|e| e.files.is_none() && e.body.is_empty())
    );
    r.ex.run(r.store.refresh(None));
    assert!(r.bridge.lock().tokens_of("refresh")[0].is_cancelled());
}
