use super::*;

fn query(kind: QueryKind, needle: &str, qualifier: Option<&str>) -> DependentQuery {
    DependentQuery {
        symbol: EvId::new(EvKind::Symbol, 1),
        needle: Arc::from(needle),
        qualifier: qualifier.map(Arc::from),
        kind,
        language: Language::Rust,
    }
}

/// An unchanged implementer in the same crate.
const MEMORY: &str = r##"use crate::store::Store;

// impl Store for Commented {} is a comment.
const NOTE: &str = "impl Store for Quoted";
const RAW: &str = r#"impl Store for RawQuoted"#;

pub struct MemoryStore;

impl Store for MemoryStore {
    fn load(&self, id: u32) -> Option<String> {
        None
    }
}
"##;

/// An unchanged implementer in another crate, through a qualified path and generics.
const DISK: &str = "pub struct DiskStore<T>(T);\n\nimpl<T: Send> demo_core::store::Store for DiskStore<T> where T: Sync {\n    fn load(&self, id: u32) -> Option<String> { None }\n}\n\nimpl !Store for Nope {}\n";

#[test]
fn implementers_are_found_structurally_and_never_in_comments_or_strings() {
    let q = query(QueryKind::Implementers, "Store", Some("demo_core"));
    let mem = match_dependents(&q, "crates/demo-core/src/memory.rs", MEMORY);
    assert_eq!(mem.len(), 1, "{mem:?}");
    assert_eq!(mem[0].line, 9);
    assert_eq!(&*mem[0].label, "impl Store for MemoryStore {");
    assert_eq!(mem[0].strength, MatchStrength::Structural);
    let disk = match_dependents(&q, "crates/demo-db/src/disk.rs", DISK);
    assert_eq!(disk.len(), 1, "{disk:?}");
    assert_eq!(disk[0].line, 3);
    assert!(
        disk[0]
            .label
            .starts_with("impl<T: Send> demo_core::store::Store for DiskStore<T>")
    );
}

#[test]
fn callers_need_a_qualifier_an_import_or_a_long_specific_name() {
    let q = query(QueryKind::Callers, "load_config", Some("Settings"));
    let text = "use crate::config::load_config;\n\nfn a() {\n    Settings::load_config(1);\n    Other::load_config(2);\n    load_config(3);\n    x.load_config(4);\n}\nfn load_config() {}\n// load_config(5)\n";
    let hits = match_dependents(&q, "src/a.rs", text);
    let got: Vec<(u32, MatchStrength)> = hits.iter().map(|h| (h.line, h.strength)).collect();
    assert_eq!(
        got,
        [
            (4, MatchStrength::Qualified),
            (6, MatchStrength::Qualified),
            (7, MatchStrength::Bare),
        ]
    );
    // Without the import the plain call is bare.
    let bare = match_dependents(&q, "src/a.rs", "fn a() { load_config(3); }\n");
    assert_eq!(bare[0].strength, MatchStrength::Bare);
}

#[test]
fn stoplisted_and_short_needles_never_match_bare() {
    for needle in ["new", "get", "default", "parse", "abc"] {
        let q = query(QueryKind::Callers, needle, Some("Widget"));
        let text = format!("fn a() {{ {needle}(); x.{needle}(); Widget::{needle}(); }}\n");
        let hits = match_dependents(&q, "src/a.rs", &text);
        assert_eq!(hits.len(), 1, "{needle}: {hits:?}");
        assert_eq!(hits[0].strength, MatchStrength::Qualified);
    }
}

#[test]
fn consumers_are_constructions_and_paths() {
    let q = query(QueryKind::Consumers, "Options", Some("store"));
    let text = "struct Options { a: u8 }\nfn a(o: Options) {\n    let x = Options { a: 1 };\n    match k { Mode::Fast => {}, _ => {} }\n    let y = Options::Fresh;\n}\nimpl Options {}\n";
    let got: Vec<(u32, MatchStrength)> = match_dependents(&q, "src/a.rs", text)
        .iter()
        .map(|h| (h.line, h.strength))
        .collect();
    assert_eq!(
        got,
        [
            (2, MatchStrength::Bare),
            (3, MatchStrength::Qualified),
            (5, MatchStrength::Qualified),
            (7, MatchStrength::Bare),
        ]
    );
}

#[test]
fn only_rust_files_are_searched() {
    let q = query(QueryKind::Implementers, "Store", None);
    assert_eq!(
        match_dependents(&q, "web/store.ts", "impl Store for X {}").len(),
        0
    );
    let mut other = q.clone();
    other.language = Language::Other;
    assert_eq!(
        match_dependents(&other, "src/a.rs", "impl Store for X {}").len(),
        0
    );
}

#[test]
fn ranking_puts_structural_hits_and_specific_names_first() {
    let hit = |path: &str, line: u32, strength, needle: &str| DependentHit {
        path: Arc::from(path),
        line,
        label: Arc::from("x"),
        kind: QueryKind::Callers,
        strength,
        needle: Arc::from(needle),
    };
    let s = |n| EvId::new(EvKind::Symbol, n);
    let ranked = rank_dependents(vec![
        (s(1), hit("b.rs", 1, MatchStrength::Bare, "load_everything")),
        (s(2), hit("z.rs", 9, MatchStrength::Qualified, "load")),
        (
            s(3),
            hit("a.rs", 5, MatchStrength::Qualified, "load_config"),
        ),
        (s(4), hit("y.rs", 2, MatchStrength::Structural, "Store")),
        (
            s(3),
            hit("a.rs", 2, MatchStrength::Qualified, "load_config"),
        ),
    ]);
    let order: Vec<(&str, u32)> = ranked.iter().map(|(_, h)| (&*h.path, h.line)).collect();
    assert_eq!(
        order,
        [
            ("y.rs", 2),
            ("a.rs", 2),
            ("a.rs", 5),
            ("z.rs", 9),
            ("b.rs", 1)
        ]
    );
    let ids = assign_dependent_ids(ranked, 3);
    let shown: Vec<(&str, &str)> = ids
        .iter()
        .map(|d| (d.id.as_str(), d.symbol.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            ("D3", "S4"),
            ("D4", "S3"),
            ("D5", "S3"),
            ("D6", "S2"),
            ("D7", "S1")
        ]
    );
}
