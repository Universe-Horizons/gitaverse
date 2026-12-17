//! Unit tests of the read plan.

use std::sync::Arc;

use gitaverse_arch_model::{FileRole, TreeEntry};

use super::{
    LIMIT_FILE_BYTES, LIMIT_FILES_LISTED, LIMIT_FILES_READ, LIMIT_TOTAL_BYTES, LeftOut,
    left_out_counts, plan,
};
use crate::Budget;

fn tree(paths: &[(&str, u64)]) -> Vec<TreeEntry> {
    paths
        .iter()
        .map(|(p, s)| TreeEntry {
            path: Arc::from(*p),
            size: Some(*s),
        })
        .collect()
}

fn shop() -> Vec<TreeEntry> {
    tree(&[
        ("services/api/src/server.ts", 400),
        ("services/api/package.json", 300),
        ("docker-compose.yml", 200),
        (".github/workflows/ci.yml", 100),
        ("services/api/prisma/schema.prisma", 500),
        (".env.example", 50),
        ("README.md", 10),
        ("services/api/src/server.test.ts", 10),
        ("services/api/tests/api.ts", 10),
        ("crates/x/src/tests.rs", 10),
        ("crates/x/tests/fixtures/package.json", 10),
        ("crates/x/tests/package.json", 10),
    ])
}

#[test]
fn files_are_wanted_by_role_then_path_without_test_data_or_test_code() {
    let p = plan(&shop(), &Budget::default());
    let wanted: Vec<(&str, FileRole)> = p.wanted.iter().map(|w| (&*w.path, w.role)).collect();
    assert_eq!(
        wanted,
        [
            ("crates/x/tests/package.json", FileRole::Manifest),
            ("services/api/package.json", FileRole::Manifest),
            ("docker-compose.yml", FileRole::Deployment),
            (".github/workflows/ci.yml", FileRole::Pipeline),
            ("services/api/prisma/schema.prisma", FileRole::Schema),
            (".env.example", FileRole::EnvNames),
            ("services/api/src/server.ts", FileRole::Source),
        ]
    );
    assert_eq!(p.test_data_files, 1);
    assert_eq!(p.cuts, []);
}

#[test]
fn the_order_of_the_tree_does_not_change_the_plan() {
    let mut t = shop();
    let one = plan(&t, &Budget::default());
    t.reverse();
    assert_eq!(plan(&t, &Budget::default()), one);
}

#[test]
fn each_limit_of_the_budget_produces_its_cut() {
    let limits = |b: Budget| -> Vec<String> {
        plan(&shop(), &b)
            .cuts
            .iter()
            .map(|c| format!("{}: {}", c.limit, c.detail))
            .collect()
    };
    let base = Budget::default();
    assert_eq!(
        limits(Budget {
            max_files_listed: 3,
            ..base
        }),
        [format!(
            "{LIMIT_FILES_LISTED}: 3 files is the limit (9 files were left out)"
        )]
    );
    assert_eq!(
        limits(Budget {
            max_files_read: 2,
            ..base
        }),
        [format!(
            "{LIMIT_FILES_READ}: 2 files is the limit (5 files were left out)"
        )]
    );
    assert_eq!(
        limits(Budget {
            max_source_bytes: 100,
            max_manifest_bytes: 250,
            ..base
        }),
        [format!(
            "{LIMIT_FILE_BYTES}: 250 bytes per manifest and 100 per source file are the limits \
             (3 files were left out)"
        )]
    );
    assert_eq!(
        limits(Budget {
            max_total_bytes: 700,
            ..base
        }),
        [format!(
            "{LIMIT_TOTAL_BYTES}: 700 bytes is the limit (3 files were left out)"
        )]
    );
}

#[test]
fn a_file_is_read_up_to_its_roles_limit() {
    let p = plan(
        &shop(),
        &Budget {
            max_source_bytes: 1000,
            ..Budget::default()
        },
    );
    let source = p
        .wanted
        .iter()
        .find(|w| w.role == FileRole::Source)
        .unwrap();
    assert_eq!(source.max_bytes, 1000);
}

fn chosen(paths: &[&str]) -> Vec<(String, FileRole)> {
    let t: Vec<(&str, u64)> = paths.iter().map(|p| (*p, 10)).collect();
    plan(&tree(&t), &Budget::default())
        .wanted
        .iter()
        .map(|w| (w.path.to_string(), w.role))
        .collect()
}

#[test]
fn build_scripts_benches_and_examples_are_left_out() {
    let wanted = chosen(&[
        "crates/x/Cargo.toml",
        "crates/x/build.rs",
        "crates/x/benches/scan.rs",
        "crates/x/examples/demo/main.rs",
        "examples/smoke.ts",
        "packages/a/benches/load.ts",
        "crates/x/src/lib.rs",
    ]);
    assert_eq!(
        wanted,
        [
            ("crates/x/Cargo.toml".to_owned(), FileRole::Manifest),
            ("crates/x/src/lib.rs".to_owned(), FileRole::Source),
        ]
    );
    // A build script at the root, beside the root manifest.
    assert_eq!(
        chosen(&["Cargo.toml", "build.rs"]),
        [("Cargo.toml".to_owned(), FileRole::Manifest)]
    );
}

#[test]
fn near_misses_of_build_scripts_benches_and_examples_are_kept() {
    let paths = [
        "crates/x/Cargo.toml",
        "crates/x/src/build.rs",
        "tools/build.rs",
        "crates/x/src/examples.rs",
        "my-examples/a.rs",
        "benchmarks/a.rs",
        "build.rs",
    ];
    let wanted: Vec<String> = chosen(&paths).into_iter().map(|(p, _)| p).collect();
    assert_eq!(
        wanted,
        [
            "crates/x/Cargo.toml",
            "benchmarks/a.rs",
            "build.rs",
            "crates/x/src/build.rs",
            "crates/x/src/examples.rs",
            "my-examples/a.rs",
            "tools/build.rs",
        ]
    );
}

#[test]
fn manifests_schemas_and_env_files_under_examples_are_left_out() {
    let paths = [
        "examples/demo/package.json",
        "examples/demo/index.ts",
        "examples/demo/.env.example",
        "examples/demo/prisma/schema.prisma",
        "examples/py/pyproject.toml",
        "examples/go/go.mod",
        "examples/jvm/pom.xml",
        "examples/jvm/build.gradle.kts",
        "examples/net/Shop.csproj",
        "examples/rs/Cargo.toml",
        "examples/db/migrations/001_init.sql",
    ];
    for path in paths {
        assert!(
            super::wanted_by_detectors(path, None).is_some(),
            "a detector wants {path}"
        );
    }
    let mut all = paths.to_vec();
    all.push("services/api/package.json");
    assert_eq!(
        chosen(&all),
        [("services/api/package.json".to_owned(), FileRole::Manifest)]
    );
}

#[test]
fn an_examples_folder_at_any_depth_is_left_out() {
    assert_eq!(
        chosen(&[
            "packages/sdk/examples/shop/package.json",
            "a/b/c/examples/d/Dockerfile",
            "crates/x/examples/Cargo.toml",
            "packages/sdk/package.json",
        ]),
        [("packages/sdk/package.json".to_owned(), FileRole::Manifest)]
    );
}

#[test]
fn near_misses_of_examples_folders_are_read() {
    let wanted: Vec<String> = chosen(&[
        "examples-foo/package.json",
        "my-examples/package.json",
        "packages/examples.d/package.json",
        "examples/package.json",
    ])
    .into_iter()
    .map(|(p, _)| p)
    .collect();
    // `examples/package.json` sits in a folder named `examples` (the root's examples folder).
    assert_eq!(
        wanted,
        [
            "examples-foo/package.json",
            "my-examples/package.json",
            "packages/examples.d/package.json",
        ]
    );
}

/// The deployment files of examples that the tests below plan: each one a deployment file
/// that the detectors want.
const EXAMPLE_DEPLOYMENTS: [&str; 9] = [
    "examples/k8s/deployment.yaml",
    "examples/helm/Chart.yaml",
    "examples/helm/values.yaml",
    "examples/terraform/main.tf",
    "examples/pulumi/Pulumi.yaml",
    "examples/cfn/template.yaml",
    "examples/demo/Dockerfile",
    "examples/demo/docker-compose.yml",
    "crates/x/examples/fly.toml",
];

#[test]
fn deployment_files_under_examples_are_left_out() {
    for path in EXAMPLE_DEPLOYMENTS {
        assert_eq!(
            super::wanted_by_detectors(path, None).map(|w| w.role),
            Some(FileRole::Deployment),
            "{path}"
        );
    }
    let mut paths = EXAMPLE_DEPLOYMENTS.to_vec();
    paths.push("k8s/deployment.yaml");
    assert_eq!(
        chosen(&paths),
        [("k8s/deployment.yaml".to_owned(), FileRole::Deployment)]
    );
}

#[test]
fn near_misses_of_example_deployments_are_kept() {
    let paths = [
        "my-examples/k8s/deployment.yaml",
        "k8s/examples.yaml",
        "deploy/examples.tf",
    ];
    let wanted: Vec<(String, FileRole)> = chosen(&paths);
    assert_eq!(
        wanted,
        [
            ("deploy/examples.tf".to_owned(), FileRole::Deployment),
            ("k8s/examples.yaml".to_owned(), FileRole::Deployment),
            (
                "my-examples/k8s/deployment.yaml".to_owned(),
                FileRole::Deployment
            ),
        ]
    );
}

#[test]
fn files_under_examples_are_counted_once_each() {
    let mut paths: Vec<(&str, u64)> = EXAMPLE_DEPLOYMENTS.iter().map(|p| (*p, 10)).collect();
    paths.extend([
        // Listed twice: counted once.
        ("examples/k8s/deployment.yaml", 10),
        // Test data first.
        ("crates/x/tests/fixtures/examples/Dockerfile", 10),
        // Test data first, at any depth under examples too.
        ("examples/demo/fixtures/package.json", 10),
        // Read.
        ("k8s/deployment.yaml", 10),
        ("examples-foo/package.json", 10),
        // Left out like the deployment files.
        ("examples/demo/package.json", 10),
        ("examples/demo/prisma/schema.prisma", 10),
        // Wanted by no detector (pipelines are read at the root only): not counted.
        ("examples/README.md", 10),
        ("examples/.github/workflows/ci.yml", 10),
    ]);
    assert_eq!(
        left_out_counts(&tree(&paths)),
        LeftOut {
            test_data: 2,
            test_code: 0,
            not_the_program: 0,
            example_files: 11,
        }
    );
}

#[test]
fn a_file_left_out_by_two_rules_counts_once_as_a_test() {
    let t = tree(&[
        ("crates/x/Cargo.toml", 10),
        ("crates/x/build.rs", 10),
        ("crates/x/examples/tests/a.rs", 10),
        ("crates/x/benches/a.test.ts", 10),
        ("crates/x/examples/demo.rs", 10),
        ("crates/x/tests/fixtures/examples/a.rs", 10),
        ("crates/x/examples/README.md", 10),
    ]);
    assert_eq!(
        left_out_counts(&t),
        LeftOut {
            test_data: 1,
            test_code: 2,
            not_the_program: 2,
            example_files: 0,
        }
    );
}

#[test]
fn the_quick_budget_lists_two_thousand_files_reads_three_hundred_and_four_mebibytes() {
    let q = Budget::quick();
    assert_eq!(q.max_files_listed, 2_000);
    assert_eq!(q.max_files_read, 300);
    assert_eq!(q.max_total_bytes, 4 * 1024 * 1024);
    assert_eq!(q.max_manifest_bytes, Budget::default().max_manifest_bytes);
    assert!(!q.source_files);
    assert!(Budget::default().source_files);
}

#[test]
fn a_budget_without_source_files_leaves_them_out_with_no_cut() {
    let p = plan(
        &shop(),
        &Budget {
            source_files: false,
            ..Budget::default()
        },
    );
    let wanted: Vec<(&str, FileRole)> = p.wanted.iter().map(|w| (&*w.path, w.role)).collect();
    assert_eq!(
        wanted,
        [
            ("crates/x/tests/package.json", FileRole::Manifest),
            ("services/api/package.json", FileRole::Manifest),
            ("docker-compose.yml", FileRole::Deployment),
            (".github/workflows/ci.yml", FileRole::Pipeline),
            ("services/api/prisma/schema.prisma", FileRole::Schema),
            (".env.example", FileRole::EnvNames),
        ]
    );
    assert_eq!(p.cuts, []);
    assert_eq!(p.test_data_files, 1);
    // The quick budget plans the same files for this small tree.
    assert_eq!(plan(&shop(), &Budget::quick()), p);
}

#[test]
fn a_source_file_left_out_by_design_does_not_count_against_files_read() {
    let p = plan(
        &shop(),
        &Budget {
            source_files: false,
            max_files_read: 6,
            ..Budget::default()
        },
    );
    assert_eq!(p.wanted.len(), 6);
    assert_eq!(p.cuts, []);
}

#[test]
fn the_catalogue_names_the_product_an_image_runs_through_this_crate() {
    let product = crate::product_of_image("postgres:16").unwrap();
    assert_eq!(&*product.name, "PostgreSQL");
    let _: &crate::Product = &product;
    assert_eq!(
        crate::product_of_image("example.invalid/our-own-thing:1"),
        None
    );
}

#[test]
fn the_code_of_a_test_project_is_test_code() {
    assert_eq!(
        chosen(&[
            "src/Shop.Web.Tests/OrderApiTests.cs",
            "src/Shop.UnitTests/Models/OrderTests.cs",
            "tests/IntegrationTests/Api.cs",
            "src/Shop.Test/A.cs",
            "app/src/integrationTest/kotlin/ApiTest.kt",
            "src/Shop.Web.Tests/Shop.Web.Tests.csproj",
            "src/Shop.Web/Program.cs",
            "src/contests/Contest.cs",
            "src/Shop.Testing/Fake.cs",
        ]),
        [
            (
                "src/Shop.Web.Tests/Shop.Web.Tests.csproj".to_owned(),
                FileRole::Manifest
            ),
            ("src/Shop.Testing/Fake.cs".to_owned(), FileRole::Source),
            ("src/Shop.Web/Program.cs".to_owned(), FileRole::Source),
            ("src/contests/Contest.cs".to_owned(), FileRole::Source),
        ]
    );
}
