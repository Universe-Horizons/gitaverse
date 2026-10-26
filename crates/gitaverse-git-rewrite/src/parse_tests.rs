//! Port of `rewrite/parse.test.ts`.

use gitaverse_domain::{ConflictKind, Oid, RepoRelativePath};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{ConflictEntry, ConflictEntryType, MergeMessage, StageInfo};

use crate::parse::{
    StagedEntry, conflict_kind_of, entry_type_of, group_stages, parse_merge_tree_output,
    parse_unmerged_entries,
};
use crate::test_util::{code, oid_a, oid_b, oid_c, unmerged_record};

fn path(p: &str) -> RepoRelativePath {
    RepoRelativePath::parse(p).unwrap()
}

fn stage(mode: &str, oid: &Oid) -> StageInfo {
    StageInfo {
        mode: mode.to_owned(),
        oid: oid.clone(),
    }
}

// conflictKindOf

#[test]
fn conflict_kind_of_maps_each_stage_set() {
    let rows = [
        ((true, false, false), Some(ConflictKind::BothDeleted)),
        ((false, true, false), Some(ConflictKind::AddedByUs)),
        ((true, true, false), Some(ConflictKind::DeletedByThem)),
        ((false, false, true), Some(ConflictKind::AddedByThem)),
        ((true, false, true), Some(ConflictKind::DeletedByUs)),
        ((false, true, true), Some(ConflictKind::BothAdded)),
        ((true, true, true), Some(ConflictKind::BothModified)),
        ((false, false, false), None),
    ];
    for ((base, ours, theirs), kind) in rows {
        assert_eq!(
            conflict_kind_of(base, ours, theirs),
            kind,
            "{base} {ours} {theirs}"
        );
    }
}

// entryTypeOf

#[test]
fn submodule_wins_over_symlink_over_file() {
    let a = oid_a();
    let s = |mode: &str| stage(mode, &a);
    assert_eq!(
        entry_type_of(&[Some(&s("100644")), Some(&s("120000")), Some(&s("160000"))]),
        ConflictEntryType::Submodule
    );
    assert_eq!(
        entry_type_of(&[None, Some(&s("120000")), Some(&s("100755"))]),
        ConflictEntryType::Symlink
    );
    assert_eq!(
        entry_type_of(&[Some(&s("100644")), None, None]),
        ConflictEntryType::File
    );
}

// groupStages

fn staged(stage: u8, p: &str) -> StagedEntry {
    StagedEntry {
        path: path(p),
        path_lossy: false,
        mode: "100644".to_owned(),
        oid: oid_a(),
        stage,
    }
}

#[test]
fn refuses_stage_0_and_duplicate_stages() {
    assert!(group_stages(vec![staged(0, "f")], "x").is_err());
    assert!(group_stages(vec![staged(4, "f")], "x").is_err());
    let dup = group_stages(vec![staged(2, "f"), staged(2, "f")], "x");
    assert_eq!(code(&dup), "ParseError");
}

#[test]
fn keeps_first_seen_path_order_and_groups_interleaved_stages() {
    let r = group_stages(
        vec![
            staged(3, "b"),
            staged(1, "a"),
            staged(1, "b"),
            staged(2, "a"),
        ],
        "x",
    )
    .unwrap();
    let got: Vec<(&str, ConflictKind)> = r.iter().map(|c| (c.path.as_str(), c.kind)).collect();
    assert_eq!(
        got,
        [
            ("b", ConflictKind::DeletedByUs),
            ("a", ConflictKind::DeletedByThem)
        ]
    );
}

// parseUnmerged

#[test]
fn parses_empty_output() {
    assert_eq!(parse_unmerged_entries(b"").unwrap(), []);
}

#[test]
fn parses_paths_with_spaces_tabs_newlines_and_unicode() {
    let input = unmerged_record("100644", &oid_a(), 2, "a\tb\nc")
        + &unmerged_record("100755", &oid_b(), 3, "ü ✓");
    let r = parse_unmerged_entries(input.as_bytes()).unwrap();
    let got: Vec<(&str, ConflictKind, String)> = r
        .iter()
        .map(|c| {
            let mode = c.ours.as_ref().or(c.theirs.as_ref()).unwrap().mode.clone();
            (c.path.as_str(), c.kind, mode)
        })
        .collect();
    assert_eq!(
        got,
        [
            ("a\tb\nc", ConflictKind::AddedByUs, "100644".to_owned()),
            ("ü ✓", ConflictKind::AddedByThem, "100755".to_owned()),
        ]
    );
}

#[test]
fn marks_invalid_utf_8_paths_lossy() {
    let mut input = format!("100644 {} 2\t", oid_a()).into_bytes();
    input.extend_from_slice(&[0x66, 0xff, 0x00]);
    let r = parse_unmerged_entries(&input).unwrap();
    assert!(r[0].path_lossy);
}

#[test]
fn reads_sha256_ids() {
    let oid = Oid::parse(&"e".repeat(64)).unwrap();
    let r = parse_unmerged_entries(unmerged_record("100644", &oid, 1, "f").as_bytes()).unwrap();
    assert_eq!(r[0].base.as_ref().unwrap().oid, oid);
}

#[test]
fn refuses_malformed_listings() {
    let a = oid_a();
    let cases = [
        ("no stage", format!("100644 {a}\tf\0")),
        ("stage 0", unmerged_record("100644", &a, 0, "f")),
        ("unterminated", format!("100644 {a} 1\tf")),
        (
            "duplicate",
            unmerged_record("100644", &a, 1, "f") + &unmerged_record("100644", &oid_b(), 1, "f"),
        ),
        ("plain ls-files", "f\0".to_owned()),
    ];
    for (name, input) in cases {
        let r = parse_unmerged_entries(input.as_bytes());
        assert_eq!(code(&r), "ParseError", "{name}");
    }
}

// parseMergeTree

#[test]
fn parses_a_clean_result() {
    let r = parse_merge_tree_output(format!("{}\0", oid_a()).as_bytes()).unwrap();
    assert_eq!(r.tree, oid_a());
    assert_eq!(r.conflicts, []);
    assert_eq!(r.messages, []);
}

#[test]
fn parses_messages_without_conflicted_entries() {
    let input = format!("{}\0\x002\0a\0b\0Auto-merging\0Auto-merging a\n\0", oid_a());
    let r = parse_merge_tree_output(input.as_bytes()).unwrap();
    assert_eq!(r.tree, oid_a());
    assert_eq!(r.conflicts, []);
    assert_eq!(
        r.messages,
        [MergeMessage {
            paths: vec![path("a"), path("b")],
            message_type: "Auto-merging".to_owned(),
            message: "Auto-merging a".to_owned(),
        }]
    );
}

#[test]
fn parses_entries_messages_with_zero_paths_and_trailing_advice() {
    let input = format!(
        "{}\x00100644 {} 1\tdír/f\x00120000 {} 2\tdír/f\0\0\
         0\0INFO\0just info\x001\0dír/f\0CONFLICT (x)\0text\0\
         advice line 1\nadvice line 2\n",
        oid_a(),
        oid_b(),
        oid_c()
    );
    let r = parse_merge_tree_output(input.as_bytes()).unwrap();
    assert_eq!(r.tree, oid_a());
    assert_eq!(
        r.conflicts,
        [ConflictEntry {
            path: path("dír/f"),
            path_lossy: false,
            kind: ConflictKind::DeletedByThem,
            entry_type: ConflictEntryType::Symlink,
            base: Some(stage("100644", &oid_b())),
            ours: Some(stage("120000", &oid_c())),
            theirs: None,
        }]
    );
    let msg = |paths: Vec<RepoRelativePath>, t: &str, m: &str| MergeMessage {
        paths,
        message_type: t.to_owned(),
        message: m.to_owned(),
    };
    assert_eq!(
        r.messages,
        [
            msg(vec![], "INFO", "just info"),
            msg(vec![path("dír/f")], "CONFLICT (x)", "text"),
            msg(vec![], "note", "advice line 1\nadvice line 2"),
        ]
    );
}

#[test]
fn marks_an_invalid_utf_8_path_lossy() {
    let mut input = format!("{}\x00100644 {} 3\t", oid_a(), oid_b()).into_bytes();
    input.extend_from_slice(&[0x61, 0xfe, 0, 0]);
    let r = parse_merge_tree_output(&input).unwrap();
    assert!(r.conflicts[0].path_lossy);
}

#[test]
fn refuses_malformed_previews() {
    let (a, b) = (oid_a(), oid_b());
    let cases = [
        ("empty", String::new()),
        ("no NUL after the tree", a.to_string()),
        ("bad tree", "xyz\0".to_owned()),
        ("bad entry", format!("{a}\0nonsense\0\0")),
        ("entry without tab", format!("{a}\x00100644 {b} 1\0\0")),
        ("stage 0 entry", format!("{a}\x00100644 {b} 0\tf\0\0")),
        ("bad entry path", format!("{a}\x00100644 {b} 1\t/abs\0\0")),
        (
            "duplicate stage",
            format!("{a}\x00100644 {b} 1\tf\x00100644 {b} 1\tf\0\0"),
        ),
        ("truncated message", format!("{a}\0\x002\0a\0")),
        ("bad message path", format!("{a}\0\x001\0../x\0T\0m\0")),
    ];
    for (name, input) in cases {
        let r = parse_merge_tree_output(input.as_bytes());
        assert_eq!(code(&r), "ParseError", "{name}");
        assert_eq!(r.unwrap_err().code(), ErrorCode::ParseError);
    }
}

#[test]
fn accepts_sha256_trees() {
    let tree = Oid::parse(&"f".repeat(64)).unwrap();
    let r = parse_merge_tree_output(format!("{tree}\0").as_bytes()).unwrap();
    assert_eq!(r.tree, tree);
    assert_eq!(r.conflicts, []);
    assert_eq!(r.messages, []);
}
