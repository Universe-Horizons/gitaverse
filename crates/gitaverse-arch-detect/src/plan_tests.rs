//! Unit tests of the read plan.

use std::sync::Arc;

use gitaverse_arch_model::{FileRole, TreeEntry};

use super::{LIMIT_FILE_BYTES, LIMIT_FILES_LISTED, LIMIT_FILES_READ, LIMIT_TOTAL_BYTES, plan};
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
