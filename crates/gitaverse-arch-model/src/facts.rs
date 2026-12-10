//! What detectors return: facts with evidence, which `gitaverse-arch-detect` assembles into an
//! [`crate::ArchModel`]. Detectors never build model elements themselves, which keeps ids stable
//! and merging consistent.
//!
//! A fact's place is its evidence path: the element it belongs to is the one whose root
//! directory is the nearest ancestor of that path.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::model::{
    Confidence, ContainerKind, Cut, EntitySource, EntrypointKind, Evidence, ExternalCategory,
    JobKind, Note, PipelineSystem, RelationKind, Trigger,
};

/// Why a file is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileRole {
    /// A package manifest (`Cargo.toml`, `package.json`).
    Manifest,
    /// A deployment file (Dockerfile, compose, Procfile, hosting files).
    Deployment,
    /// A CI/CD workflow.
    Pipeline,
    /// A schema (Prisma, SQL migrations).
    Schema,
    /// A file of configuration names (`.env.example`).
    EnvNames,
    /// Source code.
    Source,
}

/// A file of the tree: repository-relative path and size when known.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeEntry {
    /// The repository-relative path, with `/`.
    pub path: Arc<str>,
    /// The size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// A file a detector wants to read, why, and how much of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wanted {
    /// The repository-relative path.
    pub path: Arc<str>,
    /// Why it is read.
    pub role: FileRole,
    /// The most bytes to read.
    pub max_bytes: u64,
}

/// A file's text, as the application layer read it (`.env` files already reduced to names).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceFile {
    /// The repository-relative path.
    pub path: Arc<str>,
    /// Why it was read.
    pub role: FileRole,
    /// The text.
    pub text: Arc<str>,
}

/// A package's ecosystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Ecosystem {
    /// Cargo.
    Cargo,
    /// npm, pnpm, yarn.
    Npm,
    /// Python.
    Python,
    /// Go.
    Go,
    /// Maven.
    Maven,
    /// Gradle.
    Gradle,
    /// .NET.
    DotNet,
    /// Anything else.
    Other,
}

/// What a dependency is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DepKind {
    /// The program uses it.
    Normal,
    /// Development and tests only.
    Dev,
    /// The build only.
    Build,
}

/// A dependency of a package.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DepFact {
    /// The dependency's name.
    pub name: Arc<str>,
    /// What it is for.
    pub kind: DepKind,
    /// The root of the workspace member it names, when it names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_root: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A package (a crate, an npm package).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageFact {
    /// Its ecosystem.
    pub ecosystem: Ecosystem,
    /// Its name as written.
    pub name: Arc<str>,
    /// Its directory.
    pub root: Arc<str>,
    /// Its manifest's path.
    pub manifest: Arc<str>,
    /// The manifest declares a workspace.
    pub workspace_root: bool,
    /// Its dependencies.
    pub deps: Vec<DepFact>,
    /// Languages and frameworks.
    pub technology: Vec<Arc<str>>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A deployable: a binary, or a package with a start script, a `bin` or an app framework.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeployableFact {
    /// Its package's directory.
    pub root: Arc<str>,
    /// The binary's or package's name as written.
    pub name: Arc<str>,
    /// What it is.
    pub kind: ContainerKind,
    /// How sure the detector is of the kind.
    pub kind_confidence: Confidence,
    /// Languages and frameworks.
    pub technology: Vec<Arc<str>>,
    /// How it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Arc<str>>,
    /// The ports it listens on.
    pub ports: Vec<u16>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A service of a deployment definition (a compose file; later Kubernetes workloads).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceFact {
    /// The definition's kind (`compose`, `k8s`).
    pub definition: Arc<str>,
    /// The file.
    pub file: Arc<str>,
    /// The environment variant of the file (`prod` for `docker-compose.prod.yml`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<Arc<str>>,
    /// The service's name.
    pub name: Arc<str>,
    /// The directory it builds from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_context: Option<Arc<str>>,
    /// The Dockerfile it builds with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dockerfile: Option<Arc<str>>,
    /// The image it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Arc<str>>,
    /// The ports it publishes.
    pub ports: Vec<u16>,
    /// The services it depends on.
    pub depends_on: Vec<Arc<str>>,
    /// The names of its environment entries.
    pub env_names: Vec<Arc<str>>,
    /// How it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Arc<str>>,
    /// How many copies run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<u32>,
    /// Its schedule, for a scheduled workload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Evidence,
}

/// An image a Dockerfile builds.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageFact {
    /// The Dockerfile.
    pub dockerfile: Arc<str>,
    /// Its directory.
    pub root: Arc<str>,
    /// The images of its `FROM` lines.
    pub base_images: Vec<Arc<str>>,
    /// The ports it exposes.
    pub ports: Vec<u16>,
    /// Its command or entry point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Arc<str>>,
    /// The names of its `ENV` and `ARG` lines.
    pub env_names: Vec<Arc<str>>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A process of a Procfile.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessFact {
    /// The Procfile.
    pub file: Arc<str>,
    /// Its directory.
    pub root: Arc<str>,
    /// The process's name.
    pub name: Arc<str>,
    /// Its command.
    pub command: Arc<str>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A hosting file (`fly.toml`, `vercel.json`): the platform and region of a directory.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingFact {
    /// The platform.
    pub platform: Arc<str>,
    /// The region.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<Arc<str>>,
    /// The directory it deploys.
    pub root: Arc<str>,
    /// The environment it names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A recognised step of a job.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepFact {
    /// What it does.
    pub kind: JobKind,
    /// What it runs, in short.
    pub text: Arc<str>,
    /// The artifact or image it publishes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A job of a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobFact {
    /// The job's key in the workflow.
    pub key: Arc<str>,
    /// The job's name.
    pub name: Arc<str>,
    /// The keys of the jobs it needs.
    pub needs: Vec<Arc<str>>,
    /// The environment it deploys to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<Arc<str>>,
    /// The workflow starts only by hand.
    pub manual: bool,
    /// Its recognised steps, in order.
    pub steps: Vec<StepFact>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A CI/CD workflow.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineFact {
    /// Its CI/CD system.
    pub system: PipelineSystem,
    /// The workflow file.
    pub path: Arc<str>,
    /// The workflow's name.
    pub name: Arc<str>,
    /// What starts it.
    pub triggers: Vec<Trigger>,
    /// Its jobs.
    pub jobs: Vec<JobFact>,
    /// What proves it.
    pub evidence: Evidence,
}

/// Where a configuration name was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvSource {
    /// An env file (`.env.example`).
    EnvFile,
    /// A compose service's environment.
    Compose,
    /// A Dockerfile's `ENV` or `ARG`.
    Dockerfile,
    /// A workflow's `env:` or secrets.
    Workflow,
    /// Source code.
    Code,
}

/// The name of a configuration variable (never its value).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvNameFact {
    /// The name.
    pub name: Arc<str>,
    /// Where it was found.
    pub source: EnvSource,
    /// The environment variant of the file (`staging` for `.env.staging.example`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Evidence,
}

/// How the use of an external system was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UseVia {
    /// A manifest dependency.
    Dependency,
    /// An image.
    Image,
    /// An import of an SDK.
    Import,
    /// A URL host in a string.
    Url,
    /// A configuration name.
    EnvName,
    /// A connection-string scheme.
    ConnectionScheme,
    /// A command that runs it.
    Command,
    /// Infrastructure as code.
    Infrastructure,
}

/// A use of an external system.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UseFact {
    /// The catalogue id of the product, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<Arc<str>>,
    /// The host, for an unknown system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<Arc<str>>,
    /// The system's name.
    pub name: Arc<str>,
    /// What it is.
    pub category: ExternalCategory,
    /// How the use was found.
    pub via: UseVia,
    /// The relation it makes.
    pub relation: RelationKind,
    /// The relation's label.
    pub label: Arc<str>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A route, webhook, queue consumer, schedule or command found in code.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntrypointFact {
    /// What it is.
    pub kind: EntrypointKind,
    /// The HTTP method.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<Arc<str>>,
    /// The path, queue name, schedule or command.
    pub path: Arc<str>,
    /// The catalogue id of the system that calls a webhook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A field of an entity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldFact {
    /// The field's name.
    pub name: Arc<str>,
    /// Its type as written.
    pub ty: Arc<str>,
    /// Part of the primary key.
    pub primary: bool,
    /// Unique.
    pub unique: bool,
    /// May be null.
    pub nullable: bool,
    /// The entity and field it refers to, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<(Arc<str>, Arc<str>)>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A table or model of a schema.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntityFact {
    /// The schema's directory.
    pub schema_root: Arc<str>,
    /// Where it was read from.
    pub source: EntitySource,
    /// The entity's name.
    pub name: Arc<str>,
    /// The schema's data store (`postgresql`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Arc<str>>,
    /// Its fields, in the schema's order.
    pub fields: Vec<FieldFact>,
    /// What proves it.
    pub evidence: Evidence,
}

/// Everything the detectors found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Facts {
    /// Packages.
    pub packages: Vec<PackageFact>,
    /// Deployables.
    pub deployables: Vec<DeployableFact>,
    /// Services of deployment definitions.
    pub services: Vec<ServiceFact>,
    /// Dockerfile images.
    pub images: Vec<ImageFact>,
    /// Procfile processes.
    pub processes: Vec<ProcessFact>,
    /// Hosting files.
    pub hosting: Vec<HostingFact>,
    /// Workflows.
    pub pipelines: Vec<PipelineFact>,
    /// Configuration names.
    pub env_names: Vec<EnvNameFact>,
    /// Uses of external systems.
    pub uses: Vec<UseFact>,
    /// Entry points.
    pub entrypoints: Vec<EntrypointFact>,
    /// Entities.
    pub entities: Vec<EntityFact>,
    /// Notes.
    pub notes: Vec<Note>,
    /// Budgets that were hit.
    pub cuts: Vec<Cut>,
    /// The detectors that ran.
    pub detectors: Vec<Arc<str>>,
    /// What was looked for and not found.
    pub not_found: Vec<Arc<str>>,
}

impl Facts {
    /// Appends every fact of `other` to `self`.
    pub fn extend(&mut self, other: Self) {
        self.packages.extend(other.packages);
        self.deployables.extend(other.deployables);
        self.services.extend(other.services);
        self.images.extend(other.images);
        self.processes.extend(other.processes);
        self.hosting.extend(other.hosting);
        self.pipelines.extend(other.pipelines);
        self.env_names.extend(other.env_names);
        self.uses.extend(other.uses);
        self.entrypoints.extend(other.entrypoints);
        self.entities.extend(other.entities);
        self.notes.extend(other.notes);
        self.cuts.extend(other.cuts);
        self.detectors.extend(other.detectors);
        self.not_found.extend(other.not_found);
    }
}
