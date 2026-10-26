//! Golden tests (G): every parser against output recorded from real git on fixture scenarios.
//! Port of `src/golden.test.ts`.
//!
//! Normal runs only read `packages/git-cli-parsers/src/<dir>/__golden__/git-<version>/` and need
//! no git. The corpus definition is `gitaverse_git_fixtures::parsers_corpus` (feature
//! `parsers-corpus`), shared with `cargo xtask golden-record`, which re-records it;
//! `tests/golden_int.rs` checks it against the git under test.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use gitaverse_git_fixtures::parsers_corpus::{
    GoldenCase, caps_for, golden_cases, golden_folders, read_expected, read_inputs,
    version_from_folder,
};
use gitaverse_test_support::chunks::{arb_cuts, split_at_cuts, standard_variants};
use gitaverse_test_support::golden::assert_json_matches;
use proptest::test_runner::{Config, TestRunner};

const BASELINE: &str = "git-2.43.0";

#[test]
fn golden_corpus_has_unique_case_names_they_also_name_the_fixture_repositories() {
    let cases = golden_cases();
    let names: BTreeSet<_> = cases.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names.len(), cases.len());
}

#[test]
fn golden_corpus_covers_every_parser_directory() {
    let dirs: BTreeSet<_> = golden_cases().iter().map(|c| c.dir).collect();
    assert_eq!(
        dirs,
        BTreeSet::from(["log", "refs", "status", "diff", "repo", "objects", "format"])
    );
}

/// The version folders that hold a recording of `c`.
fn folders_of(c: &GoldenCase) -> Vec<String> {
    golden_folders(c.dir)
        .into_iter()
        .filter(|f| read_inputs(c.dir, f, &c.name).is_some())
        .collect()
}

#[test]
fn every_case_is_recorded_for_the_baseline_git_2_43_0() {
    for c in golden_cases() {
        assert!(
            folders_of(&c).iter().any(|f| f == BASELINE),
            "{}/{} is not recorded for {BASELINE}",
            c.dir,
            c.name
        );
    }
}

#[test]
fn every_case_parses_to_the_expected_records() {
    for c in golden_cases() {
        for folder in folders_of(&c) {
            let inputs = read_inputs(c.dir, &folder, &c.name).unwrap();
            let caps = caps_for(&version_from_folder(&folder).unwrap());
            let expected = read_expected(c.dir, &folder, &c.name);
            let label = format!("{folder}: {}/{}", c.dir, c.name);
            let actual =
                (c.parse)(&inputs, &caps, None).unwrap_or_else(|e| panic!("{label}: {e:?}"));
            assert_json_matches(&label, &actual, &expected);
        }
    }
}

#[test]
fn streaming_cases_give_the_same_records_for_1_byte_and_fixed_size_chunks() {
    for c in golden_cases().into_iter().filter(|c| c.streaming) {
        for folder in folders_of(&c) {
            let inputs = read_inputs(c.dir, &folder, &c.name).unwrap();
            let caps = caps_for(&version_from_folder(&folder).unwrap());
            let expected = read_expected(c.dir, &folder, &c.name);
            let bytes = inputs.get("stdout").cloned().unwrap_or_default();
            for chunks in standard_variants(&bytes) {
                let label = format!("{folder}: {}/{} ({} chunks)", c.dir, c.name, chunks.len());
                let actual = (c.parse)(&inputs, &caps, Some(&chunks))
                    .unwrap_or_else(|e| panic!("{label}: {e:?}"));
                assert_json_matches(&label, &actual, &expected);
            }
        }
    }
}

#[test]
fn streaming_cases_give_the_same_records_for_any_chunking() {
    for c in golden_cases().into_iter().filter(|c| c.streaming) {
        for folder in folders_of(&c) {
            let inputs = read_inputs(c.dir, &folder, &c.name).unwrap();
            let caps = caps_for(&version_from_folder(&folder).unwrap());
            let expected = read_expected(c.dir, &folder, &c.name);
            let bytes = inputs.get("stdout").cloned().unwrap_or_default();
            let mut runner = TestRunner::new(Config {
                cases: 25,
                ..Config::default()
            });
            runner
                .run(&arb_cuts(bytes.len()), |cuts| {
                    let chunks = split_at_cuts(&bytes, &cuts);
                    let actual = (c.parse)(&inputs, &caps, Some(&chunks));
                    proptest::prop_assert!(actual.is_ok(), "{actual:?}");
                    proptest::prop_assert_eq!(actual.unwrap(), expected.clone());
                    Ok(())
                })
                .unwrap_or_else(|e| panic!("{folder}: {}/{}: {e}", c.dir, c.name));
        }
    }
}

#[test]
fn every_recorded_file_belongs_to_a_case() {
    // Not in TypeScript: guards against a corpus file that no case reads.
    let cases = golden_cases();
    let mut recorded = 0;
    for dir in ["log", "refs", "status", "diff", "repo", "objects", "format"] {
        for folder in golden_folders(dir) {
            let base = gitaverse_git_fixtures::parsers_corpus::corpus_dir(dir).join(&folder);
            for entry in std::fs::read_dir(&base).unwrap() {
                let file = entry.unwrap().file_name().into_string().unwrap();
                let Some(name) = file.strip_suffix(".expected.json") else {
                    continue;
                };
                recorded += 1;
                assert!(
                    cases.iter().any(|c| c.dir == dir && c.name == name),
                    "{dir}/{folder}/{file} has no case"
                );
            }
        }
    }
    assert_eq!(recorded, cases.len());
}
