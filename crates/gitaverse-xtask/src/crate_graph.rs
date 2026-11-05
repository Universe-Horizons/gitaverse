//! Crate-graph check (replaces `package-graph.json` and dependency-cruiser): every workspace
//! crate's dependencies, read from `cargo metadata`, against the dependency table and rules of
//! `docs/management/rust-port-plan.md` §3 (layers from §2).
//!
//! Errors (exit 1):
//!
//! - a workspace dependency (normal or build) that the crate's row in the §3 table does not list
//!   (an entry marked `(dev)` allows only a dev-dependency);
//! - a workspace dev-dependency that is neither listed nor a test crate (a crate's dev-dependency
//!   on itself, which turns on its own `test-support` feature, is always allowed);
//! - a test crate as a normal or build dependency of a production crate;
//! - an engine crate without one of the dev-dependencies the §3 rules require of every engine
//!   crate (`git-fixtures`, `testing`, `test-support`);
//! - a crate the pure-crate rule names (`kernel`, `domain`, ...) depending on an I/O crate
//!   (`async-process`, `async-io`, `notify`), outside its dev-dependencies;
//! - a dependency on a crate the port excludes ([`BANNED`]), declared by a workspace crate or
//!   anywhere in the resolved dependency graph of the desktop platforms ([`DESKTOP_PLATFORMS`]:
//!   transitively, dev-dependencies included), or a workspace crate declaring a crate of
//!   [`BANNED_DIRECT`];
//! - a workspace crate without a row in the table.
//!
//! Warnings (errors with `--strict`): a third-party dependency that the row's "Key third-party
//! dependencies" cell does not mention. A normal or build dependency must be mentioned outside
//! the cell's `(dev: ...)` remark; a dev-dependency may be mentioned anywhere in the cell.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::Command;

use gitaverse_kernel::{ErrorCode, Result};
use serde::Deserialize;

use crate::markdown::{backticked, cells, is_separator, split_top_level, strip_parentheses};
use crate::{Args, cargo_program, io_error, read_text, xtask_error};

/// Third-party crates that may not appear anywhere in the resolved dependency graph: libgit2 and
/// gitoxide bindings (the port keeps the git CLI, rust-port-plan.md §1), and the tokio and
/// async-std runtimes (runtime-agnostic async, rust-coding-standards.md §9).
pub const BANNED: [&str; 4] = ["git2", "gix", "tokio", "async-std"];

/// Third-party crates no workspace crate may declare, though a third-party crate may use them
/// internally: `async-trait` (our traits return `BoxFuture` or `impl Future`,
/// rust-coding-standards.md §9). GPUI's Linux accessibility and portal stack (`zbus`, under
/// `accesskit_unix` and `ashpd`) uses it, which changes nothing for our code.
pub const BANNED_DIRECT: [&str; 1] = ["async-trait"];

/// The target platforms whose resolved graph is searched for [`BANNED`] crates: the desktop
/// targets Gitaverse ships for (x64 and arm64 on Linux, Windows and macOS). Dependencies of other
/// targets (GPUI Kit pulls tokio through reqwest for `wasm32` only) are never built for the
/// product.
pub const DESKTOP_PLATFORMS: [&str; 7] = [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "x86_64-pc-windows-gnu",
    "aarch64-pc-windows-msvc",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
];

const CRATE_PREFIX: &str = "gitaverse-";

/// The full crate name for a short name of the plan (`git-read` → `gitaverse-git-read`).
fn full_name(short: &str) -> String {
    if short.starts_with(CRATE_PREFIX) {
        short.to_owned()
    } else {
        format!("{CRATE_PREFIX}{short}")
    }
}

/// The crates a table row applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CratePattern {
    /// One crate.
    Exact(String),
    /// Every crate whose name starts with the prefix (`gitaverse-api-*`).
    Prefix(String),
}

impl CratePattern {
    fn matches(&self, name: &str) -> bool {
        match self {
            Self::Exact(n) => n == name,
            Self::Prefix(p) => name.starts_with(p.as_str()),
        }
    }
}

/// One entry of the "May depend on (workspace)" cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Allowed {
    /// A crate.
    Crate(String),
    /// Whatever the row of that crate allows (``as `api` ``, `git-engine (and its parts)`).
    AllowedOf(String),
    /// Every production crate (`every production crate`).
    EveryProduction,
    /// A crate allowed only as a dev-dependency (`patch (dev)`).
    DevOnly(String),
}

/// A row of the §3 dependency table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The crates of the row.
    pub crates: Vec<CratePattern>,
    /// What they may depend on in the workspace.
    pub allowed: Vec<Allowed>,
    /// The "Key third-party dependencies" cell, verbatim.
    pub third_party: String,
}

/// The dependency rules of rust-port-plan.md.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    /// The §3 table rows.
    pub rules: Vec<Rule>,
    /// Layer of each crate of the §2 crate map (`L0` ... `L6`, `UI`, `test`, `tool`).
    pub layers: BTreeMap<String, String>,
    /// The test crates of the §3 rules.
    pub test_crates: BTreeSet<String>,
    /// The crates that do no I/O (§3 rules).
    pub pure_crates: BTreeSet<String>,
    /// The third-party I/O crates pure crates must not depend on (§3 rules).
    pub io_crates: BTreeSet<String>,
    /// Dev-dependencies the §3 rules require of every crate of a group (the engine crates and
    /// `git-fixtures`, `testing`, `test-support`).
    pub required_dev: Vec<RequiredDev>,
}

/// A §3 rule of the shape "Every engine crate (`a`, `b`) has `x`, `y` and `z` as
/// dev-dependencies."
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RequiredDev {
    /// The crates the rule applies to.
    pub crates: BTreeSet<String>,
    /// The dev-dependencies each of them must declare.
    pub required: BTreeSet<String>,
}

fn parse_error(what: &str) -> gitaverse_kernel::AppError {
    xtask_error(
        ErrorCode::ParseError,
        "xtask.crateGraph.plan",
        format!("rust-port-plan.md: {what}"),
    )
}

/// The lines of the `## <number>.` section.
fn section<'a>(markdown: &'a str, number: &str) -> Vec<&'a str> {
    let heading = format!("## {number}. ");
    markdown
        .lines()
        .skip_while(|l| !l.starts_with(&heading))
        .skip(1)
        .take_while(|l| !l.starts_with("## "))
        .collect()
}

/// The rows (cells) of the first table of `lines` whose header has every one of `columns`, and
/// the index of each column.
fn table(lines: &[&str], columns: &[&str]) -> Option<(Vec<usize>, Vec<Vec<String>>)> {
    let mut rows = lines.iter().map(|l| cells(l));
    while let Some(header) = rows.next() {
        let found: Option<Vec<usize>> = columns
            .iter()
            .map(|c| header.iter().position(|h| h.starts_with(c)))
            .collect();
        let Some(found) = found else { continue };
        let body = rows
            .by_ref()
            .take_while(|r| !r.is_empty())
            .filter(|r| !is_separator(r))
            .collect();
        return Some((found, body));
    }
    None
}

fn parse_crate_cell(cell: &str) -> Vec<CratePattern> {
    let mut out = Vec::new();
    let mut first: Option<String> = None;
    for name in backticked(cell) {
        let name = if name.starts_with('-') {
            // `gitaverse-adapter-gpg`, `-credentials`: the suffix replaces the last segment.
            match first.as_deref().and_then(|f| f.rsplit_once('-')) {
                Some((stem, _)) => format!("{stem}{name}"),
                None => continue,
            }
        } else {
            name.to_owned()
        };
        if !name.starts_with(CRATE_PREFIX) {
            continue;
        }
        if first.is_none() {
            first = Some(name.clone());
        }
        out.push(match name.strip_suffix('*') {
            Some(prefix) => CratePattern::Prefix(prefix.to_owned()),
            None => CratePattern::Exact(name),
        });
    }
    out
}

fn parse_allowed_cell(cell: &str) -> Vec<Allowed> {
    let mut out = Vec::new();
    for item in split_top_level(cell, ',') {
        let (name, remarks) = strip_parentheses(item);
        let name = name.replace('`', "");
        let name = name.trim();
        let lower = name.to_lowercase();
        if lower.is_empty() || lower == "none" {
            continue;
        }
        if lower == "every production crate" {
            out.push(Allowed::EveryProduction);
            continue;
        }
        if let Some(of) = lower.strip_prefix("as ") {
            out.push(Allowed::AllowedOf(full_name(of.trim())));
            continue;
        }
        let name = lower.strip_prefix("plus ").unwrap_or(&lower).trim();
        if remarks.iter().any(|r| r.trim().starts_with("dev")) {
            out.push(Allowed::DevOnly(full_name(name)));
            continue;
        }
        out.push(Allowed::Crate(full_name(name)));
        if remarks.iter().any(|r| r.contains("its parts")) {
            out.push(Allowed::AllowedOf(full_name(name)));
        }
    }
    out
}

/// "Every engine crate (`git-read`, `git-write`) has `git-fixtures`, `testing` and
/// `test-support` as dev-dependencies." as a [`RequiredDev`]; `None` for any other line.
fn parse_required_dev(line: &str) -> Option<RequiredDev> {
    let (_, rest) = line.split_once("Every ")?;
    let (group, rest) = rest.split_once(") has ")?;
    let (_, inside) = group.split_once('(')?;
    let (required, _) = rest.split_once(" as dev-dependencies")?;
    let crates: BTreeSet<String> = backticked(inside).into_iter().map(full_name).collect();
    let required: BTreeSet<String> = backticked(required).into_iter().map(full_name).collect();
    (!crates.is_empty() && !required.is_empty()).then_some(RequiredDev { crates, required })
}

/// The cell text outside its `(dev: ...)` remarks, and the text inside them.
fn split_dev_remarks(cell: &str) -> (String, String) {
    let mut normal = String::new();
    let mut dev = String::new();
    let mut rest = cell;
    while let Some(start) = rest.find("(dev:") {
        normal.push_str(&rest[..start]);
        let inner = &rest[start + 1..];
        let mut depth = 1usize;
        let mut end = inner.len();
        for (i, c) in inner.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        dev.push_str(&inner[..end]);
        dev.push(' ');
        rest = inner.get(end + 1..).unwrap_or_default();
    }
    normal.push_str(rest);
    (normal, dev)
}

impl Plan {
    /// Parses the §2 crate map, the §3 table and the §3 rules.
    ///
    /// # Errors
    ///
    /// `ParseError` when a table or rule is missing.
    pub fn parse(markdown: &str) -> Result<Self> {
        let s2 = section(markdown, "2");
        let (cols, rows) = table(&s2, &["Rust crate", "Layer"])
            .ok_or_else(|| parse_error("§2 has no table with `Rust crate` and `Layer`"))?;
        let mut layers = BTreeMap::new();
        for row in rows {
            let krate = row.get(cols[0]).and_then(|c| {
                backticked(c)
                    .into_iter()
                    .find(|n| n.starts_with(CRATE_PREFIX))
            });
            let layer = row.get(cols[1]).and_then(|c| c.split_whitespace().next());
            if let (Some(krate), Some(layer)) = (krate, layer) {
                layers
                    .entry(krate.to_owned())
                    .or_insert_with(|| layer.to_owned());
            }
        }

        let s3 = section(markdown, "3");
        let (cols, rows) = table(&s3, &["Crate", "May depend on", "Key third-party"])
            .ok_or_else(|| parse_error("§3 has no dependency table"))?;
        let mut rules = Vec::new();
        for row in rows {
            let cell = |i: usize| row.get(cols[i]).map_or("", String::as_str);
            let crates = parse_crate_cell(cell(0));
            if crates.is_empty() {
                return Err(parse_error(&format!(
                    "§3 row `{}` names no gitaverse crate",
                    cell(0)
                )));
            }
            rules.push(Rule {
                crates,
                allowed: parse_allowed_cell(cell(1)),
                third_party: cell(2).to_owned(),
            });
        }

        let test_crates = s3
            .iter()
            .find_map(|l| l.split_once("Test crates (").map(|(_, rest)| rest))
            .and_then(|rest| rest.split_once(')'))
            .map(|(inside, _)| backticked(inside).into_iter().map(full_name).collect())
            .ok_or_else(|| parse_error("§3 has no `Test crates (...)` rule"))?;
        let pure_line = s3
            .iter()
            .find(|l| l.contains("do no I/O"))
            .ok_or_else(|| parse_error("§3 has no `do no I/O` rule"))?;
        let (before, after) = pure_line.split_once("do no I/O").unwrap_or_default();
        let pure_crates = backticked(before).into_iter().map(full_name).collect();
        let io_crates: BTreeSet<String> = after
            .split_once("(no ")
            .and_then(|(_, rest)| rest.split_once(" in those crates)"))
            .map(|(inside, _)| backticked(inside).into_iter().map(str::to_owned).collect())
            .unwrap_or_default();
        if io_crates.is_empty() {
            return Err(parse_error(
                "§3 `do no I/O` rule lists no `(no ... in those crates)` dependencies",
            ));
        }
        let required_dev = s3.iter().filter_map(|l| parse_required_dev(l)).collect();
        Ok(Self {
            rules,
            layers,
            test_crates,
            pure_crates,
            io_crates,
            required_dev,
        })
    }

    /// The workspace crates `krate` may have only as dev-dependencies (entries marked `(dev)`
    /// in its row).
    pub fn dev_only_for(&self, krate: &str) -> BTreeSet<String> {
        self.rule_for(krate)
            .map(|r| {
                r.allowed
                    .iter()
                    .filter_map(|a| match a {
                        Allowed::DevOnly(c) => Some(c.clone()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The row for `krate`: an exact row first, then a pattern row.
    pub fn rule_for(&self, krate: &str) -> Option<&Rule> {
        let exact = self.rules.iter().find(|r| {
            r.crates
                .iter()
                .any(|p| matches!(p, CratePattern::Exact(n) if n == krate))
        });
        exact.or_else(|| {
            self.rules
                .iter()
                .find(|r| r.crates.iter().any(|p| p.matches(krate)))
        })
    }

    /// True for a crate of the product (not a test crate and not a tool).
    pub fn is_production(&self, krate: &str) -> bool {
        !self.test_crates.contains(krate)
            && self
                .layers
                .get(krate)
                .is_none_or(|l| l != "tool" && l != "test")
    }

    /// The workspace crates `krate` may depend on, among `members`. `None` without a row.
    pub fn allowed_for(&self, krate: &str, members: &BTreeSet<String>) -> Option<BTreeSet<String>> {
        let mut out = BTreeSet::new();
        let mut seen = BTreeSet::new();
        self.collect_allowed(krate, members, &mut out, &mut seen)?;
        out.remove(krate);
        Some(out)
    }

    fn collect_allowed(
        &self,
        krate: &str,
        members: &BTreeSet<String>,
        out: &mut BTreeSet<String>,
        seen: &mut BTreeSet<String>,
    ) -> Option<()> {
        if !seen.insert(krate.to_owned()) {
            return Some(());
        }
        let rule = self.rule_for(krate)?;
        for item in &rule.allowed {
            match item {
                Allowed::Crate(c) => {
                    out.insert(c.clone());
                }
                Allowed::AllowedOf(c) => {
                    // A row that names a crate without a row of its own allows nothing more.
                    let _ = self.collect_allowed(c, members, out, seen);
                }
                Allowed::EveryProduction => {
                    out.extend(members.iter().filter(|m| self.is_production(m)).cloned());
                }
                // Dev-only entries never widen the normal dependencies (see `dev_only_for`).
                Allowed::DevOnly(_) => {}
            }
        }
        Some(())
    }
}

/// The kind of a dependency (`cargo metadata` `kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DepKind {
    /// `[dependencies]`.
    Normal,
    /// `[dev-dependencies]`.
    Dev,
    /// `[build-dependencies]`.
    Build,
}

/// One declared dependency of a package.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Dependency {
    /// The package name (not the rename).
    pub name: String,
    /// `null`, `"dev"` or `"build"`.
    #[serde(default)]
    pub kind: Option<String>,
    /// The `cfg(...)` target, if the dependency is platform specific.
    #[serde(default)]
    pub target: Option<String>,
}

impl Dependency {
    /// The dependency kind.
    pub fn dep_kind(&self) -> DepKind {
        match self.kind.as_deref() {
            Some("dev") => DepKind::Dev,
            Some("build") => DepKind::Build,
            _ => DepKind::Normal,
        }
    }
}

/// A package of `cargo metadata` (a workspace member or a resolved dependency).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Package {
    /// The package name.
    pub name: String,
    /// The package id.
    pub id: String,
    /// Its declared dependencies.
    pub dependencies: Vec<Dependency>,
}

/// The part of `cargo metadata --format-version 1` the check reads.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Metadata {
    /// Every package: the workspace members and every resolved dependency.
    pub packages: Vec<Package>,
    /// The ids of the workspace members.
    pub workspace_members: Vec<String>,
}

impl Metadata {
    /// The workspace member packages.
    pub fn members(&self) -> Vec<&Package> {
        self.packages
            .iter()
            .filter(|p| self.workspace_members.contains(&p.id))
            .collect()
    }
}

/// How bad a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Fails the check.
    Error,
    /// Fails the check only with `--strict`.
    Warning,
}

/// One violation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// Error or warning.
    pub severity: Severity,
    /// The crate whose manifest has the dependency.
    pub krate: String,
    /// What is wrong.
    pub message: String,
}

/// Result of [`check`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// Workspace crates checked.
    pub crates: usize,
    /// Dependency declarations checked.
    pub edges: usize,
    /// Violations, sorted (errors first, then by crate).
    pub findings: Vec<Finding>,
}

impl Report {
    /// Number of findings of `severity`.
    pub fn count(&self, severity: Severity) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == severity)
            .count()
    }
}

/// True when `text` mentions `name` as a whole word (crate-name characters around it do not
/// count as boundaries).
fn mentions(text: &str, name: &str) -> bool {
    let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        !before.is_some_and(is_name_char) && !after.is_some_and(is_name_char)
    })
}

fn kind_label(kind: DepKind) -> &'static str {
    match kind {
        DepKind::Normal => "dependency",
        DepKind::Dev => "dev-dependency",
        DepKind::Build => "build-dependency",
    }
}

/// Checks every workspace member of `metadata` against `plan`.
pub fn check(plan: &Plan, metadata: &Metadata) -> Report {
    let members_list = metadata.members();
    let members: BTreeSet<String> = members_list.iter().map(|p| p.name.clone()).collect();
    let mut report = Report {
        crates: members_list.len(),
        ..Report::default()
    };
    let mut push = |severity, krate: &str, message: String| {
        report.findings.push(Finding {
            severity,
            krate: krate.to_owned(),
            message,
        });
    };
    let mut edges = 0;
    for package in members_list {
        let name = package.name.as_str();
        let Some(allowed) = plan.allowed_for(name, &members) else {
            push(
                Severity::Error,
                name,
                format!("`{name}` has no row in the rust-port-plan.md §3 dependency table"),
            );
            continue;
        };
        let rule = plan.rule_for(name);
        let (normal_text, _) =
            rule.map_or_else(Default::default, |r| split_dev_remarks(&r.third_party));
        let dev_only = plan.dev_only_for(name);
        let production = plan.is_production(name);
        let pure = plan.pure_crates.contains(name);
        let dev_deps: BTreeSet<&str> = package
            .dependencies
            .iter()
            .filter(|d| d.dep_kind() == DepKind::Dev)
            .map(|d| d.name.as_str())
            .collect();
        for group in plan.required_dev.iter().filter(|g| g.crates.contains(name)) {
            for required in group.required.iter().filter(|r| members.contains(*r)) {
                if !dev_deps.contains(required.as_str()) {
                    push(
                        Severity::Error,
                        name,
                        format!(
                            "`{name}` lacks the dev-dependency `{required}`, which \
                             rust-port-plan.md §3 requires of every crate of its group"
                        ),
                    );
                }
            }
        }
        let mut seen = BTreeSet::new();
        for dep in &package.dependencies {
            let kind = dep.dep_kind();
            // The same dependency may be declared once per target; report it once.
            if !seen.insert((dep.name.clone(), kind)) {
                continue;
            }
            edges += 1;
            let dep_name = dep.name.as_str();
            let label = kind_label(kind);
            if dep_name == name && kind == DepKind::Dev {
                // A self dev-dependency turns on the crate's own `test-support` feature for its
                // integration tests; it adds no edge.
                continue;
            }
            if BANNED.contains(&dep_name) || BANNED_DIRECT.contains(&dep_name) {
                push(
                    Severity::Error,
                    name,
                    format!("`{name}` has a {label} on `{dep_name}`, which the port excludes"),
                );
                continue;
            }
            if members.contains(dep_name) {
                let test_crate = plan.test_crates.contains(dep_name);
                if kind == DepKind::Dev {
                    if !allowed.contains(dep_name) && !dev_only.contains(dep_name) && !test_crate {
                        push(
                            Severity::Error,
                            name,
                            format!(
                                "`{name}` has a dev-dependency on `{dep_name}`, which is neither \
                                 allowed by rust-port-plan.md §3 nor a test crate"
                            ),
                        );
                    }
                } else if production && test_crate {
                    push(
                        Severity::Error,
                        name,
                        format!(
                            "`{name}` has a {label} on the test crate `{dep_name}`; test crates \
                             belong in [dev-dependencies]"
                        ),
                    );
                } else if dev_only.contains(dep_name) && !allowed.contains(dep_name) {
                    push(
                        Severity::Error,
                        name,
                        format!(
                            "`{name}` has a {label} on `{dep_name}`, which rust-port-plan.md §3 \
                             allows only as a dev-dependency"
                        ),
                    );
                } else if !allowed.contains(dep_name) {
                    push(
                        Severity::Error,
                        name,
                        format!(
                            "`{name}` has a {label} on `{dep_name}`, which rust-port-plan.md §3 \
                             does not allow"
                        ),
                    );
                }
                continue;
            }
            if kind == DepKind::Dev {
                if !rule.is_some_and(|r| mentions(&r.third_party, dep_name)) {
                    push(
                        Severity::Warning,
                        name,
                        format!(
                            "`{name}` has a dev-dependency on `{dep_name}`, which its \
                             rust-port-plan.md §3 row does not list"
                        ),
                    );
                }
                continue;
            }
            if pure && plan.io_crates.contains(dep_name) {
                push(
                    Severity::Error,
                    name,
                    format!(
                        "`{name}` does no I/O (rust-port-plan.md §3) but has a {label} on \
                         `{dep_name}`"
                    ),
                );
                continue;
            }
            if !mentions(&normal_text, dep_name) {
                push(
                    Severity::Warning,
                    name,
                    format!(
                        "`{name}` has a {label} on `{dep_name}`, which its rust-port-plan.md §3 \
                         row does not list (outside its dev remarks)"
                    ),
                );
            }
        }
    }
    // Banned crates anywhere in the resolved graph (`cargo metadata` without `--no-deps`).
    for banned in metadata
        .packages
        .iter()
        .filter(|p| BANNED.contains(&p.name.as_str()) && !members.contains(&p.name))
    {
        let mut through: Vec<&str> = metadata
            .packages
            .iter()
            .filter(|p| p.dependencies.iter().any(|d| d.name == banned.name))
            .map(|p| p.name.as_str())
            .collect();
        through.sort_unstable();
        through.dedup();
        push(
            Severity::Error,
            &banned.name,
            format!(
                "`{}` is in the resolved dependency graph (required by {}), which the port \
                 excludes",
                banned.name,
                if through.is_empty() {
                    "an unknown crate".to_owned()
                } else {
                    through.join(", ")
                }
            ),
        );
    }
    report.edges = edges;
    report.findings.sort();
    report
}

/// Runs `cargo metadata --format-version 1` for the workspace at `root` (with the resolved
/// dependencies of the [`DESKTOP_PLATFORMS`], so banned crates are found transitively).
///
/// # Errors
///
/// `Io` when cargo cannot run or fails, `ParseError` when its output is not the expected JSON.
pub fn load_metadata(root: &Path) -> Result<Metadata> {
    if let Ok(metadata) = run_metadata(root, &DESKTOP_PLATFORMS) {
        return Ok(metadata);
    }
    // Some cargo releases panic ("no entry found for key", `cargo_metadata.rs`) when one call
    // filters for Linux and Windows together on a macOS host. One call per platform, merged by
    // package id, resolves the same graph.
    let mut parts = Vec::with_capacity(DESKTOP_PLATFORMS.len());
    for platform in DESKTOP_PLATFORMS {
        parts.push(run_metadata(root, &[platform])?);
    }
    Ok(merge_metadata(parts))
}

/// Merges the `cargo metadata` of several platforms: the union of the packages (by id) and of
/// the workspace members, in first-seen order.
pub fn merge_metadata(parts: Vec<Metadata>) -> Metadata {
    let mut seen = BTreeSet::new();
    let mut members = BTreeSet::new();
    let mut merged = Metadata {
        packages: Vec::new(),
        workspace_members: Vec::new(),
    };
    for part in parts {
        for package in part.packages {
            if seen.insert(package.id.clone()) {
                merged.packages.push(package);
            }
        }
        for member in part.workspace_members {
            if members.insert(member.clone()) {
                merged.workspace_members.push(member);
            }
        }
    }
    merged
}

/// One `cargo metadata` call filtered for `platforms`.
fn run_metadata(root: &Path, platforms: &[&str]) -> Result<Metadata> {
    // `--locked`: the check never changes `Cargo.lock`. Offline first; the resolved graph covers
    // every desktop platform, so a crate for a platform never built here may still need a
    // download.
    let run = |offline: bool| {
        let mut cmd = Command::new(cargo_program());
        cmd.args(["metadata", "--format-version", "1", "--locked"]);
        for platform in platforms {
            cmd.args(["--filter-platform", platform]);
        }
        if offline {
            cmd.arg("--offline");
        }
        cmd.arg("--manifest-path")
            .arg(root.join("Cargo.toml"))
            .output()
            .map_err(|e| io_error(&e, "run `cargo metadata`"))
    };
    let mut output = run(true)?;
    if !output.status.success() {
        output = run(false)?;
    }
    if !output.status.success() {
        return Err(xtask_error(
            ErrorCode::Io,
            "xtask.crateGraph.metadata",
            "`cargo metadata` failed".to_owned(),
        )
        .with_stderr_tail(String::from_utf8_lossy(&output.stderr)));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| {
        xtask_error(
            ErrorCode::ParseError,
            "xtask.crateGraph.metadata",
            format!("cannot read the `cargo metadata` output: {e}"),
        )
    })
}

/// `check-crate-graph [--strict]`.
///
/// # Errors
///
/// `InvalidArgument` for unknown options, `Io`/`ParseError` when the plan or the metadata
/// cannot be read.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let strict = args.flag("--strict");
    args.finish()?;
    let plan = Plan::parse(&read_text(&root.join("docs/management/rust-port-plan.md"))?)?;
    let report = check(&plan, &load_metadata(root)?);
    write_report(&report, out).map_err(|e| io_error(&e, "write the report"))?;
    let failed =
        report.count(Severity::Error) > 0 || (strict && report.count(Severity::Warning) > 0);
    Ok(u8::from(failed))
}

/// Prints the summary line and one line per finding.
///
/// # Errors
///
/// Write errors of `out`.
pub fn write_report(report: &Report, out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(
        out,
        "crate-graph: {} crates, {} dependency declarations, {} errors, {} warnings",
        report.crates,
        report.edges,
        report.count(Severity::Error),
        report.count(Severity::Warning)
    )?;
    for f in &report.findings {
        let tag = match f.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        writeln!(out, "  {tag}: {}", f.message)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
