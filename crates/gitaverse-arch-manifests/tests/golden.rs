//! Golden tests (G): every case under `tests/golden/<detector>/<case>/` (its files under
//! `input/`) against its `facts.expected.json`. `GOLDEN_RECORD=1` rewrites the expected files;
//! review the diff before committing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests read fixture files"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_arch_manifests::{detect, wanted};
use gitaverse_arch_model::{Evidence, Facts, SourceFile, TreeEntry};
use gitaverse_test_support::golden::{assert_json_matches, golden_dir, read_json};

/// The marker word every environment value of the inputs holds.
const MARKER: &str = "placeholder-value";

struct Case {
    name: String,
    dir: PathBuf,
    tree: Vec<TreeEntry>,
    files: Vec<SourceFile>,
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(base, &path, out);
        } else {
            let rel = path.strip_prefix(base).unwrap();
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            out.push(parts.join("/"));
        }
    }
}

fn load(name: String, dir: PathBuf) -> Case {
    let input = dir.join("input");
    let mut paths = Vec::new();
    walk(&input, &input, &mut paths);
    paths.sort();
    let mut tree = Vec::new();
    let mut files = Vec::new();
    for path in paths {
        let bytes = fs::read(input.join(&path)).unwrap();
        let size = u64::try_from(bytes.len()).unwrap();
        if let Some(w) = wanted(&path, Some(size)) {
            files.push(SourceFile {
                path: Arc::from(path.as_str()),
                role: w.role,
                text: Arc::from(String::from_utf8_lossy(&bytes).as_ref()),
            });
        }
        tree.push(TreeEntry {
            path: Arc::from(path.as_str()),
            size: Some(size),
        });
    }
    Case {
        name,
        dir,
        tree,
        files,
    }
}

/// Every case, by detector then name.
fn cases() -> Vec<Case> {
    let root = golden_dir(env!("CARGO_MANIFEST_DIR"), "");
    let mut cases = Vec::new();
    let mut detectors: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    detectors.sort();
    for detector in detectors {
        let mut dirs: Vec<PathBuf> = fs::read_dir(&detector)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.join("input").is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            let name = format!(
                "{}/{}",
                detector.file_name().unwrap().to_string_lossy(),
                dir.file_name().unwrap().to_string_lossy()
            );
            cases.push(load(name, dir));
        }
    }
    cases
}

fn recording() -> bool {
    std::env::var_os("GOLDEN_RECORD").is_some_and(|v| v == "1")
}

#[test]
fn every_case_matches_its_expected_facts() {
    let cases = cases();
    assert!(cases.len() >= 14, "the corpus has {} cases", cases.len());
    for case in &cases {
        let facts = detect(&case.tree, &case.files);
        let expected = case.dir.join("facts.expected.json");
        if recording() {
            let mut text = serde_json::to_string_pretty(&facts).unwrap();
            text.push('\n');
            fs::write(&expected, text).unwrap();
            continue;
        }
        assert_json_matches(&case.name, &facts, &read_json(&expected));
    }
}

#[test]
fn the_order_of_tree_and_files_does_not_change_the_facts() {
    for case in cases() {
        let facts = detect(&case.tree, &case.files);
        let mut tree = case.tree.clone();
        let mut files = case.files.clone();
        tree.reverse();
        files.reverse();
        assert_eq!(facts, detect(&tree, &files), "{}: reversed", case.name);
        if !files.is_empty() {
            files.rotate_left(1);
            let half = tree.len() / 2;
            tree.rotate_left(half);
            assert_eq!(facts, detect(&tree, &files), "{}: rotated", case.name);
        }
    }
}

#[test]
fn no_environment_value_reaches_a_fact() {
    let cases = cases();
    let with_values = cases
        .iter()
        .filter(|c| c.files.iter().any(|f| f.text.contains(MARKER)))
        .count();
    assert!(with_values >= 5, "only {with_values} cases hold the marker");
    for case in &cases {
        let json = serde_json::to_string(&detect(&case.tree, &case.files)).unwrap();
        assert!(
            !json.contains(MARKER),
            "{}: a value reached the facts",
            case.name
        );
    }
}

fn all_evidence(facts: &Facts) -> Vec<&Evidence> {
    let mut out: Vec<&Evidence> = Vec::new();
    for p in &facts.packages {
        out.push(&p.evidence);
        out.extend(p.deps.iter().map(|d| &d.evidence));
    }
    out.extend(facts.deployables.iter().map(|d| &d.evidence));
    out.extend(facts.services.iter().map(|s| &s.evidence));
    out.extend(facts.images.iter().map(|i| &i.evidence));
    out.extend(facts.processes.iter().map(|p| &p.evidence));
    out.extend(facts.hosting.iter().map(|h| &h.evidence));
    for p in &facts.pipelines {
        out.push(&p.evidence);
        out.extend(p.triggers.iter().map(|t| &t.evidence));
        for j in &p.jobs {
            out.push(&j.evidence);
            out.extend(j.steps.iter().map(|s| &s.evidence));
        }
    }
    out.extend(facts.env_names.iter().map(|e| &e.evidence));
    out.extend(facts.uses.iter().map(|u| &u.evidence));
    out.extend(facts.notes.iter().flat_map(|n| &n.evidence));
    out
}

#[test]
fn every_evidence_points_at_lines_of_a_file_of_the_tree() {
    for case in cases() {
        let facts = detect(&case.tree, &case.files);
        let evidence = all_evidence(&facts);
        assert!(!evidence.is_empty(), "{}", case.name);
        for e in evidence {
            let file = case
                .files
                .iter()
                .find(|f| f.path == e.path)
                .unwrap_or_else(|| panic!("{}: {} is not a file read", case.name, e.path));
            let count = u32::try_from(file.text.lines().count()).unwrap();
            let lines = e
                .lines
                .unwrap_or_else(|| panic!("{}: {} has no lines", case.name, e.matched));
            assert!(
                lines.start >= 1 && lines.start + lines.lines - 1 <= count,
                "{}: {} {:?} outside {} lines",
                case.name,
                e.matched,
                lines,
                count
            );
            assert!(!e.matched.is_empty() && !e.detector.is_empty());
        }
    }
}

#[test]
fn every_detector_runs_and_says_what_it_did_not_find() {
    let facts = detect(&[], &[]);
    let names: Vec<&str> = facts.detectors.iter().map(|d| &**d).collect();
    assert_eq!(
        names,
        [
            "cargo",
            "npm",
            "dockerfile",
            "compose",
            "procfile",
            "hosting",
            "github-actions",
            "python",
            "go",
            "jvm",
            "dotnet",
            "kubernetes",
            "terraform",
            "helm",
            "pulumi",
            "cloudformation",
            "gitlab-ci"
        ]
    );
    assert_eq!(facts.not_found, facts.detectors);
    let tree = [TreeEntry {
        path: Arc::from("services/api/Dockerfile"),
        size: None,
    }];
    let facts = detect(&tree, &[]);
    assert!(!facts.not_found.iter().any(|n| &**n == "dockerfile"));
    assert!(facts.images.is_empty(), "a file not read adds no fact");
}

fn tree_of(paths: &[&str]) -> Vec<TreeEntry> {
    paths
        .iter()
        .map(|p| TreeEntry {
            path: Arc::from(*p),
            size: None,
        })
        .collect()
}

fn read(path: &str, text: &str) -> SourceFile {
    SourceFile {
        path: Arc::from(path),
        role: wanted(path, None).unwrap().role,
        text: Arc::from(text),
    }
}

fn not_found(facts: &Facts, name: &str) -> bool {
    facts.not_found.iter().any(|n| &**n == name)
}

#[test]
fn kubernetes_and_cloudformation_are_found_by_what_their_files_hold() {
    // A file their rules name that was left unread counts as found.
    let facts = detect(&tree_of(&["k8s/api.yaml"]), &[]);
    assert!(!not_found(&facts, "kubernetes"));
    // A file read that holds no manifest does not.
    let files = [read("k8s/settings.yaml", "theme: dark\n")];
    let facts = detect(&tree_of(&["k8s/settings.yaml"]), &files);
    assert!(not_found(&facts, "kubernetes"));
    assert!(facts.notes.is_empty() && facts.services.is_empty());
    // One that holds a manifest of any kind does.
    let files = [read(
        "k8s/config.yaml",
        "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: x\n",
    )];
    let facts = detect(&tree_of(&["k8s/config.yaml"]), &files);
    assert!(!not_found(&facts, "kubernetes"));
    // A Helm template left unread is not a manifest.
    let tree = tree_of(&["chart/Chart.yaml", "chart/templates/deployment.yaml"]);
    let facts = detect(&tree, &[]);
    assert!(not_found(&facts, "kubernetes"));
    assert!(!not_found(&facts, "helm"));
    // The same for CloudFormation templates.
    let facts = detect(&tree_of(&["template.yaml"]), &[]);
    assert!(!not_found(&facts, "cloudformation"));
    let files = [read(
        "cfn/settings.json",
        "{ \"Resources\": { \"A\": 1 } }\n",
    )];
    let facts = detect(&tree_of(&["cfn/settings.json"]), &files);
    assert!(not_found(&facts, "cloudformation"));
    let files = [read(
        "template.yaml",
        "Resources:\n  Q:\n    Type: AWS::SQS::Queue\n",
    )];
    let facts = detect(&tree_of(&["template.yaml"]), &files);
    assert!(!not_found(&facts, "cloudformation"));
    assert!(not_found(&facts, "kubernetes"));
}

#[test]
fn a_values_file_without_a_chart_is_not_helm() {
    let files = [read(
        "config/values.yaml",
        "image:\n  repository: ghcr.io/shop/tool\n",
    )];
    let facts = detect(&tree_of(&["config/values.yaml"]), &files);
    assert!(not_found(&facts, "helm"));
    assert_eq!(facts.services, []);
}

#[test]
fn values_files_never_reach_a_fact_even_when_handed_over() {
    let tree = tree_of(&[
        "infra/main.tf",
        "infra/prod.tfvars",
        "infra/staging.tfvars.json",
        "Pulumi.yaml",
        "Pulumi.dev.yaml",
    ]);
    let given = |path: &str, text: &str| SourceFile {
        path: Arc::from(path),
        role: gitaverse_arch_model::FileRole::Deployment,
        text: Arc::from(text),
    };
    let files = [
        read(
            "infra/main.tf",
            "provider \"aws\" {\n  region = \"eu-west-1\"\n}\n",
        ),
        given("infra/prod.tfvars", "token = \"placeholder-value\"\n"),
        given(
            "infra/staging.tfvars.json",
            "{ \"token\": \"placeholder-value\" }\n",
        ),
        read("Pulumi.yaml", "name: shop\nruntime: nodejs\n"),
        given(
            "Pulumi.dev.yaml",
            "config:\n  shop:token:\n    secure: placeholder-value\n",
        ),
    ];
    for path in [
        "infra/prod.tfvars",
        "infra/staging.tfvars.json",
        "Pulumi.dev.yaml",
    ] {
        assert_eq!(wanted(path, None), None, "{path}");
    }
    let facts = detect(&tree, &files);
    let json = serde_json::to_string(&facts).unwrap();
    assert!(!json.contains(MARKER), "a value reached the facts");
    let environments: Vec<&str> = facts
        .hosting
        .iter()
        .filter_map(|h| h.environment.as_deref())
        .collect();
    assert_eq!(environments, ["prod", "staging", "dev"]);
}
