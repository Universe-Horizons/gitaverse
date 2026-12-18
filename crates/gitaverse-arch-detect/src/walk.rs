//! The walk rules: the folders a walk never enters, and the folders whose files are test data.
//! Pure functions on names, shared by the application layer and the `discover` example, so the
//! repository has one list (design.md §6.1).

/// Folders a walk never enters, by their exact name.
const SKIPPED: [&str; 9] = [
    ".git",
    "node_modules",
    "target",
    "__pycache__",
    "site-packages",
    "venv",
    "Pods",
    "DerivedData",
    "bower_components",
];

/// Hidden folders a walk does enter: they hold CI and container definitions.
const HIDDEN_KEPT: [&str; 6] = [
    ".github",
    ".gitlab",
    ".circleci",
    ".buildkite",
    ".devcontainer",
    ".docker",
];

/// Folders whose files are test data, never read.
const TEST_DATA: [&str; 10] = [
    "fixtures",
    "__fixtures__",
    "testdata",
    "test-data",
    "test_data",
    "golden",
    "goldens",
    "__snapshots__",
    "snapshots",
    "__mocks__",
];

pub(crate) fn skip_dir(name: &str) -> bool {
    if SKIPPED.contains(&name) || name.starts_with("target.") {
        return true;
    }
    name.starts_with('.') && !HIDDEN_KEPT.contains(&name)
}

pub(crate) fn is_test_data(path: &str) -> bool {
    let mut segments = path.split('/');
    // The last segment is the file's own name: a file called `fixtures` is not under one.
    segments.next_back();
    segments.any(|s| TEST_DATA.contains(&s))
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
