//! A hand-built model of a small shop that holds every kind of element and all ten tones, shared
//! by the integration tests.

#![allow(
    dead_code,
    reason = "each test binary uses a part of the support module"
)]

use std::sync::Arc;

use gitaverse_arch_model::{
    Actor, ActorKind, ArchModel, BranchKind, Change, Component, ComponentKind, Confidence,
    ConfigKey, Container, ContainerKind, Coverage, Deployment, ElementId, Entity, EntitySource,
    Entrypoint, EntrypointKind, EnvKind, Environment, Evidence, External, ExternalCategory, Field,
    FieldRef, Flow, FlowBranch, FlowKind, FlowStep, Gate, Job, JobKind, LineSpan, ModelDiff, Note,
    NoteKind, Origin, Pipeline, PipelineSystem, Relation, RelationKind, Status, StepKind, System,
    Trigger, TriggerKind, canonicalize,
};

pub(crate) fn s(text: &str) -> Arc<str> {
    Arc::from(text)
}

pub(crate) fn ev(
    path: &str,
    line: u32,
    matched: &str,
    detector: &str,
    confidence: Confidence,
) -> Evidence {
    Evidence {
        path: s(path),
        lines: Some(LineSpan {
            start: line,
            lines: 1,
        }),
        matched: s(matched),
        detector: s(detector),
        confidence,
    }
}

pub(crate) fn exact(path: &str, line: u32, matched: &str) -> Evidence {
    ev(path, line, matched, "test.detector", Confidence::Exact)
}

pub(crate) fn actor(kind: ActorKind, name: &str) -> Actor {
    Actor {
        id: ElementId::actor(kind.role()),
        name: s(name),
        kind,
        evidence: Vec::new(),
        confidence: Confidence::Guess,
        note: None,
    }
}

pub(crate) fn external(id: ElementId, name: &str, category: ExternalCategory) -> External {
    External {
        evidence: vec![exact(
            "services/api/package.json",
            12,
            &format!("dependency {name}"),
        )],
        product: Some(s(id.key())),
        id,
        name: s(name),
        category,
        confidence: Confidence::Exact,
        note: None,
    }
}

pub(crate) fn container(place: &str, name: &str, kind: ContainerKind) -> Container {
    let id = ElementId::container(place, name);
    Container {
        root: (!place.contains("compose")).then(|| s(place)),
        evidence: vec![if place == "compose" {
            exact("docker-compose.yml", 3, &format!("services.{name}"))
        } else {
            exact(&format!("{place}/package.json"), 2, &format!("name {name}"))
        }],
        id,
        name: s(name),
        kind,
        technology: vec![s("Node.js")],
        image: None,
        product: None,
        ports: Vec::new(),
        command: None,
        config: Vec::new(),
        entrypoints: Vec::new(),
        confidence: Confidence::Exact,
        note: None,
    }
}

pub(crate) fn component(dir: &str, name: &str, layer: Option<&str>) -> Component {
    Component {
        id: ElementId::component_package(dir),
        name: s(name),
        kind: ComponentKind::Package,
        root: s(dir),
        containers: Vec::new(),
        layer: layer.map(s),
        technology: vec![s("TypeScript")],
        evidence: vec![exact(
            &format!("{dir}/package.json"),
            2,
            &format!("name {name}"),
        )],
        confidence: Confidence::Exact,
    }
}

pub(crate) fn relation(
    from: &ElementId,
    to: &ElementId,
    kind: RelationKind,
    label: &str,
) -> Relation {
    Relation {
        id: ElementId::relation(from, to, kind, None),
        from: from.clone(),
        to: to.clone(),
        kind,
        label: s(label),
        protocol: None,
        cardinality: None,
        evidence: vec![exact(
            "services/api/src/app.ts",
            7,
            &format!("import {label}"),
        )],
        confidence: Confidence::Heuristic,
    }
}

pub(crate) fn field(name: &str, ty: &str, primary: bool) -> Field {
    Field {
        name: s(name),
        ty: s(ty),
        primary,
        unique: primary,
        nullable: false,
        references: None,
        evidence: Some(exact(
            "services/api/prisma/schema.prisma",
            10,
            &format!("field {name}"),
        )),
    }
}

pub(crate) fn step(from: &ElementId, to: &ElementId, message: &str, kind: StepKind) -> FlowStep {
    FlowStep {
        from: from.clone(),
        to: to.clone(),
        message: s(message),
        kind,
        evidence: vec![exact(".github/workflows/deploy.yml", 20, "jobs.deploy")],
    }
}

pub(crate) fn api() -> ElementId {
    ElementId::container("services/api", "api")
}

pub(crate) fn worker() -> ElementId {
    ElementId::container("services/worker", "worker")
}

pub(crate) fn web() -> ElementId {
    ElementId::container("apps/web", "web")
}

pub(crate) fn db() -> ElementId {
    ElementId::container("compose", "db")
}

pub(crate) fn redis() -> ElementId {
    ElementId::container("compose", "redis")
}

pub(crate) fn rabbit() -> ElementId {
    ElementId::container("compose", "rabbitmq")
}

pub(crate) fn stripe() -> ElementId {
    ElementId::external_product("stripe")
}

pub(crate) fn sendgrid() -> ElementId {
    ElementId::external_product("sendgrid")
}

pub(crate) fn s3() -> ElementId {
    ElementId::external_product("s3")
}

pub(crate) const DEPLOY: &str = ".github/workflows/deploy.yml";

/// The shop: every element kind, the ten tones, two layers, references of every sort. Canonical.
pub(crate) fn shop() -> ArchModel {
    let mut db_container = container("compose", "db", ContainerKind::Database);
    db_container.image = Some(s("postgres:16"));
    db_container.product = Some(s("postgresql"));
    db_container.ports = vec![5432];
    db_container.technology = vec![s("PostgreSQL")];
    let mut redis_container = container("compose", "redis", ContainerKind::Cache);
    redis_container.image = Some(s("redis:7"));
    redis_container.product = Some(s("redis"));
    let mut rabbit_container = container("compose", "rabbitmq", ContainerKind::Queue);
    rabbit_container.image = Some(s("rabbitmq:3"));
    let mut api_container = container("services/api", "api", ContainerKind::Api);
    api_container.ports = vec![3000];
    api_container.command = Some(s("node dist/server.js"));
    api_container.config = vec![s("STRIPE_SECRET_KEY"), s("DATABASE_URL")];
    api_container.technology = vec![s("Express"), s("Node.js")];
    api_container.entrypoints = vec![
        Entrypoint {
            kind: EntrypointKind::Http,
            method: Some(s("POST")),
            path: s("/orders"),
            evidence: exact("services/api/src/routes.ts", 14, "app.post /orders"),
        },
        Entrypoint {
            kind: EntrypointKind::Webhook,
            method: Some(s("POST")),
            path: s("/webhooks/stripe"),
            evidence: exact(
                "services/api/src/routes.ts",
                30,
                "app.post /webhooks/stripe",
            ),
        },
    ];
    let mut worker_container = container("services/worker", "worker", ContainerKind::Worker);
    worker_container.confidence = Confidence::Heuristic;
    worker_container.evidence[0].confidence = Confidence::Heuristic;

    let mut shared = component("packages/shared", "@shop/shared", Some("packages/"));
    shared.containers = vec![api(), worker()];
    let mut api_component = component("services/api", "@shop/api", Some("services/"));
    api_component.containers = vec![api()];
    let tools = component("tools/seed", "seed", None);

    let order = ElementId::entity("services/api/prisma", "Order");
    let payment = ElementId::entity("services/api/prisma", "Payment");
    let mut payment_order = field("orderId", "Int", false);
    payment_order.references = Some(FieldRef {
        entity: order.clone(),
        field: s("id"),
    });

    let production = ElementId::environment("production");
    let local = ElementId::environment("local");
    let build = ElementId::job(DEPLOY, "build");
    let deploy = ElementId::job(DEPLOY, "deploy");
    let pipeline = ElementId::pipeline(DEPLOY);
    let developer = ElementId::actor("developer");
    let user = ElementId::actor("user");

    let mut cardinality = relation(&payment, &order, RelationKind::References, "order");
    cardinality.cardinality = Some(s("n..1"));
    let mut db_rel = relation(&api(), &db(), RelationKind::ReadsWrites, "reads and writes");
    db_rel.protocol = Some(s("SQL"));
    db_rel.confidence = Confidence::Exact;

    let mut model = ArchModel {
        detectors: 1,
        system: System {
            id: ElementId::system(),
            name: s("shop"),
            description: Some(s("An online shop")),
            evidence: vec![exact("package.json", 2, "name shop")],
        },
        actors: vec![
            actor(ActorKind::Person, "User"),
            actor(ActorKind::Developer, "Developer"),
        ],
        externals: vec![
            external(stripe(), "Stripe", ExternalCategory::Payments),
            external(sendgrid(), "SendGrid", ExternalCategory::Email),
            external(s3(), "Amazon S3", ExternalCategory::ObjectStorage),
        ],
        containers: vec![
            api_container,
            worker_container,
            container("apps/web", "web", ContainerKind::WebApp),
            db_container,
            redis_container,
            rabbit_container,
        ],
        components: vec![api_component, shared, tools],
        layers: vec![s("services/"), s("packages/")],
        entities: vec![
            Entity {
                id: order.clone(),
                name: s("Order"),
                source: EntitySource::Prisma,
                store: Some(db()),
                fields: vec![field("total", "Decimal", false), field("id", "Int", true)],
                evidence: vec![exact("services/api/prisma/schema.prisma", 9, "model Order")],
                confidence: Confidence::Exact,
            },
            Entity {
                id: payment.clone(),
                name: s("Payment"),
                source: EntitySource::Prisma,
                store: Some(db()),
                fields: vec![field("id", "Int", true), payment_order],
                evidence: vec![exact(
                    "services/api/prisma/schema.prisma",
                    20,
                    "model Payment",
                )],
                confidence: Confidence::Exact,
            },
        ],
        relations: vec![
            db_rel,
            relation(&api(), &stripe(), RelationKind::Calls, "charges cards"),
            relation(&worker(), &sendgrid(), RelationKind::Sends, "sends email"),
            relation(&worker(), &redis(), RelationKind::Consumes, "jobs"),
            relation(&api(), &rabbit(), RelationKind::Publishes, "events"),
            relation(&web(), &api(), RelationKind::Calls, "HTTPS"),
            relation(&api(), &s3(), RelationKind::Uses, "receipts"),
            relation(&developer, &pipeline, RelationKind::Triggers, "push"),
            cardinality,
        ],
        environments: vec![
            Environment {
                id: production.clone(),
                name: s("production"),
                kind: EnvKind::Production,
                deployments: vec![Deployment {
                    element: api(),
                    platform: Some(s("fly.io")),
                    region: Some(s("ams")),
                    detail: None,
                    evidence: vec![exact("services/api/fly.toml", 3, "primary_region")],
                    confidence: Confidence::Exact,
                }],
                config: vec![s("STRIPE_SECRET_KEY")],
                evidence: vec![exact(DEPLOY, 30, "jobs.deploy.environment")],
                confidence: Confidence::Exact,
                note: None,
            },
            Environment {
                id: local.clone(),
                name: s("local"),
                kind: EnvKind::Local,
                deployments: vec![
                    Deployment {
                        element: redis(),
                        platform: Some(s("compose")),
                        region: None,
                        detail: None,
                        evidence: vec![exact("docker-compose.yml", 12, "services.redis")],
                        confidence: Confidence::Exact,
                    },
                    Deployment {
                        element: db(),
                        platform: Some(s("compose")),
                        region: None,
                        detail: None,
                        evidence: vec![exact("docker-compose.yml", 4, "services.db")],
                        confidence: Confidence::Exact,
                    },
                ],
                config: Vec::new(),
                evidence: vec![exact("docker-compose.yml", 1, "services")],
                confidence: Confidence::Exact,
                note: None,
            },
        ],
        pipelines: vec![Pipeline {
            id: pipeline.clone(),
            name: s("Deploy"),
            system: PipelineSystem::GitHubActions,
            path: s(DEPLOY),
            triggers: vec![Trigger {
                kind: TriggerKind::Push,
                detail: Some(s("main")),
                evidence: exact(DEPLOY, 3, "on.push.branches"),
            }],
            jobs: vec![
                Job {
                    id: deploy.clone(),
                    name: s("deploy"),
                    kind: JobKind::Deploy,
                    needs: vec![build.clone()],
                    environment: Some(production.clone()),
                    gate: Some(Gate::EnvironmentApproval),
                    artifacts: Vec::new(),
                    steps: vec![s("flyctl deploy"), s("notify")],
                    evidence: vec![exact(DEPLOY, 25, "jobs.deploy")],
                },
                Job {
                    id: build.clone(),
                    name: s("build"),
                    kind: JobKind::Build,
                    needs: Vec::new(),
                    environment: None,
                    gate: None,
                    artifacts: vec![s("dist")],
                    steps: vec![s("npm ci"), s("npm run build")],
                    evidence: vec![exact(DEPLOY, 10, "jobs.build")],
                },
            ],
            evidence: vec![exact(DEPLOY, 1, "name Deploy")],
            note: None,
        }],
        flows: vec![
            Flow {
                id: ElementId::flow("checkout"),
                title: s("Checkout"),
                kind: FlowKind::Payment,
                participants: vec![user.clone(), api(), stripe()],
                steps: vec![
                    step(&user, &api(), "POST /orders", StepKind::Request),
                    step(
                        &api(),
                        &stripe(),
                        "create payment intent",
                        StepKind::Request,
                    ),
                ],
                branches: vec![FlowBranch {
                    after_step: 1,
                    kind: BranchKind::Failure,
                    condition: s("card declined"),
                    steps: vec![step(&api(), &user, "402", StepKind::Response)],
                    evidence: Vec::new(),
                }],
                origin: Origin::Model,
                confidence: Confidence::Heuristic,
                note: None,
            },
            Flow {
                id: ElementId::flow(&format!("deploy/{DEPLOY}")),
                title: s("Deploy"),
                kind: FlowKind::Deploy,
                participants: vec![developer.clone(), pipeline.clone(), api()],
                steps: vec![
                    step(&developer, &pipeline, "push to main", StepKind::Async),
                    step(&pipeline, &api(), "flyctl deploy", StepKind::Request),
                ],
                branches: Vec::new(),
                origin: Origin::Detected,
                confidence: Confidence::Exact,
                note: None,
            },
        ],
        config: vec![
            ConfigKey {
                name: s("STRIPE_SECRET_KEY"),
                secret: true,
                used_by: vec![api()],
                hints: vec![stripe()],
                evidence: vec![exact(".env.example", 2, "STRIPE_SECRET_KEY")],
            },
            ConfigKey {
                name: s("DATABASE_URL"),
                secret: false,
                used_by: vec![api()],
                hints: vec![db()],
                evidence: vec![exact(".env.example", 1, "DATABASE_URL")],
            },
        ],
        notes: vec![Note {
            kind: NoteKind::Missing,
            text: s("No schedule was found."),
            about: vec![user],
            evidence: Vec::new(),
        }],
        coverage: Coverage {
            detectors: vec![s("npm"), s("compose"), s("prisma")],
            files_listed: 40,
            files_read: 12,
            bytes_read: 9_000,
            cuts: Vec::new(),
            not_found: vec![s("cargo")],
        },
    };
    canonicalize(&mut model);
    model
}

/// The diff seen from the other side: new and removed swap, before and after swap, a renamed
/// element carries the other name, a moved element is keyed by the other id.
pub(crate) fn mirrored(d: &ModelDiff) -> ModelDiff {
    let mut out = ModelDiff {
        counts: d.counts,
        ..ModelDiff::default()
    };
    std::mem::swap(&mut out.counts.new, &mut out.counts.removed);
    for (id, c) in &d.changes {
        let mut c: Change = c.clone();
        c.status = match c.status {
            Status::New => Status::Removed,
            Status::Removed => Status::New,
            other => other,
        };
        for a in &mut c.attrs {
            std::mem::swap(&mut a.before, &mut a.after);
            // A change carries the head's name: the other side's is the renamed attribute's.
            if matches!(&*a.key, "name" | "title" | "label") {
                c.name = a.after.clone().unwrap_or_else(|| Arc::from(""));
            }
        }
        let key = match c.moved_from.take() {
            Some(from) => {
                c.moved_from = Some(id.clone());
                from
            }
            None => id.clone(),
        };
        out.changes.insert(key, c);
    }
    out
}
