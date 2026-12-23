#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use super::*;
use crate::test_support::snapshot;

fn row(path: &str, branch: &str) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch: (!branch.is_empty()).then(|| branch.to_owned()),
        head: Some("0123456789abcdef0123456789abcdef01234567".to_owned()),
        ..Worktree::default()
    }
}

fn main_row(path: &str) -> Worktree {
    Worktree {
        is_main: true,
        ..row(path, "main")
    }
}

fn list(rows: &[&str]) -> Worktrees {
    let main = std::iter::once(main_row("/code/shop"));
    Worktrees::new(main.chain(rows.iter().map(|p| row(p, "x"))).collect())
}

fn repo() -> RepoMeta {
    let snap = snapshot();
    RepoMeta {
        path: "/code/shop".to_owned(),
        name: snap.name,
        head_name: snap.head_name,
        head_state: snap.head_state,
        branches: snap.branches,
        tags: snap.tags,
        remotes: snap.remotes,
        operation: snap.operation,
        conflicted: snap.conflicted,
        journal: snap.journal,
        complete: snap.complete,
    }
}

fn files(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

#[test]
fn a_branch_of_a_remote_is_taken_apart() {
    let mut repo = repo();
    let of = |repo: &RepoMeta, full: &str| {
        let (name, remote) = repo.branch_and_remote(full);
        (name.to_owned(), remote.map(str::to_owned))
    };
    let origin = Some("origin".to_owned());
    assert_eq!(of(&repo, "main"), ("main".to_owned(), None));
    assert_eq!(of(&repo, "origin/topic"), ("topic".to_owned(), origin));
    // A folder of a local branch can have the name of a remote.
    repo.branches[0].name = "origin/topic".to_owned();
    assert_eq!(of(&repo, "origin/topic"), ("origin/topic".to_owned(), None));
    assert_eq!(of(&repo, "origin/new"), ("origin/new".to_owned(), None));
}

#[test]
fn the_main_folder_is_first_then_the_others_by_name() {
    let w = Worktrees::new(vec![
        row("/z/apple", "a"),
        row("/a/Zebra", "z"),
        main_row("/code/shop"),
        row("/b/apple", "b"),
    ]);
    let paths: Vec<&str> = w.list.iter().map(|w| w.path.as_str()).collect();
    assert_eq!(paths, ["/code/shop", "/b/apple", "/z/apple", "/a/Zebra"]);
}

#[test]
fn a_row_says_where_it_stands_and_what_it_cannot_do() {
    let mut w = row("/code/shop-login", "feature/login");
    assert_eq!(
        (w.name(), w.place().as_str()),
        ("shop-login", "feature/login")
    );
    assert_eq!(w.why_not_open(), None);
    assert_eq!(w.why_not_remove(), None);
    assert_eq!(w.why_not_lock(), None);
    w.branch = None;
    assert_eq!(w.place(), "0123456");
    w.is_current = true;
    assert_eq!(w.why_not_remove(), Some(REMOVE_CURRENT));
    w.missing = Some(Missing::NoFolder);
    assert_eq!(w.why_not_open(), Some(OPEN_MISSING));
    let bare = Worktree {
        is_bare: true,
        branch: None,
        ..main_row("/code/shop.git")
    };
    assert_eq!(bare.place(), "");
    assert_eq!(bare.why_not_open(), Some(OPEN_BARE));
    assert_eq!(bare.why_not_remove(), Some(REMOVE_MAIN));
    assert_eq!(bare.why_not_lock(), Some(LOCK_MAIN));
}

#[test]
fn a_worktree_inside_another_is_found_by_whole_folder_names() {
    let w = list(&["/code/shop-a", "/code/shop-ab", "/code/shop-a/inner"]);
    let outer = w.at("/code/shop-a").unwrap();
    assert_eq!(w.inside(outer).unwrap().path, "/code/shop-a/inner");
    assert!(w.inside(w.at("/code/shop-ab").unwrap()).is_none());
}

#[test]
fn the_folder_is_suggested_where_the_other_worktrees_live() {
    let suggest = |rows: &[&str], branch: &str| suggested_folder(&list(rows), "/code/shop", branch);
    // Alone: beside the main folder.
    assert_eq!(suggest(&[], "feature/login"), "/code/shop-feature-login");
    assert_eq!(suggest(&["/wt/a", "/wt/b"], "fix"), "/wt/shop-fix");
    // Spread over folders: beside the main folder.
    assert_eq!(suggest(&["/wt/a", "/other/b"], "fix"), "/code/shop-fix");
    // A folder the system empties is no place for work.
    assert_eq!(suggest(&["/private/tmp/a"], "fix"), "/code/shop-fix");
    assert_eq!(suggest(&["/tmpfiles/a"], "fix"), "/tmpfiles/shop-fix");
    // A missing one says nothing about where they live.
    let mut w = list(&["/gone/a"]);
    w.list[1].missing = Some(Missing::NoFolder);
    assert_eq!(suggested_folder(&w, "/code/shop", "fix"), "/code/shop-fix");
    // Before the list is read, the repository's own path is used.
    let none = Worktrees::default();
    assert_eq!(suggested_folder(&none, "/shop", "fix"), "/shop-fix");
    assert_eq!(
        suggested_folder(&none, "/code/shop", ""),
        "/code/shop-worktree"
    );
    assert_eq!(
        suggested_folder(&none, "C:\\code\\shop", "fix"),
        "C:\\code\\shop-fix"
    );
}

#[test]
fn a_suggested_name_is_safe_for_every_file_system() {
    let name = |main: &str, branch: &str| suggested_name(main, branch);
    assert_eq!(name("/c/Ana's shop", "fix/año ñu"), "Ana-s-shop-fix-año-ñu");
    assert_eq!(name("/c/-shop", "a//b?*:\"<>|"), "shop-a-b");
    assert_eq!(name("/c/shop", "🚀"), "shop");
    assert_eq!(name("/c/shop", "v1.2_x."), "shop-v1.2_x");
    assert_eq!(name("/c/shop.git", "fix"), "shop-fix");
    assert_eq!(name("/c/shop/.bare", "fix"), "shop-fix");
    assert_eq!(name("/c/shop", &"long".repeat(60)).chars().count(), 60);
}

#[test]
fn the_dialog_offers_local_branches_then_the_remote_ones_without_one() {
    let mut w = list(&[]);
    w.list[0].is_current = true;
    let choices = branch_choices(&repo(), &w);
    let names: Vec<(&str, bool)> = choices
        .iter()
        .map(|c| (c.name.as_str(), c.remote))
        .collect();
    // `origin/main` has a local branch of its name.
    assert_eq!(names, [("main", false), ("origin/topic", true)]);
    assert_eq!(choices[0].used_by.as_deref(), Some("checked out in shop"));
}

#[test]
fn the_form_says_in_words_what_is_wrong_with_each_field() {
    let (repo, list) = (repo(), list(&["/code/shop-x"]));
    let mut f = NewWorktree::at("r1", "");
    f.name = "bad name".to_owned();
    let errors = f.source(&repo, &list).unwrap_err();
    assert_eq!(
        errors.keys().copied().collect::<Vec<_>>(),
        [
            WorktreeField::Name,
            WorktreeField::Start,
            WorktreeField::Folder
        ]
    );
    f.name = "main".to_owned();
    f.start = "main".to_owned();
    f.folder = "shop-fix".to_owned();
    let errors = f.source(&repo, &list).unwrap_err();
    assert_eq!(
        errors[&WorktreeField::Name],
        "The branch main exists already. Use \"Existing branch\" for it."
    );
    assert!(errors[&WorktreeField::Folder].starts_with("Enter the whole path"));
    f.name = " fix ".to_owned();
    f.folder = "/code/shop-x/".to_owned();
    let errors = f.source(&repo, &list).unwrap_err();
    assert_eq!(
        errors[&WorktreeField::Folder],
        "The worktree shop-x has this folder. Choose another one."
    );
    f.folder = "/code/shop-fix".to_owned();
    assert_eq!(
        f.source(&repo, &list).unwrap(),
        WorktreeSource::New {
            name: "fix".to_owned(),
            at: "main".to_owned()
        }
    );
    let unborn = RepoMeta {
        head_state: HeadState::Unborn,
        ..repo.clone()
    };
    assert!(f.source(&unborn, &list).unwrap_err()[&WorktreeField::Start].contains("no commits"));

    f.new_branch = false;
    assert_eq!(
        f.source(&repo, &list).unwrap_err()[&WorktreeField::Branch],
        "Choose a branch."
    );
    f.branch = "main".to_owned();
    assert_eq!(
        f.source(&repo, &list).unwrap_err()[&WorktreeField::Branch],
        "main is checked out in shop."
    );
    f.branch = "origin/topic".to_owned();
    assert_eq!(f.branch_name(&repo), "topic");
    assert_eq!(
        f.source(&repo, &list).unwrap(),
        WorktreeSource::Remote {
            branch: "origin/topic".to_owned(),
            name: "topic".to_owned()
        }
    );
}

fn asking(loss: WorktreeLoss) -> RemoveWorktree {
    RemoveWorktree {
        stage: RemoveStage::Asking,
        loss,
        ..RemoveWorktree::of("r1", row("/code/shop-login", "feature/login"))
    }
}

#[test]
fn the_question_names_everything_that_is_lost() {
    let q = RemoveWorktree {
        unsaved: true,
        ..asking(WorktreeLoss {
            branch: Some("feature/login".to_owned()),
            unstaged: files(&["a", "b", "c", "d", "e"]),
            staged: files(&["s"]),
            untracked: files(&["new.txt"]),
            conflicted: files(&["x", "y"]),
            operation: OperationKind::Rebase,
            commits: 1,
            branch_commits: 3,
            settings: files(&[".env"]),
            unwatched: files(&["config/local.toml"]),
            ignored: files(&["photos/", "data/"]),
            unread: files(&["data/"]),
            build: files(&["target/"]),
            nested: files(&["lib/x"]),
            submodule_data: true,
            ..WorktreeLoss::default()
        })
    };
    assert_eq!(q.title(), "Remove the worktree shop-login?");
    assert_eq!(
        q.lead(),
        "The folder /code/shop-login is deleted with everything in it."
    );
    assert_eq!(
        q.lost(),
        [
            "5 changed files: a, b, c and 2 more",
            "1 staged file: s",
            "1 new file: new.txt",
            "2 files with conflicts: x, y",
            "1 changed file that git was told not to look at: config/local.toml",
            "The rebase in progress",
            "1 commit that no branch, tag or remote has",
            "The commit message written in its tab",
            "1 other repository inside it: lib/x",
            "The repositories of its submodules",
            "Local settings that git ignores: .env",
            "Other files that git ignores: photos/",
            "1 ignored folder that could not be looked through completely: data/",
        ]
    );
    assert_eq!(q.made_again().unwrap(), "Build output: target/");
    assert_eq!(
        q.branch_stays().unwrap(),
        "The branch feature/login and its commits stay."
    );
    let with_branch = RemoveWorktree {
        delete_branch: true,
        ..q.clone()
    };
    assert_eq!(with_branch.branch_stays(), None);
    assert_eq!(q.undo_note(), Some(UNDO_COMMITTED));
    assert_eq!(q.branch(), Some("feature/login"));
    assert_eq!(
        q.branch_note().unwrap(),
        "feature/login isn't merged: 3 commits are only on it."
    );
    assert_eq!(q.button(), "Lose the changes and remove");
    assert!(q.can_remove());
}

#[test]
fn a_clean_missing_or_unreadable_worktree_has_its_own_words() {
    let clean = asking(WorktreeLoss::default());
    assert!(clean.lost().is_empty());
    assert_eq!(clean.button(), "Remove worktree");
    assert_eq!((clean.branch(), clean.branch_note()), (None, None));

    let missing = asking(WorktreeLoss {
        missing: true,
        ..WorktreeLoss::default()
    });
    assert!(missing.lead().contains("connect the disk first"));
    assert_eq!(missing.undo_note(), None);

    let mut unreadable = clean;
    unreadable.stage = RemoveStage::Unreadable("Permission denied.".to_owned());
    assert!(
        unreadable
            .lead()
            .contains("doesn't remove it. Permission denied.")
    );
    assert!(!unreadable.can_remove());
    assert_eq!(unreadable.title(), "Can't remove shop-login");
    assert_eq!(unreadable.close_button(), "Close");
}

/// Something that changes while the question is open.
type Change = fn(&mut WorktreeLoss);

#[test]
fn a_yes_covers_only_what_the_question_named() {
    let named = WorktreeLoss {
        written: vec![LostFile {
            path: "one".to_owned(),
            size: 3,
            modified: 1,
        }],
        head: Some("a".to_owned()),
        branch: Some("fix".to_owned()),
        unstaged: files(&["one"]),
        commits: 1,
        branch_commits: 1,
        ..WorktreeLoss::default()
    };
    // The same file staged meanwhile, or fewer things: named.
    let mut now = named.clone();
    now.staged = now.unstaged.split_off(0);
    assert!(named.covers(&now, true));
    assert!(named.covers(
        &WorktreeLoss {
            branch: named.branch.clone(),
            ..WorktreeLoss::default()
        },
        true
    ));

    let more = |change: Change| {
        let mut now = named.clone();
        change(&mut now);
        now
    };
    let new: [(&str, Change); 14] = [
        ("a new file", |l| l.untracked = files(&["two"])),
        ("a conflict", |l| l.conflicted = files(&["two"])),
        ("settings", |l| l.settings = files(&[".env"])),
        ("an ignored file", |l| l.ignored = files(&["photos/"])),
        ("a folder not looked through", |l| {
            l.unread = files(&["data/"]);
        }),
        ("a change git was told not to look at", |l| {
            l.unwatched = files(&["two"]);
        }),
        ("another worktree inside", |l| {
            l.worktrees = files(&["/wt/inner"]);
        }),
        ("the lock", |l| l.locked = true),
        ("a repository inside", |l| l.nested = files(&["lib"])),
        ("an operation", |l| l.operation = OperationKind::Merge),
        ("a commit", |l| l.head = Some("b".to_owned())),
        ("submodules", |l| l.has_submodules = true),
        ("the folder came back", |l| l.missing = true),
        ("a named file that was written since", |l| {
            l.written[0].size += 1;
        }),
    ];
    for (what, change) in new {
        assert!(!named.covers(&more(change), false), "{what}");
    }
    assert!(
        named.covers(&more(|l| l.build = files(&["target/"])), false),
        "build output is made again"
    );
    let mut deleted_since = named.clone();
    deleted_since.written.clear();
    assert!(named.covers(&deleted_since, false));
    // The branch matters only when it goes too.
    let mut other_branch = named.clone();
    other_branch.commits = 0;
    other_branch.branch = Some("other".to_owned());
    assert!(named.covers(&other_branch, false));
    assert!(!named.covers(&other_branch, true));
}

#[test]
fn clean_up_lists_the_missing_ones_and_leaves_locked_ones() {
    let mut w = list(&["/wt/a", "/wt/b", "/wt/c"]);
    w.list[1].missing = Some(Missing::NoFolder);
    w.list[2].missing = Some(Missing::NoFolder);
    w.list[2].locked = true;
    let missing: Vec<Worktree> = w.to_clean_up().cloned().collect();
    assert_eq!(missing.len(), 1);
    let text = clean_up_text(&missing);
    assert_eq!(
        text,
        "Git forgets this worktree; no file is deleted.\n\n/wt/a (the folder isn't \
         there)\n\nThe branch stays. If its \
         disk isn't connected, connect it first. If you moved the folder, run “git worktree \
         repair” in it instead. This can't be undone."
    );
    assert_eq!(clean_up_title(&missing), "Clean up the missing worktree?");
    w.list[2].locked = false;
    let missing: Vec<Worktree> = w.to_clean_up().cloned().collect();
    let text = clean_up_text(&missing);
    assert!(
        text.contains("\n/wt/a (the folder isn't there)\n/wt/b (the folder isn't there)\n"),
        "{text}"
    );
    assert!(text.contains("The branches stay."), "{text}");
    assert!(!text.contains("main folder"), "{text}");
    assert_eq!(clean_up_title(&missing), "Clean up missing worktrees?");
}

#[test]
fn only_what_nothing_brings_back_counts_as_lost() {
    let q = asking(WorktreeLoss {
        build: files(&["target"]),
        has_submodules: true,
        branch: Some("fix".to_owned()),
        branch_commits: 1,
        ..WorktreeLoss::default()
    });
    assert!(!q.loses(), "build output can be made again");
    assert_eq!(q.button(), "Remove worktree");
    let with_branch = RemoveWorktree {
        delete_branch: true,
        ..q.clone()
    };
    assert!(with_branch.loses(), "its commit is only on that branch");
    for loss in [
        WorktreeLoss {
            settings: files(&[".env"]),
            ..WorktreeLoss::default()
        },
        WorktreeLoss {
            ignored: files(&["photos/"]),
            ..WorktreeLoss::default()
        },
        WorktreeLoss {
            commits: 1,
            ..WorktreeLoss::default()
        },
        WorktreeLoss {
            operation: OperationKind::Merge,
            ..WorktreeLoss::default()
        },
    ] {
        assert!(asking(loss).loses());
    }
    let unsaved = RemoveWorktree {
        unsaved: true,
        ..asking(WorktreeLoss::default())
    };
    assert!(unsaved.loses());
}

/// The labels of a menu; the ones that are off with their reason.
fn menu(w: &Worktree) -> Vec<String> {
    w.menu()
        .concat()
        .iter()
        .map(|e| match e.off {
            Some(why) => format!("{} ({why})", e.action.label()),
            None => e.action.label().to_owned(),
        })
        .collect()
}

#[test]
fn the_menu_says_why_an_action_is_off() {
    let mut w = row("/code/login", "feature/login");
    assert_eq!(
        menu(&w),
        [
            "Open",
            "Open in terminal",
            "Reveal in file browser",
            "Copy path",
            "Lock",
            "Remove…"
        ]
    );
    w.is_current = true;
    assert_eq!(menu(&w)[0], "Open (This tab shows it)");
    assert_eq!(
        menu(&w)[5],
        "Remove… (Open another folder of this repository to remove this one)"
    );
    let main = main_row("/code/shop");
    assert_eq!(
        menu(&main)[4..],
        [
            "Lock (The main folder of a repository can't be locked)",
            "Remove… (The main folder of a repository can't be removed)"
        ]
    );
    let mut missing = row("/code/gone", "x");
    missing.missing = Some(Missing::NoFolder);
    assert_eq!(
        menu(&missing),
        [
            "Open (The folder isn't there)",
            "Open in terminal (The folder isn't there)",
            "Reveal in file browser (The folder isn't there)",
            "Copy path",
            "Lock",
            "Clean up…"
        ]
    );
    missing.locked = true;
    assert_eq!(
        menu(&missing)[4..],
        [
            "Unlock",
            "Clean up… (It is locked, so git keeps it. Unlock it first)"
        ]
    );
}

#[test]
fn a_row_says_its_marks_in_words() {
    let mut w = row("/code/login", "feature/login");
    w.changes = Some(3);
    w.locked = true;
    w.lock_reason = Some("on a USB disk".to_owned());
    assert_eq!(
        w.tooltip(),
        "/code/login\nbranch feature/login · 3 changed files · locked: on a USB disk"
    );
    let mut gone = row("/code/gone", "");
    gone.missing = Some(Missing::NoFolder);
    gone.locked = true;
    assert_eq!(
        gone.in_words(),
        "commit 0123456 · locked · missing: the folder isn't there"
    );
    let main = Worktree {
        is_current: true,
        changes: Some(1),
        ..main_row("/code/shop")
    };
    assert_eq!(
        main.in_words(),
        "branch main · main folder · shown in this tab · 1 changed file"
    );
}

#[test]
fn the_repository_is_named_after_its_main_folder() {
    assert_eq!(list(&[]).repository(), Some("shop"));
    for (main, name) in [("/code/shop.git", "shop"), ("/code/shop/.bare", "shop")] {
        let w = Worktrees::new(vec![main_row(main)]);
        assert_eq!(w.repository(), Some(name));
    }
}

fn choice(name: &str, used_by: Option<&str>) -> BranchChoice {
    BranchChoice {
        name: name.to_owned(),
        remote: false,
        used_by: used_by.map(str::to_owned),
    }
}

#[test]
fn the_filter_and_the_arrows_skip_the_branches_that_are_taken() {
    let all = [
        choice("main", Some("shop")),
        choice("feature/Cart", None),
        choice("feature/login", Some("shop-login")),
        choice("fix/tax", None),
    ];
    let shown = matching_branches(&all, " CART ");
    assert_eq!(shown.len(), 1);
    let shown = matching_branches(&all, "");
    let step = |chosen: &str, down| step_branch(&shown, chosen, down);
    assert_eq!(step("", true).as_deref(), Some("feature/Cart"));
    assert_eq!(step("", false).as_deref(), Some("fix/tax"));
    assert_eq!(step("feature/Cart", true).as_deref(), Some("fix/tax"));
    assert_eq!(step("fix/tax", true), None);
    assert_eq!(step("feature/Cart", false), None);
    // The choice follows the filter only when the filter hides it.
    let feature = matching_branches(&all, "feature");
    assert_eq!(chosen_after_filter(&feature, "fix/tax"), "feature/Cart");
    assert_eq!(
        chosen_after_filter(&feature, "feature/Cart"),
        "feature/Cart"
    );
    assert_eq!(chosen_after_filter(&feature, ""), "");
    let taken = matching_branches(&all, "login");
    assert_eq!(chosen_after_filter(&taken, "fix/tax"), "");
}

#[test]
fn cleaning_up_names_the_commits_that_would_be_lost() {
    let missing = |path: &str, loose| Worktree {
        missing: Some(Missing::NoFolder),
        loose_commits: loose,
        ..row(path, "")
    };
    let none = [missing("/wt/a", Some(0))];
    assert!(clean_up_lost(&none).is_empty());
    assert_eq!(with_loose_commits(&none).count(), 0);
    let one = [missing("/wt/a", Some(1))];
    assert_eq!(
        clean_up_lost(&one),
        ["1 commit of a that is on no branch: 0123456"]
    );
    // They have lines of their own, not a place in the text.
    assert!(!clean_up_text(&one).contains("commit"));
    let some = [missing("/wt/b", Some(3)), missing("/wt/c", None)];
    assert_eq!(
        clean_up_lost(&some),
        [
            "3 commits of b that are on no branch, the last one is 0123456",
            "Perhaps commits of c: whether a branch has 0123456 can't be read",
        ]
    );
    assert_eq!(with_loose_commits(&some).count(), 2);
    assert_eq!(kept_branch_name(&some[0], "", &[]), "kept-b");
    assert_eq!(
        kept_branch_name(&some[0], "", &files(&["kept-b", "kept-b-2"])),
        "kept-b-3"
    );
}

#[test]
fn a_folder_that_is_a_link_or_lost_its_connection_says_so() {
    let mut w = row("/code/login", "feature/login");
    w.missing = Some(Missing::Unlinked);
    assert_eq!(
        w.why_not_open(),
        Some("This folder is no longer connected to the repository")
    );
    // The folder is there, so it can still be looked at.
    assert_eq!(
        menu(&w)[1..],
        [
            "Open in terminal",
            "Reveal in file browser",
            "Copy path",
            "Lock",
            "Clean up…"
        ]
    );
    // What is in a link belongs to another worktree: neither removed nor forgotten.
    w.missing = Some(Missing::Link);
    assert!(!w.is_forgettable());
    assert_eq!(
        menu(&w)[5],
        "Remove… (This folder is a link to another worktree)"
    );
}

#[test]
fn from_a_removed_folder_the_others_can_only_be_looked_at() {
    let mut w = list(&["/code/shop-cart", "/code/shop-login"]);
    assert!(
        w.without_own(None).is_none(),
        "the main folder is the project"
    );
    w.list[0].is_current = false;
    w.list[1].is_current = true;
    let own = w.list[1].path.clone();
    let gone = w.without_own(None).unwrap();
    assert_eq!(gone.own_path(), Some(own.as_str()));
    assert!(gone.at(&own).is_none());
    assert_eq!(gone.list.len(), 2);
    let off: Vec<&str> = gone
        .menu("/code/shop-login")
        .into_iter()
        .flatten()
        .filter(|e| e.off == Some(TAB_REMOVED))
        .map(|e| e.action.label())
        .collect();
    assert_eq!(off, ["Lock", "Remove…"]);
    assert_eq!(gone.main_to_open().unwrap().path, w.list[0].path);
    let mut bare = gone;
    bare.list[0].is_bare = true;
    assert!(bare.main_to_open().is_none());
}

#[test]
fn a_branch_that_a_rebase_goes_back_to_is_in_use() {
    let mut w = list(&["/code/shop-login"]);
    w.list[1].branch = None;
    w.list[1].held_branch = Some("main".to_owned());
    w.list[0].branch = Some("other".to_owned());
    let user = w.with_branch("main").unwrap();
    assert_eq!(
        user.in_use("main"),
        "main is being rebased or bisected in the worktree shop-login"
    );
    assert!(
        user.in_words().contains("a rebase or bisect of main"),
        "{}",
        user.in_words()
    );
    let choices = branch_choices(&repo(), &w);
    assert_eq!(
        choices[0].used_by.as_deref(),
        Some("being rebased or bisected in shop-login")
    );
}

#[test]
fn a_name_that_clashes_with_a_group_of_branches_is_named() {
    let mut repo = repo();
    repo.branches[0].name = "feature/login".to_owned();
    let mut f = NewWorktree::at("r1", "feature/login");
    f.folder = "/code/shop-fix".to_owned();
    let mut why = |name: &str| {
        f.name = name.to_owned();
        f.source(&repo, &list(&[]))
            .err()
            .map(|e| e[&WorktreeField::Name].clone())
    };
    assert_eq!(
        why("feature").unwrap(),
        "feature can't be used, because the branch feature/login exists."
    );
    assert_eq!(
        why("feature/login/form").unwrap(),
        "feature/login/form can't be used, because the branch feature/login exists."
    );
    assert_eq!(why("feature/log"), None);
    assert_eq!(why("feature/login-2"), None);
    // The local name of a remote branch too.
    repo.branches[0].name = "topic/one".to_owned();
    f.new_branch = false;
    f.branch = "origin/topic".to_owned();
    let errors = f.source(&repo, &list(&[])).unwrap_err();
    assert_eq!(
        errors[&WorktreeField::Branch],
        "topic can't be used, because the branch topic/one exists."
    );
}

#[test]
fn cleaning_up_a_folder_that_was_cut_off_says_how_to_connect_it() {
    let missing = |path: &str, why| Worktree {
        missing: Some(why),
        ..row(path, "x")
    };
    let cut = missing("/wt/cut", Missing::Unlinked);
    let text = clean_up_text(std::slice::from_ref(&cut));
    assert_eq!(
        text,
        "Git forgets this worktree; no file is deleted.\n\n/wt/cut (the folder is there, but no \
         longer connected)\n\nThe branch stays. The files in cut stay, but git forgets what was \
         staged there. To connect it again, run “git worktree repair” in the main folder \
         instead. This can't be undone."
    );
    let text = clean_up_text(&[missing("/wt/gone", Missing::NoFolder), cut]);
    assert!(text.contains("connect it first"), "{text}");
    assert!(text.contains("The files in cut stay"), "{text}");
}

fn set_aside(names: &[&str]) -> SetAside {
    SetAside {
        commit: format!("c-{}", names.join("-")),
        files: files(names),
    }
}

#[test]
fn changes_that_git_set_aside_are_lost_files() {
    let loss = WorktreeLoss {
        operation: OperationKind::Rebase,
        set_aside: vec![set_aside(&["cart.txt", "tax.txt"])],
        ..WorktreeLoss::default()
    };
    let q = asking(loss.clone());
    assert_eq!(
        q.lost(),
        [
            "2 changed files that the rebase set aside: cart.txt, tax.txt",
            "The rebase in progress"
        ]
    );
    assert!(q.loses());
    assert_eq!(q.button(), "Lose the changes and remove");
    // They are not in the folder: git removes it without force.
    assert!(!loss.needs_force());
    let before = WorktreeLoss {
        set_aside: Vec::new(),
        ..loss.clone()
    };
    assert!(loss.covers(&before, false));
    assert!(!before.covers(&loss, false));
    // Without its folder nobody knows which operation it was.
    let missing = asking(WorktreeLoss {
        missing: true,
        operation: OperationKind::None,
        ..loss
    });
    assert_eq!(
        missing.lost(),
        ["2 changed files that git set aside: cart.txt, tax.txt"]
    );
}

#[test]
fn cleaning_up_names_the_changes_that_git_set_aside() {
    let mut w = Worktree {
        missing: Some(Missing::NoFolder),
        loose_commits: Some(0),
        set_aside: vec![set_aside(&["cart.txt"])],
        ..row("/wt/a", "")
    };
    assert_eq!(
        clean_up_lost(std::slice::from_ref(&w)),
        ["1 changed file of a that git set aside: cart.txt"]
    );
    assert_eq!(clean_up_loses(std::slice::from_ref(&w)), Some("changes"));
    w.loose_commits = Some(1);
    assert_eq!(
        clean_up_loses(std::slice::from_ref(&w)),
        Some("commits and changes")
    );
    w.set_aside.clear();
    w.loose_commits = Some(0);
    assert_eq!(clean_up_loses(std::slice::from_ref(&w)), None);
    w.set_aside_unread = true;
    assert_eq!(
        clean_up_lost(std::slice::from_ref(&w)),
        ["Perhaps changes of a that git set aside: they can't be read"]
    );
}

#[test]
fn git_settings_of_one_worktree_are_named() {
    let own = WorktreeLoss {
        own_config: true,
        ..WorktreeLoss::default()
    };
    let q = asking(own.clone());
    assert_eq!(q.lost(), ["Git settings of this worktree only"]);
    assert!(q.loses());
    assert!(!WorktreeLoss::default().covers(&own, false));
}

#[test]
fn a_folder_of_another_repository_or_without_permission_stays() {
    for (why, words) in [
        (
            Missing::Foreign,
            "This folder belongs to another repository now",
        ),
        (Missing::Unreadable, "This folder can't be read"),
    ] {
        let mut w = row("/code/login", "feature/login");
        w.missing = Some(why);
        assert!(!w.is_forgettable());
        assert_eq!(w.why_not_open(), Some(words));
        assert_eq!(w.why_not_remove(), Some(words));
    }
}

#[test]
fn a_worktree_in_another_folder_is_moved_and_not_removed() {
    let before = Worktrees::new(vec![
        main_row("/code/shop"),
        row("/code/a", "topic"),
        row("/code/b", "fix"),
        row("/code/c", ""),
    ]);
    let now = Worktrees::new(vec![
        main_row("/code/shop"),
        row("/code/moved", "topic"),
        row("/code/other", "new"),
        row("/code/loose", ""),
    ]);
    let gone = now.gone_since(&before);
    let words: Vec<String> = gone.iter().map(Worktree::removed_words).collect();
    assert_eq!(
        words,
        [
            "The worktree a is now in /code/moved",
            "The worktree b was removed",
            "The worktree c is now in /code/loose",
        ]
    );
}
