//! The Helm detector: a chart (`Chart.yaml`), the data stores among its dependencies (which the
//! chart's own service depends on), and the image, replicas and service port of its values
//! files (`values.yaml`, `values-<env>.yaml`, `values.<env>.yaml`) beside it.
//!
//! Templates are not parsed (Helm renders them from the values): one note per chart says so.

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Facts, Note, NoteKind, ServiceFact, SourceFile};

use crate::common::{Input, evidence, unreadable};
use crate::files::FileKind;
use crate::paths::{dir_of, file_name, relative_to};
use crate::yaml::{self, Node};

/// The detector's name.
pub(crate) const NAME: &str = "helm";

/// The files whose presence means a chart: `Chart.yaml` alone (a values file without a chart is
/// not Helm).
pub(crate) const PRESENCE: [FileKind; 1] = [FileKind::HelmChart];

/// The charts of well-known data stores, by the dependency's chart name.
const STORES: [&str; 12] = [
    "postgresql",
    "mysql",
    "mariadb",
    "mongodb",
    "redis",
    "memcached",
    "rabbitmq",
    "kafka",
    "nats",
    "elasticsearch",
    "opensearch",
    "minio",
];

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let values = input.files_of(&[FileKind::HelmValues]);
    for file in input.files_of(&[FileKind::HelmChart]) {
        let path: &str = &file.path;
        let root = match yaml::parse(&file.text) {
            Ok(docs) => docs.into_iter().find(|d| d.is_map()),
            Err(e) => {
                facts
                    .notes
                    .push(unreadable(path, e.line, "helm.chart", "YAML"));
                continue;
            }
        };
        let Some(root) = root else {
            continue;
        };
        let Some(name_entry) = root.entry("name") else {
            continue;
        };
        let Some(name) = name_entry.value.as_str().map(str::trim) else {
            continue;
        };
        let dir = dir_of(path);
        let chart_lines = name_entry.lines();
        let mut stores: Vec<Arc<str>> = Vec::new();
        for dependency in root
            .get("dependencies")
            .map(|d| d.items())
            .unwrap_or_default()
        {
            if let Some(fact) = store(path, dependency) {
                stores.push(Arc::clone(&fact.name));
                facts.services.push(fact);
            }
        }
        if root.get_str("type") != Some("library") {
            chart(path, name, chart_lines, &values, stores, facts);
        }
        templates_note(input, path, dir, name, chart_lines, facts);
    }
}

/// The service of a chart (its image, replicas and the port of its `service` from
/// `values.yaml`; the data stores among its dependencies, which it depends on), and one per
/// environment values file.
fn chart(
    path: &str,
    name: &str,
    lines: (u32, u32),
    values: &[&SourceFile],
    stores: Vec<Arc<str>>,
    facts: &mut Facts,
) {
    let dir = dir_of(path);
    let mut base: Option<Arc<Node>> = None;
    let mut variants: Vec<(&SourceFile, String, Arc<Node>)> = Vec::new();
    for file in values.iter().filter(|v| dir_of(&v.path) == dir) {
        let doc = match yaml::parse(&file.text) {
            Ok(docs) => docs.into_iter().find(|d| d.is_map()),
            Err(e) => {
                facts
                    .notes
                    .push(unreadable(&file.path, e.line, "helm.values", "YAML"));
                continue;
            }
        };
        let Some(doc) = doc else {
            continue;
        };
        match variant(file_name(&file.path)) {
            None => base = Some(doc),
            Some(env) => variants.push((file, env, doc)),
        }
    }
    let base_values = base.as_deref();
    facts.services.push(ServiceFact {
        definition: Arc::from("helm"),
        file: Arc::from(path),
        variant: None,
        name: Arc::from(name),
        build_context: None,
        dockerfile: None,
        image: base_values.and_then(image),
        ports: base_values.and_then(service_port).into_iter().collect(),
        depends_on: stores,
        env_names: Vec::new(),
        command: None,
        replicas: base_values.and_then(replicas),
        schedule: None,
        evidence: evidence(
            path,
            lines,
            "helm.chart",
            &format!("chart \"{name}\""),
            Confidence::Exact,
        ),
    });
    for (file, env, doc) in variants {
        let image_entry = doc.get("image").and_then(|i| i.entry("repository"));
        let (lines, matched) = match image_entry {
            Some(e) => (
                e.lines(),
                format!("{} image.repository", file_name(&file.path)),
            ),
            None => ((doc.first, doc.last), file_name(&file.path).to_owned()),
        };
        facts.services.push(ServiceFact {
            definition: Arc::from("helm"),
            file: Arc::clone(&file.path),
            variant: Some(Arc::from(env)),
            name: Arc::from(name),
            build_context: None,
            dockerfile: None,
            image: image(&doc),
            ports: Vec::new(),
            depends_on: Vec::new(),
            env_names: Vec::new(),
            command: None,
            replicas: replicas(&doc),
            schedule: None,
            evidence: evidence(
                &file.path,
                lines,
                "helm.values",
                &matched,
                Confidence::Exact,
            ),
        });
    }
}

/// `image.repository` of a values file.
fn image(values: &Node) -> Option<Arc<str>> {
    values
        .get("image")?
        .get_str("repository")
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(Arc::from)
}

/// The container port of the chart's own Service, from `service.port` of a values file (the
/// port the chart's scaffold, `helm create`, gives both its Service and its container), or from
/// a numeric `service.targetPort`. Only the numbers are read.
fn service_port(values: &Node) -> Option<u16> {
    let service = values.get("service")?;
    let number = |key: &str| service.get_str(key)?.trim().parse::<u16>().ok();
    number("targetPort").or_else(|| number("port"))
}

/// `replicaCount` of a values file.
fn replicas(values: &Node) -> Option<u32> {
    values.get_str("replicaCount")?.trim().parse().ok()
}

/// The environment of a values file: `production` for `values-production.yaml` and
/// `values.production.yaml`, none for `values.yaml`.
fn variant(file_name: &str) -> Option<String> {
    let stem = file_name.strip_suffix(".yaml")?;
    stem.strip_prefix("values-")
        .or_else(|| stem.strip_prefix("values."))
        .filter(|env| !env.is_empty())
        .map(str::to_owned)
}

/// A dependency that is a well-known data store: a service named by its alias, else its name,
/// whose image is `bitnami/<chart>` for a chart from Bitnami's repositories, else the chart's
/// name (the assembler finds the product from the image).
fn store(path: &str, dependency: &Node) -> Option<ServiceFact> {
    let chart = dependency.get_str("name")?.trim();
    if !STORES.contains(&chart) {
        return None;
    }
    let alias = dependency
        .get_str("alias")
        .map(str::trim)
        .filter(|a| !a.is_empty());
    let bitnami = dependency
        .get_str("repository")
        .is_some_and(|r| r.to_ascii_lowercase().contains("bitnami"));
    let image = if bitnami {
        format!("bitnami/{chart}")
    } else {
        chart.to_owned()
    };
    let matched = match alias {
        Some(a) => format!("dependency \"{chart}\" as \"{a}\""),
        None => format!("dependency \"{chart}\""),
    };
    Some(ServiceFact {
        definition: Arc::from("helm"),
        file: Arc::from(path),
        variant: None,
        name: Arc::from(alias.unwrap_or(chart)),
        build_context: None,
        dockerfile: None,
        image: Some(Arc::from(image)),
        ports: Vec::new(),
        depends_on: Vec::new(),
        env_names: Vec::new(),
        command: None,
        replicas: None,
        schedule: None,
        evidence: evidence(
            path,
            (dependency.first, dependency.last),
            "helm.dependency",
            &matched,
            Confidence::Exact,
        ),
    })
}

/// The note that the chart's templates are not read, when the tree holds any.
fn templates_note(
    input: &Input<'_>,
    path: &str,
    dir: &str,
    name: &str,
    lines: (u32, u32),
    facts: &mut Facts,
) {
    let folder = if dir.is_empty() {
        "templates".to_owned()
    } else {
        format!("{dir}/templates")
    };
    let count = input
        .paths
        .iter()
        .filter(|p| relative_to(p, &folder).is_some_and(|r| !r.is_empty()))
        .count();
    if count == 0 {
        return;
    }
    facts.notes.push(Note {
        kind: NoteKind::Coverage,
        text: Arc::from(format!(
            "{folder} holds {count} {} of the chart {name}, which {} not read: Helm renders {} from the values.",
            if count == 1 { "template" } else { "templates" },
            if count == 1 { "is" } else { "are" },
            if count == 1 { "it" } else { "them" },
        )),
        about: Vec::new(),
        evidence: vec![evidence(
            path,
            lines,
            "helm.templates",
            &format!("chart \"{name}\" templates"),
            Confidence::Exact,
        )],
    });
}

#[cfg(test)]
#[path = "helm_tests.rs"]
mod tests;
