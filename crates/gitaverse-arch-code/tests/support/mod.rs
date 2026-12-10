//! The golden cases of the code detectors: `tests/golden/<area>/<case>/` holds a small
//! repository (its files at their repository-relative paths), `facts.expected.json` (what
//! `detect` returns for it) and, for the score test, `truth.txt`.
//!
//! The case is read the way the pipeline reads a repository: every file is in the tree, the
//! files `wanted` chooses are read (env files through `env_names_only`), compose files are read
//! as deployment files, and the packages of `package.json` and `Cargo.toml` stand in for the
//! manifest detectors.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    dead_code,
    unreachable_pub,
    reason = "test support: reads the golden files"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_arch_code::{CodeInput, detect, env_names_only, wanted};
use gitaverse_arch_model::{
    Confidence, DepFact, DepKind, Ecosystem, Evidence, Facts, FileRole, LineSpan, PackageFact,
    SourceFile, TreeEntry,
};
use gitaverse_test_support::golden::golden_dir;

/// The name of a case's expected facts.
pub const EXPECTED: &str = "facts.expected.json";
/// The name of a case's hand-written truth.
pub const TRUTH: &str = "truth.txt";

/// The areas of the golden corpus.
pub const AREAS: [&str; 5] = ["entrypoints", "env", "externals", "prisma", "sql"];

/// One golden case, read.
pub struct Case {
    /// `<area>/<case>`.
    pub name: String,
    /// The case directory.
    pub dir: PathBuf,
    /// Every file of the tree.
    pub tree: Vec<TreeEntry>,
    /// The files the detectors read.
    pub files: Vec<SourceFile>,
    /// The packages of the case's manifests.
    pub packages: Vec<PackageFact>,
}

impl Case {
    /// What `detect` returns for the case.
    pub fn facts(&self) -> Facts {
        detect(&CodeInput {
            tree: &self.tree,
            files: &self.files,
            packages: &self.packages,
            services: &[],
            images: &[],
        })
    }

    /// A file of the case directory.
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

/// Whether the expected files are being recorded (`GOLDEN_RECORD=1`).
pub fn recording() -> bool {
    std::env::var_os("GOLDEN_RECORD").is_some_and(|v| v == "1")
}

/// Every case of `area`, by name.
pub fn cases(area: &str) -> Vec<Case> {
    let root = golden_dir(env!("CARGO_MANIFEST_DIR"), area);
    let mut names: Vec<String> = fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("cannot list {}: {e}", root.display()))
        .map(|e| e.unwrap())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|n| load(&format!("{area}/{n}"), &root.join(&n)))
        .collect()
}

/// Every case of every area.
pub fn all_cases() -> Vec<Case> {
    AREAS.iter().flat_map(|a| cases(a)).collect()
}

fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(&path, base, out);
        } else {
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
}

fn s(text: &str) -> Arc<str> {
    Arc::from(text)
}

fn load(name: &str, dir: &Path) -> Case {
    let mut paths = Vec::new();
    walk(dir, dir, &mut paths);
    paths.retain(|(rel, _)| rel != EXPECTED && rel != TRUTH);
    paths.sort();
    let mut tree = Vec::new();
    let mut files = Vec::new();
    let mut packages = Vec::new();
    for (rel, path) in paths {
        let text = fs::read_to_string(&path).unwrap();
        let size = u64::try_from(text.len()).unwrap();
        tree.push(TreeEntry {
            path: s(&rel),
            size: Some(size),
        });
        let file_name = rel.rsplit('/').next().unwrap();
        if file_name == "package.json" {
            packages.push(npm_package(&rel, &text));
        } else if file_name == "Cargo.toml" {
            packages.push(cargo_package(&rel, &text));
        }
        let role = if let Some(w) = wanted(&rel, Some(size)) {
            Some(w.role)
        } else if file_name.contains("compose")
            && matches!(file_name.rsplit('.').next(), Some("yml" | "yaml"))
        {
            Some(FileRole::Deployment)
        } else {
            None
        };
        if let Some(role) = role {
            let text = if role == FileRole::EnvNames {
                env_names_only(&text)
            } else {
                text
            };
            files.push(SourceFile {
                path: s(&rel),
                role,
                text: s(&text),
            });
        }
    }
    Case {
        name: name.to_owned(),
        dir: dir.to_path_buf(),
        tree,
        files,
        packages,
    }
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// The line of the first line of `text` that holds `needle`.
fn line_of(text: &str, needle: &str) -> Option<LineSpan> {
    text.lines()
        .position(|l| l.contains(needle))
        .map(|i| LineSpan {
            start: u32::try_from(i + 1).unwrap(),
            lines: 1,
        })
}

fn dep(
    manifest: &str,
    text: &str,
    name: &str,
    kind: DepKind,
    detector: &str,
    needle: &str,
) -> DepFact {
    DepFact {
        name: s(name),
        kind,
        member_root: None,
        evidence: Evidence {
            path: s(manifest),
            lines: line_of(text, needle),
            matched: s(&format!(
                "{} {name}",
                if kind == DepKind::Dev {
                    "dev-dependency"
                } else {
                    "dependency"
                }
            )),
            detector: s(detector),
            confidence: Confidence::Exact,
        },
    }
}

fn package(eco: Ecosystem, manifest: &str, name: &str, deps: Vec<DepFact>) -> PackageFact {
    PackageFact {
        ecosystem: eco,
        name: s(name),
        root: s(dir_of(manifest)),
        manifest: s(manifest),
        workspace_root: false,
        deps,
        technology: Vec::new(),
        evidence: Evidence {
            path: s(manifest),
            lines: None,
            matched: s(name),
            detector: s("test.package"),
            confidence: Confidence::Exact,
        },
    }
}

/// The package of a `package.json`: its dependencies and development dependencies.
fn npm_package(manifest: &str, text: &str) -> PackageFact {
    let doc: serde_json::Value = serde_json::from_str(text).unwrap();
    let mut deps = Vec::new();
    for (table, kind) in [
        ("dependencies", DepKind::Normal),
        ("devDependencies", DepKind::Dev),
    ] {
        if let Some(map) = doc.get(table).and_then(|t| t.as_object()) {
            for name in map.keys() {
                deps.push(dep(
                    manifest,
                    text,
                    name,
                    kind,
                    "npm.dependency",
                    &format!("\"{name}\""),
                ));
            }
        }
    }
    let name = doc.get("name").and_then(|n| n.as_str()).unwrap_or("");
    package(Ecosystem::Npm, manifest, name, deps)
}

/// The package of a `Cargo.toml`: the keys of its dependency tables.
fn cargo_package(manifest: &str, text: &str) -> PackageFact {
    let mut deps = Vec::new();
    let mut kind = None;
    let mut name = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            kind = match line {
                "[dependencies]" => Some(DepKind::Normal),
                "[dev-dependencies]" => Some(DepKind::Dev),
                "[build-dependencies]" => Some(DepKind::Build),
                _ => None,
            };
            continue;
        }
        let Some((key, _)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().split('.').next().unwrap().trim();
        match kind {
            Some(k) => deps.push(dep(manifest, text, key, k, "cargo.dependency", line)),
            None if key == "name" && name.is_empty() => {
                line.split('"').nth(1).unwrap_or("").clone_into(&mut name);
            }
            None => {}
        }
    }
    package(Ecosystem::Cargo, manifest, &name, deps)
}
