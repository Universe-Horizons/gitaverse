//! The pure pipeline end to end on the fixtures: budgets and their cuts (the shop's and the
//! wave 5 fixtures'), the element limit, test data, test code, build scripts, benches and
//! examples left out, programs linked to what their packages use, the secret marker, and the
//! same bytes for any order of the input (property, the shop and the wave 5 fixtures).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests read fixture files"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_arch_detect::{Budget, DiscoverOptions, discover, plan};
use gitaverse_arch_export::render;
use gitaverse_arch_model::{
    ArchModel, Cut, ExportSections, FileRole, NoteKind, SourceFile, TreeEntry, mermaid_id, validate,
};
use proptest::prelude::*;

use support::{FIXTURES, NEW_FIXTURES, fixture_dir, fixture_model, options_for, read_folder, walk};

/// The fixture `dir` discovered under `budget`, read as the example reads it.
fn under_budget(dir: &str, budget: &Budget) -> (Vec<Cut>, ArchModel) {
    let root = fixture_dir(dir);
    let tree = walk::walk(&root, budget).tree;
    let planned = plan(&tree, budget);
    let files = walk::read(&root, &planned);
    let options = DiscoverOptions {
        cuts: planned.cuts.clone(),
        ..options_for(&root)
    };
    (planned.cuts, discover(&tree, &files, &options).unwrap())
}

#[test]
fn each_low_budget_cuts_the_plan_and_the_rest_still_makes_a_valid_model() {
    let base = Budget::default();
    let cases = [
        (
            "files listed",
            Budget {
                max_files_listed: 5,
                ..base
            },
        ),
        (
            "files read",
            Budget {
                max_files_read: 4,
                ..base
            },
        ),
        (
            "bytes per file",
            Budget {
                max_source_bytes: 200,
                max_manifest_bytes: 300,
                ..base
            },
        ),
        (
            "bytes in all",
            Budget {
                max_total_bytes: 2_000,
                ..base
            },
        ),
    ];
    for (limit, budget) in cases {
        // The listing budget is applied by the walk; the plan applies it again to a longer tree.
        let (cuts, model) = if limit == "files listed" {
            let root = fixture_dir("polyglot/v3");
            let (tree, _) = read_folder(&root);
            let planned = plan(&tree, &budget);
            let files = walk::read(&root, &planned);
            let options = DiscoverOptions {
                cuts: planned.cuts.clone(),
                ..options_for(&root)
            };
            (planned.cuts, discover(&tree, &files, &options).unwrap())
        } else {
            under_budget("polyglot/v3", &budget)
        };
        assert!(cuts.iter().any(|c| &*c.limit == limit), "{limit}: {cuts:?}");
        validate(&model).unwrap();
        for c in &cuts {
            assert!(
                model.coverage.cuts.contains(c),
                "the plan's cut reaches the coverage: {c:?}"
            );
        }
    }
}

#[test]
fn each_low_budget_cuts_the_new_fixtures_and_the_rest_still_makes_a_valid_model() {
    let base = Budget::default();
    let cases = [
        (
            "files read",
            Budget {
                max_files_read: 3,
                ..base
            },
        ),
        (
            "bytes per file",
            Budget {
                max_source_bytes: 150,
                max_manifest_bytes: 200,
                ..base
            },
        ),
        (
            "bytes in all",
            Budget {
                max_total_bytes: 1_500,
                ..base
            },
        ),
    ];
    for dir in NEW_FIXTURES {
        for (limit, budget) in &cases {
            let (cuts, model) = under_budget(dir, budget);
            assert!(
                cuts.iter().any(|c| &*c.limit == *limit),
                "{dir} {limit}: {cuts:?}"
            );
            validate(&model).unwrap();
            for c in &cuts {
                assert!(model.coverage.cuts.contains(c), "{dir}: {c:?}");
            }
        }
        // A quick read (no source files) cuts nothing here and still makes a valid model.
        let (cuts, model) = under_budget(dir, &Budget::quick());
        assert_eq!(cuts, [], "{dir}");
        validate(&model).unwrap();
        assert_eq!(
            model.containers.len(),
            fixture_model(dir).containers.len(),
            "{dir}: the manifests and deployment files alone give every container"
        );
    }
}

#[test]
fn the_cuts_a_caller_passes_reach_the_coverage() {
    let root = fixture_dir("cargo-mini");
    let (tree, files) = read_folder(&root);
    let cut = Cut {
        limit: Arc::from("directories"),
        detail: Arc::from("20000 directories is the limit (3 were left out)"),
    };
    let options = DiscoverOptions {
        cuts: vec![cut.clone()],
        ..options_for(&root)
    };
    let model = discover(&tree, &files, &options).unwrap();
    assert_eq!(model.coverage.cuts, [cut]);
}

#[test]
fn a_low_element_limit_cuts_every_kind_it_must_and_the_model_validates() {
    let root = fixture_dir("polyglot/v3");
    let (tree, files) = read_folder(&root);
    let full = discover(&tree, &files, &options_for(&root)).unwrap();
    let options = DiscoverOptions {
        max_elements: 2,
        ..options_for(&root)
    };
    let model = discover(&tree, &files, &options).unwrap();
    validate(&model).unwrap();

    let counts = |m: &ArchModel| -> BTreeMap<&'static str, usize> {
        BTreeMap::from([
            ("actors", m.actors.len()),
            ("external systems", m.externals.len()),
            ("containers", m.containers.len()),
            ("components", m.components.len()),
            ("entities", m.entities.len()),
            ("environments", m.environments.len()),
            ("pipelines", m.pipelines.len()),
            ("jobs", m.pipelines.iter().map(|p| p.jobs.len()).sum()),
            ("flows", m.flows.len()),
            ("config names", m.config.len()),
        ])
    };
    let cuts: Vec<&str> = model
        .coverage
        .cuts
        .iter()
        .filter(|c| &*c.limit == "elements per kind")
        .map(|c| &*c.detail)
        .collect();
    for (kind, n) in counts(&model) {
        assert!(n <= 2, "{kind}: {n}");
    }
    for (kind, before) in counts(&full) {
        let cut = cuts
            .iter()
            .filter(|d| d.starts_with(&format!("{kind}: ")))
            .count();
        assert_eq!(cut, usize::from(before > 2), "{kind}: {cuts:?}");
    }
    assert!(model.relations.len() <= 2);
    // Nothing names a dropped element: `validate` above checks every reference.
}

/// A tree and its files from `(path, text)` pairs, each file read with the role a detector
/// wants (or as source when none does: `discover` must leave it out all the same).
fn files_of(pairs: &[(&str, &str)]) -> (Vec<TreeEntry>, Vec<SourceFile>) {
    let tree = pairs
        .iter()
        .map(|(p, t)| TreeEntry {
            path: Arc::from(*p),
            size: Some(t.len() as u64),
        })
        .collect();
    let files = pairs
        .iter()
        .map(|(p, t)| SourceFile {
            path: Arc::from(*p),
            role: gitaverse_arch_manifests::wanted(p, None)
                .or_else(|| gitaverse_arch_code::wanted(p, None))
                .map_or(FileRole::Source, |w| w.role),
            text: Arc::from(*t),
        })
        .collect();
    (tree, files)
}

fn coverage_notes(m: &ArchModel) -> Vec<String> {
    m.notes
        .iter()
        .filter(|n| n.kind == NoteKind::Coverage)
        .map(|n| n.text.to_string())
        .collect()
}

#[test]
fn test_data_gives_no_element_and_is_counted() {
    let (tree, files) = files_of(&[
        (
            "package.json",
            r#"{"name": "app", "scripts": {"start": "node a.js"}}"#,
        ),
        (
            "tests/fixtures/shop/package.json",
            r#"{"name": "shop-api", "scripts": {"start": "node s.js"}, "dependencies": {"stripe": "1"}}"#,
        ),
        (
            "tests/fixtures/shop/docker-compose.yml",
            "services:\n  db:\n    image: postgres:16\n",
        ),
    ]);
    // Whether the plan chose them or a caller passed them.
    let planned = plan(&tree, &Budget::default());
    assert_eq!(planned.test_data_files, 2);
    assert!(planned.wanted.iter().all(|w| !w.path.starts_with("tests/")));
    let m = discover(&tree, &files, &DiscoverOptions::default()).unwrap();
    assert!(
        m.containers.iter().all(|c| &*c.name == "app"),
        "{:?}",
        m.containers
    );
    assert_eq!(m.externals, []);
    assert_eq!(m.environments, []);
    assert_eq!(
        coverage_notes(&m),
        ["2 files in test data folders (fixtures, testdata, golden, snapshots) were not read."]
    );
}

#[test]
fn test_code_gives_no_external_system_and_is_counted() {
    let (tree, files) = files_of(&[
        (
            "package.json",
            r#"{"name": "app", "scripts": {"start": "node src/app.js"}}"#,
        ),
        ("src/app.ts", "import Stripe from 'stripe';\n"),
        (
            "src/app.test.ts",
            "import sendgrid from '@sendgrid/mail';\n",
        ),
        ("tests/api.ts", "import { Client } from 'pg';\n"),
        ("src/tests.rs", "use redis::Client;\n"),
    ]);
    let planned = plan(&tree, &Budget::default());
    let chosen: Vec<&str> = planned.wanted.iter().map(|w| &*w.path).collect();
    assert_eq!(chosen, ["package.json", "src/app.ts"]);
    let by_plan: Vec<SourceFile> = files
        .iter()
        .filter(|f| chosen.contains(&&*f.path))
        .cloned()
        .collect();
    for given in [by_plan, files] {
        let m = discover(&tree, &given, &DiscoverOptions::default()).unwrap();
        let ext: Vec<String> = m.externals.iter().map(|e| e.id.to_string()).collect();
        assert_eq!(ext, ["ext:stripe"]);
        assert_eq!(
            coverage_notes(&m),
            ["3 test source files (tests folders, tests.rs, *.test.*) were not read."]
        );
    }
}

#[test]
fn build_scripts_benches_and_examples_give_no_external_system_and_are_counted() {
    let (tree, files) = files_of(&[
        (
            "package.json",
            r#"{"name": "app", "scripts": {"start": "node src/app.js"}}"#,
        ),
        ("src/app.ts", "import Stripe from 'stripe';\n"),
        (
            "examples/demo.ts",
            "import sendgrid from '@sendgrid/mail';\n",
        ),
        ("benches/load.ts", "import twilio from 'twilio';\n"),
        (
            "tools/gen/Cargo.toml",
            "[package]\nname = \"gen\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        (
            "tools/gen/build.rs",
            "use std::process::Command;\n\nfn main() {\n    let _ = Command::new(\"docker\").status();\n}\n",
        ),
    ]);
    let planned = plan(&tree, &Budget::default());
    let chosen: Vec<&str> = planned.wanted.iter().map(|w| &*w.path).collect();
    assert_eq!(
        chosen,
        ["package.json", "tools/gen/Cargo.toml", "src/app.ts"]
    );
    let by_plan: Vec<SourceFile> = files
        .iter()
        .filter(|f| chosen.contains(&&*f.path))
        .cloned()
        .collect();
    for given in [by_plan, files] {
        let m = discover(&tree, &given, &DiscoverOptions::default()).unwrap();
        let ext: Vec<String> = m.externals.iter().map(|e| e.id.to_string()).collect();
        assert_eq!(ext, ["ext:stripe"]);
        assert_eq!(
            coverage_notes(&m),
            [
                "3 build, bench and example source files (build.rs, benches, examples) were not read."
            ]
        );
        assert!(
            m.notes
                .iter()
                .filter(|n| n.kind == NoteKind::Coverage)
                .all(|n| n.about.is_empty() && n.evidence.is_empty()),
            "a count names nothing and cites nothing"
        );
    }
}

#[test]
fn deployment_files_under_examples_give_no_part_and_are_counted() {
    let (tree, files) = files_of(&[
        (
            "k8s/deployment.yaml",
            "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: api\nspec:\n  template:\n    spec:\n      containers:\n        - name: api\n          image: shop/api:1\n",
        ),
        (
            "examples/k8s/deployment.yaml",
            "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: sample-app\nspec:\n  template:\n    spec:\n      containers:\n        - name: sample-app\n          image: sample/app:1\n",
        ),
        (
            "examples/terraform/main.tf",
            "resource \"aws_s3_bucket\" \"assets\" {}\n",
        ),
        (
            "examples/helm/Chart.yaml",
            "apiVersion: v2\nname: sample\nversion: 0.1.0\n",
        ),
    ]);
    let planned = plan(&tree, &Budget::default());
    let chosen: Vec<&str> = planned.wanted.iter().map(|w| &*w.path).collect();
    assert_eq!(chosen, ["k8s/deployment.yaml"]);
    let by_plan: Vec<SourceFile> = files
        .iter()
        .filter(|f| chosen.contains(&&*f.path))
        .cloned()
        .collect();
    for given in [by_plan, files] {
        let m = discover(&tree, &given, &DiscoverOptions::default()).unwrap();
        let names: Vec<&str> = m.containers.iter().map(|c| &*c.name).collect();
        assert!(names.contains(&"api"), "{names:?}");
        let all = format!("{m:?}");
        assert!(!all.contains("sample-app"), "{all}");
        assert!(!all.contains("Amazon S3"), "{all}");
        assert!(
            m.coverage.not_found.iter().any(|d| &**d == "helm"),
            "{:?}",
            m.coverage.not_found
        );
        assert_eq!(
            coverage_notes(&m),
            [
                "3 files under examples (manifests, deployment files, schemas, env files) were not read."
            ]
        );
    }
}

#[test]
fn an_example_app_under_examples_is_no_service_and_is_counted() {
    let (tree, files) = files_of(&[
        (
            "package.json",
            r#"{"name": "shop", "scripts": {"start": "node src/server.js"}}"#,
        ),
        ("src/server.ts", "import Stripe from 'stripe';\n"),
        (
            "examples/shop/package.json",
            r#"{"name": "shop-example", "scripts": {"start": "node index.js"}, "dependencies": {"pg": "8.0.0"}}"#,
        ),
        (
            "examples/shop/index.ts",
            "import sendgrid from '@sendgrid/mail';\n",
        ),
        (
            "examples/shop/.env.example",
            "SHOP_EXAMPLE_TOKEN=placeholder\n",
        ),
        (
            "packages/sdk/examples/widget/package.json",
            r#"{"name": "widget-example", "scripts": {"start": "node index.js"}}"#,
        ),
        (
            "examples/shop/fixtures/package.json",
            r#"{"name": "fixture-app", "scripts": {"start": "node index.js"}}"#,
        ),
        (
            "my-examples/demo/package.json",
            r#"{"name": "demo-app", "scripts": {"start": "node index.js"}}"#,
        ),
    ]);
    let planned = plan(&tree, &Budget::default());
    let chosen: Vec<&str> = planned.wanted.iter().map(|w| &*w.path).collect();
    assert_eq!(
        chosen,
        [
            "my-examples/demo/package.json",
            "package.json",
            "src/server.ts"
        ]
    );
    let by_plan: Vec<SourceFile> = files
        .iter()
        .filter(|f| chosen.contains(&&*f.path))
        .cloned()
        .collect();
    for given in [by_plan, files] {
        let m = discover(&tree, &given, &DiscoverOptions::default()).unwrap();
        let all = format!("{m:?}");
        for absent in [
            "shop-example",
            "widget-example",
            "fixture-app",
            "sendgrid",
            "SendGrid",
            "SHOP_EXAMPLE_TOKEN",
        ] {
            assert!(!all.contains(absent), "{absent}: {all}");
        }
        assert!(all.contains("demo-app"), "my-examples/ is read: {all}");
        assert_eq!(
            coverage_notes(&m),
            [
                "1 build, bench or example source file (build.rs, benches, examples) was not read.",
                "1 file in test data folders (fixtures, testdata, golden, snapshots) was not read.",
                "3 files under examples (manifests, deployment files, schemas, env files) were not read.",
            ]
        );
    }
}

#[test]
fn a_program_is_linked_as_inferred_to_what_its_packages_use() {
    let (tree, files) = files_of(&[
        (
            "packages/pay/package.json",
            r#"{"name": "@shop/pay", "version": "1.0.0"}"#,
        ),
        (
            "packages/pay/src/index.ts",
            "import Stripe from 'stripe';\nexport const stripe = (key: string) => new Stripe(key);\n",
        ),
        (
            "services/api/package.json",
            r#"{"name": "@shop/api", "scripts": {"start": "node dist/main.js"}, "dependencies": {"@shop/pay": "1.0.0"}}"#,
        ),
        (
            "services/api/src/main.ts",
            "import { stripe } from '@shop/pay';\n",
        ),
    ]);
    let m = discover(&tree, &files, &DiscoverOptions::default()).unwrap();
    let froms: Vec<String> = m
        .relations
        .iter()
        .filter(|r| r.to.as_str() == "ext:stripe")
        .map(|r| format!("{} {:?}", r.from, r.confidence))
        .collect();
    assert_eq!(
        froms,
        [
            "cmp:packages/pay Heuristic",
            "ctr:services/api#api Heuristic"
        ]
    );
    let service = m
        .relations
        .iter()
        .find(|r| r.from.as_str() == "ctr:services/api#api" && r.to.as_str() == "ext:stripe")
        .unwrap();
    let from = mermaid_id(&service.from);
    let to = mermaid_id(&service.to);
    let doc = render(&m, &ExportSections::default(), "", None);
    let links: Vec<&str> = doc
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(&format!("{from} ")) && l.ends_with(&format!(" {to}")))
        .collect();
    assert!(!links.is_empty(), "the service's link is drawn:\n{doc}");
    for l in links {
        assert!(
            l.starts_with(&format!("{from} -.->")),
            "the inferred link is dotted: {l}"
        );
    }
}

#[test]
fn the_secret_marker_is_in_no_model_and_no_document() {
    // Every new fixture holds the marker on disk, so the check below means something for it.
    for dir in NEW_FIXTURES {
        let root = fixture_dir(dir);
        let (tree, _) = read_folder(&root);
        assert!(
            tree.iter()
                .any(|t| std::fs::read_to_string(root.join(&*t.path))
                    .is_ok_and(|text| text.contains("placeholder-value"))),
            "{dir} holds the marker"
        );
    }
    for (name, dir) in FIXTURES {
        let m = fixture_model(dir);
        let json = serde_json::to_string(&m).unwrap();
        assert!(!json.contains("placeholder-value"), "{name}: the model");
        let doc = render(&m, &ExportSections::default(), "", None);
        assert!(!doc.contains("placeholder-value"), "{name}: the document");
    }
}

fn shuffled(seed: u64, n: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let mut state = seed | 1;
    for i in (1..n).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let j = usize::try_from(state % (i as u64 + 1)).unwrap();
        order.swap(i, j);
    }
    order
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]
    #[test]
    fn any_order_of_the_tree_and_the_files_gives_the_same_bytes(a in any::<u64>(), b in any::<u64>()) {
        let root = fixture_dir("polyglot/v3");
        let (tree, files) = read_folder(&root);
        let options = options_for(&root);
        let expected = serde_json::to_string(&discover(&tree, &files, &options).unwrap()).unwrap();
        let tree2: Vec<TreeEntry> = shuffled(a, tree.len()).into_iter().map(|i| tree[i].clone()).collect();
        let files2: Vec<SourceFile> = shuffled(b, files.len()).into_iter().map(|i| files[i].clone()).collect();
        let got = serde_json::to_string(&discover(&tree2, &files2, &options).unwrap()).unwrap();
        prop_assert_eq!(got, expected);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]
    #[test]
    fn any_order_of_a_new_fixture_gives_the_same_bytes(a in any::<u64>(), b in any::<u64>()) {
        for dir in NEW_FIXTURES {
            let root = fixture_dir(dir);
            let (tree, files) = read_folder(&root);
            let options = options_for(&root);
            let expected = serde_json::to_string(&discover(&tree, &files, &options).unwrap()).unwrap();
            let tree2: Vec<TreeEntry> = shuffled(a, tree.len()).into_iter().map(|i| tree[i].clone()).collect();
            let files2: Vec<SourceFile> = shuffled(b, files.len()).into_iter().map(|i| files[i].clone()).collect();
            let got = serde_json::to_string(&discover(&tree2, &files2, &options).unwrap()).unwrap();
            prop_assert_eq!(got, expected, "{}", dir);
        }
    }
}
