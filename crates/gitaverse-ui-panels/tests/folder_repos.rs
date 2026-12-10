//! The Repositories section of a folder tab's home (F-195): the rows and their texts, the
//! header in each state of the scan, opening and selecting, the keys of the list, the filter
//! and the scan buttons, the row menu, a long list built a screenful at a time, and the status
//! bar's count.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{Fixture, Panels, click, press, settle, shown, type_text};
use gitaverse_ui_model::architecture::Tone;
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::folder_repos::{
    FolderRepo, FolderRepoKind, FolderRepoRow, FolderRepoSummary, FolderRepos, FolderScan,
    LastCommit, LineGroup, ScanStatus, ServicesLine, ServicesState, SummaryState,
};
use gitaverse_ui_model::test_support::{FakeBridge, bridge_error};
use gitaverse_ui_model::{FolderSummary, TabKind, ThemeKind};
use gitaverse_ui_panels::FolderRepoList;
use gitaverse_ui_theme::theme;
use gitaverse_ui_theme::widgets::TOOLTIP_DELAY;
use gpui::{Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext};

const ART: &str = "/home/ana/art";
const DAY: i64 = 86_400_000;

fn under(rel: &str) -> String {
    format!("{ART}/{rel}")
}

fn repo(rel: &str) -> FolderRepo {
    FolderRepo {
        path: under(rel),
        rel: rel.to_owned(),
        depth: 1,
        ..FolderRepo::default()
    }
}

/// `n` repositories `r000`, `r001`, ... below [`ART`].
fn many(n: usize) -> Vec<FolderRepo> {
    (0..n).map(|i| repo(&format!("r{i:03}"))).collect()
}

/// A bridge on which [`ART`] is a folder without git whose scan finds `repos`.
fn bridge_with(repos: Vec<FolderRepo>) -> Arc<FakeBridge> {
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        b.open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
        b.init.summaries.insert(
            ART.to_owned(),
            Ok(FolderSummary {
                files: 2,
                folders: 14,
                ..FolderSummary::default()
            }),
        );
        b.folder_repos.scans.insert(
            ART.to_owned(),
            Ok(FolderScan {
                root: ART.to_owned(),
                repos,
                ..FolderScan::default()
            }),
        );
    }
    bridge
}

/// A window with [`ART`] open in a folder tab over `bridge`; opening a repository afterwards
/// succeeds (the bridge answers with its snapshot at that path).
fn open_folder(
    cx: &mut TestAppContext,
    bridge: Arc<FakeBridge>,
) -> (Fixture, Entity<Panels>, &mut VisualTestContext) {
    let f = Fixture::new(Some(bridge));
    f.ex.run(f.store.open_repository(ART));
    f.bridge().lock().open_result = None;
    let (view, window) = common::open(cx, &f);
    settle(window, &f);
    (f, view, window)
}

/// A window with [`ART`] open in a folder tab whose scan found `repos`.
fn folder(
    cx: &mut TestAppContext,
    repos: Vec<FolderRepo>,
) -> (Fixture, Entity<Panels>, &mut VisualTestContext) {
    open_folder(cx, bridge_with(repos))
}

/// The Repositories section of the window.
fn section(view: &Entity<Panels>, window: &mut VisualTestContext) -> Entity<FolderRepoList> {
    let home = view.read_with(window, |p, _| p.folder_home());
    home.read_with(window, |h, _| h.repos().clone())
}

/// Moves keyboard focus to the list.
fn focus_list(list: &Entity<FolderRepoList>, window: &mut VisualTestContext) {
    let list = list.clone();
    window.update(|window, cx| {
        let handle = list.read(cx).focus_handle().clone();
        handle.focus(window, cx);
    });
    window.run_until_parked();
}

fn list_focused(list: &Entity<FolderRepoList>, window: &mut VisualTestContext) -> bool {
    let list = list.clone();
    window.update(|window, cx| list.read(cx).focus_handle().is_focused(window))
}

/// The repositories of [`ART`].
fn repos(f: &Fixture) -> FolderRepos {
    f.state().folder_repos.get(ART).cloned().unwrap()
}

/// Puts `r` in place of [`ART`]'s repositories.
fn set_repos(f: &Fixture, window: &mut VisualTestContext, r: FolderRepos) {
    f.store.update(|s| {
        s.folder_repos.insert(ART.to_owned(), r);
        true
    });
    settle(window, f);
}

fn rows_of(repos: Vec<FolderRepo>) -> Vec<FolderRepoRow> {
    repos.into_iter().map(FolderRepoRow::new).collect()
}

fn scan_calls(f: &Fixture) -> Vec<(String, String, u8)> {
    f.bridge().lock().folder_repos.scan_calls.clone()
}

fn right_click(window: &mut VisualTestContext, selector: &str) {
    let b = common::bounds(window, selector).unwrap();
    window.simulate_mouse_down(b.center(), MouseButton::Right, Modifiers::none());
    window.simulate_mouse_up(b.center(), MouseButton::Right, Modifiers::none());
    window.run_until_parked();
}

// ------------------------------------------------------------------ what the rows show

#[gpui::test]
fn the_section_shows_each_repository_with_its_branch_changes_and_last_commit(
    cx: &mut TestAppContext,
) {
    let worktree = FolderRepo {
        kind: FolderRepoKind::LinkedWorktree {
            main: Some("shop/api".to_owned()),
        },
        ..repo("shop/api-hotfix")
    };
    let bare = FolderRepo {
        kind: FolderRepoKind::Bare,
        ..repo("archive/site.git")
    };
    let linked = FolderRepo {
        via_symlink: true,
        ..repo("notes")
    };
    let bridge = bridge_with(vec![
        bare,
        linked,
        repo("shop/api"),
        worktree,
        repo("shop/web"),
    ]);
    {
        let mut b = bridge.lock();
        let summaries = &mut b.folder_repos.summaries;
        summaries.insert(
            under("shop/api"),
            Ok(FolderRepoSummary {
                path: under("shop/api"),
                branch: Some("main".to_owned()),
                changed: 3,
                dirty: true,
                last_commit: Some(LastCommit {
                    oid: "a1b2c3d4e5".to_owned(),
                    summary: "fix login".to_owned(),
                    author: "Ana".to_owned(),
                    time_ms: DEMO_NOW - 2 * DAY,
                }),
                ..FolderRepoSummary::default()
            }),
        );
        summaries.insert(
            under("notes"),
            Ok(FolderRepoSummary {
                path: under("notes"),
                branch: Some("main".to_owned()),
                ahead: Some(2),
                behind: Some(0),
                ..FolderRepoSummary::default()
            }),
        );
        summaries.insert(
            under("shop/api-hotfix"),
            Ok(FolderRepoSummary {
                path: under("shop/api-hotfix"),
                branch: Some("hotfix/1.2".to_owned()),
                ..FolderRepoSummary::default()
            }),
        );
    }
    let (_f, _view, window) = open_folder(cx, bridge);

    assert!(shown(window, "folder-repos"));
    assert!(shown(window, "folder-repos-header:5 found"));
    assert!(shown(window, "folder-repos-list"));
    for rel in [
        "archive/site.git",
        "notes",
        "shop/api",
        "shop/api-hotfix",
        "shop/web",
    ] {
        assert!(shown(window, &format!("folder-repo:{rel}")), "{rel}");
        assert!(shown(window, &format!("folder-repo-check:{rel}")), "{rel}");
    }
    for text in [
        "folder-repo-branch:shop/api:main",
        "folder-repo-state:shop/api:3 changed",
        "folder-repo-last:shop/api:fix login",
        "folder-repo-age:shop/api:2 days ago",
        "folder-repo-branch:shop/web:main",
        "folder-repo-state:shop/web:clean",
        "folder-repo-branch:shop/api-hotfix:hotfix/1.2",
        "folder-repo-chip:shop/api-hotfix:worktree",
        "folder-repo-chip:archive/site.git:bare",
        "folder-repo-chip:notes:link",
        "folder-repo-sync:notes:↑2",
    ] {
        assert!(shown(window, text), "{text}");
    }
    // A bare repository is never read: no branch and no state.
    assert!(!shown(
        window,
        "folder-repo-state:archive/site.git:reading…"
    ));
    // Five rows: no filter; nothing selected: "Open all".
    assert!(!shown(window, "folder-repos-filter"));
    assert!(shown(window, "folder-repos-open:Open all"));
    assert!(shown(window, "icon-button-folder-repos-rescan"));
    // The cards stay above the list.
    assert!(shown(window, "folder-card-init"));
}

#[gpui::test]
fn a_row_says_while_its_summary_loads_and_when_it_cannot_be_read(cx: &mut TestAppContext) {
    let bridge = bridge_with(vec![repo("a"), repo("b")]);
    {
        let mut b = bridge.lock();
        b.folder_repos.hold_summaries = true;
        b.folder_repos
            .summaries
            .insert(under("b"), Err("Permission denied".to_owned()));
    }
    let (f, _view, window) = open_folder(cx, bridge);
    assert!(shown(window, "folder-repo-state:a:reading…"));
    assert!(shown(window, "folder-repo-state:b:reading…"));
    f.bridge().release_summaries(0);
    settle(window, &f);
    assert!(shown(window, "folder-repo-state:a:clean"));
    assert!(shown(window, "folder-repo-state:b:could not be read"));
}

#[gpui::test]
fn a_row_shows_the_open_chip_when_a_tab_shows_its_repository(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("a"), repo("b")]);
    f.store.update(|s| {
        s.tabs.push(gitaverse_ui_model::Tab {
            id: "repo:b".to_owned(),
            name: "b".to_owned(),
            kind: TabKind::Repo,
            path: Some(under("b")),
            repo_id: Some("b".to_owned()),
        });
        true
    });
    settle(window, &f);
    assert!(shown(window, "folder-repo-chip:b:open"));
    assert!(!shown(window, "folder-repo-chip:a:open"));
}

#[gpui::test]
fn a_placeholder_opening_a_repository_shows_the_open_chip_and_an_imagination_one_does_not(
    cx: &mut TestAppContext,
) {
    let (f, _view, window) = folder(cx, vec![repo("a"), repo("b")]);
    let placeholder = |id: &str, path: String| gitaverse_ui_model::Tab {
        id: id.to_owned(),
        name: "placeholder".to_owned(),
        kind: TabKind::Loading,
        path: Some(path),
        repo_id: None,
    };
    f.store.update(|s| {
        // The bulk open's placeholder of b, and an Imagination tab of a being restored.
        s.tabs.push(placeholder("restore:repo:41", under("b")));
        s.tabs
            .push(placeholder("restore:imagination:42", under("a")));
        true
    });
    settle(window, &f);
    assert!(shown(window, "folder-repo-chip:b:open"));
    assert!(!shown(window, "folder-repo-chip:a:open"));
}

// ------------------------------------------------------------------ the columns

/// A read summary on `branch` with `changed` files and a last commit two days old.
fn read(rel: &str, branch: &str, changed: u32, summary: &str) -> FolderRepoSummary {
    FolderRepoSummary {
        path: under(rel),
        branch: Some(branch.to_owned()),
        changed,
        dirty: changed > 0,
        last_commit: Some(LastCommit {
            oid: "a1b2c3d4e5".to_owned(),
            summary: summary.to_owned(),
            author: "Ana".to_owned(),
            time_ms: DEMO_NOW - 2 * DAY,
        }),
        ..FolderRepoSummary::default()
    }
}

/// Rows of different paths, kinds, branches and states, every one read.
fn mixed(cx: &mut TestAppContext) -> (Fixture, Entity<Panels>, &mut VisualTestContext) {
    let rows = [
        ("tool-link", "main", 0, "A linked tool"),
        ("shop/api", "main", 3, "Add the orders endpoint"),
        (
            "shop/api-hotfix",
            "hotfix/1.2",
            0,
            "Add the orders endpoint",
        ),
        (
            "deep/a/b/c/d/e/far",
            "feature/a-much-longer-branch-name",
            12,
            "Far away",
        ),
    ];
    let linked = FolderRepo {
        via_symlink: true,
        ..repo("tool-link")
    };
    let worktree = FolderRepo {
        kind: FolderRepoKind::LinkedWorktree {
            main: Some("shop/api".to_owned()),
        },
        ..repo("shop/api-hotfix")
    };
    let bridge = bridge_with(vec![
        linked,
        repo("shop/api"),
        worktree,
        repo("deep/a/b/c/d/e/far"),
    ]);
    {
        let mut b = bridge.lock();
        for (rel, branch, changed, summary) in rows {
            b.folder_repos
                .summaries
                .insert(under(rel), Ok(read(rel, branch, changed, summary)));
        }
    }
    open_folder(cx, bridge)
}

/// The bounds of the one element whose selector starts with `prefix`.
fn part(window: &mut VisualTestContext, selector: &str) -> Bounds<Pixels> {
    common::bounds(window, selector).unwrap_or_else(|| panic!("no element {selector}"))
}

#[gpui::test]
fn every_row_puts_its_columns_at_the_same_x(cx: &mut TestAppContext) {
    let (_f, _view, window) = mixed(cx);
    let rels = [
        "tool-link",
        "shop/api",
        "shop/api-hotfix",
        "deep/a/b/c/d/e/far",
    ];
    let lefts = |window: &mut VisualTestContext, col: &str| -> Vec<Pixels> {
        rels.iter()
            .map(|rel| part(window, &format!("folder-repo-{col}:{rel}")).left())
            .collect()
    };
    for col in ["path", "chips-col", "branch-col", "state-col"] {
        let xs = lefts(window, col);
        assert!(xs.windows(2).all(|w| w[0] == w[1]), "{col}: {xs:?}");
    }
    // The order: path, chips, branch, state, then the last commit and its age.
    let x = |window: &mut VisualTestContext, sel: &str| part(window, sel).left();
    let path = x(window, "folder-repo-path:shop/api");
    let chips = x(window, "folder-repo-chips-col:shop/api");
    let branch = x(window, "folder-repo-branch-col:shop/api");
    let state = x(window, "folder-repo-state-col:shop/api");
    let last = x(window, "folder-repo-last:shop/api:Add the orders endpoint");
    let age = x(window, "folder-repo-age:shop/api:2 days ago");
    assert!(path < chips && chips < branch && branch < state && state < last && last < age);
    // The last commit starts at the same x on every row and takes what is left; the age is
    // right-aligned in a column of its own.
    let commits = [
        ("tool-link", "A linked tool"),
        ("shop/api", "Add the orders endpoint"),
        ("shop/api-hotfix", "Add the orders endpoint"),
        ("deep/a/b/c/d/e/far", "Far away"),
    ];
    let mut last_bounds = Vec::new();
    let mut age_bounds = Vec::new();
    for (rel, summary) in commits {
        last_bounds.push(part(window, &format!("folder-repo-last:{rel}:{summary}")));
        age_bounds.push(part(window, &format!("folder-repo-age:{rel}:2 days ago")));
    }
    assert!(last_bounds.windows(2).all(|w| w[0].left() == w[1].left()));
    assert!(
        last_bounds
            .windows(2)
            .all(|w| w[0].size.width == w[1].size.width)
    );
    assert!(last_bounds[0].size.width > Pixels::ZERO);
    assert!(age_bounds.windows(2).all(|w| w[0].right() == w[1].right()));
    assert!(last_bounds[0].right() <= age_bounds[0].left());
    // Nothing spills past its row.
    for (rel, _) in commits {
        let row = part(window, &format!("folder-repo:{rel}"));
        let age = part(window, &format!("folder-repo-age:{rel}:2 days ago"));
        assert!(age.right() <= row.right(), "{rel}");
    }
}

#[gpui::test]
fn without_kind_chips_the_column_is_as_wide_as_open_and_always_there(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("a"), repo("bb/c")]);
    let col = part(window, "folder-repo-chips-col:a");
    assert_eq!(col.size.width, gpui::px(48.0));
    let branch = part(window, "folder-repo-branch-col:a").left();
    assert_eq!(part(window, "folder-repo-branch-col:bb/c").left(), branch);
    // The first tab opens: the open chip fits the column, and nothing moves.
    open_tab(&f, window, "a");
    let open = part(window, "folder-repo-chip:a:open");
    assert!(open.left() == col.left() && open.right() <= col.right());
    let after = part(window, "folder-repo-chips-col:a");
    assert_eq!(
        (after.left(), after.size.width),
        (col.left(), col.size.width)
    );
    assert_eq!(part(window, "folder-repo-branch-col:a").left(), branch);
    assert_eq!(part(window, "folder-repo-branch-col:bb/c").left(), branch);
}

#[gpui::test]
fn a_long_list_keeps_its_columns_aligned(cx: &mut TestAppContext) {
    // Sixty rows: virtualised, a screenful built, every built row on the same columns.
    let mut repos = many(60);
    repos[1].via_symlink = true;
    let (_f, view, window) = folder(cx, repos);
    let list = section(&view, window);
    let drawn = list.read_with(window, |l, _| l.rows_drawn());
    assert!((1..=20).contains(&drawn), "{drawn} rows drawn");
    assert!(!shown(window, "folder-repo:r059"));
    let xs: Vec<Pixels> = (0..drawn.min(10))
        .map(|i| part(window, &format!("folder-repo-state-col:r{i:03}")).left())
        .collect();
    assert!(xs.windows(2).all(|w| w[0] == w[1]), "{xs:?}");
}

/// Puts a repository tab on `rel`, so its row shows the `open` chip.
fn open_tab(f: &Fixture, window: &mut VisualTestContext, rel: &str) {
    f.store.update(|s| {
        s.tabs.push(gitaverse_ui_model::Tab {
            id: format!("repo:{rel}"),
            name: rel.to_owned(),
            kind: TabKind::Repo,
            path: Some(under(rel)),
            repo_id: Some(rel.to_owned()),
        });
        true
    });
    settle(window, f);
}

#[gpui::test]
fn an_open_worktree_keeps_both_chips_whole_with_open_first(cx: &mut TestAppContext) {
    let (f, _view, window) = mixed(cx);
    // Not open, the kind's chip starts the column.
    let col = part(window, "folder-repo-chips-col:shop/api-hotfix");
    let whole = part(window, "folder-repo-chip:shop/api-hotfix:worktree");
    assert_eq!(whole.left(), col.left());
    open_tab(&f, window, "shop/api");
    open_tab(&f, window, "shop/api-hotfix");
    // The column did not move or grow.
    let after = part(window, "folder-repo-chips-col:shop/api-hotfix");
    assert_eq!(
        (after.left(), after.size.width),
        (col.left(), col.size.width)
    );
    // `open` first, as wide as the one alone on shop/api; the kind's chip whole after it.
    let alone = part(window, "folder-repo-chip:shop/api:open");
    let open = part(window, "folder-repo-chip:shop/api-hotfix:open");
    let kind = part(window, "folder-repo-chip:shop/api-hotfix:worktree");
    assert_eq!(open.size.width, alone.size.width);
    assert_eq!(open.left(), col.left());
    assert!(open.right() <= kind.left());
    assert_eq!(kind.size.width, whole.size.width);
    assert!(kind.right() <= col.right(), "{kind:?} past {col:?}");
}

#[gpui::test]
fn a_linked_open_row_keeps_both_chips_whole(cx: &mut TestAppContext) {
    let (f, _view, window) = mixed(cx);
    let link_alone = part(window, "folder-repo-chip:tool-link:link");
    open_tab(&f, window, "shop/api");
    open_tab(&f, window, "tool-link");
    let alone = part(window, "folder-repo-chip:shop/api:open");
    let open = part(window, "folder-repo-chip:tool-link:open");
    let link = part(window, "folder-repo-chip:tool-link:link");
    let col = part(window, "folder-repo-chips-col:tool-link");
    assert_eq!(open.size.width, alone.size.width);
    assert_eq!(link.size.width, link_alone.size.width);
    assert!(open.right() <= link.left() && link.right() <= col.right());
}

/// Rows of every kind: a worktree that is also a link, a submodule, a bare repository, a link
/// and two plain repositories, every one read.
fn kinds(cx: &mut TestAppContext) -> (Fixture, Entity<Panels>, &mut VisualTestContext) {
    let repos = vec![
        FolderRepo {
            kind: FolderRepoKind::LinkedWorktree {
                main: Some("shop/api".to_owned()),
            },
            via_symlink: true,
            ..repo("hotfix")
        },
        FolderRepo {
            kind: FolderRepoKind::Submodule,
            ..repo("vendor/lib")
        },
        FolderRepo {
            kind: FolderRepoKind::Bare,
            ..repo("site.git")
        },
        FolderRepo {
            via_symlink: true,
            ..repo("tool-link")
        },
        repo("shop/api"),
        repo("shop/web"),
    ];
    let bridge = bridge_with(repos);
    {
        let mut b = bridge.lock();
        for rel in ["hotfix", "vendor/lib", "tool-link", "shop/api", "shop/web"] {
            b.folder_repos
                .summaries
                .insert(under(rel), Ok(read(rel, "main", 0, "Work")));
        }
    }
    open_folder(cx, bridge)
}

/// The chips of each row, as `(rel, words)`.
const CHIPS: [(&str, &[&str]); 5] = [
    ("hotfix", &["worktree", "link"]),
    ("vendor/lib", &["submodule"]),
    ("site.git", &["bare"]),
    ("tool-link", &["link"]),
    ("shop/api", &[]),
];

#[gpui::test]
fn no_chip_is_ever_cut_and_the_open_chips_line_up(cx: &mut TestAppContext) {
    let (f, _view, window) = kinds(cx);
    let col_of = |window: &mut VisualTestContext, rel: &str| {
        part(window, &format!("folder-repo-chips-col:{rel}"))
    };
    let col = col_of(window, "shop/api");
    let branch = part(window, "folder-repo-branch-col:shop/api").left();
    // Every chip of a row without a tab is whole, one after the other, inside the column.
    let mut natural = std::collections::HashMap::new();
    for (rel, words) in CHIPS {
        let mut x = col.left();
        for word in words {
            let chip = part(window, &format!("folder-repo-chip:{rel}:{word}"));
            assert!(chip.left() >= x, "{rel}:{word}");
            assert!(
                chip.right() <= col_of(window, rel).right(),
                "{rel}:{word} cut"
            );
            x = chip.right();
            natural.insert((rel, *word), chip.size.width);
        }
    }
    // Tabs open on every row that can have one, but the worktree that is also a link.
    for rel in ["vendor/lib", "tool-link", "shop/api"] {
        open_tab(&f, window, rel);
    }
    // The column never moved.
    let after = col_of(window, "shop/api");
    assert_eq!(
        (after.left(), after.size.width),
        (col.left(), col.size.width)
    );
    assert_eq!(
        part(window, "folder-repo-branch-col:shop/api").left(),
        branch
    );
    // `open` first on every open row, at the same x and the same width.
    let opens: Vec<Bounds<Pixels>> = ["vendor/lib", "tool-link", "shop/api"]
        .iter()
        .map(|rel| part(window, &format!("folder-repo-chip:{rel}:open")))
        .collect();
    assert!(opens.iter().all(|b| b.left() == col.left()), "{opens:?}");
    assert!(opens.windows(2).all(|w| w[0].size.width == w[1].size.width));
    // Two chips: both whole, the kind's after `open`.
    for (rel, word) in [("vendor/lib", "submodule"), ("tool-link", "link")] {
        let chip = part(window, &format!("folder-repo-chip:{rel}:{word}"));
        assert_eq!(chip.size.width, natural[&(rel, word)], "{rel}:{word}");
        assert!(chip.right() <= col.right(), "{rel}:{word} cut");
    }
}

#[gpui::test]
fn only_a_row_with_three_chips_lets_its_kind_chip_give_way(cx: &mut TestAppContext) {
    let (f, _view, window) = kinds(cx);
    let whole = part(window, "folder-repo-chip:hotfix:worktree");
    let link_whole = part(window, "folder-repo-chip:hotfix:link");
    open_tab(&f, window, "hotfix");
    let col = part(window, "folder-repo-chips-col:hotfix");
    let open = part(window, "folder-repo-chip:hotfix:open");
    let kind = part(window, "folder-repo-chip:hotfix:worktree");
    let link = part(window, "folder-repo-chip:hotfix:link");
    // `open` and `link` keep their width; the worktree chip takes what is left between them.
    assert_eq!(open.left(), col.left());
    assert_eq!(link.size.width, link_whole.size.width);
    assert!(link.right() <= col.right(), "{link:?} past {col:?}");
    assert!(open.right() <= kind.left() && kind.right() <= link.left());
    assert!(kind.size.width > gpui::px(20.0) && kind.size.width < whole.size.width);
}

#[gpui::test]
fn every_chip_is_a_pill_as_high_as_the_branch(cx: &mut TestAppContext) {
    let (f, _view, window) = kinds(cx);
    open_tab(&f, window, "shop/api");
    let pill = part(window, "folder-repo-branch:shop/api:main").size.height;
    assert_eq!(pill, gpui::px(15.0));
    for sel in [
        "folder-repo-chip:shop/api:open",
        "folder-repo-chip:hotfix:worktree",
        "folder-repo-chip:hotfix:link",
        "folder-repo-chip:vendor/lib:submodule",
        "folder-repo-chip:site.git:bare",
    ] {
        let chip = part(window, sel);
        assert_eq!(chip.size.height, pill, "{sel}");
        // Centred on the row like the branch pill.
        let row = part(
            window,
            &format!("folder-repo:{}", sel.split(':').nth(1).unwrap()),
        );
        assert_eq!(chip.center().y, row.center().y, "{sel}");
    }
}

#[gpui::test]
fn the_rows_are_listed_in_the_order_of_their_paths(cx: &mut TestAppContext) {
    // The scan finds them in another order.
    let (_f, _view, window) = folder(
        cx,
        vec![
            repo("tools/x"),
            repo("shop-x"),
            repo("shop/web"),
            repo("a"),
            repo("shop/api"),
            repo("shop"),
        ],
    );
    let tops: Vec<Pixels> = ["a", "shop", "shop/api", "shop/web", "shop-x", "tools/x"]
        .iter()
        .map(|rel| part(window, &format!("folder-repo:{rel}")).top())
        .collect();
    assert!(tops.windows(2).all(|w| w[0] < w[1]), "{tops:?}");
}

// ------------------------------------------------------------------ the tooltips

fn hover(window: &mut VisualTestContext, selector: &str) {
    let at = part(window, selector).center();
    window.simulate_mouse_move(at, None, Modifiers::none());
    window.run_until_parked();
    window.executor().advance_clock(TOOLTIP_DELAY);
    window.run_until_parked();
}

#[gpui::test]
fn the_last_commit_alone_shows_the_tooltip(cx: &mut TestAppContext) {
    let (_f, _view, window) = mixed(cx);
    hover(window, "folder-repo-last:shop/api:Add the orders endpoint");
    assert!(shown(window, "tooltip"));
    // It opens under the pointer: the next row's check box stays clear.
    let tip = part(window, "tooltip");
    let next_check = part(window, "folder-repo-check:shop/api-hotfix");
    assert!(tip.left() > next_check.right());
    hover(window, "folder-repo-age:shop/api:2 days ago");
    assert!(shown(window, "tooltip"));

    // The check box, the path and the branch of a row have none.
    for sel in [
        "folder-repo-check:shop/api",
        "folder-repo-path:shop/api",
        "folder-repo-branch-col:shop/api",
    ] {
        window.simulate_mouse_move(
            gpui::point(gpui::px(1.0), gpui::px(1.0)),
            None,
            Modifiers::none(),
        );
        window.executor().advance_clock(TOOLTIP_DELAY);
        window.run_until_parked();
        hover(window, sel);
        assert!(!shown(window, "tooltip"), "{sel}");
    }
}

/// Moves the pointer off every row and lets any tooltip close.
fn hover_off(window: &mut VisualTestContext) {
    window.simulate_mouse_move(
        gpui::point(gpui::px(1.0), gpui::px(1.0)),
        None,
        Modifiers::none(),
    );
    window.executor().advance_clock(TOOLTIP_DELAY);
    window.run_until_parked();
}

#[gpui::test]
fn the_chips_say_the_kind_in_full_in_their_tooltip(cx: &mut TestAppContext) {
    let (f, _view, window) = mixed(cx);
    open_tab(&f, window, "shop/api-hotfix");
    hover(window, "folder-repo-chip:shop/api-hotfix:worktree");
    assert!(shown(window, "tooltip"));
    hover_off(window);
    // A row with only `link` has none: the chip is never cut short.
    hover(window, "folder-repo-chip:tool-link:link");
    assert!(!shown(window, "tooltip"));
}

/// A row in the middle of a merge, with many changes, ahead and behind.
fn merging(cx: &mut TestAppContext) -> (Fixture, Entity<Panels>, &mut VisualTestContext) {
    let bridge = bridge_with(vec![repo("shop/api"), repo("notes")]);
    {
        let mut b = bridge.lock();
        let mut s = read("shop/api", "main", 1_234, "Add the orders endpoint");
        s.operation = Some("merge".to_owned());
        s.ahead = Some(12);
        s.behind = Some(3);
        b.folder_repos.summaries.insert(under("shop/api"), Ok(s));
        let mut s = read("notes", "main", 0, "Fix a typo");
        s.ahead = Some(2);
        s.behind = Some(0);
        b.folder_repos.summaries.insert(under("notes"), Ok(s));
    }
    open_folder(cx, bridge)
}

#[gpui::test]
fn a_state_cut_short_keeps_ahead_and_behind_and_says_it_all_in_its_tooltip(
    cx: &mut TestAppContext,
) {
    let (_f, _view, window) = merging(cx);
    let col = part(window, "folder-repo-state-col:shop/api");
    let words = part(
        window,
        "folder-repo-state:shop/api:merge in progress · 1,234 changed",
    );
    let sync = part(window, "folder-repo-sync:shop/api:↑12 ↓3");
    // Ahead and behind stay whole inside the column; the words give way before them.
    assert!(sync.right() <= col.right(), "{sync:?} past {col:?}");
    assert!(words.size.width > Pixels::ZERO && words.right() <= sync.left());
    hover(window, "folder-repo-state-col:shop/api");
    assert!(shown(window, "tooltip"));
    hover_off(window);
    // "clean" is never cut short: no tooltip.
    hover(window, "folder-repo-state-col:notes");
    assert!(!shown(window, "tooltip"));
}

#[gpui::test]
fn no_tooltip_shows_while_the_row_menu_is_open(cx: &mut TestAppContext) {
    let (_f, view, window) = mixed(cx);
    let list = section(&view, window);
    right_click(window, "folder-repo-last:shop/api:Add the orders endpoint");
    assert!(list.read_with(window, |l, _| l.menu_path().is_some()));
    hover(window, "folder-repo-last:shop/api:Add the orders endpoint");
    assert!(!shown(window, "tooltip"));
    // Closed, the tooltip comes back.
    press(window, "escape");
    assert!(list.read_with(window, |l, _| l.menu_path().is_none()));
    window.simulate_mouse_move(
        gpui::point(gpui::px(1.0), gpui::px(1.0)),
        None,
        Modifiers::none(),
    );
    window.run_until_parked();
    hover(window, "folder-repo-last:shop/api:Add the orders endpoint");
    assert!(shown(window, "tooltip"));
}

#[gpui::test]
fn no_tooltip_shows_while_an_overlay_is_open(cx: &mut TestAppContext) {
    let (f, _view, window) = mixed(cx);
    f.store.update(|s| {
        s.palette = true;
        true
    });
    settle(window, &f);
    hover(window, "folder-repo-last:shop/api:Add the orders endpoint");
    assert!(!shown(window, "tooltip"));
}

#[gpui::test]
fn every_state_starts_with_a_dot_so_the_words_line_up(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("a")]);
    let row = |rel: &str, summary: SummaryState| FolderRepoRow {
        summary,
        ..FolderRepoRow::new(repo(rel))
    };
    set_repos(
        &f,
        window,
        FolderRepos {
            status: ScanStatus::Done,
            rows: vec![
                row(
                    "changed",
                    SummaryState::Ready(read("changed", "main", 3, "x")),
                ),
                row("clean", SummaryState::Ready(read("clean", "main", 0, "x"))),
                row(
                    "failed",
                    SummaryState::Failed("Permission denied".to_owned()),
                ),
                row("reading", SummaryState::Loading),
            ],
            ..FolderRepos::default()
        },
    );
    for (rel, state) in [
        ("changed", "3 changed"),
        ("clean", "clean"),
        ("failed", "could not be read"),
        ("reading", "reading…"),
    ] {
        assert!(
            shown(window, &format!("folder-repo-state:{rel}:{state}")),
            "{rel}"
        );
    }
    let rels = ["changed", "clean", "failed", "reading"];
    let dots: Vec<Pixels> = rels
        .iter()
        .map(|rel| part(window, &format!("folder-repo-dot:{rel}")).left())
        .collect();
    let words: Vec<Pixels> = rels
        .iter()
        .map(|rel| part(window, &format!("folder-repo-words:{rel}")).left())
        .collect();
    assert!(dots.windows(2).all(|w| w[0] == w[1]), "{dots:?}");
    assert!(words.windows(2).all(|w| w[0] == w[1]), "{words:?}");
    assert!(dots[0] < words[0]);
}

#[gpui::test]
fn scan_deeper_and_try_again_are_link_buttons_in_the_header_line(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("a"), repo("b")]);
    set_repos(
        &f,
        window,
        FolderRepos {
            status: ScanStatus::Done,
            rows: rows_of(vec![repo("a"), repo("b")]),
            depth_limited: true,
            ..FolderRepos::default()
        },
    );
    let status = part(window, "folder-repos-header:2 found · searched 5 levels");
    let deeper = part(window, "button-folder-repos-deeper");
    let list = part(window, "folder-repos-list");
    // Right after the text, on its line, above the list; nothing under the list.
    assert!(deeper.left() >= status.right());
    assert!(deeper.left() - status.right() <= gpui::px(12.0));
    assert!(deeper.top() < status.center().y && status.center().y < deeper.bottom());
    assert!(deeper.bottom() <= list.top());
    let section = part(window, "folder-repos");
    assert!(section.bottom() - list.bottom() <= gpui::px(2.0));

    set_repos(
        &f,
        window,
        FolderRepos {
            status: ScanStatus::Failed("Permission denied".to_owned()),
            ..FolderRepos::default()
        },
    );
    let status = part(
        window,
        "folder-repos-header:Could not look for repositories: Permission denied",
    );
    let retry = part(window, "button-folder-repos-retry");
    assert!(retry.left() >= status.right());
    assert!(retry.top() < status.center().y && status.center().y < retry.bottom());
}

/// The width of `text` on one line in the header's text size.
fn one_line_width(window: &mut VisualTestContext, text: &str) -> Pixels {
    let text = text.to_owned();
    window.update(|window, _| {
        let run = gpui::TextRun {
            len: text.len(),
            font: gpui::font("Inter"),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(
                text.into(),
                gitaverse_ui_theme::metrics::font::SMALL,
                &[run],
                None,
            )
            .width
    })
}

#[gpui::test]
fn a_crowded_header_wraps_the_status_and_never_cuts_it_short(cx: &mut TestAppContext) {
    // More than 8 rows (the filter shows), depth-limited (Scan deeper), unreadable folders and
    // every row ticked ("Open selected (12)"): the status has the least room it can have.
    let (f, _view, window) = folder(cx, many(12));
    let rows = rows_of(many(12));
    let selected = rows.iter().map(|r| r.repo.path.clone()).collect();
    let crowded = FolderRepos {
        status: ScanStatus::Done,
        rows,
        depth_limited: true,
        unreadable: 3,
        selected,
        ..FolderRepos::default()
    };
    set_repos(&f, window, crowded.clone());
    assert!(shown(window, "folder-repos-filter"));
    assert!(shown(window, "folder-repos-open:Open selected (12)"));
    let text = "12 found · searched 5 levels · 3 folders could not be read";
    let status = part(window, &format!("folder-repos-header:{text}"));
    let deeper = part(window, "button-folder-repos-deeper");
    let list = part(window, "folder-repos-list");
    let full = one_line_width(window, text);
    // It has less room than one line needs, so it takes more lines, enough for all of it.
    assert!(
        status.size.width < full,
        "{status:?} fits {full:?} on one line"
    );
    let lines = (full / status.size.width).ceil();
    assert!(lines >= 2.0);
    // Every line is drawn above the list, and Scan deeper stays right after it, on its line.
    assert!(status.bottom() <= list.top(), "{status:?} over {list:?}");
    assert!(deeper.left() >= status.right());
    assert!(deeper.top() < status.center().y && status.center().y < deeper.bottom());

    // With room enough (no filter, nothing ticked) it is one line, as before.
    set_repos(
        &f,
        window,
        FolderRepos {
            status: ScanStatus::Done,
            rows: rows_of(many(2)),
            depth_limited: true,
            unreadable: 3,
            ..FolderRepos::default()
        },
    );
    let short = "2 found · searched 5 levels · 3 folders could not be read";
    let one = part(window, &format!("folder-repos-header:{short}"));
    assert!(one.size.width >= one_line_width(window, short));
    // The crowded status is as many of those lines high as its text needs.
    assert!(
        status.size.height >= one.size.height * lines,
        "{status:?}: {lines} lines of {one:?}"
    );
}

/// A list of `a`, the bare `b.git` and `c`, with a tab on `c`.
fn tickable(cx: &mut TestAppContext) -> (Fixture, Entity<Panels>, &mut VisualTestContext) {
    let bare = FolderRepo {
        kind: FolderRepoKind::Bare,
        ..repo("b.git")
    };
    let (f, view, window) = folder(cx, vec![repo("a"), bare, repo("c")]);
    open_tab(&f, window, "c");
    f.store.activate_tab(0);
    settle(window, &f);
    assert_eq!(f.state().active_folder(), Some(ART));
    (f, view, window)
}

#[gpui::test]
fn a_bare_or_open_rows_check_box_cannot_be_ticked(cx: &mut TestAppContext) {
    let (f, _view, window) = tickable(cx);
    let toasts = f.toasts().len();
    for rel in ["b.git", "c"] {
        click(window, &format!("folder-repo-check:{rel}"));
        settle(window, &f);
        assert!(repos(&f).selected.is_empty(), "{rel}");
        // The click stops at the check box: the row does not open (nor says it cannot).
        assert_eq!(f.state().active_folder(), Some(ART), "{rel}");
        assert_eq!(f.toasts().len(), toasts, "{rel}");
    }
    assert!(shown(window, "folder-repos-open:Open all"));
    // The one that can be ticked still is.
    click(window, "folder-repo-check:a");
    assert!(shown(window, "folder-repos-open:Open selected (1)"));
}

#[gpui::test]
fn space_and_select_all_leave_out_the_rows_that_cannot_be_ticked(cx: &mut TestAppContext) {
    let (f, view, window) = tickable(cx);
    let list = section(&view, window);
    focus_list(&list, window);
    for rel in ["a", "b.git", "c"] {
        press(window, "down");
        assert_eq!(repos(&f).cursor, Some(under(rel)));
        press(window, "space");
    }
    let selected: Vec<String> = repos(&f).selected.into_iter().collect();
    assert_eq!(selected, vec![under("a")]);
    press(window, "escape");
    press(window, "secondary-a");
    let selected: Vec<String> = repos(&f).selected.into_iter().collect();
    assert_eq!(selected, vec![under("a")]);
    // The count is what opens.
    assert!(shown(window, "folder-repos-open:Open selected (1)"));
    click(window, "button-folder-repos-open");
    settle(window, &f);
    let opened = f.bridge().lock().opened.clone();
    assert!(opened.contains(&under("a")));
    assert!(!opened.contains(&under("b.git")));
}

// ------------------------------------------------------------------ the header

#[gpui::test]
fn the_header_says_each_state_of_the_scan(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("a"), repo("b")]);

    // Running: the count of folders read and Stop.
    set_repos(
        &f,
        window,
        FolderRepos {
            status: ScanStatus::Scanning { directories: 340 },
            rows: rows_of(vec![repo("a"), repo("b")]),
            ..FolderRepos::default()
        },
    );
    assert!(shown(
        window,
        "folder-repos-header:Looking for repositories… 340 folders read"
    ));
    click(window, "button-folder-repos-stop");
    assert_eq!(repos(&f).status, ScanStatus::Stopped);
    assert!(shown(window, "folder-repos-header:2 found · scan stopped"));
    assert!(!shown(window, "button-folder-repos-stop"));

    // Cut by its depth: Scan deeper scans again, one step deeper.
    set_repos(
        &f,
        window,
        FolderRepos {
            status: ScanStatus::Done,
            rows: rows_of(vec![repo("a"), repo("b")]),
            depth_limited: true,
            unreadable: 3,
            ..FolderRepos::default()
        },
    );
    assert!(shown(
        window,
        "folder-repos-header:2 found · searched 5 levels · 3 folders could not be read"
    ));
    let before = scan_calls(&f).len();
    click(window, "button-folder-repos-deeper");
    settle(window, &f);
    let calls = scan_calls(&f);
    assert_eq!(calls.len(), before + 1);
    assert_eq!(calls.last().map(|c| (c.0.as_str(), c.2)), Some((ART, 1)));

    // Failed: the reason as an alert, and Try again.
    set_repos(
        &f,
        window,
        FolderRepos {
            status: ScanStatus::Failed("Permission denied".to_owned()),
            ..FolderRepos::default()
        },
    );
    assert!(shown(
        window,
        "folder-repos-header:Could not look for repositories: Permission denied"
    ));
    assert!(!shown(window, "folder-repos-list"));
    let before = scan_calls(&f).len();
    click(window, "button-folder-repos-retry");
    settle(window, &f);
    assert_eq!(scan_calls(&f).len(), before + 1);
}

#[gpui::test]
fn a_folder_without_repositories_shows_one_muted_line(cx: &mut TestAppContext) {
    let (_f, _view, window) = folder(cx, Vec::new());
    assert!(shown(
        window,
        "folder-repos-header:No repositories in this folder"
    ));
    assert!(!shown(window, "folder-repos-list"));
    assert!(!shown(window, "folder-repos-open:Open all"));
    assert!(!shown(window, "button-folder-repos-deeper"));
}

#[gpui::test]
fn the_home_folder_waits_until_asked_to_scan(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("a")]);
    set_repos(&f, window, FolderRepos::new(true));
    assert!(shown(
        window,
        "folder-repos-header:Gitaverse does not search your whole home folder by itself."
    ));
    assert!(!shown(window, "folder-repos-list"));
    assert!(!shown(window, "icon-button-folder-repos-rescan"));
    let before = scan_calls(&f).len();
    click(window, "button-folder-repos-scan");
    settle(window, &f);
    assert_eq!(scan_calls(&f).len(), before + 1);
    assert!(shown(window, "folder-repo:a"));
}

#[gpui::test]
fn scan_again_scans_the_folder_again(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("a")]);
    let before = scan_calls(&f).len();
    click(window, "icon-button-folder-repos-rescan");
    settle(window, &f);
    assert_eq!(scan_calls(&f).len(), before + 1);
}

// ------------------------------------------------------------------ opening and selecting

#[gpui::test]
fn a_click_on_a_row_opens_its_repository(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("shop/api"), repo("shop/web")]);
    click(window, "folder-repo:shop/web");
    settle(window, &f);
    assert!(f.bridge().lock().opened.contains(&under("shop/web")));
    assert_eq!(
        f.state().active_tab().and_then(|t| t.path.clone()),
        Some(under("shop/web"))
    );
}

#[gpui::test]
fn the_check_box_and_space_select_and_the_open_button_follows(cx: &mut TestAppContext) {
    let (f, view, window) = folder(cx, vec![repo("a"), repo("b"), repo("c")]);
    let list = section(&view, window);
    assert!(shown(window, "folder-repos-open:Open all"));

    click(window, "folder-repo-check:b");
    assert!(repos(&f).selected.contains(&under("b")));
    assert!(shown(window, "folder-repos-open:Open selected (1)"));
    // The check box does not open the repository.
    settle(window, &f);
    assert!(!f.bridge().lock().opened.contains(&under("b")));

    focus_list(&list, window);
    press(window, "down");
    press(window, "space");
    assert!(repos(&f).selected.contains(&under("a")));
    assert!(shown(window, "folder-repos-open:Open selected (2)"));
    click(window, "folder-repo-check:b");
    assert!(shown(window, "folder-repos-open:Open selected (1)"));

    click(window, "button-folder-repos-open");
    settle(window, &f);
    let opened = f.bridge().lock().opened.clone();
    assert!(opened.contains(&under("a")));
    assert!(!opened.contains(&under("b")));
    // The folder tab stays in front.
    assert_eq!(f.state().active_folder(), Some(ART));
    // The row opened is unticked and the button reads "Open all" again.
    assert!(repos(&f).selected.is_empty());
    assert!(shown(window, "folder-repos-open:Open all"));
    assert!(shown(window, "folder-repo-chip:a:open"));
}

#[gpui::test]
fn a_row_that_failed_to_open_stays_ticked(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("a"), repo("b"), repo("c")]);
    {
        let mut b = f.bridge().lock();
        for rel in ["a", "c"] {
            let snap = gitaverse_ui_model::RepoSnapshot {
                path: under(rel),
                repo_id: format!("rid-{rel}"),
                name: rel.to_owned(),
                ..gitaverse_ui_model::test_support::snapshot()
            };
            b.open_by_path.insert(under(rel), Ok(snap));
        }
        b.open_by_path
            .insert(under("b"), Err(bridge_error("Io", "Permission denied")));
    }
    for rel in ["a", "b", "c"] {
        click(window, &format!("folder-repo-check:{rel}"));
    }
    assert!(shown(window, "folder-repos-open:Open selected (3)"));
    click(window, "button-folder-repos-open");
    settle(window, &f);
    let selected: Vec<String> = repos(&f).selected.into_iter().collect();
    assert_eq!(selected, vec![under("b")]);
    assert!(shown(window, "folder-repos-open:Open selected (1)"));
}

#[gpui::test]
fn opening_more_than_eight_asks_first(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, many(9));
    assert!(shown(window, "folder-repos-open:Open all"));
    click(window, "button-folder-repos-open");
    let confirm = f.state().confirm.clone().expect("a confirmation");
    assert_eq!(confirm.title, "Open 9 repositories in tabs?");
    assert_eq!(confirm.label, "Open");
    assert!(f.bridge().lock().opened.iter().all(|p| p == ART));
}

// ------------------------------------------------------------------ the keys

#[gpui::test]
fn the_keys_move_the_cursor_open_and_select(cx: &mut TestAppContext) {
    let (f, view, window) = folder(cx, many(5));
    let list = section(&view, window);
    focus_list(&list, window);
    let cursor = |f: &Fixture| repos(f).cursor;

    press(window, "down");
    assert_eq!(cursor(&f), Some(under("r000")));
    press(window, "down");
    assert_eq!(cursor(&f), Some(under("r001")));
    press(window, "up");
    assert_eq!(cursor(&f), Some(under("r000")));
    press(window, "end");
    assert_eq!(cursor(&f), Some(under("r004")));
    assert!(shown(window, "folder-repo:r004"));
    press(window, "home");
    assert_eq!(cursor(&f), Some(under("r000")));
    press(window, "pagedown");
    assert_eq!(cursor(&f), Some(under("r004")));
    press(window, "pageup");
    assert_eq!(cursor(&f), Some(under("r000")));

    press(window, "space");
    assert_eq!(repos(&f).selected.len(), 1);
    press(window, "secondary-a");
    assert_eq!(repos(&f).selected.len(), 5);
    assert!(shown(window, "folder-repos-open:Open selected (5)"));
    press(window, "escape");
    assert!(repos(&f).selected.is_empty());
    assert!(list_focused(&list, window));

    press(window, "down");
    press(window, "enter");
    assert!(list_focused(&list, window));
    settle(window, &f);
    assert!(f.bridge().lock().opened.contains(&under("r001")));
}

#[gpui::test]
fn the_cursor_row_is_scrolled_into_view(cx: &mut TestAppContext) {
    // Forty rows are all built (no virtualisation); the list shows fourteen and scrolls.
    let (f, view, window) = folder(cx, many(40));
    let list = section(&view, window);
    let inside = |window: &mut VisualTestContext, rel: &str| {
        let frame = common::bounds(window, "folder-repos-list").unwrap();
        let row = common::bounds(window, &format!("folder-repo:{rel}")).unwrap();
        row.top() >= frame.top() && row.bottom() <= frame.bottom()
    };
    assert!(inside(window, "r000"));
    assert!(!inside(window, "r039"));
    focus_list(&list, window);
    press(window, "end");
    assert_eq!(repos(&f).cursor, Some(under("r039")));
    assert!(inside(window, "r039"));
    assert!(!inside(window, "r000"));
    press(window, "home");
    assert!(inside(window, "r000"));
}

// ------------------------------------------------------------------ the filter

#[gpui::test]
fn the_filter_narrows_the_rows(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, many(10));
    assert!(shown(window, "folder-repos-filter"));
    click(window, "folder-repos-filter");
    type_text(window, "r005");
    assert_eq!(repos(&f).filter, "r005");
    assert!(shown(window, "folder-repo:r005"));
    assert!(!shown(window, "folder-repo:r004"));
    // The open button opens what the filter shows.
    assert!(shown(window, "folder-repos-open:Open all"));
    // A filter set elsewhere shows in the field and in the rows.
    f.store.set_folder_repo_filter("");
    settle(window, &f);
    assert!(shown(window, "folder-repo:r004"));
}

// ------------------------------------------------------------------ the row menu

#[gpui::test]
fn the_row_menu_opens_on_a_right_click_and_runs_its_entries(cx: &mut TestAppContext) {
    let (f, view, window) = folder(cx, vec![repo("shop/api"), repo("shop/web")]);
    let list = section(&view, window);

    right_click(window, "folder-repo:shop/api");
    assert_eq!(
        list.read_with(window, |l, _| l.menu_path().map(str::to_owned)),
        Some(under("shop/api"))
    );
    for item in [
        "menu-item-folder-repo-menu-open",
        "menu-item-folder-repo-menu-architecture",
        "menu-item-folder-repo-menu-terminal",
        "menu-item-folder-repo-menu-reveal",
        "menu-item-folder-repo-menu-copy",
    ] {
        assert!(shown(window, item), "{item}");
    }
    click(window, "menu-item-folder-repo-menu-copy");
    settle(window, &f);
    assert!(
        f.toasts()
            .contains(&format!("Copied {}", under("shop/api")))
    );
    assert!(!shown(window, "menu-item-folder-repo-menu-copy"));

    right_click(window, "folder-repo:shop/web");
    click(window, "menu-item-folder-repo-menu-terminal");
    settle(window, &f);
    assert!(f.bridge().lock().terminals.contains(&under("shop/web")));
}

#[gpui::test]
fn the_row_menu_opens_from_its_button_and_the_keyboard(cx: &mut TestAppContext) {
    let (f, view, window) = folder(cx, vec![repo("a"), repo("b")]);
    let list = section(&view, window);

    // The button shows on hover.
    let row = common::bounds(window, "folder-repo:b").unwrap();
    window.simulate_mouse_move(row.center(), None, Modifiers::none());
    window.run_until_parked();
    click(window, "folder-repo-more:b");
    assert_eq!(
        list.read_with(window, |l, _| l.menu_path().map(str::to_owned)),
        Some(under("b"))
    );
    press(window, "escape");
    assert!(list.read_with(window, |l, _| l.menu_path().is_none()));
    assert!(list_focused(&list, window));

    // Shift+F10 on the cursor row; End and Enter run "Copy path".
    press(window, "down");
    press(window, "shift-f10");
    assert_eq!(
        list.read_with(window, |l, _| l.menu_path().map(str::to_owned)),
        Some(under("a"))
    );
    press(window, "end");
    press(window, "enter");
    settle(window, &f);
    assert!(f.toasts().contains(&format!("Copied {}", under("a"))));
    assert!(list_focused(&list, window));
}

#[gpui::test]
fn a_bare_repository_has_no_open_entry(cx: &mut TestAppContext) {
    let bare = FolderRepo {
        kind: FolderRepoKind::Bare,
        ..repo("site.git")
    };
    let (_f, _view, window) = folder(cx, vec![bare]);
    right_click(window, "folder-repo:site.git");
    assert!(!shown(window, "menu-item-folder-repo-menu-open"));
    assert!(shown(window, "menu-item-folder-repo-menu-copy"));
}

// ------------------------------------------------------------------ the services line

fn group(tone: Tone, text: &str) -> LineGroup {
    LineGroup {
        tone,
        text: text.to_owned(),
    }
}

/// A services line of three groups, from the saved model, with a drift when `drift`.
fn line(drift: bool) -> ServicesLine {
    ServicesLine {
        groups: vec![
            group(Tone::Service, "2 services"),
            group(Tone::Database, "PostgreSQL, Redis"),
            group(Tone::External, "Stripe, SendGrid"),
        ],
        source: "saved model".to_owned(),
        drift: drift.then(|| "1 new, 1 gone since saved".to_owned()),
        spoken: "2 services, from the saved model".to_owned(),
    }
}

const LINE_TEXT: &str = "2 services · PostgreSQL, Redis · Stripe, SendGrid · saved model";

/// `shop/api` with `services`, beside `shop/web` and `notes` which have none.
fn with_line<'a>(
    cx: &'a mut TestAppContext,
    services: &ServicesState,
) -> (Fixture, Entity<Panels>, &'a mut VisualTestContext) {
    let (f, view, window) = folder(cx, vec![repo("notes"), repo("shop/api"), repo("shop/web")]);
    let mut r = repos(&f);
    for row in &mut r.rows {
        if row.repo.rel == "shop/api" {
            row.services = services.clone();
        }
    }
    set_repos(&f, window, r);
    (f, view, window)
}

#[gpui::test]
fn a_ready_line_shows_its_words_and_one_square_per_group_in_its_tone(cx: &mut TestAppContext) {
    let (_f, _view, window) = with_line(cx, &ServicesState::Ready(line(false)));
    assert!(shown(
        window,
        &format!("folder-repo-services:shop/api:{LINE_TEXT}")
    ));
    for tone in [Tone::Service, Tone::Database, Tone::External] {
        let square = part(
            window,
            &format!("folder-repo-services-square:shop/api:{}", tone.name()),
        );
        assert_eq!(f32::from(square.size.width), 8.0, "{tone:?}");
        assert_eq!(f32::from(square.size.height), 8.0, "{tone:?}");
    }
    // No square for a kind the line does not name, and no drift without one.
    assert!(!shown(window, "folder-repo-services-square:shop/api:cache"));
    let api = part(window, "folder-repo:shop/api");
    let line_box = part(
        window,
        &format!("folder-repo-services:shop/api:{LINE_TEXT}"),
    );
    assert!(f32::from(line_box.origin.y) >= f32::from(api.origin.y) + 25.5);
    assert!(line_box.bottom() <= api.bottom());
}

#[gpui::test]
fn a_line_with_a_drift_shows_the_indicator_and_its_words(cx: &mut TestAppContext) {
    let (_f, _view, window) = with_line(cx, &ServicesState::Ready(line(true)));
    let drift = "folder-repo-services-drift:shop/api:1 new, 1 gone since saved";
    assert!(shown(window, drift));
    let words = part(window, drift);
    let line_box = part(
        window,
        &format!("folder-repo-services:shop/api:{LINE_TEXT}"),
    );
    // It ends the line.
    assert!(f32::from(words.right()) <= f32::from(line_box.right()) + 0.5);
    assert!(words.origin.x > line_box.origin.x);
}

#[gpui::test]
fn a_row_without_a_line_shows_none_and_the_line_does_not_stretch_other_rows(
    cx: &mut TestAppContext,
) {
    for state in [
        ServicesState::Unknown,
        ServicesState::Loading,
        ServicesState::Nothing,
    ] {
        let (_f, _view, window) = with_line(cx, &state);
        assert!(!shown(
            window,
            &format!("folder-repo-services:shop/api:{LINE_TEXT}")
        ));
        assert!(!shown(
            window,
            "folder-repo-services-square:shop/api:service"
        ));
        assert_eq!(
            f32::from(part(window, "folder-repo:shop/api").size.height),
            28.0
        );
    }
    let (_f, _view, window) = with_line(cx, &ServicesState::Ready(line(false)));
    assert_eq!(
        f32::from(part(window, "folder-repo:shop/api").size.height),
        42.0
    );
    assert_eq!(
        f32::from(part(window, "folder-repo:shop/web").size.height),
        28.0
    );
    assert_eq!(
        f32::from(part(window, "folder-repo:notes").size.height),
        28.0
    );
}

#[gpui::test]
fn the_columns_stay_aligned_with_and_without_a_line(cx: &mut TestAppContext) {
    let (_f, _view, window) = with_line(cx, &ServicesState::Ready(line(true)));
    let a = part(window, "folder-repo-path:shop/api").origin.x;
    let b = part(window, "folder-repo-path:shop/web").origin.x;
    assert_eq!(a, b);
}

#[gpui::test]
fn the_menu_has_architecture_and_it_opens_the_repository_on_it(cx: &mut TestAppContext) {
    let (f, _view, window) = folder(cx, vec![repo("shop/api"), repo("shop/web")]);
    right_click(window, "folder-repo:shop/web");
    assert!(shown(window, "menu-item-folder-repo-menu-architecture"));
    click(window, "menu-item-folder-repo-menu-architecture");
    settle(window, &f);
    assert!(f.bridge().lock().opened.contains(&under("shop/web")));
    let s = f.state();
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.path.as_deref(), Some(under("shop/web").as_str()));
    assert!(s.architecture_shown());
}

#[gpui::test]
fn a_bare_repository_has_no_architecture_entry(cx: &mut TestAppContext) {
    let bare = FolderRepo {
        kind: FolderRepoKind::Bare,
        ..repo("site.git")
    };
    let (_f, _view, window) = folder(cx, vec![bare]);
    right_click(window, "folder-repo:site.git");
    assert!(!shown(window, "menu-item-folder-repo-menu-architecture"));
}

#[gpui::test]
fn a_long_list_with_lines_still_builds_only_the_visible_rows(cx: &mut TestAppContext) {
    let (f, view, window) = folder(cx, many(600));
    let mut r = repos(&f);
    for row in &mut r.rows {
        row.services = ServicesState::Ready(line(true));
    }
    set_repos(&f, window, r);
    let list = section(&view, window);
    assert!(shown(window, "folder-repo:r000"));
    assert!(!shown(window, "folder-repo:r599"));
    let drawn = list.read_with(window, |l, _| l.rows_drawn());
    assert!((1..=20).contains(&drawn), "{drawn} rows drawn");
    // Rows with a line are taller, so fewer fit in the same list.
    assert!(drawn <= 11, "{drawn} rows drawn");
    focus_list(&list, window);
    press(window, "end");
    assert!(shown(window, "folder-repo:r599"));
    let drawn = list.read_with(window, |l, _| l.rows_drawn());
    assert!((1..=20).contains(&drawn), "{drawn} rows drawn");
}

#[gpui::test]
fn the_squares_show_in_every_theme_with_the_colours_of_that_theme(cx: &mut TestAppContext) {
    let (f, _view, window) = with_line(cx, &ServicesState::Ready(line(false)));
    let tones = [Tone::Service, Tone::Database, Tone::External];
    let mut colours = Vec::new();
    for kind in [ThemeKind::Dark, ThemeKind::Light, ThemeKind::HighContrast] {
        f.store.update(|s| {
            s.theme = kind;
            true
        });
        settle(window, &f);
        assert_eq!(window.update(|_, cx| theme(cx).kind), kind);
        let t = window.update(|_, cx| *theme(cx));
        colours.push(tones.map(|tone| t.arch_color(tone)));
        for tone in tones {
            assert!(
                shown(
                    window,
                    &format!("folder-repo-services-square:shop/api:{}", tone.name())
                ),
                "{kind:?} {tone:?}"
            );
        }
    }
    // The view paints `Theme::arch_color` of the theme in force, and each theme has its own.
    assert_ne!(colours[0], colours[1]);
    assert_ne!(colours[1], colours[2]);
    assert_ne!(colours[0], colours[2]);
}

// ------------------------------------------------------------------ a long list

#[gpui::test]
fn six_hundred_rows_build_only_a_screenful(cx: &mut TestAppContext) {
    let (f, view, window) = folder(cx, many(600));
    let list = section(&view, window);
    assert!(shown(window, "folder-repos-header:600 found"));
    assert!(shown(window, "folder-repo:r000"));
    assert!(!shown(window, "folder-repo:r599"));
    let drawn = list.read_with(window, |l, _| l.rows_drawn());
    assert!((1..=20).contains(&drawn), "{drawn} rows drawn");

    // The keyboard reaches the last row, which is then drawn and read.
    focus_list(&list, window);
    press(window, "end");
    assert_eq!(repos(&f).cursor, Some(under("r599")));
    assert!(shown(window, "folder-repo:r599"));
    let drawn = list.read_with(window, |l, _| l.rows_drawn());
    assert!((1..=20).contains(&drawn), "{drawn} rows drawn");
    settle(window, &f);
    let asked = f.bridge().lock().folder_repos.summary_calls.clone();
    assert!(asked.iter().flatten().any(|p| *p == under("r599")));
    assert!(shown(window, "folder-repo-state:r599:clean"));
}

#[gpui::test]
fn hovering_rows_rebuilds_no_row_list(cx: &mut TestAppContext) {
    let (f, view, window) = folder(cx, many(600));
    let list = section(&view, window);
    let a = common::bounds(window, "folder-repo:r001").unwrap().center();
    let b = common::bounds(window, "folder-repo:r002").unwrap().center();
    let built = list.read_with(window, |l, _| l.frames_built());
    for i in 0..100 {
        window.simulate_mouse_move(if i % 2 == 0 { a } else { b }, None, Modifiers::none());
        window.run_until_parked();
    }
    assert_eq!(list.read_with(window, |l, _| l.frames_built()), built);
    // Moving the cursor and selecting do not either.
    focus_list(&list, window);
    press(window, "down");
    press(window, "space");
    settle(window, &f);
    assert_eq!(list.read_with(window, |l, _| l.frames_built()), built);
}

// ------------------------------------------------------------------ the status bar

#[gpui::test]
fn the_status_bar_counts_the_repositories_found(cx: &mut TestAppContext) {
    let (_f, _view, window) = folder(cx, vec![repo("a"), repo("b")]);
    assert!(shown(window, "status-no-git"));
    assert!(shown(window, "status-repo-count"));
}

#[gpui::test]
fn the_status_bar_has_no_count_without_repositories(cx: &mut TestAppContext) {
    let (_f, _view, window) = folder(cx, Vec::new());
    assert!(shown(window, "status-no-git"));
    assert!(!shown(window, "status-repo-count"));
}
