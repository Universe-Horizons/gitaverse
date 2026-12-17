//! The demo repository's architecture: a hand-written, valid model of a small shop, returned by
//! the store without a bridge.
//!
//! It holds at least one part of each of the ten kinds (an actor, a web app, an API, a worker, a
//! queue, a cache, a database, an object store, two external systems and two pipelines, one
//! with a deploy flow), two environments, four entities, entry points in three groups, notes,
//! one approximate part (the worker) and one guessed part (the customer).
//!
//! Change over time is shown without a bridge too: a baseline 30 days back
//! ([`demo_baseline`]), the commits the Since menu offers ([`demo_baselines`]), the model of
//! HEAD ([`demo_head_model`]), the ages of the young parts ([`demo_ages`]) and the commit that
//! removed Mailgun ([`demo_removals`]). Against the baseline the worker and the queue are new,
//! the cache changed (its image) and Mailgun is removed; one part is fresh, one a week old, one
//! a month and one a quarter, and the queue is not committed yet.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::ages::DAY_MS;
use super::since::{
    ArchAges, ArchBaselines, ArchCommit, ArchFirstSeen, ArchRemovals, ArchRemovedBy, ArchTag,
};

use super::{
    Actor, ActorKind, ArchModel, Component, ComponentKind, Confidence, ConfigKey, Container,
    ContainerKind, Coverage, Deployment, ElementId, Entity, EntitySource, Entrypoint,
    EntrypointKind, EnvKind, Environment, Evidence, External, ExternalCategory, Field, FieldRef,
    Flow, FlowKind, FlowStep, Gate, Job, JobKind, LineSpan, Note, NoteKind, Origin, Pipeline,
    PipelineSystem, Relation, RelationKind, StepKind, System, Trigger, TriggerKind,
};

const COMPOSE: &str = "docker-compose.yml";
const DEPLOY: &str = ".github/workflows/deploy.yml";
const CI: &str = ".github/workflows/ci.yml";
const SCHEMA: &str = "services/api/prisma/schema.prisma";
const ENV_EXAMPLE: &str = super::demo_files::DEMO_ENV_FILE;

fn s(text: &str) -> Arc<str> {
    Arc::from(text)
}

fn ev(path: &str, start: u32, lines: u32, matched: &str, confidence: Confidence) -> Evidence {
    Evidence {
        path: s(path),
        lines: Some(LineSpan { start, lines }),
        matched: s(matched),
        detector: s(match path {
            COMPOSE => "compose.service",
            DEPLOY | CI => "github-actions.workflow",
            SCHEMA => "prisma.model",
            ENV_EXAMPLE => "env.example",
            p if p.ends_with("package.json") => "npm.package",
            p if p.ends_with("Dockerfile") => "dockerfile.image",
            _ => "externals.import",
        }),
        confidence,
    }
}

fn exact(path: &str, start: u32, lines: u32, matched: &str) -> Evidence {
    ev(path, start, lines, matched, Confidence::Exact)
}

fn rel(
    from: &ElementId,
    to: &ElementId,
    kind: RelationKind,
    label: &str,
    protocol: Option<&str>,
    evidence: Evidence,
) -> Relation {
    Relation {
        id: ElementId::relation(from, to, kind, None),
        from: from.clone(),
        to: to.clone(),
        kind,
        label: s(label),
        protocol: protocol.map(s),
        cardinality: None,
        confidence: evidence.confidence,
        evidence: vec![evidence],
    }
}

fn container(
    place: &str,
    name: &str,
    kind: ContainerKind,
    root: Option<&str>,
    technology: &[&str],
    evidence: Vec<Evidence>,
) -> Container {
    let confidence = evidence
        .iter()
        .map(|e| e.confidence)
        .min()
        .unwrap_or(Confidence::Exact);
    Container {
        id: ElementId::container(place, name),
        name: s(name),
        kind,
        root: root.map(s),
        technology: technology.iter().map(|t| s(t)).collect(),
        image: None,
        product: None,
        ports: Vec::new(),
        command: None,
        config: Vec::new(),
        entrypoints: Vec::new(),
        evidence,
        confidence,
        note: None,
    }
}

fn field(name: &str, ty: &str, primary: bool, refers: Option<(&ElementId, &str)>) -> Field {
    Field {
        name: s(name),
        ty: s(ty),
        primary,
        unique: name == "email",
        nullable: false,
        references: refers.map(|(entity, field)| FieldRef {
            entity: entity.clone(),
            field: s(field),
        }),
        evidence: None,
    }
}

fn component(
    dir: &str,
    name: &str,
    layer: Option<&str>,
    containers: &[&ElementId],
    line: u32,
) -> Component {
    Component {
        id: ElementId::component_package(dir),
        name: s(name),
        kind: ComponentKind::Package,
        root: s(dir),
        containers: containers.iter().map(|c| (*c).clone()).collect(),
        layer: layer.map(s),
        technology: vec![s("TypeScript")],
        evidence: vec![exact(
            &format!("{dir}/package.json"),
            line,
            1,
            "package name",
        )],
        confidence: Confidence::Exact,
    }
}

fn step(from: &ElementId, to: &ElementId, message: &str, kind: StepKind, line: u32) -> FlowStep {
    FlowStep {
        from: from.clone(),
        to: to.clone(),
        message: s(message),
        kind,
        evidence: vec![exact(DEPLOY, line, 1, message)],
    }
}

/// The demo repository's model (canonical: every list sorted, as discovery returns it).
pub fn demo_model() -> ArchModel {
    let user = ElementId::actor("user");
    let dev = ElementId::actor("developer");
    let web_id = ElementId::container("apps/web", "web");
    let api_id = ElementId::container("services/api", "api");
    let worker_id = ElementId::container("services/worker", "worker");
    let db_id = ElementId::container(COMPOSE, "db");
    let redis_id = ElementId::container(COMPOSE, "redis");
    let mq_id = ElementId::container(COMPOSE, "mq");
    let s3 = ElementId::external_product("aws-s3");
    let stripe = ElementId::external_product("stripe");
    let sendgrid = ElementId::external_product("sendgrid");
    let deploy = ElementId::pipeline(DEPLOY);
    let ci = ElementId::pipeline(CI);
    let build_image = ElementId::job(DEPLOY, "build-image");
    let deploy_staging = ElementId::job(DEPLOY, "deploy-staging");
    let deploy_production = ElementId::job(DEPLOY, "deploy-production");
    let staging = ElementId::environment("staging");
    let production = ElementId::environment("production");
    let user_ent = ElementId::entity("services/api/prisma", "User");
    let order = ElementId::entity("services/api/prisma", "Order");
    let item = ElementId::entity("services/api/prisma", "OrderItem");
    let product = ElementId::entity("services/api/prisma", "Product");

    let mut web = container(
        "apps/web",
        "web",
        ContainerKind::WebApp,
        Some("apps/web"),
        &["Next.js", "React"],
        vec![
            exact(COMPOSE, 2, 4, "compose service \"web\""),
            exact("apps/web/package.json", 2, 1, "package name"),
            ev(
                "apps/web/package.json",
                9,
                1,
                "dependency next",
                Confidence::Heuristic,
            ),
        ],
    );
    web.confidence = Confidence::Exact;
    web.ports = vec![8080];
    web.config = vec![s("API_URL")];

    let mut api = container(
        "services/api",
        "api",
        ContainerKind::Api,
        Some("services/api"),
        &["Node.js", "Express"],
        vec![
            exact(COMPOSE, 6, 7, "compose service \"api\""),
            exact("services/api/package.json", 2, 1, "package name"),
            exact("services/api/Dockerfile", 1, 4, "image, port and command"),
        ],
    );
    api.ports = vec![3000];
    api.command = Some(s("node dist/server.js"));
    api.config = [
        "AMQP_URL",
        "DATABASE_URL",
        "REDIS_URL",
        "S3_BUCKET",
        "SENDGRID_API_KEY",
        "STRIPE_SECRET_KEY",
        "STRIPE_WEBHOOK_SECRET",
    ]
    .into_iter()
    .map(s)
    .collect();
    let route = |method: Option<&str>, path: &str, kind: EntrypointKind, line: u32, file: &str| {
        Entrypoint {
            kind,
            method: method.map(s),
            path: s(path),
            evidence: ev(file, line, 1, "route", Confidence::Heuristic),
        }
    };
    api.entrypoints = vec![
        route(
            Some("POST"),
            "/login",
            EntrypointKind::Http,
            8,
            "services/api/src/routes/auth.ts",
        ),
        route(
            Some("POST"),
            "/checkout",
            EntrypointKind::Http,
            14,
            "services/api/src/routes/orders.ts",
        ),
        route(
            Some("GET"),
            "/orders",
            EntrypointKind::Http,
            6,
            "services/api/src/routes/orders.ts",
        ),
        route(
            Some("POST"),
            "/webhooks/stripe",
            EntrypointKind::Webhook,
            8,
            "services/api/src/routes/webhooks.ts",
        ),
    ];

    let mut worker = container(
        "services/worker",
        "worker",
        ContainerKind::Worker,
        Some("services/worker"),
        &["Node.js", "BullMQ"],
        vec![
            exact(COMPOSE, 13, 6, "compose service \"worker\""),
            exact("services/worker/package.json", 2, 1, "package name"),
            ev(
                "services/worker/package.json",
                11,
                1,
                "dependency bullmq",
                Confidence::Heuristic,
            ),
        ],
    );
    // That it is a worker is inferred from its dependencies.
    worker.confidence = Confidence::Heuristic;
    worker.command = Some(s("node dist/index.js"));
    worker.config = ["AMQP_URL", "REDIS_URL", "S3_BUCKET"]
        .into_iter()
        .map(s)
        .collect();
    worker.entrypoints = vec![route(
        None,
        "order-events",
        EntrypointKind::QueueConsumer,
        5,
        "services/worker/src/index.ts",
    )];
    worker.note = Some(s("No health check was found for this service."));

    let store = |name: &str, kind: ContainerKind, image: &str, product: &str, line: u32| {
        let mut c = container(
            COMPOSE,
            name,
            kind,
            None,
            &[],
            vec![exact(
                COMPOSE,
                line,
                2,
                &format!("compose service \"{name}\", image {product}"),
            )],
        );
        c.image = Some(s(image));
        c.product = Some(s(product));
        c
    };
    let mut db = store(
        "db",
        ContainerKind::Database,
        "postgres:16",
        "postgresql",
        19,
    );
    db.name = s("PostgreSQL");
    let mut redis = store("redis", ContainerKind::Cache, "redis:7.4", "redis", 22);
    redis.name = s("Redis");
    let mut mq = store("mq", ContainerKind::Queue, "rabbitmq:4", "rabbitmq", 24);
    mq.name = s("RabbitMQ");

    let external = |id: &ElementId, name: &str, category: ExternalCategory, e: Evidence| External {
        id: id.clone(),
        name: s(name),
        category,
        product: Some(s(id.key())),
        confidence: e.confidence,
        evidence: vec![e],
        note: None,
    };
    let externals = vec![
        external(
            &s3,
            "Amazon S3",
            ExternalCategory::ObjectStorage,
            exact(
                "services/api/package.json",
                14,
                1,
                "dependency @aws-sdk/client-s3",
            ),
        ),
        external(
            &stripe,
            "Stripe",
            ExternalCategory::Payments,
            exact("services/api/package.json", 17, 1, "dependency stripe"),
        ),
        external(
            &sendgrid,
            "SendGrid",
            ExternalCategory::Email,
            exact(
                "services/api/package.json",
                15,
                1,
                "dependency @sendgrid/mail",
            ),
        ),
    ];

    let actors = vec![
        Actor {
            id: user.clone(),
            name: s("Customer"),
            kind: ActorKind::Person,
            evidence: Vec::new(),
            confidence: Confidence::Guess,
            note: Some(s(
                "A guess: a web app exists, so somebody uses it. No file names its users.",
            )),
        },
        Actor {
            id: dev.clone(),
            name: s("Developer"),
            kind: ActorKind::Developer,
            evidence: vec![exact(DEPLOY, 3, 3, "trigger: push of a tag, or by hand")],
            confidence: Confidence::Exact,
            note: None,
        },
    ];

    let mut relations = vec![
        rel(
            &user,
            &web_id,
            RelationKind::Uses,
            "uses",
            None,
            ev(
                "apps/web/package.json",
                2,
                1,
                "a web app",
                Confidence::Guess,
            ),
        ),
        rel(
            &web_id,
            &api_id,
            RelationKind::Calls,
            "HTTPS/JSON",
            Some("HTTPS"),
            exact(COMPOSE, 5, 1, "API_URL points at api"),
        ),
        rel(
            &api_id,
            &db_id,
            RelationKind::ReadsWrites,
            "SQL, Prisma",
            Some("SQL"),
            exact(SCHEMA, 5, 4, "datasource postgresql"),
        ),
        rel(
            &api_id,
            &redis_id,
            RelationKind::ReadsWrites,
            "sessions, jobs",
            None,
            exact(COMPOSE, 11, 1, "REDIS_URL"),
        ),
        rel(
            &api_id,
            &mq_id,
            RelationKind::Publishes,
            "order events",
            Some("AMQP"),
            exact("services/api/package.json", 12, 1, "dependency amqplib"),
        ),
        rel(
            &api_id,
            &s3,
            RelationKind::Calls,
            "uploads",
            None,
            exact(
                "services/api/package.json",
                14,
                1,
                "dependency @aws-sdk/client-s3",
            ),
        ),
        rel(
            &api_id,
            &stripe,
            RelationKind::Calls,
            "payments",
            Some("HTTPS"),
            exact("services/api/package.json", 17, 1, "dependency stripe"),
        ),
        rel(
            &stripe,
            &api_id,
            RelationKind::Webhook,
            "webhook POST /webhooks/stripe",
            None,
            ev(
                "services/api/src/routes/webhooks.ts",
                8,
                3,
                "webhook signature check",
                Confidence::Heuristic,
            ),
        ),
        rel(
            &api_id,
            &sendgrid,
            RelationKind::Sends,
            "receipts",
            None,
            exact(
                "services/api/package.json",
                15,
                1,
                "dependency @sendgrid/mail",
            ),
        ),
        rel(
            &worker_id,
            &redis_id,
            RelationKind::ReadsWrites,
            "queue thumbnails",
            None,
            exact(COMPOSE, 17, 1, "REDIS_URL"),
        ),
        rel(
            &worker_id,
            &db_id,
            RelationKind::ReadsWrites,
            "SQL, Prisma",
            Some("SQL"),
            exact(COMPOSE, 16, 1, "depends_on db"),
        ),
        rel(
            &worker_id,
            &mq_id,
            RelationKind::Consumes,
            "order events",
            Some("AMQP"),
            exact(COMPOSE, 16, 1, "depends_on mq"),
        ),
        rel(
            &worker_id,
            &s3,
            RelationKind::Calls,
            "thumbnails",
            None,
            ev(
                "services/worker/src/thumbnails.ts",
                3,
                1,
                "import of the S3 client",
                Confidence::Heuristic,
            ),
        ),
        rel(
            &dev,
            &deploy,
            RelationKind::Triggers,
            "push tag",
            None,
            exact(DEPLOY, 3, 2, "on push of a tag"),
        ),
    ];
    for target in [&web_id, &api_id, &worker_id] {
        relations.push(rel(
            &deploy,
            target,
            RelationKind::Deploys,
            "deploys",
            None,
            exact(DEPLOY, 20, 6, "deploy step"),
        ));
    }
    let mut refers = |from: &ElementId, to: &ElementId, label: &str, line: u32| {
        let mut r = rel(
            from,
            to,
            RelationKind::References,
            label,
            None,
            exact(SCHEMA, line, 1, &format!("relation {label}")),
        );
        r.cardinality = Some(s("n..1"));
        relations.push(r);
    };
    refers(&order, &user_ent, "user", 24);
    refers(&item, &order, "order", 33);
    refers(&item, &product, "product", 34);

    // Components: two layers and a tool without one.
    let types = ElementId::component_package("packages/types");
    let client = ElementId::component_package("packages/api-client");
    let dbpkg = ElementId::component_package("packages/db");
    let web_c = ElementId::component_package("apps/web");
    let api_c = ElementId::component_package("services/api");
    let worker_c = ElementId::component_package("services/worker");
    let test_utils = ElementId::component_package("tools/test-utils");
    let components = vec![
        component("apps/web", "web", Some("Apps"), &[&web_id], 2),
        component("services/api", "api", Some("Apps"), &[&api_id], 2),
        component("services/worker", "worker", Some("Apps"), &[&worker_id], 2),
        component(
            "packages/api-client",
            "api-client",
            Some("Shared"),
            &[&web_id],
            2,
        ),
        component(
            "packages/db",
            "db",
            Some("Shared"),
            &[&api_id, &worker_id],
            2,
        ),
        component(
            "packages/types",
            "types",
            Some("Shared"),
            &[&web_id, &api_id, &worker_id],
            2,
        ),
        component("tools/test-utils", "test-utils", None, &[&api_id], 2),
    ];
    let dep = |from: &ElementId, to: &ElementId, dir: &str, name: &str, line: u32| {
        rel(
            from,
            to,
            RelationKind::DependsOn,
            "depends on",
            None,
            exact(
                &format!("{dir}/package.json"),
                line,
                1,
                &format!("dependency {name}"),
            ),
        )
    };
    relations.push(dep(&web_c, &client, "apps/web", "@shop/api-client", 10));
    relations.push(dep(&web_c, &types, "apps/web", "@shop/types", 11));
    relations.push(dep(
        &client,
        &types,
        "packages/api-client",
        "@shop/types",
        6,
    ));
    relations.push(dep(&api_c, &dbpkg, "services/api", "@shop/db", 10));
    relations.push(dep(&api_c, &types, "services/api", "@shop/types", 11));
    relations.push(dep(&worker_c, &dbpkg, "services/worker", "@shop/db", 9));
    relations.push(dep(&dbpkg, &types, "packages/db", "@shop/types", 6));
    let mut dev_dep = dep(&api_c, &test_utils, "services/api", "@shop/test-utils", 20);
    dev_dep.id = ElementId::relation(&api_c, &test_utils, RelationKind::DependsOn, Some("dev"));
    dev_dep.label = s("dev");
    relations.push(dev_dep);

    let entity = |id: &ElementId, name: &str, fields: Vec<Field>, line: u32| Entity {
        id: id.clone(),
        name: s(name),
        source: EntitySource::Prisma,
        store: Some(db_id.clone()),
        fields,
        evidence: vec![exact(SCHEMA, line, 6, &format!("model {name}"))],
        confidence: Confidence::Exact,
    };
    let entities = vec![
        entity(
            &user_ent,
            "User",
            vec![
                field("id", "Int", true, None),
                field("email", "String", false, None),
                field("name", "String", false, None),
            ],
            10,
        ),
        entity(
            &order,
            "Order",
            vec![
                field("id", "Int", true, None),
                field("userId", "Int", false, Some((&user_ent, "id"))),
                field("total", "Decimal", false, None),
                field("status", "String", false, None),
            ],
            18,
        ),
        entity(
            &item,
            "OrderItem",
            vec![
                field("id", "Int", true, None),
                field("orderId", "Int", false, Some((&order, "id"))),
                field("productId", "Int", false, Some((&product, "id"))),
                field("quantity", "Int", false, None),
            ],
            28,
        ),
        entity(
            &product,
            "Product",
            vec![
                field("id", "Int", true, None),
                field("name", "String", false, None),
                field("price", "Decimal", false, None),
                field("sku", "String", false, None),
                field("stock", "Int", false, None),
                field("createdAt", "DateTime", false, None),
                field("updatedAt", "DateTime", false, None),
                field("archived", "Boolean", false, None),
            ],
            38,
        ),
    ];

    let deployment = |element: &ElementId, region: &str| Deployment {
        element: element.clone(),
        platform: Some(s("fly.io")),
        region: Some(s(region)),
        detail: None,
        evidence: vec![exact("fly.toml", 1, 2, "app and primary region")],
        confidence: Confidence::Exact,
    };
    let environments = vec![
        Environment {
            id: staging.clone(),
            name: s("staging"),
            kind: EnvKind::Staging,
            deployments: [&web_id, &api_id, &worker_id, &db_id, &redis_id, &mq_id]
                .into_iter()
                .map(|e| deployment(e, "ams"))
                .collect(),
            config: vec![s("DATABASE_URL")],
            evidence: vec![exact(DEPLOY, 18, 1, "environment staging")],
            confidence: Confidence::Exact,
            note: None,
        },
        Environment {
            id: production.clone(),
            name: s("production"),
            kind: EnvKind::Production,
            deployments: [&web_id, &api_id, &worker_id]
                .into_iter()
                .map(|e| deployment(e, "fra"))
                .collect(),
            config: vec![s("DATABASE_URL"), s("STRIPE_SECRET_KEY")],
            evidence: vec![exact(DEPLOY, 27, 1, "environment production")],
            confidence: Confidence::Exact,
            note: Some(s(
                "Approval rules of the environment production are kept on GitHub, not in these files.",
            )),
        },
    ];

    let job = |id: &ElementId, name: &str, kind: JobKind, needs: Vec<ElementId>, line: u32| Job {
        id: id.clone(),
        name: s(name),
        kind,
        needs,
        environment: None,
        gate: None,
        artifacts: Vec::new(),
        steps: Vec::new(),
        evidence: vec![exact(
            if id.as_str().contains("ci.yml") {
                CI
            } else {
                DEPLOY
            },
            line,
            5,
            &format!("job {name}"),
        )],
    };
    let mut build = job(&build_image, "build-image", JobKind::Build, Vec::new(), 8);
    build.artifacts = vec![s("ghcr.io/shop/api"), s("ghcr.io/shop/worker")];
    build.steps = vec![s("checkout"), s("docker build and push")];
    let mut to_staging = job(
        &deploy_staging,
        "deploy-staging",
        JobKind::Deploy,
        vec![build_image.clone()],
        14,
    );
    to_staging.environment = Some(staging.clone());
    let mut to_production = job(
        &deploy_production,
        "deploy-production",
        JobKind::Deploy,
        vec![deploy_staging.clone()],
        22,
    );
    to_production.environment = Some(production.clone());
    to_production.gate = Some(Gate::EnvironmentApproval);
    let lint = ElementId::job(CI, "lint");
    let test = ElementId::job(CI, "test");
    let ci_build = ElementId::job(CI, "build");
    let pipelines = vec![
        Pipeline {
            id: ci.clone(),
            name: s("CI"),
            system: PipelineSystem::GitHubActions,
            path: s(CI),
            triggers: vec![
                Trigger {
                    kind: TriggerKind::PullRequest,
                    detail: None,
                    evidence: exact(CI, 3, 1, "trigger: pull request"),
                },
                Trigger {
                    kind: TriggerKind::Push,
                    detail: Some(s("main")),
                    evidence: exact(CI, 4, 2, "trigger: push to main"),
                },
            ],
            jobs: vec![
                job(&lint, "lint", JobKind::Check, Vec::new(), 8),
                job(&test, "test", JobKind::Check, Vec::new(), 13),
                job(
                    &ci_build,
                    "build",
                    JobKind::Build,
                    vec![lint.clone(), test.clone()],
                    18,
                ),
            ],
            evidence: vec![exact(CI, 1, 5, "workflow \"CI\" and its triggers")],
            note: None,
        },
        Pipeline {
            id: deploy.clone(),
            name: s("Deploy"),
            system: PipelineSystem::GitHubActions,
            path: s(DEPLOY),
            triggers: vec![
                Trigger {
                    kind: TriggerKind::Tag,
                    detail: Some(s("v*")),
                    evidence: exact(DEPLOY, 3, 2, "trigger: push of a tag"),
                },
                Trigger {
                    kind: TriggerKind::Manual,
                    detail: None,
                    evidence: exact(DEPLOY, 5, 1, "trigger: by hand"),
                },
            ],
            jobs: vec![build, to_staging, to_production],
            evidence: vec![exact(DEPLOY, 1, 5, "workflow \"Deploy\" and its triggers")],
            note: None,
        },
    ];

    let flows = vec![Flow {
        id: ElementId::flow("deploy"),
        title: s("From a tag to production"),
        kind: FlowKind::Deploy,
        participants: vec![
            dev.clone(),
            deploy.clone(),
            build_image.clone(),
            deploy_staging.clone(),
            staging.clone(),
            deploy_production.clone(),
            production.clone(),
        ],
        steps: vec![
            step(&dev, &deploy, "push a tag v*", StepKind::Request, 3),
            step(
                &deploy,
                &build_image,
                "build and push the images",
                StepKind::Request,
                8,
            ),
            step(
                &build_image,
                &deploy_staging,
                "then deploy to staging",
                StepKind::Async,
                14,
            ),
            step(
                &deploy_staging,
                &staging,
                "deploy the images",
                StepKind::Request,
                18,
            ),
            step(
                &deploy_staging,
                &deploy_production,
                "then, after approval, deploy to production",
                StepKind::Async,
                22,
            ),
            step(
                &deploy_production,
                &production,
                "deploy the images",
                StepKind::Request,
                27,
            ),
        ],
        branches: Vec::new(),
        origin: Origin::Detected,
        confidence: Confidence::Exact,
        note: None,
    }];

    let config_key =
        |name: &str, secret: bool, used_by: &[&ElementId], hints: &[&ElementId]| ConfigKey {
            name: s(name),
            secret,
            used_by: used_by.iter().map(|e| (*e).clone()).collect(),
            hints: hints.iter().map(|e| (*e).clone()).collect(),
            evidence: Vec::new(),
        };
    let mut config = vec![
        config_key("AMQP_URL", false, &[&api_id, &worker_id], &[&mq_id]),
        config_key("API_URL", false, &[&web_id], &[&api_id]),
        config_key("DATABASE_URL", false, &[&api_id], &[&db_id]),
        config_key("REDIS_URL", false, &[&api_id, &worker_id], &[&redis_id]),
        config_key("S3_BUCKET", false, &[&api_id, &worker_id], &[&s3]),
        config_key("SENDGRID_API_KEY", true, &[&api_id], &[&sendgrid]),
        config_key("STRIPE_SECRET_KEY", true, &[&api_id], &[&stripe]),
        config_key("STRIPE_WEBHOOK_SECRET", true, &[&api_id], &[&stripe]),
    ];
    // Each name is a line of the env file, in the order of the list.
    for (line, key) in (1..).zip(config.iter_mut()) {
        key.evidence = vec![exact(
            ENV_EXAMPLE,
            line,
            1,
            &format!("environment name {}", key.name),
        )];
    }

    let notes = vec![
        Note {
            kind: NoteKind::Missing,
            text: s(
                "STRIPE_WEBHOOK_SECRET is read by api; no place that registers the webhook was found.",
            ),
            about: vec![
                stripe.clone(),
                ElementId::config_key("STRIPE_WEBHOOK_SECRET"),
            ],
            evidence: Vec::new(),
        },
        Note {
            kind: NoteKind::Ambiguity,
            text: s("Approximate: that worker is a worker is inferred from its dependencies."),
            about: vec![worker_id.clone()],
            evidence: Vec::new(),
        },
        Note {
            kind: NoteKind::Missing,
            text: s("Where production's data stores run is not stated in this repository."),
            about: vec![production.clone()],
            evidence: Vec::new(),
        },
    ];

    let mut model = ArchModel {
        detectors: 1,
        system: System {
            id: ElementId::system(),
            name: s("shop"),
            description: Some(s("An online shop: a web app, its API and a worker.")),
            evidence: vec![exact("package.json", 2, 1, "package name")],
        },
        actors,
        externals,
        containers: vec![web, api, worker, db, redis, mq],
        components,
        layers: vec![s("Apps"), s("Shared")],
        entities,
        relations,
        environments,
        pipelines,
        flows,
        config,
        notes,
        coverage: Coverage {
            detectors: [
                "compose",
                "dockerfile",
                "env",
                "externals",
                "github-actions",
                "npm",
                "prisma",
            ]
            .into_iter()
            .map(s)
            .collect(),
            files_listed: 1_804,
            files_read: 212,
            bytes_read: 1_900_000,
            cuts: Vec::new(),
            not_found: vec![s("Kubernetes manifests"), s("Terraform")],
        },
    };
    gitaverse_arch_model::canonicalize(&mut model);
    model
}

/// A step of a demo flow from Claude, citing `lines` lines of `path` from `start`.
fn cited(
    from: &ElementId,
    to: &ElementId,
    message: &str,
    kind: StepKind,
    (path, start, lines): (&str, u32, u32),
) -> FlowStep {
    FlowStep {
        from: from.clone(),
        to: to.clone(),
        message: s(message),
        kind,
        evidence: vec![exact(path, start, lines, message)],
    }
}

/// The flows the demo "finds with Claude" without a bridge call (nothing is sent): a checkout
/// with a failure branch and the order emails with a retry branch, over the parts of
/// [`demo_model`].
pub fn demo_flows() -> super::ArchFlows {
    const ORDERS: &str = "services/api/src/routes/orders.ts";
    const WORKER: &str = "services/worker/src/index.ts";
    let user = ElementId::actor("user");
    let web = ElementId::container("apps/web", "web");
    let api = ElementId::container("services/api", "api");
    let worker = ElementId::container("services/worker", "worker");
    let db = ElementId::container(COMPOSE, "db");
    let redis = ElementId::container(COMPOSE, "redis");
    let mq = ElementId::container(COMPOSE, "mq");
    let stripe = ElementId::external_product("stripe");
    let sendgrid = ElementId::external_product("sendgrid");
    let checkout = Flow {
        id: ElementId::flow("checkout"),
        title: s("Checkout"),
        kind: FlowKind::Payment,
        participants: vec![
            user.clone(),
            web.clone(),
            api.clone(),
            db.clone(),
            stripe.clone(),
            mq.clone(),
        ],
        steps: vec![
            cited(
                &user,
                &web,
                "place the order",
                StepKind::Request,
                (ORDERS, 13, 1),
            ),
            cited(
                &web,
                &api,
                "POST /checkout",
                StepKind::Request,
                (ORDERS, 14, 1),
            ),
            cited(
                &api,
                &db,
                "store the order",
                StepKind::Store,
                (ORDERS, 15, 1),
            ),
            cited(
                &api,
                &stripe,
                "create the payment",
                StepKind::Request,
                (ORDERS, 15, 1),
            ),
            cited(
                &api,
                &mq,
                "queue order.paid",
                StepKind::Publish,
                (ORDERS, 10, 2),
            ),
            cited(
                &api,
                &web,
                "201 with the new order",
                StepKind::Response,
                (ORDERS, 16, 1),
            ),
            cited(
                &web,
                &user,
                "show the confirmation",
                StepKind::Response,
                (ORDERS, 12, 1),
            ),
        ],
        branches: vec![super::FlowBranch {
            after_step: 3,
            kind: super::BranchKind::Failure,
            condition: s("payment fails"),
            steps: vec![
                cited(
                    &api,
                    &db,
                    "mark the order failed",
                    StepKind::Store,
                    (ORDERS, 15, 1),
                ),
                cited(
                    &api,
                    &web,
                    "402 payment failed",
                    StepKind::Response,
                    (ORDERS, 16, 1),
                ),
            ],
            evidence: vec![exact(ORDERS, 14, 4, "checkout handler")],
        }],
        origin: Origin::Model,
        confidence: Confidence::Heuristic,
        note: None,
    };
    let emails = Flow {
        id: ElementId::flow("order-emails"),
        title: s("Order emails"),
        kind: FlowKind::BackgroundJob,
        participants: vec![
            mq.clone(),
            worker.clone(),
            db.clone(),
            sendgrid.clone(),
            redis.clone(),
        ],
        steps: vec![
            cited(
                &mq,
                &worker,
                "deliver order-events",
                StepKind::Consume,
                (WORKER, 5, 1),
            ),
            cited(
                &worker,
                &db,
                "read the order",
                StepKind::Request,
                (WORKER, 3, 1),
            ),
            cited(
                &worker,
                &sendgrid,
                "send the receipt",
                StepKind::Request,
                (WORKER, 3, 1),
            ),
            cited(
                &worker,
                &redis,
                "note the email as sent",
                StepKind::Store,
                (WORKER, 2, 1),
            ),
        ],
        branches: vec![super::FlowBranch {
            after_step: 2,
            kind: super::BranchKind::Retry,
            condition: s("3 times"),
            steps: vec![cited(
                &worker,
                &sendgrid,
                "send again after a back-off",
                StepKind::Request,
                (WORKER, 5, 1),
            )],
            evidence: vec![exact(WORKER, 5, 1, "queue worker")],
        }],
        origin: Origin::Model,
        confidence: Confidence::Heuristic,
        note: None,
    };
    super::ArchFlows {
        flows: vec![checkout, emails],
        descriptions: Vec::new(),
        dropped: super::FlowsDropped {
            steps: 3,
            flows: 0,
            descriptions: 0,
        },
        notes: Vec::new(),
        usage: crate::analysis::Usage {
            input: 18_400,
            output: 2_100,
            cache_creation: 0,
            cache_read: 0,
        },
        cost_usd: Some(0.21),
        cost_reported: true,
        served_model: s(crate::analysis::DEFAULT_MODEL),
        backend: crate::analysis::Backend::ClaudeCode,
        result_key: s("demo-flows"),
    }
}

/// The demo's queue, which HEAD's model lacks: it is not committed yet.
fn demo_mq() -> ElementId {
    ElementId::container(COMPOSE, "mq")
}

/// The demo's worker.
fn demo_worker() -> ElementId {
    ElementId::container("services/worker", "worker")
}

/// `model` without the container `id` and the relations that touch it.
fn without(mut model: ArchModel, id: &ElementId) -> ArchModel {
    model.containers.retain(|c| &c.id != id);
    model.relations.retain(|r| &r.from != id && &r.to != id);
    model
}

/// The demo's model 30 days back: without the worker and the queue (new since), with the
/// cache's older image (changed since), and with Mailgun, which the shop no longer uses
/// (removed since). Other parts that name the worker are as they are now, so that only these
/// four parts differ.
pub fn demo_baseline() -> ArchModel {
    let mut m = without(without(demo_model(), &demo_worker()), &demo_mq());
    let redis = ElementId::container(COMPOSE, "redis");
    for c in m.containers.iter_mut().filter(|c| c.id == redis) {
        c.image = Some(s("redis:7.2"));
    }
    let api = ElementId::container("services/api", "api");
    let mailgun = ElementId::external_product("mailgun");
    let used = exact("services/api/package.json", 15, 1, "dependency mailgun.js");
    m.externals.push(External {
        id: mailgun.clone(),
        name: s("Mailgun"),
        category: ExternalCategory::Email,
        product: Some(s("mailgun")),
        confidence: Confidence::Exact,
        evidence: vec![used.clone()],
        note: None,
    });
    m.relations.push(rel(
        &api,
        &mailgun,
        RelationKind::Sends,
        "email",
        Some("HTTPS"),
        used,
    ));
    gitaverse_arch_model::canonicalize(&mut m);
    m
}

/// The demo's model at HEAD: the queue is in the files but not committed yet.
pub fn demo_head_model() -> ArchModel {
    let mut m = without(demo_model(), &demo_mq());
    gitaverse_arch_model::canonicalize(&mut m);
    m
}

/// A demo commit `ms` milliseconds before `now_ms`.
fn demo_commit(n: u8, now_ms: i64, ms: i64, summary: &str) -> ArchCommit {
    ArchCommit {
        oid: format!("{n:02x}{}", "c0ffee5".repeat(6))
            .chars()
            .take(40)
            .collect(),
        time_ms: now_ms - ms,
        summary: summary.to_owned(),
    }
}

/// The commits the demo's Since menu offers at `now_ms`: HEAD an hour ago, 10 and 50 commits
/// back, 7 and 30 days back (the history is not 90 days old) and two tags.
pub fn demo_baselines(now_ms: i64) -> ArchBaselines {
    let hour = DAY_MS / 24;
    ArchBaselines {
        head: Some(demo_commit(1, now_ms, hour, "Queue order events")),
        commits_ago: [
            (
                10,
                demo_commit(10, now_ms, 6 * DAY_MS, "Retry failed payments"),
            ),
            (50, demo_commit(50, now_ms, 40 * DAY_MS, "First deploy")),
        ]
        .into_iter()
        .collect(),
        days_ago: [
            (7, demo_commit(7, now_ms, 8 * DAY_MS, "Add order history")),
            (
                30,
                demo_commit(30, now_ms, 31 * DAY_MS, "Send email with Mailgun"),
            ),
        ]
        .into_iter()
        .collect(),
        tags: vec![
            ArchTag {
                name: "v1.2.0".to_owned(),
                commit: demo_commit(12, now_ms, 12 * DAY_MS, "Release 1.2.0"),
            },
            ArchTag {
                name: "v1.1.0".to_owned(),
                commit: demo_commit(11, now_ms, 45 * DAY_MS, "Release 1.1.0"),
            },
        ],
    }
}

/// The ages of the demo's young parts at `now_ms`: the test helpers added today (fresh), the
/// worker 3 days ago (this week), Amazon S3 between 12 and 20 days ago (this month: a range
/// takes the step of its older end) and Stripe 45 days ago (this quarter). The queue has no
/// entry: HEAD's model lacks it, so it is not committed yet.
pub fn demo_ages(now_ms: i64) -> ArchAges {
    let head = demo_commit(1, now_ms, DAY_MS / 24, "Queue order events");
    let exact_at = |n: u8, ms: i64| {
        let c = demo_commit(n, now_ms, ms, "");
        ArchFirstSeen {
            by_oid: c.oid,
            by_ms: c.time_ms,
            after_oid: Some(demo_commit(n + 1, now_ms, ms + DAY_MS / 48, "").oid),
            after_ms: Some(c.time_ms - DAY_MS / 48),
            exact: true,
        }
    };
    let newer = demo_commit(20, now_ms, 12 * DAY_MS, "");
    let older = demo_commit(21, now_ms, 20 * DAY_MS, "");
    let mut parts = BTreeMap::new();
    parts.insert(
        ElementId::component_package("tools/test-utils"),
        exact_at(2, 4 * DAY_MS / 24),
    );
    parts.insert(demo_worker(), exact_at(3, 3 * DAY_MS));
    parts.insert(
        ElementId::external_product("aws-s3"),
        ArchFirstSeen {
            by_oid: newer.oid,
            by_ms: newer.time_ms,
            after_oid: Some(older.oid),
            after_ms: Some(older.time_ms),
            exact: false,
        },
    );
    parts.insert(
        ElementId::external_product("stripe"),
        exact_at(45, 45 * DAY_MS),
    );
    ArchAges {
        head: head.oid,
        parts,
        cut: false,
    }
}

/// The commits that removed the demo's removed parts, as `architecture.removals` would answer
/// for the baseline `base` and the parts `ids`: Mailgun and its link from the api went in one
/// commit five days ago ("Drop Mailgun: Stripe sends the receipts"), newer than every baseline
/// the demo's Since menu offers but HEAD. Parts the demo's baseline does not hold are not
/// answered.
pub fn demo_removals(base: &str, ids: &[ElementId], now_ms: i64) -> ArchRemovals {
    let by = demo_commit(
        5,
        now_ms,
        5 * DAY_MS,
        "Drop Mailgun: Stripe sends the receipts",
    );
    let last = demo_commit(6, now_ms, 5 * DAY_MS + DAY_MS / 48, "");
    let mailgun = ElementId::external_product("mailgun");
    let gone: Vec<ElementId> = std::iter::once(mailgun.clone())
        .chain(
            demo_baseline()
                .relations
                .iter()
                .filter(|r| r.to == mailgun || r.from == mailgun)
                .map(|r| r.id.clone()),
        )
        .collect();
    let parts = ids
        .iter()
        .filter(|id| gone.contains(id))
        .map(|id| {
            (
                id.clone(),
                ArchRemovedBy {
                    by_oid: by.oid.clone(),
                    by_summary: by.summary.clone(),
                    last_oid: last.oid.clone(),
                    exact: true,
                },
            )
        })
        .collect();
    ArchRemovals {
        base: base.to_owned(),
        parts,
    }
}

#[cfg(test)]
#[path = "demo_tests.rs"]
mod tests;
