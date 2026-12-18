//! Shared by the integration tests: the fixtures, read with the walk of the `discover` example
//! (so the tests read a folder exactly as the demo command does), and the golden helpers.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    dead_code,
    unreachable_pub,
    reason = "test support: reads the fixtures and the golden files"
)]

#[path = "../../examples/discover/walk.rs"]
pub mod walk;

use std::fs;
use std::path::{Path, PathBuf};

use gitaverse_arch_detect::{DiscoverOptions, discover};
use gitaverse_arch_model::{ArchModel, SourceFile, TreeEntry};

/// The fixtures: the golden name and the directory under `tests/fixtures`.
pub const FIXTURES: [(&str, &str); 10] = [
    ("polyglot-v1", "polyglot/v1"),
    ("polyglot-v2", "polyglot/v2"),
    ("polyglot-v3", "polyglot/v3"),
    ("cargo-mini", "cargo-mini"),
    ("pnpm-mini", "pnpm-mini"),
    ("py-mini", "py-mini"),
    ("go-mini", "go-mini"),
    ("jvm-mini", "jvm-mini"),
    ("dotnet-mini", "dotnet-mini"),
    ("infra-mini", "infra-mini"),
];

/// The fixtures of the wave 5 detectors: one per ecosystem, and one of infrastructure and CI.
pub const NEW_FIXTURES: [&str; 5] = [
    "py-mini",
    "go-mini",
    "jvm-mini",
    "dotnet-mini",
    "infra-mini",
];

/// `tests/fixtures/<dir>`.
pub fn fixture_dir(dir: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(dir)
}

/// The tree and the files of a folder, as the example reads them.
pub fn read_folder(dir: &Path) -> (Vec<TreeEntry>, Vec<SourceFile>) {
    let (tree, files, cuts) = walk::collect(dir);
    assert!(cuts.is_empty(), "{cuts:?}");
    (tree, files)
}

/// The options of a folder: its own name is the fallback name of the system.
pub fn options_for(dir: &Path) -> DiscoverOptions {
    DiscoverOptions {
        root_name: dir.file_name().map(|n| n.to_string_lossy().into_owned()),
        ..DiscoverOptions::default()
    }
}

/// The model of a folder.
pub fn discover_dir(dir: &Path) -> ArchModel {
    let (tree, files) = read_folder(dir);
    discover(&tree, &files, &options_for(dir)).expect("discover")
}

/// The model of a fixture.
pub fn fixture_model(dir: &str) -> ArchModel {
    discover_dir(&fixture_dir(dir))
}

/// Whether the expected files are being recorded (`GOLDEN_RECORD=1`).
pub fn recording() -> bool {
    std::env::var_os("GOLDEN_RECORD").is_some_and(|v| v == "1")
}

/// Compares `actual` with the text of `path`, or writes it there when recording.
pub fn golden_text(path: &Path, actual: &str) {
    if recording() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, actual).unwrap();
        return;
    }
    let expected =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    if expected != actual {
        let first = expected
            .lines()
            .zip(actual.lines())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| expected.lines().count().min(actual.lines().count()));
        panic!(
            "{} differs from the output at line {} (GOLDEN_RECORD=1 rewrites it)\n--- expected\n{}\n+++ actual\n{}",
            path.display(),
            first + 1,
            expected
                .lines()
                .skip(first)
                .take(5)
                .collect::<Vec<_>>()
                .join("\n"),
            actual
                .lines()
                .skip(first)
                .take(5)
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
}

/// `tests/golden/<area>`.
pub fn golden(area: &str) -> PathBuf {
    gitaverse_test_support::golden::golden_dir(env!("CARGO_MANIFEST_DIR"), area)
}
