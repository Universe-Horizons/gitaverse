//! Property tests (P): the extractor never panics, on arbitrary Rust-like or arbitrary text, and
//! its ids are consistent whatever it is given.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

use gitaverse_change_map::LayerMap;
use gitaverse_code_evidence::{
    Budget, ChangedFile, DependentQuery, EvId, EvKind, Language, QueryKind, extract,
    match_dependents,
};
use gitaverse_domain::{DiffLine, DiffLineKind, DiffStatus, Hunk, HunkHeader};
use proptest::prelude::*;

/// A hunk that replaces line `at` of `old` with a new line (as a diff would, roughly).
fn hunk(old_lines: u32, new_lines: u32) -> Hunk {
    let mut lines = vec![DiffLine::new(DiffLineKind::Del, "x")];
    lines.push(DiffLine::new(DiffLineKind::Add, "y"));
    Hunk {
        header: HunkHeader {
            old_start: 1,
            old_lines: old_lines.max(1),
            new_start: 1,
            new_lines: new_lines.max(1),
            section: Some("fn x(".to_owned()),
        },
        lines,
    }
}

fn rust_like() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just("pub fn f(a: u32) -> u32 { a }\n".to_owned()),
            Just("struct S { x: u8 }\n".to_owned()),
            Just("impl T for S { fn m(&self) {} }\n".to_owned()),
            Just("trait T { fn m(&self); }\n".to_owned()),
            Just("mod m { pub fn g() { f(1); } }\n".to_owned()),
            Just("macro_rules! mm { () => {} }\n".to_owned()),
            Just("use crate::a::{b, c as d};\n".to_owned()),
            Just("// comment { ( \n".to_owned()),
            Just("let s = r#\"}\"#;\n".to_owned()),
            "[a-z{}();:<>#!'\"\\n ]{0,20}",
        ],
        0..12,
    )
    .prop_map(|parts| parts.concat())
}

proptest! {
    #[test]
    fn extraction_never_panics_on_rust_like_text(old in rust_like(), new in rust_like()) {
        let hunks = [hunk(u32::try_from(old.lines().count()).unwrap(), u32::try_from(new.lines().count()).unwrap())];
        let file = ChangedFile {
            path: "crates/x/src/lib.rs",
            orig_path: None,
            status: DiffStatus::Modified,
            old_text: Some(&old),
            new_text: Some(&new),
            hunks: &hunks,
        };
        let e = extract(&[file], &LayerMap::default_rules(), &Budget::default());
        prop_assert_eq!(e.files.len(), 1);
        for s in &e.symbols {
            prop_assert!(s.hunks.iter().all(|h| h.kind() == EvKind::Hunk));
        }
    }

    #[test]
    fn extraction_never_panics_on_any_text(old in "\\PC{0,300}", new in "\\PC{0,300}", rust in any::<bool>()) {
        let hunks = [hunk(3, 3)];
        let path = if rust { "src/a.rs" } else { "src/a.kt" };
        let file = ChangedFile {
            path,
            orig_path: None,
            status: DiffStatus::Modified,
            old_text: Some(&old),
            new_text: Some(&new),
            hunks: &hunks,
        };
        let e = extract(&[file], &LayerMap::default_rules(), &Budget::default());
        prop_assert!(!e.hunks.is_empty());
    }

    #[test]
    fn dependent_matching_never_panics(text in "\\PC{0,300}", needle in "[A-Za-z_]{1,10}") {
        for kind in [QueryKind::Implementers, QueryKind::Callers, QueryKind::Consumers] {
            let q = DependentQuery {
                symbol: EvId::new(EvKind::Symbol, 1),
                needle: needle.as_str().into(),
                qualifier: Some("Q".into()),
                kind,
                language: Language::Rust,
            };
            for h in match_dependents(&q, "src/a.rs", &text) {
                prop_assert!(h.line >= 1);
                prop_assert!(h.label.chars().count() <= 120);
            }
        }
    }
}
