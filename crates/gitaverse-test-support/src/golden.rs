//! Golden corpora.
//!
//! Each crate keeps the corpora it owns in `crates/<crate>/tests/golden/<area>/`
//! (`git-<version>/<case>.input` and `<case>.expected.json`), moved byte for byte from the
//! TypeScript packages (rust-port-plan.md §6). Rust output is serialised with serde (camelCase
//! field names, absent optional fields skipped) and compared with the expected JSON as a
//! `serde_json::Value`, so the port is held to the corpus the TypeScript implementation recorded.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

/// The git version the corpora were recorded with on the development machine.
pub const DEFAULT_GIT_VERSION: &str = "2.43.0";

/// `<crate_dir>/tests/golden/<area>`, or `<crate_dir>/tests/golden` for an empty `area`: where
/// the crate at `crate_dir` keeps a golden corpus. Pass the owning crate's
/// `env!("CARGO_MANIFEST_DIR")`; each crate wraps this in one function per corpus.
pub fn golden_dir(crate_dir: impl AsRef<Path>, area: &str) -> PathBuf {
    let base = crate_dir.as_ref().join("tests").join("golden");
    if area.is_empty() {
        base
    } else {
        base.join(area)
    }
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
    fn golden_dir_is_under_the_crate_tests_folder() {
        assert_eq!(
            golden_dir("/w/crates/c", "status"),
            Path::new("/w/crates/c/tests/golden/status")
        );
        assert_eq!(
            golden_dir("/w/crates/c", ""),
            Path::new("/w/crates/c/tests/golden")
        );
    }

    #[test]
    fn golden_cases_pairs_inputs_with_expected_files_in_name_order() {
        let dir = tempfile::tempdir().unwrap();
        let version = dir.path().join(format!("git-{DEFAULT_GIT_VERSION}"));
        fs::create_dir_all(&version).unwrap();
        for name in ["b", "a"] {
            fs::write(version.join(format!("{name}.input")), b"raw\r\n").unwrap();
            fs::write(version.join(format!("{name}.expected.json")), "{\"n\":1}").unwrap();
        }
        let cases = golden_cases(dir.path(), DEFAULT_GIT_VERSION);
        let names: Vec<&str> = cases.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(cases[0].input_bytes(), b"raw\r\n");
        assert_eq!(cases[0].expected_json(), serde_json::json!({ "n": 1 }));
    }

    #[test]
    #[should_panic(expected = "unpaired")]
    fn golden_cases_rejects_a_half_recorded_case() {
        let dir = tempfile::tempdir().unwrap();
        let version = dir.path().join(format!("git-{DEFAULT_GIT_VERSION}"));
        fs::create_dir_all(&version).unwrap();
        fs::write(version.join("a.input"), b"x").unwrap();
        let _ = golden_cases(dir.path(), DEFAULT_GIT_VERSION);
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
