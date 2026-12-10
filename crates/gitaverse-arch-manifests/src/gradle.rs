//! The Gradle reader of the JVM detector: tolerant scans of settings and build scripts, in Groovy
//! and in Kotlin. A script is a program, so what is read is what is written plainly: `include`,
//! `rootProject.name`, the `plugins { }` block and `apply plugin`, the configurations of the
//! `dependencies { }` block with coordinates in a string or a map, `project(...)`, and a main
//! class.

use std::sync::OnceLock;

use gitaverse_arch_model::{Confidence, DepKind, Ecosystem};
use regex::Regex;

use crate::jvm::{Coord, JvmDep, Mark, Project};
use crate::lines::LineIndex;
use crate::paths::{dir_of, file_name, join};
use crate::scan::quoted_strings;

/// Blocks whose content configures other projects, or pins versions without depending on them.
const OTHER_BLOCKS: [&str; 5] = [
    "subprojects",
    "allprojects",
    "configure",
    "constraints",
    "dependencyManagement",
];

/// A settings script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings<'a> {
    /// Its path.
    pub(crate) path: &'a str,
    /// Its directory: the root of the build.
    pub(crate) dir: &'a str,
    /// `rootProject.name` and its line.
    pub(crate) root_name: Option<(String, u32)>,
    /// The included projects: project path (`:services:api`), directory and line.
    pub(crate) includes: Vec<(String, String, u32)>,
}

impl Settings<'_> {
    /// The directory of a project path: the one `projectDir` sets, else the path's segments
    /// under the root of the build.
    fn dir_of_project(&self, project: &str) -> Option<String> {
        if let Some((_, dir, _)) = self
            .includes
            .iter()
            .find(|(p, _, _)| normal_project_path(p) == normal_project_path(project))
        {
            return Some(dir.clone());
        }
        join(self.dir, &normal_project_path(project).replace(':', "/"))
    }
}

/// `:a:b` without its leading colon.
fn normal_project_path(path: &str) -> String {
    path.trim().trim_start_matches(':').to_owned()
}

/// The text with its comments replaced by spaces (newlines kept), so that offsets and lines stay
/// those of the file. Strings, triple-quoted ones too, are kept.
pub(crate) fn mask_comments(text: &str) -> String {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Code,
        Line,
        Block,
        Str(char),
        Triple,
    }
    let mut out = String::with_capacity(text.len());
    let mut state = State::Code;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().map(|(_, n)| *n);
        match state {
            State::Code => match (c, next) {
                ('/', Some('/')) => {
                    state = State::Line;
                    out.push(' ');
                }
                ('/', Some('*')) => {
                    state = State::Block;
                    out.push(' ');
                }
                ('"', _) if text.get(i..i + 3) == Some("\"\"\"") => {
                    state = State::Triple;
                    out.push_str("\"\"\"");
                    chars.next();
                    chars.next();
                }
                ('"' | '\'', _) => {
                    state = State::Str(c);
                    out.push(c);
                }
                _ => out.push(c),
            },
            State::Line => {
                if c == '\n' {
                    state = State::Code;
                    out.push('\n');
                } else {
                    out.push(' ');
                }
            }
            State::Block => {
                if c == '*' && next == Some('/') {
                    state = State::Code;
                    out.push_str("  ");
                    chars.next();
                } else if c == '\n' {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
            }
            State::Str(quote) => {
                out.push(c);
                if c == '\\' {
                    if let Some((_, escaped)) = chars.next() {
                        out.push(escaped);
                    }
                } else if c == quote || c == '\n' {
                    state = State::Code;
                }
            }
            State::Triple => {
                if c == '"' && text.get(i..i + 3) == Some("\"\"\"") {
                    state = State::Code;
                    out.push_str("\"\"\"");
                    chars.next();
                    chars.next();
                } else {
                    out.push(c);
                }
            }
        }
    }
    out
}

/// The lines of a masked script, each with the names of the blocks open at its start.
fn lines_in_blocks(masked: &str) -> Vec<(u32, Vec<String>, &str)> {
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    for (i, line) in masked.split('\n').enumerate() {
        let number = u32::try_from(i + 1).unwrap_or(u32::MAX);
        out.push((number, stack.clone(), line));
        let mut quote: Option<char> = None;
        for (at, c) in line.char_indices() {
            match quote {
                Some(q) if c == q => quote = None,
                None if c == '"' || c == '\'' => quote = Some(c),
                None if c == '{' => {
                    let before = line.get(..at).unwrap_or("").trim();
                    let name: String = before
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    stack.push(name);
                }
                None if c == '}' => {
                    stack.pop();
                }
                Some(_) | None => {}
            }
        }
    }
    out
}

struct Patterns {
    root_name: Regex,
    include: Regex,
    project_dir: Regex,
    head: Regex,
    project: Regex,
    map: Regex,
    plugin_id: Regex,
    plugin_kotlin: Regex,
    plugin_bare: Regex,
    apply: Regex,
    main_class: Regex,
    apply_false: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            root_name: Regex::new(r#"rootProject\.name\s*=\s*["']([^"'\n]+)["']"#).ok()?,
            include: Regex::new(r"(?m)^[ \t]*include\b\s*(\()?").ok()?,
            project_dir: Regex::new(
                r#"project\(\s*["']([^"'\n]+)["']\s*\)\.projectDir\s*=\s*(?:file|new\s+File)\(\s*["']([^"'\n]+)["']"#,
            )
            .ok()?,
            head: Regex::new(r"^\s*([A-Za-z_][A-Za-z0-9_]*)\b\s*\(?\s*(.*)$").ok()?,
            project: Regex::new(r#"\bproject\s*\(\s*(?:path\s*[:=]\s*)?["']([^"'\n]+)["']"#)
                .ok()?,
            map: Regex::new(
                r#"\bgroup\s*[:=]\s*["']([^"'\n]+)["']\s*,\s*name\s*[:=]\s*["']([^"'\n]+)["']"#,
            )
            .ok()?,
            plugin_id: Regex::new(r#"^\s*id\s*\(?\s*["']([^"'\n]+)["']"#).ok()?,
            plugin_kotlin: Regex::new(r#"^\s*kotlin\s*\(\s*["']([^"'\n]+)["']\s*\)"#).ok()?,
            plugin_bare: Regex::new(r"^\s*`?([A-Za-z][A-Za-z0-9.-]*)`?\s*$").ok()?,
            apply: Regex::new(r#"\bapply\s*\(?\s*plugin\s*[:=]\s*["']([^"'\n]+)["']"#).ok()?,
            main_class: Regex::new(r"\bmainClass(?:Name)?\b\s*(?:=|\.set\s*\()").ok()?,
            apply_false: Regex::new(r"\bapply\s*\(?\s*false\b").ok()?,
        })
    })
    .as_ref()
}

/// Reads a settings script: `rootProject.name`, the projects of each `include` (in parentheses
/// or over lines that end with a comma) and the `projectDir` each is given.
pub(crate) fn settings<'a>(path: &'a str, text: &str) -> Settings<'a> {
    let dir = dir_of(path);
    let mut out = Settings {
        path,
        dir,
        root_name: None,
        includes: Vec::new(),
    };
    let Some(p) = patterns() else {
        return out;
    };
    let masked = mask_comments(text);
    let index = LineIndex::new(&masked);
    if let Some(c) = p.root_name.captures(&masked)
        && let Some(name) = c.get(1)
    {
        out.root_name = Some((name.as_str().to_owned(), index.line_of(name.start())));
    }
    let mut moved: Vec<(String, String)> = Vec::new();
    for c in p.project_dir.captures_iter(&masked) {
        if let (Some(project), Some(rel)) = (c.get(1), c.get(2))
            && let Some(d) = join(dir, rel.as_str())
        {
            moved.push((normal_project_path(project.as_str()), d));
        }
    }
    for c in p.include.captures_iter(&masked) {
        let Some(whole) = c.get(0) else {
            continue;
        };
        let start = whole.end();
        let rest = masked.get(start..).unwrap_or("");
        let end = if c.get(1).is_some() {
            rest.find(')').unwrap_or(rest.len())
        } else {
            // To the end of the line, and on while a line ends with a comma.
            let mut end = 0;
            for line in rest.split_inclusive('\n') {
                end += line.len();
                if !line.trim_end().ends_with(',') {
                    break;
                }
            }
            end
        };
        for (at, project) in quoted_strings(rest.get(..end).unwrap_or("")) {
            let key = normal_project_path(project);
            if key.is_empty() {
                continue;
            }
            let project_dir = moved
                .iter()
                .find(|(p, _)| *p == key)
                .map(|(_, d)| d.clone())
                .or_else(|| join(dir, &key.replace(':', "/")));
            if let Some(project_dir) = project_dir {
                out.includes
                    .push((project.to_owned(), project_dir, index.line_of(start + at)));
            }
        }
    }
    out
}

/// The kind of a dependency configuration, `None` for a name that is not one.
pub(crate) fn configuration_kind(name: &str) -> Option<DepKind> {
    const NORMAL: [&str; 7] = [
        "implementation",
        "api",
        "compileOnly",
        "runtimeOnly",
        "compileOnlyApi",
        "compile",
        "runtime",
    ];
    const NORMAL_SUFFIXES: [&str; 4] = ["Implementation", "Api", "CompileOnly", "RuntimeOnly"];
    if name.starts_with("test") || name.starts_with("androidTest") || name == "developmentOnly" {
        Some(DepKind::Dev)
    } else if name == "annotationProcessor"
        || name == "classpath"
        || name.starts_with("kapt")
        || name.starts_with("ksp")
        || name.ends_with("AnnotationProcessor")
    {
        Some(DepKind::Build)
    } else if NORMAL.contains(&name) || NORMAL_SUFFIXES.iter().any(|s| name.ends_with(s)) {
        Some(DepKind::Normal)
    } else {
        None
    }
}

/// The dependency a line of a `dependencies { }` block declares: a project of the build or
/// `groupId:artifactId` from a string or a map. `None` for anything else: a platform, a file, a
/// version-catalogue alias.
pub(crate) fn dependency_of_line(line: &str) -> Option<(String, DepKind, DepTarget)> {
    let p = patterns()?;
    let head = p.head.captures(line)?;
    let config = head.get(1)?.as_str();
    let kind = configuration_kind(config)?;
    let rest = head.get(2)?.as_str();
    if rest.starts_with("platform") || rest.starts_with("enforcedPlatform") {
        return None;
    }
    if let Some(project) = p.project.captures(rest).and_then(|c| c.get(1)) {
        return Some((
            config.to_owned(),
            kind,
            DepTarget::Project(project.as_str().to_owned()),
        ));
    }
    if let Some(c) = p.map.captures(rest)
        && let (Some(g), Some(a)) = (c.get(1), c.get(2))
    {
        return Some((
            config.to_owned(),
            kind,
            DepTarget::Artifact(format!("{}:{}", g.as_str(), a.as_str())),
        ));
    }
    let (_, first) = quoted_strings(rest).into_iter().next()?;
    let mut parts = first.split(':');
    let (g, a) = (parts.next()?.trim(), parts.next()?.trim());
    let valid = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    };
    (valid(g) && valid(a)).then(|| {
        (
            config.to_owned(),
            kind,
            DepTarget::Artifact(format!("{g}:{a}")),
        )
    })
}

/// What a Gradle dependency line names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DepTarget {
    /// A project path (`:core`).
    Project(String),
    /// `groupId:artifactId`.
    Artifact(String),
}

/// Reads a build script as a project of the build that `settings` describes.
pub(crate) fn build<'a>(
    path: &'a str,
    text: &str,
    settings: Option<&Settings<'a>>,
) -> Option<Project<'a>> {
    let p = patterns()?;
    let dir = dir_of(path);
    let masked = mask_comments(text);
    let lines = lines_in_blocks(&masked);
    let mut deps = Vec::new();
    let mut plugins = Vec::new();
    let mut main_class = None;
    for (number, stack, line) in &lines {
        let elsewhere = stack.iter().any(|b| OTHER_BLOCKS.contains(&b.as_str()));
        if elsewhere {
            continue;
        }
        let at = (*number, *number);
        let innermost = stack.last().map(String::as_str);
        if innermost == Some("dependencies")
            && let Some((config, kind, target)) = dependency_of_line(line)
        {
            let (coord, written) = match target {
                DepTarget::Artifact(coords) => (Coord::Artifact(coords.clone()), coords),
                DepTarget::Project(project) => {
                    let member_dir = match settings {
                        Some(s) => s.dir_of_project(&project),
                        None => join("", &normal_project_path(&project).replace(':', "/")),
                    };
                    let Some(member_dir) = member_dir else {
                        continue;
                    };
                    let name = normal_project_path(&project)
                        .rsplit(':')
                        .next()
                        .unwrap_or("")
                        .to_owned();
                    (
                        Coord::Member {
                            dir: member_dir,
                            name,
                        },
                        format!("project {project}"),
                    )
                }
            };
            deps.push(JvmDep {
                coord,
                kind,
                path,
                lines: at,
                matched: format!("{config} {written}"),
            });
        }
        // A plugin declared with `apply false` is only put on the classpath of the build.
        if innermost == Some("plugins") && !p.apply_false.is_match(line) {
            let id = p
                .plugin_id
                .captures(line)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_owned())
                .or_else(|| {
                    p.plugin_kotlin
                        .captures(line)
                        .and_then(|c| c.get(1))
                        .map(|m| format!("org.jetbrains.kotlin.{}", m.as_str()))
                })
                .or_else(|| {
                    p.plugin_bare
                        .captures(line)
                        .and_then(|c| c.get(1))
                        .map(|m| m.as_str().to_owned())
                });
            if let Some(id) = id {
                plugins.push(Mark {
                    id,
                    path,
                    lines: at,
                });
            }
        }
        for c in p.apply.captures_iter(line) {
            if let Some(id) = c.get(1) {
                plugins.push(Mark {
                    id: id.as_str().to_owned(),
                    path,
                    lines: at,
                });
            }
        }
        if main_class.is_none() && p.main_class.is_match(line) {
            main_class = Some(Mark {
                id: "mainClass".to_owned(),
                path,
                lines: at,
            });
        }
    }

    let first_code = lines
        .iter()
        .find(|(_, _, l)| !l.trim().is_empty())
        .map(|(n, _, _)| *n);
    let name_at = name_of(path, dir, settings, first_code)?;
    let workspace_root = settings.is_some_and(|s| s.dir == dir && !s.includes.is_empty());
    Some(Project {
        ecosystem: Ecosystem::Gradle,
        path,
        dir,
        name: name_at.0,
        name_at: name_at.1,
        workspace_root,
        key: None,
        deps,
        plugins,
        main_class,
        aggregator: false,
    })
}

/// A project's name and where it is proven: `rootProject.name` or the `include` of the
/// settings, else its folder's name as Gradle gives it (`app` at the root, a guess), cited on
/// the first line of the script that holds something; `None` for an empty script that the
/// settings do not name.
#[expect(
    clippy::type_complexity,
    reason = "the name and the parts of Project::name_at, built in one place"
)]
fn name_of<'a>(
    path: &'a str,
    dir: &'a str,
    settings: Option<&Settings<'a>>,
    first_code: Option<u32>,
) -> Option<(String, (&'a str, (u32, u32), String, Confidence))> {
    if let Some(s) = settings {
        if s.dir == dir
            && let Some((name, line)) = &s.root_name
        {
            return Some((
                name.clone(),
                (
                    s.path,
                    (*line, *line),
                    format!("rootProject.name \"{name}\""),
                    Confidence::Exact,
                ),
            ));
        }
        if let Some((project, _, line)) = s.includes.iter().find(|(_, d, _)| d == dir) {
            let name = normal_project_path(project)
                .rsplit(':')
                .next()
                .unwrap_or("")
                .to_owned();
            return Some((
                name,
                (
                    s.path,
                    (*line, *line),
                    format!("include \"{project}\""),
                    Confidence::Exact,
                ),
            ));
        }
    }
    let line = first_code?;
    let (name, confidence) = match file_name(dir) {
        "" => ("app", Confidence::Guess),
        folder => (folder, Confidence::Heuristic),
    };
    Some((
        name.to_owned(),
        (
            path,
            (line, line),
            format!("project \"{name}\" (named after its folder)"),
            confidence,
        ),
    ))
}

#[cfg(test)]
#[path = "gradle_tests.rs"]
mod tests;
