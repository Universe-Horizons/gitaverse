//! The records of the architecture model.
//!
//! Plain data with `pub` fields, serialised in camelCase: enums as camelCase strings, `Option`
//! fields left out when `None`, empty vectors kept. The order of the fields is the order of the
//! saved document's keys. [`crate::canonicalize`] sorts every list and [`crate::validate`]
//! checks the rules of the model.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::ids::ElementId;

/// The `schema` of a saved document.
pub const SCHEMA: &str = "gitaverse.architecture";

/// The version of the model and of the saved document.
pub const MODEL_VERSION: u32 = 1;

/// How sure a detector is of what it found. Ordered from the best: [`Confidence::Exact`] is the
/// smallest, so the best of several is their minimum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Confidence {
    /// What a structured file states.
    Exact,
    /// Inferred from code or from dependencies.
    Heuristic,
    /// Suggested by a name only.
    Guess,
}

/// Where an element came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    /// A detector.
    Detected,
    /// A language model, validated against the evidence.
    Model,
    /// The user.
    Manual,
}

/// Lines of a file: the first (1-based) and how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineSpan {
    /// The first line, from 1.
    pub start: u32,
    /// How many lines, at least 1.
    pub lines: u32,
}

/// What proves a part of the model: a file, its lines, what matched there and who found it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    /// The repository-relative path of the file.
    pub path: Arc<str>,
    /// The lines, when the evidence has a place in the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<LineSpan>,
    /// What matched: one line of at most 160 characters, built from names and key paths, never
    /// from a value (see [`crate::guard_matched`]).
    pub matched: Arc<str>,
    /// The detector that found it (`cargo.bin`, `compose.service`).
    pub detector: Arc<str>,
    /// How sure the detector is.
    pub confidence: Confidence,
}

/// What a note is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoteKind {
    /// Two readings are possible.
    Ambiguity,
    /// Something looked for was not found.
    Missing,
    /// Two sources disagree.
    Conflict,
    /// A budget was hit or files were left out.
    Coverage,
}

/// A sentence about the model that is not drawn: an ambiguity, something missing, a conflict, a
/// coverage cut.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    /// What the note is about.
    pub kind: NoteKind,
    /// The sentence.
    pub text: Arc<str>,
    /// The elements it concerns.
    pub about: Vec<ElementId>,
    /// What supports it.
    pub evidence: Vec<Evidence>,
}

/// The repository as one box.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct System {
    /// Always `sys:system`.
    pub id: ElementId,
    /// From the root manifest or the folder.
    pub name: Arc<str>,
    /// A one-line description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Arc<str>>,
    /// What names it.
    pub evidence: Vec<Evidence>,
}

impl Default for System {
    fn default() -> Self {
        Self {
            id: ElementId::system(),
            name: Arc::from(""),
            description: None,
            evidence: Vec::new(),
        }
    }
}

/// Who an actor is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActorKind {
    /// A user of a web or HTTP interface (`act:user`).
    Person,
    /// A developer who pushes (`act:developer`).
    Developer,
    /// An operator who starts runs by hand (`act:operator`).
    Operator,
    /// A schedule (`act:scheduler`).
    Scheduler,
}

impl ActorKind {
    /// The role in the actor's id (`user`, `developer`, `operator`, `scheduler`).
    pub const fn role(self) -> &'static str {
        match self {
            Self::Person => "user",
            Self::Developer => "developer",
            Self::Operator => "operator",
            Self::Scheduler => "scheduler",
        }
    }
}

/// Who starts things.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    /// `act:<role>`.
    pub id: ElementId,
    /// The actor's name.
    pub name: Arc<str>,
    /// Who it is.
    pub kind: ActorKind,
    /// What suggests it.
    pub evidence: Vec<Evidence>,
    /// The best confidence of the evidence.
    pub confidence: Confidence,
    /// A sentence about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Arc<str>>,
}

/// What an external system is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExternalCategory {
    /// A database.
    Database,
    /// A cache.
    Cache,
    /// A message queue.
    Queue,
    /// Object storage.
    ObjectStorage,
    /// A search engine.
    Search,
    /// Email delivery.
    Email,
    /// Text messages.
    Sms,
    /// Payments.
    Payments,
    /// Authentication.
    Auth,
    /// A content delivery network.
    Cdn,
    /// DNS.
    Dns,
    /// Analytics.
    Analytics,
    /// Monitoring and error tracking.
    Monitoring,
    /// An AI service.
    Ai,
    /// A hosting platform.
    Hosting,
    /// A package or image registry.
    Registry,
    /// A source hosting service.
    SourceHosting,
    /// Another HTTP API.
    ThirdPartyApi,
    /// A program on the same machine.
    LocalProgram,
    /// A service of the operating system.
    OsService,
    /// Anything else.
    Other,
}

/// A system the code talks to that the repository does not deploy.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct External {
    /// `ext:<catalogue id>` or `ext:host/<hostname>`.
    pub id: ElementId,
    /// The product's or host's name.
    pub name: Arc<str>,
    /// What it is.
    pub category: ExternalCategory,
    /// The catalogue id of the product, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
    /// The best confidence of the evidence.
    pub confidence: Confidence,
    /// A sentence about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Arc<str>>,
}

/// What a container is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContainerKind {
    /// A web application.
    WebApp,
    /// An HTTP or RPC API.
    Api,
    /// A background worker.
    Worker,
    /// A job that runs and ends.
    Job,
    /// A command-line program.
    Cli,
    /// A desktop application.
    Desktop,
    /// A mobile application.
    Mobile,
    /// A serverless function.
    Function,
    /// Build and delivery tooling.
    Tool,
    /// A database.
    Database,
    /// A cache.
    Cache,
    /// A message queue.
    Queue,
    /// Object storage.
    ObjectStorage,
    /// A search engine.
    Search,
    /// A proxy or gateway.
    Proxy,
    /// Anything else.
    Other,
}

impl ContainerKind {
    /// True for the kinds that hold data (database, cache, queue, object storage, search).
    pub const fn is_data_store(self) -> bool {
        matches!(
            self,
            Self::Database | Self::Cache | Self::Queue | Self::ObjectStorage | Self::Search
        )
    }
}

/// What starts work in a container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntrypointKind {
    /// An HTTP route.
    Http,
    /// A webhook path.
    Webhook,
    /// A queue consumer.
    QueueConsumer,
    /// A schedule.
    Schedule,
    /// A command.
    Cli,
}

/// A route, a webhook path, a queue consumer, a schedule or a command of a container.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entrypoint {
    /// What it is.
    pub kind: EntrypointKind,
    /// The HTTP method, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<Arc<str>>,
    /// The path, queue name, schedule or command.
    pub path: Arc<str>,
    /// What proves it.
    pub evidence: Evidence,
}

/// A deployable unit, or a data store, cache or queue the repository's deployment files declare.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Container {
    /// `ctr:<root dir>#<name>` or `ctr:<definition>#<name>`.
    pub id: ElementId,
    /// The deployable's name.
    pub name: Arc<str>,
    /// What it is.
    pub kind: ContainerKind,
    /// Its source directory, when it has source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<Arc<str>>,
    /// Languages and frameworks.
    pub technology: Vec<Arc<str>>,
    /// The image it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Arc<str>>,
    /// The catalogue id of the product it runs (a data store from an image).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<Arc<str>>,
    /// The ports it exposes.
    pub ports: Vec<u16>,
    /// How it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Arc<str>>,
    /// The names of the configuration variables it declares or reads.
    pub config: Vec<Arc<str>>,
    /// What starts work in it.
    pub entrypoints: Vec<Entrypoint>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
    /// The best confidence of the evidence (of its kind).
    pub confidence: Confidence,
    /// A sentence about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Arc<str>>,
}

/// What a component is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComponentKind {
    /// A workspace package (a crate, an npm package).
    Package,
    /// A top-level source module of a package.
    Module,
}

/// A module of a container: a workspace package or a top-level source module, with its layer.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Component {
    /// `cmp:<package dir>` or `cmp:<package dir>//<module path>`.
    pub id: ElementId,
    /// The package's or module's name.
    pub name: Arc<str>,
    /// What it is.
    pub kind: ComponentKind,
    /// Its directory.
    pub root: Arc<str>,
    /// The containers it is part of.
    pub containers: Vec<ElementId>,
    /// Its layer, one of [`ArchModel::layers`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Arc<str>>,
    /// Languages and frameworks.
    pub technology: Vec<Arc<str>>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
    /// The best confidence of the evidence.
    pub confidence: Confidence,
}

/// Where an entity was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntitySource {
    /// A Prisma schema.
    Prisma,
    /// SQL migrations.
    Sql,
    /// `TypeORM` entities.
    TypeOrm,
    /// Django models.
    Django,
    /// `SQLAlchemy` models.
    SqlAlchemy,
    /// A Diesel schema.
    Diesel,
    /// `SeaORM` entities.
    SeaOrm,
    /// Anything else.
    Other,
}

/// A field another field refers to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldRef {
    /// The entity.
    pub entity: ElementId,
    /// The field's name.
    pub field: Arc<str>,
}

/// A field of an entity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    /// The field's name.
    pub name: Arc<str>,
    /// Its type, as the schema writes it.
    pub ty: Arc<str>,
    /// Part of the primary key.
    pub primary: bool,
    /// Unique.
    pub unique: bool,
    /// May be null.
    pub nullable: bool,
    /// The field it refers to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<FieldRef>,
    /// What proves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
}

/// A table or model of the data model.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entity {
    /// `ent:<schema dir>#<name, lower case>`.
    pub id: ElementId,
    /// The entity's name.
    pub name: Arc<str>,
    /// Where it was read from.
    pub source: EntitySource,
    /// The container or external system that stores it, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<ElementId>,
    /// Its fields: primary-key fields first, then by name.
    pub fields: Vec<Field>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
    /// The best confidence of the evidence.
    pub confidence: Confidence,
}

/// What a relation means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RelationKind {
    /// Uses.
    Uses,
    /// Calls (an API).
    Calls,
    /// Reads and writes (a data store).
    ReadsWrites,
    /// Publishes messages to.
    Publishes,
    /// Consumes messages from.
    Consumes,
    /// Sends (email, text messages).
    Sends,
    /// Authenticates with.
    Authenticates,
    /// Receives a webhook from.
    Webhook,
    /// Depends on (a package).
    DependsOn,
    /// Contains.
    Contains,
    /// References (an entity).
    References,
    /// Triggers (a pipeline).
    Triggers,
    /// Builds (an image, an artifact).
    Builds,
    /// Deploys to.
    Deploys,
}

impl RelationKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 14] = [
        Self::Uses,
        Self::Calls,
        Self::ReadsWrites,
        Self::Publishes,
        Self::Consumes,
        Self::Sends,
        Self::Authenticates,
        Self::Webhook,
        Self::DependsOn,
        Self::Contains,
        Self::References,
        Self::Triggers,
        Self::Builds,
        Self::Deploys,
    ];

    /// The kind's name, as serialised and as written in relation ids (`calls`, `readsWrites`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Uses => "uses",
            Self::Calls => "calls",
            Self::ReadsWrites => "readsWrites",
            Self::Publishes => "publishes",
            Self::Consumes => "consumes",
            Self::Sends => "sends",
            Self::Authenticates => "authenticates",
            Self::Webhook => "webhook",
            Self::DependsOn => "dependsOn",
            Self::Contains => "contains",
            Self::References => "references",
            Self::Triggers => "triggers",
            Self::Builds => "builds",
            Self::Deploys => "deploys",
        }
    }

    /// The kind of a name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// A typed arrow between two elements.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    /// `rel:<from>-><to>#<kind>[#<discriminator>]`.
    pub id: ElementId,
    /// Where it starts.
    pub from: ElementId,
    /// Where it ends.
    pub to: ElementId,
    /// What it means.
    pub kind: RelationKind,
    /// Its label in diagrams.
    pub label: Arc<str>,
    /// The protocol, when known (`HTTPS`, `SQL`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<Arc<str>>,
    /// The cardinality of a reference between entities (`1..n`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cardinality: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
    /// The best confidence of the evidence.
    pub confidence: Confidence,
}

/// What an environment is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvKind {
    /// A developer's machine.
    Local,
    /// Tests.
    Test,
    /// Previews of changes.
    Preview,
    /// Staging.
    Staging,
    /// Production.
    Production,
    /// Anything else.
    Other,
}

/// What runs where in an environment.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deployment {
    /// The element that runs there.
    pub element: ElementId,
    /// The platform (`fly.io`, `compose`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Arc<str>>,
    /// The region.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<Arc<str>>,
    /// More about it (the image a variant runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
    /// The best confidence of the evidence.
    pub confidence: Confidence,
}

/// A place where things run: local, staging, production…
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    /// `env:<name>`.
    pub id: ElementId,
    /// The environment's name.
    pub name: Arc<str>,
    /// What it is.
    pub kind: EnvKind,
    /// What runs there.
    pub deployments: Vec<Deployment>,
    /// The configuration names it sets.
    pub config: Vec<Arc<str>>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
    /// The best confidence of the evidence.
    pub confidence: Confidence,
    /// A sentence about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Arc<str>>,
}

/// The CI/CD system of a pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PipelineSystem {
    /// GitHub Actions.
    GitHubActions,
    /// GitLab CI.
    GitLabCi,
    /// Anything else.
    Other,
}

/// What starts a pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TriggerKind {
    /// A push.
    Push,
    /// A pull request.
    PullRequest,
    /// A tag.
    Tag,
    /// A schedule.
    Schedule,
    /// A manual start.
    Manual,
    /// A call from another workflow.
    WorkflowCall,
    /// A release.
    Release,
    /// Anything else.
    Other,
}

/// A trigger of a pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trigger {
    /// What starts it.
    pub kind: TriggerKind,
    /// Branches, tags or the schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Arc<str>>,
    /// What proves it.
    pub evidence: Evidence,
}

/// What a job does, from its recognised steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobKind {
    /// Tests and lints.
    Check,
    /// Builds.
    Build,
    /// Publishes an artifact or an image.
    Publish,
    /// Deploys.
    Deploy,
    /// Anything else.
    Other,
}

/// What a job waits for before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Gate {
    /// The workflow is started by hand.
    ManualTrigger,
    /// The environment's approval rules (kept by the hosting service).
    EnvironmentApproval,
    /// A condition.
    Condition,
}

/// A job of a pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    /// `job:<path>#<job>`.
    pub id: ElementId,
    /// The job's name.
    pub name: Arc<str>,
    /// What it does.
    pub kind: JobKind,
    /// The jobs it waits for.
    pub needs: Vec<ElementId>,
    /// The environment it deploys to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<ElementId>,
    /// What it waits for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<Gate>,
    /// The artifacts it publishes.
    pub artifacts: Vec<Arc<str>>,
    /// Its recognised steps, in the order they run.
    pub steps: Vec<Arc<str>>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
}

/// A CI/CD workflow.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pipeline {
    /// `pipe:<path>`.
    pub id: ElementId,
    /// The workflow's name.
    pub name: Arc<str>,
    /// Its CI/CD system.
    pub system: PipelineSystem,
    /// The workflow file.
    pub path: Arc<str>,
    /// What starts it.
    pub triggers: Vec<Trigger>,
    /// Its jobs.
    pub jobs: Vec<Job>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
    /// A sentence about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Arc<str>>,
}

/// What a flow is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FlowKind {
    /// Signing in.
    Auth,
    /// The main use.
    Core,
    /// Payment.
    Payment,
    /// A webhook.
    Webhook,
    /// A background job.
    BackgroundJob,
    /// A deployment.
    Deploy,
    /// Anything else.
    Other,
}

/// What a step of a flow does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepKind {
    /// A request.
    Request,
    /// A response.
    Response,
    /// An asynchronous message.
    Async,
    /// A write to a store.
    Store,
    /// A message published.
    Publish,
    /// A message consumed.
    Consume,
    /// Work inside one element.
    Internal,
}

/// A message of a flow.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowStep {
    /// The sender.
    pub from: ElementId,
    /// The receiver.
    pub to: ElementId,
    /// The message.
    pub message: Arc<str>,
    /// What it does.
    pub kind: StepKind,
    /// What proves it.
    pub evidence: Vec<Evidence>,
}

/// How a branch of a flow departs from the main path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BranchKind {
    /// A failure.
    Failure,
    /// A retry.
    Retry,
    /// A timeout.
    Timeout,
    /// Another way.
    Alternative,
}

/// A failure, retry, timeout or alternative path of a flow.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowBranch {
    /// The index (from 0) of the step it follows.
    pub after_step: u32,
    /// What it is.
    pub kind: BranchKind,
    /// When it is taken.
    pub condition: Arc<str>,
    /// Its steps, in order.
    pub steps: Vec<FlowStep>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
}

/// A runtime or deploy flow: ordered messages, with failure and retry branches.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    /// `flow:<slug>`.
    pub id: ElementId,
    /// The flow's title.
    pub title: Arc<str>,
    /// What it is about.
    pub kind: FlowKind,
    /// The elements it involves, in the order of the diagram's columns.
    pub participants: Vec<ElementId>,
    /// Its steps, in order.
    pub steps: Vec<FlowStep>,
    /// Its branches.
    pub branches: Vec<FlowBranch>,
    /// Where it came from.
    pub origin: Origin,
    /// The best confidence of the evidence.
    pub confidence: Confidence,
    /// A sentence about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Arc<str>>,
}

/// The name of a configuration variable (never its value), who reads it, what it hints at.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigKey {
    /// The variable's name; its id is `cfg:<NAME>` ([`ConfigKey::id`]).
    pub name: Arc<str>,
    /// The name looks like a secret's (KEY, SECRET, TOKEN, PASSWORD, PASS, CREDENTIAL).
    pub secret: bool,
    /// The elements that declare or read it.
    pub used_by: Vec<ElementId>,
    /// The elements its name hints at.
    pub hints: Vec<ElementId>,
    /// What proves it.
    pub evidence: Vec<Evidence>,
}

impl ConfigKey {
    /// `cfg:<NAME>`.
    pub fn id(&self) -> ElementId {
        ElementId::config_key(&self.name)
    }
}

/// A budget that was hit: which limit, and what was left out.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cut {
    /// The limit (`files read`, `containers`).
    pub limit: Arc<str>,
    /// What was left out.
    pub detail: Arc<str>,
}

/// What discovery looked at and what it left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    /// The detectors that ran.
    pub detectors: Vec<Arc<str>>,
    /// Files in the tree.
    pub files_listed: u64,
    /// Files read.
    pub files_read: u64,
    /// Bytes read.
    pub bytes_read: u64,
    /// Budgets that were hit.
    pub cuts: Vec<Cut>,
    /// What was looked for and not found.
    pub not_found: Vec<Arc<str>>,
}

/// The architecture of a repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchModel {
    /// The version of the detectors that made it.
    pub detectors: u32,
    /// The repository as one box.
    pub system: System,
    /// Who starts things.
    pub actors: Vec<Actor>,
    /// External systems.
    pub externals: Vec<External>,
    /// Deployable units and declared data stores.
    pub containers: Vec<Container>,
    /// Packages and modules.
    pub components: Vec<Component>,
    /// The layers of the components, in legend order (not sorted): the order decides each
    /// layer's colour ([`crate::layer_tone`]).
    pub layers: Vec<Arc<str>>,
    /// The data model.
    pub entities: Vec<Entity>,
    /// Arrows between elements.
    pub relations: Vec<Relation>,
    /// Where things run.
    pub environments: Vec<Environment>,
    /// CI/CD workflows.
    pub pipelines: Vec<Pipeline>,
    /// Runtime and deploy flows.
    pub flows: Vec<Flow>,
    /// Configuration names.
    pub config: Vec<ConfigKey>,
    /// Sentences that are not drawn.
    pub notes: Vec<Note>,
    /// What discovery looked at.
    pub coverage: Coverage,
}
