//! The texts of a folder home's repositories (ui-spec §1), pinned: the header line in every
//! state, a row and its accessible name, the list's name, the open button, the status bar, the
//! keyboard cursor and the bulk open's closing toast.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use super::*;

const NOW: i64 = 1_790_000_000_000;
const DAY: i64 = 86_400_000;

fn repo(rel: &str) -> FolderRepo {
    FolderRepo {
        path: format!("/home/ana/code/{rel}"),
        rel: rel.to_owned(),
        kind: FolderRepoKind::Repository,
        via_symlink: false,
        depth: u32::try_from(rel.matches('/').count() + 1).unwrap(),
    }
}

fn summary(branch: &str, changed: u32) -> FolderRepoSummary {
    FolderRepoSummary {
        path: String::new(),
        head: RepoHead::Branch,
        branch: Some(branch.to_owned()),
        changed,
        dirty: changed > 0,
        last_commit: Some(LastCommit {
            oid: "a1b2c3d4e5f6a7b8c9d0a1b2c3d4e5f6a7b8c9d0".to_owned(),
            summary: "fix login".to_owned(),
            author: "Ana Lima".to_owned(),
            time_ms: NOW - 2 * DAY,
        }),
        ..FolderRepoSummary::default()
    }
}

fn ready(rel: &str, s: FolderRepoSummary) -> FolderRepoRow {
    FolderRepoRow {
        repo: repo(rel),
        summary: SummaryState::Ready(s),
    }
}

fn listed(rows: Vec<FolderRepoRow>) -> FolderRepos {
    FolderRepos {
        status: ScanStatus::Done,
        rows,
        ..FolderRepos::default()
    }
}

fn twelve() -> FolderRepos {
    listed(
        (0..12)
            .map(|i| FolderRepoRow::new(repo(&format!("r{i:02}"))))
            .collect(),
    )
}

fn header(r: &FolderRepos) -> String {
    header_text(r, "/home/ana/code").text
}

#[test]
fn the_budgets_grow_with_each_scan_deeper_up_to_their_limits() {
    assert_eq!(scan_depth(0), 5);
    assert_eq!(scan_depth(1), 8);
    assert_eq!(scan_depth(9), 32);
    assert_eq!(scan_depth(200), 32);
    assert_eq!(scan_directories(0), 20_000);
    assert_eq!(scan_directories(1), 100_000);
    assert_eq!(scan_directories(2), 200_000);
    assert_eq!(scan_directories(255), 200_000);
}

#[test]
fn the_filter_matches_the_path_and_the_branch_ignoring_case() {
    let mut r = listed(vec![
        ready("shop/api", summary("main", 0)),
        ready("shop/web", summary("feat/Cart", 0)),
        FolderRepoRow::new(repo("tools/scripts")),
    ]);
    assert_eq!(visible_rows(&r), vec![0, 1, 2]);
    r.filter = "SHOP".to_owned();
    assert_eq!(visible_rows(&r), vec![0, 1]);
    r.filter = " cart ".to_owned();
    assert_eq!(visible_rows(&r), vec![1]);
    r.filter = "scripts".to_owned();
    assert_eq!(visible_rows(&r), vec![2]);
    r.filter = "nothing".to_owned();
    assert!(visible_rows(&r).is_empty());
}

#[test]
fn the_header_says_where_the_scan_stands() {
    let mut r = twelve();
    r.status = ScanStatus::Scanning { directories: 340 };
    let h = header_text(&r, "/home/ana/code");
    assert_eq!(h.text, "Looking for repositories… 340 folders read");
    assert!(h.scanning && !h.alert && !h.scan_deeper && !h.try_again && !h.ask);
    r.status = ScanStatus::Scanning {
        directories: 12_500,
    };
    assert_eq!(header(&r), "Looking for repositories… 12,500 folders read");
    r.status = ScanStatus::Scanning { directories: 1 };
    assert_eq!(header(&r), "Looking for repositories… 1 folder read");
    r.status = ScanStatus::Scanning { directories: 0 };
    assert_eq!(header(&r), "Looking for repositories…");

    r.status = ScanStatus::Done;
    let h = header_text(&r, "/home/ana/code");
    assert_eq!(h.text, "12 found");
    assert!(!h.scanning && !h.scan_deeper);

    r.status = ScanStatus::Stopped;
    assert_eq!(header(&r), "12 found · scan stopped");

    let mut none = listed(Vec::new());
    assert_eq!(header(&none), "No repositories in this folder");
    assert_eq!(header(&none), NONE_FOUND);
    none.status = ScanStatus::Stopped;
    assert_eq!(header(&none), "No repositories found · scan stopped");
}

#[test]
fn the_header_says_why_a_scan_stopped_early() {
    let mut r = twelve();
    r.cut = Some(ScanCut::Directories);
    let h = header_text(&r, "/home/ana/code");
    assert_eq!(h.text, "12 found · scan stopped after 20,000 folders");
    assert!(h.scan_deeper);
    // At the largest budget, Scan deeper reads no more folders: it is not offered.
    r.deeper = 2;
    let h = header_text(&r, "/home/ana/code");
    assert_eq!(h.text, "12 found · scan stopped after 200,000 folders");
    assert!(!h.scan_deeper);

    r.deeper = 0;
    r.cut = None;
    r.depth_limited = true;
    let h = header_text(&r, "/home/ana/code");
    assert_eq!(h.text, "12 found · searched 5 levels");
    assert!(h.scan_deeper);
    r.deeper = 1;
    assert_eq!(header(&r), "12 found · searched 8 levels");
    r.deeper = 9;
    let h = header_text(&r, "/home/ana/code");
    assert_eq!(h.text, "12 found · searched 32 levels");
    assert!(!h.scan_deeper);

    let mut full = listed(
        (0..500)
            .map(|i| FolderRepoRow::new(repo(&format!("r{i:03}"))))
            .collect(),
    );
    full.cut = Some(ScanCut::Repos);
    let h = header_text(&full, "/home/ana/code");
    assert_eq!(h.text, "500 found · the list stops at 500");
    assert!(!h.scan_deeper);

    let mut none = listed(Vec::new());
    none.depth_limited = true;
    assert_eq!(header(&none), "No repositories found · searched 5 levels");
}

#[test]
fn unreadable_folders_are_appended() {
    let mut r = twelve();
    r.unreadable = 3;
    assert_eq!(header(&r), "12 found · 3 folders could not be read");
    r.depth_limited = true;
    assert_eq!(
        header(&r),
        "12 found · searched 5 levels · 3 folders could not be read"
    );
    r.unreadable = 1;
    r.depth_limited = false;
    r.status = ScanStatus::Stopped;
    assert_eq!(
        header(&r),
        "12 found · scan stopped · 1 folder could not be read"
    );
}

#[test]
fn a_failed_scan_is_an_alert_with_try_again() {
    let mut r = twelve();
    r.status = ScanStatus::Failed("Permission denied".to_owned());
    let h = header_text(&r, "/home/ana/code");
    assert_eq!(h.text, "Could not look for repositories: Permission denied");
    assert!(h.alert && h.try_again && !h.scanning);
}

#[test]
fn the_home_folder_and_a_disk_root_wait_to_be_asked() {
    let r = FolderRepos::new(true);
    assert_eq!(r.status, ScanStatus::Ask);
    let h = header_text(&r, "/home/ana");
    assert_eq!(
        h.text,
        "Gitaverse does not search your whole home folder by itself."
    );
    assert_eq!(h.text, ASK_HOME);
    assert!(h.ask);
    let h = header_text(&r, "/");
    assert_eq!(h.text, "Gitaverse does not search a whole disk by itself.");
    assert_eq!(h.text, ASK_DISK);
    assert!(h.ask);
    assert_eq!(header_text(&r, "C:\\").text, ASK_DISK);
    assert_eq!(SCAN_FOR_REPOSITORIES, "Scan for repositories…");
    // Before it starts, the header says nothing.
    assert_eq!(
        header_text(&FolderRepos::new(false), "/p"),
        HeaderText::default()
    );
}

#[test]
fn a_read_row_shows_its_branch_changes_and_last_commit() {
    let mut s = summary("main", 3);
    s.ahead = Some(2);
    s.behind = Some(1);
    let t = row_text(&ready("shop/api", s), false, NOW);
    assert_eq!(t.parent, "shop/");
    assert_eq!(t.name, "api");
    assert!(t.chips.is_empty());
    assert_eq!(t.branch, "main");
    assert!(t.branch_pill);
    assert_eq!(t.sync, "↑2 ↓1");
    assert_eq!(t.state, "3 changed");
    assert!(t.state_warn && !t.state_error && !t.state_faint && !t.state_clean);
    assert_eq!(t.last, "fix login");
    assert_eq!(t.age, "2 days ago");
    assert_eq!(
        t.tooltip(TooltipOn::LastCommit),
        format!("fix login\nAna Lima · {}", format_date(NOW - 2 * DAY))
    );
    assert_eq!(t.tooltip(TooltipOn::State), "3 changed\n2 ahead, 1 behind");
    assert_eq!(t.tooltip(TooltipOn::Kind), "");

    let mut s = summary("feat/cart", 0);
    s.ahead = Some(2);
    s.behind = Some(0);
    let t = row_text(&ready("notes", s), false, NOW);
    assert_eq!(t.parent, "");
    assert_eq!(t.name, "notes");
    assert_eq!(t.sync, "↑2");
    assert_eq!(t.state, "clean");
    assert!(!t.state_warn && !t.state_faint && t.state_clean);
    // "clean" is never cut short: no tooltip.
    assert_eq!(t.tooltip(TooltipOn::State), "");
    // Without an upstream there is no ahead and behind.
    let t = row_text(&ready("notes", summary("main", 0)), false, NOW);
    assert_eq!(t.sync, "");
}

#[test]
fn a_cut_listing_an_operation_and_odd_heads_are_said() {
    let mut s = summary("main", 3);
    s.truncated = true;
    assert_eq!(row_text(&ready("a", s), false, NOW).state, "3+ changed");

    let mut s = summary("main", 2);
    s.operation = Some("merge".to_owned());
    assert_eq!(
        row_text(&ready("a", s), false, NOW).state,
        "merge in progress · 2 changed"
    );
    let mut s = summary("main", 0);
    s.operation = Some("cherryPick".to_owned());
    let t = row_text(&ready("a", s), false, NOW);
    assert_eq!(t.state, "cherry-pick in progress");
    assert!(t.state_warn);

    let mut s = summary("main", 1);
    s.head = RepoHead::Detached;
    s.branch = None;
    let t = row_text(&ready("tools/scripts", s), false, NOW);
    assert_eq!(t.branch, "(detached a1b2c3d)");
    assert!(!t.branch_pill);
    assert_eq!(t.state, "1 changed");

    let mut s = summary("main", 0);
    s.head = RepoHead::Unborn;
    s.last_commit = None;
    let t = row_text(&ready("fresh", s), false, NOW);
    assert_eq!(t.branch, "(no commits yet)");
    assert!(!t.branch_pill);
    assert_eq!(t.last, "");
    assert_eq!(t.age, "");
    assert_eq!(t.tooltip(TooltipOn::LastCommit), "");
    assert_eq!(t.tooltip(TooltipOn::State), "");
    assert_eq!(t.tooltip(TooltipOn::Kind), "");
}

#[test]
fn a_last_commit_years_back_says_years() {
    let mut s = summary("main", 0);
    if let Some(c) = s.last_commit.as_mut() {
        c.time_ms = NOW - 1_073 * DAY;
    }
    let row = ready("shop/api", s);
    let t = row_text(&row, false, NOW);
    assert_eq!(t.last, "fix login");
    assert_eq!(t.age, "3 years ago");
    assert!(row_aria(&row, false, false, NOW).ends_with("last commit fix login, 3 years ago"));
}

#[test]
fn rows_not_read_failed_or_bare_say_so() {
    let mut row = FolderRepoRow::new(repo("shop/api"));
    let t = row_text(&row, false, NOW);
    assert_eq!(t.state, "reading…");
    assert_eq!(t.state, READING);
    assert!(!t.state_warn && !t.state_error && !t.state_clean);
    assert!(t.state_faint);
    row.summary = SummaryState::Loading;
    let t = row_text(&row, false, NOW);
    assert_eq!(t.state, READING);
    assert!(t.state_faint);

    row.summary = SummaryState::Failed("Permission denied".to_owned());
    let t = row_text(&row, false, NOW);
    assert_eq!(t.state, "could not be read");
    assert!(t.state_error && !t.state_faint && !t.state_clean);
    assert_eq!(t.tooltip(TooltipOn::State), "Permission denied");
    assert_eq!(t.tooltip(TooltipOn::LastCommit), "");

    let mut bare = FolderRepoRow::new(repo("archive/site.git"));
    bare.repo.kind = FolderRepoKind::Bare;
    let t = row_text(&bare, false, NOW);
    assert_eq!(t.chips, vec![RowChip::Bare]);
    assert_eq!(t.state, "");
    assert!(!t.state_faint && !t.state_clean);
    assert_eq!(
        t.tooltip(TooltipOn::Kind),
        "Bare repositories have no working folder, so there is nothing to show yet."
    );
    assert_eq!(t.tooltip(TooltipOn::Kind), BARE_NO_WORKING_FOLDER);
    assert_eq!(t.tooltip(TooltipOn::State), "");
}

#[test]
fn a_rows_chips_are_one_word_each_with_open_first() {
    let mut row = ready("shop/api-hotfix", summary("hotfix/1.2", 0));
    row.repo.kind = FolderRepoKind::LinkedWorktree {
        main: Some("shop/api".to_owned()),
    };
    row.repo.via_symlink = true;
    let t = row_text(&row, true, NOW);
    assert_eq!(
        t.chips,
        vec![RowChip::Open, RowChip::Worktree, RowChip::Link]
    );
    // The chip says one word; the tooltip says the kind in full.
    assert_eq!(
        t.tooltip(TooltipOn::Kind),
        "worktree of shop/api\nreached through a link\nopen in a tab"
    );
    row.repo.kind = FolderRepoKind::LinkedWorktree { main: None };
    let t = row_text(&row, false, NOW);
    assert_eq!(t.chips, vec![RowChip::Worktree, RowChip::Link]);
    assert_eq!(
        t.tooltip(TooltipOn::Kind),
        "linked worktree\nreached through a link"
    );
    row.repo.kind = FolderRepoKind::Submodule;
    row.repo.via_symlink = false;
    let t = row_text(&row, true, NOW);
    assert_eq!(t.chips, vec![RowChip::Open, RowChip::Submodule]);
    assert_eq!(
        t.tooltip(TooltipOn::Kind),
        "submodule checkout\nopen in a tab"
    );
    // `link` and `open` alone say all there is: no tooltip.
    row.repo.kind = FolderRepoKind::Repository;
    row.repo.via_symlink = true;
    let t = row_text(&row, true, NOW);
    assert_eq!(t.chips, vec![RowChip::Open, RowChip::Link]);
    assert_eq!(t.tooltip(TooltipOn::Kind), "");
    row.repo.via_symlink = false;
    assert!(row_text(&row, false, NOW).chips.is_empty());
}

#[test]
fn every_chip_is_one_short_word() {
    let words: Vec<&str> = RowChip::ALL.iter().map(|c| c.word()).collect();
    assert_eq!(words, ["open", "worktree", "submodule", "bare", "link"]);
    for w in words {
        assert!(!w.contains(' ') && w.len() <= 9, "{w}");
    }
}

#[test]
fn a_repositorys_kind_chips_do_not_depend_on_its_tab() {
    let mut r = repo("x");
    assert!(kind_chips(&r).is_empty());
    r.via_symlink = true;
    assert_eq!(kind_chips(&r), vec![RowChip::Link]);
    for (kind, chip) in [
        (
            FolderRepoKind::LinkedWorktree { main: None },
            RowChip::Worktree,
        ),
        (FolderRepoKind::Submodule, RowChip::Submodule),
        (FolderRepoKind::Bare, RowChip::Bare),
    ] {
        r.kind = kind;
        assert_eq!(kind_chips(&r), vec![chip, RowChip::Link]);
        // A row adds `open` in front, and only that.
        let row = FolderRepoRow::new(r.clone());
        let mut with_open = vec![RowChip::Open];
        with_open.extend(kind_chips(&r));
        assert_eq!(row_text(&row, true, NOW).chips, with_open);
    }
}

#[test]
fn a_state_its_column_may_cut_short_is_said_in_full_in_its_tooltip() {
    let mut s = summary("main", 1_234);
    s.operation = Some("merge".to_owned());
    s.ahead = Some(12);
    s.behind = Some(3);
    let t = row_text(&ready("shop/api", s), false, NOW);
    assert_eq!(t.state, "merge in progress · 1,234 changed");
    assert_eq!(t.sync, "↑12 ↓3");
    assert_eq!(
        t.tooltip(TooltipOn::State),
        "merge in progress · 1,234 changed\n12 ahead, 3 behind"
    );
    // The last commit keeps its own tooltip.
    assert!(t.tooltip(TooltipOn::LastCommit).starts_with("fix login\n"));

    let mut s = summary("main", 0);
    s.operation = Some("cherryPick".to_owned());
    s.ahead = Some(0);
    s.behind = Some(2_000);
    let t = row_text(&ready("a", s), false, NOW);
    assert_eq!(
        t.tooltip(TooltipOn::State),
        "cherry-pick in progress\n2,000 behind"
    );
    let mut s = summary("main", 0);
    s.operation = Some("rebase".to_owned());
    let t = row_text(&ready("a", s), false, NOW);
    assert_eq!(t.tooltip(TooltipOn::State), "rebase in progress");
}

#[test]
fn a_rows_accessible_name_reads_like_the_row() {
    let row = ready("shop/api", summary("main", 3));
    assert_eq!(
        row_aria(&row, false, false, NOW),
        "shop/api, branch main, 3 changed files, last commit fix login, 2 days ago"
    );
    let mut row = row;
    row.repo.kind = FolderRepoKind::LinkedWorktree {
        main: Some("shop/api".to_owned()),
    };
    row.repo.via_symlink = true;
    assert_eq!(
        row_aria(&row, true, true, NOW),
        "shop/api, branch main, 3 changed files, last commit fix login, 2 days ago, worktree of \
         shop/api, reached through a link, open in a tab, selected"
    );

    let mut s = summary("main", 1);
    s.ahead = Some(2);
    s.behind = Some(1);
    s.operation = Some("rebase".to_owned());
    assert_eq!(
        row_aria(&ready("notes", s), false, false, NOW),
        "notes, branch main, 2 ahead, 1 behind, rebase in progress, 1 changed file, last commit \
         fix login, 2 days ago"
    );
    let mut s = summary("main", 0);
    s.head = RepoHead::Detached;
    s.branch = None;
    assert_eq!(
        row_aria(&ready("tools", s), false, false, NOW),
        "tools, detached at a1b2c3d, clean, last commit fix login, 2 days ago"
    );
    let mut s = summary("main", 4);
    s.head = RepoHead::Unborn;
    s.truncated = true;
    s.last_commit = None;
    assert_eq!(
        row_aria(&ready("fresh", s), false, false, NOW),
        "fresh, no commits yet, 4 or more changed files"
    );
    let mut row = FolderRepoRow::new(repo("x"));
    row.repo.kind = FolderRepoKind::Submodule;
    assert_eq!(
        row_aria(&row, false, false, NOW),
        "x, reading, submodule checkout"
    );
}

#[test]
fn rows_not_read_yet_failed_or_bare_are_named_so() {
    let mut row = FolderRepoRow::new(repo("shop/api"));
    assert_eq!(row_aria(&row, false, false, NOW), "shop/api, reading");
    row.summary = SummaryState::Loading;
    assert_eq!(row_aria(&row, false, false, NOW), "shop/api, reading");
    assert_eq!(
        row_aria(&row, true, true, NOW),
        "shop/api, reading, open in a tab, selected"
    );
    row.summary = SummaryState::Failed("Permission denied".to_owned());
    assert_eq!(
        row_aria(&row, false, false, NOW),
        "shop/api, could not be read: Permission denied"
    );
    let mut bare = FolderRepoRow::new(repo("archive/site.git"));
    bare.repo.kind = FolderRepoKind::Bare;
    assert_eq!(
        row_aria(&bare, false, false, NOW),
        "archive/site.git, bare repository"
    );
}

#[test]
fn the_list_is_named_after_the_folder() {
    assert_eq!(
        list_name("/home/alex/art/sketches"),
        "Repositories in sketches"
    );
    assert_eq!(
        list_name("/home/alex/art/sketches/"),
        "Repositories in sketches"
    );
}

#[test]
fn the_open_button_counts_what_it_opens() {
    let none = BTreeSet::new();
    let open_button = |r: &FolderRepos| open_button(r, &none);
    let mut r = twelve();
    assert_eq!(
        open_button(&r),
        ("Open all".to_owned(), "Open all 12 repositories".to_owned())
    );
    // Bare repositories are left out, and the filter narrows "all".
    if let Some(row) = r.rows.get_mut(0) {
        row.repo.kind = FolderRepoKind::Bare;
    }
    assert_eq!(open_button(&r).1, "Open all 11 repositories");
    r.filter = "r01".to_owned();
    assert_eq!(open_button(&r).1, "Open 1 repository");
    r.selected = [
        "/home/ana/code/r02",
        "/home/ana/code/r03",
        "/home/ana/code/r04",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(
        open_button(&r),
        (
            "Open selected (3)".to_owned(),
            "Open 3 selected repositories".to_owned()
        )
    );
    r.selected = std::iter::once("/home/ana/code/r02".to_owned()).collect();
    assert_eq!(open_button(&r).1, "Open 1 selected repository");
}

#[test]
fn a_tick_means_open_selected_will_open_the_row() {
    let row = FolderRepoRow::new(repo("shop/api"));
    assert!(selectable(&row, false));
    assert_eq!(check_note(&row, false), None);
    // A row a tab shows is open already.
    assert!(!selectable(&row, true));
    assert_eq!(check_note(&row, true), Some(CHECK_OPEN));
    // A bare repository cannot be opened, tab or not.
    let mut bare = FolderRepoRow::new(repo("site.git"));
    bare.repo.kind = FolderRepoKind::Bare;
    assert!(!selectable(&bare, false));
    assert_eq!(check_note(&bare, false), Some(CHECK_BARE));
    assert_eq!(check_note(&bare, true), Some(CHECK_BARE));
}

#[test]
fn open_selected_counts_only_the_rows_it_opens() {
    let mut r = twelve();
    if let Some(row) = r.rows.get_mut(3) {
        row.repo.kind = FolderRepoKind::Bare;
    }
    // r01 and r02 ticked, r03 (bare) and r04 (open since) in the set too.
    r.selected = ["r01", "r02", "r03", "r04"]
        .iter()
        .map(|rel| format!("/home/ana/code/{rel}"))
        .collect();
    let open: BTreeSet<String> = std::iter::once("/home/ana/code/r04".to_owned()).collect();
    assert_eq!(
        selected_paths(&r, &open),
        vec!["/home/ana/code/r01", "/home/ana/code/r02"]
    );
    assert_eq!(open_button(&r, &open).0, "Open selected (2)");
    assert_eq!(open_button(&r, &open).1, "Open 2 selected repositories");
    // Every one ticked is open now: the button opens all again.
    r.selected = std::iter::once("/home/ana/code/r04".to_owned()).collect();
    assert!(selected_paths(&r, &open).is_empty());
    assert_eq!(open_button(&r, &open).0, "Open all");
}

#[test]
fn the_rows_go_in_the_order_of_their_paths_folder_by_folder() {
    let rels = [
        "tools/scripts",
        "shop-x",
        "shop/web",
        "Notes",
        "shop",
        "archive/site.git",
        "shop/api-hotfix",
        "shop/api",
        "notes",
        "a/b/c/deep",
    ];
    let mut rows: Vec<FolderRepoRow> = rels
        .iter()
        .map(|rel| FolderRepoRow::new(repo(rel)))
        .collect();
    sort_rows(&mut rows);
    let order: Vec<&str> = rows.iter().map(|r| r.repo.rel.as_str()).collect();
    assert_eq!(
        order,
        [
            "a/b/c/deep",
            "archive/site.git",
            "Notes",
            "notes",
            "shop",
            "shop/api",
            "shop/api-hotfix",
            "shop/web",
            "shop-x",
            "tools/scripts",
        ]
    );
    assert_eq!(path_order("shop/", "shop"), Ordering::Greater);
    assert_eq!(path_order("b", "B"), Ordering::Greater);
    assert_eq!(path_order("x", "x"), Ordering::Equal);
}

#[test]
fn the_status_bar_counts_the_repositories_found() {
    let mut r = twelve();
    assert_eq!(status_bar_suffix(&r).as_deref(), Some("12 repositories"));
    r.status = ScanStatus::Scanning { directories: 3 };
    assert_eq!(status_bar_suffix(&r).as_deref(), Some("12 repositories"));
    r.rows.truncate(1);
    r.status = ScanStatus::Stopped;
    assert_eq!(status_bar_suffix(&r).as_deref(), Some("1 repository"));
    r.status = ScanStatus::Failed("x".to_owned());
    assert_eq!(status_bar_suffix(&r), None);
    assert_eq!(status_bar_suffix(&listed(Vec::new())), None);
    assert_eq!(status_bar_suffix(&FolderRepos::new(true)), None);
}

#[test]
fn the_cursor_moves_over_the_visible_rows() {
    let mut r = twelve();
    let at = |i: usize| Some(format!("/home/ana/code/r{i:02}"));
    assert_eq!(moved_cursor(&r, ListMove::Down, 5), at(0));
    assert_eq!(moved_cursor(&r, ListMove::Up, 5), at(0));
    assert_eq!(moved_cursor(&r, ListMove::End, 5), at(11));
    r.cursor = at(3);
    assert_eq!(moved_cursor(&r, ListMove::Down, 5), at(4));
    assert_eq!(moved_cursor(&r, ListMove::Up, 5), at(2));
    assert_eq!(moved_cursor(&r, ListMove::Home, 5), at(0));
    assert_eq!(moved_cursor(&r, ListMove::End, 5), at(11));
    assert_eq!(moved_cursor(&r, ListMove::PageDown, 5), at(8));
    assert_eq!(moved_cursor(&r, ListMove::PageUp, 5), at(0));
    r.cursor = at(10);
    assert_eq!(moved_cursor(&r, ListMove::PageDown, 5), at(11));
    assert_eq!(moved_cursor(&r, ListMove::PageDown, 0), at(11));
    r.cursor = at(0);
    assert_eq!(moved_cursor(&r, ListMove::Up, 5), at(0));
    r.cursor = at(11);
    assert_eq!(moved_cursor(&r, ListMove::Down, 5), at(11));
    // A cursor the filter hides starts again at the first visible row.
    r.cursor = at(3);
    r.filter = "r1".to_owned();
    assert_eq!(moved_cursor(&r, ListMove::Down, 5), at(10));
    r.filter = "none".to_owned();
    assert_eq!(moved_cursor(&r, ListMove::Down, 5), None);
}

#[test]
fn the_bulk_open_toast_says_what_was_left_out() {
    assert_eq!(
        bulk_open_notice(12, &[], 0, 100),
        ("Opened 12 repositories".to_owned(), None)
    );
    assert_eq!(
        bulk_open_notice(1, &[], 0, 100),
        ("Opened 1 repository".to_owned(), None)
    );
    assert_eq!(
        bulk_open_notice(10, &[], 3, 100),
        (
            "Opened 10 repositories, 3 left out".to_owned(),
            Some("3 more would go past the limit of 100 tabs.".to_owned())
        )
    );
    let failures = vec![
        (
            "web".to_owned(),
            bulk_open_reason("NotARepository", "Not a git repository"),
        ),
        (
            "api".to_owned(),
            bulk_open_reason("Io", "Permission denied"),
        ),
        ("old".to_owned(), bulk_open_reason("NotFound", "gone")),
        ("notes".to_owned(), OPEN_ALREADY.to_owned()),
    ];
    assert_eq!(
        bulk_open_notice(2, &failures, 1, 100),
        (
            "Opened 2 repositories, 5 left out".to_owned(),
            Some(
                "Not opened: web (not a git repository any more), api (Permission denied), old \
                 (folder not found) and 1 more. 1 more would go past the limit of 100 tabs."
                    .to_owned()
            )
        )
    );
    assert_eq!(
        bulk_open_notice(0, &failures[..1], 0, 100),
        (
            "No repositories were opened".to_owned(),
            Some("Not opened: web (not a git repository any more).".to_owned())
        )
    );
    assert_eq!(
        ALL_OPEN_ALREADY,
        "Every repository listed is open in a tab already"
    );
    assert_eq!(
        OPEN_MANY_BODY,
        "Each one opens in a tab of its own, one after the other. The folder tab stays in front."
    );
}
