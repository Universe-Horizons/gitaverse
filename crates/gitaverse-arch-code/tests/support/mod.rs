//! The golden cases of the code detectors: `tests/golden/<area>/<case>/` holds a small
//! repository (its files at their repository-relative paths), `facts.expected.json` (what
//! `detect` returns for it) and, for the score test, `truth.txt`.
//!
//! The case is read the way the pipeline reads a repository: every file is in the tree, the
//! files `wanted` chooses are read (env files through `env_names_only`), compose files are read
//! as deployment files, and the packages of `package.json`, `Cargo.toml`, `requirements*.txt`,
//! `go.mod`, `pom.xml` and `*.csproj` stand in for the manifest detectors, with each dependency
//! named in the form the manifest detectors write it (a Python distribution, a Go module path, a
//! Maven `group:artifact`, a `NuGet` id).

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
pub const AREAS: [&str; 10] = [
    "entrypoints",
    "env",
    "externals",
    "prisma",
    "sql",
    "typeorm",
    "django",
    "sqlalchemy",
    "diesel",
    "sea-orm",
];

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
        } else if file_name.starts_with("requirements")
            && Path::new(file_name)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
        {
            packages.push(python_package(&rel, &text));
        } else if file_name == "go.mod" {
            packages.push(go_package(&rel, &text));
        } else if file_name == "pom.xml" {
            packages.push(maven_package(&rel, &text));
        } else if file_name.ends_with(".csproj") {
            packages.push(dotnet_package(&rel, &text));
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
        packages: merged(packages),
    }
}

/// One package per ecosystem and root: the requirement files of a directory are one package.
fn merged(packages: Vec<PackageFact>) -> Vec<PackageFact> {
    let mut out: Vec<PackageFact> = Vec::new();
    for p in packages {
        if let Some(same) = out
            .iter_mut()
            .find(|o| o.ecosystem == p.ecosystem && o.root == p.root)
        {
            same.deps.extend(p.deps);
        } else {
            out.push(p);
        }
    }
    out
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

/// The packages of `requirements.txt` (normal) and `requirements-dev.txt` or
/// `requirements-test.txt` (development): each requirement's distribution name, without extras,
/// markers and versions.
fn python_package(manifest: &str, text: &str) -> PackageFact {
    let file = manifest.rsplit('/').next().unwrap();
    let kind = if file.contains("dev") || file.contains("test") {
        DepKind::Dev
    } else {
        DepKind::Normal
    };
    let mut deps = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() || line.starts_with('-') {
            continue;
        }
        let end = line
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
            .unwrap_or(line.len());
        let name = &line[..end];
        deps.push(dep(manifest, text, name, kind, "pip.dependency", line));
    }
    let root = dir_of(manifest);
    let name = root
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or("app");
    package(Ecosystem::Python, manifest, name, deps)
}

/// The package of a `go.mod`: its module path and every required module path (a version comment
/// `// indirect` changes nothing).
fn go_package(manifest: &str, text: &str) -> PackageFact {
    let mut deps = Vec::new();
    let mut name = String::new();
    let mut block = false;
    for line in text.lines() {
        let line = line.split("//").next().unwrap().trim();
        if let Some(m) = line.strip_prefix("module ") {
            m.trim().clone_into(&mut name);
        } else if line == "require (" {
            block = true;
        } else if block && line == ")" {
            block = false;
        } else if let Some(req) = line.strip_prefix("require ").or(block.then_some(line))
            && let Some(path) = req.split_whitespace().next()
        {
            deps.push(dep(
                manifest,
                text,
                path,
                DepKind::Normal,
                "go.dependency",
                req,
            ));
        }
    }
    package(Ecosystem::Go, manifest, &name, deps)
}

/// The text of the first `<tag>…</tag>` of `xml`.
fn xml_value<'t>(xml: &'t str, tag: &str) -> Option<&'t str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim())
}

/// The package of a `pom.xml`: `groupId:artifactId` of each dependency, `test` and `provided`
/// scopes as development dependencies.
fn maven_package(manifest: &str, text: &str) -> PackageFact {
    let mut deps = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<dependency>") {
        let end = rest[start..].find("</dependency>").unwrap() + start;
        let block = &rest[start..end];
        let group = xml_value(block, "groupId").unwrap();
        let artifact = xml_value(block, "artifactId").unwrap();
        let kind = match xml_value(block, "scope") {
            Some("test" | "provided") => DepKind::Dev,
            _ => DepKind::Normal,
        };
        let coordinate = format!("{group}:{artifact}");
        let needle = format!("<artifactId>{artifact}</artifactId>");
        deps.push(dep(
            manifest,
            text,
            &coordinate,
            kind,
            "maven.dependency",
            &needle,
        ));
        rest = &rest[end..];
    }
    let head = text.split("<dependencies>").next().unwrap();
    let parentless = head.split("</parent>").last().unwrap();
    let name = xml_value(parentless, "artifactId").unwrap_or("app");
    package(Ecosystem::Maven, manifest, name, deps)
}

/// The package of a `*.csproj`: the id of each `PackageReference`.
fn dotnet_package(manifest: &str, text: &str) -> PackageFact {
    let mut deps = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.split("<PackageReference Include=\"").nth(1) {
            let id = rest.split('"').next().unwrap();
            deps.push(dep(
                manifest,
                text,
                id,
                DepKind::Normal,
                "dotnet.dependency",
                line.trim(),
            ));
        }
    }
    let file = manifest.rsplit('/').next().unwrap();
    let name = file.strip_suffix(".csproj").unwrap();
    package(Ecosystem::DotNet, manifest, name, deps)
}
