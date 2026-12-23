//! The scenes of the worktrees (F-066), over an invented repository on a fake bridge.

use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::test_support::{FakeBridge, bridge_error, oid, snapshot};
use gitaverse_ui_model::worktrees::MAIN_FOLDER_SECTION;
use gitaverse_ui_model::{
    AppState, BranchRef, CheckoutPolicy, ContextMenu, HeadState, Lane, LaneKind, LocalBranch,
    Missing, Modal, RepoSnapshot, ThemeKind, Worktree, WorktreeLoss,
};
use gitaverse_ui_theme::widgets::TOOLTIP_DELAY;

use super::THEMES;
use crate::driver::{Driver, Open};
use crate::run::Run;
use crate::table::Scene;

const MAIN: &str = "/home/alex/code/atlas";
const SEARCH: &str = "/home/alex/code/atlas-search";
const RELEASE: &str = "/home/alex/code/atlas-release";
const PRINT: &str = "/home/alex/code/atlas-print";
const OFFLINE: &str = "/home/alex/code/atlas-offline-maps";

/// The invented branches, the first one checked out in the main folder.
const BRANCHES: [&str; 8] = [
    "main",
    "feature/search",
    "feature/offline-maps",
    "fix/tile-cache",
    "fix/zoom-buttons",
    "print",
    "docs/api",
    "refactor/projection",
];

fn row(path: &str, branch: Option<&str>) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch: branch.map(str::to_owned),
        head: Some(oid(0x00c0_ffee_u64 << 8)),
        is_main: path == MAIN,
        ..Worktree::default()
    }
}

/// The main folder, one with changes, a locked one on a commit, a missing one and a clean
/// one.
fn five_rows() -> Vec<Worktree> {
    vec![
        row(MAIN, Some("main")),
        row(SEARCH, Some("feature/search")),
        Worktree {
            head: Some(format!("9f2c1ab{}", "0".repeat(33))),
            locked: true,
            lock_reason: Some("kept to compare with 2.4".to_owned()),
            ..row(RELEASE, None)
        },
        Worktree {
            missing: Some(Missing::NoFolder),
            ..row(PRINT, Some("print"))
        },
        row(OFFLINE, Some("feature/offline-maps")),
    ]
}

/// The invented repository as the tab of the folder `path` shows it, with `branch` checked out.
fn atlas(repo_id: &str, path: &str, branch: &str) -> RepoSnapshot {
    let snap = snapshot();
    let mut commits = snap.commits.clone();
    for (commit, msg) in commits.iter_mut().zip([
        "First map",
        "Draw the tiles",
        "Search by street",
        "Keep the last tiles",
    ]) {
        msg.clone_into(&mut commit.msg);
    }
    let lane = |name: &str, color: &str| Lane {
        name: name.to_owned(),
        color: color.to_owned(),
        kind: Some(LaneKind::Local),
        ref_name: Some(format!("refs/heads/{name}")),
        ..Lane::default()
    };
    let mut lanes = vec![lane("main", "#56B4E9"), lane("feature/search", "#2BB589")];
    let mut names = BRANCHES.to_vec();
    if !names.contains(&branch) {
        names.push(branch);
        lanes.push(lane(branch, "#E6A23C"));
    }
    let lane_of = |name: &str| lanes.iter().position(|l| l.name == name);
    // Where each branch stands; one without a lane is a name at its commit.
    let at = |name: &str| match name {
        "feature/search" => oid(3),
        "feature/offline-maps" | "print" => oid(2),
        "fix/zoom-buttons" | "docs/api" | "refactor/projection" => oid(1),
        _ => oid(4),
    };
    let refs = names
        .iter()
        .filter(|name| lane_of(name).is_none())
        .map(|&name| BranchRef {
            name: name.to_owned(),
            at: at(name),
        });
    let branches = names.iter().map(|&name| LocalBranch {
        name: name.to_owned(),
        at: at(name),
        current: name == branch,
        upstream: None,
        ahead: 0,
        behind: 0,
        lane: lane_of(name),
    });
    RepoSnapshot {
        repo_id: repo_id.to_owned(),
        path: path.to_owned(),
        name: path.rsplit('/').next().unwrap_or(path).to_owned(),
        commits,
        head: lane_of(branch).expect("the branch in front has a lane"),
        head_name: branch.to_owned(),
        head_state: HeadState::Branch,
        refs: refs.collect(),
        branches: branches.collect(),
        lanes,
        stashes: Vec::new(),
        ..snap
    }
}

/// A bridge whose repository has the worktrees `list`.
fn bridge(list: &[Worktree]) -> Arc<FakeBridge> {
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        b.snap = atlas("r1", MAIN, "main");
        let tabs = [("r1", MAIN, "main"), ("r2", SEARCH, "feature/search")];
        for (id, path, branch) in tabs {
            b.open_by_path
                .insert(path.to_owned(), Ok(atlas(id, path, branch)));
            let rows = list.iter().cloned().map(|w| Worktree {
                is_current: w.path == path,
                ..w
            });
            b.worktrees.lists.insert(id.to_owned(), Ok(rows.collect()));
        }
        b.worktrees.changes = [
            (SEARCH.to_owned(), 3),
            (RELEASE.to_owned(), 0),
            (OFFLINE.to_owned(), 0),
        ]
        .into();
    }
    bridge
}

/// The window of `scene` with the repository open.
fn open<D: Driver>(run: &Rc<Run>, scene: Scene, bridge: &Arc<FakeBridge>) -> D {
    let mut d = D::open(
        run,
        Open {
            size: run.cfg.window(scene),
            bridge: Some(Arc::clone(bridge)),
        },
    );
    let store = Arc::clone(d.store());
    d.store().spawn(async move {
        store.open_repository(MAIN).await;
    });
    still(&mut d);
    let shown = d.st().active_worktrees().map(|w| w.list.len());
    assert!(shown.is_some(), "the worktrees of the repository are read");
    d
}

fn still<D: Driver>(d: &mut D) {
    d.settle();
    d.rest();
}

fn set<D: Driver>(d: &mut D, f: impl FnOnce(&mut AppState)) {
    d.store().update(|s| {
        f(s);
        true
    });
    still(d);
}

/// Leaves the pointer on the element `selector` of the state `state` until its tooltip shows.
fn point_at<D: Driver>(d: &mut D, state: &'static str, selector: &str) {
    let b = d
        .bounds_of(state, selector)
        .unwrap_or_else(|| panic!("no {selector} in {state}"));
    d.move_to(f32::from(b.left()) + 8.0, f32::from(b.center().y));
    let delay = u64::try_from(TOOLTIP_DELAY.as_millis()).unwrap_or(u64::MAX);
    d.step(delay + 100);
    d.rest();
}

/// Opens the menu of the worktree in `path` with its button in the section.
fn menu<D: Driver>(d: &mut D, path: &str) {
    let selector = format!("icon-button-tree-row-wt:{path}-menu");
    let b = d
        .bounds_of("worktrees-section-dark", &selector)
        .unwrap_or_else(|| panic!("no {selector}"));
    d.press(f32::from(b.center().x), f32::from(b.center().y));
    let open = d.st().worktree_menu.clone().map(|m| m.path);
    assert_eq!(open.as_deref(), Some(path));
}

fn close<D: Driver>(d: &mut D) {
    d.store().close_all_overlays();
    d.move_to(700.0, 5.0);
    still(d);
}

pub(super) fn one<D: Driver>(run: &Rc<Run>) {
    let bridge = bridge(&[row(MAIN, Some("main"))]);
    let mut d = open::<D>(run, Scene::WorktreesOne, &bridge);
    d.shot("worktrees-one-folder-dark");
    set(&mut d, |s| {
        s.collapsed.insert(MAIN_FOLDER_SECTION.to_owned(), false);
    });
    d.shot("worktrees-one-folder-open-dark");
}

/// Thirty-two branches, of kinds that start alike, and a worktree that was just made: its row
/// is scrolled into view.
pub(super) fn many<D: Driver>(run: &Rc<Run>) {
    const MADE: &str = "/home/alex/code/atlas-feature-routes";
    let mut rows = five_rows();
    rows[1].branch = Some("feature/search-by-street-and-number".to_owned());
    let bridge = bridge(&rows);
    let more: Vec<String> = ["feature", "fix", "docs", "refactor"]
        .iter()
        .flat_map(|kind| {
            ["borders", "icons", "labels", "layers", "legend", "scale"]
                .map(|part| format!("{kind}/{part}"))
        })
        .collect();
    let mut made = atlas("r6", MADE, "feature/routes");
    for snap in [&mut bridge.lock().snap, &mut made] {
        let mut like = snap.branches[4].clone();
        for name in &more {
            name.clone_into(&mut like.name);
            snap.branches.push(like.clone());
        }
    }
    {
        let mut b = bridge.lock();
        rows.push(row(MADE, Some("feature/routes")));
        let list = rows.iter().cloned().map(|w| Worktree {
            is_current: w.path == MADE,
            ..w
        });
        b.worktrees
            .lists
            .insert("r6".to_owned(), Ok(list.collect()));
        b.open_by_path.insert(MADE.to_owned(), Ok(made));
        let snap = b.snap.clone();
        b.open_by_path.insert(MAIN.to_owned(), Ok(snap));
    }
    let mut d = open::<D>(run, Scene::WorktreesMany, &bridge);
    d.store().open_new_worktree();
    d.store().set_worktree_new_branch(false);
    d.store().set_worktree_branch("docs/labels");
    still(&mut d);
    d.shot("worktrees-existing-many-dark");
    d.store().set_worktree_new_branch(true);
    d.store().set_worktree_name("feature/routes");
    d.store().submit_new_worktree();
    still(&mut d);
    assert_eq!(
        d.st().active_tab().and_then(|t| t.path.as_deref()),
        Some(MADE)
    );
    // The tab, the graph's working changes and the commit button name one branch.
    let s = d.st();
    assert_eq!(s.lane_name(s.head), "feature/routes");
    d.shot("worktrees-many-branches-dark");
}

/// Another program removes the worktree of the tab in front, while a commit message is typed.
pub(super) fn removed<D: Driver>(run: &Rc<Run>) {
    let bridge = bridge(&five_rows());
    let mut d = open::<D>(run, Scene::WorktreesRemoved, &bridge);
    d.store().open_worktree(SEARCH);
    still(&mut d);
    {
        let mut b = bridge.lock();
        b.worktrees.gone.push(SEARCH.to_owned());
        let gone = || bridge_error("Io", "Working directory not found");
        b.worktrees.lists.insert("r2".to_owned(), Err(gone()));
        b.next_refreshes = [Err(gone()), Err(gone())].into();
    }
    bridge.emit_changed("r2");
    still(&mut d);
    let removed = d.st().active_worktrees().map(|w| w.removed.is_some());
    assert_eq!(removed, Some(true));
    for (kind, tag) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
        d.theme(kind);
        d.shot(&format!("worktrees-removed-{tag}"));
    }
    d.theme(ThemeKind::Dark);
    set(&mut d, |s| {
        "Search by house number".clone_into(&mut s.summary);
    });
    d.shot("worktrees-removed-message-dark");
}

pub(super) fn narrow<D: Driver>(run: &Rc<Run>) {
    let mut d = open::<D>(run, Scene::WorktreesNarrow, &bridge(&five_rows()));
    set(&mut d, |s| {
        s.left_open = true;
        s.collapsed
            .extend(["Local", "Remote", "Tags"].map(|section| (section.to_owned(), true)));
    });
    d.shot("worktrees-narrow-dark");
}

pub(super) fn demo<D: Driver>(run: &Rc<Run>) {
    let mut d = super::window::<D>(run, Scene::WorktreesDemo);
    let closed = ["Remote", "Pull requests", "Tags"].map(|s| (s.to_owned(), true));
    set(&mut d, |s| s.collapsed.extend(closed));
    d.shot("worktrees-demo-dark");
}

pub(super) fn five<D: Driver>(run: &Rc<Run>) {
    let bridge = bridge(&five_rows());
    let mut d = open::<D>(run, Scene::Worktrees, &bridge);
    d.shot("worktrees-section-dark");
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.shot(&format!("worktrees-section-{tag}"));
    }
    d.theme(ThemeKind::Dark);
    let release = format!("tree-row-wt:{RELEASE}");
    point_at(&mut d, "worktrees-section-dark", &release);
    d.shot("worktrees-tooltip-dark");
    close(&mut d);
    graph(&mut d);
    menus(&mut d);
    dialog(&mut d, &bridge);
    questions(&mut d, &bridge);
    d.store().open_palette();
    set(&mut d, |s| "worktree".clone_into(&mut s.pq));
    d.shot("worktrees-palette-dark");
    close(&mut d);
    d.store().open_worktree(SEARCH);
    still(&mut d);
    assert_eq!(
        d.st().active_tab().map(|t| t.name.clone()).as_deref(),
        Some("atlas-search")
    );
    d.shot("worktrees-tab-dark");
    point_at(&mut d, "worktrees-tab-dark", "tab-glyph-worktree-repo:r2");
    d.shot("worktrees-tab-tooltip-dark");
    close(&mut d);
    d.store()
        .checkout_branch("feature/offline-maps", CheckoutPolicy::Refuse);
    still(&mut d);
    d.shot("worktrees-held-dark");
}

/// The branches of other worktrees in the graph: the mark of a pill in words, and the menu of one
/// that stands at a commit of another branch.
fn graph<D: Driver>(d: &mut D) {
    point_at(d, "worktrees-section-dark", "branch-feature/search");
    d.shot("worktrees-graph-dark");
    close(d);
    let pill = (0..8)
        .find_map(|row| {
            let name = format!("name-{row}-feature/offline-maps");
            d.bounds_of("worktrees-section-dark", &name)
        })
        .expect("the pill of the branch");
    let (x, y) = (f32::from(pill.center().x), f32::from(pill.bottom()));
    d.store()
        .open_branch_menu("feature/offline-maps", None, f64::from(x), f64::from(y));
    still(d);
    d.shot("worktrees-graph-menu-dark");
    close(d);
}

fn menus<D: Driver>(d: &mut D) {
    menu(d, SEARCH);
    d.shot("worktrees-menu-dark");
    d.theme(ThemeKind::Light);
    d.shot("worktrees-menu-light");
    d.theme(ThemeKind::Dark);
    close(d);
    menu(d, MAIN);
    d.shot("worktrees-menu-main-dark");
    close(d);
    menu(d, PRINT);
    d.shot("worktrees-menu-missing-dark");
    close(d);
    set(d, |s| {
        s.ctx = Some(ContextMenu {
            x: 420.0,
            y: 200.0,
            lane: Some(1),
            id: None,
        });
    });
    d.shot("worktrees-branch-menu-dark");
    close(d);
    let at = d
        .bounds_of("worktrees-section-dark", "tree-row-b:fix/tile-cache")
        .expect("the row of the branch");
    let (x, y) = (f32::from(at.center().x), f32::from(at.bottom()));
    d.store()
        .open_branch_menu("fix/tile-cache", None, f64::from(x), f64::from(y));
    still(d);
    d.shot("worktrees-branch-row-menu-dark");
    close(d);
}

fn dialog<D: Driver>(d: &mut D, bridge: &Arc<FakeBridge>) {
    d.store().open_new_worktree();
    d.store().set_worktree_name("feature/routes");
    still(d);
    d.shot("worktrees-new-branch-dark");
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.shot(&format!("worktrees-new-branch-{tag}"));
    }
    d.theme(ThemeKind::Dark);
    d.store().set_worktree_new_branch(false);
    d.store().set_worktree_branch("fix/tile-cache");
    still(d);
    d.shot("worktrees-existing-dark");
    d.theme(ThemeKind::Light);
    d.shot("worktrees-existing-light");
    d.theme(ThemeKind::Dark);
    d.store().set_worktree_new_branch(true);
    d.store().set_worktree_name("my new branch");
    d.store().set_worktree_folder(SEARCH);
    d.store().submit_new_worktree();
    still(d);
    d.shot("worktrees-error-dark");
    d.store().set_worktree_name("feature/routes");
    d.store()
        .set_worktree_folder("/home/alex/code/atlas-routes");
    // It ends with an error, so that no tab opens.
    bridge.lock().next_run = Some(Err(bridge_error(
        "GitFailed",
        "Git refused: could not create work tree dir: No space left on device",
    )));
    bridge.lock().hold = true;
    d.store().submit_new_worktree();
    still(d);
    assert!(d.st().new_worktree.as_ref().is_some_and(|f| f.running));
    d.shot("worktrees-working-dark");
    bridge.lock().hold = false;
    let held = bridge.lock().held.len();
    bridge.release(held - 1);
    still(d);
    assert!(d.st().new_worktree.as_ref().is_some_and(|f| !f.running));
    d.shot("worktrees-refused-dark");
    bridge.lock().next_run = Some(Err(bridge_error(
        "PreconditionFailed",
        "This is inside atlas, so it would show up as a new file there. Choose a folder beside it.",
    )));
    d.store()
        .set_worktree_folder("/home/alex/code/atlas/routes");
    d.store().submit_new_worktree();
    still(d);
    d.shot("worktrees-inside-dark");
    close(d);
}

/// What the question about the worktree with changes names.
fn changes() -> WorktreeLoss {
    WorktreeLoss {
        branch: Some("feature/search".to_owned()),
        unstaged: vec!["src/search/index.ts".to_owned(), "src/map.ts".to_owned()],
        untracked: vec!["notes on ranking.md".to_owned()],
        branch_commits: 2,
        settings: vec![".env".to_owned(), "config/settings.local.json".to_owned()],
        ignored: vec!["recordings/".to_owned()],
        build: vec!["node_modules/".to_owned(), "dist/".to_owned()],
        ..WorktreeLoss::default()
    }
}

fn questions<D: Driver>(d: &mut D, bridge: &Arc<FakeBridge>) {
    let clean = || WorktreeLoss {
        branch: Some("feature/offline-maps".to_owned()),
        ..WorktreeLoss::default()
    };
    let ask = |d: &mut D, path: &str, losses: Vec<WorktreeLoss>| {
        bridge.lock().worktrees.losses = losses.into_iter().map(Ok).collect();
        d.store().ask_remove_worktree(path);
        still(d);
        assert_eq!(d.st().modal, Some(Modal::RemoveWorktree));
    };
    ask(d, OFFLINE, vec![clean()]);
    d.shot("worktrees-remove-clean-dark");
    close(d);
    ask(d, SEARCH, vec![changes()]);
    d.shot("worktrees-remove-changes-dark");
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.shot(&format!("worktrees-remove-changes-{tag}"));
    }
    d.theme(ThemeKind::Dark);
    close(d);
    let changed = WorktreeLoss {
        unstaged: vec!["src/tiles.ts".to_owned()],
        ..clean()
    };
    ask(d, OFFLINE, vec![clean(), changed]);
    d.store().confirm_remove_worktree();
    still(d);
    assert!(d.st().remove_worktree.as_ref().is_some_and(|q| q.again));
    d.shot("worktrees-remove-again-dark");
    close(d);
    bridge.lock().worktrees.losses = [Err(bridge_error("Git", "Permission denied."))].into();
    d.store().ask_remove_worktree(OFFLINE);
    still(d);
    d.shot("worktrees-remove-unreadable-dark");
    close(d);
    d.store().ask_clean_up_worktrees();
    still(d);
    assert!(d.st().confirm.is_some());
    d.shot("worktrees-clean-up-dark");
    close(d);
    {
        let mut b = bridge.lock();
        let Some(Ok(rows)) = b.worktrees.lists.get_mut("r1") else {
            panic!("the list of the repository");
        };
        let print = rows.iter_mut().find(|w| w.path == PRINT).expect("print");
        print.branch = None;
        print.head = Some(format!("4be91d7{}", "0".repeat(33)));
        print.loose_commits = Some(2);
    }
    d.store().set_window_active(false);
    d.store().set_window_active(true);
    still(d);
    d.store().ask_clean_up_worktrees();
    still(d);
    assert!(
        d.st()
            .confirm
            .as_ref()
            .is_some_and(|c| c.alternative.is_some())
    );
    d.shot("worktrees-clean-up-commits-dark");
    close(d);
}
