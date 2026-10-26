//! Port of `packages/tooling/src/traceability.test.ts`, plus the command wrapper.

use super::*;

const CATALOGUE: &str = "
# Feature Catalogue

| ID | Feature | Description | Commercial tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-001 | Graph | lanes | Free | P0 | 0.1.0 | Planned |
| F-002 | WIP | node | Free | P0 | 0.6.0 | Planned |
| F-003 | Minimap | strip | Free | P2 | 1.0.0 | Planned |
| F-004 | MCP | later | Free | P3 | post-1.0 | Planned |

Other table without the right columns:

| Name | Value |
|---|---|
| F-999 | x |
";

const PLAN: &str = "
## 6. Later

| Feature | Version | Owner module(s) |
|---|---|---|
| F-002 | 0.6 | M-01 |

## 7. Traceability (feature → owner)

| Feature | Version | Owner module(s) | Test layers | Note |
|---|---|---|---|---|
| F-001 | 0.1 | M-05, M-06 | G | |
| F-010–F-012 | 0.3 | M-25 | C | |
| F-020..F-021 | 0.3 | M-25 | C | |

## 8. Next
| F-002 | 0.6 | M-01 | | |
";

fn feature(id: &str, target: &str) -> CatalogueFeature {
    CatalogueFeature {
        id: id.to_owned(),
        target: target.to_owned(),
    }
}

// describe('parseFeatureCatalogue')

#[test]
fn reads_id_and_target_version_columns_and_ignores_unrelated_tables() {
    assert_eq!(
        parse_feature_catalogue(CATALOGUE),
        vec![
            feature("F-001", "0.1.0"),
            feature("F-002", "0.6.0"),
            feature("F-003", "1.0.0"),
            feature("F-004", "post-1.0"),
        ]
    );
}

// describe('parseTraceabilityTable')

#[test]
fn only_reads_section_7_and_expands_ranges() {
    let rows = parse_traceability_table(PLAN);
    let ids: Vec<&str> = rows
        .iter()
        .flat_map(|r| r.ids.iter().map(String::as_str))
        .collect();
    assert_eq!(
        ids,
        vec!["F-001", "F-010", "F-011", "F-012", "F-020", "F-021"]
    );
}

// describe('versionValue')

#[test]
fn orders_versions_and_rejects_non_numeric_targets() {
    assert!(version_value("0.6.0").unwrap() < version_value("1.0.0").unwrap_or(0));
    assert_eq!(version_value("0.6"), version_value("0.6.0"));
    assert_eq!(version_value("post-1.0"), None);
}

// describe('checkTraceability')

#[test]
fn reports_in_scope_features_without_an_owner_row() {
    let report = check_traceability(
        &parse_feature_catalogue(CATALOGUE),
        &parse_traceability_table(PLAN),
        DEFAULT_MAX_VERSION,
    );
    assert_eq!(report.checked, 2);
    assert_eq!(report.missing, vec![feature("F-002", "0.6.0")]);
    assert!(report.unknown.contains(&"F-010".to_owned()));
}

#[test]
fn treats_an_empty_owner_cell_as_no_owner() {
    let report = check_traceability(
        &[feature("F-001", "0.1.0")],
        &[TraceabilityRow {
            ids: vec!["F-001".to_owned()],
            owners: "—".to_owned(),
        }],
        DEFAULT_MAX_VERSION,
    );
    assert_eq!(report.missing.len(), 1);
}

// Beyond TypeScript: the script (`scripts/check-traceability.ts`) and edge cases.

#[test]
fn a_reversed_range_expands_to_nothing_and_ids_keep_three_digits() {
    assert!(
        expand_ids("F-012–F-010").is_empty(),
        "{:?}",
        expand_ids("F-012–F-010")
    );
    assert_eq!(expand_ids("F-009 — F-010"), vec!["F-009", "F-010"]);
    assert_eq!(expand_ids("F-1234"), vec!["F-123"]);
}

#[test]
fn version_values_that_overflow_are_rejected() {
    assert_eq!(version_value("99999999999999999999.1"), None);
    assert_eq!(version_value(" 1.2.3 "), Some(1002));
}

fn write_docs(catalogue: &str, plan: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("docs/documentation")).unwrap();
    std::fs::create_dir_all(dir.path().join("docs/management")).unwrap();
    std::fs::write(dir.path().join("docs/documentation/features.md"), catalogue).unwrap();
    std::fs::write(
        dir.path().join("docs/management/implementation-plan.md"),
        plan,
    )
    .unwrap();
    dir
}

fn run(dir: &Path, argv: &[&str]) -> (Result<u8>, String) {
    let mut args = Args::new(argv.iter().map(|s| (*s).to_owned()).collect());
    let mut out = Vec::new();
    let code = command(&mut args, dir, &mut out);
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn the_command_prints_the_gaps_and_is_lenient_without_strict() {
    let dir = write_docs(CATALOGUE, PLAN);
    let (code, out) = run(dir.path(), &[]);
    assert_eq!(code.unwrap(), 0);
    assert_eq!(
        out,
        "traceability: 2 features targeted at <= 0.6, 1 without an owner row\n  \
         missing owner: F-002 (target 0.6.0)\n  \
         note: owner rows for ids not in the catalogue: F-010, F-011, F-012, F-020, F-021\n"
    );
}

#[test]
fn the_command_fails_on_gaps_with_strict_and_honours_max_version() {
    let dir = write_docs(CATALOGUE, PLAN);
    assert_eq!(run(dir.path(), &["--strict"]).0.unwrap(), 1);
    let (code, out) = run(dir.path(), &["--strict", "--max-version", "0.1"]);
    assert_eq!(code.unwrap(), 0);
    assert!(out.starts_with("traceability: 1 features targeted at <= 0.1, 0 without"));
    // `--max-version` without a value falls back to 0.6, as in TypeScript.
    assert!(
        run(dir.path(), &["--max-version"])
            .1
            .contains("targeted at <= 0.6")
    );
}

#[test]
fn the_command_rejects_unknown_options_and_bad_versions() {
    let dir = write_docs(CATALOGUE, PLAN);
    assert_eq!(
        run(dir.path(), &["--nope"]).0.unwrap_err().code(),
        gitaverse_kernel::ErrorCode::InvalidArgument
    );
    assert_eq!(
        run(dir.path(), &["--max-version", "post-1.0"])
            .0
            .unwrap_err()
            .code(),
        gitaverse_kernel::ErrorCode::InvalidArgument
    );
}

#[test]
fn the_command_reports_a_missing_document_as_io() {
    let dir = tempfile::tempdir().unwrap();
    let (code, _) = run(dir.path(), &[]);
    assert_eq!(code.unwrap_err().code(), gitaverse_kernel::ErrorCode::Io);
}
