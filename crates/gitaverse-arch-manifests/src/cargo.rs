//! The Cargo detector: workspaces, packages, their dependencies and their binaries.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gitaverse_arch_model::{
    Confidence, ContainerKind, DepFact, DepKind, DeployableFact, Ecosystem, Evidence, Facts, Note,
    NoteKind, PackageFact,
};

use crate::common::{Input, evidence, push_unique, unreadable};
use crate::files::FileKind;
use crate::paths::{dir_of, file_name, glob_match, join, relative_to};
use crate::toml_doc::{self, Node};

/// The detector's name.
pub(crate) const NAME: &str = "cargo";

/// Rust frameworks that decide a binary's kind, in order of precedence.
const FRAMEWORKS: [(&str, ContainerKind, &str); 11] = [
    ("gpui", ContainerKind::Desktop, "GPUI"),
    ("tauri", ContainerKind::Desktop, "Tauri"),
    ("egui", ContainerKind::Desktop, "egui"),
    ("iced", ContainerKind::Desktop, "iced"),
    ("slint", ContainerKind::Desktop, "Slint"),
    ("axum", ContainerKind::Api, "axum"),
    ("actix-web", ContainerKind::Api, "Actix Web"),
    ("rocket", ContainerKind::Api, "Rocket"),
    ("warp", ContainerKind::Api, "warp"),
    ("poem", ContainerKind::Api, "Poem"),
    ("tonic", ContainerKind::Api, "tonic"),
];

/// The dependency tables of a manifest (and of each `[target.<cfg>]` table) and their kinds.
const DEP_TABLES: [(&str, DepKind, &str); 5] = [
    ("dependencies", DepKind::Normal, "dependency"),
    ("dev-dependencies", DepKind::Dev, "dev-dependency"),
    ("dev_dependencies", DepKind::Dev, "dev-dependency"),
    ("build-dependencies", DepKind::Build, "build-dependency"),
    ("build_dependencies", DepKind::Build, "build-dependency"),
];

struct Manifest<'a> {
    path: &'a str,
    dir: &'a str,
    root: Node,
}

struct Workspace<'m> {
    dir: &'m str,
    members: Vec<String>,
    exclude: Vec<String>,
    deps: Option<&'m Node>,
}

impl Workspace<'_> {
    fn contains(&self, package_dir: &str) -> bool {
        let Some(rel) = relative_to(package_dir, self.dir) else {
            return false;
        };
        rel.is_empty()
            || (self.members.iter().any(|m| glob_match(m, rel))
                && !self.exclude.iter().any(|e| glob_match(e, rel)))
    }
}

/// A binary target: its name, its file and what proves it.
struct Bin {
    name: String,
    path: String,
    test: bool,
    evidence: Evidence,
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let mut manifests = Vec::new();
    for file in input.files_of(&[FileKind::CargoToml]) {
        match toml_doc::parse(&file.text) {
            Ok(root) => manifests.push(Manifest {
                path: &file.path,
                dir: dir_of(&file.path),
                root,
            }),
            Err(e) => facts
                .notes
                .push(unreadable(&file.path, e.line, "cargo.manifest", "TOML")),
        }
    }
    let workspaces: Vec<Workspace<'_>> = manifests
        .iter()
        .filter_map(|m| {
            let ws = m.root.get("workspace").filter(|w| w.is_table())?;
            let strings = |key: &str| -> Vec<String> {
                ws.get(key)
                    .map(|n| {
                        n.items()
                            .iter()
                            .filter_map(Node::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            Some(Workspace {
                dir: m.dir,
                members: strings("members"),
                exclude: strings("exclude"),
                deps: ws.get("dependencies"),
            })
        })
        .collect();
    let packages: BTreeMap<&str, &str> = manifests
        .iter()
        .filter_map(|m| {
            let name = m.root.get("package")?.get_str("name")?;
            Some((m.dir, name))
        })
        .collect();

    let mut test_bins: Vec<Bin> = Vec::new();
    for manifest in &manifests {
        let Some(package) = manifest.root.get("package").filter(|p| p.is_table()) else {
            continue;
        };
        let Some(name) = package.get_str("name") else {
            continue;
        };
        let workspace = workspace_of(manifest, package, &workspaces);
        let (deps, keys) = dependencies(manifest, workspace, &packages);
        // A framework is known by the name the code uses (the key) or by its crate's name.
        let normal: Vec<&str> = deps
            .iter()
            .zip(&keys)
            .filter(|(d, _)| d.kind == DepKind::Normal)
            .flat_map(|(d, key)| [&*d.name, key.as_str()])
            .collect();
        let mut technology: Vec<Arc<str>> = vec![Arc::from("Rust")];
        for (crate_name, _, label) in FRAMEWORKS {
            if normal.contains(&crate_name) {
                push_unique(&mut technology, Arc::from(label));
            }
        }
        let (kind, confidence, framework) = binary_kind(name, &normal);
        let mut bin_technology: Vec<Arc<str>> = vec![Arc::from("Rust")];
        if let Some(label) = framework {
            bin_technology.push(Arc::from(label));
        }
        for bin in binaries(manifest, package, name, input) {
            if bin.test {
                test_bins.push(bin);
                continue;
            }
            facts.deployables.push(DeployableFact {
                root: Arc::from(manifest.dir),
                name: Arc::from(bin.name.as_str()),
                kind,
                kind_confidence: confidence,
                technology: bin_technology.clone(),
                command: None,
                ports: Vec::new(),
                evidence: bin.evidence,
            });
        }
        facts.packages.push(PackageFact {
            ecosystem: Ecosystem::Cargo,
            name: Arc::from(name),
            root: Arc::from(manifest.dir),
            manifest: Arc::from(manifest.path),
            workspace_root: manifest.root.get("workspace").is_some_and(Node::is_table),
            deps,
            technology,
            evidence: evidence(
                manifest.path,
                (package.key_line, package.last),
                "cargo.package",
                &format!("package \"{name}\""),
                Confidence::Exact,
            ),
        });
    }
    if !test_bins.is_empty() {
        facts.notes.push(test_note(test_bins));
    }
}

/// The workspace a package belongs to: the one its `package.workspace` names, else the nearest
/// enclosing workspace that lists it.
fn workspace_of<'w, 'm>(
    manifest: &Manifest<'_>,
    package: &Node,
    workspaces: &'w [Workspace<'m>],
) -> Option<&'w Workspace<'m>> {
    if let Some(dir) = package
        .get_str("workspace")
        .and_then(|p| join(manifest.dir, p))
    {
        return workspaces.iter().find(|w| w.dir == dir);
    }
    workspaces
        .iter()
        .filter(|w| w.contains(manifest.dir))
        .max_by_key(|w| w.dir.len())
}

/// The dependencies of a manifest, and the key each is written under (the name its code uses).
fn dependencies(
    manifest: &Manifest<'_>,
    workspace: Option<&Workspace<'_>>,
    packages: &BTreeMap<&str, &str>,
) -> (Vec<DepFact>, Vec<String>) {
    let mut tables: Vec<(&Node, DepKind, &str, Option<&str>)> = Vec::new();
    for (key, kind, label) in DEP_TABLES {
        if let Some(table) = manifest.root.get(key) {
            tables.push((table, kind, label, None));
        }
    }
    if let Some(targets) = manifest.root.get("target") {
        for (cfg, target) in targets.entries() {
            for (key, kind, label) in DEP_TABLES {
                if let Some(table) = target.get(key) {
                    tables.push((table, kind, label, Some(cfg.as_str())));
                }
            }
        }
    }
    let mut deps = Vec::new();
    for (table, kind, label, cfg) in tables {
        for (key, spec) in table.entries() {
            let (name, member_root) = resolve(key, spec, manifest.dir, workspace, packages);
            let written = if name == *key {
                name.clone()
            } else {
                format!("{key} (package {name})")
            };
            let matched = match cfg {
                Some(cfg) => format!("{label} {written} (target {cfg})"),
                None => format!("{label} {written}"),
            };
            deps.push((
                key.clone(),
                DepFact {
                    name: Arc::from(name.as_str()),
                    kind,
                    member_root: member_root.map(Arc::from),
                    evidence: evidence(
                        manifest.path,
                        (spec.key_line, spec.last),
                        "cargo.dependency",
                        &matched,
                        Confidence::Exact,
                    ),
                },
            ));
        }
    }
    deps.sort_by(|(_, a), (_, b)| {
        let line = |d: &DepFact| d.evidence.lines.map(|l| l.start);
        line(a).cmp(&line(b)).then_with(|| a.name.cmp(&b.name))
    });
    let (keys, deps): (Vec<String>, Vec<DepFact>) = deps.into_iter().unzip();
    (deps, keys)
}

/// The crate a dependency entry names, and the directory of the package it is when the tree
/// has that package (through `path`, or `workspace = true` and the workspace's own entry).
fn resolve(
    key: &str,
    spec: &Node,
    dir: &str,
    workspace: Option<&Workspace<'_>>,
    packages: &BTreeMap<&str, &str>,
) -> (String, Option<String>) {
    let mut name = spec.get_str("package").unwrap_or(key).to_owned();
    let mut target = spec.get_str("path").and_then(|p| join(dir, p));
    if target.is_none()
        && spec.get("workspace").and_then(Node::as_bool) == Some(true)
        && let Some(ws) = workspace
        && let Some(entry) = ws.deps.and_then(|d| d.get(key))
    {
        if spec.get_str("package").is_none()
            && let Some(renamed) = entry.get_str("package")
        {
            renamed.clone_into(&mut name);
        }
        target = entry.get_str("path").and_then(|p| join(ws.dir, p));
    }
    let member_root = target.filter(|t| packages.contains_key(t.as_str()) && t != dir);
    (name, member_root)
}

/// The kind of a package's binaries, how sure that is, and the framework that decided it.
fn binary_kind(
    package: &str,
    normal_deps: &[&str],
) -> (ContainerKind, Confidence, Option<&'static str>) {
    if package == "xtask" || package.ends_with("-xtask") {
        return (ContainerKind::Tool, Confidence::Heuristic, None);
    }
    for (crate_name, kind, label) in FRAMEWORKS {
        if normal_deps.contains(&crate_name) {
            return (kind, Confidence::Heuristic, Some(label));
        }
    }
    let confidence = if normal_deps.is_empty() {
        Confidence::Guess
    } else {
        Confidence::Heuristic
    };
    (ContainerKind::Cli, confidence, None)
}

/// The binaries of a package, found as Cargo finds them: the explicit `[[bin]]` tables, then the
/// inferred `src/main.rs`, `src/bin/<name>.rs` and `src/bin/<name>/main.rs` that no table names
/// (unless `autobins = false`). One file is never two binaries.
fn binaries(manifest: &Manifest<'_>, package: &Node, name: &str, input: &Input<'_>) -> Vec<Bin> {
    let dir = manifest.dir;
    let in_package = |rel: &str| join(dir, rel).unwrap_or_default();
    let mut bins: Vec<Bin> = Vec::new();
    for table in manifest
        .root
        .get("bin")
        .map(Node::items)
        .unwrap_or_default()
    {
        let path = table.get_str("path");
        let bin_name = match (table.get_str("name"), path) {
            (Some(n), _) => n.to_owned(),
            (None, Some(p)) => match name_from_path(p, name) {
                Some(n) => n,
                None => continue,
            },
            (None, None) => continue,
        };
        let path = match path {
            Some(p) => in_package(p),
            None => default_bin_path(&bin_name, name)
                .into_iter()
                .map(|rel| in_package(&rel))
                .find(|p| input.has_path(p))
                .unwrap_or_else(|| {
                    let rel = if bin_name == name {
                        "src/main.rs".to_owned()
                    } else {
                        format!("src/bin/{bin_name}.rs")
                    };
                    in_package(&rel)
                }),
        };
        if bins.iter().any(|b| b.path == path) {
            continue;
        }
        let features: Vec<&str> = table
            .get("required-features")
            .map(|f| f.items().iter().filter_map(Node::as_str).collect())
            .unwrap_or_default();
        let test = bin_name.to_ascii_lowercase().contains("test")
            || features
                .iter()
                .any(|f| f.to_ascii_lowercase().contains("test"));
        bins.push(Bin {
            evidence: evidence(
                manifest.path,
                (table.key_line, table.last),
                "cargo.bin",
                &format!("bin \"{bin_name}\""),
                Confidence::Exact,
            ),
            name: bin_name,
            path,
            test,
        });
    }
    if package.get("autobins").and_then(Node::as_bool) == Some(false) {
        return bins;
    }
    let name_line = package.get("name").map_or(package.key_line, |n| n.key_line);
    for (bin_name, path) in inferred_bins(dir, name, input) {
        if bins.iter().any(|b| b.path == path || b.name == bin_name) {
            continue;
        }
        let rel = relative_to(&path, dir).unwrap_or(&path).to_owned();
        bins.push(Bin {
            test: bin_name.to_ascii_lowercase().contains("test"),
            evidence: evidence(
                manifest.path,
                (name_line, name_line),
                "cargo.bin",
                &format!("bin \"{bin_name}\" ({rel})"),
                Confidence::Exact,
            ),
            name: bin_name,
            path,
        });
    }
    bins
}

/// The files Cargo looks at for a `[[bin]]` without a path, in its order.
fn default_bin_path(bin: &str, package: &str) -> Vec<String> {
    let mut paths = Vec::new();
    if bin == package {
        paths.push("src/main.rs".to_owned());
    }
    paths.push(format!("src/bin/{bin}.rs"));
    paths.push(format!("src/bin/{bin}/main.rs"));
    paths
}

/// The name Cargo gives a `[[bin]]` with a path and no name: the package's for `src/main.rs`,
/// the directory's for another `main.rs`, else the file's stem.
fn name_from_path(path: &str, package: &str) -> Option<String> {
    let path = path.trim_start_matches("./");
    if path == "src/main.rs" {
        return Some(package.to_owned());
    }
    let file = file_name(path);
    let name = if file == "main.rs" {
        file_name(dir_of(path))
    } else {
        file.strip_suffix(".rs").unwrap_or(file)
    };
    (!name.is_empty()).then(|| name.to_owned())
}

/// The binaries the tree has by Cargo's conventions: `(name, path)`.
fn inferred_bins(dir: &str, package: &str, input: &Input<'_>) -> Vec<(String, String)> {
    let mut found: BTreeSet<(String, String)> = BTreeSet::new();
    let main = join(dir, "src/main.rs").unwrap_or_default();
    let mut bins = Vec::new();
    if input.has_path(&main) {
        bins.push((package.to_owned(), main));
    }
    let bin_dir = join(dir, "src/bin").unwrap_or_default();
    for path in &input.paths {
        let Some(rel) = relative_to(path, &bin_dir).filter(|r| !r.is_empty()) else {
            continue;
        };
        let name = match rel.split_once('/') {
            Some((name, "main.rs")) => name,
            Some(_) => continue,
            None => match rel.strip_suffix(".rs") {
                Some(stem) => stem,
                None => continue,
            },
        };
        found.insert((name.to_owned(), (*path).to_owned()));
    }
    bins.extend(found);
    bins
}

fn test_note(mut bins: Vec<Bin>) -> Note {
    bins.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));
    let names: Vec<&str> = bins.iter().map(|b| b.name.as_str()).collect();
    let count = bins.len();
    let what = if count == 1 {
        "1 test program is not a deployable".to_owned()
    } else {
        format!("{count} test programs are not deployables")
    };
    Note {
        kind: NoteKind::Coverage,
        text: Arc::from(format!("{what}: {}", names.join(", "))),
        about: Vec::new(),
        evidence: bins.into_iter().map(|b| b.evidence).collect(),
    }
}
