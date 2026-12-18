//! The walk rules: the folders a walk never enters, and the folders whose files are test data.
//! Pure functions on names, shared by the application layer and the `discover` example, so the
//! repository has one list (design.md §6.1).

/// Folders a walk never enters, by their exact name.
const SKIPPED: [&str; 8] = [
    ".git",
    "node_modules",
    "target",
    "__pycache__",
    "site-packages",
    "venv",
    "Pods",
    "bower_components",
];

/// Folders a walk never enters, by the start of their name: relocated copies of Cargo's build
/// folder (`target.nosync`).
const SKIPPED_PREFIXES: [&str; 1] = ["target."];

/// The name of Xcode's build folder. A walk never enters it, nor a copy of it whose name goes
/// on after a separator ([`BUILD_COPY_SEPARATORS`]), such as `DerivedData-gestures`, which holds
/// the checkouts of every Swift package a project uses; a name that goes on with a letter or a
/// digit, such as `DerivedDataService`, is a folder of its own and is entered.
const XCODE_BUILD: &str = "DerivedData";

/// What may follow [`XCODE_BUILD`] in the name of a copy of it.
const BUILD_COPY_SEPARATORS: [char; 4] = ['-', '.', '_', ' '];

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
    if SKIPPED.contains(&name)
        || SKIPPED_PREFIXES.iter().any(|p| name.starts_with(p))
        || is_xcode_build(name)
    {
        return true;
    }
    name.starts_with('.') && !HIDDEN_KEPT.contains(&name)
}

/// True for [`XCODE_BUILD`] itself and for a copy of it: the name goes on after one of
/// [`BUILD_COPY_SEPARATORS`].
fn is_xcode_build(name: &str) -> bool {
    name.strip_prefix(XCODE_BUILD).is_some_and(|rest| {
        rest.is_empty() || rest.starts_with(|c: char| BUILD_COPY_SEPARATORS.contains(&c))
    })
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
