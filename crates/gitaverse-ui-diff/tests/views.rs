//! The diff view and the merge tool on GPUI's headless test platform (`TestAppContext`,
//! rust-coding-standards.md §15.6): the `App.test.tsx` cases this crate owns (`PARITY.md`),
//! plus the rest of the views' behaviour, driven with clicks and keys like a user.
//!
//! The test platform has no text system (text has no width) and never activates accessibility
//! (`gitaverse-ui-theme`'s canary), so the tests find elements by their debug selectors and
//! check the store's state and which elements are drawn; the texts the TS tests read are
//! checked through the pure functions that produce them (`rows`, `panes`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_diff::panes::{OURS, THEIRS, status_label};
use gitaverse_ui_diff::rows::{DiffRow, RowOptions, diff_rows, lines_selected_label};
use gitaverse_ui_diff::{DiffView, MergeTool};
use gitaverse_ui_model::bridge::{FileDiff, HunkSelection, RepoOp};
use gitaverse_ui_model::demo::{DEMO_NOW, diff_for, lane, merge_blocks};
use gitaverse_ui_model::merge::{OutputKind, merge_output, unresolved_count};
use gitaverse_ui_model::test_support::FakeBridge;
use gitaverse_ui_model::{
    AppStore, BottomPane, DiffMode, FileArea, FileChange, FileSource, FileStatus, GitBridge,
    SelectedFile, StoreDeps, ThemeKind,
};
use gitaverse_ui_theme::StoreHandle;
use gpui::{
    AppContext as _, Entity, Modifiers, Render, ScrollDelta, ScrollWheelEvent, TestAppContext,
    VisualTestContext, point, px, size,
};

const PALETTE: &str = "src/palette/Palette.tsx";

struct Win<'a, V: 'static> {
    store: Arc<AppStore>,
    clock: FakeClock,
    view: Entity<V>,
    window: &'a mut VisualTestContext,
}

/// A store over the demo repository (or a real one behind `bridge`), its spawned work on the
/// test executor and its timers on a manual clock.
fn store(cx: &TestAppContext, bridge: Option<Arc<FakeBridge>>) -> (Arc<AppStore>, FakeClock) {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = cx.executor();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: bridge.map(|b| b as Arc<dyn GitBridge>),
        spawn: Arc::new(move |f| ex.spawn(f).detach()),
    });
    (store, clock)
}

/// Opens a desktop-sized window (1440 × 900, as `App.test.tsx`) showing the view `build`
/// makes over `store`.
fn open<V: Render + 'static>(
    cx: &mut TestAppContext,
    store: Arc<AppStore>,
    clock: FakeClock,
    build: impl FnOnce(Entity<StoreHandle>, &mut gpui::Context<'_, V>) -> V + 'static,
) -> Win<'_, V> {
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (view, window) = cx.add_window_view(move |_, cx| build(handle, cx));
    window.simulate_resize(size(px(1440.0), px(900.0)));
    window.run_until_parked();
    Win {
        store,
        clock,
        view,
        window,
    }
}

fn demo_diff(cx: &mut TestAppContext) -> Win<'_, DiffView> {
    let (store, clock) = store(cx, None);
    open(cx, store, clock, DiffView::new)
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

impl<V: 'static> Win<'_, V> {
    fn has(&mut self, selector: &str) -> bool {
        self.window
            .debug_bounds(leak(selector.to_owned()))
            .is_some()
    }

    fn click(&mut self, selector: &str) {
        let bounds = self
            .window
            .debug_bounds(leak(selector.to_owned()))
            .unwrap_or_else(|| panic!("no element {selector}"));
        self.window
            .simulate_click(bounds.center(), Modifiers::none());
        self.window.run_until_parked();
    }

    fn settle(&mut self) {
        self.window.run_until_parked();
    }

    fn toasts(&self) -> Vec<String> {
        self.store
            .state()
            .toasts
            .iter()
            .map(|t| t.msg.clone())
            .collect()
    }

    fn select_wip(&mut self, p: &str, s: FileStatus, area: Option<FileArea>) {
        self.store
            .select_file(&FileChange { p: p.to_owned(), s }, FileSource::Wip, area);
        self.settle();
    }
}

/// The keys of the first `n` selectable lines of the demo diff of `p`.
fn selectable_keys(p: &str, n: usize) -> Vec<String> {
    let hunks = diff_for(p, FileStatus::Modified);
    let sel = std::collections::BTreeSet::new();
    diff_rows(
        &hunks,
        RowOptions {
            mode: DiffMode::Unified,
            is_wip: true,
            sel_lines: &sel,
        },
        |_| false,
    )
    .into_iter()
    .filter_map(|r| match r {
        DiffRow::Line {
            hi,
            i,
            selectable: true,
            ..
        } => Some(format!("{hi}:{i}")),
        _ => None,
    })
    .take(n)
    .collect()
}

// ---------------------------------------------------------------- App.test.tsx (PARITY.md)

/// App.test.tsx `selects diff lines and stages them`.
#[gpui::test]
fn selects_diff_lines_and_stages_them(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    // TS clicks Palette.tsx in the working changes (the left panel, gitaverse-ui-panels).
    w.select_wip(PALETTE, FileStatus::Modified, None);
    let keys = selectable_keys(PALETTE, 2);
    assert_eq!(keys.len(), 2);
    assert!(!w.has("diff-floating-bar"));
    w.click(&format!("diff-line-{}", keys[0]));
    w.click(&format!("diff-line-{}", keys[1]));
    assert_eq!(w.store.state().sel_lines.len(), 2);
    assert!(w.has("diff-floating-bar"));
    assert_eq!(lines_selected_label(2), "2 lines selected");
    w.click("button-stage-lines");
    assert!(
        w.toasts()
            .contains(&"Staged 2 lines of Palette.tsx".to_owned())
    );
    assert!(w.store.state().sel_lines.is_empty());
    assert!(!w.has("diff-floating-bar"));
}

/// App.test.tsx `shows the split diff`.
#[gpui::test]
fn shows_the_split_diff(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    assert!(w.has("diff-line-0:0"));
    assert!(!w.has("split-row-0:0"));
    w.click("seg-diff-mode-split");
    assert_eq!(w.store.state().diff_mode, DiffMode::Split);
    assert!(w.has("split-row-0:0"));
    assert!(!w.has("diff-line-0:0"));
    w.click("seg-diff-mode-unified");
    assert_eq!(w.store.state().diff_mode, DiffMode::Unified);
    assert!(w.has("diff-line-0:0"));
}

/// App.test.tsx `ticking individual conflicts writes the output`.
#[gpui::test]
fn ticking_individual_conflicts_writes_the_output(cx: &mut TestAppContext) {
    let mut w = conflicted(cx);
    let blocks = merge_blocks();
    assert_eq!(unresolved_count(&blocks, &w.store.state().mc), 2);
    let markers_before = output_markers(&w.store);
    assert_eq!(markers_before, 6);
    // `getAllByRole('checkbox', { name: /conflict 1 of 2/ })[0]`: the current pane's box.
    w.click("merge-check-cur-h1");
    let s = w.store.state();
    let unresolved = unresolved_count(&blocks, &s.mc);
    assert_eq!(status_label(unresolved, 2), "1 of 2 conflicts unresolved");
    // The output takes the ticked side: the first conflict's markers are gone.
    assert_eq!(output_markers(&w.store), 3);
    assert!(
        merge_output(&blocks, &s.mc, OURS, THEIRS)
            .iter()
            .any(|o| o.kind == OutputKind::Taken)
    );
    // Unticking brings the conflict back.
    w.click("merge-check-cur-h1");
    assert_eq!(unresolved_count(&blocks, &w.store.state().mc), 2);
}

// ---------------------------------------------------------------- the rest of DiffView

fn output_markers(store: &AppStore) -> usize {
    merge_output(&merge_blocks(), &store.state().mc, OURS, THEIRS)
        .iter()
        .filter(|o| o.kind == OutputKind::Marker)
        .count()
}

#[gpui::test]
fn without_a_selected_file_the_view_shows_the_empty_state(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    assert!(w.has("diff-code"));
    assert!(!w.has("diff-empty"));
    w.store.update(|s| {
        s.sel_file = None;
        true
    });
    w.settle();
    assert!(w.has("diff-empty"));
    assert!(!w.has("diff-code"));
}

#[gpui::test]
fn stage_hunk_toggles_the_demo_hunk(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    w.select_wip(PALETTE, FileStatus::Modified, None);
    assert!(w.has("button-discard-hunk-0"));
    w.click("button-stage-hunk-0");
    let staged = |w: &Win<'_, DiffView>| {
        w.store
            .state()
            .hunk_staged
            .get(PALETTE)
            .and_then(|m| m.get(&0))
            .copied()
    };
    assert_eq!(staged(&w), Some(true));
    // The same button now unstages.
    w.click("button-stage-hunk-0");
    assert_eq!(staged(&w), Some(false));
}

#[gpui::test]
fn discard_hunk_asks_for_confirmation(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    w.select_wip(PALETTE, FileStatus::Modified, None);
    assert!(w.store.state().confirm.is_none());
    w.click("button-discard-hunk-0");
    let confirm = w.store.state().confirm.clone().expect("a confirmation");
    assert_eq!(confirm.title, "Discard changes to Palette.tsx?");
}

#[gpui::test]
fn clear_drops_the_line_selection(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    w.select_wip(PALETTE, FileStatus::Modified, None);
    let key = selectable_keys(PALETTE, 1).remove(0);
    w.click(&format!("diff-line-{key}"));
    assert_eq!(w.store.state().sel_lines.len(), 1);
    // The click also focuses the code region and puts the keyboard cursor on the line.
    assert!(w.view.read_with(w.window, |v, _| v.cursor()).is_some());
    // Clicking the line again unselects it; Clear drops every selected line.
    w.click(&format!("diff-line-{key}"));
    assert!(w.store.state().sel_lines.is_empty());
    w.click(&format!("diff-line-{key}"));
    w.click("button-diff-clear-lines");
    assert!(w.store.state().sel_lines.is_empty());
    assert!(!w.has("diff-floating-bar"));
}

#[gpui::test]
fn context_lines_are_not_selectable(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    w.select_wip(PALETTE, FileStatus::Modified, None);
    let hunks = diff_for(PALETTE, FileStatus::Modified);
    let ctx = hunks[0]
        .lines
        .iter()
        .position(|l| l.kind == gitaverse_ui_model::LineKind::Context)
        .expect("a context line");
    w.click(&format!("diff-line-0:{ctx}"));
    assert!(w.store.state().sel_lines.is_empty());
}

#[gpui::test]
fn whitespace_history_and_meld_chips(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    let p = w.store.state().sel_file.clone().unwrap().p;
    assert!(!w.store.state().ws);
    w.click("chip-diff-ws");
    assert!(w.store.state().ws);
    w.click("chip-diff-ws");
    assert!(!w.store.state().ws);
    w.click("chip-diff-history");
    w.click("chip-diff-meld");
    assert_eq!(
        w.toasts(),
        [
            format!("File history for {p} — 14 commits, follows renames"),
            "Opened in Meld".to_owned()
        ]
    );
    // Ordinary toasts leave after their time.
    w.clock.advance_ms(5200);
    w.settle();
    assert_eq!(w.toasts(), Vec::<String>::new());
}

#[gpui::test]
fn a_commit_file_has_no_hunk_buttons_and_no_line_selection(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    let commit = w.store.state().commits[2].id.clone();
    w.store.update(|s| {
        s.sel = gitaverse_ui_model::Selection::Commit(commit.clone());
        s.sel_file = Some(SelectedFile {
            p: PALETTE.to_owned(),
            s: FileStatus::Modified,
            src: FileSource::Commit,
            area: None,
        });
        true
    });
    w.settle();
    assert!(w.has("hunk-0"));
    assert!(!w.has("button-stage-hunk-0"));
    assert!(!w.has("button-discard-hunk-0"));
    let key = selectable_keys(PALETTE, 1).remove(0);
    w.click(&format!("diff-line-{key}"));
    assert!(w.store.state().sel_lines.is_empty());
}

#[gpui::test]
fn the_keyboard_moves_a_line_cursor_selects_lines_and_stages_hunks(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    w.select_wip(PALETTE, FileStatus::Modified, None);
    let view = w.view.clone();
    w.window.update(|window, cx| {
        let focus = view.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
    });
    w.settle();
    // Row 0 is the first hunk header; the first selectable line follows somewhere below.
    let hunks = diff_for(PALETTE, FileStatus::Modified);
    let sel = std::collections::BTreeSet::new();
    let rows = diff_rows(
        &hunks,
        RowOptions {
            mode: DiffMode::Unified,
            is_wip: true,
            sel_lines: &sel,
        },
        |_| false,
    );
    let target = rows
        .iter()
        .position(|r| {
            matches!(
                r,
                DiffRow::Line {
                    selectable: true,
                    ..
                }
            )
        })
        .unwrap();
    w.window.simulate_keystrokes("down");
    assert_eq!(w.view.read_with(w.window, |v, _| v.cursor()), Some(0));
    for _ in 0..target {
        w.window.simulate_keystrokes("down");
    }
    w.settle();
    assert_eq!(w.view.read_with(w.window, |v, _| v.cursor()), Some(target));
    w.window.simulate_keystrokes("space");
    w.settle();
    assert_eq!(w.store.state().sel_lines.len(), 1);
    // Home goes back to the hunk header, where Enter stages the hunk.
    w.window.simulate_keystrokes("home enter");
    w.settle();
    assert_eq!(w.view.read_with(w.window, |v, _| v.cursor()), Some(0));
    assert_eq!(
        w.store
            .state()
            .hunk_staged
            .get(PALETTE)
            .and_then(|m| m.get(&0))
            .copied(),
        Some(true)
    );
    w.window.simulate_keystrokes("end");
    assert_eq!(
        w.view.read_with(w.window, |v, _| v.cursor()),
        Some(rows.len() - 1)
    );
    // Another file resets the cursor.
    w.select_wip("src/graph/lanes.ts", FileStatus::Modified, None);
    assert_eq!(w.view.read_with(w.window, |v, _| v.cursor()), None);
}

#[gpui::test]
fn the_code_region_is_a_tab_stop(cx: &mut TestAppContext) {
    let w = demo_diff(cx);
    let view = w.view.clone();
    let mut reached = false;
    for _ in 0..12 {
        w.window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        w.window.run_until_parked();
        reached = w
            .window
            .update(|window, cx| view.read(cx).focus_handle().is_focused(window));
        if reached {
            break;
        }
    }
    assert!(reached, "Tab reaches the diff lines");
}

#[gpui::test]
fn long_lines_scroll_sideways_and_hunk_headers_stay_in_view(cx: &mut TestAppContext) {
    let mut w = demo_diff(cx);
    w.select_wip(PALETTE, FileStatus::Modified, None);
    // The test platform measures no text, so the rows are as wide as their gutters (179 px):
    // a 120 px window makes them overflow.
    w.window.simulate_resize(size(px(120.0), px(600.0)));
    w.settle();
    let line = |w: &mut Win<'_, DiffView>| w.window.debug_bounds("diff-line-0:0").unwrap();
    let head = |w: &mut Win<'_, DiffView>| w.window.debug_bounds("hunk-head-0").unwrap();
    let (line_x, head_x) = (line(&mut w).origin.x, head(&mut w).origin.x);
    assert!(line(&mut w).size.width > px(120.0));
    let code = w.window.debug_bounds("diff-code").unwrap();
    w.window.simulate_event(ScrollWheelEvent {
        position: code.center(),
        delta: ScrollDelta::Pixels(point(px(-40.0), px(0.0))),
        ..ScrollWheelEvent::default()
    });
    w.settle();
    assert!(line(&mut w).origin.x < line_x, "the lines scroll sideways");
    assert_eq!(head(&mut w).origin.x, head_x, "the hunk header stays put");
}

// ---------------------------------------------------------------- a real repository

const SHOP: &str = "/home/ana/code/shop";

fn real_diff(cx: &mut TestAppContext) -> (Win<'_, DiffView>, Arc<FakeBridge>) {
    let bridge = FakeBridge::new();
    let (store, clock) = store(cx, Some(Arc::clone(&bridge)));
    cx.executor().spawn(store.open_repository(SHOP)).detach();
    cx.run_until_parked();
    assert!(store.state().repo.is_some());
    (open(cx, store, clock, DiffView::new), bridge)
}

#[gpui::test]
fn a_real_repository_stages_and_unstages_hunks_through_the_core(cx: &mut TestAppContext) {
    let (mut w, bridge) = real_diff(cx);
    w.select_wip(
        "src/cart.ts",
        FileStatus::Modified,
        Some(FileArea::Unstaged),
    );
    assert!(
        w.store
            .state()
            .diff
            .as_ref()
            .is_some_and(|d| d.data.is_some())
    );
    assert!(w.has("button-discard-hunk-0"));
    w.click("button-stage-hunk-0");
    // The staged side has no Discard, and its button unstages.
    w.select_wip("README.md", FileStatus::Modified, Some(FileArea::Staged));
    assert!(!w.has("button-discard-hunk-0"));
    w.click("button-stage-hunk-0");
    let hunk = |hunk| HunkSelection { hunk, lines: None };
    assert_eq!(
        bridge.ops(),
        [
            RepoOp::StageHunks {
                path: "src/cart.ts".to_owned(),
                hunks: vec![hunk(0)]
            },
            RepoOp::UnstageHunks {
                path: "README.md".to_owned(),
                hunks: vec![hunk(0)]
            },
        ]
    );
}

#[gpui::test]
fn a_real_repository_stages_selected_lines(cx: &mut TestAppContext) {
    let (mut w, bridge) = real_diff(cx);
    w.select_wip(
        "src/cart.ts",
        FileStatus::Modified,
        Some(FileArea::Unstaged),
    );
    // The fake diff: a context line, then a deletion and an addition.
    w.click("diff-line-0:1");
    w.click("diff-line-0:2");
    w.click("button-stage-lines");
    assert_eq!(
        bridge.ops(),
        [RepoOp::StageHunks {
            path: "src/cart.ts".to_owned(),
            hunks: vec![HunkSelection {
                hunk: 0,
                lines: Some(vec![1, 2])
            }]
        }]
    );
}

#[gpui::test]
fn a_real_repository_shows_the_note_while_loading(cx: &mut TestAppContext) {
    let (mut w, _bridge) = real_diff(cx);
    w.store.update(|s| {
        if let Some(d) = s.diff.as_mut() {
            d.loading = true;
            d.data = None;
        }
        true
    });
    w.settle();
    assert!(w.has("diff-note"));
    assert!(!w.has("hunk-0"));
}

#[gpui::test]
fn a_cut_diff_offers_the_whole_diff_and_keeps_its_hunks_stageable(cx: &mut TestAppContext) {
    let (mut w, bridge) = real_diff(cx);
    let cut = |w: &mut Win<'_, DiffView>| {
        bridge.lock().next_diff = Some(Ok(FileDiff {
            truncated: true,
            note: Some("Diff truncated".to_owned()),
            ..FakeBridge::default_diff("src/cart.ts")
        }));
        w.select_wip(
            "src/cart.ts",
            FileStatus::Modified,
            Some(FileArea::Unstaged),
        );
        assert!(w.has("diff-note"));
        assert!(w.has("button-diff-show-full"));
    };
    cut(&mut w);
    // The hunks before the cut keep the whole diff's indexes, so they stage as usual.
    w.click("diff-line-0:1");
    w.click("button-stage-lines");
    assert_eq!(
        bridge.ops(),
        [RepoOp::StageHunks {
            path: "src/cart.ts".to_owned(),
            hunks: vec![HunkSelection {
                hunk: 0,
                lines: Some(vec![1])
            }]
        }]
    );
    cut(&mut w);
    w.click("button-diff-show-full");
    assert_eq!(bridge.lock().diff_full.last(), Some(&true));
    assert!(!w.has("button-diff-show-full"));
    assert!(!w.has("diff-note"));
    assert!(w.has("hunk-0"));
}

#[gpui::test]
fn renders_that_change_nothing_keep_the_rows(cx: &mut TestAppContext) {
    let (mut w, _bridge) = real_diff(cx);
    w.select_wip(
        "src/cart.ts",
        FileStatus::Modified,
        Some(FileArea::Unstaged),
    );
    let rows = |w: &mut Win<'_, DiffView>| w.view.read_with(w.window, |v, _| v.frames_built());
    let first = rows(&mut w);
    // An unrelated store change re-renders the view without rebuilding its rows.
    w.store.update(|s| {
        s.zoom += 0.1;
        true
    });
    w.settle();
    assert_eq!(rows(&mut w), first);
    w.click("diff-line-0:1");
    assert_ne!(rows(&mut w), first);
}

// ---------------------------------------------------------------- the rest of MergeTool

/// The demo stopped on the conflicted rebase of `fix/crlf-diff` onto `main` (TS: the `1
/// conflict` pill of the graph, then 1 s), with the merge tool open.
fn conflicted(cx: &mut TestAppContext) -> Win<'_, MergeTool> {
    let (store, clock) = store(cx, None);
    store.rebase_onto(lane::CRLF, lane::MAIN);
    clock.advance_ms(1000);
    cx.run_until_parked();
    assert_eq!(store.state().bottom, BottomPane::Merge);
    open(cx, store, clock, MergeTool::new)
}

#[gpui::test]
fn show_base_adds_the_base_pane(cx: &mut TestAppContext) {
    let mut w = conflicted(cx);
    assert!(w.has("merge-pane-cur"));
    assert!(w.has("merge-pane-inc"));
    assert!(!w.has("merge-pane-base"));
    w.click("chip-merge-show-base");
    assert!(w.store.state().show_base);
    assert!(w.has("merge-pane-base"));
    // The base pane has no checkboxes.
    assert!(w.has("merge-check-cur-h1"));
    assert!(w.has("merge-check-inc-h2"));
}

#[gpui::test]
fn take_all_then_mark_resolved_finishes_the_conflict(cx: &mut TestAppContext) {
    let mut w = conflicted(cx);
    // Disabled while conflicts are open: clicking does nothing.
    w.click("button-merge-mark-resolved");
    assert_eq!(w.store.state().bottom, BottomPane::Merge);
    assert!(
        w.store
            .state()
            .rebase
            .as_ref()
            .is_some_and(|rb| !rb.resolved)
    );
    w.click("chip-merge-take-theirs");
    let blocks = merge_blocks();
    assert_eq!(unresolved_count(&blocks, &w.store.state().mc), 0);
    assert_eq!(output_markers(&w.store), 0);
    w.click("chip-merge-take-ours");
    assert_eq!(unresolved_count(&blocks, &w.store.state().mc), 0);
    w.click("button-merge-mark-resolved");
    assert_eq!(w.store.state().bottom, BottomPane::Diff);
    assert!(
        w.store
            .state()
            .rebase
            .as_ref()
            .is_some_and(|rb| rb.resolved)
    );
    assert!(
        w.toasts()
            .contains(&"Marked src/diff/eol.ts resolved — press Continue".to_owned())
    );
}

#[gpui::test]
fn the_close_button_returns_to_the_diff(cx: &mut TestAppContext) {
    let mut w = conflicted(cx);
    w.click("icon-button-merge-close");
    assert_eq!(w.store.state().bottom, BottomPane::Diff);
    assert!(w.store.state().rebase.is_some());
}

#[gpui::test]
fn the_output_lists_every_merged_line(cx: &mut TestAppContext) {
    let mut w = conflicted(cx);
    let lines = merge_output(&merge_blocks(), &w.store.state().mc, OURS, THEIRS).len();
    assert!(w.has("merge-out-0"));
    assert!(w.has(&format!("merge-out-{}", lines - 1)));
    assert!(!w.has(&format!("merge-out-{lines}")));
}

// ---------------------------------------------------------------- pictures (Rust addition)

/// A tiny PNG (one white pixel).
const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08, 0xd7, 0x63, 0xf8, 0xff, 0xff, 0x3f,
    0x00, 0x05, 0xfe, 0x02, 0xfe, 0xa7, 0x35, 0x81, 0x84, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

/// Draws every readable drawing as the one-pixel PNG.
struct Renderer;

impl gitaverse_ui_model::imagination::DrawingRenderer for Renderer {
    fn thumbnail_png(&self, json: &[u8], _max_side: u32) -> Option<Vec<u8>> {
        json.starts_with(b"{").then(|| PNG_1X1.to_vec())
    }
}

#[gpui::test]
fn a_changed_drawing_shows_its_versions_as_pictures_and_opens_in_imagination(
    cx: &mut TestAppContext,
) {
    let (mut w, bridge) = real_diff(cx);
    bridge.lock().versions = Some(gitaverse_ui_model::FileVersions {
        before: None,
        after: Some(Arc::from(
            &b"{\"format\": \"gitaverse-imagination-drawing\"}"[..],
        )),
    });
    w.view
        .update(w.window, |v, _| v.set_drawing_renderer(Arc::new(Renderer)));
    let drawing = ".imagination/Idea/Sketch/drawing.json";
    w.select_wip(drawing, FileStatus::Added, Some(FileArea::Unstaged));
    w.settle();
    assert!(w.has("diff-pictures"));
    assert!(w.has("diff-picture-before"));
    assert!(w.has("diff-picture-after"));
    let (before, after) = w.view.read_with(w.window, |v, _| {
        let p = v.pictures().expect("pictures");
        (p.before.is_some(), p.after.is_some())
    });
    assert_eq!((before, after), (false, true), "added: nothing before");
    // The raw diff stays reachable.
    w.click("chip-diff-raw");
    assert!(w.view.read_with(w.window, |v, _| v.shows_raw()));
    assert!(!w.has("diff-pictures"));
    w.click("chip-diff-raw");
    assert!(w.has("diff-pictures"));
    // "Open in Imagination" opens the repository's sketchbook with the drawing.
    w.click("button-diff-open-imagination");
    let s = w.store.state();
    assert_eq!(
        s.active_tab().map(|t| t.kind),
        Some(gitaverse_ui_model::TabKind::Imagination)
    );
    assert_eq!(s.imagination_open.as_deref(), Some(drawing));
}

#[gpui::test]
fn a_changed_png_shows_as_pictures_not_as_binary(cx: &mut TestAppContext) {
    let (mut w, bridge) = real_diff(cx);
    bridge.lock().versions = Some(gitaverse_ui_model::FileVersions {
        before: Some(Arc::from(PNG_1X1)),
        after: Some(Arc::from(PNG_1X1)),
    });
    w.select_wip(
        ".imagination/Sketch/preview.png",
        FileStatus::Modified,
        Some(FileArea::Unstaged),
    );
    w.settle();
    assert!(w.has("diff-pictures"));
    assert!(
        !w.has("button-diff-open-imagination"),
        "only a drawing opens"
    );
    let both = w.view.read_with(w.window, |v, _| {
        let p = v.pictures().unwrap();
        p.before.is_some() && p.after.is_some()
    });
    assert!(both);
    // A source file has no pictures.
    w.select_wip(
        "src/cart.ts",
        FileStatus::Modified,
        Some(FileArea::Unstaged),
    );
    w.settle();
    assert!(!w.has("diff-pictures"));
}
