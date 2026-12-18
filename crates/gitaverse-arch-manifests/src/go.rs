//! The Go detector: a package per `go.mod`, its direct requirements, and a deployable per
//! command of the module (`cmd/<name>/main.go`, a root `main.go`).

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_arch_model::{
    Confidence, ContainerKind, DepFact, DepKind, DeployableFact, Ecosystem, Facts, PackageFact,
};

use crate::common::{Input, evidence, push_unique, unreadable};
use crate::files::FileKind;
use crate::paths::{dir_of, file_name, join, relative_to};
use crate::scan::numbered_lines;

/// The detector's name.
pub(crate) const NAME: &str = "go";

/// The files it reads.
pub(crate) const KINDS: [FileKind; 1] = [FileKind::GoMod];

/// What a framework says about a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Api,
    Cli,
}

/// Frameworks by module path without its major-version suffix, in order of precedence.
const FRAMEWORKS: [(&str, Role, &str); 8] = [
    ("github.com/gin-gonic/gin", Role::Api, "Gin"),
    ("github.com/labstack/echo", Role::Api, "Echo"),
    ("github.com/gofiber/fiber", Role::Api, "Fiber"),
    ("github.com/go-chi/chi", Role::Api, "chi"),
    ("github.com/gorilla/mux", Role::Api, "gorilla/mux"),
    ("google.golang.org/grpc", Role::Api, "gRPC"),
    ("github.com/spf13/cobra", Role::Cli, "Cobra"),
    ("github.com/urfave/cli", Role::Cli, "urfave/cli"),
];

/// A `require` of a `go.mod`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Require {
    /// The module path as written, quotes removed.
    pub(crate) path: String,
    /// Its line.
    pub(crate) line: u32,
    /// Marked `// indirect`: a requirement of a dependency, not of the module.
    pub(crate) indirect: bool,
}

/// A `replace` of a `go.mod`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Replace {
    /// The module path replaced.
    pub(crate) from: String,
    /// What replaces it: a local directory (`./x`, `../x`) or a module path.
    pub(crate) to: String,
}

/// What a `go.mod` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GoMod {
    /// The module path and its line.
    pub(crate) module: Option<(String, u32)>,
    /// The requirements, in the order of the file.
    pub(crate) requires: Vec<Require>,
    /// The replacements.
    pub(crate) replaces: Vec<Replace>,
}

/// A word of a `go.mod` line without its quotes.
fn unquote(word: &str) -> &str {
    word.trim_matches(|c| c == '"' || c == '`')
}

/// Reads a `go.mod`: the `module`, `require` and `replace` directives, on one line or in a
/// `( ... )` block. Comments are dropped; `// indirect` marks a requirement.
pub(crate) fn parse(text: &str) -> GoMod {
    let mut out = GoMod::default();
    let mut block: Option<String> = None;
    for (number, line) in numbered_lines(text) {
        let (code, comment) = match line.find("//") {
            Some(at) => (
                line.get(..at).unwrap_or(""),
                line.get(at + 2..).unwrap_or(""),
            ),
            None => (line, ""),
        };
        let indirect = comment
            .split([';', ' ', '\t'])
            .any(|word| word == "indirect");
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        let (directive, rest) = if let Some(open) = &block {
            if code == ")" {
                block = None;
                continue;
            }
            (open.clone(), code)
        } else {
            let (word, rest) = code.split_once(char::is_whitespace).unwrap_or((code, ""));
            let rest = rest.trim();
            if rest == "(" {
                block = Some(word.to_owned());
                continue;
            }
            (word.to_owned(), rest)
        };
        let words: Vec<&str> = rest.split_whitespace().map(unquote).collect();
        match (directive.as_str(), words.as_slice()) {
            ("module", [path, ..]) if out.module.is_none() => {
                out.module = Some(((*path).to_owned(), number));
            }
            ("require", [path, ..]) => out.requires.push(Require {
                path: (*path).to_owned(),
                line: number,
                indirect,
            }),
            ("replace", words) => {
                if let Some(arrow) = words.iter().position(|w| *w == "=>")
                    && let (Some(from), Some(to)) = (words.first(), words.get(arrow + 1))
                    && arrow > 0
                {
                    out.replaces.push(Replace {
                        from: (*from).to_owned(),
                        to: (*to).to_owned(),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// A module path without its major-version suffix (`/v2`, `/v76`).
fn without_major(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((base, last))
            if last.len() > 1
                && last.starts_with('v')
                && last
                    .get(1..)
                    .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())) =>
        {
            base
        }
        _ => path,
    }
}

/// The name of a module's root command: the last segment of its path, without the major
/// version.
fn command_name(module: &str) -> &str {
    file_name(without_major(module))
}

/// A command whose name says it is a command-line tool (`shopctl`, `cli`, `admin-cli`).
fn cli_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with("ctl") || name.contains("cli")
}

struct Module<'a> {
    path: &'a str,
    dir: &'a str,
    go_mod: GoMod,
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let mut modules: Vec<Module<'_>> = Vec::new();
    for file in input.files_of(&KINDS) {
        let go_mod = parse(&file.text);
        if go_mod.module.is_none() {
            facts
                .notes
                .push(unreadable(&file.path, 1, "go.module", "go.mod"));
            continue;
        }
        modules.push(Module {
            path: &file.path,
            dir: dir_of(&file.path),
            go_mod,
        });
    }
    let mut by_path: BTreeMap<&str, &str> = BTreeMap::new();
    for m in &modules {
        if let Some((path, _)) = &m.go_mod.module {
            by_path.entry(path.as_str()).or_insert(m.dir);
        }
    }
    let dirs: Vec<&str> = modules.iter().map(|m| m.dir).collect();

    for module in &modules {
        let Some((name, module_line)) = &module.go_mod.module else {
            continue;
        };
        let mut deps: Vec<DepFact> = Vec::new();
        for require in module.go_mod.requires.iter().filter(|r| !r.indirect) {
            let local = module
                .go_mod
                .replaces
                .iter()
                .find(|r| r.from == require.path)
                .filter(|r| r.to.starts_with("./") || r.to.starts_with("../"))
                .and_then(|r| join(module.dir, &r.to))
                .filter(|d| dirs.contains(&d.as_str()));
            let member_root = local
                .or_else(|| by_path.get(require.path.as_str()).map(|d| (*d).to_owned()))
                .filter(|d| d != module.dir);
            deps.push(DepFact {
                name: Arc::from(require.path.as_str()),
                kind: DepKind::Normal,
                member_root: member_root.map(Arc::from),
                evidence: evidence(
                    module.path,
                    (require.line, require.line),
                    "go.require",
                    &format!("require {}", require.path),
                    Confidence::Exact,
                ),
            });
        }
        let external: Vec<&str> = deps
            .iter()
            .filter(|d| d.member_root.is_none())
            .map(|d| without_major(&d.name))
            .collect();
        let found = |role: Role| {
            FRAMEWORKS
                .iter()
                .find(|(path, r, _)| *r == role && external.contains(path))
                .map(|(_, _, label)| *label)
        };
        let (api, cli) = (found(Role::Api), found(Role::Cli));
        let mut technology: Vec<Arc<str>> = vec![Arc::from("Go")];
        for (path, _, label) in FRAMEWORKS {
            if external.contains(&path) {
                push_unique(&mut technology, Arc::from(label));
            }
        }
        for (command, rel) in commands(module, name, &dirs, input) {
            let (kind, confidence, label) = match (api, cli) {
                (Some(_), Some(c)) if cli_name(&command) => {
                    (ContainerKind::Cli, Confidence::Guess, Some(c))
                }
                (Some(a), _) => (ContainerKind::Api, Confidence::Heuristic, Some(a)),
                (None, Some(c)) => (ContainerKind::Cli, Confidence::Heuristic, Some(c)),
                (None, None) => (ContainerKind::Cli, Confidence::Guess, None),
            };
            let mut technology: Vec<Arc<str>> = vec![Arc::from("Go")];
            technology.extend(label.map(Arc::from));
            facts.deployables.push(DeployableFact {
                root: Arc::from(module.dir),
                name: Arc::from(command.as_str()),
                kind,
                kind_confidence: confidence,
                technology,
                command: None,
                ports: Vec::new(),
                evidence: evidence(
                    module.path,
                    (*module_line, *module_line),
                    "go.command",
                    &format!("command \"{command}\" ({rel})"),
                    Confidence::Exact,
                ),
            });
        }
        facts.packages.push(PackageFact {
            ecosystem: Ecosystem::Go,
            name: Arc::from(name.as_str()),
            root: Arc::from(module.dir),
            manifest: Arc::from(module.path),
            workspace_root: false,
            deps,
            technology,
            evidence: evidence(
                module.path,
                (*module_line, *module_line),
                "go.module",
                &format!("module \"{name}\""),
                Confidence::Exact,
            ),
        });
    }
}

/// The commands of a module, `(name, path relative to the module)`: its root `main.go`, then
/// each `cmd/<name>/main.go`, unless a module nested deeper owns the file.
fn commands(
    module: &Module<'_>,
    module_path: &str,
    dirs: &[&str],
    input: &Input<'_>,
) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for path in &input.paths {
        let Some(rel) = relative_to(path, module.dir) else {
            continue;
        };
        let name = match rel.split('/').collect::<Vec<_>>().as_slice() {
            ["main.go"] => command_name(module_path),
            ["cmd", name, "main.go"] => name,
            _ => continue,
        };
        let owner = dirs
            .iter()
            .filter(|d| relative_to(dir_of(path), d).is_some())
            .max_by_key(|d| d.len());
        if owner != Some(&module.dir) || name.is_empty() {
            continue;
        }
        found.push((name.to_owned(), rel.to_owned()));
    }
    found.sort_by(|a, b| (a.1 != "main.go", &a.1).cmp(&(b.1 != "main.go", &b.1)));
    found
}

#[cfg(test)]
#[path = "go_tests.rs"]
mod tests;
