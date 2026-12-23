use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_model::bridge::FileDiff;
use gitaverse_ui_model::demo::{DEMO_NOW, NO_BG, diff_for, short_sha};
use gitaverse_ui_model::test_support::{FakeBridge, ManualExecutor};
use gitaverse_ui_model::{
    AppState, AppStore, DiffLine, DiffMode, DiffState, FileArea, FileSource, FileStatus, GitBridge,
    Hunk, LineKind, SelectedFile, Selection, StoreDeps, initial_state,
};

use super::*;

fn line(kind: LineKind, old: Option<u32>, new: Option<u32>, text: &str) -> DiffLine {
    DiffLine {
        kind,
        old,
        new,
        text: text.to_owned(),
    }
}

fn hunk() -> Hunk {
    Hunk {
        h: "@@ -1,3 +1,3 @@ fn".to_owned(),
        lines: vec![
            line(LineKind::Context, Some(1), Some(1), "let a = 1;"),
            line(LineKind::Del, Some(2), None, "let b = 2;"),
            line(LineKind::Add, None, Some(2), "let b = 3;"),
            line(LineKind::Context, Some(3), Some(3), "done();"),
        ],
    }
}

fn wip(p: &str, area: Option<FileArea>) -> SelectedFile {
    SelectedFile {
        p: p.to_owned(),
        s: FileStatus::Modified,
        src: FileSource::Wip,
        area,
    }
}

/// A store with a real repository open behind the fake bridge (`s.repo` set).
fn real_state() -> AppState {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: Some(bridge as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    ex.run(store.open_repository("/home/ana/code/shop"));
    ex.settle();
    let s = store.state();
    assert!(s.repo.is_some());
    (*s).clone()
}

fn opts(mode: DiffMode, is_wip: bool, sel: &BTreeSet<String>) -> RowOptions<'_> {
    RowOptions {
        mode,
        is_wip,
        sel_lines: sel,
    }
}

#[test]
fn unified_rows_are_a_header_then_every_line_with_its_selection() {
    let sel: BTreeSet<String> = ["0:2".to_owned()].into();
    let rows = diff_rows(&[hunk()], opts(DiffMode::Unified, true, &sel), |_| false);
    assert_eq!(rows.len(), 5);
    assert_eq!(
        rows[0],
        DiffRow::HunkHead {
            hi: 0,
            header: "@@ -1,3 +1,3 @@ fn".to_owned(),
            staged: false
        }
    );
    let flags: Vec<(bool, bool)> = rows[1..]
        .iter()
        .map(|r| match r {
            DiffRow::Line {
                selectable,
                selected,
                ..
            } => (*selectable, *selected),
            _ => panic!("a line"),
        })
        .collect();
    // Context lines are not selectable; the selected key is `hunk:line`.
    assert_eq!(
        flags,
        [(false, false), (true, false), (true, true), (false, false)]
    );
    assert_eq!(rows[3].id(), "diff-line-0:2");
    assert_eq!(rows[0].id(), "hunk-0");
}

#[test]
fn lines_of_a_commit_file_are_not_selectable() {
    let sel = BTreeSet::new();
    let rows = diff_rows(&[hunk()], opts(DiffMode::Unified, false, &sel), |_| true);
    assert!(rows.iter().all(|r| !matches!(
        r,
        DiffRow::Line {
            selectable: true,
            ..
        }
    )));
    assert!(matches!(rows[0], DiffRow::HunkHead { staged: true, .. }));
}

#[test]
fn paired_lines_carry_word_highlights() {
    let sel = BTreeSet::new();
    let rows = diff_rows(&[hunk()], opts(DiffMode::Unified, true, &sel), |_| false);
    let DiffRow::Line { segs, .. } = &rows[3] else {
        panic!("a line")
    };
    let hl: Vec<&str> = segs
        .iter()
        .filter(|s| s.bg != NO_BG)
        .map(|s| s.t.as_str())
        .collect();
    assert_eq!(hl, ["3"]);
    let DiffRow::Line { segs, .. } = &rows[2] else {
        panic!("a line")
    };
    assert!(segs.iter().any(|s| s.t == "2" && s.bg == "var(--delHl)"));
    let text: String = segs.iter().map(|s| s.t.as_str()).collect();
    assert_eq!(text, "let b = 2;");
}

#[test]
fn split_rows_pair_deletions_with_additions() {
    let sel = BTreeSet::new();
    let rows = diff_rows(&[hunk()], opts(DiffMode::Split, true, &sel), |_| false);
    // Header, context, the changed pair, context.
    assert_eq!(rows.len(), 4);
    let DiffRow::Split {
        left, right, ctx, ..
    } = &rows[2]
    else {
        panic!("a split row")
    };
    assert!(!ctx);
    assert_eq!(
        left.as_ref().map(|c| (c.kind, c.number)),
        Some((LineKind::Del, Some(2)))
    );
    assert_eq!(
        right.as_ref().map(|c| (c.kind, c.number)),
        Some((LineKind::Add, Some(2)))
    );
    assert!(matches!(rows[1], DiffRow::Split { ctx: true, .. }));
    assert_eq!(rows[1].id(), "split-row-0:0");
    assert_eq!(
        rows[2].label(),
        "Old: Deleted line 2: let b = 2;; new: Added line 2: let b = 3;"
    );
}

#[test]
fn an_unpaired_deletion_leaves_the_new_side_empty() {
    let h = Hunk {
        h: "@@".to_owned(),
        lines: vec![line(LineKind::Del, Some(4), None, "gone")],
    };
    let sel = BTreeSet::new();
    let rows = diff_rows(&[h], opts(DiffMode::Split, true, &sel), |_| false);
    let DiffRow::Split { left, right, .. } = &rows[1] else {
        panic!("a split row")
    };
    assert!(left.is_some());
    assert!(right.is_none());
    assert_eq!(rows[1].label(), "Old: Deleted line 4: gone; new: empty");
}

#[test]
fn lines_are_named_by_kind_numbers_and_text() {
    assert_eq!(
        line_label(&line(LineKind::Add, None, Some(7), "x")),
        "Added line 7: x"
    );
    assert_eq!(
        line_label(&line(LineKind::Del, Some(3), None, "y")),
        "Deleted line 3: y"
    );
    assert_eq!(
        line_label(&line(LineKind::Context, Some(5), Some(5), "z")),
        "Unchanged line 5: z"
    );
    assert_eq!(
        line_label(&line(LineKind::Context, Some(5), Some(8), "z")),
        "Unchanged line 5 (now 8): z"
    );
    assert_eq!(
        DiffRow::HunkHead {
            hi: 0,
            header: "@@ -1 +1 @@".to_owned(),
            staged: false
        }
        .label(),
        "Hunk @@ -1 +1 @@"
    );
}

#[test]
fn the_demo_shows_its_sample_diff_and_no_note() {
    let s = initial_state(false);
    let f = s.sel_file.clone().expect("the demo selects a file");
    assert_eq!(hunks_of(&s, &f).as_ref(), diff_for(&f.p, f.s).as_slice());
    assert_eq!(diff_note(&s, 0), None);
    assert_eq!(compare_label(&s, &f), "working copy vs HEAD");
}

#[test]
fn a_commit_file_names_the_commit() {
    let mut s = initial_state(false);
    let id = s.commits[3].id.clone();
    s.sel = Selection::Commit(id.clone());
    let f = SelectedFile {
        src: FileSource::Commit,
        ..wip("src/a.ts", None)
    };
    assert_eq!(compare_label(&s, &f), format!("in {}", short_sha(&id)));
    s.sel = Selection::Wip;
    assert_eq!(compare_label(&s, &f), "");
}

#[test]
fn a_real_repository_shows_the_side_and_the_loaded_diff_or_its_note() {
    let mut s = real_state();
    let f = wip("src/cart.ts", Some(FileArea::Staged));
    assert_eq!(compare_label(&s, &f), "staged · index vs HEAD");
    assert_eq!(
        compare_label(&s, &wip("src/cart.ts", None)),
        "unstaged · working copy vs index"
    );

    s.diff = Some(DiffState {
        key: "k".to_owned(),
        loading: true,
        full: false,
        data: None,
        error: None,
        versions: None,
    });
    assert!(hunks_of(&s, &f).is_empty());
    assert_eq!(diff_note(&s, 0).as_deref(), Some("Loading…"));

    s.diff = Some(DiffState {
        key: "k".to_owned(),
        loading: false,
        full: false,
        data: None,
        error: Some("boom".to_owned()),
        versions: None,
    });
    assert_eq!(diff_note(&s, 0).as_deref(), Some("boom"));

    let data = FileDiff {
        path: f.p.clone(),
        hunks: vec![hunk()],
        binary: false,
        note: None,
        truncated: false,
    };
    s.diff = Some(DiffState {
        key: "k".to_owned(),
        loading: false,
        full: false,
        data: Some(Arc::new(data.clone())),
        error: None,
        versions: None,
    });
    assert_eq!(hunks_of(&s, &f).len(), 1);
    assert_eq!(diff_note(&s, 1), None);
    // Reloading the same file: its diff stays shown, without a `Loading…` note over it.
    if let Some(d) = s.diff.as_mut() {
        d.loading = true;
    }
    assert_eq!(hunks_of(&s, &f).len(), 1);
    assert_eq!(diff_note(&s, 1), None);

    s.diff = Some(DiffState {
        key: "k".to_owned(),
        loading: false,
        full: false,
        data: Some(Arc::new(FileDiff {
            hunks: Vec::new(),
            note: Some("Binary file".to_owned()),
            ..data.clone()
        })),
        error: None,
        versions: None,
    });
    assert_eq!(diff_note(&s, 0).as_deref(), Some("Binary file"));

    s.diff = Some(DiffState {
        key: "k".to_owned(),
        loading: false,
        full: false,
        data: Some(Arc::new(FileDiff {
            hunks: Vec::new(),
            ..data
        })),
        error: None,
        versions: None,
    });
    assert_eq!(diff_note(&s, 0).as_deref(), Some("No changes to show"));
    s.diff = None;
    assert_eq!(diff_note(&s, 0).as_deref(), Some("No changes to show"));
}

#[test]
fn only_a_loaded_cut_diff_of_a_real_repository_offers_the_whole_diff() {
    let mut s = real_state();
    let cut = |loading: bool, full: bool, truncated: bool| DiffState {
        key: "k".to_owned(),
        loading,
        full,
        data: Some(Arc::new(FileDiff {
            path: "a".to_owned(),
            hunks: vec![hunk()],
            binary: false,
            note: truncated.then(|| "Diff truncated".to_owned()),
            truncated,
        })),
        error: None,
        versions: None,
    };
    assert!(!offers_full_diff(&s));
    s.diff = Some(cut(false, false, true));
    assert!(offers_full_diff(&s));
    s.diff = Some(cut(true, false, true));
    assert!(!offers_full_diff(&s));
    s.diff = Some(cut(false, true, true));
    assert!(!offers_full_diff(&s));
    s.diff = Some(cut(false, false, false));
    assert!(!offers_full_diff(&s));
    let mut demo = initial_state(false);
    demo.diff = Some(cut(false, false, true));
    assert!(!offers_full_diff(&demo));
}

#[test]
fn hunk_buttons_follow_the_side_and_the_source() {
    let demo = initial_state(false);
    assert_eq!(
        hunk_buttons(&demo, &wip("a", None), false),
        Some((true, "Stage hunk"))
    );
    assert_eq!(
        hunk_buttons(&demo, &wip("a", None), true),
        Some((true, "Unstage hunk"))
    );
    let commit = SelectedFile {
        src: FileSource::Commit,
        ..wip("a", None)
    };
    assert_eq!(hunk_buttons(&demo, &commit, false), None);
    let real = real_state();
    assert_eq!(
        hunk_buttons(&real, &wip("a", Some(FileArea::Staged)), true),
        Some((false, "Unstage hunk"))
    );
    assert_eq!(
        hunk_buttons(&real, &wip("a", Some(FileArea::Unstaged)), false),
        Some((true, "Stage hunk"))
    );
}

#[test]
fn a_hunk_is_staged_by_the_demo_flags_or_the_real_side() {
    let mut demo = initial_state(false);
    let f = wip("src/x.ts", None);
    assert!(!hunk_is_staged(&demo, &f, 1));
    demo.hunk_staged
        .insert("src/x.ts".to_owned(), [(1, true)].into_iter().collect());
    assert!(hunk_is_staged(&demo, &f, 1));
    assert!(!hunk_is_staged(&demo, &f, 0));
    let real = real_state();
    assert!(hunk_is_staged(&real, &wip("a", Some(FileArea::Staged)), 0));
    assert!(!hunk_is_staged(&real, &wip("a", None), 0));
}

#[test]
fn texts_match_the_prototype() {
    assert_eq!(lines_selected_label(2), "2 lines selected");
    assert_eq!(region_label("src/a.ts"), "Changes in src/a.ts");
    assert_eq!(
        history_toast("src/a.ts"),
        "File history for src/a.ts — 14 commits, follows renames"
    );
    assert_eq!(line_key(1, 4), "1:4");
}

#[test]
fn the_list_measures_its_first_line_and_knows_the_longest() {
    let sel = BTreeSet::new();
    let rows = diff_rows(
        &[hunk(), hunk()],
        opts(DiffMode::Unified, true, &sel),
        |_| false,
    );
    assert_eq!(measure_row(&rows), 1);
    assert_eq!(longest_line(&rows), "let a = 1;".len());
    assert_eq!(measure_row(&[]), 0);
    assert_eq!(longest_line(&[]), 0);
}

#[test]
fn the_cursor_steps_and_stays_inside_the_list() {
    assert_eq!(step_cursor(None, 1, 0), None);
    assert_eq!(step_cursor(None, 1, 5), Some(0));
    assert_eq!(step_cursor(None, -1, 5), Some(4));
    assert_eq!(step_cursor(Some(0), -1, 5), Some(0));
    assert_eq!(step_cursor(Some(3), 1, 5), Some(4));
    assert_eq!(step_cursor(Some(4), 1, 5), Some(4));
    assert_eq!(step_cursor(Some(1), 10, 5), Some(4));
    assert_eq!(step_cursor(Some(9), -1, 5), Some(3));
}

#[test]
fn the_empty_hint_writes_its_keys_as_the_platform_does() {
    let branch = if cfg!(target_os = "macos") {
        "⌘G"
    } else {
        "Ctrl+G"
    };
    assert_eq!(
        empty_hint(),
        format!("J / K commits · H / L lanes · {branch} go to branch")
    );
}
