//! Rule 1, containers (deployables, then the deployment files that describe them); rule 2,
//! components and their layers; the compose `depends_on` links; the "Where this runs" note.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use gitaverse_arch_code::product_of_image;
use gitaverse_arch_model::{
    Component, ComponentKind, Confidence, Container, ContainerKind, DepKind, Deployment, ElementId,
    Evidence, ExternalCategory, Facts, ImageFact, NoteKind, PackageFact, ProcessFact, RelationKind,
    ServiceFact,
};
use gitaverse_change_map::LayerMap;

use super::{Builder, NOTE_WHERE_IT_RUNS, dir_of, last_segment, note, package_name, unscoped};
use crate::DiscoverOptions;

/// The platform of what a base compose file runs.
const COMPOSE_PLATFORM: &str = "Docker Compose";

/// The deployment definition of compose files.
const COMPOSE: &str = "compose";

/// The deployment definition of Helm charts. The kind of a chart's own workload is approximate
/// (its templates, which say what it runs, are not read), and so is a link from it to a data
/// store among the chart's dependencies.
const HELM: &str = "helm";

/// The platform of a deployment that a variant of another definition states (a kustomize
/// overlay, a Helm values file): `None` for compose, whose variants name no platform.
fn variant_platform(definition: &str) -> Option<&'static str> {
    match definition {
        "k8s" => Some("Kubernetes"),
        "helm" => Some("Helm"),
        _ => None,
    }
}

/// The kind of a container that a workload of an orchestrator or a template is, when nothing
/// else gives one: a `CloudFormation` function is a function; a Kubernetes workload with a
/// schedule, or a `Job`, is a job, one that serves ports an API, and any other a worker; a Helm
/// chart whose values give its service a port is an API, and any other `Other` (its templates
/// are not read, so both are approximate: see [`HELM`]); a workload of any other definition (a
/// compose service) is `Other`.
fn workload_kind(s: &ServiceFact) -> ContainerKind {
    match s.definition.as_ref() {
        "cloudformation" => ContainerKind::Function,
        HELM if !s.ports.is_empty() => ContainerKind::Api,
        "k8s" => {
            let job = s.evidence.matched.split(' ').next() == Some("Job");
            if s.schedule.is_some() || job {
                ContainerKind::Job
            } else if s.ports.is_empty() {
                ContainerKind::Worker
            } else {
                ContainerKind::Api
            }
        }
        _ => ContainerKind::Other,
    }
}

/// The program an image's command starts: the file name of its first word (`/server` and
/// `./bin/server --port 80` start `server`).
fn program_of(command: &str) -> Option<&str> {
    let first = command.split_whitespace().next()?;
    let name = first.trim_matches(['"', '\'']).rsplit('/').next()?;
    (!name.is_empty()).then_some(name)
}

/// The ports one source states for a container, for the conflict note.
type PortSources = BTreeMap<ElementId, Vec<(Vec<u16>, Evidence)>>;

/// The containers that compose services build from each Dockerfile, by its path.
type Dockerfiles = BTreeMap<Arc<str>, BTreeSet<ElementId>>;

/// A new container with only its name, kind, root and first evidence.
fn container(
    id: &ElementId,
    name: &str,
    kind: ContainerKind,
    root: Option<&str>,
    evidence: Evidence,
) -> Container {
    Container {
        id: id.clone(),
        name: Arc::from(name),
        kind,
        root: root.map(Arc::from),
        technology: Vec::new(),
        image: None,
        product: None,
        ports: Vec::new(),
        command: None,
        config: Vec::new(),
        entrypoints: Vec::new(),
        evidence: vec![evidence],
        confidence: Confidence::Exact,
        note: None,
    }
}

/// What a deployment file states about a container it describes.
struct Described<'a> {
    ports: &'a [u16],
    command: Option<&'a Arc<str>>,
    config: &'a [Arc<str>],
    evidence: &'a Evidence,
}

impl Builder {
    /// Merges what a deployment file states into the container `id`: its ports, its command when
    /// the container has none, its configuration names and its evidence.
    fn describe(&mut self, id: &ElementId, d: &Described<'_>, ports: &mut PortSources) {
        let Some(c) = self.containers.get_mut(id) else {
            return;
        };
        c.ports.extend(d.ports.iter().copied());
        if c.command.is_none() {
            c.command = d.command.cloned();
        }
        c.config.extend(d.config.iter().cloned());
        c.evidence.push(d.evidence.clone());
        if !d.ports.is_empty() {
            ports
                .entry(id.clone())
                .or_default()
                .push((d.ports.to_vec(), d.evidence.clone()));
        }
    }

    /// The container among `candidates` that a file in their directory describes: the only one,
    /// or the one named `name`.
    fn pick(&self, candidates: &[ElementId], name: &str) -> Option<ElementId> {
        if let [only] = candidates {
            return Some(only.clone());
        }
        candidates
            .iter()
            .find(|id| self.containers.get(*id).is_some_and(|c| *c.name == *name))
            .cloned()
    }
}

/// The kind of a data store container for a catalogue category, if it is one.
const fn store_kind(category: ExternalCategory) -> Option<ContainerKind> {
    match category {
        ExternalCategory::Database => Some(ContainerKind::Database),
        ExternalCategory::Cache => Some(ContainerKind::Cache),
        ExternalCategory::Queue => Some(ContainerKind::Queue),
        ExternalCategory::ObjectStorage => Some(ContainerKind::ObjectStorage),
        ExternalCategory::Search => Some(ContainerKind::Search),
        _ => None,
    }
}

/// The registry host an image names (`ghcr.io` in `ghcr.io/org/app:1`), if it names one.
pub(crate) fn registry_host(image: &str) -> Option<&str> {
    let (first, _) = image.trim().split_once('/')?;
    (first.contains(['.', ':']) || first == "localhost").then_some(first)
}

/// Rule 1: every deployable, then the compose services, Dockerfiles and Procfile processes that
/// describe one, or make a container of their own.
pub(crate) fn containers(b: &mut Builder, facts: &Facts) {
    let mut ports = PortSources::new();

    for d in &facts.deployables {
        let name = unscoped(&d.name);
        let id = ElementId::container(&d.root, name);
        let c = b
            .containers
            .entry(id.clone())
            .or_insert_with(|| container(&id, name, d.kind, Some(&d.root), d.evidence.clone()));
        if !c.evidence.contains(&d.evidence) {
            c.evidence.push(d.evidence.clone());
        }
        c.technology.extend(d.technology.iter().cloned());
        if c.command.is_none() {
            c.command.clone_from(&d.command);
        }
        c.ports.extend(d.ports.iter().copied());
        if !d.ports.is_empty() {
            ports
                .entry(id.clone())
                .or_default()
                .push((d.ports.clone(), d.evidence.clone()));
        }
        b.places.add_container(&d.root, &id);
    }

    // Base compose files, then their overlays.
    let mut by_service: BTreeMap<(&str, &str, &str), ElementId> = BTreeMap::new();
    // The base services of the other definitions, by definition and name: a kustomize overlay
    // lives in another folder than its base, and their containers are named without a folder.
    let mut by_definition: BTreeMap<(&str, &str), BTreeSet<ElementId>> = BTreeMap::new();
    let mut dockerfiles: Dockerfiles = BTreeMap::new();
    for s in facts.services.iter().filter(|s| s.variant.is_none()) {
        let id = service_container(b, s, &mut ports, &mut dockerfiles);
        by_service.insert((&s.definition, dir_of(&s.file), &s.name), id.clone());
        if s.definition.as_ref() != COMPOSE {
            by_definition
                .entry((&s.definition, &s.name))
                .or_default()
                .insert(id.clone());
        }
        if s.definition.as_ref() == COMPOSE {
            let env = b.environment("local", s.evidence.clone());
            b.deploy(
                &env,
                &id,
                Deployment {
                    element: id.clone(),
                    platform: Some(Arc::from(COMPOSE_PLATFORM)),
                    region: None,
                    detail: s.build_context.is_none().then(|| s.image.clone()).flatten(),
                    evidence: vec![s.evidence.clone()],
                    confidence: Confidence::Exact,
                },
            );
        }
    }
    // The containers made from the deployables and the base files, by name.
    let mut by_name: BTreeMap<Arc<str>, Vec<ElementId>> = BTreeMap::new();
    for c in b.containers.values() {
        by_name
            .entry(Arc::clone(&c.name))
            .or_default()
            .push(c.id.clone());
    }
    for s in &facts.services {
        let Some(variant) = &s.variant else {
            continue;
        };
        let base = by_service
            .get(&(s.definition.as_ref(), dir_of(&s.file), s.name.as_ref()))
            .cloned()
            .or_else(
                || match by_definition.get(&(s.definition.as_ref(), s.name.as_ref())) {
                    Some(ids) if ids.len() == 1 => ids.first().cloned(),
                    _ => None,
                },
            );
        let (id, confidence) = if let Some(id) = base {
            (id, Confidence::Exact)
        } else if s.build_context.is_none()
            && s.image.is_some()
            && let Some([only]) = by_name.get(&s.name).map(Vec::as_slice)
        {
            (only.clone(), Confidence::Heuristic)
        } else {
            // Any other service of a variant is a service of its own.
            let id = service_container(b, s, &mut ports, &mut dockerfiles);
            (id, Confidence::Exact)
        };
        if let Some(image) = &s.image {
            registry(b, image, &id, &s.evidence);
        }
        let env = b.environment(variant, s.evidence.clone());
        b.deploy(
            &env,
            &id,
            Deployment {
                element: id.clone(),
                platform: variant_platform(&s.definition).map(Arc::from),
                region: None,
                detail: s.image.clone(),
                evidence: vec![s.evidence.clone()],
                confidence,
            },
        );
    }

    for img in &facts.images {
        image_container(b, img, &dockerfiles, &mut ports);
    }
    for p in &facts.processes {
        process_container(b, p, &mut ports);
    }

    // Two sources that name different ports for one container.
    for (id, sources) in ports {
        let distinct: BTreeSet<&Vec<u16>> = sources.iter().map(|(p, _)| p).collect();
        if distinct.len() < 2 {
            continue;
        }
        let name = b
            .containers
            .get(&id)
            .map_or_else(String::new, |c| c.name.to_string());
        let parts: Vec<String> = sources
            .iter()
            .map(|(p, e)| {
                let list: Vec<String> = p.iter().map(u16::to_string).collect();
                format!("{} in {}", list.join(", "), e.path)
            })
            .collect();
        b.notes.push(note(
            NoteKind::Conflict,
            format!(
                "Two sources name different ports for {name}: {}.",
                parts.join("; ")
            ),
            vec![id],
            sources.into_iter().map(|(_, e)| e).collect(),
        ));
    }
}

/// The container a service of a deployment definition describes, made when there is none.
fn service_container(
    b: &mut Builder,
    s: &ServiceFact,
    ports: &mut PortSources,
    dockerfiles: &mut Dockerfiles,
) -> ElementId {
    let described = Described {
        ports: &s.ports,
        command: s.command.as_ref(),
        config: &s.env_names,
        evidence: &s.evidence,
    };
    if let Some(ctx) = &s.build_context {
        let candidates = b.places.containers_at(ctx);
        let id = b.pick(&candidates, &s.name).unwrap_or_else(|| {
            let id = ElementId::container(ctx, &s.name);
            b.containers.entry(id.clone()).or_insert_with(|| {
                container(
                    &id,
                    &s.name,
                    workload_kind(s),
                    Some(ctx),
                    s.evidence.clone(),
                )
            });
            b.places.add_container(ctx, &id);
            id
        });
        b.describe(&id, &described, ports);
        // Compose builds `<context>/Dockerfile` unless the service names another.
        if s.definition.as_ref() == COMPOSE || s.dockerfile.is_some() {
            let dockerfile = s.dockerfile.clone().unwrap_or_else(|| {
                Arc::from(if ctx.is_empty() {
                    "Dockerfile".to_owned()
                } else {
                    format!("{ctx}/Dockerfile")
                })
            });
            dockerfiles
                .entry(dockerfile)
                .or_default()
                .insert(id.clone());
        }
        return id;
    }
    let id = ElementId::container(&s.definition, &s.name);
    let product = s.image.as_deref().and_then(product_of_image);
    let store = product
        .as_ref()
        .and_then(|p| store_kind(p.category).map(|k| (k, p)));
    let c = b.containers.entry(id.clone()).or_insert_with(|| {
        let kind = store.map_or_else(|| workload_kind(s), |(k, _)| k);
        container(&id, &s.name, kind, None, s.evidence.clone())
    });
    let approximate = s.definition.as_ref() == HELM && store.is_none();
    if c.image.is_none() {
        c.image.clone_from(&s.image);
    }
    if let Some((_, p)) = store {
        c.product = Some(Arc::clone(&p.id));
    }
    if approximate {
        b.fixed_confidence.insert(id.clone(), Confidence::Heuristic);
    }
    b.describe(&id, &described, ports);
    if let Some(image) = &s.image {
        registry(b, image, &id, &s.evidence);
    }
    id
}

/// An image from a registry the catalogue knows: that registry is an external system, and the
/// container pulls from it.
fn registry(b: &mut Builder, image: &str, from: &ElementId, evidence: &Evidence) {
    let Some(product) = registry_host(image).and_then(gitaverse_arch_code::product_of_host) else {
        return;
    };
    let to = super::links::external(b, &product.id, &product.name, product.category, evidence);
    b.relate(
        from,
        &to,
        RelationKind::Uses,
        None,
        "pulls image",
        None,
        evidence.clone(),
    );
}

fn image_container(
    b: &mut Builder,
    img: &ImageFact,
    dockerfiles: &Dockerfiles,
    ports: &mut PortSources,
) {
    let built: Vec<ElementId> = dockerfiles
        .get(&img.dockerfile)
        .map(|ids| ids.iter().cloned().collect())
        .unwrap_or_default();
    // An image that several services build gives each its evidence and configuration names;
    // its ports and command are defaults those services may override, so they describe only
    // the one container an image builds.
    if built.len() > 1 {
        for id in &built {
            b.describe(
                id,
                &Described {
                    ports: &[],
                    command: None,
                    config: &img.env_names,
                    evidence: &img.evidence,
                },
                ports,
            );
        }
        return;
    }
    let name = last_segment(&img.root);
    let id = built.into_iter().next().or_else(|| {
        let candidates = b.places.containers_at(&img.root);
        b.pick(&candidates, name).or_else(|| {
            // Several programs in the directory: the one the image's command starts.
            let program = img.command.as_deref().and_then(program_of)?;
            candidates
                .iter()
                .find(|id| b.containers.get(*id).is_some_and(|c| *c.name == *program))
                .cloned()
        })
    });
    let id = id.unwrap_or_else(|| {
        let name = if name.is_empty() { "app" } else { name };
        let id = ElementId::container(&img.root, name);
        b.containers.entry(id.clone()).or_insert_with(|| {
            container(
                &id,
                name,
                ContainerKind::Other,
                Some(&img.root),
                img.evidence.clone(),
            )
        });
        b.places.add_container(&img.root, &id);
        id
    });
    b.describe(
        &id,
        &Described {
            ports: &img.ports,
            command: img.command.as_ref(),
            config: &img.env_names,
            evidence: &img.evidence,
        },
        ports,
    );
}

fn process_container(b: &mut Builder, p: &ProcessFact, ports: &mut PortSources) {
    let candidates = b.places.containers_at(&p.root);
    let id = b.pick(&candidates, &p.name).unwrap_or_else(|| {
        let id = ElementId::container(&p.root, &p.name);
        let kind = match p.name.as_ref() {
            "web" => ContainerKind::Api,
            "worker" => ContainerKind::Worker,
            "release" | "clock" => ContainerKind::Job,
            _ => ContainerKind::Other,
        };
        b.containers
            .entry(id.clone())
            .or_insert_with(|| container(&id, &p.name, kind, Some(&p.root), p.evidence.clone()));
        b.places.add_container(&p.root, &id);
        id
    });
    b.describe(
        &id,
        &Described {
            ports: &[],
            command: Some(&p.command),
            config: &[],
            evidence: &p.evidence,
        },
        ports,
    );
}

/// Whether the package group at a root is only a workspace's root manifest: it declares a
/// workspace and has no dependency and no deployable of its own, so it is the system itself.
fn only_workspace(group: &[&PackageFact], b: &Builder) -> bool {
    group.iter().all(|p| p.workspace_root && p.deps.is_empty())
        && group
            .first()
            .is_some_and(|p| b.places.containers_at(&p.root).is_empty())
}

/// Rule 2: every package is a component, part of the containers whose package depends on it;
/// the `DependsOn` links; the layers.
pub(crate) fn components(b: &mut Builder, facts: &Facts, options: &DiscoverOptions) {
    let mut groups: BTreeMap<&str, Vec<&PackageFact>> = BTreeMap::new();
    for p in &facts.packages {
        groups.entry(&p.root).or_default().push(p);
    }
    groups.retain(|_, g| !only_workspace(g, b));
    let by_name: BTreeMap<&str, &str> = facts
        .packages
        .iter()
        .map(|p| (p.name.as_ref(), p.root.as_ref()))
        .collect();

    // Edges between package roots: the strongest kind per pair.
    let mut edges: BTreeMap<(&str, &str), (DepKind, &Evidence)> = BTreeMap::new();
    for (root, group) in &groups {
        for p in group {
            for d in &p.deps {
                let target = d
                    .member_root
                    .as_deref()
                    .or_else(|| by_name.get(d.name.as_ref()).copied());
                let Some(target) = target.filter(|t| t != root && groups.contains_key(t)) else {
                    continue;
                };
                let entry = edges.entry((root, target)).or_insert((d.kind, &d.evidence));
                if rank(d.kind) < rank(entry.0) {
                    *entry = (d.kind, &d.evidence);
                }
            }
        }
    }

    // The containers of each package: its own, and those of every package that depends on it.
    let mut normal: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for ((from, to), (kind, _)) in &edges {
        if *kind == DepKind::Normal {
            normal.entry(from).or_default().push(to);
        }
    }
    let mut part_of: BTreeMap<&str, BTreeSet<ElementId>> = BTreeMap::new();
    for root in groups.keys() {
        let own = b.places.containers_at(root);
        if own.is_empty() {
            continue;
        }
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut queue: VecDeque<&str> = VecDeque::from([*root]);
        while let Some(r) = queue.pop_front() {
            if !seen.insert(r) {
                continue;
            }
            part_of.entry(r).or_default().extend(own.iter().cloned());
            queue.extend(normal.get(r).into_iter().flatten().copied());
        }
    }

    let layers = Layers::new(options.layers.as_ref(), &groups);
    let mut used_layers: BTreeSet<Arc<str>> = BTreeSet::new();
    for (root, group) in &groups {
        let Some(first) = group.first() else {
            continue;
        };
        let id = ElementId::component_package(root);
        let layer = layers.layer_of(first);
        if let Some(l) = &layer {
            used_layers.insert(Arc::clone(l));
        }
        b.components.insert(
            id.clone(),
            Component {
                id: id.clone(),
                name: Arc::from(unscoped(package_name(first))),
                kind: ComponentKind::Package,
                root: Arc::from(*root),
                containers: part_of
                    .get(root)
                    .map(|s| s.iter().cloned().collect())
                    .unwrap_or_default(),
                layer,
                technology: group
                    .iter()
                    .flat_map(|p| p.technology.iter().cloned())
                    .collect(),
                evidence: group.iter().map(|p| p.evidence.clone()).collect(),
                confidence: Confidence::Exact,
            },
        );
        b.places.components.insert(Arc::from(*root), id);
    }
    b.layers = layers.order(&used_layers);

    for ((from, to), (kind, evidence)) in edges {
        let (discriminator, label) = match kind {
            DepKind::Normal => (None, "depends on"),
            DepKind::Dev => (Some("dev"), "dev"),
            DepKind::Build => (Some("build"), "build"),
        };
        b.relate(
            &ElementId::component_package(from),
            &ElementId::component_package(to),
            RelationKind::DependsOn,
            discriminator,
            label,
            None,
            evidence.clone(),
        );
    }
}

/// Normal before build before dev.
const fn rank(kind: DepKind) -> u8 {
    match kind {
        DepKind::Normal => 0,
        DepKind::Build => 1,
        DepKind::Dev => 2,
    }
}

/// The layer rules in force: a layer map, or the top directories.
enum Layers<'a> {
    Map(std::borrow::Cow<'a, LayerMap>),
    Directories,
}

impl<'a> Layers<'a> {
    /// The caller's map; else the built-in rules when they place at least half of the packages;
    /// else the top directories.
    fn new(map: Option<&'a LayerMap>, groups: &BTreeMap<&str, Vec<&PackageFact>>) -> Self {
        if let Some(m) = map {
            return Self::Map(std::borrow::Cow::Borrowed(m));
        }
        let rules = LayerMap::default_rules();
        let placed = groups
            .values()
            .filter_map(|g| g.first())
            .filter(|p| rules.layer_of(&p.manifest) != LayerMap::OTHER)
            .count();
        if !groups.is_empty() && placed * 2 >= groups.len() {
            Self::Map(std::borrow::Cow::Owned(rules))
        } else {
            Self::Directories
        }
    }

    /// The layer of a package: the map's (none for "Other"), or its top directory with a slash
    /// (none at the root).
    fn layer_of(&self, p: &PackageFact) -> Option<Arc<str>> {
        match self {
            Self::Map(m) => {
                let l = m.layer_of(&p.manifest);
                (l != LayerMap::OTHER).then(|| Arc::from(l))
            }
            Self::Directories => p
                .root
                .split('/')
                .next()
                .filter(|s| !s.is_empty())
                .map(|top| Arc::from(format!("{top}/"))),
        }
    }

    /// The layers in legend order: the map's, or by name for directories.
    fn order(&self, used: &BTreeSet<Arc<str>>) -> Vec<Arc<str>> {
        match self {
            Self::Map(m) => m.order().filter_map(|l| used.get(l).cloned()).collect(),
            Self::Directories => used.iter().cloned().collect(),
        }
    }
}

/// A compose `depends_on` is a link when nothing else links the two containers already. So is
/// a Helm chart's dependency on a data store chart, inferred: the chart deploys the store beside
/// its own service, which is why it declares it, but no file read says the service uses it. Its
/// evidence is the dependency's lines.
pub(crate) fn depends_on(b: &mut Builder, facts: &Facts) {
    let mut by_service: BTreeMap<(&str, &str), ElementId> = BTreeMap::new();
    for s in facts.services.iter().filter(|s| s.variant.is_none()) {
        if let Some(id) = described_by(b, s) {
            by_service.insert((&s.file, &s.name), id);
        }
    }
    let linked: BTreeSet<(ElementId, ElementId)> = b
        .relations
        .values()
        .map(|r| (r.from.clone(), r.to.clone()))
        .collect();
    for s in facts.services.iter().filter(|s| s.variant.is_none()) {
        let Some(from) = by_service.get(&(s.file.as_ref(), s.name.as_ref())) else {
            continue;
        };
        for target in &s.depends_on {
            let Some(to) = by_service.get(&(s.file.as_ref(), target.as_ref())) else {
                continue;
            };
            if from == to || linked.contains(&(from.clone(), to.clone())) {
                continue;
            }
            let helm = s.definition.as_ref() == HELM;
            let evidence = facts
                .services
                .iter()
                .find(|t| helm && t.variant.is_none() && t.file == s.file && t.name == *target)
                .map_or_else(|| s.evidence.clone(), |t| t.evidence.clone());
            let id = b.relate(
                from,
                to,
                RelationKind::Uses,
                None,
                "depends on",
                None,
                evidence,
            );
            if helm {
                b.fixed_confidence.insert(id, Confidence::Heuristic);
            }
        }
    }
}

/// The container a base service describes, found again by its evidence.
fn described_by(b: &Builder, s: &ServiceFact) -> Option<ElementId> {
    b.containers
        .values()
        .find(|c| c.evidence.contains(&s.evidence))
        .map(|c| c.id.clone())
}

/// Rule 5's note: a container that no environment places.
pub(crate) fn where_it_runs(b: &mut Builder) {
    let placed: BTreeSet<&ElementId> = b.deployments.keys().map(|(_, e)| e).collect();
    let unplaced: Vec<ElementId> = b
        .containers
        .keys()
        .filter(|id| !placed.contains(id))
        .cloned()
        .collect();
    for id in unplaced {
        if let Some(c) = b.containers.get_mut(&id) {
            c.note = Some(Arc::from(NOTE_WHERE_IT_RUNS));
        }
    }
}
