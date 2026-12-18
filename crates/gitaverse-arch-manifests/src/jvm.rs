//! The JVM detector: Maven (`pom.xml`) and Gradle (`build.gradle`, `build.gradle.kts`,
//! `settings.gradle`, `settings.gradle.kts`) projects, their dependencies by `groupId:artifactId`,
//! the modules they name, and deployables from their frameworks, plugins and main classes.

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_arch_model::{
    Confidence, ContainerKind, DepFact, DepKind, DeployableFact, Ecosystem, Facts, PackageFact,
};

use crate::common::{Input, evidence, push_unique, unreadable};
use crate::files::{FileKind, classify};
use crate::paths::{dir_of, relative_to};
use crate::{gradle, maven};

/// The detector's name.
pub(crate) const NAME: &str = "jvm";

/// The files it reads.
pub(crate) const KINDS: [FileKind; 3] = [
    FileKind::Pom,
    FileKind::GradleBuild,
    FileKind::GradleSettings,
];

/// What a framework says about a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Api,
    Worker,
}

/// Frameworks by `groupId:artifactId`, in order of precedence. A key that ends with `-` names
/// the artifact without it and every artifact it starts (`io.ktor:ktor-server` and
/// `io.ktor:ktor-server-netty`).
const FRAMEWORKS: [(&str, Role, &str); 10] = [
    (
        "org.springframework.boot:spring-boot-starter-web",
        Role::Api,
        "Spring Boot",
    ),
    (
        "org.springframework.boot:spring-boot-starter-webflux",
        Role::Api,
        "Spring Boot",
    ),
    ("io.ktor:ktor-server-", Role::Api, "Ktor"),
    (
        "io.micronaut:micronaut-http-server-",
        Role::Api,
        "Micronaut",
    ),
    ("io.quarkus:quarkus-rest-", Role::Api, "Quarkus"),
    ("io.quarkus:quarkus-resteasy-", Role::Api, "Quarkus"),
    (
        "org.springframework.boot:spring-boot-starter-amqp",
        Role::Worker,
        "Spring AMQP",
    ),
    (
        "org.springframework.amqp:spring-rabbit",
        Role::Worker,
        "Spring AMQP",
    ),
    (
        "org.springframework.kafka:spring-kafka",
        Role::Worker,
        "Kafka",
    ),
    ("org.apache.kafka:kafka-clients", Role::Worker, "Kafka"),
];

/// The framework of a dependency, by its `groupId:artifactId`.
fn framework(coords: &str) -> Option<(Role, &'static str)> {
    FRAMEWORKS.iter().find_map(|(key, role, label)| {
        let hit = match key.strip_suffix('-') {
            Some(prefix) => coords == prefix || coords.starts_with(key),
            None => coords == *key,
        };
        hit.then_some((*role, *label))
    })
}

/// What a dependency names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Coord {
    /// An artifact, `groupId:artifactId`.
    Artifact(String),
    /// A project of the same build: the directory it is in, and the name to use when no
    /// project of the tree is there.
    Member {
        /// Its directory.
        dir: String,
        /// Its name by its project path.
        name: String,
    },
}

/// A dependency as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JvmDep<'a> {
    /// What it names.
    pub(crate) coord: Coord,
    /// What it is for.
    pub(crate) kind: DepKind,
    /// The file and lines that hold it, and the text that proves it.
    pub(crate) path: &'a str,
    pub(crate) lines: (u32, u32),
    pub(crate) matched: String,
}

/// A plugin, or a main class, and where it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mark<'a> {
    /// The plugin's id (`application`, `com.android.application`), or `mainClass`.
    pub(crate) id: String,
    pub(crate) path: &'a str,
    pub(crate) lines: (u32, u32),
}

/// A Maven or Gradle project as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Project<'a> {
    pub(crate) ecosystem: Ecosystem,
    /// Its build file.
    pub(crate) path: &'a str,
    pub(crate) dir: &'a str,
    pub(crate) name: String,
    /// Where its name is written, the text that proves it and how sure that is.
    pub(crate) name_at: (&'a str, (u32, u32), String, Confidence),
    /// It names modules or includes projects.
    pub(crate) workspace_root: bool,
    /// Maven's `groupId:artifactId`.
    pub(crate) key: Option<String>,
    pub(crate) deps: Vec<JvmDep<'a>>,
    pub(crate) plugins: Vec<Mark<'a>>,
    pub(crate) main_class: Option<Mark<'a>>,
    /// A Maven project of packaging `pom`: it only aggregates.
    pub(crate) aggregator: bool,
}

impl Project<'_> {
    fn has_plugin(&self, id: &str) -> Option<&Mark<'_>> {
        self.plugins.iter().find(|p| p.id == id)
    }

    fn kotlin(&self) -> bool {
        self.plugins.iter().any(|p| {
            p.id.starts_with("org.jetbrains.kotlin") || p.id == "kotlin" || p.id == "kotlin-android"
        }) || self.deps.iter().any(|d| {
            matches!(&d.coord, Coord::Artifact(c) if c.starts_with("org.jetbrains.kotlin:kotlin-stdlib"))
        })
    }
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let mut projects: Vec<Project<'_>> = Vec::new();
    let mut settings: Vec<gradle::Settings<'_>> = Vec::new();
    for file in input.files_of(&[FileKind::GradleSettings]) {
        settings.push(gradle::settings(&file.path, &file.text));
    }
    for file in input.files_of(&KINDS) {
        match classify(&file.path) {
            Some(FileKind::Pom) => match maven::read(&file.path, &file.text) {
                Ok(Some(project)) => projects.push(project),
                Ok(None) => {}
                Err(line) => facts
                    .notes
                    .push(unreadable(&file.path, line, "jvm.maven", "XML")),
            },
            Some(FileKind::GradleBuild) => {
                let dir = dir_of(&file.path);
                if projects
                    .iter()
                    .any(|p| p.ecosystem == Ecosystem::Gradle && p.dir == dir)
                {
                    continue;
                }
                let owner = settings
                    .iter()
                    .filter(|s| relative_to(dir, s.dir).is_some())
                    .max_by_key(|s| s.dir.len());
                if let Some(project) = gradle::build(&file.path, &file.text, owner) {
                    projects.push(project);
                }
            }
            _ => {}
        }
    }
    let mut by_key: BTreeMap<&str, &str> = BTreeMap::new();
    let mut by_dir: BTreeMap<&str, &str> = BTreeMap::new();
    for p in &projects {
        if let Some(key) = &p.key {
            by_key.entry(key.as_str()).or_insert(p.dir);
        }
        by_dir.entry(p.dir).or_insert(p.name.as_str());
    }
    for project in &projects {
        let deps: Vec<DepFact> = project
            .deps
            .iter()
            .map(|dep| {
                let (name, member_root) = match &dep.coord {
                    Coord::Artifact(coords) => (
                        coords.clone(),
                        by_key
                            .get(coords.as_str())
                            .filter(|d| **d != project.dir)
                            .map(|d| (*d).to_owned()),
                    ),
                    Coord::Member { dir, name } => match by_dir.get(dir.as_str()) {
                        Some(n) if dir != project.dir => ((*n).to_owned(), Some(dir.clone())),
                        _ => (name.clone(), None),
                    },
                };
                DepFact {
                    name: Arc::from(name.as_str()),
                    kind: dep.kind,
                    member_root: member_root.map(Arc::from),
                    evidence: evidence(
                        dep.path,
                        dep.lines,
                        "jvm.dependency",
                        &dep.matched,
                        Confidence::Exact,
                    ),
                }
            })
            .collect();
        let language = if project.kotlin() { "Kotlin" } else { "Java" };
        let mut technology: Vec<Arc<str>> = vec![Arc::from(language)];
        let normal: Vec<(&DepFact, Option<(Role, &str)>)> = deps
            .iter()
            .filter(|d| d.kind == DepKind::Normal && d.member_root.is_none())
            .map(|d| (d, framework(&d.name)))
            .collect();
        let spring = normal
            .iter()
            .any(|(d, _)| d.name.starts_with("org.springframework.boot:"))
            || project.has_plugin("org.springframework.boot").is_some();
        if spring {
            technology.push(Arc::from("Spring Boot"));
        }
        for (_, found) in &normal {
            if let Some((_, label)) = found {
                push_unique(&mut technology, Arc::from(*label));
            }
        }
        let android = project.has_plugin("com.android.application");
        if android.is_some() || project.has_plugin("com.android.library").is_some() {
            push_unique(&mut technology, Arc::from("Android"));
        }
        if !project.aggregator
            && let Some(deployable) = deployable(project, language, android, &normal)
        {
            facts.deployables.push(deployable);
        }
        let (path, lines, matched, confidence) = &project.name_at;
        facts.packages.push(PackageFact {
            ecosystem: project.ecosystem,
            name: Arc::from(project.name.as_str()),
            root: Arc::from(project.dir),
            manifest: Arc::from(project.path),
            workspace_root: project.workspace_root,
            deps,
            technology,
            evidence: evidence(path, *lines, "jvm.project", matched, *confidence),
        });
    }
}

/// The deployable of a project: an Android application, else an API, else a worker, else a
/// program with a main class or the `application` plugin.
fn deployable(
    project: &Project<'_>,
    language: &str,
    android: Option<&Mark<'_>>,
    normal: &[(&DepFact, Option<(Role, &str)>)],
) -> Option<DeployableFact> {
    let by_role = |role: Role| {
        normal
            .iter()
            .find_map(|(d, f)| f.filter(|(r, _)| *r == role).map(|(_, label)| (*d, label)))
    };
    let mark = |m: &Mark<'_>, detector: &str| {
        evidence(
            m.path,
            m.lines,
            detector,
            &if m.id == "mainClass" {
                "mainClass".to_owned()
            } else {
                format!("plugin {}", m.id)
            },
            Confidence::Exact,
        )
    };
    let framework_proof = |d: &DepFact| {
        let mut ev = d.evidence.clone();
        ev.detector = Arc::from("jvm.framework");
        ev.confidence = Confidence::Heuristic;
        ev
    };
    let (kind, label, proof) = if let Some(m) = android {
        (
            ContainerKind::Mobile,
            Some("Android"),
            mark(m, "jvm.plugin"),
        )
    } else if let Some((d, label)) = by_role(Role::Api) {
        (ContainerKind::Api, Some(label), framework_proof(d))
    } else if let Some((d, label)) = by_role(Role::Worker) {
        (ContainerKind::Worker, Some(label), framework_proof(d))
    } else if let Some(m) = project.has_plugin("application") {
        (ContainerKind::Cli, None, mark(m, "jvm.plugin"))
    } else if let Some(m) = &project.main_class {
        (ContainerKind::Cli, None, mark(m, "jvm.main"))
    } else {
        return None;
    };
    let mut technology: Vec<Arc<str>> = vec![Arc::from(language)];
    technology.extend(label.map(Arc::from));
    Some(DeployableFact {
        root: Arc::from(project.dir),
        name: Arc::from(project.name.as_str()),
        kind,
        kind_confidence: Confidence::Heuristic,
        technology,
        command: None,
        ports: Vec::new(),
        evidence: proof,
    })
}

#[cfg(test)]
#[path = "jvm_tests.rs"]
mod tests;
