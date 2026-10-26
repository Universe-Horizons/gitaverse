//! Golden tests (G), port of `blame/golden.test.ts`: the porcelain parser against
//! `git blame --porcelain` output recorded from real git (2.43.0) on scripted repositories,
//! read in place from `packages/git-cli-engine/src/blame/__golden__/`. `<case>.porcelain` is
//! git's raw output, `<case>.expected.json` the parsed hunks. `GOLDEN_RECORD=1` rewrites the
//! expected files (`cargo xtask golden-record`); review the diff before committing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

use std::fs;
use std::path::PathBuf;

use gitaverse_git_blame::BlamePorcelainParser;
use gitaverse_git_parsers::StreamingParser;
use gitaverse_ports::BlameHunk;
use gitaverse_test_support::chunks::{byte_by_byte, split_at_cuts};
use gitaverse_test_support::golden::{assert_json_matches, golden_dir, read_json};
use gitaverse_testing::golden::is_recording_golden;

struct Case {
    folder: String,
    name: String,
    input: PathBuf,
    expected: PathBuf,
}

impl Case {
    fn label(&self) -> String {
        format!("{}/{}", self.folder, self.name)
    }
}

fn root() -> PathBuf {
    golden_dir("git-cli-engine", "blame")
}

fn is_version_folder(name: &str) -> bool {
    let Some(v) = name.strip_prefix("git-") else {
        return false;
    };
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Every `<folder>/<name>.porcelain` of the corpus, sorted.
fn cases() -> Vec<Case> {
    let mut folders: Vec<String> = fs::read_dir(root())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|f| is_version_folder(f))
        .collect();
    folders.sort();
    let mut out = Vec::new();
    for folder in folders {
        let dir = root().join(&folder);
        let mut names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter_map(|f| f.strip_suffix(".porcelain").map(str::to_owned))
            .collect();
        names.sort();
        for name in names {
            out.push(Case {
                input: dir.join(format!("{name}.porcelain")),
                expected: dir.join(format!("{name}.expected.json")),
                folder: folder.clone(),
                name,
            });
        }
    }
    out
}

fn parse_chunks(chunks: &[&[u8]]) -> Vec<BlameHunk> {
    let mut p = BlamePorcelainParser::new();
    let mut out = Vec::new();
    for c in chunks {
        out.extend(p.push(c));
    }
    match p.end() {
        Ok(tail) => out.extend(tail),
        Err(e) => panic!("{}", e.message().fallback),
    }
    out
}

#[test]
fn has_a_corpus() {
    assert!(cases().len() >= 8);
}

#[test]
fn every_case_parses_to_the_recorded_hunks() {
    for case in cases() {
        let input = fs::read(&case.input).unwrap();
        let hunks = BlamePorcelainParser::new()
            .parse_all(&input)
            .unwrap_or_else(|e| panic!("{}: {}", case.label(), e.message().fallback));
        if is_recording_golden() {
            let json = serde_json::to_string_pretty(&hunks).unwrap();
            fs::write(&case.expected, format!("{json}\n")).unwrap();
        }
        assert!(
            case.expected.is_file(),
            "{} has no expected file",
            case.label()
        );
        assert_json_matches(&case.label(), &hunks, &read_json(&case.expected));
    }
}

#[test]
fn every_case_is_invariant_under_1_byte_7_byte_and_halved_chunks() {
    for case in cases() {
        let input = fs::read(&case.input).unwrap();
        let whole = parse_chunks(&[&input]);
        assert_eq!(
            parse_chunks(&byte_by_byte(&input)),
            whole,
            "{}",
            case.label()
        );
        let cuts: Vec<usize> = (0..input.len().div_ceil(7)).map(|i| i * 7).collect();
        assert_eq!(
            parse_chunks(&split_at_cuts(&input, &cuts)),
            whole,
            "{}",
            case.label()
        );
        assert_eq!(
            parse_chunks(&split_at_cuts(&input, &[input.len() >> 1])),
            whole,
            "{}",
            case.label()
        );
    }
}

#[test]
fn every_case_covers_every_line_exactly_once_in_file_order() {
    for case in cases() {
        let input = fs::read(&case.input).unwrap();
        let mut next = 1;
        for h in parse_chunks(&[&input]) {
            assert_eq!(h.final_start, next, "{}", case.label());
            assert_eq!(h.lines.len(), h.line_count as usize, "{}", case.label());
            next += h.line_count;
        }
    }
}

#[test]
fn rename_golden_old_lines_keep_the_old_name_edited_line_has_previous() {
    let path = root().join("git-2.43.0").join("rename.expected.json");
    let h: Vec<BlameHunk> = serde_json::from_value(read_json(&path)).unwrap();
    let shape: Vec<(String, u32)> = h
        .iter()
        .map(|x| (x.path.to_string(), x.line_count))
        .collect();
    assert_eq!(
        shape,
        [
            ("old.txt".to_owned(), 4),
            ("new.txt".to_owned(), 1),
            ("old.txt".to_owned(), 15)
        ]
    );
    assert_eq!(h[1].previous.as_ref().unwrap().path, "new.txt");
}
