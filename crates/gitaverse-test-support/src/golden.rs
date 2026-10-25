//! Golden corpora shared with the TypeScript packages.
//!
//! Until a TypeScript package is deleted, its golden data stays where it is
//! (`packages/<pkg>/src/<area>/__golden__/git-<version>/<case>.input` and
//! `<case>.expected.json`) and the Rust tests read it in place. Rust output is serialised with
//! serde (camelCase field names, absent optional fields skipped) and compared with the expected
//! JSON as a `serde_json::Value`, so both implementations are held to the same corpus.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

/// The git version the corpora were recorded with on the development machine.
pub const DEFAULT_GIT_VERSION: &str = "2.43.0";

/// `<root>/packages/<package>/src/<area>/__golden__`. Use an empty `area` for a corpus at
/// `src/__golden__`.
pub fn golden_dir(package: &str, area: &str) -> PathBuf {
    let src = crate::ts_package_dir(package).join("src");
    let base = if area.is_empty() { src } else { src.join(area) };
    base.join("__golden__")
}

/// One recorded case: `<name>.input` (raw bytes as git wrote them) and `<name>.expected.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenCase {
    /// Case name, the file name without the extension.
    pub name: String,
    /// Path of the raw input.
    pub input: PathBuf,
    /// Path of the expected parsed output.
    pub expected: PathBuf,
}

impl GoldenCase {
    /// The raw input bytes.
    pub fn input_bytes(&self) -> Vec<u8> {
        fs::read(&self.input)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", self.input.display()))
    }

    /// The expected output as JSON.
    pub fn expected_json(&self) -> Value {
        read_json(&self.expected)
    }

    /// Asserts that `actual`, serialised to JSON, equals the expected output.
    pub fn assert_matches<T: Serialize + ?Sized>(&self, actual: &T) {
        assert_json_matches(&self.name, actual, &self.expected_json());
    }
}

/// Every case in `<dir>/git-<git_version>/`, sorted by name. A case needs both files; an
/// `.input` without `.expected.json` (or the reverse) fails the test, because a half-recorded
/// corpus would silently shrink coverage.
pub fn golden_cases(dir: &Path, git_version: &str) -> Vec<GoldenCase> {
    let version_dir = dir.join(format!("git-{git_version}"));
    let entries = fs::read_dir(&version_dir)
        .unwrap_or_else(|e| panic!("cannot list {}: {e}", version_dir.display()));
    let mut names: Vec<String> = Vec::new();
    let mut expected_names: Vec<String> = Vec::new();
    for entry in entries {
        let file_name = entry.expect("readable directory entry").file_name();
        let file_name = file_name.to_string_lossy();
        if let Some(stem) = file_name.strip_suffix(".input") {
            names.push(stem.to_owned());
        } else if let Some(stem) = file_name.strip_suffix(".expected.json") {
            expected_names.push(stem.to_owned());
        }
    }
    names.sort();
    expected_names.sort();
    assert_eq!(
        names,
        expected_names,
        "golden corpus {} has unpaired .input/.expected.json files",
        version_dir.display()
    );
    names
        .into_iter()
        .map(|name| GoldenCase {
            input: version_dir.join(format!("{name}.input")),
            expected: version_dir.join(format!("{name}.expected.json")),
            name,
        })
        .collect()
}

/// Reads a JSON file.
pub fn read_json(path: &Path) -> Value {
    let text =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", path.display()))
}

/// Asserts that `actual`, serialised to JSON, equals `expected`, and prints both documents
/// pretty-printed on failure.
pub fn assert_json_matches<T: Serialize + ?Sized>(name: &str, actual: &T, expected: &Value) {
    let actual = serde_json::to_value(actual)
        .unwrap_or_else(|e| panic!("golden case {name}: cannot serialise the output: {e}"));
    if &actual != expected {
        let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap_or_default();
        panic!(
            "golden case {name} differs\n--- expected\n{}\n+++ actual\n{}",
            pretty(expected),
            pretty(&actual)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_parser_corpus_of_the_typescript_package() {
        let dir = golden_dir("git-cli-parsers", "status");
        let cases = golden_cases(&dir, DEFAULT_GIT_VERSION);
        assert!(cases.len() > 1, "{cases:?}");
        let first = &cases[0];
        assert!(first.input.is_file());
        assert!(first.expected_json().is_object() || first.expected_json().is_array());
    }

    #[test]
    fn json_comparison_uses_serde_field_names() {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Row {
            path_lossy: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            orig_path: Option<String>,
        }
        let expected = serde_json::json!({ "pathLossy": false });
        assert_json_matches(
            "row",
            &Row {
                path_lossy: false,
                orig_path: None,
            },
            &expected,
        );
    }

    #[test]
    #[should_panic(expected = "golden case row differs")]
    fn json_comparison_fails_on_a_difference() {
        assert_json_matches(
            "row",
            &serde_json::json!({ "a": 1 }),
            &serde_json::json!({ "a": 2 }),
        );
    }
}
