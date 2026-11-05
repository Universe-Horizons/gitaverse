//! The crate-graph check over a small plan and synthetic `cargo metadata`.

use super::*;

const PLAN: &str = "\
# Plan

## 2. Crate map

| TypeScript source | TS tests | Rust crate | Layer | Wave | Notes |
|---|---|---|---|---|---|
| `packages/kernel` | 1 | `gitaverse-kernel` | L0 | 1 | |
| `packages/domain/src/text` | (above) | `gitaverse-domain` (module `text`) | L1 | 1 | |
| `packages/git-cli-exec` | 1 | `gitaverse-git-exec` | L4 | 1 | |
| `packages/testing` | 1 | `gitaverse-testing` | test | 2 | |
| `packages/tooling` | 5 | `gitaverse-xtask` | tool | 2 | |

## 3. Crate dependency graph

```mermaid
graph TD
  kernel --> domain
```

| Crate | Wave | May depend on (workspace) | Key third-party dependencies |
|---|---|---|---|
| `gitaverse-kernel` | 1 | none | serde, futures-lite (no tracing-subscriber) |
| `gitaverse-domain` | 1 | kernel | serde, memchr |
| `gitaverse-git-exec` | 1 | kernel, domain | regex (dev: async-process) |
| `gitaverse-testing` | 2 | kernel, domain | proptest |
| `gitaverse-adapter-gpg`, `-credentials` | 3 | kernel, domain | |
| `gitaverse-adapter-hosting-*` | 3 | kernel | serde_json |
| `gitaverse-api` | 5 | kernel, domain | serde |
| `gitaverse-api-*` | 5 | as `api`, plus `api` | serde |
| `gitaverse-app-testing` | 4 | api, git-exec (and its parts), testing | |
| `gitaverse-host` | 5 | every production crate | none |
| `gitaverse-xtask` | 2 | none (reads `cargo metadata`) | serde |

Rules:

- Test crates (`testing`, `app-testing`) appear only in `[dev-dependencies]` of production crates.
- `kernel` and `domain` do no I/O and spawn nothing. The check enforces it (no `async-process`, `async-io` or `notify` in those crates).

## 4. Next

| Crate | Wave | May depend on (workspace) | Key third-party dependencies |
|---|---|---|---|
| `gitaverse-ignored` | 9 | everything | |
";

fn plan() -> Plan {
    Plan::parse(PLAN).unwrap()
}

fn names(set: &BTreeSet<String>) -> Vec<&str> {
    set.iter().map(String::as_str).collect()
}

fn members(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn parses_the_crate_map_layers() {
    let p = plan();
    assert_eq!(p.layers.get("gitaverse-domain").unwrap(), "L1");
    assert_eq!(p.layers.get("gitaverse-xtask").unwrap(), "tool");
    assert_eq!(p.layers.len(), 5);
}

#[test]
fn parses_rows_with_shorthand_names_and_patterns() {
    let p = plan();
    assert_eq!(p.rules.len(), 11);
    assert_eq!(
        p.rules[4].crates,
        vec![
            CratePattern::Exact("gitaverse-adapter-gpg".to_owned()),
            CratePattern::Exact("gitaverse-adapter-credentials".to_owned()),
        ]
    );
    assert_eq!(
        p.rules[5].crates,
        vec![CratePattern::Prefix(
            "gitaverse-adapter-hosting-".to_owned()
        )]
    );
    assert!(p.rules[10].allowed.is_empty(), "remarks are not crates");
}

#[test]
fn parses_the_test_crate_and_pure_crate_rules() {
    let p = plan();
    assert_eq!(
        names(&p.test_crates),
        vec!["gitaverse-app-testing", "gitaverse-testing"]
    );
    assert_eq!(
        names(&p.pure_crates),
        vec!["gitaverse-domain", "gitaverse-kernel"]
    );
    assert_eq!(
        names(&p.io_crates),
        vec!["async-io", "async-process", "notify"]
    );
}

#[test]
fn a_plan_without_the_rules_is_a_parse_error() {
    let without_rules = PLAN.replace("Test crates (", "Crates (");
    assert_eq!(
        Plan::parse(&without_rules).unwrap_err().code(),
        ErrorCode::ParseError
    );
    let without_pure = PLAN.replace("do no I/O", "do I/O");
    assert_eq!(
        Plan::parse(&without_pure).unwrap_err().code(),
        ErrorCode::ParseError
    );
    assert_eq!(
        Plan::parse("# nothing").unwrap_err().code(),
        ErrorCode::ParseError
    );
}

#[test]
fn exact_rows_win_over_patterns() {
    let p = plan();
    let all = members(&["gitaverse-kernel", "gitaverse-domain", "gitaverse-api"]);
    assert_eq!(
        names(&p.allowed_for("gitaverse-api", &all).unwrap()),
        vec!["gitaverse-domain", "gitaverse-kernel"]
    );
    assert_eq!(
        names(&p.allowed_for("gitaverse-api-local", &all).unwrap()),
        vec!["gitaverse-api", "gitaverse-domain", "gitaverse-kernel"]
    );
    assert_eq!(
        names(
            &p.allowed_for("gitaverse-adapter-hosting-gitea", &all)
                .unwrap()
        ),
        vec!["gitaverse-kernel"]
    );
    assert!(p.allowed_for("gitaverse-unknown", &all).is_none());
}

#[test]
fn and_its_parts_adds_what_that_crate_may_depend_on() {
    let p = plan();
    let all = members(&[]);
    assert_eq!(
        names(&p.allowed_for("gitaverse-app-testing", &all).unwrap()),
        vec![
            "gitaverse-api",
            "gitaverse-domain",
            "gitaverse-git-exec",
            "gitaverse-kernel",
            "gitaverse-testing"
        ]
    );
}

#[test]
fn every_production_crate_excludes_test_crates_tools_and_itself() {
    let p = plan();
    let all = members(&[
        "gitaverse-kernel",
        "gitaverse-testing",
        "gitaverse-xtask",
        "gitaverse-host",
        "gitaverse-new",
    ]);
    assert_eq!(
        names(&p.allowed_for("gitaverse-host", &all).unwrap()),
        vec!["gitaverse-kernel", "gitaverse-new"]
    );
}

fn dep(name: &str, kind: Option<&str>) -> Dependency {
    Dependency {
        name: name.to_owned(),
        kind: kind.map(str::to_owned),
        target: None,
    }
}

fn package(name: &str, deps: Vec<Dependency>) -> Package {
    Package {
        name: name.to_owned(),
        id: format!("path+file:///ws/crates/{name}#0.0.0"),
        dependencies: deps,
    }
}

fn metadata(packages: Vec<Package>) -> Metadata {
    Metadata {
        workspace_members: packages.iter().map(|p| p.id.clone()).collect(),
        packages,
    }
}

fn messages(report: &Report, severity: Severity) -> Vec<String> {
    report
        .findings
        .iter()
        .filter(|f| f.severity == severity)
        .map(|f| f.message.clone())
        .collect()
}

fn base() -> Vec<Package> {
    vec![
        package(
            "gitaverse-kernel",
            vec![dep("serde", None), dep("futures-lite", None)],
        ),
        package(
            "gitaverse-domain",
            vec![dep("gitaverse-kernel", None), dep("memchr", None)],
        ),
        package(
            "gitaverse-testing",
            vec![dep("gitaverse-kernel", None), dep("proptest", None)],
        ),
    ]
}

#[test]
fn a_workspace_that_follows_the_table_passes() {
    let report = check(&plan(), &metadata(base()));
    assert_eq!(report.crates, 3);
    assert_eq!(report.edges, 6);
    assert!(report.findings.is_empty(), "{:?}", report.findings);
}

#[test]
fn an_edge_the_table_does_not_allow_is_an_error() {
    let mut packages = base();
    packages[0].dependencies.push(dep("gitaverse-domain", None));
    let report = check(&plan(), &metadata(packages));
    assert_eq!(
        messages(&report, Severity::Error),
        vec![
            "`gitaverse-kernel` has a dependency on `gitaverse-domain`, which rust-port-plan.md \
             §3 does not allow"
        ]
    );
}

#[test]
fn test_crates_are_allowed_only_as_dev_dependencies_of_production_crates() {
    let mut packages = base();
    packages[1]
        .dependencies
        .push(dep("gitaverse-testing", Some("dev")));
    let findings = check(&plan(), &metadata(packages.clone())).findings;
    assert!(findings.is_empty(), "{findings:?}");
    packages[1]
        .dependencies
        .push(dep("gitaverse-testing", None));
    assert_eq!(
        messages(&check(&plan(), &metadata(packages)), Severity::Error),
        vec![
            "`gitaverse-domain` has a dependency on the test crate `gitaverse-testing`; test \
             crates belong in [dev-dependencies]"
        ]
    );
}

#[test]
fn a_dev_dependency_on_a_production_crate_must_be_allowed() {
    let mut packages = base();
    packages.push(package(
        "gitaverse-git-exec",
        vec![dep("gitaverse-kernel", None)],
    ));
    packages[0]
        .dependencies
        .push(dep("gitaverse-git-exec", Some("dev")));
    assert_eq!(
        messages(&check(&plan(), &metadata(packages)), Severity::Error),
        vec![
            "`gitaverse-kernel` has a dev-dependency on `gitaverse-git-exec`, which is neither \
             allowed by rust-port-plan.md §3 nor a test crate"
        ]
    );
}

#[test]
fn pure_crates_may_not_depend_on_io_crates_outside_dev_dependencies() {
    let mut packages = base();
    packages[1]
        .dependencies
        .push(dep("async-process", Some("dev")));
    // Not an error (the row does not list it, so it is only a warning).
    let report = check(&plan(), &metadata(packages.clone()));
    assert_eq!(messages(&report, Severity::Error), Vec::<String>::new());
    packages[1].dependencies.push(dep("async-io", None));
    assert_eq!(
        messages(&check(&plan(), &metadata(packages)), Severity::Error),
        vec![
            "`gitaverse-domain` does no I/O (rust-port-plan.md §3) but has a dependency on `async-io`"
        ]
    );
}

#[test]
fn banned_crates_are_errors_in_every_section() {
    let mut packages = base();
    packages[2].dependencies.push(dep("tokio", Some("dev")));
    packages[2].dependencies.push(dep("git2", Some("build")));
    assert_eq!(
        messages(&check(&plan(), &metadata(packages)), Severity::Error),
        vec![
            "`gitaverse-testing` has a build-dependency on `git2`, which the port excludes",
            "`gitaverse-testing` has a dev-dependency on `tokio`, which the port excludes",
        ]
    );
}

#[test]
fn third_party_dependencies_missing_from_the_row_are_warnings() {
    let mut packages = base();
    // Remarks are part of the cell: `tracing-subscriber` is mentioned, `tracing` (only inside
    // the longer name) is not.
    packages[0].dependencies.push(dep("tracing", None));
    packages[0]
        .dependencies
        .push(dep("tracing-subscriber", None));
    packages[0].dependencies.push(dep("tempfile", Some("dev")));
    let report = check(&plan(), &metadata(packages));
    assert!(
        messages(&report, Severity::Error).is_empty(),
        "{:?}",
        messages(&report, Severity::Error)
    );
    assert_eq!(
        messages(&report, Severity::Warning),
        vec![
            "`gitaverse-kernel` has a dependency on `tracing`, which its rust-port-plan.md §3 \
             row does not list (outside its dev remarks)",
            "`gitaverse-kernel` has a dev-dependency on `tempfile`, which its rust-port-plan.md \
             §3 row does not list",
        ]
    );
}

#[test]
fn a_dev_remark_lists_dev_dependencies_only() {
    let mut packages = base();
    packages.push(package(
        "gitaverse-git-exec",
        vec![
            dep("gitaverse-kernel", None),
            dep("regex", None),
            dep("async-process", Some("dev")),
            dep("regex", Some("dev")),
        ],
    ));
    let report = check(&plan(), &metadata(packages.clone()));
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    packages[3].dependencies.push(dep("async-process", None));
    assert_eq!(
        messages(&check(&plan(), &metadata(packages)), Severity::Warning),
        vec![
            "`gitaverse-git-exec` has a dependency on `async-process`, which its \
             rust-port-plan.md §3 row does not list (outside its dev remarks)"
        ]
    );
}

#[test]
fn a_crate_may_be_its_own_dev_dependency() {
    let mut packages = base();
    packages[1]
        .dependencies
        .push(dep("gitaverse-domain", Some("dev")));
    let findings = check(&plan(), &metadata(packages)).findings;
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn a_dev_entry_allows_only_a_dev_dependency() {
    let dev_plan = Plan::parse(&PLAN.replace(
        "| `gitaverse-testing` | 2 | kernel, domain | proptest |",
        "| `gitaverse-testing` | 2 | kernel, domain (dev) | proptest |",
    ))
    .unwrap();
    assert_eq!(
        names(&dev_plan.dev_only_for("gitaverse-testing")),
        vec!["gitaverse-domain"]
    );
    let mut packages = base();
    packages[2]
        .dependencies
        .push(dep("gitaverse-domain", Some("dev")));
    let findings = check(&dev_plan, &metadata(packages.clone())).findings;
    assert!(findings.is_empty(), "{findings:?}");
    packages[2].dependencies.push(dep("gitaverse-domain", None));
    assert_eq!(
        messages(&check(&dev_plan, &metadata(packages)), Severity::Error),
        vec![
            "`gitaverse-testing` has a dependency on `gitaverse-domain`, which \
             rust-port-plan.md §3 allows only as a dev-dependency"
        ]
    );
}

#[test]
fn every_crate_of_a_group_needs_the_required_dev_dependencies() {
    let group_plan = Plan::parse(&PLAN.replace(
        "- `kernel` and `domain` do no I/O",
        "- Every engine crate (`domain`, `git-exec`) has `testing` and `missing` as \
         dev-dependencies.\n- `kernel` and `domain` do no I/O",
    ))
    .unwrap();
    assert_eq!(group_plan.required_dev.len(), 1);
    assert_eq!(
        names(&group_plan.required_dev[0].crates),
        vec!["gitaverse-domain", "gitaverse-git-exec"]
    );
    let packages = base();
    // `missing` is not a workspace member, so only `testing` is required.
    assert_eq!(
        messages(
            &check(&group_plan, &metadata(packages.clone())),
            Severity::Error
        ),
        vec![
            "`gitaverse-domain` lacks the dev-dependency `gitaverse-testing`, which \
             rust-port-plan.md §3 requires of every crate of its group"
        ]
    );
    let mut packages = packages;
    packages[1]
        .dependencies
        .push(dep("gitaverse-testing", Some("dev")));
    let findings = check(&group_plan, &metadata(packages)).findings;
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn a_banned_crate_anywhere_in_the_resolved_graph_is_an_error() {
    let mut meta = metadata(base());
    meta.packages
        .push(package("some-runtime-glue", vec![dep("tokio", None)]));
    meta.packages.push(package("tokio", vec![]));
    assert_eq!(
        messages(&check(&plan(), &meta), Severity::Error),
        vec![
            "`tokio` is in the resolved dependency graph (required by some-runtime-glue), \
             which the port excludes"
        ]
    );
}

#[test]
fn a_direct_only_banned_crate_is_allowed_inside_a_third_party_crate_but_not_declared() {
    let mut meta = metadata(base());
    meta.packages
        .push(package("zbus", vec![dep("async-trait", None)]));
    meta.packages.push(package("async-trait", vec![]));
    let findings = check(&plan(), &meta).findings;
    assert!(findings.is_empty(), "{findings:?}");

    let mut packages = base();
    packages[0].dependencies.push(dep("async-trait", None));
    assert_eq!(
        messages(&check(&plan(), &metadata(packages)), Severity::Error),
        vec!["`gitaverse-kernel` has a dependency on `async-trait`, which the port excludes"]
    );
}

#[test]
fn a_crate_without_a_row_is_an_error_and_target_duplicates_count_once() {
    let mut packages = base();
    packages.push(package("gitaverse-mystery", vec![]));
    let mut unix = dep("memchr", None);
    unix.target = Some("cfg(unix)".to_owned());
    packages[1].dependencies.push(unix);
    let report = check(&plan(), &metadata(packages));
    assert_eq!(report.edges, 6);
    assert_eq!(
        messages(&report, Severity::Error),
        vec!["`gitaverse-mystery` has no row in the rust-port-plan.md §3 dependency table"]
    );
}

#[test]
fn only_workspace_members_are_checked() {
    let mut meta = metadata(base());
    meta.packages
        .push(package("outside", vec![dep("tokio", None)]));
    let findings = check(&plan(), &meta).findings;
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn the_report_lists_errors_before_warnings() {
    let mut packages = base();
    packages[0].dependencies.push(dep("zzz", None));
    packages[0].dependencies.push(dep("gitaverse-domain", None));
    let report = check(&plan(), &metadata(packages));
    let mut out = Vec::new();
    write_report(&report, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "crate-graph: 3 crates, 8 dependency declarations, 1 errors, 1 warnings"
    );
    assert!(lines[1].starts_with("  error: "));
    assert!(lines[2].starts_with("  warning: "));
}

#[test]
fn metadata_json_deserialises() {
    let json = r#"{
        "packages": [{
            "name": "gitaverse-kernel", "id": "k", "version": "0.0.0",
            "dependencies": [
                {"name": "serde", "kind": null, "target": null, "req": "^1"},
                {"name": "proptest", "kind": "dev", "target": null},
                {"name": "rustix", "kind": "dev", "target": "cfg(unix)"}
            ]
        }],
        "workspace_members": ["k"],
        "target_directory": "/t"
    }"#;
    let meta: Metadata = serde_json::from_str(json).unwrap();
    let kinds: Vec<DepKind> = meta.packages[0]
        .dependencies
        .iter()
        .map(Dependency::dep_kind)
        .collect();
    assert_eq!(kinds, vec![DepKind::Normal, DepKind::Dev, DepKind::Dev]);
    assert_eq!(meta.members().len(), 1);
}

#[test]
fn mentions_matches_whole_crate_names_only() {
    assert!(mentions("serde, serde_json", "serde"));
    assert!(mentions("tracing (Unix: rustix)", "rustix"));
    assert!(!mentions("serde_json", "serde"));
    assert!(!mentions("tracing-subscriber", "tracing"));
    assert!(!mentions("", "serde"));
}

#[test]
fn merging_per_platform_metadata_unions_packages_and_members_by_id() {
    let core = package("gitaverse-core", vec![dep("serde", None)]);
    let serde = Package {
        name: "serde".to_owned(),
        id: "registry#serde@1".to_owned(),
        dependencies: vec![],
    };
    let winapi = Package {
        name: "winapi".to_owned(),
        id: "registry#winapi@0.3".to_owned(),
        dependencies: vec![],
    };
    let linux = Metadata {
        packages: vec![core.clone(), serde.clone()],
        workspace_members: vec![core.id.clone()],
    };
    let windows = Metadata {
        packages: vec![core.clone(), serde, winapi],
        workspace_members: vec![core.id.clone()],
    };
    let merged = merge_metadata(vec![linux, windows]);
    let ids: Vec<&str> = merged.packages.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        [core.id.as_str(), "registry#serde@1", "registry#winapi@0.3"]
    );
    assert_eq!(merged.workspace_members, std::slice::from_ref(&core.id));
}
