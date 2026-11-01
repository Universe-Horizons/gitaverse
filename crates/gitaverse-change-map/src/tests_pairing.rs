//! Code, tests and docs: what kind of file a changed path is, and which code file a test file
//! covers (so the tree can nest tests under their code).
//!
//! This build pairs Rust tests only; other languages' tests stay where they are in the tree.

use crate::packages::package_of;

/// What a changed file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathKind {
    /// Production code (and anything that is neither a test nor docs).
    Code,
    /// A test.
    Test,
    /// Documentation.
    Docs,
}

/// The file name of `path`.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The extension of a file name, without the dot.
fn extension(name: &str) -> Option<&str> {
    name.rsplit_once('.')
        .map(|(_, ext)| ext)
        .filter(|e| !e.is_empty())
}

/// Whether `path` is documentation: under `docs/`, or a Markdown, reStructuredText or
/// `AsciiDoc` file.
fn is_docs(path: &str) -> bool {
    path.starts_with("docs/")
        || matches!(
            extension(file_name(path)),
            Some("md" | "markdown" | "rst" | "adoc")
        )
}

/// Whether `path` is a test: inside a `tests/`, `test/` or `__tests__/` directory, or named
/// like one (`*_test.*`, `*.test.*`, `*.spec.*`, `test_*.py`, `tests.rs`, `*_tests.rs`,
/// `tests_*.rs`).
fn is_test(path: &str) -> bool {
    let mut dirs = path.split('/');
    dirs.next_back();
    if dirs.any(|d| matches!(d, "tests" | "test" | "__tests__")) {
        return true;
    }
    let name = file_name(path);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let ext = extension(name);
    let inner = extension(stem);
    stem.ends_with("_test")
        || matches!(inner, Some("test" | "spec"))
        || (ext == Some("py") && stem.starts_with("test_"))
        || (ext == Some("rs")
            && (stem == "tests" || stem.ends_with("_tests") || stem.starts_with("tests_")))
}

/// What `path` is: docs first (a Markdown file under `tests/` is docs), then tests, else code.
pub fn path_kind(path: &str) -> PathKind {
    if is_docs(path) {
        PathKind::Docs
    } else if is_test(path) {
        PathKind::Test
    } else {
        PathKind::Code
    }
}

/// The module files of directory `dir` as a Rust module: `dir.rs`, then `dir/mod.rs`; for a
/// crate's `src` itself, `src/lib.rs` then `src/main.rs`.
fn module_files(dir: &str) -> Vec<String> {
    if dir == "src" || dir.ends_with("/src") {
        return vec![format!("{dir}/lib.rs"), format!("{dir}/main.rs")];
    }
    vec![format!("{dir}.rs"), format!("{dir}/mod.rs")]
}

/// The code files a test file covers, most likely first (the tree nests the test under the
/// first one that is part of the same change). Empty for a file that is not a Rust test.
///
/// | Test | Code |
/// |---|---|
/// | `src/x/tests.rs`, `src/x/tests/*.rs`, `src/x/tests_*.rs` | `src/x.rs`, `src/x/mod.rs` |
/// | `src/x_tests.rs` | `src/x.rs`, `src/x/mod.rs` |
/// | `crates/c/tests/foo.rs` | `crates/c/src/foo.rs`, then the package `crates/c` |
pub fn tested_code_candidates(test_path: &str) -> Vec<String> {
    let Some((dir, name)) = test_path.rsplit_once('/') else {
        return Vec::new();
    };
    let Some(stem) = name.strip_suffix(".rs") else {
        return Vec::new();
    };
    // `crates/c/tests/foo.rs`: an integration test of crate `c`.
    if let Some(package) = package_of(test_path)
        && dir == format!("{}/tests", package.root)
    {
        return vec![
            format!("{}/src/{stem}.rs", package.root),
            format!("{}/src/{stem}/mod.rs", package.root),
            package.root.to_owned(),
        ];
    }
    // `src/x/tests/foo.rs`: tests of module `x`.
    if let Some(module) = dir.strip_suffix("/tests")
        && module.contains("src")
    {
        return module_files(module);
    }
    if stem == "tests" || stem.starts_with("tests_") {
        return module_files(dir);
    }
    if let Some(module) = stem.strip_suffix("_tests") {
        return module_files(&format!("{dir}/{module}"));
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_code_tests_or_docs() {
        for (path, kind) in [
            ("crates/x/src/lib.rs", PathKind::Code),
            ("crates/x/tests/views.rs", PathKind::Test),
            ("crates/x/src/store/tests.rs", PathKind::Test),
            ("crates/x/src/store/tests_real.rs", PathKind::Test),
            ("crates/x/src/model_tests.rs", PathKind::Test),
            ("crates/x/src/glob/tests/cases.rs", PathKind::Test),
            ("web/__tests__/a.ts", PathKind::Test),
            ("web/a.test.ts", PathKind::Test),
            ("web/a.spec.tsx", PathKind::Test),
            ("go/pkg/a_test.go", PathKind::Test),
            ("py/test_a.py", PathKind::Test),
            ("py/testing.py", PathKind::Code),
            ("docs/documentation/testing.md", PathKind::Docs),
            ("crates/x/PARITY.md", PathKind::Docs),
            ("crates/x/tests/README.md", PathKind::Docs),
            ("README.rst", PathKind::Docs),
            ("Cargo.toml", PathKind::Code),
            ("crates/x/src/attests.rs", PathKind::Code),
        ] {
            assert_eq!(path_kind(path), kind, "{path}");
        }
    }

    #[test]
    fn rust_tests_name_the_code_they_cover() {
        assert_eq!(
            tested_code_candidates("crates/c/src/store/tests.rs"),
            ["crates/c/src/store.rs", "crates/c/src/store/mod.rs"]
        );
        assert_eq!(
            tested_code_candidates("crates/c/src/store/tests_real.rs"),
            ["crates/c/src/store.rs", "crates/c/src/store/mod.rs"]
        );
        assert_eq!(
            tested_code_candidates("crates/c/src/store/tests/actions.rs"),
            ["crates/c/src/store.rs", "crates/c/src/store/mod.rs"]
        );
        assert_eq!(
            tested_code_candidates("crates/c/src/model_tests.rs"),
            ["crates/c/src/model.rs", "crates/c/src/model/mod.rs"]
        );
        assert_eq!(
            tested_code_candidates("crates/c/src/tests.rs"),
            ["crates/c/src/lib.rs", "crates/c/src/main.rs"]
        );
        assert_eq!(
            tested_code_candidates("crates/c/tests/glob.rs"),
            [
                "crates/c/src/glob.rs",
                "crates/c/src/glob/mod.rs",
                "crates/c"
            ]
        );
        assert_eq!(
            tested_code_candidates("crates/c/src/lib.rs"),
            Vec::<String>::new()
        );
        assert_eq!(
            tested_code_candidates("web/a.test.ts"),
            Vec::<String>::new()
        );
        assert_eq!(tested_code_candidates("tests.rs"), Vec::<String>::new());
    }
}
