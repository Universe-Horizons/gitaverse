use std::sync::Arc;

use gitaverse_ui_model::test_support::oid;
use gitaverse_ui_model::{Missing, Worktree, Worktrees};

use super::*;
use crate::test_util::{demo, shop};

fn titles(sections: &[Section]) -> Vec<&'static str> {
    sections.iter().map(|s| s.title).collect()
}

fn labels(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|r| r.label.as_str()).collect()
}

fn section<'a>(sections: &'a [Section], title: &str) -> &'a Section {
    sections
        .iter()
        .find(|s| s.title == title)
        .unwrap_or_else(|| panic!("no section {title}"))
}

#[test]
fn the_demo_has_seven_sections_with_branches_in_folders() {
    let s = demo();
    let secs = demo_sections(&s);
    assert_eq!(
        titles(&secs),
        [
            "Worktrees",
            "Local",
            "Remote",
            "Pull requests",
            "Tags",
            "Stashes",
            "Submodules"
        ]
    );
    let local = section(&secs, "Local");
    assert_eq!(
        labels(&local.rows),
        [
            "develop",
            "main",
            "feature",
            "graph-minimap",
            "oauth-login",
            "fix",
            "crlf-diff",
            "release",
            "0.3"
        ]
    );
    assert_eq!(local.count(), 6);
    assert_eq!(local.action_title, "Create branch (Ctrl+B)");
    assert_eq!(local.on_action, RowAction::NewBranchHere);
    let folders: Vec<_> = local
        .rows
        .iter()
        .filter(|r| r.folder)
        .map(|r| r.indent)
        .collect();
    assert_eq!(folders, [INDENT; 3]);
    assert_eq!(local.rows[3].indent, INDENT + INDENT_STEP);
}

#[test]
fn the_checked_out_branch_is_bold_and_shows_ahead_and_behind() {
    let s = demo();
    let secs = demo_sections(&s);
    let local = &section(&secs, "Local").rows;
    let develop = &local[0];
    assert!(develop.bold);
    assert_eq!(develop.icon, IconName::CheckCircle);
    assert!(develop.fill);
    assert_eq!(develop.icon_color, "#2BB589");
    assert_eq!(develop.meta, "↑1 ↓1");
    assert_eq!(develop.meta_color, color::WARN);
    assert_eq!(develop.on_double, Some(RowAction::Checkout(lane::DEVELOP)));
    assert_eq!(develop.hover_lane, Some(lane::DEVELOP));
    let head = head_of(&s.commits, lane::DEVELOP).unwrap();
    assert_eq!(develop.on_click, Some(RowAction::Select(head.id.clone())));
    let main = &local[1];
    assert!(!main.bold);
    assert_eq!(main.icon, IconName::FiberManualRecord);
    assert_eq!(main.meta, "");
    assert_eq!(main.meta_color, color::MUTED);
    let crlf = &local[6];
    assert_eq!(crlf.meta, "local");
    assert_eq!(
        crlf.tooltip(),
        "fix/crlf-diff — conflicts with main in 1 file"
    );
}

#[test]
fn branch_tools_hide_and_solo_their_lane() {
    let mut s = demo();
    let row = |s: &AppState| section(&demo_sections(s), "Local").rows[1].clone();
    let main = row(&s);
    assert_eq!(main.tools.len(), 2);
    assert_eq!(main.tools[0].title, "Hide in graph");
    assert_eq!(main.tools[0].icon, IconName::Visibility);
    assert_eq!(main.tools[0].color, color::FAINT);
    assert_eq!(main.tools[0].action, RowAction::ToggleHidden(lane::MAIN));
    assert_eq!(main.tool_label(&main.tools[0]), "Hide in graph: main");
    assert_eq!(main.tools[1].title, "Solo — show only this branch");
    assert!(!main.dim);
    s.hidden.insert(lane::MAIN, true);
    s.solo = Some(lane::MAIN);
    let main = row(&s);
    assert!(main.dim);
    assert_eq!(main.tools[0].title, "Show in graph");
    assert_eq!(main.tools[0].icon, IconName::VisibilityOff);
    assert_eq!(main.tools[0].color, color::WARN);
    assert_eq!(main.tools[1].title, "Unsolo");
    assert_eq!(main.tools[1].color, color::ACCENT);
}

#[test]
fn the_demo_remotes_pull_requests_tags_and_stashes() {
    let s = demo();
    let secs = demo_sections(&s);
    let remote = section(&secs, "Remote");
    assert_eq!(
        labels(&remote.rows),
        [
            "origin",
            "main",
            "develop",
            "feature/graph-minimap",
            "feature/oauth-login",
            "release/0.3",
            "upstream",
            "main"
        ]
    );
    assert_eq!(remote.count(), 6);
    assert_eq!(
        remote.rows[1].on_click,
        Some(RowAction::Select("c24".to_owned()))
    );
    assert_eq!(
        remote.rows[7].on_click,
        Some(RowAction::Select("c19".to_owned()))
    );
    assert_eq!(remote.rows[7].meta, "↓0");
    let prs = section(&secs, "Pull requests");
    assert_eq!(prs.rows[0].on_click, Some(RowAction::OpenPullRequest));
    assert_eq!(prs.rows[0].meta, "#42");
    assert_eq!(
        prs.rows[0].tooltip(),
        "CI failing · 1 approval, 1 change request"
    );
    assert_eq!(
        prs.rows[1].on_click,
        Some(RowAction::Toast {
            msg: "#44 is a draft by Priya Nair".to_owned(),
            icon: None
        })
    );
    let tags = section(&secs, "Tags");
    assert_eq!(labels(&tags.rows), ["v0.3.0-rc.1", "v0.2.0", "v0.1.0"]);
    for t in &tags.rows {
        let Some(RowAction::Select(id)) = &t.on_click else {
            panic!("tag {} selects nothing", t.label);
        };
        assert!(s.commit(id).unwrap().tags.contains(&t.label));
    }
    let stashes = section(&secs, "Stashes");
    assert_eq!(stashes.rows.len(), s.stashes.len());
    let first = &stashes.rows[0];
    assert_eq!(first.tooltip(), "stash@{0}");
    assert_eq!(
        first
            .tools
            .iter()
            .map(|t| t.title.as_str())
            .collect::<Vec<_>>(),
        ["Pop", "Drop"]
    );
    assert_eq!(first.tools[0].action, RowAction::Pop(0));
    assert_eq!(first.tools[1].action, RowAction::DropStash(0));
    assert_eq!(
        first.on_click,
        Some(RowAction::Select(s.stashes[0].base.clone()))
    );
    assert_eq!(stashes.on_action, RowAction::Stash);
    assert_eq!(section(&secs, "Submodules").rows[0].meta, "a41c2e0");
}

#[test]
fn only_submodules_start_collapsed() {
    let s = demo();
    let secs = demo_sections(&s);
    let open: Vec<_> = secs.iter().map(|sec| sec.is_open(&s)).collect();
    assert_eq!(open, [true, true, true, true, true, true, false]);
}

#[test]
fn the_filter_keeps_rows_whose_label_contains_it() {
    let s = demo();
    let secs = demo_sections(&s);
    let local = section(&secs, "Local");
    assert_eq!(labels_of(&local.visible_rows("OAUTH")), ["oauth-login"]);
    assert_eq!(local.visible_rows("").len(), local.rows.len());
    assert_eq!(local.visible_rows("graph-minimap-x"), Vec::<&Row>::new());
    let prs = section(&secs, "Pull requests");
    assert_eq!(
        labels_of(&prs.visible_rows("oauth")),
        ["Add OAuth login for GitHub and GitLab"]
    );
}

fn labels_of<'a>(rows: &[&'a Row]) -> Vec<&'a str> {
    rows.iter().map(|r| r.label.as_str()).collect()
}

#[test]
fn tree_items_show_headers_and_the_rows_of_open_sections() {
    let mut s = demo();
    let items = tree_items(&s);
    let heads: Vec<_> = items
        .iter()
        .filter_map(|i| match i {
            TreeItem::Head {
                title, count, open, ..
            } => Some((*title, *count, *open)),
            TreeItem::Row(_) | TreeItem::Note(_) | TreeItem::Link(..) => None,
        })
        .collect();
    assert_eq!(heads.len(), 7);
    assert_eq!(heads[0], ("Worktrees", 3, true));
    assert_eq!(heads[1], ("Local", 6, true));
    let rows = |items: &[TreeItem]| {
        items
            .iter()
            .filter_map(|i| match i {
                TreeItem::Row(r) => Some(r.label.clone()),
                TreeItem::Head { .. } | TreeItem::Note(_) | TreeItem::Link(..) => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(rows(&items).contains(&"v0.2.0".to_owned()));
    assert!(rows(&items).contains(&"gitaverse-demo-oauth".to_owned()));
    assert!(!rows(&items).contains(&"vendor/git-fixtures".to_owned()));
    s.collapsed.insert("Tags".to_owned(), true);
    assert!(!rows(&tree_items(&s)).contains(&"v0.2.0".to_owned()));
    s.filter = "oauth".to_owned();
    let filtered = rows(&tree_items(&s));
    assert!(filtered.contains(&"oauth-login".to_owned()));
    assert!(!filtered.contains(&"graph-minimap".to_owned()));
    // Counts are taken before filtering.
    let local = tree_items(&s).into_iter().find_map(|i| match i {
        TreeItem::Head {
            title: "Local",
            count,
            ..
        } => Some(count),
        _ => None,
    });
    assert_eq!(local, Some(6));
}

#[test]
fn a_real_repository_lists_its_branches_remotes_tags_and_stashes() {
    let f = shop(None);
    let s = f.state();
    let secs = sections(&s);
    assert_eq!(
        titles(&secs),
        [
            "Worktrees",
            "Local",
            "Remote",
            "Pull requests",
            "Tags",
            "Stashes"
        ]
    );
    let local = section(&secs, "Local");
    let main = &local.rows[0];
    assert_eq!(labels(&local.rows), ["main"]);
    assert!(main.bold);
    assert_eq!(main.meta, "↑1 ↓0");
    assert_eq!(main.tooltip(), "main → origin/main");
    assert_eq!(main.on_click, Some(RowAction::Select(oid(4))));
    // The checked-out branch is not checked out again.
    assert_eq!(main.on_double, None);
    assert_eq!(main.hover_lane, Some(0));
    assert_eq!(main.tools.len(), 2);
    let remote = section(&secs, "Remote");
    assert_eq!(labels(&remote.rows), ["origin", "main", "topic"]);
    assert_eq!(remote.on_action, RowAction::Fetch);
    assert_eq!(
        remote.rows[2].tooltip(),
        "origin/topic · double-click to check out"
    );
    assert_eq!(
        remote.rows[2].on_double,
        Some(RowAction::CheckoutBranch("topic".to_owned()))
    );
    assert_eq!(remote.rows[2].indent, INDENT + INDENT_STEP);
    let prs = section(&secs, "Pull requests");
    assert_eq!(prs.rows, []);
    assert!(matches!(
        &prs.on_action,
        RowAction::Toast { icon: Some(i), .. } if i == "construction"
    ));
    assert_eq!(labels(&section(&secs, "Tags").rows), ["v1.0"]);
    let stashes = section(&secs, "Stashes");
    assert_eq!(labels(&stashes.rows), ["WIP on main: parked"]);
    // `main` is listed under Local and under origin.
    let mains = secs
        .iter()
        .flat_map(|sec| sec.rows.iter())
        .filter(|r| r.label == "main")
        .count();
    assert_eq!(mains, 2);
}

#[test]
fn refs_outside_the_loaded_history_say_so() {
    let f = shop(None);
    f.store.update(|s| {
        s.commits.retain(|c| c.id != oid(1));
        true
    });
    let s = f.state();
    let secs = real_sections(&s);
    let tags = &section(&secs, "Tags").rows;
    assert_eq!(
        tags[0].on_click,
        Some(RowAction::Toast {
            msg: OLDER_THAN_LOADED.to_owned(),
            icon: Some("history".to_owned())
        })
    );
}

#[test]
fn branches_group_into_sorted_folders() {
    let names = ["zeta", "fix/b", "Feature/x", "fix/a", "alpha", "feature/y"];
    let rows = grouped(
        &names,
        |n| n,
        |n, label, indent| Row {
            indent,
            ..row(*n, IconName::Cloud, label)
        },
        INDENT,
    );
    let shown: Vec<_> = rows
        .iter()
        .map(|r| (r.label.as_str(), r.indent, r.folder))
        .collect();
    assert_eq!(
        shown,
        [
            ("zeta", INDENT, false),
            ("alpha", INDENT, false),
            ("feature", INDENT, true),
            ("y", INDENT + INDENT_STEP, false),
            ("Feature", INDENT, true),
            ("x", INDENT + INDENT_STEP, false),
            ("fix", INDENT, true),
            ("b", INDENT + INDENT_STEP, false),
            ("a", INDENT + INDENT_STEP, false),
        ]
    );
}

#[test]
fn tags_sort_newest_version_first() {
    let mut tags = ["v0.9.0", "v0.10.0", "v1.0", "v0.10.0-rc.1", "v0.2.0"];
    tags.sort_by(|a, b| numeric_cmp(b, a));
    assert_eq!(
        tags,
        ["v1.0", "v0.10.0-rc.1", "v0.10.0", "v0.9.0", "v0.2.0"]
    );
    assert_eq!(locale_cmp("a", "B"), Ordering::Less);
    assert_eq!(locale_cmp("b", "B"), Ordering::Less);
    assert_eq!(numeric_cmp("x2", "x10"), Ordering::Less);
    assert_eq!(numeric_cmp("same", "same"), Ordering::Equal);
}

/// The shop repository with `others` beside its main folder.
fn with_worktrees(others: Vec<Worktree>) -> AppState {
    let mut s = (*shop(None).state()).clone();
    let id = s.active_tab().unwrap().repo_id.clone().unwrap();
    let main = Worktree {
        path: "/code/shop".to_owned(),
        branch: Some("main".to_owned()),
        is_main: true,
        is_current: true,
        ..Worktree::default()
    };
    let list = std::iter::once(main).chain(others).collect();
    s.worktrees.insert(id, Arc::new(Worktrees::new(list)));
    s
}

#[test]
fn a_worktree_shows_its_branch_and_marks_and_opens() {
    let s = with_worktrees(vec![
        Worktree {
            path: "/code/shop-gone".to_owned(),
            head: Some(oid(9)),
            missing: Some(Missing::NoFolder),
            locked: true,
            ..Worktree::default()
        },
        Worktree {
            path: "/code/shop-login".to_owned(),
            branch: Some("feature/login".to_owned()),
            changes: Some(3),
            ..Worktree::default()
        },
    ]);
    let secs = sections(&s);
    let sec = section(&secs, "Worktrees");
    assert_eq!(sec.count(), 3);
    assert_eq!(sec.on_action, RowAction::NewWorktree);
    let [main, gone, login] = sec.rows.as_slice() else {
        panic!("three rows");
    };
    assert!(main.bold && main.worktree.as_ref().unwrap().shown);
    assert_eq!(main.meta, "main");
    assert_eq!(gone.meta, gitaverse_ui_model::demo::short_sha(&oid(9)));
    let marks = gone.worktree.as_ref().unwrap();
    assert!(marks.locked && marks.missing && !marks.shown);
    assert_eq!(login.label, "shop-login");
    assert_eq!(login.meta, "feature/login");
    assert_eq!(login.worktree.as_ref().unwrap().changes, 3);
    assert_eq!(
        login.tooltip(),
        "/code/shop-login\nbranch feature/login · 3 changed files"
    );
    assert_eq!(
        login.on_click,
        Some(RowAction::OpenWorktree("/code/shop-login".to_owned()))
    );
    // The filter finds a worktree by its folder or its branch.
    assert_eq!(labels_of(&sec.visible_rows("shop-lo")), ["shop-login"]);
    assert_eq!(labels_of(&sec.visible_rows("feature")), ["shop-login"]);
}

#[test]
fn the_section_of_the_worktrees_starts_open_when_there_are_some() {
    let head = |s: &AppState| match tree_items(s).swap_remove(0) {
        TreeItem::Head {
            title, count, open, ..
        } => (title, count, open),
        other => panic!("not a header: {other:?}"),
    };
    let lines = |s: &AppState| {
        tree_items(s)
            .iter()
            .skip(1)
            .take_while(|i| !matches!(i, TreeItem::Head { .. }))
            .count()
    };
    let other = Worktree {
        path: "/code/shop-login".to_owned(),
        ..Worktree::default()
    };
    let mut one = with_worktrees(Vec::new());
    let mut two = with_worktrees(vec![other]);
    // The main folder alone takes one line.
    assert_eq!((head(&one), lines(&one)), (("Worktrees", 1, false), 0));
    assert_eq!((head(&two), lines(&two)), (("Worktrees", 2, true), 2));
    // What the user did wins.
    // Each is remembered apart: closing the one says nothing about the other.
    one.collapsed.insert(WORKTREES_SECTION.to_owned(), true);
    two.collapsed.insert(MAIN_FOLDER_SECTION.to_owned(), true);
    assert_eq!((head(&one), lines(&one)), (("Worktrees", 1, false), 0));
    assert_eq!((head(&two), lines(&two)), (("Worktrees", 2, true), 2));
    one.collapsed.insert(MAIN_FOLDER_SECTION.to_owned(), false);
    two.collapsed.insert(WORKTREES_SECTION.to_owned(), true);
    assert_eq!((head(&one), lines(&one)), (("Worktrees", 1, true), 3));
    assert_eq!((head(&two), lines(&two)), (("Worktrees", 2, false), 0));
}

#[test]
fn with_the_main_folder_only_a_line_says_what_worktrees_are_for() {
    let mut s = with_worktrees(Vec::new());
    s.collapsed.insert(MAIN_FOLDER_SECTION.to_owned(), false);
    let note = |s: &AppState| tree_items(s).contains(&TreeItem::Note(NO_WORKTREES));
    let link = TreeItem::Link(NEW_WORKTREE_LINK, RowAction::NewWorktree);
    assert!(note(&s) && tree_items(&s).contains(&link));
    // Counted like any other number of folders: the rows are what the number says.
    let secs = sections(&s);
    let sec = section(&secs, "Worktrees");
    assert_eq!(
        (sec.count(), labels_of(&sec.visible_rows(""))),
        (1, vec!["shop"])
    );
    s.filter = "x".to_owned();
    assert!(!note(&s), "the filter shows only what it finds");
    s.filter.clear();
    s.worktrees.clear();
    assert!(!note(&s), "nothing is said before the list is read");
}

#[test]
fn a_branch_of_another_worktree_has_a_mark() {
    let mut s = with_worktrees(vec![Worktree {
        path: "/code/shop-x".to_owned(),
        ..Worktree::default()
    }]);
    let branch = "topic".to_owned();
    let branches = &mut s.repo.as_mut().unwrap().branches;
    let mut topic = branches[0].clone();
    topic.name.clone_from(&branch);
    branches.push(topic);
    let id = s.active_tab().unwrap().repo_id.clone().unwrap();
    let list = Arc::make_mut(s.worktrees.get_mut(&id).unwrap());
    list.list[1].branch = Some(branch.clone());
    let secs = sections(&s);
    let marked: Vec<&Row> = section(&secs, "Local")
        .rows
        .iter()
        .filter(|r| r.elsewhere)
        .collect();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].key, format!("b:{branch}"));
    assert!(
        marked[0]
            .tooltip()
            .ends_with("\nIt is checked out in shop-x")
    );
}

#[test]
fn branches_have_a_menu_with_their_own_name() {
    let s = with_worktrees(Vec::new());
    let secs = sections(&s);
    let menus = |title| -> Vec<&RowMenu> {
        let rows = &section(&secs, title).rows;
        rows.iter().filter_map(|r| r.menu.as_ref()).collect()
    };
    assert!(menus("Local").contains(&&RowMenu::Branch {
        name: "main".to_owned(),
        remote: None
    }));
    assert!(menus("Remote").contains(&&RowMenu::Branch {
        name: "main".to_owned(),
        remote: Some("origin".to_owned())
    }));
    assert_eq!(menus("Tags").len(), 0);
}

#[test]
fn a_worktree_s_name_that_begins_like_the_main_folder_s_says_how_far() {
    let folder = |path: &str| Worktree {
        path: path.to_owned(),
        ..Worktree::default()
    };
    let s = with_worktrees(vec![
        folder("/code/shop-login"),
        folder("/code/books"),
        folder("/other/shop"),
    ]);
    let secs = sections(&s);
    let rows = &section(&secs, "Worktrees").rows;
    let start = |name: &str, path: &str| {
        let row = rows.iter().find(|r| r.key == worktree_key(path)).unwrap();
        assert_eq!(row.label, name, "the name itself stays whole");
        &row.label[..row.shared_start]
    };
    assert_eq!(start("shop-login", "/code/shop-login"), "shop");
    assert_eq!(start("books", "/code/books"), "");
    // Nothing of a folder of the same name would be left.
    assert_eq!(start("shop", "/other/shop"), "");
}
