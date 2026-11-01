//! The changed-files trees and the composition bar (Rust addition, board A of the change map)
//! in the panels: rows that stay built across hovering and selecting, the keyboard over 5,000
//! files, the filter, a segment click, and a partly staged file in both trees.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "view tests: assertions on a headless window"
)]

mod common;

use std::sync::Arc;

use common::{Panels, click, demo, press, settle, shown, type_text};
use gitaverse_ui_model::file_tree::TreeSide;
use gitaverse_ui_model::{FileArea, FileChange, FileSource, FileStat, FileStatus, Selection};
use gitaverse_ui_panels::ChangedFiles;
use gpui::{Entity, TestAppContext, VisualTestContext};

fn tree(
    view: &Entity<Panels>,
    window: &mut VisualTestContext,
    side: TreeSide,
) -> Entity<ChangedFiles> {
    window.update(|_, cx| view.read(cx).right.read(cx).changed_files(side).clone())
}

/// `(frames, trees)` built so far by the tree of `side`.
fn built(view: &Entity<Panels>, window: &mut VisualTestContext, side: TreeSide) -> (usize, usize) {
    let t = tree(view, window, side);
    window.update(|_, cx| {
        let t = t.read(cx);
        (t.frames_built(), t.trees_built())
    })
}

/// A demo commit given `n` changed files in `crates/c{i % 20}/src/`.
fn big_commit(f: &common::Fixture, n: usize) -> String {
    let id = f.state().commits[5].id.clone();
    let stats: Arc<[FileStat]> = (0..n)
        .map(|i| {
            FileStat::new(
                &format!("crates/c{:02}/src/f{i:05}.rs", i % 20),
                FileStatus::Modified,
                1,
                1,
            )
        })
        .collect::<Vec<_>>()
        .into();
    let target = id.clone();
    f.store.update(move |s| {
        s.extras.edit(&target, |e| e.stats = Some(stats));
        true
    });
    f.store.select(&id);
    id
}

#[gpui::test]
fn hovering_and_selecting_never_rebuild_the_rows(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    settle(window, &f);
    let before = built(&view, window, TreeSide::Unstaged);
    assert!(before.0 >= 1 && before.1 >= 1);
    let ids: Vec<String> = f.state().commits.iter().map(|c| c.id.clone()).collect();
    for i in 0..100 {
        let id = ids[i % ids.len()].clone();
        f.store.update(move |s| {
            s.hover_node = Some(id);
            true
        });
        window.run_until_parked();
    }
    assert_eq!(built(&view, window, TreeSide::Unstaged), before);
    let files: Vec<FileChange> = gitaverse_ui_panels::details::unstaged(&f.state().wip)
        .into_iter()
        .map(|w| FileChange {
            p: w.p.clone(),
            s: w.s,
        })
        .collect();
    for i in 0..100 {
        f.store.select_file(
            &files[i % files.len()],
            FileSource::Wip,
            Some(FileArea::Unstaged),
        );
        window.run_until_parked();
    }
    assert_eq!(built(&view, window, TreeSide::Unstaged), before);
}

#[gpui::test]
fn a_partly_staged_file_shows_in_both_trees_and_clicks_select_its_side(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    assert!(shown(window, "tree-s:src/palette/rank.ts"));
    click(window, "tree-s:src/palette/rank.ts");
    let sel = f.state().sel_file.clone().unwrap();
    assert_eq!(sel.area, Some(FileArea::Staged));
    // The unstaged row, through the keyboard (the window is short: it is below the fold).
    // A folder row closes on click.
    assert!(shown(window, "tree-u:src/graph/lanes.ts"));
    click(window, "tree-d:u:src/graph");
    assert!(!shown(window, "tree-u:src/graph/lanes.ts"));
    press(window, "end");
    press(window, "enter");
    assert_eq!(
        f.state().sel_file.as_ref().map(|s| s.p.as_str()),
        Some("src/palette/rank.ts")
    );
    assert_eq!(
        f.state().sel_file.as_ref().and_then(|s| s.area),
        Some(FileArea::Unstaged)
    );
    // Home goes back up; Right opens the closed folder again.
    press(window, "home");
    press(window, "down");
    press(window, "right");
    assert!(shown(window, "tree-u:src/graph/lanes.ts"));
}

#[gpui::test]
fn five_thousand_files_render_only_the_visible_rows_and_home_end_reach_both_ends(
    cx: &mut TestAppContext,
) {
    let (f, view, window) = demo(cx);
    big_commit(&f, 5000);
    settle(window, &f);
    let t = tree(&view, window, TreeSide::Commit);
    // Over the auto-expand limit: the tree opens collapsed to its 20 crates.
    let rows = window.update(|_, cx| t.read(cx).rows());
    assert_eq!(rows.len(), 20);
    // Open every crate: 5,020 rows, of which only the visible ones are built.
    for _ in 0..2 {
        let rows = window.update(|_, cx| t.read(cx).rows());
        let keys: Vec<Arc<str>> = rows
            .iter()
            .filter(|r| r.expanded == Some(false))
            .map(|r| Arc::clone(&r.key))
            .collect();
        f.store.set_tree_nodes(TreeSide::Commit, &keys, true);
        settle(window, &f);
    }
    let rows = window.update(|_, cx| t.read(cx).rows());
    assert!(rows.len() > 5000);
    assert!(shown(window, &format!("tree-{}", rows[0].key)));
    assert!(!shown(
        window,
        &format!("tree-{}", rows[rows.len() - 1].key)
    ));
    // Keyboard: focus the tree, End reaches the last row and draws it, Home the first.
    let handle = window.update(|_, cx| t.read(cx).focus_handle().clone());
    window.update(|w, cx| handle.focus(w, cx));
    press(window, "end");
    let last = Arc::clone(&rows[rows.len() - 1].key);
    assert_eq!(
        window.update(|_, cx| t.read(cx).active()),
        Some(Arc::clone(&last))
    );
    assert!(shown(window, &format!("tree-{last}")));
    press(window, "home");
    assert!(shown(window, &format!("tree-{}", rows[0].key)));
    assert_eq!(
        window.update(|_, cx| t.read(cx).active()),
        Some(Arc::clone(&rows[0].key))
    );
    // Enter on a file opens it.
    press(window, "down");
    press(window, "down");
    press(window, "enter");
    let sel = f.state().sel_file.clone().unwrap();
    assert_eq!(sel.src, FileSource::Commit);
    assert!(sel.p.starts_with("crates/c00/src/"), "{}", sel.p);
    assert!(matches!(f.state().sel, Selection::Commit(_)));
}

#[gpui::test]
fn typing_in_the_filter_narrows_the_rows(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    let input = window.update(|_, cx| {
        view.read(cx)
            .right
            .read(cx)
            .files_filter(TreeSide::Unstaged)
            .clone()
    });
    window.update(|w, cx| input.update(cx, |i, cx| i.focus(w, cx)));
    type_text(window, "lanes");
    settle(window, &f);
    assert_eq!(&*f.state().tree_ui.wip.filter, "lanes");
    assert!(shown(window, "tree-u:src/graph/lanes.ts"));
    assert!(!shown(window, "tree-u:src/palette/Palette.tsx"));
}

#[gpui::test]
fn a_segment_click_shows_only_its_layer_and_a_second_click_shows_everything(
    cx: &mut TestAppContext,
) {
    let (f, _view, window) = demo(cx);
    assert!(shown(window, "wip-composition"));
    click(window, "wip-segment-Core");
    settle(window, &f);
    assert_eq!(&*f.state().tree_ui.wip.filter, "layer:Core");
    assert!(shown(window, "tree-u:src/legacy/oldPalette.ts"));
    assert!(!shown(window, "tree-u:src/graph/lanes.ts"));
    click(window, "wip-segment-Core");
    settle(window, &f);
    assert_eq!(&*f.state().tree_ui.wip.filter, "");
    // The split control and "Tests under code".
    click(window, "seg-wip-split-crate");
    assert_eq!(
        f.state().tree_ui.split,
        gitaverse_ui_model::composition::Split::Crate
    );
    click(window, "chip-wip-tests-nested");
    assert!(!f.state().tree_ui.commit.nest_tests);
}
