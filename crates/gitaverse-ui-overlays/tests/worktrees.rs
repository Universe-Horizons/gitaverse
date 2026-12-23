//! The dialogs of the worktrees (F-066): "New worktree", the question before one is removed and
//! the one before the missing ones are cleaned up, over a fake bridge and in the demo.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::Arc;

use gitaverse_ui_model::test_support::{FakeBridge, bridge_error, snapshot};
use gitaverse_ui_model::{
    Missing, Modal, RemoveStage, RepoOp, RepoSnapshot, Worktree, WorktreeAction, WorktreeField,
    WorktreeLoss, WorktreeMenu, WorktreeSource,
};
use gpui::TestAppContext;

use support::{Win, open};

const SHOP: &str = "/home/ana/code/shop";
const LOGIN: &str = "/home/ana/code/shop-login";
const GONE: &str = "/home/ana/code/shop-old";

fn row(path: &str, branch: &str) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch: Some(branch.to_owned()),
        is_main: path == SHOP,
        is_current: path == SHOP,
        ..Worktree::default()
    }
}

/// `shop` with `shop-login`, which has the branch `feature/login`, and `shop-old`, whose folder
/// is gone.
fn bridge() -> Arc<FakeBridge> {
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        let gone = Worktree {
            missing: Some(Missing::NoFolder),
            ..row(GONE, "old")
        };
        let list = vec![row(SHOP, "main"), row(LOGIN, "feature/login"), gone];
        b.worktrees.lists.insert("r1".to_owned(), Ok(list));
        let mut like = b.snap.branches[0].clone();
        like.current = false;
        for name in ["feature/login", "fix/footer", "fix/header"] {
            name.clone_into(&mut like.name);
            b.snap.branches.push(like.clone());
        }
    }
    bridge
}

fn shop(cx: &mut TestAppContext) -> Win<'_> {
    let mut w = open(cx, Some(bridge()));
    w.click(&format!("repo-row-{SHOP}"));
    w
}

fn asked(cx: &mut TestAppContext, loss: WorktreeLoss) -> Win<'_> {
    let mut w = shop(cx);
    w.bridge.as_ref().unwrap().lock().worktrees.losses = [Ok(loss)].into();
    w.store.ask_remove_worktree(LOGIN);
    w.settle();
    w
}

fn clean() -> WorktreeLoss {
    WorktreeLoss {
        branch: Some("feature/login".to_owned()),
        ..WorktreeLoss::default()
    }
}

fn ops(w: &Win<'_>) -> Vec<RepoOp> {
    w.bridge.as_ref().unwrap().ops()
}

fn cancel_has_focus(w: &mut Win<'_>) -> bool {
    let handle = w.modals().read_with(w.window, |m, _| m.cancel_handle());
    w.window.update(|window, _| handle.is_focused(window))
}

#[gpui::test]
fn a_new_branch_is_typed_and_made_with_enter(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.open_new_worktree();
    w.settle();
    assert!(w.has("dialog-new-worktree"));
    let name = w.field("worktree-name");
    assert!(w.is_focused(&name));
    w.type_into(&name, "feature/cart");
    let folder = w.field("worktree-folder");
    assert_eq!(w.value(&folder), "/home/ana/code/shop-feature-cart");
    // Typed once, the folder stays.
    w.type_into(&folder, "/home/ana/cart");
    w.type_into(&name, "feature/basket");
    assert_eq!(w.value(&folder), "/home/ana/cart");
    w.press("enter");
    assert!(ops(&w).iter().any(|op| matches!(
        op,
        RepoOp::WorktreeAdd { path, source: WorktreeSource::New { name, .. }, .. }
            if path == "/home/ana/cart" && name == "feature/basket"
    )));
}

#[gpui::test]
fn what_is_wrong_stands_at_its_field_and_takes_the_focus(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.open_new_worktree();
    w.settle();
    let folder = w.field("worktree-folder");
    w.type_into(&folder, "relative/folder");
    w.click("button-worktree-create");
    assert!(w.has("worktree-error-name"));
    assert!(w.has("worktree-error-folder"));
    let name = w.field("worktree-name");
    assert!(w.is_focused(&name));
    assert!(w.has("dialog-new-worktree"), "it stays open");
    assert_eq!(ops(&w), []);
    // Typing clears the field's own message only.
    w.type_into(&name, "topic");
    assert!(!w.has("worktree-error-name"));
    assert!(w.has("worktree-error-folder"));
}

#[gpui::test]
fn an_existing_branch_is_found_and_chosen_with_the_keyboard(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.open_new_worktree();
    w.settle();
    w.click("seg-worktree-existing");
    let filter = w.field("worktree-filter");
    w.type_into(&filter, "fix");
    assert!(w.has("worktree-branch-fix/footer"));
    assert!(w.has("worktree-branch-fix/header"));
    assert!(!w.has("worktree-branch-main"));
    w.keys("down");
    assert!(w.has("worktree-branch-fix/footer-chosen"));
    w.keys("down");
    assert!(w.has("worktree-branch-fix/header-chosen"));
    w.keys("up");
    assert!(w.has("worktree-branch-fix/footer-chosen"));
    w.press("enter");
    assert!(ops(&w).iter().any(|op| matches!(
        op,
        RepoOp::WorktreeAdd { source: WorktreeSource::Branch(name), .. } if name == "fix/footer"
    )));
}

#[gpui::test]
fn a_branch_that_a_worktree_has_can_not_be_chosen(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.open_new_worktree();
    w.settle();
    w.click("seg-worktree-existing");
    w.click("worktree-branch-fix/header");
    assert!(w.has("worktree-branch-fix/header-chosen"));
    w.click("worktree-branch-feature/login");
    assert!(w.has("worktree-branch-fix/header-chosen"));
    let filter = w.field("worktree-filter");
    w.type_into(&filter, "nothing like this");
    assert!(w.has("worktree-no-branch"));
}

#[gpui::test]
fn the_start_is_chosen_from_a_list(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.open_new_worktree_at("v1.0");
    w.settle();
    let choices = w.st().worktree_start_choices();
    assert_eq!(choices.len(), 2);
    let start = |w: &Win<'_>| w.st().new_worktree.clone().unwrap().start;
    assert_eq!(start(&w), "v1.0");
    w.click("select-worktree-start");
    w.keys("up");
    w.press("enter");
    assert_eq!(start(&w), choices[0].value);
    assert!(w.has("dialog-new-worktree"));
}

#[gpui::test]
fn choose_picks_the_folder(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.bridge.as_ref().unwrap().lock().folder = Some("/home/ana/elsewhere".to_owned());
    w.store.open_new_worktree();
    w.settle();
    w.click("button-worktree-choose");
    let form = w.st().new_worktree.clone().unwrap();
    assert!(form.folder.starts_with("/home/ana/elsewhere"));
    let folder = w.field("worktree-folder");
    assert_eq!(w.value(&folder), form.folder);
}

#[gpui::test]
fn while_it_is_made_the_dialog_says_so_and_nothing_can_be_pressed(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.open_new_worktree();
    w.settle();
    let name = w.field("worktree-name");
    w.type_into(&name, "topic");
    let made = RepoSnapshot {
        repo_id: "r9".to_owned(),
        path: "/home/ana/code/shop-topic".to_owned(),
        name: "shop-topic".to_owned(),
        ..snapshot()
    };
    let b = Arc::clone(w.bridge.as_ref().unwrap());
    b.lock().open_by_path.insert(made.path.clone(), Ok(made));
    b.lock().hold = true;
    w.click("button-worktree-create");
    assert!(w.has("worktree-creating"));
    let before = ops(&w).len();
    w.click("button-worktree-create");
    assert_eq!(ops(&w).len(), before);
    b.lock().hold = false;
    b.release(0);
    w.settle();
    assert!(!w.has("dialog-new-worktree"));
    assert_eq!(w.st().active_tab().unwrap().name, "shop-topic");
}

#[gpui::test]
fn what_git_answers_stands_above_the_buttons(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.open_new_worktree();
    w.settle();
    let name = w.field("worktree-name");
    w.type_into(&name, "topic");
    w.bridge.as_ref().unwrap().lock().next_run =
        Some(Err(bridge_error("Git", "The disk is full.")));
    w.click("button-worktree-create");
    assert!(w.has("worktree-error-general"));
    assert!(w.has("dialog-new-worktree"));
}

#[gpui::test]
fn the_question_starts_on_cancel_and_names_what_is_lost(cx: &mut TestAppContext) {
    let mut w = asked(
        cx,
        WorktreeLoss {
            unstaged: vec!["src/cart.rs".to_owned()],
            settings: vec![".env".to_owned()],
            ..clean()
        },
    );
    assert!(w.has("dialog-remove-worktree"));
    assert!(w.has("remove-lost-0") && w.has("remove-lost-1"));
    assert!(!w.has("remove-lost-2"));
    assert!(!w.has("remove-build"));
    assert!(cancel_has_focus(&mut w));
    // Enter on Cancel changes nothing.
    w.press("enter");
    assert!(w.st().modal.is_none());
    assert_eq!(ops(&w), []);
}

#[gpui::test]
fn a_clean_one_says_so_and_keeps_its_branch(cx: &mut TestAppContext) {
    let mut w = asked(cx, clean());
    assert!(w.has("remove-clean"));
    assert!(!w.has("remove-lost-0"));
    assert!(!w.st().remove_worktree.as_ref().unwrap().loses());
    w.click("button-remove-run");
    assert!(ops(&w).contains(&RepoOp::WorktreeRemove {
        path: LOGIN.to_owned(),
        force: false,
        delete_branch: false,
        force_delete_branch: false,
        agreed: String::new(),
    }));
    assert!(w.st().modal.is_none());
}

#[gpui::test]
fn the_branch_goes_only_when_it_is_ticked(cx: &mut TestAppContext) {
    let mut w = asked(
        cx,
        WorktreeLoss {
            branch_commits: 2,
            ..clean()
        },
    );
    let q = |w: &Win<'_>| w.st().remove_worktree.clone().unwrap();
    assert!(!q(&w).delete_branch);
    assert!(w.has("remove-branch-note") && w.has("remove-branch-stays"));
    w.click("check-remove-branch");
    assert!(!w.has("remove-branch-stays"));
    assert!(q(&w).delete_branch && q(&w).loses());
    w.click("check-remove-branch");
    assert!(!q(&w).delete_branch);
}

#[gpui::test]
fn asked_again_it_says_why_and_the_focus_is_back_on_cancel(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    let changed = WorktreeLoss {
        unstaged: vec!["src/cart.rs".to_owned()],
        ..clean()
    };
    w.bridge.as_ref().unwrap().lock().worktrees.losses = [Ok(clean()), Ok(changed)].into();
    w.store.ask_remove_worktree(LOGIN);
    w.settle();
    assert!(!w.has("remove-again"));
    w.click("button-remove-run");
    assert!(w.has("remove-again"));
    assert!(w.has("remove-lost-0"));
    assert!(cancel_has_focus(&mut w));
    assert_eq!(ops(&w), [], "nothing is removed yet");
}

#[gpui::test]
fn what_can_not_be_read_can_not_be_removed(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.bridge.as_ref().unwrap().lock().worktrees.losses =
        [Err(bridge_error("Git", "Permission denied."))].into();
    w.store.ask_remove_worktree(LOGIN);
    w.settle();
    assert!(matches!(
        w.st().remove_worktree.as_ref().unwrap().stage,
        RemoveStage::Unreadable(_)
    ));
    assert!(w.has("remove-lead"));
    assert!(!w.has("button-remove-run"));
    assert!(!w.has("remove-clean"), "it does not know that");
    assert!(cancel_has_focus(&mut w));
}

#[gpui::test]
fn cleaning_up_starts_on_cancel(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.ask_clean_up_worktrees();
    w.settle();
    assert!(w.st().confirm.as_ref().unwrap().body.contains(GONE));
    assert!(cancel_has_focus(&mut w));
    w.click("button-confirm-run");
    assert!(!w.has("confirm-lost-0"));
    let named = [RepoOp::WorktreePrune {
        paths: vec![GONE.to_owned()],
    }];
    assert_eq!(ops(&w), named);
}

#[gpui::test]
fn the_menu_of_a_worktree_acts_and_its_off_entries_do_not(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    let menu = |path: &str| {
        Some(WorktreeMenu {
            x: 60.0,
            y: 60.0,
            path: path.to_owned(),
        })
    };
    w.set(|s| s.worktree_menu = menu(SHOP));
    let remove = |path: &str| WorktreeAction::Remove.label().to_owned() + path;
    assert!(w.has(&format!("menu-item-ctx-{}", remove(""))));
    w.click(&format!("menu-item-ctx-{}", remove("")));
    assert!(w.st().modal.is_none(), "the main folder stays");
    w.set(|s| s.worktree_menu = menu(LOGIN));
    w.click(&format!("menu-item-ctx-{}", remove("")));
    assert_eq!(w.st().modal, Some(Modal::RemoveWorktree));
    assert!(w.st().worktree_menu.is_none());
}

#[gpui::test]
fn the_demo_has_the_dialog_and_says_what_it_can_not_do(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.store.open_new_worktree();
    w.settle();
    let name = w.field("worktree-name");
    w.type_into(&name, "topic");
    let form = w.st().new_worktree.clone().unwrap();
    assert!(!form.errors.contains_key(&WorktreeField::Name));
    w.click("button-worktree-create");
    assert!(w.st().modal.is_none());
    assert!(w.toasts().iter().any(|t| t.contains("demo")));
}

#[gpui::test]
fn build_output_is_named_apart_from_what_is_lost(cx: &mut TestAppContext) {
    let mut w = asked(
        cx,
        WorktreeLoss {
            build: vec!["target/".to_owned()],
            ..clean()
        },
    );
    assert!(w.has("remove-clean") && w.has("remove-build"));
    assert!(!w.has("remove-lost-0"));
    assert!(!w.st().remove_worktree.as_ref().unwrap().loses());
}

#[gpui::test]
fn commits_of_a_missing_worktree_are_kept_with_a_second_button(cx: &mut TestAppContext) {
    let b = bridge();
    if let Some(Ok(list)) = b.lock().worktrees.lists.get_mut("r1") {
        list[2].branch = None;
        list[2].head = Some("0123456789abcdef0123456789abcdef01234567".to_owned());
        list[2].loose_commits = Some(1);
    }
    let mut w = open(cx, Some(b));
    w.click(&format!("repo-row-{SHOP}"));
    w.store.ask_clean_up_worktrees();
    w.settle();
    assert!(cancel_has_focus(&mut w));
    // What is lost stands on its own line after the text, as in the question about a removal.
    let line = "1 commit of shop-old that is on no branch: 0123456";
    let confirm = w.st().confirm.clone().unwrap();
    assert_eq!(confirm.lost, [line]);
    assert!(!confirm.body.contains("commit"));
    let (text, lost) = (w.bounds("confirm-text"), w.bounds("confirm-lost-0"));
    assert!(lost.top() >= text.bottom(), "{lost:?} {text:?}");
    // The three buttons fit side by side in the dialog.
    let dialog = w.bounds("dialog-confirm");
    let first = w.bounds("button-dialog-cancel");
    assert!(first.left() >= dialog.left(), "{first:?} {dialog:?}");
    w.click("button-confirm-other");
    let [
        RepoOp::CreateBranch { name, .. },
        RepoOp::WorktreePrune { .. },
    ] = &ops(&w)[..]
    else {
        panic!("{:?}", ops(&w));
    };
    assert_eq!(name, "kept-shop-old");
}

#[gpui::test]
fn the_menu_of_a_branch_in_the_panel_checks_it_out_or_gives_it_a_worktree(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    // Another worktree has it: it can only be opened there.
    w.store.open_branch_menu("feature/login", None, 60.0, 60.0);
    w.settle();
    w.click("menu-item-ctx-Checkout feature/login");
    assert!(w.st().branch_menu.is_some(), "an entry that is off stays");
    assert_eq!(ops(&w), []);
    assert!(w.has("menu-item-ctx-Open its worktree"));
    w.store.open_branch_menu("fix/footer", None, 60.0, 60.0);
    w.settle();
    w.click("menu-item-ctx-Open in a new worktree…");
    assert!(w.st().branch_menu.is_none());
    assert_eq!(w.st().new_worktree.as_ref().unwrap().branch, "fix/footer");
    w.store.close_modal();
    w.store.open_branch_menu("fix/footer", None, 60.0, 60.0);
    w.settle();
    w.click("menu-item-ctx-Checkout fix/footer");
    assert!(matches!(
        ops(&w).as_slice(),
        [RepoOp::Checkout { target, .. }] if target == "fix/footer"
    ));
}
