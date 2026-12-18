//! The Since choice (ui-spec.md section 8): its words, its menu, the default, the revision each
//! choice reads, the comparison and the outline's status chips.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::*;
use crate::architecture::tests::{ctr, model, view_of};
use crate::architecture::{ArchDocument, ArchView, ContainerKind, Override, Status};

fn commit(oid: &str, time_ms: i64) -> ArchCommit {
    ArchCommit {
        oid: oid.to_owned(),
        time_ms,
        summary: "a commit".to_owned(),
    }
}

/// The commits of a repository with 50 commits that is 40 days old, and two tags.
fn baselines() -> ArchBaselines {
    ArchBaselines {
        head: Some(commit("head0000", 1_000)),
        commits_ago: [(10, commit("ten00000", 900)), (50, commit("fifty000", 500))]
            .into_iter()
            .collect(),
        days_ago: [(7, commit("week0000", 800)), (30, commit("month000", 600))]
            .into_iter()
            .collect(),
        tags: vec![
            ArchTag {
                name: "v1.4.0".to_owned(),
                commit: commit("tag14000", 700),
            },
            ArchTag {
                name: "v1.3.2".to_owned(),
                commit: commit("tag13200", 400),
            },
        ],
    }
}

fn view() -> ArchView {
    let mut v = view_of(model(|m| {
        m.containers = vec![ctr("api", ContainerKind::Api)];
    }));
    v.repository = true;
    v
}

#[test]
fn every_choice_has_its_words() {
    for (since, text) in [
        (Since::Nothing, "nothing"),
        (Since::Saved, "the saved model"),
        (Since::LastCommit, "the last commit"),
        (Since::CommitsAgo(10), "10 commits ago"),
        (Since::CommitsAgo(1), "1 commit ago"),
        (Since::DaysAgo(30), "30 days ago"),
        (Since::DaysAgo(1), "1 day ago"),
        (Since::Tag("v1.4.0".to_owned()), "v1.4.0"),
        (Since::Rev("abc1234".to_owned()), "abc1234"),
    ] {
        assert_eq!(since_text(&since), text);
    }
    let three = [Status::New, Status::Changed, Status::Removed];
    assert_eq!(three.map(status_word), ["NEW", "CHANGED", "REMOVED"]);
    assert_eq!(three.map(status_icon), ["add", "difference", "remove"]);
    assert_eq!(three.map(link_prefix), ["+ ", "~ ", "− "]);
    assert_eq!(
        status_sentence(Status::New, "30 days ago"),
        "new since 30 days ago"
    );
    assert_eq!(
        status_sentence(Status::Removed, "v1.4.0"),
        "removed since v1.4.0"
    );
    assert_eq!(status_sentence(Status::Unchanged, "v1.4.0"), "");
    assert_eq!(status_word(Status::Unchanged), "");
}

#[test]
fn the_default_is_the_saved_model_then_30_days_then_nothing() {
    assert_eq!(resolve_auto(true, Some(&baselines())), Since::Saved);
    assert_eq!(resolve_auto(true, None), Since::Saved);
    assert_eq!(resolve_auto(false, Some(&baselines())), Since::DaysAgo(30));
    let mut young = baselines();
    young.days_ago.remove(&30);
    assert_eq!(resolve_auto(false, Some(&young)), Since::Nothing);
    assert_eq!(resolve_auto(false, None), Since::Nothing);
}

#[test]
fn each_choice_reads_its_revision() {
    let b = baselines();
    assert_eq!(rev_of(&Since::Nothing, Some(&b)), Ok(None));
    assert_eq!(rev_of(&Since::Saved, Some(&b)), Ok(None));
    assert_eq!(
        rev_of(&Since::LastCommit, Some(&b)),
        Ok(Some("HEAD".to_owned()))
    );
    assert_eq!(
        rev_of(&Since::CommitsAgo(10), None),
        Ok(Some("HEAD~10".to_owned()))
    );
    assert_eq!(
        rev_of(&Since::DaysAgo(30), Some(&b)),
        Ok(Some("month000".to_owned()))
    );
    assert_eq!(
        rev_of(&Since::DaysAgo(90), Some(&b)),
        Err(NO_COMMIT_THAT_OLD)
    );
    assert_eq!(rev_of(&Since::DaysAgo(7), None), Err(NO_COMMIT_THAT_OLD));
    assert_eq!(
        rev_of(&Since::Tag("v1.4.0".to_owned()), Some(&b)),
        Ok(Some("tag14000".to_owned()))
    );
    // A tag the menu does not list is read by its name.
    assert_eq!(
        rev_of(&Since::Tag("v0.1".to_owned()), Some(&b)),
        Ok(Some("v0.1".to_owned()))
    );
    assert_eq!(
        rev_of(&Since::Rev("  main~3 ".to_owned()), None),
        Ok(Some("main~3".to_owned()))
    );
    assert_eq!(
        NO_COMMIT_THAT_OLD,
        "This repository has no commit that old."
    );
}

fn labels(menu: &[SinceMenuItem]) -> Vec<String> {
    menu.iter()
        .map(|i| match i {
            SinceMenuItem::Choice(c) => {
                let mut s = c.label.clone();
                if c.chosen {
                    s.insert_str(0, "● ");
                }
                if !c.available {
                    s.push_str(" (unavailable)");
                }
                s
            }
            SinceMenuItem::Separator => "────".to_owned(),
            SinceMenuItem::Heading(h) => format!("{h}:"),
            SinceMenuItem::Field { label, chosen, .. } => {
                format!("{}{label}", if *chosen { "● " } else { "" })
            }
        })
        .collect()
}

#[test]
fn the_menu_lists_the_choices_in_order_with_what_is_chosen_and_unavailable() {
    let mut v = view();
    v.baselines = Some(Arc::new(baselines()));
    v.since = Since::DaysAgo(30);
    assert_eq!(
        labels(&since_menu(&v)),
        [
            "Last commit",
            "10 commits ago",
            "50 commits ago",
            "7 days ago",
            "● 30 days ago",
            "90 days ago (unavailable)",
            "────",
            "Tags:",
            "v1.4.0",
            "v1.3.2",
            "────",
            "A commit or tag…",
            "Nothing (hide changes)",
        ]
    );
    let detail = since_menu(&v).into_iter().find_map(|i| match i {
        SinceMenuItem::Choice(c) if c.since == Since::LastCommit => c.detail,
        _ => None,
    });
    assert_eq!(detail, Some("uncommitted changes only"));
    // With a saved model it comes first; a typed revision marks the field.
    v.saved_document = Some(Arc::new(ArchDocument::new(
        v.model.as_deref().unwrap().clone(),
    )));
    v.since = Since::Rev("abc1234".to_owned());
    let menu = since_menu(&v);
    assert_eq!(labels(&menu)[0], "Last saved model");
    assert!(menu.contains(&SinceMenuItem::Field {
        label: REV_FIELD,
        chosen: true,
        text: "abc1234".to_owned(),
    }));
    // Before the history is read the commits are unavailable and there are no tags.
    let mut v = view();
    v.since = Since::Nothing;
    assert_eq!(
        labels(&since_menu(&v)),
        [
            "Last commit",
            "10 commits ago (unavailable)",
            "50 commits ago (unavailable)",
            "7 days ago (unavailable)",
            "30 days ago (unavailable)",
            "90 days ago (unavailable)",
            "────",
            "A commit or tag…",
            "● Nothing (hide changes)",
        ]
    );
}

#[test]
fn a_folder_without_a_repository_offers_the_saved_model_and_nothing() {
    let mut v = view();
    v.repository = false;
    assert_eq!(labels(&since_menu(&v)), ["Nothing (hide changes)"]);
    v.saved_document = Some(Arc::new(ArchDocument::new(
        v.model.as_deref().unwrap().clone(),
    )));
    v.since = Since::Saved;
    assert_eq!(
        labels(&since_menu(&v)),
        ["● Last saved model", "Nothing (hide changes)"]
    );
}

fn shop() -> ArchView {
    let mut api = ctr("api", ContainerKind::Api);
    api.image = Some(Arc::from("api:2"));
    view_of(model(|m| {
        m.containers = vec![api, ctr("worker", ContainerKind::Worker)];
    }))
}

/// `v` compared with a baseline that lacks worker, holds old and an older api image.
fn compared(mut v: ArchView, label: &str) -> ArchView {
    let base = model(|m| {
        let mut api = ctr("api", ContainerKind::Api);
        api.image = Some(Arc::from("api:1"));
        m.containers = vec![api, ctr("old", ContainerKind::Worker)];
    });
    let (d, merged) = compare(&base, &v.overrides, v.model.as_deref().unwrap());
    v.diff = Some(Arc::new(d));
    v.merged = Some(Arc::new(merged));
    v.diff_label = Some(label.to_owned());
    v.baseline = BaselineState::Ready {
        label: label.to_owned(),
        oid: Some("c0ffee1234".to_owned()),
        time_ms: Some(0),
    };
    v.since = Since::DaysAgo(30);
    v
}

#[test]
fn the_button_says_the_choice_and_what_it_found() {
    let mut v = compared(shop(), "30 days ago");
    assert_eq!(since_label(&v), "Since: 30 days ago · 3 changes");
    assert_eq!(
        since_sentence(&v),
        "Since 30 days ago: 1 new, 1 changed, 1 removed."
    );
    v.baseline = BaselineState::Loading;
    assert_eq!(since_label(&v), "Since: 30 days ago…");
    v.baseline = BaselineState::Unavailable(NO_COMMIT_THAT_OLD.to_owned());
    assert_eq!(since_label(&v), "Since: 30 days ago (not available)");
    assert_eq!(since_sentence(&v), NO_COMMIT_THAT_OLD);
    // A comparison where nothing changed.
    let mut same = shop();
    let base = same.model.as_deref().unwrap().clone();
    let (d, merged) = compare(&base, &BTreeMap::new(), &base);
    same.diff = Some(Arc::new(d));
    same.merged = Some(Arc::new(merged));
    same.diff_label = Some("30 days ago".to_owned());
    same.since = Since::DaysAgo(30);
    same.baseline = BaselineState::Ready {
        label: "30 days ago".to_owned(),
        oid: None,
        time_ms: None,
    };
    assert_eq!(since_label(&same), "Since: 30 days ago · no changes");
    assert_eq!(since_sentence(&same), "Nothing changed since 30 days ago.");
    // One change.
    let one = model(|m| {
        let mut api = ctr("api", ContainerKind::Api);
        api.image = Some(Arc::from("api:1"));
        m.containers = vec![api, ctr("worker", ContainerKind::Worker)];
    });
    let (d, _) = compare(&one, &BTreeMap::new(), same.model.as_deref().unwrap());
    same.diff = Some(Arc::new(d));
    assert_eq!(since_label(&same), "Since: 30 days ago · 1 change");
    // Nothing, and the default not decided yet.
    let mut v = shop();
    v.since = Since::Nothing;
    assert_eq!(since_label(&v), "Since: nothing");
    assert_eq!(since_sentence(&v), "Changes hidden.");
    assert_eq!(since_label(&shop()), "Since…");
}

/// Checks that the two parts of the label join into it and that the tail is what must stay.
fn parts_of(v: &ArchView, head: &str, tail: &str) {
    let (h, t) = since_parts(v);
    assert_eq!((h.as_str(), t.as_str()), (head, tail));
    assert_eq!(h + &t, since_label(v));
}

#[test]
fn the_label_has_a_head_that_may_be_cut_and_a_tail_that_is_never_cut() {
    let mut v = compared(shop(), "30 days ago");
    parts_of(&v, "Since: 30 days ago", " · 3 changes");
    v.baseline = BaselineState::Loading;
    parts_of(&v, "Since: 30 days ago", "…");
    v.baseline = BaselineState::Unavailable(NO_COMMIT_THAT_OLD.to_owned());
    parts_of(&v, "Since: 30 days ago", " (not available)");
    // A comparison where nothing changed, and one with a single change.
    let mut same = shop();
    let base = same.model.as_deref().unwrap().clone();
    let (d, merged) = compare(&base, &BTreeMap::new(), &base);
    same.diff = Some(Arc::new(d));
    same.merged = Some(Arc::new(merged));
    same.diff_label = Some("30 days ago".to_owned());
    same.since = Since::DaysAgo(30);
    same.baseline = BaselineState::Ready {
        label: "30 days ago".to_owned(),
        oid: None,
        time_ms: None,
    };
    parts_of(&same, "Since: 30 days ago", " · no changes");
    let one = model(|m| {
        let mut api = ctr("api", ContainerKind::Api);
        api.image = Some(Arc::from("api:1"));
        m.containers = vec![api, ctr("worker", ContainerKind::Worker)];
    });
    let (d, _) = compare(&one, &BTreeMap::new(), same.model.as_deref().unwrap());
    same.diff = Some(Arc::new(d));
    parts_of(&same, "Since: 30 days ago", " · 1 change");
    // A long tag: the whole name is in the head.
    same.since = Since::Tag("v".repeat(80));
    parts_of(&same, &format!("Since: {}", "v".repeat(80)), " · 1 change");
    // Nothing, and the default not decided yet.
    let mut v = shop();
    v.since = Since::Nothing;
    parts_of(&v, "Since: nothing", "");
    parts_of(&shop(), "Since", "…");
}

#[test]
fn the_corrections_apply_to_both_sides() {
    // The user renamed api; the baseline (read before) still has its old name.
    let v = shop();
    let api = v.model.as_deref().unwrap().containers[0].id.clone();
    let overrides: BTreeMap<_, _> = [(
        api.clone(),
        Override {
            name: Some(Arc::from("gateway")),
            ..Override::default()
        },
    )]
    .into_iter()
    .collect();
    let base = v.model.as_deref().unwrap().clone();
    let (shown, _) = gitaverse_arch_model::apply_overrides(&base, &overrides);
    let (d, _) = compare(&base, &overrides, &shown);
    assert_eq!(d.status_of(&api), Some(Status::Unchanged));
    assert!(d.is_unchanged());
    // Without them on the baseline, the rename would read as a change.
    let (d, _) = compare(&base, &BTreeMap::new(), &shown);
    assert_eq!(d.status_of(&api), Some(Status::Changed));
}

#[test]
fn counts_and_chips_count_parts_not_links() {
    let mut v = compared(shop(), "30 days ago");
    let d = v.diff.clone().unwrap();
    let c = part_counts(&d);
    assert_eq!((c.new, c.changed, c.removed), (1, 1, 1));
    assert_eq!(counts_line(c), "1 new · 1 changed · 1 removed");
    v.status_filter = StatusFilter::Changed;
    let chips = status_chips(&v);
    let labels: Vec<&str> = chips.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["All", "New 1", "Changed 1", "Removed 1"]);
    assert_eq!(
        chips.iter().map(|c| c.pressed).collect::<Vec<_>>(),
        [false, false, true, false]
    );
    assert_eq!(chips[1].icon, Some("add"));
    assert_eq!(chips[1].name, "New, 1 part, show only these");
    assert_eq!(chips[0].count, None);
    // Without a baseline there are no chips.
    assert_eq!(status_chips(&shop()), []);
}

#[test]
fn a_typed_whole_commit_id_reads_as_seven_characters_and_is_read_whole() {
    let sha1 = "9f1c2ab0123456789abcdef0123456789abcdef0";
    let sha256 = format!("a1b2c3d{}", "0123456789abcdef".repeat(4).get(..57).unwrap());
    assert_eq!((sha1.len(), sha256.len()), (40, 64));
    assert_eq!(since_text(&Since::Rev(sha1.to_owned())), "9f1c2ab");
    assert_eq!(since_text(&Since::Rev(sha256.clone())), "a1b2c3d");
    // Typed with spaces around it, it is still a commit id.
    assert_eq!(since_text(&Since::Rev(format!(" {sha1} "))), "9f1c2ab");
    // Any other revision reads as typed.
    assert_eq!(since_text(&Since::Rev("v2".to_owned())), "v2");
    assert_eq!(since_text(&Since::Rev("main~3".to_owned())), "main~3");
    // 39 hexadecimal characters are not a whole id.
    let short = &sha1[..39];
    assert_eq!(since_text(&Since::Rev(short.to_owned())), short);
    // The revision read keeps the whole id.
    assert_eq!(
        rev_of(&Since::Rev(sha1.to_owned()), None),
        Ok(Some(sha1.to_owned()))
    );
    assert_eq!(rev_of(&Since::Rev(sha256.clone()), None), Ok(Some(sha256)));
}

#[test]
fn dates_and_commits_read_short() {
    assert_eq!(short_oid("9f1c2ab0123456789"), "9f1c2ab");
    assert_eq!(short_oid("abc"), "abc");
    assert_eq!(
        day_text(crate::demo::utc_millis(2026, 11, 9, 15, 0)),
        "9 Nov 2026"
    );
}

// ------------------------------------------------------------------ the button's tooltip

/// `v` on `diagram`, laid out as the store lays it out.
fn on(mut v: ArchView, diagram: crate::architecture::Diagram) -> ArchView {
    v.diagram = diagram;
    v.layout = crate::architecture::arch_layout_of(&v, 0).map(Arc::new);
    v
}

#[test]
fn the_tooltip_says_how_many_changes_in_all_diagrams_and_how_many_this_one_shows() {
    use crate::architecture::Diagram;
    // Three changes in all; the Containers diagram draws the new worker, the changed api and the
    // removed old worker.
    let v = on(compared(shop(), "30 days ago"), Diagram::Containers);
    let shown = crate::architecture::status_counts(v.layout.as_deref().unwrap());
    assert_eq!(shown.badged(), 3);
    assert_eq!(
        since_tooltip(&v).as_deref(),
        Some("3 changes in all diagrams; this one shows 3")
    );
    // Show removed off: the removed part wears no badge, and the legend still counts it.
    let mut hidden = compared(shop(), "30 days ago");
    hidden.show_removed = false;
    let hidden = on(hidden, Diagram::Containers);
    let counts = crate::architecture::status_counts(hidden.layout.as_deref().unwrap());
    assert_eq!((counts.new, counts.changed, counts.removed), (1, 1, 1));
    assert_eq!(
        since_tooltip(&hidden).as_deref(),
        Some("3 changes in all diagrams; this one shows 2")
    );
}

#[test]
fn the_tooltip_on_a_diagram_that_shows_no_change_says_none() {
    use crate::architecture::Diagram;
    // The Data diagram draws no entity of this model.
    let v = on(compared(shop(), "30 days ago"), Diagram::Data);
    assert_eq!(
        since_tooltip(&v).as_deref(),
        Some("3 changes in all diagrams; this one shows none")
    );
}

#[test]
fn the_tooltip_on_the_overview_and_flows_says_only_the_whole_count() {
    use crate::architecture::Diagram;
    for d in [Diagram::Overview, Diagram::Flows] {
        let v = on(compared(shop(), "30 days ago"), d);
        assert!(v.layout.is_none());
        assert_eq!(
            since_tooltip(&v).as_deref(),
            Some("3 changes in all diagrams"),
            "{d:?}"
        );
    }
}

#[test]
fn the_tooltip_with_one_change_says_change() {
    use crate::architecture::Diagram;
    let mut v = shop();
    let base = model(|m| {
        let mut api = ctr("api", ContainerKind::Api);
        api.image = Some(Arc::from("api:1"));
        m.containers = vec![api, ctr("worker", ContainerKind::Worker)];
    });
    let (d, merged) = compare(&base, &BTreeMap::new(), v.model.as_deref().unwrap());
    v.diff = Some(Arc::new(d));
    v.merged = Some(Arc::new(merged));
    v.diff_label = Some("7 days ago".to_owned());
    v.since = Since::DaysAgo(7);
    v.baseline = BaselineState::Ready {
        label: "7 days ago".to_owned(),
        oid: Some("c0ffee1234".to_owned()),
        time_ms: Some(0),
    };
    let v = on(v, Diagram::Containers);
    assert_eq!(
        since_tooltip(&v).as_deref(),
        Some("1 change in all diagrams; this one shows 1")
    );
}

#[test]
fn there_is_no_tooltip_while_the_button_shows_no_count() {
    use crate::architecture::Diagram;
    // No baseline, the default undecided, reading, not available.
    assert_eq!(since_tooltip(&shop()), None);
    let mut v = shop();
    v.since = Since::Nothing;
    assert_eq!(since_tooltip(&v), None);
    let mut v = on(compared(shop(), "30 days ago"), Diagram::Containers);
    v.baseline = BaselineState::Loading;
    assert_eq!(since_tooltip(&v), None);
    v.baseline = BaselineState::Unavailable(NO_COMMIT_THAT_OLD.to_owned());
    assert_eq!(since_tooltip(&v), None);
    // Nothing changed.
    let mut same = shop();
    let base = same.model.as_deref().unwrap().clone();
    let (d, merged) = compare(&base, &BTreeMap::new(), &base);
    same.diff = Some(Arc::new(d));
    same.merged = Some(Arc::new(merged));
    same.diff_label = Some("30 days ago".to_owned());
    same.since = Since::DaysAgo(30);
    same.baseline = BaselineState::Ready {
        label: "30 days ago".to_owned(),
        oid: None,
        time_ms: None,
    };
    assert_eq!(since_label(&same), "Since: 30 days ago · no changes");
    assert_eq!(since_tooltip(&on(same, Diagram::Containers)), None);
}
