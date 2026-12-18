//! The Python detector: `pyproject.toml` (PEP 621 and Poetry), `requirements*.txt`, `Pipfile`,
//! `setup.cfg` and `setup.py`; a package per directory that holds them, its dependencies, and
//! deployables from its frameworks and console scripts.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{
    Confidence, ContainerKind, DepFact, DepKind, DeployableFact, Ecosystem, Facts, PackageFact,
};
use regex::Regex;

use crate::common::{Input, evidence, push_unique, unreadable};
use crate::files::{FileKind, classify};
use crate::lines::LineIndex;
use crate::paths::{dir_of, file_name, join};
use crate::scan::{ini_entries, numbered_lines, quoted_strings};
use crate::toml_doc::{self, Node};

/// The detector's name.
pub(crate) const NAME: &str = "python";

/// The files it reads.
pub(crate) const KINDS: [FileKind; 5] = [
    FileKind::PyProject,
    FileKind::SetupCfg,
    FileKind::SetupPy,
    FileKind::Pipfile,
    FileKind::Requirements,
];

/// Extras, groups and requirement files with one of these words hold what only development
/// needs.
const DEV_WORDS: [&str; 5] = ["dev", "test", "tests", "lint", "docs"];

/// What a framework says about a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Web,
    Api,
    Worker,
    Cli,
}

/// Frameworks by their normalised distribution name, in order of precedence.
const FRAMEWORKS: [(&str, Role, &str); 14] = [
    ("django", Role::Web, "Django"),
    ("fastapi", Role::Api, "FastAPI"),
    ("flask", Role::Api, "Flask"),
    ("sanic", Role::Api, "Sanic"),
    ("tornado", Role::Api, "Tornado"),
    ("aiohttp", Role::Api, "aiohttp"),
    ("starlette", Role::Api, "Starlette"),
    ("celery", Role::Worker, "Celery"),
    ("rq", Role::Worker, "RQ"),
    ("dramatiq", Role::Worker, "Dramatiq"),
    ("arq", Role::Worker, "arq"),
    ("huey", Role::Worker, "huey"),
    ("typer", Role::Cli, "Typer"),
    ("click", Role::Cli, "Click"),
];

/// Where a dependency points, besides its name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    /// A distribution by name.
    Name,
    /// A member of the uv workspace, by name.
    Workspace,
    /// The directory of a local path (`-e ./libs/core`, Poetry's `path`).
    Path(String),
}

/// A dependency as read, before it is matched with the packages of the tree.
struct Raw<'a> {
    /// Its name as written (empty for a bare local path).
    name: String,
    kind: DepKind,
    target: Target,
    path: &'a str,
    lines: (u32, u32),
    matched: String,
    confidence: Confidence,
}

/// A console script.
struct Script<'a> {
    name: String,
    path: &'a str,
    line: u32,
    confidence: Confidence,
}

/// The name a manifest declares.
struct Declared<'a> {
    name: String,
    path: &'a str,
    lines: (u32, u32),
    confidence: Confidence,
}

/// What the manifests of one directory say.
#[derive(Default)]
struct Dir<'a> {
    manifest: Option<&'a str>,
    name: Option<Declared<'a>>,
    deps: Vec<Raw<'a>>,
    scripts: Vec<Script<'a>>,
    workspace_root: bool,
}

impl<'a> Dir<'a> {
    fn declare(&mut self, name: &str, path: &'a str, lines: (u32, u32), confidence: Confidence) {
        if self.name.is_none() && !name.trim().is_empty() {
            self.name = Some(Declared {
                name: name.trim().to_owned(),
                path,
                lines,
                confidence,
            });
        }
    }

    fn script(&mut self, name: &str, path: &'a str, line: u32, confidence: Confidence) {
        let name = name.trim();
        if !name.is_empty() && !self.scripts.iter().any(|s| s.name == name) {
            self.scripts.push(Script {
                name: name.to_owned(),
                path,
                line,
                confidence,
            });
        }
    }
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let mut files = input.files_of(&KINDS);
    // By directory, then in the order of KINDS, a requirements file for development after the
    // others.
    let rank = |path: &str| {
        let kind = classify(path).and_then(|k| KINDS.iter().position(|x| *x == k));
        let stem = file_name(path).strip_suffix(".txt").unwrap_or("");
        (kind, kind_of_group(stem) == DepKind::Dev)
    };
    files.sort_by(|a, b| {
        (dir_of(&a.path), rank(&a.path), &a.path).cmp(&(dir_of(&b.path), rank(&b.path), &b.path))
    });
    let mut dirs: BTreeMap<&str, Dir<'_>> = BTreeMap::new();
    for file in files {
        let dir = dir_of(&file.path);
        let entry = dirs.entry(dir).or_default();
        let first_dep = entry.deps.len();
        let path: &str = &file.path;
        match classify(path) {
            Some(FileKind::PyProject) => match toml_doc::parse(&file.text) {
                Ok(root) => pyproject(dir, path, &root, entry),
                Err(e) => {
                    facts
                        .notes
                        .push(unreadable(path, e.line, "python.manifest", "TOML"));
                    continue;
                }
            },
            Some(FileKind::Pipfile) => match toml_doc::parse(&file.text) {
                Ok(root) => pipfile(dir, path, &root, entry),
                Err(e) => {
                    facts
                        .notes
                        .push(unreadable(path, e.line, "python.manifest", "TOML"));
                    continue;
                }
            },
            Some(FileKind::SetupCfg) => setup_cfg(path, &file.text, entry),
            Some(FileKind::SetupPy) => setup_py(path, &file.text, entry),
            Some(FileKind::Requirements) => requirements(dir, path, &file.text, entry),
            _ => continue,
        }
        if let Some(added) = entry.deps.get_mut(first_dep..) {
            added.sort_by_key(|r| r.lines);
        }
        if entry.manifest.is_none() {
            entry.manifest = Some(path);
        }
    }

    // The packages of the tree: a declared name, else the folder's. A folder under a test folder
    // without a declared name holds what the tests need (`tests/requirements.txt`): no package.
    let mut named: BTreeMap<&str, String> = BTreeMap::new();
    for (dir, d) in &dirs {
        if let Some(declared) = &d.name {
            named.insert(dir, declared.name.clone());
        } else if !in_test_folder(dir)
            && (d.deps.iter().any(|r| r.kind != DepKind::Build) || !d.scripts.is_empty())
        {
            named.insert(dir, folder_name(dir).to_owned());
        }
    }
    let mut by_name: BTreeMap<String, &str> = BTreeMap::new();
    for (dir, name) in &named {
        by_name.entry(normalise(name)).or_insert(dir);
    }

    for (dir, d) in dirs {
        let Some(name) = named.get(dir) else {
            continue;
        };
        let Some(manifest) = d.manifest else {
            continue;
        };
        let deps: Vec<DepFact> = d
            .deps
            .iter()
            .filter_map(|raw| resolve(dir, raw, &named, &by_name))
            .collect();
        let normal: Vec<String> = deps
            .iter()
            .filter(|dep| dep.kind == DepKind::Normal && dep.member_root.is_none())
            .map(|dep| normalise(&dep.name))
            .collect();
        let found = |role: Role| -> Option<(&'static str, &'static str)> {
            FRAMEWORKS
                .iter()
                .find(|(n, r, _)| *r == role && normal.iter().any(|d| d == n))
                .map(|(n, _, label)| (*n, *label))
        };
        let server = found(Role::Web).or_else(|| found(Role::Api));
        let worker = found(Role::Worker);
        let cli = found(Role::Cli);
        let mut technology: Vec<Arc<str>> = vec![Arc::from("Python")];
        for (framework, _, label) in FRAMEWORKS {
            if normal.iter().any(|d| d == framework) {
                push_unique(&mut technology, Arc::from(label));
            }
        }
        let proof = |framework: &str| -> Option<(&DepFact, bool)> {
            let dep = deps.iter().find(|dep| {
                dep.kind == DepKind::Normal
                    && dep.member_root.is_none()
                    && normalise(&dep.name) == framework
            })?;
            let manage =
                framework == "django" && join(dir, "manage.py").is_some_and(|p| input.has_path(&p));
            Some((dep, manage))
        };
        let deployable = |name: &str, kind: ContainerKind, framework: (&str, &str)| {
            let (dep, manage) = proof(framework.0)?;
            let confidence = if framework.0 == "django" && !manage {
                Confidence::Guess
            } else {
                Confidence::Heuristic
            };
            let matched = if manage {
                format!("dependency {} (manage.py)", dep.name)
            } else {
                format!("dependency {}", dep.name)
            };
            let mut ev = dep.evidence.clone();
            ev.detector = Arc::from("python.framework");
            ev.matched = Arc::from(matched.as_str());
            ev.confidence = Confidence::Heuristic;
            Some(DeployableFact {
                root: Arc::from(dir),
                name: Arc::from(name),
                kind,
                kind_confidence: confidence,
                technology: vec![Arc::from("Python"), Arc::from(framework.1)],
                command: None,
                ports: Vec::new(),
                evidence: ev,
            })
        };
        let server_kind = |framework: &str| {
            if framework == "django" {
                ContainerKind::WebApp
            } else {
                ContainerKind::Api
            }
        };
        match (server, worker) {
            (Some(s), Some(w)) => {
                facts
                    .deployables
                    .extend(deployable("web", server_kind(s.0), s));
                facts
                    .deployables
                    .extend(deployable("worker", ContainerKind::Worker, w));
            }
            (Some(s), None) => facts
                .deployables
                .extend(deployable(name, server_kind(s.0), s)),
            (None, Some(w)) => facts
                .deployables
                .extend(deployable(name, ContainerKind::Worker, w)),
            (None, None) => {
                for script in &d.scripts {
                    let mut technology: Vec<Arc<str>> = vec![Arc::from("Python")];
                    if let Some((_, label)) = cli {
                        technology.push(Arc::from(label));
                    }
                    facts.deployables.push(DeployableFact {
                        root: Arc::from(dir),
                        name: Arc::from(script.name.as_str()),
                        kind: ContainerKind::Cli,
                        kind_confidence: if cli.is_some() {
                            Confidence::Heuristic
                        } else {
                            Confidence::Guess
                        },
                        technology,
                        command: None,
                        ports: Vec::new(),
                        evidence: evidence(
                            script.path,
                            (script.line, script.line),
                            "python.script",
                            &format!("script \"{}\"", script.name),
                            script.confidence,
                        ),
                    });
                }
            }
        }
        let package_evidence = if let Some(declared) = &d.name {
            evidence(
                declared.path,
                declared.lines,
                "python.package",
                &format!("package \"{name}\""),
                declared.confidence,
            )
        } else {
            let (path, lines) = d
                .deps
                .first()
                .map(|r| (r.path, r.lines))
                .or_else(|| d.scripts.first().map(|s| (s.path, (s.line, s.line))))
                .unwrap_or((manifest, (1, 1)));
            evidence(
                path,
                lines,
                "python.package",
                &format!("package \"{name}\" (named after its folder)"),
                Confidence::Guess,
            )
        };
        facts.packages.push(PackageFact {
            ecosystem: Ecosystem::Python,
            name: Arc::from(name.as_str()),
            root: Arc::from(dir),
            manifest: Arc::from(d.name.as_ref().map_or(manifest, |n| n.path)),
            workspace_root: d.workspace_root,
            deps,
            technology,
            evidence: package_evidence,
        });
    }
}

/// A dependency matched with the packages of the tree: a local path or a uv workspace source
/// names the package of that directory, and a name that a package of the tree has is that
/// package. `None` for a local path that holds no package.
fn resolve(
    dir: &str,
    raw: &Raw<'_>,
    named: &BTreeMap<&str, String>,
    by_name: &BTreeMap<String, &str>,
) -> Option<DepFact> {
    let (name, member_root) = match &raw.target {
        Target::Path(target) => match named.get(target.as_str()) {
            Some(n) if target != dir => {
                let name = if raw.name.is_empty() {
                    n.clone()
                } else {
                    raw.name.clone()
                };
                (name, Some(target.clone()))
            }
            _ if raw.name.is_empty() => return None,
            _ => (raw.name.clone(), None),
        },
        Target::Name | Target::Workspace => {
            let member = by_name
                .get(&normalise(&raw.name))
                .filter(|d| **d != dir)
                .map(|d| (*d).to_owned());
            (raw.name.clone(), member)
        }
    };
    let matched = if raw.matched.is_empty() {
        format!("dependency {name}")
    } else {
        raw.matched.clone()
    };
    Some(DepFact {
        name: Arc::from(name.as_str()),
        kind: raw.kind,
        member_root: member_root.map(Arc::from),
        evidence: evidence(
            raw.path,
            raw.lines,
            "python.dependency",
            &matched,
            raw.confidence,
        ),
    })
}

/// The name of a package that declares none: its folder's, `app` at the root.
fn folder_name(dir: &str) -> &str {
    match file_name(dir) {
        "" => "app",
        name => name,
    }
}

/// A distribution name as the package index compares it: lower case, `_` and `.` read as `-`.
pub(crate) fn normalise(name: &str) -> String {
    name.trim()
        .chars()
        .map(|c| match c {
            '_' | '.' => '-',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

/// The distribution name of a PEP 508 requirement, as written: without extras, version,
/// marker or URL. `None` when the text does not start with a valid name followed by one of
/// those (a path, a bare URL, an option).
pub(crate) fn requirement_name(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let end = text
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
        .map_or(text.len(), |(i, _)| i);
    let name = text.get(..end)?.trim_end_matches(['.', '_', '-']);
    if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    let rest = text.get(name.len()..)?.trim_start();
    let follows =
        rest.is_empty() || rest.starts_with(['[', '(', '<', '>', '=', '!', '~', ';', '@', ',']);
    follows.then_some(name)
}

/// Whether `dir` is a test folder (`tests`, `test`) or lies under one.
fn in_test_folder(dir: &str) -> bool {
    dir.split('/').any(|s| s == "tests" || s == "test")
}

/// The kind of what an extra, a group or a requirement file holds.
fn kind_of_group(group: &str) -> DepKind {
    let words = group
        .split(['-', '_', '.'])
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>();
    if words.iter().any(|w| DEV_WORDS.contains(&w.as_str())) {
        DepKind::Dev
    } else {
        DepKind::Normal
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "a dependency's every part, kept flat at its many call sites"
)]
fn push_dep<'a>(
    d: &mut Dir<'a>,
    name: &str,
    kind: DepKind,
    target: Target,
    path: &'a str,
    lines: (u32, u32),
    matched: String,
    confidence: Confidence,
) {
    d.deps.push(Raw {
        name: name.to_owned(),
        kind,
        target,
        path,
        lines,
        matched,
        confidence,
    });
}

/// The PEP 508 strings of an array, each with its lines.
fn requirement_items(array: Option<&Node>) -> Vec<(&str, (u32, u32))> {
    array
        .map(Node::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            Some((
                requirement_name(item.as_str()?)?,
                (item.key_line, item.last),
            ))
        })
        .collect()
}

fn pyproject<'a>(dir: &str, path: &'a str, root: &Node, d: &mut Dir<'a>) {
    let project = root.get("project");
    let tool = root.get("tool");
    let poetry = tool.and_then(|t| t.get("poetry"));
    let uv = tool.and_then(|t| t.get("uv"));
    for table in [project, poetry].into_iter().flatten() {
        if let Some(name) = table.get("name")
            && let Some(text) = name.as_str()
        {
            d.declare(text, path, (name.key_line, name.last), Confidence::Exact);
        }
    }
    if uv
        .and_then(|u| u.get("workspace"))
        .is_some_and(Node::is_table)
    {
        d.workspace_root = true;
    }
    let sources: BTreeMap<String, Target> = uv
        .and_then(|u| u.get("sources"))
        .map(Node::entries)
        .unwrap_or_default()
        .iter()
        .filter_map(|(name, spec)| {
            let target = if spec.get("workspace").and_then(Node::as_bool) == Some(true) {
                Target::Workspace
            } else {
                Target::Path(spec.get_str("path").and_then(|p| join(dir, p))?)
            };
            Some((normalise(name), target))
        })
        .collect();
    let target_of = |name: &str| {
        sources
            .get(&normalise(name))
            .cloned()
            .unwrap_or(Target::Name)
    };

    let mut lists: Vec<(Option<&Node>, DepKind, String)> = vec![(
        project.and_then(|p| p.get("dependencies")),
        DepKind::Normal,
        "dependency".to_owned(),
    )];
    for (extra, items) in project
        .and_then(|p| p.get("optional-dependencies"))
        .map(Node::entries)
        .unwrap_or_default()
    {
        lists.push((Some(items), kind_of_extra(extra), format!("extra {extra}")));
    }
    for (group, items) in root
        .get("dependency-groups")
        .map(Node::entries)
        .unwrap_or_default()
    {
        lists.push((Some(items), DepKind::Dev, format!("group {group}")));
    }
    lists.push((
        root.get("build-system").and_then(|b| b.get("requires")),
        DepKind::Build,
        "build requirement".to_owned(),
    ));
    for (items, kind, label) in lists {
        for (name, lines) in requirement_items(items) {
            let matched = if label == "dependency" || label == "build requirement" {
                format!("{label} {name}")
            } else {
                format!("dependency {name} ({label})")
            };
            push_dep(
                d,
                name,
                kind,
                target_of(name),
                path,
                lines,
                matched,
                Confidence::Exact,
            );
        }
    }
    for (name, target) in project
        .and_then(|p| p.get("scripts"))
        .map(Node::entries)
        .unwrap_or_default()
    {
        d.script(name, path, target.key_line, Confidence::Exact);
    }

    let Some(poetry) = poetry else {
        return;
    };
    let mut tables: Vec<(&Node, DepKind, Option<&str>)> = Vec::new();
    if let Some(t) = poetry.get("dependencies") {
        tables.push((t, DepKind::Normal, None));
    }
    if let Some(t) = poetry.get("dev-dependencies") {
        tables.push((t, DepKind::Dev, Some("dev")));
    }
    for (group, table) in poetry.get("group").map(Node::entries).unwrap_or_default() {
        if let Some(t) = table.get("dependencies") {
            let kind = if group == "main" {
                DepKind::Normal
            } else {
                DepKind::Dev
            };
            tables.push((t, kind, Some(group.as_str())));
        }
    }
    for (table, kind, group) in tables {
        for (name, spec) in table.entries() {
            if name.eq_ignore_ascii_case("python") {
                continue;
            }
            let target = spec
                .get_str("path")
                .and_then(|p| join(dir, p))
                .map_or(Target::Name, Target::Path);
            let matched = match group {
                Some(g) => format!("dependency {name} (group {g})"),
                None => format!("dependency {name}"),
            };
            push_dep(
                d,
                name,
                kind,
                target,
                path,
                (spec.key_line, spec.last),
                matched,
                Confidence::Exact,
            );
        }
    }
    for (name, target) in poetry.get("scripts").map(Node::entries).unwrap_or_default() {
        d.script(name, path, target.key_line, Confidence::Exact);
    }
}

/// An extra of `[project.optional-dependencies]` is for development when it is named `dev`,
/// `test`, `tests`, `lint` or `docs`.
fn kind_of_extra(extra: &str) -> DepKind {
    if DEV_WORDS.contains(&extra.to_ascii_lowercase().as_str()) {
        DepKind::Dev
    } else {
        DepKind::Normal
    }
}

fn pipfile<'a>(dir: &str, path: &'a str, root: &Node, d: &mut Dir<'a>) {
    for (table, kind, label) in [
        ("packages", DepKind::Normal, "package"),
        ("dev-packages", DepKind::Dev, "dev-package"),
    ] {
        for (name, spec) in root.get(table).map(Node::entries).unwrap_or_default() {
            let target = spec
                .get_str("path")
                .and_then(|p| join(dir, p))
                .map_or(Target::Name, Target::Path);
            push_dep(
                d,
                name,
                kind,
                target,
                path,
                (spec.key_line, spec.last),
                format!("{label} {name}"),
                Confidence::Exact,
            );
        }
    }
}

/// A requirement written in an INI value or a requirements file, without its comment.
fn without_comment(line: &str) -> &str {
    let mut previous_space = true;
    for (i, c) in line.char_indices() {
        if c == '#' && previous_space {
            return line.get(..i).unwrap_or("");
        }
        previous_space = c.is_whitespace();
    }
    line
}

fn setup_cfg<'a>(path: &'a str, text: &str, d: &mut Dir<'a>) {
    for entry in ini_entries(text) {
        let kind = match (entry.section, entry.key) {
            ("metadata", "name") => {
                if let Some((line, value)) = entry.values.first() {
                    d.declare(value, path, (*line, *line), Confidence::Heuristic);
                }
                continue;
            }
            ("options.entry_points", "console_scripts") => {
                for (line, value) in &entry.values {
                    if let Some((name, _)) = value.split_once('=') {
                        d.script(name, path, *line, Confidence::Heuristic);
                    }
                }
                continue;
            }
            ("options", "install_requires") => DepKind::Normal,
            ("options", "tests_require") => DepKind::Dev,
            ("options", "setup_requires") => DepKind::Build,
            ("options.extras_require", extra) => kind_of_extra(extra),
            _ => continue,
        };
        for (line, value) in &entry.values {
            if let Some(name) = requirement_name(without_comment(value)) {
                push_dep(
                    d,
                    name,
                    kind,
                    Target::Name,
                    path,
                    (*line, *line),
                    format!("dependency {name} ({})", entry.key),
                    Confidence::Heuristic,
                );
            }
        }
    }
}

struct SetupPatterns {
    name: Regex,
    lists: [(Regex, DepKind, &'static str); 3],
    scripts: Regex,
}

fn setup_patterns() -> Option<&'static SetupPatterns> {
    static P: OnceLock<Option<SetupPatterns>> = OnceLock::new();
    P.get_or_init(|| {
        let list = |key: &str| Regex::new(&format!(r"\b{key}\s*=\s*\[")).ok();
        Some(SetupPatterns {
            name: Regex::new(r#"\bname\s*=\s*["']([^"'\n]+)["']"#).ok()?,
            lists: [
                (
                    list("install_requires")?,
                    DepKind::Normal,
                    "install_requires",
                ),
                (list("tests_require")?, DepKind::Dev, "tests_require"),
                (list("setup_requires")?, DepKind::Build, "setup_requires"),
            ],
            scripts: Regex::new(r#"["']console_scripts["']\s*:\s*\["#).ok()?,
        })
    })
    .as_ref()
}

/// The quoted strings of the list that starts at `open` (just after its `[`), up to its `]`.
fn list_strings(text: &str, open: usize) -> Vec<(usize, &str)> {
    let rest = text.get(open..).unwrap_or("");
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut end = rest.len();
    for (i, c) in rest.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '[' => depth += 1,
            None if c == ']' => {
                if depth == 0 {
                    end = i;
                    break;
                }
                depth -= 1;
            }
            Some(_) | None => {}
        }
    }
    quoted_strings(rest.get(..end).unwrap_or(""))
        .into_iter()
        .map(|(at, s)| (open + at, s))
        .collect()
}

fn setup_py<'a>(path: &'a str, text: &str, d: &mut Dir<'a>) {
    let Some(patterns) = setup_patterns() else {
        return;
    };
    let index = LineIndex::new(text);
    if let Some(name) = patterns.name.captures(text).and_then(|c| c.get(1)) {
        let line = index.line_of(name.start());
        d.declare(name.as_str(), path, (line, line), Confidence::Heuristic);
    }
    for (pattern, kind, key) in &patterns.lists {
        for found in pattern.find_iter(text) {
            for (at, item) in list_strings(text, found.end()) {
                if let Some(name) = requirement_name(item) {
                    let line = index.line_of(at);
                    push_dep(
                        d,
                        name,
                        *kind,
                        Target::Name,
                        path,
                        (line, line),
                        format!("dependency {name} ({key})"),
                        Confidence::Heuristic,
                    );
                }
            }
        }
    }
    for found in patterns.scripts.find_iter(text) {
        for (at, item) in list_strings(text, found.end()) {
            if let Some((name, _)) = item.split_once('=') {
                d.script(name, path, index.line_of(at), Confidence::Heuristic);
            }
        }
    }
}

/// A local path of a requirements file (`./libs/core`, `file:../x`, `/abs` is not one), with
/// extras and a fragment removed.
fn local_path(text: &str) -> Option<&str> {
    let text = text.strip_prefix("file:").unwrap_or(text);
    if !(text.starts_with("./") || text.starts_with("../") || text == ".") {
        return None;
    }
    let end = text.find(['[', '#', ' ', ';']).unwrap_or(text.len());
    text.get(..end)
}

/// The `#egg=name` of a URL requirement.
fn egg_name(text: &str) -> Option<&str> {
    let (_, egg) = text.split_once("#egg=")?;
    requirement_name(egg)
}

fn requirements<'a>(dir: &str, path: &'a str, text: &str, d: &mut Dir<'a>) {
    let stem = file_name(path).strip_suffix(".txt").unwrap_or(path);
    let kind = kind_of_group(stem);
    let label = if kind == DepKind::Dev {
        "dev requirement"
    } else {
        "requirement"
    };
    let mut continued = false;
    let mut current: Option<(u32, String, Target)> = None;
    let flush = |current: &mut Option<(u32, String, Target)>, last: u32, d: &mut Dir<'a>| {
        if let Some((first, name, target)) = current.take() {
            let matched = if name.is_empty() {
                String::new()
            } else {
                format!("{label} {name}")
            };
            push_dep(
                d,
                &name,
                kind,
                target,
                path,
                (first, last),
                matched,
                Confidence::Exact,
            );
        }
    };
    let mut last_line = 0;
    for (number, line) in numbered_lines(text) {
        let was_continued = continued;
        let content = without_comment(line).trim_end();
        continued = content.ends_with('\\');
        if was_continued {
            last_line = number;
            if !continued {
                flush(&mut current, last_line, d);
            }
            continue;
        }
        let item = content.trim_end_matches('\\').trim();
        let editable = item
            .strip_prefix("--editable")
            .or_else(|| item.strip_prefix("-e"))
            .map(|rest| rest.trim_start_matches(['=', ' ', '\t']));
        let found = match editable {
            Some(rest) => local_path(rest)
                .and_then(|p| join(dir, p))
                .map(|p| (String::new(), Target::Path(p)))
                .or_else(|| egg_name(rest).map(|n| (n.to_owned(), Target::Name))),
            None if item.is_empty() || item.starts_with('-') => None,
            None => match local_path(item) {
                Some(p) => join(dir, p).map(|p| (String::new(), Target::Path(p))),
                None => requirement_name(item)
                    .or_else(|| egg_name(item))
                    .map(|n| (n.to_owned(), Target::Name)),
            },
        };
        if let Some((name, target)) = found {
            current = Some((number, name, target));
            last_line = number;
            if !continued {
                flush(&mut current, last_line, d);
            }
        }
    }
    flush(&mut current, last_line, d);
}

#[cfg(test)]
#[path = "python_tests.rs"]
mod tests;
