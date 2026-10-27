use gitaverse_ui_model::demo::{merge_blocks, short_sha};
use gitaverse_ui_model::merge::{ConflictSide, no_choices, take_all};
use gitaverse_ui_model::{ConflictId, MergeBlock};

use super::*;

#[test]
fn the_base_pane_shows_only_on_request() {
    assert_eq!(panes(false), [Pane::Current, Pane::Incoming]);
    assert_eq!(panes(true), [Pane::Current, Pane::Base, Pane::Incoming]);
}

#[test]
fn panes_are_titled_with_their_branch_and_sha() {
    assert_eq!(Pane::Current.title(), "Current");
    assert_eq!(Pane::Current.sub(), "main · 41c08e2");
    assert_eq!(Pane::Base.title(), "Base");
    assert_eq!(
        Pane::Base.sub(),
        format!("merge-base · {}", short_sha("c12"))
    );
    assert_eq!(Pane::Incoming.title(), "Incoming");
    assert_eq!(
        Pane::Incoming.sub(),
        format!("fix/crlf-diff · {}", short_sha("c26"))
    );
    assert_eq!(Pane::Base.side(), None);
    assert_eq!(Pane::Current.side(), Some(ConflictSide::Current));
    assert_eq!(Pane::Incoming.as_str(), "inc");
}

#[test]
fn each_pane_shows_its_side_of_a_conflict() {
    let blocks = merge_blocks();
    let Some(conflict) = blocks
        .iter()
        .find(|b| matches!(b, MergeBlock::Conflict { .. }))
    else {
        panic!("the demo merge has conflicts")
    };
    let MergeBlock::Conflict { base, cur, inc, .. } = conflict else {
        unreachable!()
    };
    assert_eq!(Pane::Current.lines(conflict), cur.as_slice());
    assert_eq!(Pane::Base.lines(conflict), base.as_slice());
    assert_eq!(Pane::Incoming.lines(conflict), inc.as_slice());
    let ctx = &blocks[0];
    assert_eq!(Pane::Base.lines(ctx), Pane::Current.lines(ctx));
}

#[test]
fn the_status_counts_unresolved_conflicts() {
    assert_eq!(status_label(2, 2), "2 of 2 conflicts unresolved");
    assert_eq!(status_label(1, 2), "1 of 2 conflicts unresolved");
    assert_eq!(status_label(0, 2), "All conflicts resolved");
    assert_eq!(conflict_count(&merge_blocks()), 2);
}

#[test]
fn checkboxes_are_named_by_side_and_conflict() {
    assert_eq!(take_label(ConflictSide::Current), "Take main");
    assert_eq!(take_label(ConflictSide::Incoming), "Take fix/crlf-diff");
    assert_eq!(
        conflict_label(ConflictSide::Current, 1, 2),
        "Take main · conflict 1 of 2"
    );
    assert_eq!(
        conflict_label(ConflictSide::Incoming, 2, 2),
        "Take fix/crlf-diff · conflict 2 of 2"
    );
    assert_eq!(
        check_id(ConflictSide::Current, ConflictId::H1),
        "merge-check-cur-h1"
    );
    assert_eq!(
        check_id(ConflictSide::Incoming, ConflictId::H2),
        "merge-check-inc-h2"
    );
}

#[test]
fn toggling_flips_one_side_of_one_conflict() {
    let none = no_choices();
    let one = toggled(&none, ConflictId::H1, ConflictSide::Current);
    assert!(is_taken(&one, ConflictId::H1, ConflictSide::Current));
    assert!(!is_taken(&one, ConflictId::H1, ConflictSide::Incoming));
    assert!(!is_taken(&one, ConflictId::H2, ConflictSide::Current));
    let both = toggled(&one, ConflictId::H1, ConflictSide::Incoming);
    assert!(is_taken(&both, ConflictId::H1, ConflictSide::Incoming));
    let back = toggled(&both, ConflictId::H1, ConflictSide::Current);
    assert!(!is_taken(&back, ConflictId::H1, ConflictSide::Current));
    let all = take_all(ConflictSide::Incoming);
    assert!(is_taken(&all, ConflictId::H2, ConflictSide::Incoming));
    // A missing entry counts as nothing chosen.
    assert!(!is_taken(
        &MergeChoices::new(),
        ConflictId::H1,
        ConflictSide::Current
    ));
    let fresh = toggled(&MergeChoices::new(), ConflictId::H2, ConflictSide::Incoming);
    assert!(is_taken(&fresh, ConflictId::H2, ConflictSide::Incoming));
}
