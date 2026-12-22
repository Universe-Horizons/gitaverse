use gitaverse_ui_model::demo::{DEMO_NOW, lane, utc_millis};
use gitaverse_ui_model::test_support::oid;
use gitaverse_ui_model::{Churn, FileArea, FileStatus, SelectedFile};

use super::*;
use crate::test_util::{Fixture, demo, shop};

fn change(p: &str) -> FileChange {
    FileChange {
        p: p.to_owned(),
        s: FileStatus::Modified,
    }
}

#[test]
fn the_mode_follows_the_selection_the_rebase_and_the_pull_request() {
    let mut s = demo();
    assert_eq!(right_mode(&s).0, RightMode::Wip);
    let id = s.commits[3].id.clone();
    s.sel = Selection::Commit(id.clone());
    let (mode, c) = right_mode(&s);
    assert_eq!(mode, RightMode::Commit);
    assert_eq!(c.map(|c| c.id.as_str()), Some(id.as_str()));
    s.sel = Selection::Commit("gone".to_owned());
    assert_eq!(right_mode(&s).0, RightMode::Wip);
    s.rp = RightPanelMode::PullRequest;
    assert_eq!(right_mode(&s).0, RightMode::PullRequest);

    let f = Fixture::new(None);
    f.store.rebase_onto(lane::CRLF, lane::MAIN);
    f.advance(1000);
    f.store.select_wip();
    assert_eq!(right_mode(&f.state()).0, RightMode::Conflict);
}

#[test]
fn signatures_are_real_or_the_demo_pattern() {
    let s = demo();
    let mut c = s.commits[0].clone();
    let pattern = !hash(&c.id).is_multiple_of(3);
    assert_eq!(is_signed(&c), pattern);
    c.signed = Some(!pattern);
    assert_eq!(is_signed(&c), !pattern);
    let real = Commit {
        id: oid(4),
        ..Commit::default()
    };
    assert!(!is_signed(&real));
}

#[test]
fn the_star_is_between_12_and_48_pixels() {
    for c in &demo().commits {
        let px = star_px(c, SizeBy::Lines);
        assert!((12.0..=30.0).contains(&px), "{px}");
    }
    let merge = Commit {
        parents: vec!["a".to_owned(), "b".to_owned()],
        ..Commit::default()
    };
    assert!((star_px(&merge, SizeBy::Uniform) - 12.0).abs() < f64::EPSILON);
    let sized = |lines: u64| {
        let c = Commit {
            churn: Some(Churn {
                add: lines,
                del: 0,
                files: 1,
            }),
            ..Commit::default()
        };
        star_px(&c, SizeBy::Lines)
    };
    assert!(sized(10) < sized(1_000) && sized(1_000) < sized(20_000));
}

#[test]
fn files_group_by_directory_in_sorted_order() {
    let files = [
        change("src/b.ts"),
        change("README.md"),
        change("src/a.ts"),
        change("docs/x.md"),
    ];
    let groups = file_groups(&files);
    let dirs: Vec<_> = groups.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(dirs, ["./", "docs/", "src/"]);
    let src: Vec<_> = groups[2].1.iter().map(|f| f.p.as_str()).collect();
    assert_eq!(src, ["src/b.ts", "src/a.ts"]);
    assert_eq!(dir_of("a/b/c.ts"), "a/b/");
    assert_eq!(file_name("a/b/c.ts"), "c.ts");
    assert_eq!(file_name("c.ts"), "c.ts");
    assert_eq!(changed_files_label(1), "1 changed file");
    assert_eq!(changed_files_label(3), "3 changed files");
}

#[test]
fn the_author_line_is_relative_and_absolute() {
    let c = Commit {
        ts: utc_millis(2026, 10, 19, 14, 2),
        ..Commit::default()
    };
    assert_eq!(
        authored_line(&c, DEMO_NOW, 0),
        "authored 3 days ago · Oct 19, 2026 · 14:02"
    );
    assert_eq!(
        authored_line(&c, DEMO_NOW, 60),
        "authored 3 days ago · Oct 19, 2026 · 15:02"
    );
}

#[test]
fn restoring_a_file_is_simulated_in_the_demo_only() {
    let s = demo();
    let c = s.commits[2].clone();
    let (msg, icon, undo) = restore_message(&s, &c, &change("src/a.ts"));
    assert_eq!(msg, format!("Restored src/a.ts from {}", short_sha(&c.id)));
    assert_eq!(icon, None);
    assert!(undo);
    let f = shop(None);
    let (msg, icon, undo) = restore_message(&f.state(), &c, &change("src/a.ts"));
    assert_eq!(msg, "Restoring a file from a commit isn't connected yet.");
    assert_eq!(icon, Some("construction"));
    assert!(!undo);
}

#[test]
fn the_selected_file_is_highlighted_on_its_side_only() {
    let mut s = demo();
    let f = s.wip[0].clone();
    s.sel_file = None;
    assert!(!wip_file_selected(&s, &f, false));
    s.sel_file = Some(SelectedFile {
        p: f.p.clone(),
        s: f.s,
        src: FileSource::Wip,
        area: None,
    });
    assert!(wip_file_selected(&s, &f, false));
    assert!(!wip_file_selected(&s, &f, true));
    s.sel_file = Some(SelectedFile {
        area: Some(FileArea::Staged),
        ..s.sel_file.clone().unwrap()
    });
    assert!(wip_file_selected(&s, &f, true));
    assert!(!commit_file_selected(&s, &change(&f.p)));
    s.sel_file = Some(SelectedFile {
        src: FileSource::Commit,
        area: None,
        ..s.sel_file.clone().unwrap()
    });
    assert!(commit_file_selected(&s, &change(&f.p)));
}

#[test]
fn the_summary_counter_counts_like_typescript() {
    assert_eq!(summary_counter("Rank palette results"), "20 / 72");
    // An emoji is two UTF-16 units, as `String.length` counted it.
    assert_eq!(summary_len("ok 🚀"), 5);
    assert_eq!(summary_tone(50), SummaryTone::Fine);
    assert_eq!(summary_tone(51), SummaryTone::Long);
    assert_eq!(summary_tone(72), SummaryTone::Long);
    assert_eq!(summary_tone(73), SummaryTone::TooLong);
    assert!((guide_fraction(36) - 0.5).abs() < 1e-6);
    assert!((guide_fraction(200) - 1.0).abs() < 1e-6);
}

#[test]
fn the_commit_button_counts_staged_files() {
    let mut s = demo();
    // The demo starts with two files staged (one of them partially).
    assert_eq!(commit_label(&s), "Commit 2 files");
    assert_eq!(staged(&s.wip).len(), 2);
    assert_eq!(
        unstaged(&s.wip).len() + staged(&s.wip).len() - s.wip.len(),
        1
    );
    s.wip.retain(|f| f.st == StageState::Unstaged);
    s.wip[0].st = StageState::Staged;
    assert_eq!(commit_label(&s), "Commit 1 file");
    s.amend = true;
    assert_eq!(commit_label(&s), "Amend commit");
}

#[test]
fn amending_warns_when_head_is_pushed() {
    let mut s = demo();
    let head = head_of(&s.commits, s.head).unwrap().id.clone();
    s.lanes[s.head].remote = Some(head);
    assert!(is_published(&s));
    assert_eq!(
        amend_notice(true),
        "HEAD is pushed — amending will need a force push (with lease)"
    );
    s.lanes[s.head].remote = None;
    assert!(!is_published(&s));
    assert_eq!(
        amend_notice(false),
        "HEAD is not pushed yet — safe to amend"
    );
    s.head = 99;
    assert!(!is_published(&s));
}
