use super::{is_test_data, skip_dir};

#[test]
fn every_skipped_folder_of_the_design_is_skipped() {
    for name in [
        ".git",
        "node_modules",
        "target",
        "target.nosync",
        "target.old",
        "__pycache__",
        "site-packages",
        "venv",
        "Pods",
        "DerivedData",
        "DerivedData-gestures",
        "DerivedData.noindex",
        "DerivedData_old",
        "DerivedData copy",
        "bower_components",
        ".venv",
        ".cache",
        ".idea",
        ".vscode",
        ".next",
    ] {
        assert!(skip_dir(name), "{name} is skipped");
    }
}

#[test]
fn ci_folders_and_near_misses_are_entered() {
    for name in [
        ".github",
        ".gitlab",
        ".circleci",
        ".buildkite",
        ".devcontainer",
        ".docker",
        "targets",
        "my-target",
        "src",
        "crates",
        "fixtures",
        "my-fixtures",
        "Pods2",
        "venvs",
        "tests",
        "MyDerivedData",
        "derivedData",
        "Derived",
        "DerivedDataService",
        "DerivedDataKit",
        "DerivedData2",
    ] {
        assert!(!skip_dir(name), "{name} is entered");
    }
}

#[test]
fn every_test_data_folder_of_the_design_is_test_data() {
    for name in [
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
    ] {
        assert!(is_test_data(&format!("{name}/a.json")), "{name}/a.json");
        assert!(
            is_test_data(&format!("crates/x/tests/{name}/deep/package.json")),
            "nested {name}"
        );
    }
}

#[test]
fn near_misses_are_not_test_data() {
    for path in [
        "fixtures",
        "my-fixtures/a.json",
        "fixtures.rs",
        "src/fixtures.ts",
        "crates/gitaverse-git-fixtures/src/lib.rs",
        "tests/api.ts",
        "Fixtures/a.json",
        "goldenfile/a.json",
        "snapshot/a.json",
        ".github/workflows/ci.yml",
        "targets/a.rs",
        "",
    ] {
        assert!(!is_test_data(path), "{path} is not test data");
    }
}

#[test]
fn only_xcode_build_folders_and_their_copies_are_skipped_by_the_derived_data_rule() {
    // A copy of Xcode's build folder: the name goes on after a separator.
    for name in ["DerivedData", "DerivedData-gestures", "DerivedData.noindex"] {
        assert!(skip_dir(name), "{name} is skipped");
    }
    // A folder of its own whose name only starts with the same letters: a data service or a
    // Swift module is walked, so its parts stay in the model.
    for name in [
        "DerivedDataService",
        "DerivedDataKit",
        "DerivedDataPipeline",
    ] {
        assert!(!skip_dir(name), "{name} is entered");
    }
}
