//! The menu entries as data (TS `Menus.tsx`): which entries each menu has, their labels, what
//! they do, and the actions run on a demo store.

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_model::demo::{DEMO_NOW, lane, short_sha};
use gitaverse_ui_model::test_support::ManualExecutor;
use gitaverse_ui_model::{
    AppState, AppStore, ContextMenu as Ctx, DropMenu as Drop, LaneKind, Modal, RepoMeta, StoreDeps,
    initial_state,
};

use super::*;

fn demo() -> AppState {
    initial_state(false)
}

fn store() -> (Arc<AppStore>, ManualExecutor) {
    let ex = ManualExecutor::new();
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: None,
        spawn: ex.spawner(),
    });
    (store, ex)
}

fn labels(entries: &[MenuEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.label().unwrap_or("—")).collect()
}

fn real(mut s: AppState) -> AppState {
    s.repo = Some(RepoMeta {
        path: "/home/ana/code/shop".to_owned(),
        name: "shop".to_owned(),
        head_name: "main".to_owned(),
        head_state: gitaverse_ui_model::HeadState::Branch,
        branches: Vec::new(),
        tags: Vec::new(),
        remotes: Vec::new(),
        operation: gitaverse_ui_model::RepoOperation {
            kind: gitaverse_ui_model::OperationKind::None,
            current: None,
            total: None,
            onto: None,
        },
        conflicted: Vec::new(),
        journal: Vec::new(),
        complete: true,
    });
    s
}

#[test]
fn the_demo_commit_menu() {
    let s = demo();
    let c = s
        .commits
        .iter()
        .find(|c| c.lane == lane::DEVELOP)
        .unwrap()
        .clone();
    let entries = commit_menu(&s, &c.id);
    assert_eq!(
        labels(&entries),
        [
            "Checkout this commit",
            "Create branch here",
            "New worktree from here…",
            "Create tag here",
            "—",
            "Cherry-pick onto develop",
            "Revert commit",
            "Reset develop to here…",
            "—",
            "Reword message",
            "Interactive rebase from here",
            "Drop commit",
            "—",
            "Copy SHA",
            "Create patch",
        ]
    );
    let danger: Vec<bool> = entries.iter().map(MenuEntry::danger).collect();
    assert_eq!(danger.iter().filter(|d| **d).count(), 2);
    assert!(entries[7].danger() && entries[11].danger());
    // A develop commit rebases onto main, any other onto develop.
    let MenuEntry::Item { action, .. } = &entries[10] else {
        panic!("not an item");
    };
    assert_eq!(
        *action,
        MenuAction::InteractiveRebase {
            lane: lane::DEVELOP,
            onto: lane::MAIN
        }
    );
    let MenuEntry::Item { keys, .. } = &entries[13] else {
        panic!("not an item");
    };
    assert_eq!(*keys, "Ctrl Shift C");
    let MenuEntry::Item { action, .. } = &entries[14] else {
        panic!("not an item");
    };
    assert_eq!(
        *action,
        MenuAction::toast(format!("Saved {}.patch", short_sha(&c.id)))
    );
    assert_eq!(commit_menu(&s, "nope"), []);
}

#[test]
fn the_real_commit_menu_offers_only_connected_actions() {
    let s = real(demo());
    let id = s.commits[0].id.clone();
    let entries = real_commit_menu(&s, &id);
    assert_eq!(
        labels(&entries),
        [
            "Checkout this commit",
            "Create branch here",
            "New worktree from here…",
            "—",
            "Cherry-pick onto main",
            "Revert commit",
            "Reset main to here…",
            "—",
            "Copy SHA",
        ]
    );
}

#[test]
fn the_demo_branch_menu() {
    let s = demo();
    let entries = branch_menu(&s, lane::CRLF);
    assert_eq!(
        labels(&entries),
        [
            "Checkout fix/crlf-diff",
            "Open in a new worktree…",
            "Merge into develop",
            "Rebase fix/crlf-diff onto main",
            "Interactive rebase onto develop…",
            "—",
            "Push",
            "Pull",
            "Set upstream…",
            "—",
            "Create pull request…",
            "Hide",
            "Solo",
            "Copy branch name",
            "—",
            "Rename…",
            "Delete branch…",
        ]
    );
    let mut hidden = demo();
    hidden.hidden.insert(lane::CRLF, true);
    assert_eq!(branch_menu(&hidden, lane::CRLF)[11].label(), Some("Show"));
    assert_eq!(branch_menu(&s, 99), []);
}

#[test]
fn the_real_branch_menu_depends_on_head_and_kind() {
    let mut s = real(demo());
    s.head = lane::MAIN;
    s.lanes[lane::CRLF].kind = Some(LaneKind::Local);
    s.lanes[lane::MAIN].kind = Some(LaneKind::Local);
    s.lanes[lane::RELEASE].kind = Some(LaneKind::Merged);
    s.lanes[lane::OAUTH].kind = Some(LaneKind::Remote);
    assert_eq!(
        labels(&real_branch_menu(&s, lane::CRLF)),
        [
            "Checkout fix/crlf-diff",
            "Open in a new worktree…",
            "Merge fix/crlf-diff into main",
            "Rebase main onto fix/crlf-diff",
            "—",
            "Hide",
            "Solo",
            "Copy branch name",
            "—",
            "Delete branch…",
        ]
    );
    assert_eq!(
        labels(&real_branch_menu(&s, lane::MAIN)),
        [
            "New worktree from here…",
            "—",
            "Push",
            "Pull",
            "—",
            "Hide",
            "Solo",
            "Copy branch name"
        ]
    );
    // Merged history: no checkout, merge or rebase; a remote lane: no delete.
    assert_eq!(
        labels(&real_branch_menu(&s, lane::RELEASE)),
        ["—", "Hide", "Solo", "Copy branch name"]
    );
    // With merged work shown, its lanes offer to fold it again.
    s.show_merged = true;
    assert_eq!(
        labels(&real_branch_menu(&s, lane::RELEASE))[3..],
        [
            "Copy branch name",
            "—",
            "Fold merged work into merge commits"
        ]
    );
    assert_eq!(
        labels(&real_branch_menu(&s, lane::OAUTH))[..4],
        [
            "Checkout feature/oauth-login",
            "Open in a new worktree…",
            "Merge feature/oauth-login into main",
            "Rebase main onto feature/oauth-login"
        ]
    );
    assert!(!labels(&real_branch_menu(&s, lane::OAUTH)).contains(&"Delete branch…"));
}

#[test]
fn the_branch_menu_of_a_shared_row_offers_go_to_each_branch() {
    let mut s = real(demo());
    let tips: Vec<String> = ["c20", "c21"].iter().map(|c| (*c).to_owned()).collect();
    s.lanes[lane::RELEASE].kind = Some(LaneKind::Overflow);
    s.lanes[lane::RELEASE].names = vec!["origin/pkg-1".to_owned(), "origin/pkg-2".to_owned()];
    s.refs = vec![
        gitaverse_ui_model::BranchRef {
            name: "origin/pkg-1".to_owned(),
            at: tips[0].clone(),
        },
        gitaverse_ui_model::BranchRef {
            name: "origin/pkg-2".to_owned(),
            at: tips[1].clone(),
        },
    ];
    let menu = real_branch_menu(&s, lane::RELEASE);
    assert_eq!(
        labels(&menu),
        [
            "Go to origin/pkg-1",
            "Go to origin/pkg-2",
            "—",
            "Hide",
            "Solo",
            "Copy branch names",
        ]
    );
    let MenuEntry::Item { action, .. } = &menu[1] else {
        panic!("an item");
    };
    assert_eq!(action, &MenuAction::GoToCommit(tips[1].clone()));
    let MenuEntry::Item { action, .. } = &menu[5] else {
        panic!("an item");
    };
    assert_eq!(
        action,
        &MenuAction::CopyText("origin/pkg-1, origin/pkg-2".to_owned())
    );
    // The demo picks this menu too: the row is not one branch.
    let mut demo_state = demo();
    demo_state.lanes[lane::RELEASE].kind = Some(LaneKind::Overflow);
    demo_state.ctx = Some(Ctx {
        x: 0.0,
        y: 0.0,
        id: None,
        lane: Some(lane::RELEASE),
    });
    assert!(labels(&context_entries(&demo_state)).contains(&"Copy branch names"));
}

#[test]
fn a_shared_merged_row_copies_every_name() {
    let mut s = real(demo());
    s.lanes[lane::RELEASE].kind = Some(LaneKind::Merged);
    s.lanes[lane::RELEASE].names = vec!["a".to_owned(), "b".to_owned()];
    s.lanes[lane::RELEASE].tips = vec!["c1".to_owned(), "c4".to_owned()];
    let menu = real_branch_menu(&s, lane::RELEASE);
    // Each chain first, by its own newest commit.
    assert_eq!(labels(&menu)[..4], ["Go to a", "Go to b", "—", "Hide"]);
    let MenuEntry::Item { action, .. } = &menu[1] else {
        panic!("an item");
    };
    assert_eq!(action, &MenuAction::GoToCommit("c4".to_owned()));
    let copy = menu
        .iter()
        .find(|e| e.label() == Some("Copy branch name"))
        .unwrap();
    let MenuEntry::Item { action, .. } = copy else {
        panic!("an item");
    };
    assert_eq!(action, &MenuAction::CopyText("a, b".to_owned()));
}

#[test]
fn the_open_menu_and_its_title() {
    let mut s = demo();
    assert_eq!(context_entries(&s), []);
    assert_eq!(context_title(&s), "");
    let c = s.commits[3].clone();
    s.ctx = Some(Ctx {
        x: 10.0,
        y: 20.0,
        id: Some(c.id.clone()),
        lane: None,
    });
    assert_eq!(
        context_title(&s),
        format!("{} · {}", short_sha(&c.id), c.msg)
    );
    let entries = context_entries(&s);
    let more = format!("More for {}…", s.lane_name(c.lane));
    assert_eq!(entries.last().and_then(MenuEntry::label), Some(&*more));
    assert_eq!(entries[..15], commit_menu(&s, &c.id));
    s.ctx = Some(Ctx {
        x: 0.0,
        y: 0.0,
        id: None,
        lane: Some(lane::MAIN),
    });
    assert_eq!(context_title(&s), "main");
    assert_eq!(context_entries(&s)[0].label(), Some("Checkout main"));
    let s = real(s);
    assert_eq!(
        context_entries(&s).last().and_then(MenuEntry::label),
        Some("Copy branch name")
    );
}

fn action_of<'a>(entries: &'a [MenuEntry], label: &str) -> &'a MenuAction {
    entries
        .iter()
        .find_map(|e| match e {
            MenuEntry::Item {
                label: l, action, ..
            } if l == label => Some(action),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no entry {label}"))
}

/// Why the entry `label` is off.
fn off(entries: &[MenuEntry], label: &str) -> Option<String> {
    entries.iter().find_map(|e| match e {
        MenuEntry::Item { label: l, off, .. } if l == label => off.clone(),
        _ => None,
    })
}

#[test]
fn a_branch_of_the_left_panel_has_its_own_menu() {
    let mut s = real(demo());
    let local = |name: &str, current| gitaverse_ui_model::LocalBranch {
        name: name.to_owned(),
        at: String::new(),
        current,
        upstream: None,
        ahead: 0,
        behind: 0,
        lane: None,
    };
    s.repo.as_mut().unwrap().branches = vec![local("main", true), local("fix/tax", false)];
    let menu = |name: &str, remote: Option<&str>| {
        let branch = BranchMenu {
            x: 1.0,
            y: 2.0,
            name: name.to_owned(),
            remote: remote.map(str::to_owned),
        };
        branch_row_menu(&s, &branch)
    };
    assert_eq!(
        action_of(&menu("main", None), "New worktree from here…"),
        &MenuAction::NewWorktreeAt("main".to_owned())
    );
    assert_eq!(
        labels(&menu("main", None)),
        ["New worktree from here…", "Copy branch name"]
    );
    assert_eq!(
        action_of(&menu("fix/tax", None), "Copy branch name"),
        &MenuAction::CopyText("fix/tax".to_owned())
    );
    assert_eq!(
        action_of(&menu("fix/tax", None), "Delete branch…"),
        &MenuAction::DeleteBranch("fix/tax".to_owned())
    );
    // Only a local branch is deleted.
    assert!(!labels(&menu("topic", Some("origin"))).contains(&"Delete branch…"));
    let new = "Open in a new worktree…";
    assert_eq!(
        action_of(&menu("fix/tax", None), new),
        &MenuAction::NewWorktreeFor("fix/tax".to_owned())
    );
    // A remote branch stands for its local one, and gets one when there is none.
    let remote = menu("fix/tax", Some("origin"));
    assert_eq!(
        action_of(&remote, new),
        &MenuAction::NewWorktreeFor("fix/tax".to_owned())
    );
    assert_eq!(
        action_of(&remote, "Checkout origin/fix/tax"),
        &MenuAction::CheckoutBranch("fix/tax".to_owned())
    );
    assert_eq!(
        action_of(&menu("topic", Some("origin")), new),
        &MenuAction::NewWorktreeFor("origin/topic".to_owned())
    );
}

#[test]
fn a_branch_goes_to_its_worktree_or_gets_one() {
    let mut s = demo();
    s.lanes[lane::OAUTH].kind = Some(LaneKind::Local);
    // Another folder has it: its worktree opens.
    let open = action_of(&branch_menu(&s, lane::OAUTH), "Open its worktree").clone();
    let MenuAction::Worktree { action, path } = open else {
        panic!("a worktree action");
    };
    assert_eq!(action, WorktreeAction::Open);
    assert!(path.ends_with("/gitaverse-demo-oauth"));
    // Until then git refuses to check it out or delete it here.
    for menu in [
        branch_menu(&s, lane::OAUTH),
        real_branch_menu(&s, lane::OAUTH),
    ] {
        for label in ["Checkout feature/oauth-login", "Delete branch…"] {
            assert_eq!(
                off(&menu, label).as_deref(),
                Some("Checked out in gitaverse-demo-oauth"),
                "{label}"
            );
        }
    }
    let free = branch_menu(&s, lane::CRLF);
    assert_eq!(off(&free, "Delete branch…"), None);
    // The branch here can't be in a second folder, but a new one can start at it.
    assert_eq!(
        action_of(&branch_menu(&s, lane::DEVELOP), "New worktree from here…"),
        &MenuAction::NewWorktreeAt("develop".to_owned())
    );
    // A remote branch stands for its local one when there is one.
    let mut s = real(demo());
    s.head = lane::MAIN;
    s.lanes[lane::CRLF].kind = Some(LaneKind::Remote);
    s.lanes[lane::CRLF].name = "origin/fix/crlf-diff".to_owned();
    let of = |s: &AppState| {
        action_of(&real_branch_menu(s, lane::CRLF), "Open in a new worktree…").clone()
    };
    assert_eq!(
        of(&s),
        MenuAction::NewWorktreeFor("origin/fix/crlf-diff".to_owned())
    );
    let branches = &mut s.repo.as_mut().unwrap().branches;
    branches.push(gitaverse_ui_model::LocalBranch {
        name: "fix/crlf-diff".to_owned(),
        at: String::new(),
        current: false,
        upstream: None,
        ahead: 0,
        behind: 0,
        lane: None,
    });
    assert_eq!(
        of(&s),
        MenuAction::NewWorktreeFor("fix/crlf-diff".to_owned())
    );
}

#[test]
fn the_menu_of_a_worktree_says_what_is_off_and_why() {
    let mut s = demo();
    let rows = s.worktree_rows().unwrap();
    let main = rows.list[0].path.clone();
    s.worktree_menu = Some(gitaverse_ui_model::WorktreeMenu {
        x: 1.0,
        y: 2.0,
        path: main,
    });
    assert_eq!(context_title(&s), "gitaverse-demo");
    let entries = context_entries(&s);
    assert_eq!(
        labels(&entries),
        [
            "Open",
            "Open in terminal",
            "Reveal in file browser",
            "Copy path",
            "—",
            "Lock",
            "Remove…"
        ]
    );
    let off = |e: &MenuEntry| match e {
        MenuEntry::Item { off, .. } => off.clone(),
        MenuEntry::Separator => None,
    };
    assert_eq!(off(&entries[0]).as_deref(), Some("This tab shows it"));
    assert_eq!(off(&entries[3]), None);
    assert!(entries[6].danger() && off(&entries[6]).is_some());
}

#[test]
fn the_drop_menu_offers_merge_rebase_and_pr() {
    let mut s = demo();
    assert!(drop_rows(&s).is_none());
    s.drop = Some(Drop {
        src: lane::MINIMAP,
        dst: lane::DEVELOP,
        x: 10.0,
        y: 10.0,
    });
    let (title, rows) = drop_rows(&s).unwrap();
    assert_eq!(title, "feature/graph-minimap → develop");
    let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Fast-forward develop to feature/graph-minimap",
            "Merge feature/graph-minimap into develop",
            "Rebase feature/graph-minimap onto develop",
            "Interactive rebase feature/graph-minimap onto develop",
            "Create pull request feature/graph-minimap → develop",
        ]
    );
    assert!(rows[0].action.is_none());
    assert_eq!(rows[0].sub, "Not possible — branches have diverged");
    assert_eq!(rows[1].sub, "Creates a merge commit on develop");
    assert_eq!(rows[2].sub, "Replays 4 commits");
    assert_eq!(
        rows[4].action,
        Some(MenuAction::PullRequest {
            src: lane::MINIMAP,
            dst: Some(lane::DEVELOP)
        })
    );
    s.drop = Some(Drop {
        src: lane::CRLF,
        dst: lane::MAIN,
        x: 0.0,
        y: 0.0,
    });
    assert_eq!(
        drop_rows(&s).unwrap().1[2].sub,
        "Conflicts expected in 1 file"
    );
    // In a repository, a branch that another folder has can't be merged into or rebased here.
    s.drop = Some(Drop {
        src: lane::OAUTH,
        dst: lane::DEVELOP,
        x: 0.0,
        y: 0.0,
    });
    assert!(drop_rows(&s).unwrap().1[2].sub.starts_with("Replays"));
    let active = s.active;
    s.tabs[active].repo_id = Some("r1".to_owned());
    let rows = drop_rows(&s).unwrap().1;
    assert_eq!(rows[1].sub, "Creates a merge commit on develop");
    assert_eq!(rows[2].sub, "Checked out in gitaverse-demo-oauth");
    s.drop = Some(Drop {
        src: 42,
        dst: lane::MAIN,
        x: 0.0,
        y: 0.0,
    });
    assert!(drop_rows(&s).is_none());
}

#[test]
fn the_drop_menu_stays_inside_the_window() {
    let window = gpui::size(px(1280.0), px(800.0));
    assert_eq!(
        drop_menu_origin(px(100.0), px(200.0), window),
        point(px(100.0), px(200.0))
    );
    assert_eq!(
        drop_menu_origin(px(1200.0), px(700.0), window),
        point(px(940.0), px(480.0))
    );
}

#[test]
fn actions_run_on_the_store() {
    let (store, _ex) = store();
    let s = store.state();
    let c = s
        .commits
        .iter()
        .find(|c| c.lane == lane::DEVELOP)
        .unwrap()
        .clone();

    run_menu_action(&store, &MenuAction::Reset(c.id.clone()));
    assert_eq!(store.state().modal, Some(Modal::Reset));
    assert_eq!(store.state().reset_target.as_deref(), Some(c.id.as_str()));
    store.close_modal();

    run_menu_action(&store, &MenuAction::BranchAt(c.id.clone()));
    assert_eq!(store.state().modal, Some(Modal::Branch));
    store.close_modal();

    run_menu_action(
        &store,
        &MenuAction::InteractiveRebase {
            lane: lane::MINIMAP,
            onto: lane::DEVELOP,
        },
    );
    assert_eq!(store.state().modal, Some(Modal::InteractiveRebase));
    store.close_modal();

    run_menu_action(
        &store,
        &MenuAction::PullRequest {
            src: lane::CRLF,
            dst: None,
        },
    );
    assert_eq!(store.state().modal, Some(Modal::PullRequest));
    assert_eq!(store.state().pr_form.src, lane::CRLF);
    store.close_modal();

    run_menu_action(&store, &MenuAction::NewWorktreeAt(c.id.clone()));
    assert_eq!(store.state().modal, Some(Modal::NewWorktree));
    assert_eq!(store.state().new_worktree.as_ref().unwrap().start, c.id);
    store.close_modal();
    run_menu_action(&store, &MenuAction::NewWorktreeFor("main".to_owned()));
    let form = store.state().new_worktree.clone().unwrap();
    assert!(!form.new_branch);
    assert_eq!(form.branch, "main");
    store.close_modal();

    run_menu_action(&store, &MenuAction::Solo(lane::MAIN));
    assert_eq!(store.state().solo, Some(lane::MAIN));
    run_menu_action(&store, &MenuAction::ToggleHidden(lane::MAIN));
    assert_eq!(store.state().hidden.get(&lane::MAIN), Some(&true));

    run_menu_action(&store, &MenuAction::CheckoutCommit(c.id.clone()));
    let last = store.state().toasts.last().cloned().unwrap();
    assert_eq!(
        last.msg,
        format!("Checked out {} (detached HEAD)", short_sha(&c.id))
    );
    assert!(last.undo);

    run_menu_action(
        &store,
        &MenuAction::Toast {
            msg: "Copied main".to_owned(),
            icon: Some("content_copy"),
            undo: false,
        },
    );
    let last = store.state().toasts.last().cloned().unwrap();
    assert_eq!(last.msg, "Copied main");
    assert_eq!(last.icon.as_deref(), Some("content_copy"));

    run_menu_action(
        &store,
        &MenuAction::ConfirmDeleteDemo("fix/crlf-diff".to_owned()),
    );
    let confirm = store.state().confirm.clone().unwrap();
    assert_eq!(confirm.title, "Delete fix/crlf-diff?");
    assert_eq!(confirm.label, "Delete local and remote");
    assert!(confirm.danger);
    store.run_confirm();
    assert_eq!(
        store
            .state()
            .toasts
            .last()
            .map(|t| t.msg.clone())
            .as_deref(),
        Some("Deleted fix/crlf-diff (local + origin)")
    );
    assert!(store.state().confirm.is_none());

    run_menu_action(
        &store,
        &MenuAction::Merge {
            src: lane::MINIMAP,
            dst: lane::DEVELOP,
        },
    );
    assert!(
        store
            .state()
            .toasts
            .iter()
            .any(|t| t.msg == "Merged feature/graph-minimap into develop")
    );
}
