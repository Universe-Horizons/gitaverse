//! `apps/desktop/src/state/keyboard.test.ts`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use gitaverse_testing::FakeClock;

use super::*;
use crate::demo::{DEMO_NOW, lane};
use crate::state::{AppState, BottomPane, FileSource, SelectedFile, ThemeKind};
use crate::store::{StoreDeps, ViewHooks};
use crate::test_support::ManualExecutor;
use crate::types::FileStatus;

struct Keys {
    store: Arc<AppStore>,
    _ex: ManualExecutor,
    prevented: AtomicUsize,
}

fn keys() -> Keys {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: None,
        spawn: ex.spawner(),
    });
    Keys {
        store,
        _ex: ex,
        prevented: AtomicUsize::new(0),
    }
}

impl Keys {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn key(&self, e: &KeyInput) -> KeyOutcome {
        let out = handle_key(&self.store, e);
        if out.prevent_default {
            self.prevented.fetch_add(1, Ordering::SeqCst);
        }
        out
    }

    fn press(&self, k: &str) -> KeyOutcome {
        self.key(&KeyInput::new(k))
    }

    fn set(&self, f: impl FnOnce(&mut AppState)) {
        self.store.update(|s| {
            f(s);
            true
        });
    }

    fn sel_lane(&self) -> Option<usize> {
        let s = self.st();
        s.sel
            .commit_id()
            .and_then(|id| s.commit(id))
            .map(|c| c.lane)
    }
}

// ---------------------------------------------------------------- global shortcuts

#[test]
fn ctrl_p_toggles_the_palette_cmd_works_too() {
    let k = keys();
    k.key(&KeyInput::new("p").ctrl());
    assert!(k.st().palette);
    k.key(&KeyInput::new("p").meta());
    assert!(!k.st().palette);
    assert_eq!(k.prevented.load(Ordering::SeqCst), 2);
}

#[test]
fn ctrl_slash_opens_shortcuts_ctrl_j_k_toggle_panels_ctrl_b_creates_a_branch_ctrl_t_opens_a_tab() {
    let k = keys();
    k.key(&KeyInput::new("/").ctrl());
    assert_eq!(k.st().modal, Some(Modal::Keys));
    k.press("Escape");
    assert!(k.st().modal.is_none());
    k.key(&KeyInput::new("j").ctrl());
    assert!(!k.st().left_open);
    k.key(&KeyInput::new("k").ctrl());
    assert!(!k.st().right_open);
    k.key(&KeyInput::new("b").ctrl());
    assert_eq!(k.st().modal, Some(Modal::Branch));
    k.press("Escape");
    k.key(&KeyInput::new("t").ctrl());
    assert_eq!(k.st().tabs.len(), 3);
}

#[test]
fn ctrl_1_9_switches_tabs_that_exist() {
    let k = keys();
    k.key(&KeyInput::new("2").ctrl());
    assert_eq!(k.st().active, 1);
    let out = k.key(&KeyInput::new("9").ctrl());
    assert_eq!(k.st().active, 1);
    assert!(!out.prevent_default);
}

#[test]
fn ctrl_f_focuses_commit_search_through_the_view_hook() {
    let k = keys();
    let focused = Arc::new(AtomicBool::new(false));
    let sink = Arc::clone(&focused);
    let _hooks = k.store.register_view(ViewHooks {
        focus_search: Some(Arc::new(move || sink.store(true, Ordering::SeqCst))),
        ..ViewHooks::default()
    });
    k.key(&KeyInput::new("f").ctrl());
    assert!(focused.load(Ordering::SeqCst));
}

#[test]
fn ctrl_enter_commits_ctrl_shift_enter_stages_all_first() {
    let k = keys();
    k.set(|s| {
        "msg".clone_into(&mut s.summary);
        s.skip_hooks = true;
    });
    k.key(&KeyInput::new("Enter").ctrl().shift());
    assert_eq!(k.st().commits.last().map(|c| c.msg.as_str()), Some("msg"));
    assert_eq!(
        k.st()
            .wip
            .iter()
            .filter(|f| f.st == StageState::Staged)
            .count(),
        0
    );
}

#[test]
fn ctrl_z_ctrl_shift_z_undo_and_redo_but_not_while_typing() {
    let k = keys();
    k.store.stage_all();
    k.key(&KeyInput::new("z").ctrl().typing());
    assert_eq!(k.st().hist.len(), 1);
    k.key(&KeyInput::new("z").ctrl());
    assert_eq!(k.st().hist.len(), 0);
    k.key(&KeyInput::new("z").ctrl().shift());
    assert_eq!(k.st().hist.len(), 1);
}

#[test]
fn escape_blurs_inputs_then_closes_the_merge_tool() {
    let k = keys();
    let out = k.key(&KeyInput::new("Escape").typing());
    assert!(out.blur);
    k.set(|s| s.bottom = BottomPane::Merge);
    let out = k.press("Escape");
    assert!(!out.blur);
    assert_eq!(k.st().bottom, BottomPane::Diff);
}

/// Ctrl+L is the bottom pane, also while typing; L alone goes to the lane on the right.
#[test]
fn ctrl_l_hides_the_bottom_pane_and_l_still_moves_through_the_graph() {
    let k = keys();
    k.set(|s| s.sel = Selection::Commit("c12".to_owned()));
    let sel = k.st().sel.clone();
    assert!(k.key(&KeyInput::new("l").ctrl()).prevent_default);
    assert!(!k.st().bottom_open);
    assert!(k.key(&KeyInput::new("l").meta().typing()).prevent_default);
    assert!(k.st().bottom_open);
    assert_eq!(k.st().sel, sel, "no step");
    // Typing an L types it.
    assert!(!k.key(&KeyInput::new("l").typing()).prevent_default);
    k.press("l");
    assert!(k.st().bottom_open);
    assert_ne!(k.st().sel, sel, "a step");
    k.key(&KeyInput::new("l").ctrl().shift());
    assert!(k.st().bottom_open, "Ctrl+Shift+L is not its key");
}

// ---------------------------------------------------------------- palette navigation

#[test]
fn arrows_move_enter_runs() {
    let k = keys();
    k.store.open_palette();
    k.set(|s| "theme".clone_into(&mut s.pq));
    assert!(
        palette_results(&k.store)
            .iter()
            .any(|i| i.label == "Theme: Light")
    );
    k.press("ArrowDown");
    assert_eq!(k.st().p_idx, 1);
    k.press("ArrowUp");
    k.press("ArrowUp");
    assert_eq!(k.st().p_idx, 0);
    k.set(|s| "theme light".clone_into(&mut s.pq));
    k.press("Enter");
    assert!(!k.st().palette);
    assert_eq!(k.st().theme, ThemeKind::Light);
}

#[test]
fn enter_with_no_results_does_nothing() {
    let k = keys();
    k.store.open_palette();
    k.set(|s| "zzzzzz".clone_into(&mut s.pq));
    k.press("Enter");
    assert!(k.st().palette);
}

// ---------------------------------------------------------------- interactive rebase dialog keys

fn ir_keys() -> Keys {
    let k = keys();
    k.store
        .open_interactive_rebase(lane::MINIMAP, lane::DEVELOP);
    k
}

#[test]
fn letters_set_the_action_of_the_focused_row() {
    let k = ir_keys();
    k.press("ArrowDown");
    k.press("s");
    assert_eq!(k.st().ir[1].action, crate::state::RebaseAction::Squash);
    k.press("d");
    assert_eq!(k.st().ir[1].action, crate::state::RebaseAction::Drop);
    k.press("ArrowUp");
    k.press("ArrowUp");
    assert_eq!(k.st().ir_focus, 0);
}

#[test]
fn alt_arrows_move_the_focused_row() {
    let k = ir_keys();
    let first = k.st().ir[0].id.clone();
    k.key(&KeyInput::new("ArrowDown").alt());
    assert_eq!(k.st().ir[1].id, first);
    assert_eq!(k.st().ir_focus, 1);
}

#[test]
fn enter_starts_the_rebase() {
    let k = ir_keys();
    k.press("Enter");
    assert!(k.st().modal.is_none());
    assert_eq!(k.st().hist.len(), 1);
}

// ---------------------------------------------------------------- graph navigation

/// Every move, by its arrow and by its letter: from, to.
#[test]
fn arrows_and_hjkl_follow_the_picture() {
    let k = keys();
    for (from, arrow, letter, to) in [
        // The row below and above, whatever its branch.
        ("c22", "ArrowDown", "j", "c21"),
        ("c21", "ArrowUp", "k", "c22"),
        // The lane beside it, at the commit nearest in time.
        ("c22", "ArrowLeft", "h", "c24"),
        ("c24", "ArrowRight", "l", "c22"),
    ] {
        for key in [arrow, letter] {
            k.store.select(from);
            assert!(k.press(key).prevent_default);
            assert_eq!(k.st().sel, Selection::Commit(to.to_owned()), "{key}");
        }
    }
    // With Shift the older and the newer commit of the same branch.
    for (from, arrow, letter, to) in [
        ("c22", "ArrowDown", "J", "c17"),
        ("c17", "ArrowUp", "K", "c22"),
    ] {
        for key in [arrow, letter] {
            k.store.select(from);
            assert!(k.key(&KeyInput::new(key).shift()).prevent_default);
            assert_eq!(k.st().sel, Selection::Commit(to.to_owned()), "Shift {key}");
        }
    }
}

#[test]
fn up_from_the_newest_commit_goes_to_the_working_changes() {
    let k = keys();
    k.store.select("c26");
    k.press("ArrowUp");
    assert_eq!(k.st().sel, Selection::Wip);
    k.press("ArrowUp");
    assert_eq!(k.st().sel, Selection::Wip);
    k.press("ArrowDown");
    assert_eq!(k.st().sel, Selection::Commit("c26".to_owned()));
    k.store.select("c0");
    k.press("ArrowDown");
    assert_eq!(k.st().sel, Selection::Commit("c0".to_owned()));
}

#[test]
fn shift_h_and_shift_l_do_nothing() {
    let k = keys();
    k.store.select("c17");
    for key in ["H", "L", "ArrowLeft", "ArrowRight"] {
        assert!(!k.key(&KeyInput::new(key).shift()).prevent_default, "{key}");
        assert_eq!(k.st().sel, Selection::Commit("c17".to_owned()));
    }
}

#[test]
fn s_u_stage_and_unstage_the_selected_working_file_enter_on_wip_commits() {
    let k = keys();
    k.set(|s| {
        s.sel_file = Some(SelectedFile {
            p: "src/graph/lanes.ts".to_owned(),
            s: FileStatus::Modified,
            src: FileSource::Wip,
            area: None,
        });
    });
    let st = |k: &Keys| {
        k.st()
            .wip
            .iter()
            .find(|f| f.p == "src/graph/lanes.ts")
            .map(|f| f.st)
    };
    k.press("s");
    assert_eq!(st(&k), Some(StageState::Staged));
    k.press("u");
    assert_eq!(st(&k), Some(StageState::Unstaged));
    k.set(|s| {
        s.sel = Selection::Wip;
        s.summary.clear();
    });
    k.press("Enter");
    assert_eq!(
        k.st().toasts.last().map(|t| t.msg.as_str()),
        Some("Write a summary first")
    );
}

#[test]
fn is_ignored_while_a_modal_is_open_or_while_typing() {
    let k = keys();
    k.store.select("c17");
    k.store.open_modal(Modal::Keys);
    k.press("l");
    assert_eq!(k.st().sel, Selection::Commit("c17".to_owned()));
    k.store.close_modal();
    k.key(&KeyInput::new("l").typing());
    assert_eq!(k.st().sel, Selection::Commit("c17".to_owned()));
}

// ---------------------------------------------------------------- Imagination (Rust addition)

#[test]
fn ctrl_shift_d_opens_the_repository_imagination_tab_once() {
    let k = keys();
    let before = k.st().tabs.len();
    assert!(k.key(&KeyInput::new("D").ctrl().shift()).prevent_default);
    let s = k.st();
    assert_eq!(s.tabs.len(), before + 1);
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.kind, TabKind::Imagination);
    assert_eq!(tab.name, "gitaverse-demo · Imagination");
    assert_eq!(tab.id, "imagination:demo");
    assert_eq!((tab.path.as_deref(), tab.repo_id.as_deref()), (None, None));
    // Again on the Imagination tab: nothing changes.
    k.key(&KeyInput::new("D").ctrl().shift());
    assert_eq!(k.st().tabs.len(), before + 1);
    // From the repository again: the existing tab is focused, not a second one.
    k.key(&KeyInput::new("1").ctrl());
    assert_eq!(k.st().active, 0);
    k.store.open_imagination();
    assert_eq!(k.st().tabs.len(), before + 1);
    assert_eq!(k.st().active_tab().unwrap().kind, TabKind::Imagination);
}

#[test]
fn imagination_tabs_keep_only_window_shortcuts() {
    let k = keys();
    k.store.open_imagination();
    let s = k.st();
    let (left, right, sel) = (s.left_open, s.right_open, s.sel.clone());
    // Repository keys do nothing on the sketchbook.
    for e in [
        KeyInput::new("j").ctrl(),
        KeyInput::new("k").ctrl(),
        KeyInput::new("b").ctrl(),
        KeyInput::new("f").ctrl(),
        KeyInput::new("Enter").ctrl(),
        KeyInput::new("z").ctrl(),
        KeyInput::new("l"),
        KeyInput::new("j"),
        KeyInput::new("s"),
    ] {
        assert!(!k.key(&e).prevent_default, "{e:?}");
    }
    let s = k.st();
    assert_eq!((s.left_open, s.right_open, &s.sel), (left, right, &sel));
    assert!(s.modal.is_none() && s.toasts.is_empty());
    // Window keys still work: the palette, the sheet and switching tabs.
    k.key(&KeyInput::new("p").ctrl());
    assert!(k.st().palette);
    k.press("Escape");
    k.key(&KeyInput::new("/").ctrl());
    assert_eq!(k.st().modal, Some(Modal::Keys));
    k.press("Escape");
    k.key(&KeyInput::new("1").ctrl());
    assert_eq!(k.st().active_tab().unwrap().kind, TabKind::Repo);
}

#[test]
fn imagination_needs_a_repository_tab() {
    let k = keys();
    k.key(&KeyInput::new("2").ctrl());
    assert_eq!(k.st().active_tab().unwrap().kind, TabKind::Loading);
    let before = k.st().tabs.len();
    k.store.open_imagination();
    let s = k.st();
    assert_eq!(s.tabs.len(), before);
    assert!(
        s.toasts
            .iter()
            .any(|t| t.msg == "Open a repository to use Imagination")
    );
}

#[test]
fn the_palette_opens_imagination() {
    let k = keys();
    let items = k.store.palette_items();
    let open = items
        .iter()
        .find(|i| i.label == "Open Imagination")
        .unwrap();
    assert_eq!(open.keys, "Ctrl Shift D");
    k.store.run_palette_item(open);
    assert_eq!(k.st().active_tab().unwrap().kind, TabKind::Imagination);
}

// ---------------------------------------------------------------- moving between branches

#[test]
fn the_moves_only_visit_lanes_the_graph_shows() {
    let k = keys();
    // Focus HEAD: develop (HEAD) and main (the trunk).
    k.set(|s| s.focus_head = true);
    k.store.select("c22");
    k.press("j");
    assert_eq!(k.st().sel, Selection::Commit("c19".to_owned()));
    k.press("k");
    k.press("k");
    assert_eq!(k.st().sel, Selection::Commit("c24".to_owned()));
    k.press("h");
    assert_eq!(
        k.sel_lane(),
        Some(lane::MAIN),
        "main is the first shown lane"
    );
    k.press("l");
    assert_eq!(k.sel_lane(), Some(lane::DEVELOP));
    k.press("l");
    assert_eq!(k.sel_lane(), Some(lane::DEVELOP), "nothing shown beside it");
    // Solo: L does nothing.
    k.set(|s| {
        s.focus_head = false;
        s.solo = Some(lane::DEVELOP);
    });
    k.press("l");
    assert_eq!(k.sel_lane(), Some(lane::DEVELOP));
    // A hidden lane is skipped.
    k.set(|s| {
        s.solo = None;
        s.hidden.insert(lane::CRLF, true);
    });
    k.press("l");
    assert_eq!(k.sel_lane(), Some(lane::OAUTH));
}

#[test]
fn from_a_hidden_lane_the_moves_go_to_what_is_shown() {
    let k = keys();
    k.set(|s| s.focus_head = true);
    for (key, to) in [("j", "c22"), ("k", "c24"), ("l", "c24"), ("h", "c22")] {
        k.store.select("c23");
        assert_eq!(k.sel_lane(), Some(lane::MINIMAP));
        k.press(key);
        assert_eq!(k.st().sel, Selection::Commit(to.to_owned()), "{key}");
    }
}

#[test]
fn home_and_end_go_to_the_branch_tip_and_first_commit() {
    let k = keys();
    let s = k.st();
    let list = crate::graph::lane_commits(&s.commits, lane::DEVELOP);
    let (first, last) = (list[0].id.clone(), list[list.len() - 1].id.clone());
    k.store.select("c17");
    assert!(k.press("Home").prevent_default);
    assert_eq!(k.st().sel, Selection::Commit(last));
    k.press("End");
    assert_eq!(k.st().sel, Selection::Commit(first.clone()));
    // On the working changes: Home stays, End goes to the oldest commit of HEAD's lane.
    k.store.select_wip();
    k.press("Home");
    assert_eq!(k.st().sel, Selection::Wip);
    k.press("End");
    assert_eq!(k.st().sel, Selection::Commit(first));
    // Not while typing.
    k.store.select("c17");
    k.key(&KeyInput::new("Home").typing());
    assert_eq!(k.st().sel, Selection::Commit("c17".to_owned()));
}

#[test]
fn ctrl_home_and_ctrl_end_go_to_the_newest_and_oldest_commit() {
    let k = keys();
    k.store.select("c17");
    let s = k.st();
    let newest = s.commits.iter().max_by_key(|c| c.col).unwrap().id.clone();
    let oldest = s.commits.iter().min_by_key(|c| c.col).unwrap().id.clone();
    k.key(&KeyInput::new("Home").ctrl());
    assert_eq!(k.st().sel, Selection::Commit(newest));
    k.key(&KeyInput::new("End").ctrl());
    assert_eq!(k.st().sel, Selection::Commit(oldest));
    // Only through the lanes the graph shows.
    k.set(|s| s.solo = Some(lane::MINIMAP));
    k.key(&KeyInput::new("End").ctrl());
    assert_eq!(k.sel_lane(), Some(lane::MINIMAP));
}

#[test]
fn ctrl_g_opens_the_palette_on_branches() {
    let k = keys();
    assert!(k.key(&KeyInput::new("g").ctrl()).prevent_default);
    assert!(k.st().palette);
    assert_eq!(k.st().palette_mode, PaletteMode::Branches);
    // Ctrl+P switches it to the commands (still open).
    k.key(&KeyInput::new("p").ctrl());
    assert!(k.st().palette);
    assert_eq!(k.st().palette_mode, PaletteMode::Commands);
    k.press("Escape");
    assert!(!k.st().palette);
    // Also while typing in a field, as Ctrl+P.
    k.key(&KeyInput::new("g").ctrl().typing());
    assert_eq!(k.st().palette_mode, PaletteMode::Branches);
    k.press("Escape");
    assert_eq!(k.st().palette_mode, PaletteMode::Commands);
    // Not on an Imagination tab (the canvas groups layers with it).
    k.store.open_imagination();
    assert!(!k.key(&KeyInput::new("g").ctrl()).prevent_default);
    assert!(!k.st().palette);
}

#[test]
fn going_to_a_hidden_branch_shows_it_and_selects_its_tip() {
    let k = keys();
    let tip = |li: usize| {
        crate::graph::head_of(&k.st().commits, li)
            .map(|c| c.id.clone())
            .unwrap()
    };
    k.set(|s| {
        s.hidden.insert(lane::OAUTH, true);
    });
    k.store.go_to_lane(lane::OAUTH);
    assert!(!k.st().hidden.contains_key(&lane::OAUTH));
    assert_eq!(k.st().sel, Selection::Commit(tip(lane::OAUTH)));
    k.set(|s| s.solo = Some(lane::MAIN));
    k.store.go_to_lane(lane::MINIMAP);
    assert_eq!(k.st().solo, None);
    assert_eq!(k.st().sel, Selection::Commit(tip(lane::MINIMAP)));
    k.set(|s| s.focus_head = true);
    k.store.go_to_lane(lane::RELEASE);
    assert!(!k.st().focus_head);
    assert_eq!(k.sel_lane(), Some(lane::RELEASE));
    // A lane already shown leaves the settings alone.
    k.set(|s| s.focus_head = true);
    k.store.go_to_lane(lane::MAIN);
    assert!(k.st().focus_head);
}

#[test]
fn going_to_a_pill_selects_the_commit_it_points_at() {
    let k = keys();
    k.set(|s| s.focus_head = true);
    k.store.go_to_commit("c23");
    assert_eq!(k.st().sel, Selection::Commit("c23".to_owned()));
    assert!(!k.st().focus_head);
    k.store.go_to_commit("missing");
    assert_eq!(k.st().sel, Selection::Commit("c23".to_owned()));
}

#[test]
fn going_to_merged_work_selects_the_merge_and_opens_its_commits() {
    let k = keys();
    k.store.open_go_to_branch();
    let items = palette_results(&k.store);
    let merged = items.iter().find(|i| i.section == "Merged work").unwrap();
    assert_eq!(merged.label, "feature/word-diff");
    k.store.run_palette_item(merged);
    let s = k.st();
    assert_eq!(s.sel, Selection::Commit("c11".to_owned()));
    assert!(!s.palette);
    assert_eq!(s.palette_mode, PaletteMode::Commands);
}

#[test]
fn branch_items_list_branches_remotes_tags_and_merged_work() {
    let k = keys();
    let items = k.store.branch_items();
    let section = |name: &str| -> Vec<&str> {
        items
            .iter()
            .filter(|i| i.section == name)
            .map(|i| i.label.as_str())
            .collect()
    };
    assert!(section("Branches").contains(&"main"));
    assert!(section("Branches").contains(&"feature/graph-minimap"));
    let head = items.iter().find(|i| i.label == "develop").unwrap();
    assert_eq!(head.keys, "HEAD");
    assert!(section("Tags").contains(&"v0.2.0"));
    assert_eq!(section("Merged work"), ["feature/word-diff"]);
    // Picking a branch goes to its tip.
    let main = items.iter().find(|i| i.label == "main").unwrap();
    k.store.run_palette_item(main);
    assert_eq!(k.sel_lane(), Some(lane::MAIN));
    // With merged work shown, the merged row is listed by name.
    k.store.toggle_merged_work();
    let items = k.store.branch_items();
    assert!(
        items
            .iter()
            .any(|i| i.section == "Merged work" && i.label == "feature/word-diff")
    );
}

#[test]
fn the_palette_closes_back_to_commands() {
    let k = keys();
    k.key(&KeyInput::new("g").ctrl());
    k.press("Escape");
    assert_eq!(k.st().palette_mode, PaletteMode::Commands);
    k.key(&KeyInput::new("g").ctrl());
    k.press("Enter");
    assert!(!k.st().palette);
    assert_eq!(k.st().palette_mode, PaletteMode::Commands);
    // The palette lists Go to branch.
    let go = k
        .store
        .palette_items()
        .into_iter()
        .find(|i| i.label == "Go to branch…")
        .unwrap();
    assert_eq!(go.keys, "Ctrl G");
    k.store.open_palette();
    k.store.run_palette_item(&go);
    assert!(k.st().palette);
    assert_eq!(k.st().palette_mode, PaletteMode::Branches);
}

#[test]
fn each_name_of_a_shared_merged_row_goes_to_its_own_chain() {
    let k = keys();
    // The release lane turned into a row of merged history holding two chains.
    let list: Vec<String> = crate::graph::lane_commits(&k.st().commits, lane::RELEASE)
        .iter()
        .map(|c| c.id.clone())
        .collect();
    assert!(list.len() >= 2);
    let (older, newer) = (list[0].clone(), list[list.len() - 1].clone());
    let tips = vec![older.clone(), newer.clone()];
    k.set(|s| {
        let mut lanes = s.lanes.to_vec();
        lanes[lane::RELEASE] = crate::types::Lane {
            name: "feature/login, #12 fix/crash".to_owned(),
            kind: Some(crate::types::LaneKind::Merged),
            names: vec!["feature/login".to_owned(), "#12 fix/crash".to_owned()],
            tips,
            ..lanes[lane::RELEASE].clone()
        };
        s.lanes = lanes.into();
    });
    let items = k.store.branch_items();
    let pick = |label: &str| {
        items
            .iter()
            .find(|i| i.section == "Merged work" && i.label == label)
            .unwrap_or_else(|| panic!("no {label}"))
            .clone()
    };
    k.store.run_palette_item(&pick("feature/login"));
    assert_eq!(k.st().sel, Selection::Commit(older));
    k.store.run_palette_item(&pick("#12 fix/crash"));
    assert_eq!(k.st().sel, Selection::Commit(newer));
}

#[test]
fn go_to_branch_lists_the_current_branch_first_and_unnamed_merges_by_sha() {
    let k = keys();
    let items = k.store.branch_items();
    let first = items.iter().find(|i| i.section == "Branches").unwrap();
    assert_eq!(
        (first.label.as_str(), first.keys.as_str()),
        ("develop", "HEAD")
    );
    // Folds whose merge message named nothing are told apart by their merge's SHA.
    k.set(|s| {
        let mut folds = s.folds.to_vec();
        let mut other = folds[0].clone();
        for f in [&mut folds[0], &mut other] {
            f.name = "merged into main".to_owned();
            f.named = false;
        }
        other.merge = "c13".to_owned();
        folds.push(other);
        s.folds = folds.into();
    });
    let merged: Vec<String> = k
        .store
        .branch_items()
        .into_iter()
        .filter(|i| i.section == "Merged work")
        .map(|i| i.label)
        .collect();
    assert_eq!(
        merged,
        [
            format!("merged into main · {}", crate::demo::short_sha("c11")),
            format!("merged into main · {}", crate::demo::short_sha("c13")),
        ]
    );
}

#[test]
fn enter_on_a_control_is_left_to_it() {
    let k = keys();
    k.set(|s| s.sel = Selection::Wip);
    let toasts = k.st().toasts.len();
    let out = k.key(&KeyInput::new("Enter").on_control());
    assert!(!out.prevent_default);
    assert!(k.st().hook.is_none());
    assert_eq!(k.st().toasts.len(), toasts, "no commit, not even a message");
    // Without a focused control, Enter on the working changes commits (here: says why not).
    k.press("Enter");
    assert!(k.st().hook.is_some() || k.st().toasts.len() > toasts);
}

// ---------------------------------------------------------------- Architecture (Rust addition)

#[test]
fn ctrl_shift_a_toggles_architecture_on_a_repository_tab() {
    let k = keys();
    assert!(k.key(&KeyInput::new("A").ctrl().shift()).prevent_default);
    assert!(k.st().architecture_shown());
    // The demo's model is there at once.
    assert!(k.st().active_architecture().unwrap().model.is_some());
    k.key(&KeyInput::new("a").ctrl().shift());
    assert!(!k.st().architecture_shown());
}

#[test]
fn while_architecture_is_shown_no_repository_key_acts() {
    let k = keys();
    k.store.select("c17");
    k.set(|s| {
        "msg".clone_into(&mut s.summary);
        s.skip_hooks = true;
        s.bottom = BottomPane::Merge;
    });
    k.store.toggle_architecture();
    let s = k.st();
    let (sel, wip, commits, hist) = (s.sel.clone(), s.wip.clone(), s.commits.len(), s.hist.len());
    for e in [
        KeyInput::new("g").ctrl(),
        KeyInput::new("f").ctrl(),
        KeyInput::new("b").ctrl(),
        KeyInput::new("Enter").ctrl(),
        KeyInput::new("Enter").ctrl().shift(),
        KeyInput::new("z").ctrl(),
        KeyInput::new("z").ctrl().shift(),
        KeyInput::new("j"),
        KeyInput::new("k"),
        KeyInput::new("h"),
        KeyInput::new("l"),
        KeyInput::new("s"),
        KeyInput::new("u"),
    ] {
        assert!(!k.key(&e).prevent_default, "{e:?}");
    }
    let s = k.st();
    assert_eq!(s.sel, sel);
    assert_eq!(s.wip, wip, "nothing was staged");
    assert_eq!(s.commits.len(), commits, "nothing was committed");
    assert_eq!(s.hist.len(), hist);
    assert!(s.modal.is_none() && !s.palette && s.confirm.is_none());
    // Escape leaves the merge tool where it is.
    k.press("Escape");
    assert_eq!(k.st().bottom, BottomPane::Merge);
    // The window keys still work: the palette, the sheet and switching tabs.
    k.key(&KeyInput::new("p").ctrl());
    assert!(k.st().palette);
    k.press("Escape");
    k.key(&KeyInput::new("/").ctrl());
    assert_eq!(k.st().modal, Some(Modal::Keys));
    k.press("Escape");
    k.key(&KeyInput::new("1").ctrl());
    assert_eq!(k.st().active, 0);
    // Hidden again, Ctrl+B and Ctrl+Enter act.
    k.key(&KeyInput::new("a").ctrl().shift());
    k.key(&KeyInput::new("b").ctrl());
    assert_eq!(k.st().modal, Some(Modal::Branch));
    k.press("Escape");
    k.key(&KeyInput::new("Enter").ctrl().shift());
    assert_eq!(k.st().commits.len(), commits + 1);
}

#[test]
fn ctrl_j_flips_the_outline_and_ctrl_k_hides_the_details_while_architecture_is_shown() {
    let k = keys();
    k.store.toggle_architecture();
    let left = k.st().left_open;
    let outline = |k: &Keys| k.st().active_architecture().unwrap().outline_open;
    assert!(!outline(&k), "Architecture opens with the outline closed");
    k.key(&KeyInput::new("j").ctrl());
    assert!(outline(&k));
    assert_eq!(k.st().left_open, left, "the repository's left panel stays");
    k.key(&KeyInput::new("k").ctrl());
    assert!(!k.st().right_open);
    k.key(&KeyInput::new("j").ctrl());
    assert!(!outline(&k));
    assert_eq!(k.st().left_open, left);
}

#[test]
fn escape_closes_an_architecture_menu_first() {
    let k = keys();
    k.store.toggle_architecture();
    k.store.open_arch_menu(crate::architecture::ArchMenu::More);
    k.press("Escape");
    let s = k.st();
    assert_eq!(s.active_architecture().unwrap().menu, None);
    assert!(s.architecture_shown(), "Escape does not leave Architecture");
}
