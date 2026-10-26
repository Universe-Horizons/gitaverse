//! The real rust-port-plan.md stays machine-readable for `check-crate-graph`: it parses, and
//! every crate directory under `crates/` has a row in the §3 table.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use gitaverse_xtask::crate_graph::Plan;
use gitaverse_xtask::repo_root;

fn plan() -> Plan {
    let text = std::fs::read_to_string(repo_root().join("docs/management/rust-port-plan.md"))
        .expect("read the plan");
    Plan::parse(&text).expect("the plan parses")
}

fn crate_dirs() -> BTreeSet<String> {
    std::fs::read_dir(repo_root().join("crates"))
        .unwrap()
        .filter_map(|e| {
            let e = e.ok()?;
            e.path()
                .join("Cargo.toml")
                .is_file()
                .then(|| e.file_name().to_string_lossy().into_owned())
        })
        .collect()
}

#[test]
fn every_workspace_crate_has_a_row_in_the_dependency_table() {
    let plan = plan();
    let members = crate_dirs();
    assert!(members.contains("gitaverse-kernel"));
    for name in &members {
        assert!(
            plan.allowed_for(name, &members).is_some(),
            "{name} has no row in rust-port-plan.md §3"
        );
    }
}

#[test]
fn the_rules_name_the_test_crates_and_the_pure_crates() {
    let plan = plan();
    for test_crate in [
        "gitaverse-test-support",
        "gitaverse-git-fixtures",
        "gitaverse-testing",
        "gitaverse-application-testing",
    ] {
        assert!(plan.test_crates.contains(test_crate), "{test_crate}");
    }
    for pure in [
        "gitaverse-kernel",
        "gitaverse-domain",
        "gitaverse-ports",
        "gitaverse-git-parsers",
    ] {
        assert!(plan.pure_crates.contains(pure), "{pure}");
    }
    assert!(plan.io_crates.contains("async-process"));
    assert_eq!(
        plan.layers.get("gitaverse-xtask").map(String::as_str),
        Some("tool")
    );
}

#[test]
fn the_engine_split_rows_allow_only_downward_edges() {
    let plan = plan();
    let members = crate_dirs();
    let read = plan.allowed_for("gitaverse-git-read", &members).unwrap();
    let write = plan.allowed_for("gitaverse-git-write", &members).unwrap();
    assert!(!read.contains("gitaverse-git-write"));
    assert!(!write.contains("gitaverse-git-read"));
    let engine = plan.allowed_for("gitaverse-git-engine", &members).unwrap();
    for part in ["read", "write", "remote", "rewrite", "blame"] {
        assert!(engine.contains(&format!("gitaverse-git-{part}")), "{part}");
    }
}

/// The workspace itself passes `cargo xtask check-crate-graph --strict` (spawns `cargo
/// metadata`, so it is a real-process test).
#[test]
#[ignore = "real-git"]
fn the_workspace_passes_the_strict_crate_graph_check() {
    let plan = plan();
    let metadata = gitaverse_xtask::crate_graph::load_metadata(&repo_root()).unwrap();
    let report = gitaverse_xtask::crate_graph::check(&plan, &metadata);
    assert_eq!(report.findings, Vec::new());
    assert!(report.crates >= 17);
}
