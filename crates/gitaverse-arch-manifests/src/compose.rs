//! The compose detector: the services of `docker-compose*.yml` and `compose*.yaml` files.

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Facts, ServiceFact};

use crate::common::{Input, clean_command, evidence, push_unique, unreadable};
use crate::dockerfile::port_range;
use crate::files::FileKind;
use crate::paths::{dir_of, file_name, join};
use crate::yaml::{self, Node};

/// The detector's name.
pub(crate) const NAME: &str = "compose";

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    for file in input.files_of(&[FileKind::Compose]) {
        let docs = match yaml::parse(&file.text) {
            Ok(docs) => docs,
            Err(e) => {
                facts
                    .notes
                    .push(unreadable(&file.path, e.line, "compose.file", "YAML"));
                continue;
            }
        };
        let Some(services) = docs.first().and_then(|d| d.get("services")) else {
            continue;
        };
        let dir = dir_of(&file.path);
        let variant = variant(file_name(&file.path)).map(Arc::from);
        for entry in services.entries() {
            let Some(name) = entry.key_str() else {
                continue;
            };
            facts.services.push(service(
                &file.path,
                dir,
                variant.clone(),
                name,
                &entry.value,
                entry.lines(),
            ));
        }
    }
}

fn service(
    path: &str,
    dir: &str,
    variant: Option<Arc<str>>,
    name: &str,
    node: &Node,
    lines: (u32, u32),
) -> ServiceFact {
    let (build_context, dockerfile) = match node.get("build") {
        Some(build) if build.is_map() => {
            let context = join(dir, build.get_str("context").unwrap_or("."));
            let dockerfile = context
                .as_deref()
                .zip(build.get_str("dockerfile"))
                .and_then(|(c, f)| join(c, f));
            (context, dockerfile)
        }
        Some(build) => (build.as_str().and_then(|c| join(dir, c)), None),
        None => (None, None),
    };
    let mut ports = Vec::new();
    for item in node.get("ports").map(|p| p.items()).unwrap_or_default() {
        for port in container_ports(item) {
            push_unique(&mut ports, port);
        }
    }
    let depends_on: Vec<Arc<str>> = match node.get("depends_on") {
        Some(d) if d.is_map() => d
            .entries()
            .iter()
            .filter_map(|e| e.key_str())
            .map(Arc::from)
            .collect(),
        Some(d) => d
            .items()
            .iter()
            .filter_map(|i| i.as_str())
            .map(Arc::from)
            .collect(),
        None => Vec::new(),
    };
    let mut env_names: Vec<Arc<str>> = Vec::new();
    match node.get("environment") {
        Some(env) if env.is_map() => {
            for key in env.entries().iter().filter_map(|e| e.key_str()) {
                push_unique(&mut env_names, Arc::from(key.trim()));
            }
        }
        Some(env) => {
            for item in env.items().iter().filter_map(|i| i.as_str()) {
                let key = item.split_once('=').map_or(item, |(k, _)| k).trim();
                if !key.is_empty() {
                    push_unique(&mut env_names, Arc::from(key));
                }
            }
        }
        None => {}
    }
    let command = node.get("command").and_then(|c| {
        if c.is_seq() {
            let words: Vec<&str> = c.items().iter().filter_map(|w| w.as_str()).collect();
            clean_command(&words.join(" "))
        } else {
            c.as_str().and_then(clean_command)
        }
    });
    let replicas = node
        .get("deploy")
        .and_then(|d| d.get_str("replicas"))
        .and_then(|r| r.trim().parse::<u32>().ok());
    ServiceFact {
        definition: Arc::from("compose"),
        file: Arc::from(path),
        variant,
        name: Arc::from(name),
        build_context: build_context.map(Arc::from),
        dockerfile: dockerfile.map(Arc::from),
        image: node.get_str("image").map(Arc::from),
        ports,
        depends_on,
        env_names,
        command,
        replicas,
        schedule: None,
        evidence: evidence(
            path,
            lines,
            "compose.service",
            &format!("services.{name}"),
            Confidence::Exact,
        ),
    }
}

/// The container ports of a `ports` entry: `"3000"`, `"8080:80"`, `"127.0.0.1:5432:5432/tcp"`,
/// `"9000-9001:9000-9001"`, or the long syntax `{ target: 80, published: 8080 }`.
pub(crate) fn container_ports(item: &Node) -> Vec<u16> {
    if item.is_map() {
        return item.get_str("target").map(port_range).unwrap_or_default();
    }
    let Some(text) = item.as_str() else {
        return Vec::new();
    };
    let without_protocol = text.split('/').next().unwrap_or("");
    let container = without_protocol.rsplit(':').next().unwrap_or("");
    port_range(container)
}

/// The environment a compose file describes, from its name: none for the base file
/// (`docker-compose.yml`, `compose.yaml`), `local` for override, dev, development and local,
/// `production` for prod and production, `staging` for staging and stage, `test` for test and
/// ci, otherwise the word itself.
pub(crate) fn variant(file_name: &str) -> Option<String> {
    let stem = file_name
        .strip_suffix(".yml")
        .or_else(|| file_name.strip_suffix(".yaml"))?;
    let rest = stem
        .strip_prefix("docker-compose")
        .or_else(|| stem.strip_prefix("compose"))?;
    let word = rest
        .trim_start_matches(['.', '-', '_'])
        .to_ascii_lowercase();
    let variant = match word.as_str() {
        "" => return None,
        "override" | "dev" | "development" | "local" => "local",
        "prod" | "production" => "production",
        "staging" | "stage" => "staging",
        "test" | "ci" => "test",
        other => other,
    };
    Some(variant.to_owned())
}

#[cfg(test)]
#[path = "compose_tests.rs"]
mod tests;
