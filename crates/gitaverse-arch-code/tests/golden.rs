//! Golden tests (G): the facts of every case in `tests/golden/<area>/<case>/` against its
//! `facts.expected.json`. `GOLDEN_RECORD=1` rewrites the expected files; review the diff before
//! committing. Also: the same files in any order give the same facts, and no value of the inputs
//! (each is the word "placeholder-value") reaches the facts.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests read fixture files"
)]

mod support;

use std::fs;

use gitaverse_arch_code::{CodeInput, detect};
use gitaverse_test_support::golden::{assert_json_matches, read_json};

#[test]
fn every_case_matches_its_expected_facts() {
    let cases = support::all_cases();
    for area in support::AREAS {
        assert!(
            cases
                .iter()
                .any(|c| c.name.starts_with(&format!("{area}/"))),
            "the area {area} has no case"
        );
    }
    for case in &cases {
        let facts = case.facts();
        let expected = case.path(support::EXPECTED);
        if support::recording() {
            let mut text = serde_json::to_string_pretty(&facts).unwrap();
            text.push('\n');
            fs::write(&expected, text).unwrap();
            continue;
        }
        assert_json_matches(&case.name, &facts, &read_json(&expected));
    }
}

#[test]
fn the_same_files_in_another_order_give_the_same_facts() {
    for case in support::all_cases() {
        let mut files = case.files.clone();
        files.reverse();
        let mut tree = case.tree.clone();
        tree.reverse();
        let mut packages = case.packages.clone();
        packages.reverse();
        let reversed = detect(&CodeInput {
            tree: &tree,
            files: &files,
            packages: &packages,
            services: &[],
            images: &[],
        });
        let a = serde_json::to_string(&case.facts()).unwrap();
        let b = serde_json::to_string(&reversed).unwrap();
        assert_eq!(a, b, "{}", case.name);
    }
}

#[test]
fn no_value_of_the_inputs_reaches_the_facts() {
    let mut marked = 0;
    for case in support::all_cases() {
        let raw: String = case
            .tree
            .iter()
            .map(|t| fs::read_to_string(case.path(&t.path)).unwrap())
            .collect();
        if raw.contains("placeholder-value") {
            marked += 1;
        }
        let json = serde_json::to_string(&case.facts()).unwrap();
        assert!(
            !json.contains("placeholder-value"),
            "{}: a value reached the facts",
            case.name
        );
    }
    assert!(marked >= 4, "only {marked} cases hold the marker");
}

#[test]
fn every_evidence_line_is_inside_its_file() {
    for case in support::all_cases() {
        let facts = case.facts();
        let json = serde_json::to_value(&facts).unwrap();
        let mut stack = vec![&json];
        while let Some(v) = stack.pop() {
            match v {
                serde_json::Value::Object(map) => {
                    if let (Some(path), Some(lines)) = (map.get("path"), map.get("lines"))
                        && let (Some(path), Some(start), Some(n)) = (
                            path.as_str(),
                            lines.get("start").and_then(serde_json::Value::as_u64),
                            lines.get("lines").and_then(serde_json::Value::as_u64),
                        )
                    {
                        let text = fs::read_to_string(case.path(path))
                            .unwrap_or_else(|e| panic!("{}: {path}: {e}", case.name));
                        let count = u64::try_from(text.lines().count()).unwrap();
                        assert!(
                            start >= 1 && n >= 1 && start + n - 1 <= count,
                            "{}: {path} lines {start}+{n} of {count}",
                            case.name
                        );
                    }
                    stack.extend(map.values());
                }
                serde_json::Value::Array(items) => stack.extend(items),
                _ => {}
            }
        }
    }
}
