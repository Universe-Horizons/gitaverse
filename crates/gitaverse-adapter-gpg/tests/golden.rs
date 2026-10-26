//! Port of `golden.test.ts` (ADR-0003 layer G): `--with-colons` output of real gpg 2.4.4
//! (recorded from a throwaway keyring) and of the gpg 2.2 format (hand-assembled from the 2.2
//! documentation), read in place from `packages/adapter-gpg/src/__golden__/gpg-<version>/`.
//! The TS corpus is named after the gpg version, not git's, so the cases are listed here rather
//! than with `golden_cases`. The TS `GOLDEN_RECORD=1` mode is not ported: the corpus belongs to
//! the TypeScript package until it is deleted (rust-coding-standards.md §10), so it is recorded
//! there.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::PathBuf;

use gitaverse_adapter_gpg::parse_colons;
use gitaverse_test_support::golden::{assert_json_matches, golden_dir, read_json};

fn root() -> PathBuf {
    golden_dir("adapter-gpg", "")
}

/// The `gpg-*` version directories, sorted.
fn versions() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("gpg-"))
        .collect();
    names.sort();
    names
}

#[test]
fn has_corpora_for_gpg_2_2_and_2_4() {
    let versions = versions();
    assert!(
        versions.iter().any(|v| v.starts_with("gpg-2.2")),
        "{versions:?}"
    );
    assert!(
        versions.iter().any(|v| v.starts_with("gpg-2.4")),
        "{versions:?}"
    );
}

#[test]
fn every_golden_case_parses_to_its_expected_keys_with_lf_and_crlf() {
    let mut count = 0;
    for version in versions() {
        let dir = root().join(&version);
        let mut inputs: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter_map(|n| n.strip_suffix(".input").map(str::to_owned))
            .collect();
        inputs.sort();
        for name in inputs {
            let label = format!("{version}/{name}");
            let input = fs::read_to_string(dir.join(format!("{name}.input"))).unwrap();
            let parsed = parse_colons(&input)
                .unwrap_or_else(|e| panic!("{label}: unexpected Err {:?}", e.code()));
            let expected_path = dir.join(format!("{name}.expected.json"));
            assert!(
                expected_path.is_file(),
                "golden expectation {} is missing",
                expected_path.display()
            );
            assert_json_matches(&label, &parsed, &read_json(&expected_path));
            // CRLF line ends (gpg.exe on Windows) parse to the same keys.
            assert_eq!(
                parse_colons(&input.replace('\n', "\r\n")),
                Ok(parsed),
                "{label} with CRLF"
            );
            count += 1;
        }
    }
    assert_eq!(
        count, 6,
        "the corpus has 6 cases (3 for gpg 2.2.27, 3 for gpg 2.4.4)"
    );
}
