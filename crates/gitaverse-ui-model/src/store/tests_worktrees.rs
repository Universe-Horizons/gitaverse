//! The worktrees of the open repositories in the store, behind a fake bridge.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty call list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::{
    ChangedAreas, CheckoutPolicy, GitBridge, OpOutcome, OperationKind, RepoGenerations, RepoOp,
    RepoSnapshot,
};
use crate::demo::{DEMO_NOW, lane};
use crate::state::{AppState, Modal, Selection, Toast};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, bridge_error, snapshot};
use crate::worktrees::{
    Missing, RemoveStage, SetAside, WORKTREES_SECTION, Worktree, WorktreeAction, WorktreeField,
    WorktreeLoss, WorktreeSource,
};

const SHOP: &str = "/home/ana/code/shop";
const LOGIN: &str = "/home/ana/code/shop-login";
const CART: &str = "/home/ana/code/shop-cart";

struct Shop {
    ex: ManualExecutor,
    bridge: Arc<FakeBridge>,
    store: Arc<AppStore>,
}

fn row(path: &str, branch: &str) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch: Some(branch.to_owned()),
        is_main: path == SHOP,
        ..Worktree::default()
    }
}

fn rows(current: &str, list: &[Worktree]) -> Vec<Worktree> {
    list.iter()
        .cloned()
        .map(|w| Worktree {
            is_current: w.path == current,
            ..w
        })
        .collect()
}

fn three() -> Vec<Worktree> {
    vec![
        row(SHOP, "main"),
        row(LOGIN, "feature/login"),
        row(CART, "feature/cart"),
    ]
}

/// A store with `shop` open, its worktrees `list` read.
fn shop_with(list: &[Worktree]) -> Shop {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    let shop = Shop { ex, bridge, store };
    shop.list(list);
    {
        let mut b = shop.bridge.lock();
        for (id, path) in [("r2", LOGIN), ("r3", CART)] {
            let snap = RepoSnapshot {
                repo_id: id.to_owned(),
                path: path.to_owned(),
                name: path.rsplit('/').next().unwrap().to_owned(),
                ..snapshot()
            };
            b.open_by_path.insert(path.to_owned(), Ok(snap));
        }
    }
    shop.ex.run(shop.store.open_repository(SHOP));
    shop
}

fn shop() -> Shop {
    shop_with(&three())
}

impl Shop {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    /// What git answers from now on, seen from each tab.
    fn list(&self, list: &[Worktree]) {
        let mut b = self.bridge.lock();
        for (id, path) in [("r1", SHOP), ("r2", LOGIN), ("r3", CART)] {
            b.worktrees
                .lists
                .insert(id.to_owned(), Ok(rows(path, list)));
        }
    }

    fn losses(&self, losses: impl IntoIterator<Item = WorktreeLoss>) {
        self.bridge.lock().worktrees.losses = losses.into_iter().map(Ok).collect();
    }

    fn tabs(&self) -> Vec<String> {
        self.st().tabs.iter().map(|t| t.name.clone()).collect()
    }

    fn active(&self) -> String {
        self.st().active_tab().unwrap().name.clone()
    }

    fn last_toast(&self) -> Toast {
        self.st().toasts.last().cloned().expect("a toast")
    }

    fn act(&self, f: impl FnOnce(&AppStore)) {
        f(&self.store);
        self.ex.settle();
    }

    fn names(&self) -> Vec<String> {
        self.st()
            .active_worktrees()
            .map(|w| w.list.iter().map(|w| w.name().to_owned()).collect())
            .unwrap_or_default()
    }
}

fn changed(file: &str) -> WorktreeLoss {
    WorktreeLoss {
        branch: Some("feature/login".to_owned()),
        unstaged: vec![file.to_owned()],
        ..WorktreeLoss::default()
    }
}

fn clean() -> WorktreeLoss {
    WorktreeLoss {
        branch: Some("feature/login".to_owned()),
        ..WorktreeLoss::default()
    }
}

fn removal(force: bool) -> RepoOp {
    RepoOp::WorktreeRemove {
        path: LOGIN.to_owned(),
        force,
        delete_branch: false,
        force_delete_branch: false,
        agreed: String::new(),
    }
}

// ---------------------------------------------------------------------- the list

#[test]
fn an_opened_repository_lists_its_worktrees_and_counts_the_others_two_at_a_time() {
    let mut list = three();
    list.push(row("/home/ana/code/shop-a", "a"));
    list.push(Worktree {
        missing: Some(Missing::NoFolder),
        ..row("/gone/shop-b", "b")
    });
    let s = shop_with(&list);
    s.bridge.lock().worktrees.changes = [(LOGIN.to_owned(), 3), (CART.to_owned(), 0)].into();
    s.act(|st| st.set_window_active(true));
    assert_eq!(
        s.names(),
        ["shop", "shop-a", "shop-b", "shop-cart", "shop-login"]
    );
    let calls = s.bridge.lock().worktrees.changes_calls.clone();
    // Not the tab's own and not the missing one.
    assert_eq!(
        calls.last_chunk::<2>().unwrap(),
        &[
            vec!["/home/ana/code/shop-a".to_owned(), CART.to_owned()],
            vec![LOGIN.to_owned()]
        ]
    );
    let st = s.st();
    let counts: Vec<Option<u32>> = st
        .active_worktrees()
        .unwrap()
        .list
        .iter()
        .map(|w| st.worktree_changes(w))
        .collect();
    // The tab's own count is its working copy; one that can't be read is not known.
    assert_eq!(counts, [Some(2), None, None, Some(0), Some(3)]);
}

#[test]
fn a_list_that_cannot_be_read_shows_none_and_the_repository_opens() {
    let s = shop();
    s.bridge
        .lock()
        .worktrees
        .lists
        .insert("r1".to_owned(), Err(bridge_error("Git", "broken")));
    s.act(|st| st.set_window_active(true));
    assert!(s.st().active_worktrees().is_none());
    assert_eq!(s.tabs(), ["shop"]);
    assert!(s.st().toasts.is_empty());
}

#[test]
fn counts_are_read_on_focus_but_not_after_every_change() {
    let s = shop();
    s.bridge.lock().worktrees.changes = [(LOGIN.to_owned(), 1), (CART.to_owned(), 1)].into();
    s.act(|st| st.set_window_active(true));
    let counted = || s.bridge.lock().worktrees.changes_calls.len();
    let before = counted();
    s.bridge.emit_changed("r1");
    s.ex.settle();
    assert_eq!(counted(), before);
    // A worktree that appeared is counted, the others keep their numbers.
    let mut list = three();
    list.push(row("/home/ana/code/shop-new", "new"));
    s.list(&list);
    s.bridge.emit_changed("r1");
    s.ex.settle();
    assert_eq!(
        s.bridge.lock().worktrees.changes_calls.last().unwrap(),
        &["/home/ana/code/shop-new"]
    );
    let st = s.st();
    assert_eq!(
        st.active_worktrees().unwrap().at(LOGIN).unwrap().changes,
        Some(1)
    );
    s.act(|st| st.set_window_active(false));
    s.act(|st| st.set_window_active(true));
    assert_eq!(counted(), before + 3);
}

#[test]
fn a_change_that_the_snapshot_already_shows_still_reads_the_list() {
    let s = shop();
    let at = |n| Some(RepoGenerations([n; 8]));
    // A load for another reason read the counters after the worktree was added.
    s.bridge.lock().snap = RepoSnapshot {
        generations: at(5),
        ..snapshot()
    };
    s.bridge.emit_changed_in("r1", ChangedAreas::CONFIG, at(4));
    s.ex.settle();
    s.list(&three()[..2]);
    s.bridge.emit_changed_in("r1", ChangedAreas::REFS, at(5));
    s.ex.settle();
    assert_eq!(s.names(), ["shop", "shop-login"]);
}

#[test]
fn the_list_of_a_background_tab_is_read_again_when_it_is_shown() {
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    s.list(&three()[..2]);
    let reads = || s.bridge.lock().worktrees.list_calls.len();
    let before = reads();
    s.bridge.emit_changed("r1");
    s.ex.settle();
    assert_eq!(reads(), before);
    s.act(|st| st.activate_tab(0));
    assert_eq!(s.names(), ["shop", "shop-login"]);
}

#[test]
fn a_commit_in_the_tab_of_a_worktree_is_counted_when_another_tab_shows_again() {
    let s = shop();
    let count = |n| s.bridge.lock().worktrees.changes = [(LOGIN.to_owned(), n)].into();
    let shown = || {
        let st = s.st();
        st.active_worktrees().unwrap().at(LOGIN).unwrap().changes
    };
    count(3);
    s.act(|st| st.set_window_active(true));
    assert_eq!(shown(), Some(3));
    s.act(|st| st.open_worktree(LOGIN));
    // Only files and the branch of that folder change: nothing of the first tab does.
    count(0);
    s.bridge.emit_changed_in("r2", ChangedAreas::HEAD, None);
    s.ex.settle();
    s.act(|st| st.activate_tab(0));
    assert_eq!(shown(), Some(0));
    // Showing the tabs again, with nothing changed, counts nothing.
    let counted = || s.bridge.lock().worktrees.changes_calls.len();
    let before = counted();
    s.act(|st| st.activate_tab(1));
    s.act(|st| st.activate_tab(0));
    assert_eq!(counted(), before);
}

#[test]
fn closing_the_tab_stops_the_counting() {
    let s = shop();
    s.bridge.lock().worktrees.hold_changes = true;
    s.act(|st| st.set_window_active(true));
    let running = s.bridge.lock().tokens_of("worktree_changes").pop().unwrap();
    assert!(!running.is_cancelled());
    s.act(|st| st.close_tab(0));
    assert!(running.is_cancelled());
    assert!(s.st().worktrees.is_empty());
    let calls = s.bridge.lock().worktrees.changes_calls.len();
    s.bridge.lock().worktrees.changes_held[0].open();
    s.ex.settle();
    assert_eq!(s.bridge.lock().worktrees.changes_calls.len(), calls);
}

// ---------------------------------------------------------------------- opening

#[test]
fn a_worktree_opens_beside_the_tab_of_its_repository_and_then_its_tab_is_shown() {
    let s = shop();
    s.act(AppStore::new_tab);
    s.act(|st| st.activate_tab(0));
    s.act(|st| st.open_worktree(LOGIN));
    assert_eq!(s.tabs(), ["shop", "shop-login", "New tab"]);
    assert_eq!(s.active(), "shop-login");
    s.act(|st| st.activate_tab(0));
    s.act(|st| st.open_worktree(LOGIN));
    assert_eq!(s.active(), "shop-login");
    assert_eq!(s.tabs().len(), 3);
}

#[test]
fn a_missing_worktree_says_why_it_does_not_open() {
    let mut list = three();
    list[1].missing = Some(Missing::NoFolder);
    let s = shop_with(&list);
    s.act(|st| st.open_worktree(LOGIN));
    assert_eq!(s.last_toast().msg, "shop-login can't be opened");
    assert_eq!(s.tabs(), ["shop"]);
}

#[test]
fn the_tab_of_a_worktree_removed_elsewhere_closes_unless_it_holds_a_message() {
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    s.store.update(|s| {
        s.summary = "Half a message".to_owned();
        true
    });
    s.act(|st| st.activate_tab(0));
    s.act(|st| st.open_worktree(CART));
    s.act(|st| st.activate_tab(0));
    s.list(&three()[..1]);
    s.bridge.emit_changed("r1");
    s.ex.settle();
    assert_eq!(s.tabs(), ["shop", "shop-login"]);
    assert_eq!(
        s.last_toast().msg,
        "The worktree shop-cart was removed, so its tab is closed"
    );
}

// ---------------------------------------------------------------------- the tab's own is gone

/// `shop-login` in front, then removed by a terminal: nothing in it can be read any more.
fn removed_in_front() -> Shop {
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    assert_eq!(s.active(), "shop-login");
    remove_login(&s);
    s.bridge.emit_changed("r2");
    s.ex.settle();
    s
}

fn remove_login(s: &Shop) {
    s.list(&[row(SHOP, "main"), row(CART, "feature/cart")]);
    let mut b = s.bridge.lock();
    b.worktrees.gone.push(LOGIN.to_owned());
    let gone = || bridge_error("Io", "Working directory not found");
    b.worktrees.lists.insert("r2".to_owned(), Err(gone()));
    b.next_refreshes = std::iter::repeat_with(|| Err(gone())).take(8).collect();
}

/// How often git was asked about the repository of the removed folder.
fn asked(s: &Shop) -> (usize, usize) {
    let b = s.bridge.lock();
    let lists = b.worktrees.list_calls.iter().filter(|r| *r == "r2").count();
    (b.refreshes.len() + b.status_refreshes.len(), lists)
}

#[test]
fn the_tab_in_front_says_once_that_its_worktree_was_removed() {
    let s = removed_in_front();
    assert!(s.st().toasts.is_empty(), "{:?}", s.st().toasts);
    assert_eq!(s.tabs(), ["shop", "shop-login"]);
    // The other folders stay listed.
    assert_eq!(s.names(), ["shop", "shop-cart"]);
    let list = s.st().active_worktrees().cloned().unwrap();
    assert_eq!(
        list.removed.unwrap().removed_words(),
        "The worktree shop-login was removed"
    );
    // It is still the tab of a worktree, with what was read before.
    assert_eq!(s.st().worktree_tab_of(1), Some("shop"));
    assert!(s.st().repo.is_some());

    // Nothing is tried again: not on a change, not by hand, not when the window is used.
    let before = asked(&s);
    s.bridge.emit_changed("r2");
    s.act(|st| st.set_window_active(true));
    s.ex.run(s.store.refresh(None));
    s.ex.settle();
    assert_eq!(asked(&s), before);
    assert!(s.st().toasts.is_empty());
}

const MOVED: &str = "/home/ana/work/login";

#[test]
fn a_worktree_that_was_moved_is_not_called_removed() {
    // Its tab in front: the banner says where it is, and the rows have it.
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    remove_login(&s);
    let moved = (LOGIN.to_owned(), MOVED.to_owned());
    s.bridge.lock().worktrees.moved.extend([moved]);
    s.bridge.emit_changed("r2");
    s.ex.settle();
    let list = s.st().active_worktrees().cloned().unwrap();
    assert_eq!(
        list.removed.as_ref().unwrap().removed_words(),
        "The worktree shop-login is now in /home/ana/work/login"
    );
    let there = list.at(MOVED).unwrap();
    assert!(!there.is_current && there.branch.as_deref() == Some("feature/login"));

    // Behind another tab it closes, and the message opens the new folder.
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    s.act(|st| st.activate_tab(0));
    s.list(&[
        row(SHOP, "main"),
        row(CART, "feature/cart"),
        row(MOVED, "feature/login"),
    ]);
    s.bridge.emit_changed("r1");
    s.ex.settle();
    assert_eq!(s.tabs(), ["shop"]);
    let said = s.last_toast();
    assert_eq!(
        said.msg,
        "The worktree shop-login is now in /home/ana/work/login, so its tab is closed"
    );
    assert_eq!(said.actions[0].label, "Open it");
    s.bridge.lock().opened.clear();
    said.actions[0].run.run();
    s.ex.settle();
    assert_eq!(s.bridge.lock().opened, [MOVED]);
}

#[test]
fn changes_that_a_missing_worktree_set_aside_can_be_kept_on_a_branch() {
    let mut list = three();
    list[1] = Worktree {
        missing: Some(Missing::NoFolder),
        set_aside: vec![SetAside {
            commit: "c1".to_owned(),
            files: vec!["cart.txt".to_owned()],
        }],
        ..list[1].clone()
    };
    let s = shop_with(&list);
    s.act(AppStore::ask_clean_up_worktrees);
    let confirm = s.st().confirm.clone().unwrap();
    assert!(confirm.danger);
    assert_eq!(confirm.label, "Lose the changes");
    assert_eq!(
        confirm.lost,
        ["1 changed file of shop-login that git set aside: cart.txt"]
    );
    s.act(AppStore::run_confirm_alternative);
    let branch = RepoOp::CreateBranch {
        name: "kept-shop-login-changes".to_owned(),
        at: "c1".to_owned(),
        checkout: false,
    };
    assert_eq!(s.bridge.ops(), [branch, prune(&[LOGIN])]);
    assert_eq!(
        s.last_toast().msg,
        "Git forgot the worktree shop-login. The changes are on kept-shop-login-changes"
    );
}

#[test]
fn opening_the_main_folder_closes_the_tab_of_the_removed_worktree() {
    let s = removed_in_front();
    let main = s.st().active_worktrees().unwrap().main_to_open().cloned();
    s.act(|st| st.open_worktree(&main.unwrap().path));
    assert_eq!(s.tabs(), ["shop"]);
    assert_eq!(
        s.last_toast().msg,
        "The worktree shop-login was removed, so its tab is closed"
    );
    assert!(!s.st().worktrees.contains_key("r2"));
}

#[test]
fn a_typed_message_outlives_the_removed_worktree() {
    let s = removed_in_front();
    s.store.update(|s| {
        s.summary = "Half a message".to_owned();
        true
    });
    s.act(|st| st.activate_tab(0));
    assert_eq!(s.tabs(), ["shop", "shop-login"]);
    s.act(|st| st.activate_tab(1));
    assert_eq!(s.st().summary, "Half a message");
    assert!(s.st().active_worktrees().unwrap().removed.is_some());
    // Copied and cleared, it goes with the tab.
    s.store.update(|s| {
        s.summary = String::new();
        true
    });
    s.act(|st| st.activate_tab(0));
    assert_eq!(s.tabs(), ["shop"]);
}

#[test]
fn an_action_in_a_removed_worktree_says_why_it_fails() {
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    remove_login(&s);
    s.bridge.lock().next_run = Some(Err(bridge_error("Io", "Working directory not found")));
    s.act(|st| st.lock_worktree(CART, None));
    let said: Vec<String> = s.st().toasts.iter().map(|t| t.msg.clone()).collect();
    assert_eq!(said, ["The worktree shop-login was removed"]);
}

#[test]
fn a_removed_worktree_that_is_back_is_read_again() {
    let s = removed_in_front();
    s.list(&three());
    {
        let mut b = s.bridge.lock();
        b.worktrees.gone.clear();
        b.next_refreshes.clear();
    }
    s.act(|st| st.set_window_active(true));
    assert_eq!(s.names(), ["shop", "shop-cart", "shop-login"]);
    let list = s.st().active_worktrees().cloned().unwrap();
    assert!(list.removed.is_none());
    assert!(list.at(LOGIN).unwrap().is_current);
    assert!(s.st().toasts.is_empty());
}

#[test]
fn a_folder_that_is_still_there_keeps_its_ordinary_errors() {
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    remove_login(&s);
    s.bridge.lock().worktrees.gone.clear();
    s.bridge.emit_changed("r2");
    s.ex.settle();
    assert_eq!(s.last_toast().msg, "Could not refresh the repository");
    assert_eq!(s.st().toasts.len(), 1);
}

// ---------------------------------------------------------------------- a branch in use

#[test]
fn a_branch_of_another_worktree_is_not_asked_of_git() {
    let s = shop();
    assert_eq!(
        s.st().worktree_of_branch("feature/login").unwrap().path,
        LOGIN
    );
    assert!(s.st().worktree_of_branch("main").is_none());
    s.act(|st| st.checkout_branch("feature/login", CheckoutPolicy::Refuse));
    let toast = s.last_toast();
    assert_eq!(
        toast.msg,
        "feature/login is checked out in the worktree shop-login"
    );
    assert_eq!(toast.actions[0].label, "Open it");
    s.act(|st| st.delete_branch("feature/login"));
    assert!(s.st().confirm.is_none());
    // Dropped on another branch, "check it out first" would lead nowhere.
    s.act(|st| {
        st.set(|s| {
            let held = s.lanes.len();
            s.lanes.push(crate::Lane {
                name: "feature/login".to_owned(),
                ..crate::Lane::default()
            });
            assert_ne!(s.head, held);
        });
    });
    let held = s.st().lanes.len() - 1;
    for drop in [AppStore::merge, |st: &AppStore, src, dst| {
        st.rebase_onto(dst, src);
    }] {
        s.act(|st| st.set(|s| s.toasts.clear()));
        s.act(|st| drop(st, 0, held));
        assert_eq!(s.last_toast().msg, toast.msg);
        assert_eq!(s.last_toast().actions[0].label, "Open it");
    }
    assert!(s.bridge.ops().is_empty());
    toast.actions[0].run.run();
    s.ex.settle();
    assert_eq!(s.active(), "shop-login");
}

#[test]
fn a_branch_of_a_missing_worktree_offers_to_clean_up() {
    let mut list = three();
    list[1].missing = Some(Missing::NoFolder);
    let s = shop_with(&list);
    s.act(|st| st.checkout_branch("feature/login", CheckoutPolicy::Refuse));
    let toast = s.last_toast();
    assert!(toast.msg.ends_with("but it can't be used"));
    assert!(toast.fix.unwrap().starts_with("The folder isn't there: "));
    toast.actions[0].run.run();
    assert!(s.st().confirm.as_ref().unwrap().body.contains(LOGIN));
}

// ---------------------------------------------------------------------- making one

#[test]
fn a_new_worktree_is_made_in_the_suggested_folder_and_opens() {
    let s = shop();
    s.bridge
        .lock()
        .worktrees
        .occupied
        .push("/home/ana/code/shop-fix-totals".to_owned());
    s.act(AppStore::open_new_worktree);
    assert_eq!(s.st().modal, Some(Modal::NewWorktree));
    s.act(|st| st.set_worktree_name("fix/totals"));
    let made = "/home/ana/code/shop-fix-totals-2";
    let form = s.st().new_worktree.clone().unwrap();
    assert_eq!((form.start.as_str(), form.folder.as_str()), ("main", made));
    s.bridge.lock().open_by_path.insert(
        made.to_owned(),
        Ok(RepoSnapshot {
            repo_id: "r4".to_owned(),
            path: made.to_owned(),
            name: "shop-fix-totals-2".to_owned(),
            ..snapshot()
        }),
    );
    s.act(AppStore::submit_new_worktree);
    assert_eq!(
        s.bridge.ops(),
        [RepoOp::WorktreeAdd {
            path: made.to_owned(),
            source: WorktreeSource::New {
                name: "fix/totals".to_owned(),
                at: "main".to_owned()
            }
        }]
    );
    assert_eq!((s.st().modal, &s.st().new_worktree), (None, &None));
    assert_eq!(s.tabs(), ["shop", "shop-fix-totals-2"]);
    assert_eq!(s.active(), "shop-fix-totals-2");
    assert_eq!(s.st().reveal_worktree.as_deref(), Some(made));
    // The new tab has its own history, so an Undo here would not undo the creation.
    assert!(s.st().toasts.iter().all(|t| !t.undo));
}

#[test]
fn a_typed_or_picked_folder_no_longer_follows_the_branch() {
    let s = shop();
    s.act(|st| st.open_new_worktree_for("origin/topic"));
    let folder = || s.st().new_worktree.clone().unwrap().folder;
    assert_eq!(folder(), "/home/ana/code/shop-topic");
    s.bridge.lock().folder = Some("/wt".to_owned());
    s.act(AppStore::pick_worktree_folder);
    assert_eq!(folder(), "/wt/shop-topic");
    s.act(|st| st.set_worktree_new_branch(true));
    s.act(|st| st.set_worktree_name("fix"));
    assert_eq!(folder(), "/wt/shop-topic");
    s.act(|st| st.set_worktree_folder(""));
    s.act(|st| st.set_worktree_name("fixes"));
    assert_eq!(folder(), "/home/ana/code/shop-fixes");
}

#[test]
fn what_is_wrong_stays_in_the_dialog() {
    let s = shop();
    s.act(AppStore::open_new_worktree);
    s.act(AppStore::submit_new_worktree);
    let form = || s.st().new_worktree.clone().unwrap();
    assert_eq!(form().errors[&WorktreeField::Name], "Enter a branch name.");
    s.act(|st| st.set_worktree_name("fix"));
    assert!(form().errors.is_empty());
    s.act(|st| st.set_worktree_folder("/taken"));
    s.bridge.lock().worktrees.occupied.push("/taken".to_owned());
    s.act(AppStore::submit_new_worktree);
    assert!(form().errors[&WorktreeField::Folder].starts_with("There is already something"));
    assert!(s.bridge.ops().is_empty());
    s.act(|st| st.set_worktree_folder("/free"));
    s.bridge.lock().next_run = Some(Err(bridge_error("Git", "git said no")));
    s.act(AppStore::submit_new_worktree);
    assert_eq!(form().error.as_deref(), Some("git said no"));
    assert!(!form().running);
    // What is about the place is said at the folder.
    let place = "This is inside shop, so it would show up as a new file there.";
    s.bridge.lock().next_run = Some(Err(bridge_error("PreconditionFailed", place)));
    s.act(AppStore::submit_new_worktree);
    assert_eq!(form().errors[&WorktreeField::Folder], place);
    assert_eq!(form().error, None);
    s.act(AppStore::close_modal);
    assert_eq!((s.st().modal, &s.st().new_worktree), (None, &None));
}

// ---------------------------------------------------------------------- removing one

#[test]
fn a_clean_worktree_is_removed_without_force_and_its_branch_stays() {
    let s = shop();
    s.losses([clean()]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    let q = s.st().remove_worktree.clone().unwrap();
    assert_eq!(q.stage, RemoveStage::Asking);
    assert!(q.lost().is_empty() && !q.delete_branch);
    assert!(s.bridge.ops().is_empty());
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(s.bridge.ops(), [removal(false)]);
    assert_eq!((s.st().modal, &s.st().remove_worktree), (None, &None));
    let toast = s.last_toast();
    assert_eq!(toast.msg, "Removed the worktree shop-login");
    assert!(toast.undo);
}

#[test]
fn changes_that_the_question_named_are_removed_with_force() {
    let s = shop();
    s.losses([changed("a.txt")]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(s.bridge.ops(), [removal(true)]);
}

#[test]
fn something_new_right_before_the_removal_asks_again() {
    let s = shop();
    s.losses([changed("a.txt"), changed("b.txt")]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.act(AppStore::confirm_remove_worktree);
    assert!(s.bridge.ops().is_empty());
    let q = s.st().remove_worktree.clone().unwrap();
    assert!(q.again && q.can_remove());
    assert_eq!(q.lost(), ["1 changed file: b.txt"]);
    // Agreed to the new numbers.
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(s.bridge.ops(), [removal(true)]);
}

#[test]
fn a_refusal_of_git_asks_again_with_the_new_numbers_and_the_tab_comes_back() {
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    s.act(|st| st.activate_tab(0));
    s.act(|st| st.open_worktree(CART));
    s.act(|st| st.activate_tab(0));
    assert_eq!(s.tabs(), ["shop", "shop-cart", "shop-login"]);
    s.losses([clean(), clean(), changed("late.txt")]);
    s.bridge.lock().next_run = Some(Err(bridge_error("UnstagedChanges", "contains changes")));
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(s.bridge.lock().closed, ["r2"]);
    assert_eq!(s.bridge.ops(), [removal(false)]);
    assert_eq!(s.tabs(), ["shop", "shop-cart", "shop-login"]);
    assert_eq!(s.active(), "shop");
    let q = s.st().remove_worktree.clone().unwrap();
    assert!(q.again);
    assert_eq!(q.lost(), ["1 changed file: late.txt"]);
    assert_eq!(q.button(), "Lose the changes and remove");
}

#[test]
fn another_failure_says_why_and_the_message_in_the_tab_is_kept() {
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    s.store.update(|s| {
        s.summary = "Half a message".to_owned();
        true
    });
    s.act(|st| st.activate_tab(0));
    s.losses([clean()]);
    s.bridge.lock().next_run = Some(Err(bridge_error("Io", "Permission denied")));
    s.act(|st| st.ask_remove_worktree(LOGIN));
    assert_eq!(
        s.st().remove_worktree.as_ref().unwrap().lost(),
        ["The commit message written in its tab"]
    );
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(s.st().modal, None);
    let toast = s.last_toast();
    assert_eq!(toast.msg, "Could not remove shop-login");
    assert_eq!(toast.fix.as_deref(), Some("Permission denied"));
    s.act(|st| st.activate_tab(1));
    assert_eq!(s.st().summary, "Half a message");
}

#[test]
fn a_folder_that_git_could_only_forget_is_said_so() {
    let s = shop();
    s.losses([clean()]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.list(&[row(SHOP, "main"), row(CART, "feature/cart")]);
    s.bridge.lock().next_run = Some(Err(bridge_error("Io", "Permission denied")));
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(s.st().modal, None);
    assert_eq!(
        s.last_toast().msg,
        "Git forgot the worktree shop-login, but could not delete its folder"
    );
}

#[test]
fn a_message_started_while_the_question_was_open_asks_again() {
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    s.act(|st| st.activate_tab(0));
    s.losses([clean()]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.store.update_with_inner(|s, inner| {
        let id = s.tabs[1].id.clone();
        inner.slices.get_mut(&id).unwrap().desc = "New words".to_owned();
        true
    });
    s.act(AppStore::confirm_remove_worktree);
    assert!(s.bridge.ops().is_empty());
    assert!(s.st().remove_worktree.as_ref().unwrap().unsaved);
}

#[test]
fn what_cannot_be_read_is_not_removed() {
    let s = shop();
    s.bridge.lock().worktrees.losses = [Err(bridge_error("Io", "Permission denied"))].into();
    s.act(|st| st.ask_remove_worktree(LOGIN));
    let q = s.st().remove_worktree.clone().unwrap();
    assert!(!q.can_remove());
    assert!(q.lead().contains("Permission denied"));
    s.act(AppStore::confirm_remove_worktree);
    assert!(s.bridge.ops().is_empty());
}

#[test]
fn the_branch_goes_only_when_asked_and_with_force_only_when_its_commits_were_named() {
    let s = shop();
    let unmerged = WorktreeLoss {
        branch_commits: 2,
        ..clean()
    };
    s.losses([unmerged]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.act(|st| st.set_worktree_delete_branch(true));
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(
        s.bridge.ops(),
        [RepoOp::WorktreeRemove {
            path: LOGIN.to_owned(),
            force: false,
            delete_branch: true,
            force_delete_branch: true,
            agreed: String::new(),
        }]
    );
}

#[test]
fn the_main_folder_and_the_tab_s_own_worktree_are_not_removed() {
    let s = shop();
    s.act(|st| st.ask_remove_worktree(SHOP));
    assert!(s.st().remove_worktree.is_none());
    s.act(|st| st.open_worktree(LOGIN));
    s.act(|st| st.ask_remove_worktree(LOGIN));
    assert!(s.st().remove_worktree.is_none());
    assert_eq!(
        s.last_toast().msg,
        "Open another folder of this repository to remove this one"
    );
}

#[test]
fn a_locked_worktree_says_why_and_is_unlocked_before_the_question() {
    let mut list = three();
    list[1].locked = true;
    list[1].lock_reason = Some("on a USB disk".to_owned());
    let s = shop_with(&list);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    assert!(s.st().remove_worktree.is_none());
    let confirm = s.st().confirm.clone().unwrap();
    assert!(confirm.body.contains("on a USB disk"));
    assert_eq!(confirm.label, "Unlock");
    s.list(&three());
    s.act(AppStore::run_confirm);
    assert_eq!(
        s.bridge.ops(),
        [RepoOp::WorktreeUnlock {
            path: LOGIN.to_owned()
        }]
    );
    assert_eq!(s.st().modal, Some(Modal::RemoveWorktree));
}

#[test]
fn a_worktree_locked_while_the_question_was_open_is_not_removed() {
    let s = shop();
    let locked = WorktreeLoss {
        locked: true,
        ..changed("a.txt")
    };
    s.losses([changed("a.txt"), locked]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.act(AppStore::confirm_remove_worktree);
    assert!(s.bridge.ops().is_empty());
    assert_eq!(s.st().modal, None);
    assert!(s.last_toast().msg.contains("was locked meanwhile"));
}

#[test]
fn a_worktree_that_holds_another_one_is_not_removed() {
    let mut list = three();
    list.push(row("/home/ana/code/shop-login/inner", "inner"));
    let s = shop_with(&list);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    assert!(s.st().remove_worktree.is_none());
    assert_eq!(
        s.last_toast().msg,
        "The worktree inner is inside the folder of shop-login"
    );
}

#[test]
fn the_dialog_stays_open_while_the_worktree_is_removed() {
    let s = shop();
    s.losses([clean()]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.bridge.lock().hold = true;
    s.act(AppStore::confirm_remove_worktree);
    s.act(AppStore::close_modal);
    assert_eq!(s.st().modal, Some(Modal::RemoveWorktree));
    let last = s.bridge.lock().held.len() - 1;
    s.bridge.release(last);
    s.ex.settle();
    assert_eq!(s.st().modal, None);
}

// ---------------------------------------------------------------------- what the screen shows

#[test]
fn the_dialog_starts_a_branch_here_where_asked_or_at_the_selected_commit() {
    let s = shop();
    let ids: Vec<String> = s.st().commits.iter().map(|c| c.id.clone()).collect();
    s.act(|st| st.set(|s| s.sel = Selection::Commit(ids[0].clone())));
    s.act(AppStore::open_new_worktree);
    let values = |s: &Shop| -> Vec<String> {
        s.st()
            .worktree_start_choices()
            .into_iter()
            .map(|c| c.value)
            .collect()
    };
    assert_eq!(values(&s), ["main".to_owned(), ids[0].clone()]);
    assert_eq!(
        s.st().worktree_start_choices()[0].label,
        "main (checked out here)"
    );
    // The place it was opened for stays among them after another one is chosen.
    s.act(AppStore::close_modal);
    s.act(|st| st.open_new_worktree_at("v1.0"));
    s.act(|st| st.set_worktree_start("main"));
    assert_eq!(
        values(&s),
        ["main".to_owned(), "v1.0".to_owned(), ids[0].clone()]
    );
}

#[test]
fn the_filter_chooses_among_what_it_shows_and_names_the_folder() {
    let s = shop();
    s.act(|st| {
        st.set(|s| {
            let repo = s.repo.as_mut().unwrap();
            for name in ["fix/tax", "fix/total"] {
                let mut b = repo.branches[0].clone();
                name.clone_into(&mut b.name);
                repo.branches.push(b);
            }
        });
    });
    s.act(AppStore::open_new_worktree);
    s.act(|st| st.set_worktree_new_branch(false));
    let free: Vec<String> = s
        .st()
        .worktree_branch_choices()
        .into_iter()
        .filter(|c| c.used_by.is_none())
        .map(|c| c.name)
        .collect();
    let last_free = free.last().unwrap();
    s.act(|st| st.step_worktree_branch(true));
    assert_eq!(s.st().new_worktree.as_ref().unwrap().branch, free[0]);
    s.act(|st| st.set_worktree_filter(last_free.clone()));
    let form = s.st().new_worktree.clone().unwrap();
    assert_eq!(&form.branch, last_free);
    let last = last_free.rsplit('/').next().unwrap();
    assert!(form.folder.ends_with(last), "{}", form.folder);
}

/// `/tmp/fix` is `/private/tmp/fix` for git, and its tab may carry either.
#[test]
fn a_new_worktree_is_found_in_the_list_whatever_the_spelling_of_its_folder() {
    let real = "/private/tmp/fix";
    for (typed, shown) in [
        ("/tmp/fix", "/tmp/fix"),
        ("/tmp/fix", real),
        ("/tmp/other/../fix", real),
    ] {
        let s = shop();
        {
            let mut b = s.bridge.lock();
            let list = [row(SHOP, "main"), row(real, "fix")];
            let lists = &mut b.worktrees.lists;
            lists.insert("r4".to_owned(), Ok(rows(real, &list)));
            let snap = RepoSnapshot {
                repo_id: "r4".to_owned(),
                path: shown.to_owned(),
                name: "fix".to_owned(),
                ..snapshot()
            };
            b.open_by_path.insert(typed.to_owned(), Ok(snap));
        }
        s.act(AppStore::open_new_worktree);
        s.act(|st| st.set_worktree_name("fix"));
        s.act(|st| st.set_worktree_folder(typed));
        s.act(AppStore::submit_new_worktree);
        assert_eq!(s.active(), "fix");
        assert_eq!(s.st().worktree_to_reveal(), Some(real), "{typed}");
    }
}

#[test]
fn a_new_worktree_opens_the_section_that_the_user_closed() {
    // Closed goes back to "open when there is more than one"; what the user opened stays so.
    for (before, after) in [(true, None), (false, Some(&false))] {
        let s = shop();
        s.act(|st| {
            st.set(|s| {
                s.collapsed.insert(WORKTREES_SECTION.to_owned(), before);
            });
        });
        s.act(AppStore::open_new_worktree);
        s.act(|st| st.set_worktree_name("fix/tax"));
        s.act(AppStore::submit_new_worktree);
        assert_eq!(s.st().collapsed.get(WORKTREES_SECTION), after);
    }
}

#[test]
fn a_worktree_s_menu_closes_with_the_others() {
    let s = shop();
    s.act(|st| st.open_worktree_menu(LOGIN, 10.0, 20.0));
    assert!(s.st().menu_or_overlay_open());
    s.act(AppStore::close_menus);
    assert!(s.st().worktree_menu.is_none());
    s.act(|st| st.open_worktree_menu(LOGIN, 10.0, 20.0));
    assert!(s.store.close_all_overlays());
    assert!(s.st().worktree_menu.is_none());
    s.act(|st| st.open_worktree_menu(LOGIN, 10.0, 20.0));
    s.act(|st| assert!(st.run_worktree_action(WorktreeAction::Lock, LOGIN)));
    assert_eq!(s.bridge.ops().len(), 1);
}

#[test]
fn a_branch_s_menu_closes_with_the_others() {
    let s = shop();
    s.act(|st| st.open_worktree_menu(LOGIN, 10.0, 20.0));
    s.act(|st| st.open_branch_menu("topic", Some("origin"), 10.0, 20.0));
    assert!(s.st().worktree_menu.is_none());
    assert!(s.st().menu_or_overlay_open());
    let name = s.st().branch_menu.as_ref().unwrap().full_name();
    assert_eq!(name, "origin/topic");
    s.act(AppStore::close_menus);
    assert!(s.st().branch_menu.is_none());
    s.act(|st| st.open_branch_menu("main", None, 10.0, 20.0));
    assert!(s.store.close_all_overlays());
    assert!(s.st().branch_menu.is_none());
}

#[test]
fn the_tab_of_a_linked_worktree_names_its_repository() {
    let s = shop();
    s.act(|st| st.open_worktree(LOGIN));
    assert_eq!(s.st().worktree_tab_of(0), None);
    assert_eq!(s.st().worktree_tab_of(1), Some("shop"));
    // A restored tab that was not read yet: the list of the other tab knows its folder.
    s.store.update(|s| s.worktrees.remove("r2").is_some());
    assert_eq!(s.st().worktree_tab_of(1), Some("shop"));
}

#[test]
fn the_palette_makes_and_opens_worktrees() {
    let mut list = three();
    list[2].missing = Some(Missing::NoFolder);
    let s = shop_with(&list);
    let items = s.store.palette_items();
    let worktrees: Vec<&str> = items
        .iter()
        .filter(|i| i.section == "Worktrees")
        .map(|i| i.label.as_str())
        .collect();
    assert_eq!(worktrees, ["Open worktree shop-login · feature/login"]);
    let open = items.iter().find(|i| i.section == "Worktrees").unwrap();
    s.act(|st| st.run_palette_item(open));
    assert_eq!(s.active(), "shop-login");
    let new = items.iter().find(|i| i.label == "New worktree…").unwrap();
    s.act(|st| st.run_palette_item(new));
    assert_eq!(s.st().modal, Some(Modal::NewWorktree));
}

#[test]
fn the_demo_shows_worktrees_and_says_what_it_cannot_do() {
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(FakeClock::starting_at(
            Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
            Duration::ZERO,
        )),
        bridge: None,
        spawn: ManualExecutor::new().spawner(),
    });
    let rows = store.state().worktree_rows().unwrap();
    assert_eq!(rows.list[0].branch.as_deref(), Some("develop"));
    let oauth = rows.list.iter().find(|w| w.changes == Some(2)).unwrap();
    let toast = |store: &AppStore| store.state().toasts.last().map(|t| t.msg.clone());
    for action in [
        WorktreeAction::Open,
        WorktreeAction::Terminal,
        WorktreeAction::Lock,
        WorktreeAction::Remove,
    ] {
        store.set(|s| s.toasts.clear());
        store.run_worktree_action(action, &oauth.path);
        assert_eq!(
            toast(&store).as_deref(),
            Some("Worktrees need a real repository — this is the demo repository.")
        );
    }
    assert!(!store.run_worktree_action(WorktreeAction::Reveal, &oauth.path));
    // The branch of one is in use here too, whatever the working copy holds.
    let (head, held) = (store.state().head, lane::OAUTH);
    store.checkout(held);
    let s = store.state();
    assert_eq!((s.head, s.modal), (head, None));
    let said = s.toasts.last().unwrap();
    assert_eq!(
        said.msg,
        "feature/oauth-login is checked out in the worktree gitaverse-demo-oauth"
    );
    said.actions[0].run.run();
    assert!(toast(&store).unwrap().contains("demo repository"));
    // The dialog works; only making the worktree needs a real repository.
    store.open_new_worktree();
    store.set_worktree_name("fix/tax");
    let form = store.state().new_worktree.clone().unwrap();
    assert_eq!(form.start, "develop");
    assert_eq!(form.folder, "/home/ana/code/gitaverse-demo-fix-tax");
    store.set(|s| s.toasts.clear());
    store.submit_new_worktree();
    assert_eq!(store.state().modal, None);
    assert!(toast(&store).unwrap().contains("demo repository"));
}

// ---------------------------------------------------------------------- locking, cleaning up

#[test]
fn locking_takes_an_optional_reason() {
    let s = shop();
    s.act(|st| st.lock_worktree(LOGIN, Some("  ".to_owned())));
    s.act(|st| st.unlock_worktree(LOGIN));
    s.act(|st| st.lock_worktree(SHOP, None));
    assert_eq!(
        s.bridge.ops(),
        [
            RepoOp::WorktreeLock {
                path: LOGIN.to_owned(),
                reason: None
            },
            RepoOp::WorktreeUnlock {
                path: LOGIN.to_owned()
            }
        ]
    );
}

fn prune(paths: &[&str]) -> RepoOp {
    RepoOp::WorktreePrune {
        paths: paths.iter().map(|p| (*p).to_owned()).collect(),
    }
}

/// Between the last look and the clean up itself: git says so, not the list.
#[test]
fn a_clean_up_that_git_stops_asks_again() {
    let mut list = three();
    list[1].missing = Some(Missing::Unlinked);
    let s = shop_with(&list);
    s.act(AppStore::ask_clean_up_worktrees);
    s.bridge.lock().next_run = Some(Err(bridge_error("Stale", "Another one is missing too.")));
    s.act(AppStore::run_confirm);
    assert_eq!(s.bridge.ops(), [prune(&[LOGIN])]);
    let confirm = s.st().confirm.clone().expect("asked again");
    assert!(confirm.body.contains(LOGIN));
    assert!(s.st().toasts.is_empty());

    s.bridge.lock().next_run = Some(Err(bridge_error("Io", "no space")));
    s.act(AppStore::run_confirm);
    assert_eq!(s.last_toast().msg, "no space");
    assert!(s.st().confirm.is_none());
}

#[test]
fn clean_up_asks_again_when_another_one_is_missing_by_then() {
    let mut list = three();
    list[1].missing = Some(Missing::NoFolder);
    let s = shop_with(&list);
    s.act(AppStore::ask_clean_up_worktrees);
    list[2].missing = Some(Missing::NoFolder);
    s.list(&list);
    s.act(AppStore::run_confirm);
    assert!(s.bridge.ops().is_empty());
    let body = s.st().confirm.clone().unwrap().body;
    assert!(body.contains(LOGIN) && body.contains(CART));
    s.act(AppStore::run_confirm);
    assert_eq!(s.bridge.ops(), [prune(&[CART, LOGIN])]);
    assert_eq!(s.last_toast().msg, "Git forgot 2 worktrees");
}

#[test]
fn warnings_of_a_removal_are_shown() {
    let s = shop();
    s.losses([clean()]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.bridge.lock().next_run = Some(Ok(OpOutcome {
        message: String::new(),
        warnings: vec!["The branch could not be deleted.".to_owned()],
        conflicts: false,
        snapshot: snapshot(),
    }));
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(s.last_toast().msg, "The branch could not be deleted.");
    assert_eq!(
        s.st().repo.as_ref().unwrap().operation.kind,
        OperationKind::None
    );
}

// ---------------------------------------------------------------------- what comes late

#[test]
fn an_agent_that_commits_all_the_time_does_not_stop_the_counting() {
    let mut list = three();
    for n in 0..4 {
        list.push(row(&format!("/home/ana/code/shop-z{n}"), &format!("z{n}")));
    }
    let s = shop_with(&list[..1]);
    s.list(&list);
    {
        let mut b = s.bridge.lock();
        b.worktrees.hold_changes = true;
        b.worktrees.changes = list.iter().map(|w| (w.path.clone(), 1)).collect();
        b.worktrees.changes_calls.clear();
    }
    for round in 0..3 {
        // A commit in between: the list is read again while the folders are being counted.
        s.bridge.emit_changed("r1");
        s.ex.settle();
        s.bridge.emit_changed("r1");
        s.ex.settle();
        s.bridge.lock().worktrees.changes_held[round].open();
        s.ex.settle();
    }
    let st = s.st();
    let rows = &st.active_worktrees().unwrap().list;
    assert!(rows[1..].iter().all(|w| w.changes == Some(1)), "{rows:?}");
    let mut counted = s.bridge.lock().worktrees.changes_calls.concat();
    counted.sort();
    counted.dedup();
    assert_eq!(counted.len(), 6);
    assert_eq!(s.bridge.lock().worktrees.changes_calls.len(), 3);
}

#[test]
fn a_late_answer_does_not_change_a_later_question_or_a_running_removal() {
    let s = shop();
    s.losses([changed("first.txt"), clean(), clean()]);
    s.bridge.lock().worktrees.hold_losses = true;
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.act(AppStore::close_modal);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    let open = |n: usize| {
        s.bridge.lock().worktrees.losses_held[n].open();
        s.ex.settle();
    };
    open(1);
    let question = || s.st().remove_worktree.clone().unwrap();
    assert_eq!(question().stage, RemoveStage::Asking);
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(question().stage, RemoveStage::Removing);
    open(0);
    assert_eq!(question().stage, RemoveStage::Removing);
    assert!(question().loss.unstaged.is_empty());
    open(2);
    assert_eq!(s.bridge.ops(), [removal(false)]);
}

#[test]
fn a_removal_that_waited_asks_again_when_the_folder_changed_meanwhile() {
    let s = shop();
    let marked = |mark: &str| WorktreeLoss {
        fingerprint: mark.to_owned(),
        ..changed("a.txt")
    };
    // The third read says the same in words; only the core knows what changed meanwhile.
    s.losses([marked("one"), marked("one"), marked("two")]);
    s.bridge.lock().next_run = Some(Err(bridge_error("Stale", "The folder changed")));
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.act(AppStore::confirm_remove_worktree);
    let agreed = |s: &Shop| match s.bridge.ops().pop() {
        Some(RepoOp::WorktreeRemove { agreed, .. }) => agreed,
        other => panic!("{other:?}"),
    };
    assert_eq!(agreed(&s), "one");
    assert!(s.st().remove_worktree.as_ref().unwrap().again);
    s.act(AppStore::confirm_remove_worktree);
    assert_eq!(agreed(&s), "two");
    assert_eq!(s.st().modal, None);
}

#[test]
fn a_worktree_made_inside_while_the_question_is_open_stops_the_removal() {
    let s = shop();
    let holds = WorktreeLoss {
        worktrees: vec!["/home/ana/code/shop-login/inner".to_owned()],
        ..clean()
    };
    s.losses([clean(), holds]);
    s.act(|st| st.ask_remove_worktree(LOGIN));
    s.act(AppStore::confirm_remove_worktree);
    assert!(s.bridge.ops().is_empty());
    assert_eq!(s.st().modal, None);
    assert_eq!(
        s.last_toast().msg,
        "The worktree inner is inside the folder of shop-login"
    );
}

/// Another repository, `books`, open in the tab in front.
fn open_books(s: &Shop) {
    let path = "/home/ana/code/books";
    s.bridge.lock().open_by_path.insert(
        path.to_owned(),
        Ok(RepoSnapshot {
            repo_id: "books".to_owned(),
            path: path.to_owned(),
            name: "books".to_owned(),
            ..snapshot()
        }),
    );
    s.ex.run(s.store.open_repository(path));
    assert_eq!(s.active(), "books");
}

#[test]
fn the_buttons_of_a_toast_stay_with_their_repository() {
    let mut list = three();
    list[2].missing = Some(Missing::NoFolder);
    let s = shop_with(&list);
    s.act(|st| st.checkout_branch("feature/login", CheckoutPolicy::Refuse));
    let open = s.last_toast().actions[0].run.clone();
    s.act(|st| st.checkout_branch("feature/cart", CheckoutPolicy::Refuse));
    let clean_up = s.last_toast().actions[0].run.clone();
    open_books(&s);
    clean_up.run();
    s.ex.settle();
    assert!(s.st().confirm.as_ref().unwrap().body.contains(CART));
    s.act(AppStore::run_confirm);
    assert_eq!(s.bridge.lock().op_repos, ["r1"]);
    open.run();
    s.ex.settle();
    assert_eq!(s.active(), "shop-login");
    assert_eq!(s.tabs(), ["shop", "shop-login", "books"]);
    // Once that repository is closed there is nothing to clean up any more.
    s.act(|st| st.close_tab(0));
    clean_up.run();
    s.ex.settle();
    assert!(s.last_toast().msg.contains("is closed"));
}

#[test]
fn the_commits_of_a_missing_worktree_can_be_kept_on_a_branch() {
    let mut list = three();
    list[1] = Worktree {
        branch: None,
        head: Some("0123456789abcdef0123456789abcdef01234567".to_owned()),
        missing: Some(Missing::NoFolder),
        loose_commits: Some(2),
        ..list[1].clone()
    };
    let s = shop_with(&list);
    s.act(AppStore::ask_clean_up_worktrees);
    let confirm = s.st().confirm.clone().unwrap();
    assert!(confirm.danger);
    assert_eq!(confirm.label, "Lose the commits");
    assert_eq!(confirm.alternative.unwrap().label, "Keep on a branch");
    let branch = RepoOp::CreateBranch {
        name: "kept-shop-login".to_owned(),
        at: "0123456789abcdef0123456789abcdef01234567".to_owned(),
        checkout: false,
    };
    // Without its branch nothing is forgotten.
    s.bridge.lock().next_run = Some(Err(bridge_error("Git", "no space")));
    s.act(AppStore::run_confirm_alternative);
    assert_eq!(s.bridge.ops(), std::slice::from_ref(&branch));
    s.act(AppStore::ask_clean_up_worktrees);
    s.act(AppStore::run_confirm_alternative);
    assert_eq!(s.bridge.ops(), [branch.clone(), branch, prune(&[LOGIN])]);
    assert_eq!(
        s.last_toast().msg,
        "Git forgot the worktree shop-login. The commits are on kept-shop-login"
    );

    // The branch is made and git then forgets nothing: the branch is named all the same.
    s.act(AppStore::ask_clean_up_worktrees);
    s.bridge.lock().hold = true;
    s.act(AppStore::run_confirm_alternative);
    {
        let mut bridge = s.bridge.lock();
        bridge.hold = false;
        bridge.next_run = Some(Err(bridge_error("Git", "can't read shop-cart")));
    }
    let made = s.bridge.lock().held.len() - 1;
    s.bridge.release(made);
    s.ex.settle();
    let toasts = s.st().toasts.clone();
    let said: Vec<&str> = toasts
        .iter()
        .rev()
        .take(2)
        .map(|t| t.msg.as_str())
        .collect();
    assert_eq!(
        said,
        ["The commits are on kept-shop-login", "can't read shop-cart"]
    );
}
