//! The Maven reader of the JVM detector: a `pom.xml` as a [`Project`].

use std::collections::BTreeMap;

use gitaverse_arch_model::{Confidence, DepKind, Ecosystem};
use roxmltree::Node;

use crate::jvm::{Coord, JvmDep, Mark, Project};
use crate::paths::dir_of;
use crate::xml_doc::{self, child, child_text, children, text};

/// The group of a plugin that names none.
const DEFAULT_PLUGIN_GROUP: &str = "org.apache.maven.plugins";

/// The properties that name a main class.
const MAIN_CLASS_PROPERTIES: [&str; 3] = ["start-class", "exec.mainClass", "mainClass"];

/// `value` with the `${...}` references it can resolve replaced: the project's and its parent's
/// coordinates, and the POM's own properties. A reference it cannot resolve stays as written.
fn expand(value: &str, props: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        out.push_str(rest.get(..start).unwrap_or(""));
        let after = rest.get(start + 2..).unwrap_or("");
        let Some(end) = after.find('}') else {
            out.push_str(rest.get(start..).unwrap_or(""));
            return out;
        };
        let key = after.get(..end).unwrap_or("");
        if let Some(v) = props.get(key) {
            out.push_str(v);
        } else {
            out.push_str("${");
            out.push_str(key);
            out.push('}');
        }
        rest = after.get(end + 1..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// Reads a `pom.xml`: `Ok(None)` when its root is not a `<project>` with an `artifactId`, `Err`
/// with the line of the error when it is not XML.
pub(crate) fn read<'a>(path: &'a str, source: &str) -> Result<Option<Project<'a>>, u32> {
    let xml = xml_doc::parse(source).map_err(|e| e.line)?;
    let root = xml.doc.root_element();
    if root.tag_name().name() != "project" {
        return Ok(None);
    }
    let Some(artifact_node) = child(root, "artifactId") else {
        return Ok(None);
    };
    let parent = child(root, "parent");
    let mut props: BTreeMap<String, String> = BTreeMap::new();
    if let Some(properties) = child(root, "properties") {
        for p in properties.children().filter(Node::is_element) {
            if let Some(value) = text(p) {
                props.insert(p.tag_name().name().to_owned(), value.to_owned());
            }
        }
    }
    let parent_group = parent.and_then(|p| child_text(p, "groupId"));
    let group = child_text(root, "groupId").or(parent_group);
    let artifact = text(artifact_node).unwrap_or("").to_owned();
    for (key, value) in [
        ("project.groupId", group),
        ("pom.groupId", group),
        ("groupId", group),
        ("project.parent.groupId", parent_group),
        ("project.artifactId", Some(artifact.as_str())),
    ] {
        if let Some(v) = value {
            props.insert(key.to_owned(), v.to_owned());
        }
    }
    let group = group.map(|g| expand(g, &props));
    let artifact = expand(&artifact, &props);
    if artifact.is_empty() {
        return Ok(None);
    }
    let key = group.as_ref().map(|g| format!("{g}:{artifact}"));

    let mut deps = Vec::new();
    for dep in child(root, "dependencies")
        .into_iter()
        .flat_map(|d| children(d, "dependency"))
    {
        let (Some(g), Some(a)) = (child_text(dep, "groupId"), child_text(dep, "artifactId")) else {
            continue;
        };
        let coords = format!("{}:{}", expand(g, &props), expand(a, &props));
        let scope = child_text(dep, "scope");
        let kind = if scope == Some("test") {
            DepKind::Dev
        } else {
            DepKind::Normal
        };
        let matched = match scope {
            Some(scope) if scope != "compile" => format!("dependency {coords} ({scope})"),
            _ => format!("dependency {coords}"),
        };
        deps.push(JvmDep {
            coord: Coord::Artifact(coords),
            kind,
            path,
            lines: xml.lines(dep),
            matched,
        });
    }

    let build = child(root, "build");
    let plugins: Vec<Mark<'a>> = build
        .and_then(|b| child(b, "plugins"))
        .into_iter()
        .flat_map(|p| children(p, "plugin"))
        .filter_map(|plugin| {
            let a = child_text(plugin, "artifactId")?;
            let g = child_text(plugin, "groupId").unwrap_or(DEFAULT_PLUGIN_GROUP);
            Some(Mark {
                id: plugin_id(g, a),
                path,
                lines: xml.lines(plugin),
            })
        })
        .collect();
    let main_class = build
        .into_iter()
        .flat_map(|b| b.descendants())
        .find(|n| n.is_element() && n.tag_name().name() == "mainClass" && text(*n).is_some())
        .or_else(|| {
            child(root, "properties").and_then(|p| {
                p.children().find(|n| {
                    n.is_element()
                        && MAIN_CLASS_PROPERTIES.contains(&n.tag_name().name())
                        && text(*n).is_some()
                })
            })
        })
        .map(|n| Mark {
            id: "mainClass".to_owned(),
            path,
            lines: xml.lines(n),
        });
    let modules: Vec<&str> = child(root, "modules")
        .into_iter()
        .flat_map(|m| children(m, "module"))
        .filter_map(text)
        .collect();
    let shown = key.clone().unwrap_or_else(|| artifact.clone());
    Ok(Some(Project {
        ecosystem: Ecosystem::Maven,
        path,
        dir: dir_of(path),
        name_at: (
            path,
            xml.lines(artifact_node),
            format!("project \"{shown}\""),
            Confidence::Exact,
        ),
        name: artifact,
        workspace_root: !modules.is_empty(),
        key,
        deps,
        plugins,
        main_class,
        aggregator: child_text(root, "packaging") == Some("pom"),
    }))
}

/// The id the JVM detector gives a Maven plugin: the Gradle id of the same plugin when it has
/// one it looks for (Kotlin, Spring Boot), else `groupId:artifactId`.
fn plugin_id(group: &str, artifact: &str) -> String {
    match (group, artifact) {
        ("org.jetbrains.kotlin", "kotlin-maven-plugin") => "org.jetbrains.kotlin.jvm".to_owned(),
        ("org.springframework.boot", "spring-boot-maven-plugin") => {
            "org.springframework.boot".to_owned()
        }
        _ => format!("{group}:{artifact}"),
    }
}
