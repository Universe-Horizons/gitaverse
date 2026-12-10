//! The .NET detector: a package per `*.csproj` and `*.fsproj` (its SDK, `OutputType`, package and
//! project references), and the projects each `*.sln` lists.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{
    Confidence, ContainerKind, DepFact, DepKind, DeployableFact, Ecosystem, Facts, Note, NoteKind,
    PackageFact,
};
use regex::Regex;

use crate::common::{Input, evidence, unreadable};
use crate::files::{FileKind, classify};
use crate::paths::{dir_of, file_name, join};
use crate::scan::numbered_lines;
use crate::xml_doc::{self, child, children, text};

/// The detector's name.
pub(crate) const NAME: &str = "dotnet";

/// The files it reads.
pub(crate) const KINDS: [FileKind; 2] = [FileKind::Solution, FileKind::DotNetProject];

/// The package that makes a project a test project.
const TEST_SDK: &str = "Microsoft.NET.Test.Sdk";

/// SDKs that say what a project is.
const SDKS: [(&str, ContainerKind, &str); 3] = [
    ("Microsoft.NET.Sdk.Web", ContainerKind::Api, "ASP.NET Core"),
    (
        "Microsoft.NET.Sdk.Worker",
        ContainerKind::Worker,
        ".NET Worker",
    ),
    (
        "Microsoft.NET.Sdk.BlazorWebAssembly",
        ContainerKind::WebApp,
        "Blazor",
    ),
];

/// A reference of a project file.
enum Reference {
    /// A package, by its `Include`.
    Package(String),
    /// Another project, by its repository path.
    Project(String),
}

/// A project file as read.
struct Proj<'a> {
    path: &'a str,
    dir: &'a str,
    name: &'a str,
    language: &'static str,
    root_line: u32,
    sdk: Option<(String, (u32, u32))>,
    output_type: Option<(String, (u32, u32))>,
    test: bool,
    references: Vec<(Reference, (u32, u32))>,
}

/// The project's name: its file's name without the extension.
fn stem(path: &str) -> &str {
    let name = file_name(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// Reads a project file: `Err` with the line of the error when it is not XML, `Ok(None)` when
/// its root is not a `<Project>`.
fn read<'a>(path: &'a str, source: &str) -> Result<Option<Proj<'a>>, u32> {
    let xml = xml_doc::parse(source).map_err(|e| e.line)?;
    let root = xml.doc.root_element();
    if root.tag_name().name() != "Project" {
        return Ok(None);
    }
    let root_line = xml.lines(root).0;
    let sdk_name = |s: &str| s.split('/').next().unwrap_or("").trim().to_owned();
    let sdk = root
        .attribute("Sdk")
        .map(|s| (sdk_name(s), (root_line, root_line)))
        .or_else(|| {
            root.children()
                .filter(|n| n.is_element() && matches!(n.tag_name().name(), "Sdk" | "Import"))
                .find_map(|n| {
                    let s = n.attribute("Name").or_else(|| n.attribute("Sdk"))?;
                    (n.tag_name().name() == "Sdk" || n.attribute("Sdk").is_some())
                        .then(|| (sdk_name(s), xml.lines(n)))
                })
        });
    let mut output_type = None;
    let mut test = false;
    for group in children(root, "PropertyGroup") {
        if output_type.is_none()
            && let Some(node) = child(group, "OutputType")
            && let Some(value) = text(node)
        {
            output_type = Some((value.to_owned(), xml.lines(node)));
        }
        if child(group, "IsTestProject")
            .and_then(text)
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        {
            test = true;
        }
    }
    let mut references = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for group in children(root, "ItemGroup") {
        for item in group.children().filter(roxmltree::Node::is_element) {
            let Some(include) = item.attribute("Include").map(str::trim) else {
                continue;
            };
            let reference = match item.tag_name().name() {
                "PackageReference" => {
                    if include.eq_ignore_ascii_case(TEST_SDK) {
                        test = true;
                    }
                    Reference::Package(include.to_owned())
                }
                "ProjectReference" => {
                    let Some(target) = join(dir_of(path), &include.replace('\\', "/")) else {
                        continue;
                    };
                    Reference::Project(target)
                }
                _ => continue,
            };
            // A multi-target project lists a package again under each framework: once is
            // enough.
            let key = match &reference {
                Reference::Package(n) => format!("p:{}", n.to_ascii_lowercase()),
                Reference::Project(p) => format!("r:{p}"),
            };
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            references.push((reference, xml.lines(item)));
        }
    }
    let fsharp = std::path::Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("fsproj"));
    Ok(Some(Proj {
        path,
        dir: dir_of(path),
        name: stem(path),
        language: if fsharp { "F#" } else { "C#" },
        root_line,
        sdk,
        output_type,
        test,
        references,
    }))
}

fn solution_project() -> Option<&'static Regex> {
    static P: OnceLock<Option<Regex>> = OnceLock::new();
    P.get_or_init(|| Regex::new(r#"^\s*Project\("[^"]*"\)\s*=\s*"[^"]*"\s*,\s*"([^"]+)""#).ok())
        .as_ref()
}

/// The project files a solution lists, with their lines: solution folders are left out.
pub(crate) fn solution_projects(text: &str) -> Vec<(String, u32)> {
    let Some(pattern) = solution_project() else {
        return Vec::new();
    };
    numbered_lines(text)
        .filter_map(|(number, line)| {
            let path = pattern.captures(line)?.get(1)?.as_str().replace('\\', "/");
            classify(&path)
                .is_some_and(|k| k == FileKind::DotNetProject)
                .then_some((path, number))
        })
        .collect()
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let mut projects: Vec<Proj<'_>> = Vec::new();
    let mut solution_dirs: Vec<&str> = Vec::new();
    for file in input.files_of(&KINDS) {
        match classify(&file.path) {
            Some(FileKind::Solution) => {
                let dir = dir_of(&file.path);
                solution_dirs.push(dir);
                let missing: Vec<(String, u32)> = solution_projects(&file.text)
                    .into_iter()
                    .filter_map(|(rel, line)| {
                        let path = join(dir, &rel)?;
                        (!input.has_path(&path)).then_some((path, line))
                    })
                    .collect();
                if !missing.is_empty() {
                    facts.notes.push(missing_note(&file.path, &missing));
                }
            }
            Some(FileKind::DotNetProject) => match read(&file.path, &file.text) {
                Ok(Some(project)) => projects.push(project),
                Ok(None) => {}
                Err(line) => {
                    facts
                        .notes
                        .push(unreadable(&file.path, line, "dotnet.project", "XML"));
                }
            },
            _ => {}
        }
    }
    let by_path: BTreeMap<&str, &Proj<'_>> = projects.iter().map(|p| (p.path, p)).collect();
    for project in &projects {
        let kind = if project.test {
            DepKind::Dev
        } else {
            DepKind::Normal
        };
        let deps = project
            .references
            .iter()
            .map(|(reference, lines)| {
                let (name, member_root, matched) = match reference {
                    Reference::Package(name) => {
                        (name.clone(), None, format!("package reference {name}"))
                    }
                    Reference::Project(path) => {
                        let target = by_path.get(path.as_str());
                        let name = target.map_or_else(|| stem(path), |t| t.name).to_owned();
                        let member = target.map(|t| t.dir).filter(|d| *d != project.dir);
                        let matched = format!("project reference {name}");
                        (name, member.map(str::to_owned), matched)
                    }
                };
                DepFact {
                    name: Arc::from(name.as_str()),
                    kind,
                    member_root: member_root.map(Arc::from),
                    evidence: evidence(
                        project.path,
                        *lines,
                        "dotnet.reference",
                        &matched,
                        Confidence::Exact,
                    ),
                }
            })
            .collect();
        let sdk_role = project.sdk.as_ref().and_then(|(sdk, lines)| {
            SDKS.iter()
                .find(|(name, _, _)| sdk.eq_ignore_ascii_case(name))
                .map(|(name, kind, label)| {
                    (
                        *kind,
                        Some(*label),
                        evidence_of(project, *lines, "Sdk", name),
                    )
                })
        });
        let output_role = project.output_type.as_ref().and_then(|(value, lines)| {
            let kind = match value.to_ascii_lowercase().as_str() {
                "exe" => ContainerKind::Cli,
                "winexe" => ContainerKind::Desktop,
                _ => return None,
            };
            Some((
                kind,
                None,
                evidence_of(project, *lines, "OutputType", value),
            ))
        });
        let mut technology: Vec<Arc<str>> = vec![Arc::from(".NET"), Arc::from(project.language)];
        if let Some((_, Some(label), _)) = &sdk_role {
            technology.push(Arc::from(*label));
        }
        if !project.test
            && let Some((kind, label, proof)) = sdk_role.or(output_role)
        {
            let mut tech: Vec<Arc<str>> = vec![Arc::from(".NET"), Arc::from(project.language)];
            tech.extend(label.map(Arc::from));
            facts.deployables.push(DeployableFact {
                root: Arc::from(project.dir),
                name: Arc::from(project.name),
                kind,
                kind_confidence: Confidence::Heuristic,
                technology: tech,
                command: None,
                ports: Vec::new(),
                evidence: proof,
            });
        }
        facts.packages.push(PackageFact {
            ecosystem: Ecosystem::DotNet,
            name: Arc::from(project.name),
            root: Arc::from(project.dir),
            manifest: Arc::from(project.path),
            workspace_root: solution_dirs.contains(&project.dir),
            deps,
            technology,
            evidence: evidence(
                project.path,
                (project.root_line, project.root_line),
                "dotnet.project",
                &format!("project \"{}\"", project.name),
                Confidence::Exact,
            ),
        });
    }
}

fn evidence_of(
    project: &Proj<'_>,
    lines: (u32, u32),
    what: &str,
    value: &str,
) -> gitaverse_arch_model::Evidence {
    evidence(
        project.path,
        lines,
        "dotnet.kind",
        &format!("{what} {value}"),
        Confidence::Exact,
    )
}

/// The note for the projects a solution lists that the tree does not hold.
fn missing_note(solution: &str, missing: &[(String, u32)]) -> Note {
    let names: Vec<&str> = missing.iter().map(|(p, _)| p.as_str()).collect();
    let text = if missing.len() == 1 {
        format!(
            "{solution} lists a project the tree does not hold: {}",
            names.join(", ")
        )
    } else {
        format!(
            "{solution} lists {} projects the tree does not hold: {}",
            missing.len(),
            names.join(", ")
        )
    };
    Note {
        kind: NoteKind::Coverage,
        text: Arc::from(text),
        about: Vec::new(),
        evidence: missing
            .iter()
            .map(|(path, line)| {
                evidence(
                    solution,
                    (*line, *line),
                    "dotnet.solution",
                    &format!("project {path}"),
                    Confidence::Exact,
                )
            })
            .collect(),
    }
}

#[cfg(test)]
#[path = "dotnet_tests.rs"]
mod tests;
