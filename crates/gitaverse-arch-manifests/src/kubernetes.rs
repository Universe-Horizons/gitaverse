//! The Kubernetes detector: the workloads of manifests (`Deployment`, `StatefulSet`,
//! `DaemonSet`, `Job`, `CronJob`), the ports their Services and Ingresses route to, and the kustomize overlays that
//! build on a base.
//!
//! The files it reads are named loosely (a YAML file under `k8s/`, `deploy/`, `overlays/`, or
//! whose name holds `deployment` or `service`), so the content decides: a document is a manifest
//! when it has `apiVersion` and `kind`. A file that is not one adds nothing, and a file that does
//! not parse adds a note only when a line of it starts with `apiVersion:`. Helm templates (the
//! files under the `templates` folder of a chart) are not YAML and are skipped unread.

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Facts, Note, NoteKind, ServiceFact, SourceFile};

use crate::common::{Input, evidence, is_env_name, push_unique, unreadable};
use crate::dockerfile::port_range;
use crate::files::{FileKind, classify, kubernetes_named};
use crate::paths::{dir_of, join, relative_to};
use crate::yaml::{self, Node};

/// The detector's name.
pub(crate) const NAME: &str = "kubernetes";

/// The files of the detector (of these, the ones its rules name: [`kubernetes_named`]).
pub(crate) const KINDS: [FileKind; 2] = [FileKind::Resources, FileKind::Kustomization];

/// The kinds of workload that run containers.
const WORKLOADS: [&str; 5] = ["Deployment", "StatefulSet", "DaemonSet", "Job", "CronJob"];

/// Namespaces that name an environment.
const ENVIRONMENT_WORDS: [&str; 12] = [
    "production",
    "prod",
    "staging",
    "stage",
    "development",
    "dev",
    "test",
    "qa",
    "uat",
    "preview",
    "sandbox",
    "local",
];

/// A workload found in a manifest, before Services, Ingresses and overlays complete it.
struct Workload {
    fact: ServiceFact,
    /// The labels of its pods.
    labels: Vec<(String, String)>,
    /// The kind (`Deployment`).
    kind: String,
    /// Where its containers take more variables from (`Secret api-secrets`, `ConfigMap
    /// settings`, from `envFrom`), and the lines that say so: the names of those variables
    /// are not in the manifest, and the Secret's or `ConfigMap`'s name is not one.
    sources: Vec<(String, (u32, u32))>,
}

/// A Service: its name, variant, selector and container ports by service port.
struct Route {
    name: String,
    variant: Option<Arc<str>>,
    selector: Vec<(String, String)>,
    /// `(port, container port)`: the container port is the numeric `targetPort`, else the port.
    ports: Vec<(u16, Option<u16>)>,
}

/// An Ingress document, with its file and variant.
type IngressDoc<'a> = (&'a SourceFile, Option<Arc<str>>, Arc<Node>);

/// A kustomization of an overlay: what it builds on and what it changes.
struct Overlay<'a> {
    file: &'a str,
    dir: &'a str,
    variant: Arc<str>,
    node: Arc<Node>,
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let mut held = false;
    let mut workloads: Vec<Workload> = Vec::new();
    let mut routes: Vec<Route> = Vec::new();
    let mut ingresses: Vec<IngressDoc<'_>> = Vec::new();
    let mut overlays: Vec<Overlay<'_>> = Vec::new();
    for file in input.files_of(&KINDS) {
        let path: &str = &file.path;
        if !kubernetes_named(path) || helm_template(input, path) {
            continue;
        }
        let kustomization = classify(path) == Some(FileKind::Kustomization);
        let docs = match yaml::parse(&file.text) {
            Ok(docs) => docs,
            Err(e) => {
                if kustomization || meant_as_manifest(&file.text) {
                    held = true;
                    facts
                        .notes
                        .push(unreadable(path, e.line, "kubernetes.manifest", "YAML"));
                }
                continue;
            }
        };
        if kustomization {
            held = true;
            if let Some(node) = docs.into_iter().find(|d| d.is_map()) {
                let dir = dir_of(path);
                let namespace = node.get_str("namespace");
                if let Some(variant) = variant(path, namespace) {
                    overlays.push(Overlay {
                        file: path,
                        dir,
                        variant,
                        node,
                    });
                }
            }
            continue;
        }
        for doc in docs {
            let (Some(_), Some(kind)) = (doc.get_str("apiVersion"), doc.get_str("kind")) else {
                continue;
            };
            held = true;
            let Some(name) = doc.get("metadata").and_then(|m| m.get_str("name")) else {
                continue;
            };
            let namespace = doc.get("metadata").and_then(|m| m.get_str("namespace"));
            let variant = variant(path, namespace);
            match kind {
                _ if WORKLOADS.contains(&kind) => {
                    workloads.push(workload(path, kind, name, variant, &doc));
                }
                "Service" => routes.push(route(name, variant, &doc)),
                "Ingress" => ingresses.push((file, variant, doc)),
                _ => {}
            }
        }
    }
    for r in &routes {
        if let Some(target) = target_of(&mut workloads, &r.name, r.variant.as_ref(), &r.selector) {
            for (port, container) in &r.ports {
                push_unique(&mut target.ports, container.unwrap_or(*port));
            }
        }
    }
    for (file, variant, doc) in &ingresses {
        ingress(file, variant.as_ref(), doc, &routes, &mut workloads, facts);
    }
    facts
        .notes
        .extend(workloads.iter().filter_map(sources_note));
    let (built, patches) = overlay_services(&overlays, &workloads);
    facts.services.extend(
        workloads
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !patches.contains(i))
            .map(|(_, w)| w.fact),
    );
    facts.services.extend(built);
    if !held && !unread_named(input) {
        facts.not_found.push(Arc::from(NAME));
    }
}

/// True when a line of `text` starts with `apiVersion:`: the file was meant as a manifest.
fn meant_as_manifest(text: &str) -> bool {
    text.lines().any(|l| l.starts_with("apiVersion:"))
}

/// Whether `path` lies under the `templates` folder of a Helm chart (a folder whose parent
/// holds a `Chart.yaml`).
pub(crate) fn helm_template(input: &Input<'_>, path: &str) -> bool {
    let segments: Vec<&str> = dir_of(path).split('/').collect();
    segments.iter().enumerate().any(|(i, segment)| {
        *segment == "templates"
            && segments.get(..i).is_some_and(|parent| {
                let chart = if parent.is_empty() {
                    "Chart.yaml".to_owned()
                } else {
                    format!("{}/Chart.yaml", parent.join("/"))
                };
                input.has_path(&chart)
            })
    })
}

/// Whether the tree holds a file the detector's rules name that was not read (a budget left it
/// out): it counts as found.
fn unread_named(input: &Input<'_>) -> bool {
    input
        .paths
        .iter()
        .any(|p| kubernetes_named(p) && !input.was_read(p) && !helm_template(input, p))
}

/// The environment of a manifest: the `<name>` of an `overlays/<name>` folder, else its
/// namespace when that is a known environment word.
fn variant(path: &str, namespace: Option<&str>) -> Option<Arc<str>> {
    let segments: Vec<&str> = dir_of(path).split('/').collect();
    let overlay = segments
        .iter()
        .position(|s| *s == "overlays")
        .and_then(|i| segments.get(i + 1))
        .filter(|s| !s.is_empty());
    if let Some(name) = overlay {
        return Some(Arc::from(*name));
    }
    namespace
        .map(str::trim)
        .filter(|n| ENVIRONMENT_WORDS.contains(n))
        .map(Arc::from)
}

/// The pod template of a workload: `spec.template` (`spec.jobTemplate.spec.template` for a
/// `CronJob`).
fn pod_template<'n>(kind: &str, doc: &'n Node) -> Option<&'n Arc<Node>> {
    let spec = doc.get("spec")?;
    if kind == "CronJob" {
        spec.get("jobTemplate")?.get("spec")?.get("template")
    } else {
        spec.get("template")
    }
}

fn workload(path: &str, kind: &str, name: &str, variant: Option<Arc<str>>, doc: &Node) -> Workload {
    let template = pod_template(kind, doc);
    let containers = template
        .and_then(|t| t.get("spec"))
        .and_then(|s| s.get("containers"))
        .map(|c| c.items())
        .unwrap_or_default();
    let image = containers
        .first()
        .and_then(|c| c.get_str("image"))
        .map(|i| Arc::from(i.trim()));
    let mut ports = Vec::new();
    let mut env_names: Vec<Arc<str>> = Vec::new();
    let mut sources: Vec<(String, (u32, u32))> = Vec::new();
    for container in containers {
        for port in container
            .get("ports")
            .map(|p| p.items())
            .unwrap_or_default()
        {
            for p in port
                .get_str("containerPort")
                .map(port_range)
                .unwrap_or_default()
            {
                push_unique(&mut ports, p);
            }
        }
        for env in container.get("env").map(|e| e.items()).unwrap_or_default() {
            if let Some(n) = env
                .get_str("name")
                .map(str::trim)
                .filter(|n| is_env_name(n))
            {
                push_unique(&mut env_names, Arc::from(n));
            }
        }
        // `envFrom` names a Secret or a ConfigMap, never a variable: what it holds is not in
        // the manifest. (A `valueFrom` reference sits under a variable's own `name`, which is
        // the name kept above.)
        for from in container
            .get("envFrom")
            .map(|e| e.items())
            .unwrap_or_default()
        {
            for (reference, word) in [("configMapRef", "ConfigMap"), ("secretRef", "Secret")] {
                if let Some(n) = from
                    .get(reference)
                    .and_then(|r| r.get_str("name"))
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                {
                    let source = format!("{word} {n}");
                    if !sources.iter().any(|(s, _)| *s == source) {
                        sources.push((source, (from.first, from.last)));
                    }
                }
            }
        }
    }
    let spec = doc.get("spec");
    let replicas = spec
        .and_then(|s| s.get_str("replicas"))
        .and_then(|r| r.trim().parse::<u32>().ok());
    let schedule = (kind == "CronJob")
        .then(|| spec.and_then(|s| s.get_str("schedule")))
        .flatten()
        .map(|s| Arc::from(s.trim()));
    let labels = template
        .and_then(|t| t.get("metadata"))
        .and_then(|m| m.get("labels"))
        .map(|l| string_pairs(l))
        .unwrap_or_default();
    Workload {
        fact: ServiceFact {
            definition: Arc::from("k8s"),
            file: Arc::from(path),
            variant,
            name: Arc::from(name),
            build_context: None,
            dockerfile: None,
            image,
            ports,
            depends_on: Vec::new(),
            env_names,
            command: None,
            replicas,
            schedule,
            evidence: evidence(
                path,
                (doc.first, doc.last),
                "kubernetes.workload",
                &format!("{kind} {name}"),
                Confidence::Exact,
            ),
        },
        labels,
        kind: kind.to_owned(),
        sources,
    }
}

/// The note that `w` takes more variables from a Secret or a `ConfigMap`, whose variables are
/// not in the manifest: none when it takes none.
fn sources_note(w: &Workload) -> Option<Note> {
    let (_, first) = w.sources.first()?;
    let last = w.sources.last().map_or(*first, |(_, l)| *l);
    let names: Vec<&str> = w.sources.iter().map(|(s, _)| s.as_str()).collect();
    let list = match names.as_slice() {
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        [] => return None,
    };
    let name = &w.fact.name;
    let path = &w.fact.file;
    Some(Note {
        kind: NoteKind::Coverage,
        text: Arc::from(format!(
            "{name} also takes variables from {list}; their names are not in {path}."
        )),
        about: Vec::new(),
        evidence: vec![evidence(
            path,
            (first.0, last.1),
            "kubernetes.envFrom",
            &format!("{} {name} envFrom", w.kind),
            Confidence::Exact,
        )],
    })
}

/// The `key: value` pairs of a mapping of scalars.
fn string_pairs(node: &Node) -> Vec<(String, String)> {
    node.entries()
        .iter()
        .filter_map(|e| Some((e.key_str()?.to_owned(), e.value.as_str()?.to_owned())))
        .collect()
}

fn route(name: &str, variant: Option<Arc<str>>, doc: &Node) -> Route {
    let spec = doc.get("spec");
    let selector = spec
        .and_then(|s| s.get("selector"))
        .map(|s| string_pairs(s))
        .unwrap_or_default();
    let ports = spec
        .and_then(|s| s.get("ports"))
        .map(|p| p.items())
        .unwrap_or_default()
        .iter()
        .filter_map(|p| {
            let port = p.get_str("port")?.trim().parse::<u16>().ok()?;
            let target = match p.get_str("targetPort") {
                Some(t) => t.trim().parse::<u16>().ok(),
                None => Some(port),
            };
            Some((port, target))
        })
        .collect();
    Route {
        name: name.to_owned(),
        variant,
        selector,
        ports,
    }
}

/// The service a Service routes to: in the same variant, the one whose pod labels hold every
/// pair of the selector (the first in file order), else the one of the same name.
fn target_of<'w>(
    workloads: &'w mut [Workload],
    name: &str,
    variant: Option<&Arc<str>>,
    selector: &[(String, String)],
) -> Option<&'w mut ServiceFact> {
    let same_variant = |w: &Workload| w.fact.variant.as_ref() == variant;
    let by_labels = (!selector.is_empty())
        .then(|| {
            workloads.iter().position(|w| {
                same_variant(w) && selector.iter().all(|pair| w.labels.contains(pair))
            })
        })
        .flatten();
    let at = by_labels.or_else(|| {
        workloads
            .iter()
            .position(|w| same_variant(w) && &*w.fact.name == name)
    })?;
    workloads.get_mut(at).map(|w| &mut w.fact)
}

/// An Ingress: the ports of the Services it routes to, and a note on the host names it serves.
fn ingress(
    file: &SourceFile,
    variant: Option<&Arc<str>>,
    doc: &Node,
    routes: &[Route],
    workloads: &mut [Workload],
    facts: &mut Facts,
) {
    let path: &str = &file.path;
    let name = doc
        .get("metadata")
        .and_then(|m| m.get_str("name"))
        .unwrap_or("");
    let Some(spec) = doc.get("spec") else {
        return;
    };
    let mut backends: Vec<&Node> = Vec::new();
    for key in ["defaultBackend", "backend"] {
        if let Some(b) = spec.get(key) {
            backends.push(b);
        }
    }
    let mut hosts: Vec<String> = Vec::new();
    for rule in spec.get("rules").map(|r| r.items()).unwrap_or_default() {
        if let Some(host) = rule.get_str("host") {
            push_unique(&mut hosts, host.trim().to_owned());
        }
        let paths = rule
            .get("http")
            .and_then(|h| h.get("paths"))
            .map(|p| p.items())
            .unwrap_or_default();
        backends.extend(paths.iter().filter_map(|p| p.get("backend")).map(|b| &**b));
    }
    for tls in spec.get("tls").map(|t| t.items()).unwrap_or_default() {
        for host in tls.get("hosts").map(|h| h.items()).unwrap_or_default() {
            if let Some(h) = host.as_str() {
                push_unique(&mut hosts, h.trim().to_owned());
            }
        }
    }
    for backend in backends {
        // networking.k8s.io/v1: `service: { name, port: { number } }`; v1beta1: `serviceName`,
        // `servicePort`.
        let (service, port) = match backend.get("service") {
            Some(s) => (
                s.get_str("name"),
                s.get("port").and_then(|p| p.get_str("number")),
            ),
            None => (
                backend.get_str("serviceName"),
                backend.get_str("servicePort"),
            ),
        };
        let (Some(service), Some(port)) =
            (service, port.and_then(|p| p.trim().parse::<u16>().ok()))
        else {
            continue;
        };
        let route = routes
            .iter()
            .find(|r| r.name == service && r.variant.as_ref() == variant);
        let container = route
            .and_then(|r| r.ports.iter().find(|(p, _)| *p == port))
            .map_or(Some(port), |(_, c)| *c);
        let selector = route.map(|r| r.selector.as_slice()).unwrap_or_default();
        if let (Some(target), Some(container)) =
            (target_of(workloads, service, variant, selector), container)
        {
            push_unique(&mut target.ports, container);
        }
    }
    hosts.retain(|h| !h.is_empty());
    if hosts.is_empty() {
        return;
    }
    let lines = spec
        .get("rules")
        .or_else(|| spec.get("tls"))
        .map_or((doc.first, doc.last), |r| (r.first, r.last));
    facts.notes.push(Note {
        kind: NoteKind::Coverage,
        text: Arc::from(format!(
            "The ingress {name} in {path} serves the host names {}.",
            hosts.join(", ")
        )),
        about: Vec::new(),
        evidence: vec![evidence(
            path,
            lines,
            "kubernetes.ingress",
            &format!("Ingress {name} hosts"),
            Confidence::Exact,
        )],
    });
}

/// The services each overlay's kustomization builds from its base: one per base workload in
/// the overlay's variant, with the images and replicas the overlay sets; and the workloads that
/// are patches. A workload document of the overlay's own folder with the name and kind of a base
/// workload is a patch: it sets that service's replicas and image and makes no service of its
/// own.
fn overlay_services(
    overlays: &[Overlay<'_>],
    workloads: &[Workload],
) -> (Vec<ServiceFact>, Vec<usize>) {
    let mut out = Vec::new();
    let mut patches: Vec<usize> = Vec::new();
    for overlay in overlays {
        let resources = ["resources", "bases"]
            .iter()
            .filter_map(|k| overlay.node.get(k))
            .flat_map(|r| r.items().iter());
        for item in resources {
            let Some(base) = item.as_str().and_then(|r| join(overlay.dir, r)) else {
                continue;
            };
            for w in workloads.iter().filter(|w| {
                w.fact.variant.is_none()
                    && (*w.fact.file == *base || relative_to(&w.fact.file, &base).is_some())
            }) {
                let mut fact = w.fact.clone();
                fact.variant = Some(Arc::clone(&overlay.variant));
                fact.file = Arc::from(overlay.file);
                let patch = workloads.iter().position(|p| {
                    p.fact.variant.as_ref() == Some(&overlay.variant)
                        && p.fact.name == w.fact.name
                        && p.kind == w.kind
                        && dir_of(&p.fact.file) == overlay.dir
                });
                if let Some((i, p)) = patch.and_then(|i| workloads.get(i).map(|p| (i, p))) {
                    push_unique(&mut patches, i);
                    if p.fact.replicas.is_some() {
                        fact.replicas = p.fact.replicas;
                    }
                    if p.fact.image.is_some() {
                        fact.image.clone_from(&p.fact.image);
                    }
                }
                if let Some(count) = replicas(&overlay.node, &w.fact.name) {
                    fact.replicas = Some(count);
                }
                fact.image = fact.image.map(|i| new_image(&overlay.node, &i));
                fact.evidence = evidence(
                    overlay.file,
                    (item.first, item.last),
                    "kubernetes.kustomization",
                    &format!(
                        "overlay {} builds on {}: {} {}",
                        overlay.variant,
                        item.as_str().unwrap_or("").trim(),
                        w.kind,
                        w.fact.name
                    ),
                    Confidence::Exact,
                );
                out.push(fact);
            }
        }
    }
    (out, patches)
}

/// The `replicas` a kustomization sets for `name`.
fn replicas(kustomization: &Node, name: &str) -> Option<u32> {
    kustomization
        .get("replicas")?
        .items()
        .iter()
        .find(|r| r.get_str("name") == Some(name))?
        .get_str("count")?
        .trim()
        .parse()
        .ok()
}

/// `image` after the kustomization's `images` entry for it: `newName` and `newTag` replace its
/// repository and tag.
fn new_image(kustomization: &Node, image: &str) -> Arc<str> {
    let (repository, tag) = split_image(image);
    let entry = kustomization
        .get("images")
        .map(|i| i.items())
        .unwrap_or_default()
        .iter()
        .find(|e| e.get_str("name").map(str::trim) == Some(repository));
    let Some(entry) = entry else {
        return Arc::from(image);
    };
    let repository = entry.get_str("newName").map_or(repository, str::trim);
    match entry.get_str("newTag").map(str::trim).or(tag) {
        Some(tag) => Arc::from(format!("{repository}:{tag}")),
        None => Arc::from(repository),
    }
}

/// An image's repository and tag (`ghcr.io/shop/api:1.2` gives `ghcr.io/shop/api` and `1.2`).
fn split_image(image: &str) -> (&str, Option<&str>) {
    let no_digest = image.split('@').next().unwrap_or(image);
    let slash = no_digest.rfind('/').map_or(0, |i| i + 1);
    match no_digest
        .get(slash..)
        .and_then(|last| last.rfind(':'))
        .map(|i| slash + i)
    {
        Some(colon) => (
            no_digest.get(..colon).unwrap_or(no_digest),
            no_digest.get(colon + 1..),
        ),
        None => (no_digest, None),
    }
}

#[cfg(test)]
#[path = "kubernetes_tests.rs"]
mod tests;
