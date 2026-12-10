//! The npm detector: `package.json` files, npm and pnpm workspaces, dependencies and
//! deployables.

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_arch_model::{
    Confidence, ContainerKind, DepFact, DepKind, DeployableFact, Ecosystem, Facts, PackageFact,
};
use serde_json::Value;

use crate::common::{Input, clean_command, evidence, unreadable};
use crate::files::FileKind;
use crate::json_doc::{self, JsonDoc};
use crate::paths::{dir_of, glob_match, join, relative_to};
use crate::yaml;

/// The detector's name.
pub(crate) const NAME: &str = "npm";

/// What a framework says about a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Desktop,
    Mobile,
    Web,
    Api,
    Worker,
}

/// Frameworks: a package name (or a scope ending in `/`), its role and its display name.
const FRAMEWORKS: [(&str, Role, &str); 24] = [
    ("electron", Role::Desktop, "Electron"),
    ("react-native", Role::Mobile, "React Native"),
    ("expo", Role::Mobile, "Expo"),
    ("next", Role::Web, "Next.js"),
    ("nuxt", Role::Web, "Nuxt"),
    ("@remix-run/", Role::Web, "Remix"),
    ("vite", Role::Web, "Vite"),
    ("react-scripts", Role::Web, "Create React App"),
    ("@sveltejs/kit", Role::Web, "SvelteKit"),
    ("astro", Role::Web, "Astro"),
    ("gatsby", Role::Web, "Gatsby"),
    ("@angular/core", Role::Web, "Angular"),
    ("express", Role::Api, "Express"),
    ("fastify", Role::Api, "Fastify"),
    ("koa", Role::Api, "Koa"),
    ("@nestjs/core", Role::Api, "NestJS"),
    ("@hapi/hapi", Role::Api, "hapi"),
    ("restify", Role::Api, "Restify"),
    ("hono", Role::Api, "Hono"),
    ("bullmq", Role::Worker, "BullMQ"),
    ("bull", Role::Worker, "Bull"),
    ("agenda", Role::Worker, "Agenda"),
    ("bree", Role::Worker, "Bree"),
    ("node-cron", Role::Worker, "node-cron"),
];

struct Package<'a> {
    path: &'a str,
    dir: &'a str,
    doc: JsonDoc,
}

impl Package<'_> {
    fn name(&self) -> Option<&str> {
        self.doc.value.get("name").and_then(Value::as_str)
    }
}

/// A dependency as written: its name, its specifier, its kind and its key path.
struct Dep<'p> {
    name: &'p str,
    spec: &'p str,
    kind: DepKind,
    table: &'static str,
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let mut packages: Vec<Package<'_>> = Vec::new();
    for file in input.files_of(&[FileKind::PackageJson]) {
        match json_doc::parse(&file.text) {
            Ok(doc) => packages.push(Package {
                path: &file.path,
                dir: dir_of(&file.path),
                doc,
            }),
            Err(e) => facts
                .notes
                .push(unreadable(&file.path, e.line, "npm.manifest", "JSON")),
        }
    }
    // Workspace roots: `workspaces` of a package.json, and pnpm-workspace.yaml.
    let mut workspaces: Vec<(&str, Vec<String>)> = packages
        .iter()
        .filter_map(|p| Some((p.dir, npm_workspaces(p.doc.value.get("workspaces")?))))
        .collect();
    for file in input.files_of(&[FileKind::PnpmWorkspace]) {
        match yaml::parse(&file.text) {
            Ok(docs) => {
                let patterns = docs
                    .first()
                    .and_then(|d| d.get("packages"))
                    .map(|p| {
                        p.items()
                            .iter()
                            .filter_map(|i| i.as_str())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                workspaces.push((dir_of(&file.path), patterns));
            }
            Err(e) => facts
                .notes
                .push(unreadable(&file.path, e.line, "npm.workspace", "YAML")),
        }
    }
    // The packages of the workspaces, by name: the first by path wins a duplicated name.
    let mut members: BTreeMap<&str, &str> = BTreeMap::new();
    for package in &packages {
        let Some(name) = package.name() else {
            continue;
        };
        let member = workspaces.iter().any(|(root, patterns)| {
            relative_to(package.dir, root).is_some_and(|rel| {
                rel.is_empty()
                    || (patterns
                        .iter()
                        .any(|p| !p.starts_with('!') && glob_match(p, rel))
                        && !patterns
                            .iter()
                            .any(|p| p.strip_prefix('!').is_some_and(|x| glob_match(x, rel))))
            })
        });
        if member {
            members.entry(name).or_insert(package.dir);
        }
    }
    let dirs: Vec<&str> = packages.iter().map(|p| p.dir).collect();
    for package in &packages {
        let Some(name) = package.name() else {
            continue;
        };
        let workspace_root = workspaces.iter().any(|(root, _)| *root == package.dir);
        let deps = dependencies(package);
        let typescript = deps.iter().any(|d| d.name == "typescript");
        let mut technology: Vec<Arc<str>> = vec![Arc::from("Node.js")];
        for dep in &deps {
            if let Some((_, role, label)) = framework(dep.name)
                && counts(role, dep.kind)
                && !technology.iter().any(|t| &**t == label)
            {
                technology.push(Arc::from(label));
            }
        }
        if typescript {
            technology.push(Arc::from("TypeScript"));
        }
        if let Some(deployable) = deployable(package, name, &deps, workspace_root, typescript) {
            facts.deployables.push(deployable);
        }
        let dep_facts = deps
            .iter()
            .map(|dep| DepFact {
                name: Arc::from(dep.name),
                kind: dep.kind,
                member_root: member_root(package.dir, dep, &members, &dirs).map(Arc::from),
                evidence: evidence(
                    package.path,
                    package.doc.lines_or_parent(&[dep.table, dep.name]),
                    "npm.dependency",
                    &format!(
                        "{} {}",
                        if dep.kind == DepKind::Dev {
                            "dev-dependency"
                        } else {
                            "dependency"
                        },
                        dep.name
                    ),
                    Confidence::Exact,
                ),
            })
            .collect();
        facts.packages.push(PackageFact {
            ecosystem: Ecosystem::Npm,
            name: Arc::from(name),
            root: Arc::from(package.dir),
            manifest: Arc::from(package.path),
            workspace_root,
            deps: dep_facts,
            technology,
            evidence: evidence(
                package.path,
                package.doc.lines_or_parent(&["name"]),
                "npm.package",
                &format!("package \"{name}\""),
                Confidence::Exact,
            ),
        });
    }
}

/// The patterns of `workspaces`: an array, or `{ "packages": [...] }`.
fn npm_workspaces(value: &Value) -> Vec<String> {
    let list = match value {
        Value::Array(items) => items,
        Value::Object(map) => match map.get("packages") {
            Some(Value::Array(items)) => items,
            _ => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    list.iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn dependencies<'p>(package: &'p Package<'_>) -> Vec<Dep<'p>> {
    let mut deps = Vec::new();
    for (table, kind) in [
        ("dependencies", DepKind::Normal),
        ("devDependencies", DepKind::Dev),
    ] {
        if let Some(Value::Object(map)) = package.doc.value.get(table) {
            for (name, spec) in map {
                deps.push(Dep {
                    name,
                    spec: spec.as_str().unwrap_or(""),
                    kind,
                    table,
                });
            }
        }
    }
    deps
}

fn framework(dep: &str) -> Option<(&'static str, Role, &'static str)> {
    FRAMEWORKS.into_iter().find(|(name, _, _)| {
        if name.ends_with('/') {
            dep.starts_with(name)
        } else {
            dep == *name
        }
    })
}

/// Web, desktop and mobile frameworks count from development dependencies too (they are often
/// build tools there); servers and job runners only from the dependencies.
fn counts(role: Role, kind: DepKind) -> bool {
    kind == DepKind::Normal || matches!(role, Role::Web | Role::Desktop | Role::Mobile)
}

/// The workspace package a dependency names: through `workspace:`, by its name, or through a
/// `file:` or `link:` path to a package of the tree.
fn member_root(
    dir: &str,
    dep: &Dep<'_>,
    members: &BTreeMap<&str, &str>,
    dirs: &[&str],
) -> Option<String> {
    for prefix in ["file:", "link:"] {
        if let Some(path) = dep.spec.strip_prefix(prefix) {
            return join(dir, path).filter(|t| dirs.contains(&t.as_str()) && t != dir);
        }
    }
    let target = members.get(dep.name)?;
    (*target != dir).then(|| (*target).to_owned())
}

fn deployable(
    package: &Package<'_>,
    name: &str,
    deps: &[Dep<'_>],
    workspace_root: bool,
    typescript: bool,
) -> Option<DeployableFact> {
    let value = &package.doc.value;
    let start = value
        .get("scripts")
        .and_then(|s| s.get("start"))
        .and_then(Value::as_str);
    let has_bin = match value.get("bin") {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        _ => false,
    };
    let found = |role: Role| -> Option<&Dep<'_>> {
        deps.iter()
            .find(|d| framework(d.name).is_some_and(|(_, r, _)| r == role) && counts(role, d.kind))
    };
    let workerish_name = name.to_ascii_lowercase().contains("worker");
    let (desktop, mobile, web, api, worker) = (
        found(Role::Desktop),
        found(Role::Mobile),
        found(Role::Web),
        found(Role::Api),
        found(Role::Worker),
    );
    let any_framework = desktop.or(mobile).or(web).or(api).or(worker);
    // A workspace root's scripts run its members: it is a deployable only with a framework.
    if any_framework.is_none() && (workspace_root || (start.is_none() && !has_bin)) {
        return None;
    }
    let (kind, decider, confidence) = if let Some(d) = desktop {
        (ContainerKind::Desktop, Some(d), Confidence::Heuristic)
    } else if let Some(d) = mobile {
        (ContainerKind::Mobile, Some(d), Confidence::Heuristic)
    } else if let Some(d) = web {
        (ContainerKind::WebApp, Some(d), Confidence::Heuristic)
    } else if let Some(d) = api {
        if workerish_name {
            (
                ContainerKind::Worker,
                worker.or(Some(d)),
                Confidence::Heuristic,
            )
        } else {
            (ContainerKind::Api, Some(d), Confidence::Heuristic)
        }
    } else if let Some(d) = worker {
        (ContainerKind::Worker, Some(d), Confidence::Heuristic)
    } else if workerish_name {
        (ContainerKind::Worker, None, Confidence::Guess)
    } else if has_bin && start.is_none() {
        (ContainerKind::Cli, None, Confidence::Heuristic)
    } else {
        (ContainerKind::Other, None, Confidence::Guess)
    };
    let mut technology: Vec<Arc<str>> = vec![Arc::from("Node.js")];
    if let Some((_, _, label)) = decider.and_then(|d| framework(d.name)) {
        technology.push(Arc::from(label));
    }
    if typescript {
        technology.push(Arc::from("TypeScript"));
    }
    let proof = if start.is_some() {
        evidence(
            package.path,
            package.doc.lines_or_parent(&["scripts", "start"]),
            "npm.start",
            "scripts.start",
            Confidence::Exact,
        )
    } else if has_bin {
        evidence(
            package.path,
            package.doc.lines_or_parent(&["bin"]),
            "npm.bin",
            "bin",
            Confidence::Exact,
        )
    } else {
        let dep = any_framework?;
        evidence(
            package.path,
            package.doc.lines_or_parent(&[dep.table, dep.name]),
            "npm.framework",
            &format!("dependency {}", dep.name),
            Confidence::Heuristic,
        )
    };
    Some(DeployableFact {
        root: Arc::from(package.dir),
        name: Arc::from(name),
        kind,
        kind_confidence: confidence,
        technology,
        command: start.and_then(clean_command),
        ports: Vec::new(),
        evidence: proof,
    })
}
