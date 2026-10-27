//! `apps/desktop/src/model/model.test.ts`, `describe('merge tool')`.

use super::*;
use crate::demo::merge_blocks;

fn choices(h1: (bool, bool), h2: (bool, bool)) -> MergeChoices {
    [
        (ConflictId::H1, ConflictChoice { c: h1.0, i: h1.1 }),
        (ConflictId::H2, ConflictChoice { c: h2.0, i: h2.1 }),
    ]
    .into()
}

#[test]
fn counts_unresolved_conflicts() {
    let merge = merge_blocks();
    assert_eq!(merge.iter().filter(|b| is_conflict(b)).count(), 2);
    assert_eq!(unresolved_count(&merge, &no_choices()), 2);
    assert_eq!(
        unresolved_count(&merge, &take_all(ConflictSide::Current)),
        0
    );
    assert_eq!(
        unresolved_count(&merge, &choices((true, false), (false, false))),
        1
    );
    assert!(!all_resolved(&choices((true, false), (false, false))));
    assert!(all_resolved(&take_all(ConflictSide::Incoming)));
}

#[test]
fn writes_conflict_markers_where_nothing_was_chosen() {
    let out = merge_output(&merge_blocks(), &no_choices(), "main", "fix");
    assert_eq!(
        out.iter()
            .filter(|o| o.kind == OutputKind::Marker)
            .map(|o| o.t.as_str())
            .collect::<Vec<_>>(),
        [
            "<<<<<<< main",
            "=======",
            ">>>>>>> fix",
            "<<<<<<< main",
            "=======",
            ">>>>>>> fix"
        ]
    );
    assert!(
        out.iter()
            .filter(|o| o.kind == OutputKind::Conflict)
            .all(|o| o.n.is_none())
    );
}

#[test]
fn takes_one_or_both_sides_and_numbers_the_result() {
    let ours = merge_output(
        &merge_blocks(),
        &take_all(ConflictSide::Current),
        "main",
        "fix",
    );
    assert!(!ours.iter().any(|o| o.kind == OutputKind::Marker));
    assert!(ours.iter().enumerate().all(|(i, o)| o.n == Some(i + 1)));
    assert!(ours.iter().any(|o| o.t == "const MAX_LINE = 20_000;"));
    let both = merge_output(
        &merge_blocks(),
        &choices((true, true), (false, true)),
        "main",
        "fix",
    );
    assert_eq!(
        both.iter().filter(|o| o.kind == OutputKind::Taken).count(),
        3 + 4 + 2
    );
}
