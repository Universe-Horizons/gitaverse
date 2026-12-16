//! Unit tests of assembly on hand-built facts.

use std::sync::Arc;

use gitaverse_arch_model::{
    ActorKind, ArchModel, Confidence, ContainerKind, DepFact, DepKind, DeployableFact, Ecosystem,
    ElementId, EntityFact, EntitySource, EntrypointFact, EntrypointKind, Evidence,
    ExternalCategory, Facts, FieldFact, HostingFact, ImageFact, JobFact, JobKind, LineSpan,
    PackageFact, PipelineFact, PipelineSystem, RelationKind, ServiceFact, StepFact, Trigger,
    TriggerKind, UseFact, UseVia, validate,
};
use gitaverse_change_map::LayerMap;

use super::{NOTE_MANAGED, NOTE_ONLY_CONFIG, NOTE_WHERE_IT_RUNS, assemble};
use crate::DiscoverOptions;

fn ev(path: &str, line: u32) -> Evidence {
    Evidence {
        path: Arc::from(path),
        lines: Some(LineSpan {
            start: line,
            lines: 1,
        }),
        matched: Arc::from(format!("line {line}")),
        detector: Arc::from("test"),
        confidence: Confidence::Exact,
    }
}

fn package(root: &str, name: &str) -> PackageFact {
    let manifest = if root.is_empty() {
        "package.json".to_owned()
    } else {
        format!("{root}/package.json")
    };
    PackageFact {
        ecosystem: Ecosystem::Npm,
        name: Arc::from(name),
        root: Arc::from(root),
        manifest: Arc::from(manifest.as_str()),
        workspace_root: false,
        deps: Vec::new(),
        technology: vec![Arc::from("Node.js")],
        evidence: ev(&manifest, 2),
    }
}

fn dep(name: &str, member_root: &str, path: &str) -> DepFact {
    DepFact {
        name: Arc::from(name),
        kind: DepKind::Normal,
        member_root: Some(Arc::from(member_root)),
        evidence: ev(path, 9),
    }
}

fn deployable(root: &str, name: &str, kind: ContainerKind) -> DeployableFact {
    DeployableFact {
        root: Arc::from(root),
        name: Arc::from(name),
        kind,
        kind_confidence: Confidence::Heuristic,
        technology: vec![Arc::from("Node.js")],
        command: Some(Arc::from("node main.js")),
        ports: Vec::new(),
        evidence: ev(&format!("{root}/package.json"), 6),
    }
}

fn service(file: &str, name: &str) -> ServiceFact {
    ServiceFact {
        definition: Arc::from("compose"),
        file: Arc::from(file),
        variant: None,
        name: Arc::from(name),
        build_context: None,
        dockerfile: None,
        image: None,
        ports: Vec::new(),
        depends_on: Vec::new(),
        env_names: Vec::new(),
        command: None,
        replicas: None,
        schedule: None,
        evidence: ev(file, 2),
    }
}

fn building(file: &str, name: &str, ctx: &str) -> ServiceFact {
    ServiceFact {
        build_context: Some(Arc::from(ctx)),
        ..service(file, name)
    }
}

fn running(file: &str, name: &str, image: &str) -> ServiceFact {
    ServiceFact {
        image: Some(Arc::from(image)),
        ..service(file, name)
    }
}

fn variant(mut s: ServiceFact, v: &str) -> ServiceFact {
    s.variant = Some(Arc::from(v));
    s.evidence = ev(&s.file, 7);
    s
}

fn image(root: &str, ports: &[u16]) -> ImageFact {
    ImageFact {
        dockerfile: Arc::from(format!("{root}/Dockerfile")),
        root: Arc::from(root),
        base_images: vec![Arc::from("node:22")],
        ports: ports.to_vec(),
        command: Some(Arc::from("node dist/main.js")),
        env_names: Vec::new(),
        evidence: ev(&format!("{root}/Dockerfile"), 1),
    }
}

fn use_of(product: &str, path: &str, via: UseVia, category: ExternalCategory) -> UseFact {
    let mut evidence = ev(path, 3);
    evidence.confidence = match via {
        UseVia::EnvName => Confidence::Guess,
        UseVia::Import => Confidence::Heuristic,
        _ => Confidence::Exact,
    };
    UseFact {
        product: Some(Arc::from(product)),
        host: None,
        name: Arc::from(product),
        category,
        via,
        relation: RelationKind::Calls,
        label: Arc::from("HTTPS"),
        evidence,
    }
}

fn build(facts: Facts) -> ArchModel {
    let model = assemble(facts, &DiscoverOptions::default()).expect("a valid model");
    validate(&model).expect("validates");
    model
}

fn ids<T>(items: &[T], id: impl Fn(&T) -> &ElementId) -> Vec<String> {
    items.iter().map(|x| id(x).to_string()).collect()
}

fn container_ids(m: &ArchModel) -> Vec<String> {
    ids(&m.containers, |c| &c.id)
}

#[test]
fn a_manifest_a_dockerfile_and_a_compose_service_in_one_directory_are_one_container() {
    let facts = Facts {
        packages: vec![package("services/api", "@shop/api")],
        deployables: vec![deployable("services/api", "@shop/api", ContainerKind::Api)],
        images: vec![image("services/api", &[3000])],
        services: vec![ServiceFact {
            ports: vec![3000],
            ..building("docker-compose.yml", "backend", "services/api")
        }],
        ..Facts::default()
    };
    let m = build(facts);
    assert_eq!(container_ids(&m), ["ctr:services/api#api"]);
    let c = &m.containers[0];
    assert_eq!(&*c.name, "api");
    assert_eq!(c.kind, ContainerKind::Api);
    assert_eq!(c.ports, [3000]);
    assert_eq!(
        c.evidence.len(),
        3,
        "the manifest, the Dockerfile and the service"
    );
    assert!(m.notes.is_empty(), "no conflict: {:?}", m.notes);
}

#[test]
fn two_sources_with_different_ports_give_a_conflict_note() {
    let m = build(Facts {
        deployables: vec![deployable("services/api", "api", ContainerKind::Api)],
        images: vec![image("services/api", &[3000])],
        services: vec![ServiceFact {
            ports: vec![8080],
            ..building("docker-compose.yml", "api", "services/api")
        }],
        ..Facts::default()
    });
    assert_eq!(m.notes.len(), 1);
    assert!(
        m.notes[0].text.contains("different ports for api"),
        "{:?}",
        m.notes
    );
}

#[test]
fn a_directory_with_two_binaries_gives_two_containers() {
    let facts = Facts {
        deployables: vec![
            deployable("crates/x", "x", ContainerKind::Cli),
            deployable("crates/x", "x-helper", ContainerKind::Tool),
        ],
        ..Facts::default()
    };
    let m = build(facts);
    assert_eq!(
        container_ids(&m),
        ["ctr:crates/x#x", "ctr:crates/x#x-helper"]
    );
}

#[test]
fn a_compose_service_named_after_none_of_the_deployables_is_a_container_of_its_own() {
    let facts = Facts {
        deployables: vec![
            deployable("apps/x", "x", ContainerKind::Api),
            deployable("apps/x", "y", ContainerKind::Worker),
        ],
        services: vec![
            building("docker-compose.yml", "z", "apps/x"),
            building("docker-compose.yml", "y", "apps/x"),
        ],
        ..Facts::default()
    };
    let m = build(facts);
    assert_eq!(
        container_ids(&m),
        ["ctr:apps/x#x", "ctr:apps/x#y", "ctr:apps/x#z"]
    );
    let y = m.containers.iter().find(|c| &*c.name == "y").unwrap();
    assert_eq!(
        y.kind,
        ContainerKind::Worker,
        "y is the deployable, described"
    );
    assert_eq!(y.evidence.len(), 2);
}

#[test]
fn a_variant_service_named_after_a_base_service_is_a_deployment_and_never_a_container() {
    for overlay in [
        running("docker-compose.prod.yml", "api", "ghcr.io/acme/api:1"),
        building("docker-compose.prod.yml", "api", "services/api"),
    ] {
        let facts = Facts {
            deployables: vec![deployable("services/api", "@shop/api", ContainerKind::Api)],
            services: vec![
                ServiceFact {
                    ports: vec![3000],
                    ..building("docker-compose.yml", "api", "services/api")
                },
                ServiceFact {
                    ports: vec![8080],
                    command: Some(Arc::from("node other.js")),
                    ..variant(overlay.clone(), "production")
                },
            ],
            ..Facts::default()
        };
        let m = build(facts);
        assert_eq!(container_ids(&m), ["ctr:services/api#api"], "{overlay:?}");
        let c = &m.containers[0];
        assert_eq!(c.image, None, "the container keeps its own image");
        assert_eq!(c.ports, [3000], "and its own ports");
        assert_eq!(
            c.command.as_deref(),
            Some("node main.js"),
            "and its command"
        );
        let prod = m
            .environments
            .iter()
            .find(|e| e.id.as_str() == "env:production")
            .expect("the variant's environment");
        assert_eq!(prod.deployments.len(), 1);
        let d = &prod.deployments[0];
        assert_eq!(d.element.as_str(), "ctr:services/api#api");
        assert_eq!(d.confidence, Confidence::Exact);
        assert_eq!(d.detail, overlay.image);
    }
}

#[test]
fn an_image_only_variant_service_joins_the_one_container_of_its_name() {
    let facts = Facts {
        deployables: vec![deployable(
            "services/worker",
            "@shop/worker",
            ContainerKind::Worker,
        )],
        services: vec![variant(
            running("deploy/compose.prod.yml", "worker", "ghcr.io/acme/worker"),
            "production",
        )],
        ..Facts::default()
    };
    let m = build(facts);
    assert_eq!(container_ids(&m), ["ctr:services/worker#worker"]);
    let d = &m.environments[0].deployments[0];
    assert_eq!(d.element.as_str(), "ctr:services/worker#worker");
    assert_eq!(d.confidence, Confidence::Heuristic, "a match by name alone");
    assert_eq!(d.detail.as_deref(), Some("ghcr.io/acme/worker"));
}

#[test]
fn an_image_only_variant_service_without_one_container_of_its_name_is_its_own() {
    // No container of that name.
    let m = build(Facts {
        deployables: vec![deployable("services/api", "api", ContainerKind::Api)],
        services: vec![variant(
            running("docker-compose.prod.yml", "proxy", "nginx:1"),
            "production",
        )],
        ..Facts::default()
    });
    assert_eq!(
        container_ids(&m),
        ["ctr:compose#proxy", "ctr:services/api#api"]
    );
    // Two containers of that name.
    let m = build(Facts {
        deployables: vec![
            deployable("a/api", "api", ContainerKind::Api),
            deployable("b/api", "api", ContainerKind::Api),
        ],
        services: vec![variant(
            running("docker-compose.prod.yml", "api", "acme/api"),
            "production",
        )],
        ..Facts::default()
    });
    assert_eq!(
        container_ids(&m),
        ["ctr:a/api#api", "ctr:b/api#api", "ctr:compose#api"]
    );
    let prod = &m.environments[0];
    assert_eq!(prod.deployments[0].element.as_str(), "ctr:compose#api");
}

#[test]
fn an_image_only_data_store_is_a_container_that_code_using_the_product_points_at() {
    let pg = use_of(
        "postgresql",
        "services/api/package.json",
        UseVia::Dependency,
        ExternalCategory::Database,
    );
    let facts = Facts {
        deployables: vec![deployable("services/api", "api", ContainerKind::Api)],
        services: vec![running("docker-compose.yml", "db", "postgres:16")],
        uses: vec![pg.clone()],
        ..Facts::default()
    };
    let m = build(facts);
    assert_eq!(
        container_ids(&m),
        ["ctr:compose#db", "ctr:services/api#api"]
    );
    let db = &m.containers[0];
    assert_eq!(db.kind, ContainerKind::Database);
    assert_eq!(db.product.as_deref(), Some("postgresql"));
    assert_eq!(db.image.as_deref(), Some("postgres:16"));
    assert_eq!(m.externals, []);
    assert_eq!(
        ids(&m.relations, |r| &r.id),
        ["rel:ctr:services/api#api->ctr:compose#db#calls"]
    );

    // Without the service, the product is an external system.
    let m = build(Facts {
        deployables: vec![deployable("services/api", "api", ContainerKind::Api)],
        uses: vec![pg],
        ..Facts::default()
    });
    assert_eq!(ids(&m.externals, |e| &e.id), ["ext:postgresql"]);
    assert_eq!(
        ids(&m.relations, |r| &r.id),
        ["rel:ctr:services/api#api->ext:postgresql#calls"]
    );
}

#[test]
fn an_external_known_only_by_configuration_names_is_a_guess_with_its_note() {
    let facts = Facts {
        deployables: vec![deployable("services/api", "api", ContainerKind::Api)],
        uses: vec![
            use_of(
                "stripe",
                "services/api/src/pay.ts",
                UseVia::EnvName,
                ExternalCategory::Payments,
            ),
            use_of(
                "sendgrid",
                "services/api/src/mail.ts",
                UseVia::EnvName,
                ExternalCategory::Email,
            ),
            use_of(
                "sendgrid",
                "services/api/src/mail.ts",
                UseVia::Import,
                ExternalCategory::Email,
            ),
        ],
        ..Facts::default()
    };
    let m = build(facts);
    let stripe = m.externals.iter().find(|e| &*e.name == "stripe").unwrap();
    assert_eq!(stripe.confidence, Confidence::Guess);
    assert_eq!(stripe.note.as_deref(), Some(NOTE_ONLY_CONFIG));
    let sendgrid = m.externals.iter().find(|e| &*e.name == "sendgrid").unwrap();
    assert_eq!(sendgrid.confidence, Confidence::Heuristic);
    assert_eq!(sendgrid.note, None);
}

#[test]
fn a_container_without_a_deployment_says_where_it_runs_is_not_stated() {
    let m = build(Facts {
        deployables: vec![deployable("crates/cli", "cli", ContainerKind::Cli)],
        services: vec![running("docker-compose.yml", "redis", "redis:7")],
        ..Facts::default()
    });
    let cli = m.containers.iter().find(|c| &*c.name == "cli").unwrap();
    assert_eq!(cli.note.as_deref(), Some(NOTE_WHERE_IT_RUNS));
    let redis = m.containers.iter().find(|c| &*c.name == "redis").unwrap();
    assert_eq!(redis.note, None, "compose places it in local");
    assert_eq!(redis.kind, ContainerKind::Cache);
}

fn trigger(kind: TriggerKind, line: u32) -> Trigger {
    Trigger {
        kind,
        detail: None,
        evidence: ev(".github/workflows/ci.yml", line),
    }
}

fn job(key: &str, needs: &[&str], environment: Option<&str>, steps: Vec<StepFact>) -> JobFact {
    JobFact {
        key: Arc::from(key),
        name: Arc::from(key),
        needs: needs.iter().map(|n| Arc::from(*n)).collect(),
        environment: environment.map(Arc::from),
        manual: false,
        steps,
        evidence: ev(".github/workflows/ci.yml", 10),
    }
}

fn pipeline(path: &str, triggers: Vec<Trigger>, jobs: Vec<JobFact>) -> PipelineFact {
    PipelineFact {
        system: PipelineSystem::GitHubActions,
        path: Arc::from(path),
        name: Arc::from("CI"),
        triggers,
        jobs,
        evidence: ev(path, 1),
    }
}

#[test]
fn each_trigger_kind_brings_its_actor() {
    let cases = [
        (TriggerKind::Push, Some(ActorKind::Developer)),
        (TriggerKind::PullRequest, Some(ActorKind::Developer)),
        (TriggerKind::Tag, Some(ActorKind::Developer)),
        (TriggerKind::Manual, Some(ActorKind::Operator)),
        (TriggerKind::Schedule, Some(ActorKind::Scheduler)),
        (TriggerKind::WorkflowCall, None),
    ];
    for (kind, actor) in cases {
        let m = build(Facts {
            pipelines: vec![pipeline(
                ".github/workflows/ci.yml",
                vec![trigger(kind, 3)],
                vec![job("test", &[], None, Vec::new())],
            )],
            ..Facts::default()
        });
        let kinds: Vec<ActorKind> = m.actors.iter().map(|a| a.kind).collect();
        assert_eq!(kinds, actor.into_iter().collect::<Vec<_>>(), "{kind:?}");
        if actor.is_some() {
            assert_eq!(m.relations.len(), 1);
            assert_eq!(m.relations[0].kind, RelationKind::Triggers);
        }
    }
}

#[test]
fn a_web_app_or_an_http_api_brings_a_user_who_is_a_guess() {
    let m = build(Facts {
        deployables: vec![deployable("apps/web", "web", ContainerKind::WebApp)],
        ..Facts::default()
    });
    assert_eq!(ids(&m.actors, |a| &a.id), ["act:user"]);
    assert_eq!(m.actors[0].confidence, Confidence::Guess);
    assert!(m.actors[0].note.is_some());
    assert_eq!(m.relations[0].confidence, Confidence::Guess);
    // An API without HTTP entry points brings none.
    let m = build(Facts {
        deployables: vec![deployable("apps/api", "api", ContainerKind::Api)],
        ..Facts::default()
    });
    assert_eq!(m.actors, []);
}

#[test]
fn a_pipeline_that_deploys_gives_the_deploy_flow() {
    let publish = StepFact {
        kind: JobKind::Publish,
        text: Arc::from("docker/build-push-action"),
        artifact: Some(Arc::from("ghcr.io/acme/api:1")),
        evidence: ev(".github/workflows/deploy.yml", 12),
    };
    let m = build(Facts {
        pipelines: vec![pipeline(
            ".github/workflows/deploy.yml",
            vec![trigger(TriggerKind::Push, 3)],
            vec![
                job("build", &[], None, vec![publish]),
                job("prod", &["stage", "missing-job"], Some("prod"), Vec::new()),
                job("stage", &["build"], Some("staging"), Vec::new()),
            ],
        )],
        ..Facts::default()
    });
    assert_eq!(
        ids(&m.environments, |e| &e.id),
        ["env:production", "env:staging"]
    );
    let p = &m.pipelines[0];
    let prod = p.jobs.iter().find(|j| &*j.name == "prod").unwrap();
    assert_eq!(prod.kind, JobKind::Deploy);
    assert_eq!(
        ids(&prod.needs, |n| n),
        ["job:.github/workflows/deploy.yml#stage"],
        "a need that names no job is dropped"
    );
    assert_eq!(m.flows.len(), 1);
    let f = &m.flows[0];
    assert_eq!(f.id.as_str(), "flow:deploy/.github/workflows/deploy.yml");
    let steps: Vec<(String, String)> = f
        .steps
        .iter()
        .map(|s| (s.from.to_string(), s.to.to_string()))
        .collect();
    let expected = [
        ("act:developer", "job:.github/workflows/deploy.yml#build"),
        (
            "job:.github/workflows/deploy.yml#build",
            "job:.github/workflows/deploy.yml#stage",
        ),
        ("job:.github/workflows/deploy.yml#stage", "env:staging"),
        (
            "job:.github/workflows/deploy.yml#stage",
            "job:.github/workflows/deploy.yml#prod",
        ),
        ("job:.github/workflows/deploy.yml#prod", "env:production"),
    ]
    .map(|(a, b)| (a.to_owned(), b.to_owned()));
    assert_eq!(steps, expected);
    // The published image's registry, with the job that pushes it.
    assert_eq!(
        ids(&m.externals, |e| &e.id),
        ["ext:github-container-registry"]
    );
    assert!(m.relations.iter().any(|r| r.kind == RelationKind::Builds
        && r.from.as_str() == "job:.github/workflows/deploy.yml#build"
        && &*r.label == "pushes image"));
}

#[test]
fn dangling_inputs_never_panic_and_still_validate() {
    let mut api = package("services/api", "@shop/api");
    api.deps = vec![
        dep(
            "@shop/missing",
            "packages/missing",
            "services/api/package.json",
        ),
        dep("@shop/api", "services/api", "services/api/package.json"),
    ];
    let facts = Facts {
        packages: vec![api],
        services: vec![ServiceFact {
            depends_on: vec![Arc::from("nowhere"), Arc::from("api")],
            ..building("docker-compose.yml", "api", "services/api")
        }],
        uses: vec![UseFact {
            product: None,
            host: None,
            ..use_of("x", "outside/file.ts", UseVia::Url, ExternalCategory::Other)
        }],
        entities: vec![EntityFact {
            schema_root: Arc::from("db"),
            source: EntitySource::Sql,
            name: Arc::from("Order"),
            provider: Some(Arc::from("nothing-known")),
            fields: vec![FieldFact {
                name: Arc::from("userId"),
                ty: Arc::from("INTEGER"),
                primary: false,
                unique: false,
                nullable: false,
                references: Some((Arc::from("User"), Arc::from("id"))),
                evidence: ev("db/1.sql", 2),
            }],
            evidence: ev("db/1.sql", 1),
        }],
        entrypoints: vec![EntrypointFact {
            kind: EntrypointKind::Webhook,
            method: Some(Arc::from("POST")),
            path: Arc::from("/hook"),
            vendor: Some(Arc::from("unknown-vendor")),
            evidence: ev("nowhere/hook.ts", 4),
        }],
        hosting: vec![HostingFact {
            platform: Arc::from("Fly.io"),
            region: None,
            root: Arc::from("gone"),
            environment: None,
            evidence: ev("gone/fly.toml", 1),
        }],
        ..Facts::default()
    };
    let m = build(facts);
    assert_eq!(m.entities[0].store, None);
    assert_eq!(m.entities[0].fields[0].references, None);
    assert!(m.relations.is_empty(), "{:?}", m.relations);
}

#[test]
fn facts_in_any_order_give_the_same_model() {
    let mut facts = Facts {
        deployables: vec![
            deployable("a", "a", ContainerKind::Api),
            deployable("b", "b", ContainerKind::Worker),
        ],
        services: vec![
            running("docker-compose.yml", "db", "postgres:16"),
            building("docker-compose.yml", "a", "a"),
        ],
        uses: vec![
            use_of(
                "stripe",
                "a/x.ts",
                UseVia::Import,
                ExternalCategory::Payments,
            ),
            use_of(
                "stripe",
                "b/x.ts",
                UseVia::Import,
                ExternalCategory::Payments,
            ),
        ],
        ..Facts::default()
    };
    let one = build(facts.clone());
    facts.deployables.reverse();
    facts.services.reverse();
    facts.uses.reverse();
    assert_eq!(build(facts), one);
}

#[test]
fn a_layer_map_places_the_packages_it_matches_and_no_others() {
    let facts = Facts {
        packages: vec![
            package("apps/web", "web"),
            package("apps/api", "api"),
            package("libs/ui", "ui"),
            package("tools/x", "x"),
        ],
        ..Facts::default()
    };
    let spec = vec![
        ("Front".to_owned(), vec!["apps/web/**".to_owned()]),
        ("Shared".to_owned(), vec!["libs/**".to_owned()]),
        ("Unused".to_owned(), vec!["nothing/**".to_owned()]),
    ];
    let options = DiscoverOptions {
        layers: Some(LayerMap::from_spec(&spec).unwrap()),
        ..DiscoverOptions::default()
    };
    let m = assemble(facts.clone(), &options).unwrap();
    let layer = |root: &str| {
        m.components
            .iter()
            .find(|c| &*c.root == root)
            .and_then(|c| c.layer.as_deref().map(str::to_owned))
    };
    assert_eq!(layer("apps/web").as_deref(), Some("Front"));
    assert_eq!(layer("libs/ui").as_deref(), Some("Shared"));
    assert_eq!(layer("apps/api"), None);
    assert_eq!(layer("tools/x"), None);
    assert_eq!(m.layers, [Arc::from("Front"), Arc::from("Shared")]);

    // Without a map, the top directories, by name.
    let m = build(facts);
    assert_eq!(
        m.layers,
        [Arc::from("apps/"), Arc::from("libs/"), Arc::from("tools/")]
    );
}

#[test]
fn the_system_is_named_after_the_root_package_else_the_folder() {
    let named = |packages: Vec<PackageFact>, root_name: Option<&str>| {
        let options = DiscoverOptions {
            root_name: root_name.map(str::to_owned),
            ..DiscoverOptions::default()
        };
        assemble(
            Facts {
                packages,
                ..Facts::default()
            },
            &options,
        )
        .unwrap()
        .system
        .name
        .to_string()
    };
    assert_eq!(named(vec![package("", "shop")], Some("v3")), "shop");
    assert_eq!(named(vec![package("a", "a")], Some("folder")), "folder");
    assert_eq!(named(Vec::new(), None), "system");
}

#[test]
fn a_low_element_limit_cuts_each_kind_and_keeps_the_model_valid() {
    let facts = Facts {
        deployables: vec![
            deployable("a", "a", ContainerKind::Api),
            deployable("b", "b", ContainerKind::Api),
            deployable("c", "c", ContainerKind::Api),
        ],
        uses: vec![
            use_of(
                "stripe",
                "c/x.ts",
                UseVia::Import,
                ExternalCategory::Payments,
            ),
            use_of(
                "sendgrid",
                "a/x.ts",
                UseVia::Import,
                ExternalCategory::Email,
            ),
        ],
        ..Facts::default()
    };
    let options = DiscoverOptions {
        max_elements: 1,
        ..DiscoverOptions::default()
    };
    let m = assemble(facts, &options).unwrap();
    validate(&m).unwrap();
    assert_eq!(container_ids(&m), ["ctr:a#a"]);
    assert_eq!(ids(&m.externals, |e| &e.id), ["ext:sendgrid"]);
    assert_eq!(
        ids(&m.relations, |r| &r.id),
        ["rel:ctr:a#a->ext:sendgrid#calls"]
    );
    let details: Vec<&str> = m.coverage.cuts.iter().map(|c| &*c.detail).collect();
    assert!(
        details
            .iter()
            .any(|d| d.starts_with("containers: 1 is the limit (2 were")),
        "{details:?}"
    );
    assert!(
        details
            .iter()
            .any(|d| d.starts_with("external systems: 1 is the limit (1 was")),
        "{details:?}"
    );
}

/// A shop whose library `packages/lib` the API uses through `packages/core` and the worker
/// directly, and an orphan library nothing depends on.
fn programs_and_libraries(uses: Vec<UseFact>) -> Facts {
    let mut api = package("services/api", "@shop/api");
    api.deps = vec![dep(
        "@shop/core",
        "packages/core",
        "services/api/package.json",
    )];
    let mut core = package("packages/core", "@shop/core");
    core.deps = vec![dep(
        "@shop/lib",
        "packages/lib",
        "packages/core/package.json",
    )];
    let mut worker = package("services/worker", "@shop/worker");
    worker.deps = vec![dep(
        "@shop/lib",
        "packages/lib",
        "services/worker/package.json",
    )];
    Facts {
        packages: vec![
            api,
            core,
            worker,
            package("packages/lib", "@shop/lib"),
            package("packages/orphan", "@shop/orphan"),
        ],
        deployables: vec![
            deployable("services/api", "@shop/api", ContainerKind::Api),
            deployable("services/worker", "@shop/worker", ContainerKind::Worker),
        ],
        uses,
        ..Facts::default()
    }
}

/// The relation from `from` to `to`, if any.
fn relation<'m>(
    m: &'m ArchModel,
    from: &str,
    to: &str,
) -> Option<&'m gitaverse_arch_model::Relation> {
    m.relations
        .iter()
        .find(|r| r.from.as_str() == from && r.to.as_str() == to)
}

#[test]
fn a_programs_relation_to_what_its_packages_use_is_inferred() {
    let lib_use = use_of(
        "stripe",
        "packages/lib/src/pay.ts",
        UseVia::Dependency,
        ExternalCategory::Payments,
    );
    let m = build(programs_and_libraries(vec![lib_use.clone()]));
    let own = relation(&m, "cmp:packages/lib", "ext:stripe").expect("the component's own relation");
    assert_eq!(own.confidence, Confidence::Exact);
    assert_eq!(own.evidence, std::slice::from_ref(&lib_use.evidence));
    for program in ["ctr:services/api#api", "ctr:services/worker#worker"] {
        let r = relation(&m, program, "ext:stripe").expect(program);
        assert_eq!(r.kind, RelationKind::Calls, "{program}");
        assert_eq!(&*r.label, "HTTPS", "{program}");
        assert_eq!(r.evidence, own.evidence, "{program}: the same evidence");
        assert_eq!(
            r.confidence,
            Confidence::Heuristic,
            "{program}: Exact gives Heuristic"
        );
    }
    // The package in between uses nothing itself.
    assert!(relation(&m, "cmp:packages/core", "ext:stripe").is_none());
}

#[test]
fn guess_evidence_lifted_to_a_program_stays_a_guess() {
    let m = build(programs_and_libraries(vec![use_of(
        "stripe",
        "packages/lib/src/env.ts",
        UseVia::EnvName,
        ExternalCategory::Payments,
    )]));
    for from in [
        "cmp:packages/lib",
        "ctr:services/api#api",
        "ctr:services/worker#worker",
    ] {
        let r = relation(&m, from, "ext:stripe").expect(from);
        assert_eq!(r.confidence, Confidence::Guess, "{from}");
    }
}

#[test]
fn a_program_that_also_uses_the_system_itself_keeps_the_confidence_of_its_own_evidence() {
    let lib_use = use_of(
        "stripe",
        "packages/lib/src/pay.ts",
        UseVia::Dependency,
        ExternalCategory::Payments,
    );
    let api_use = use_of(
        "stripe",
        "services/api/src/checkout.ts",
        UseVia::Dependency,
        ExternalCategory::Payments,
    );
    let m = build(programs_and_libraries(vec![
        lib_use.clone(),
        api_use.clone(),
    ]));
    let api = relation(&m, "ctr:services/api#api", "ext:stripe").expect("the API's relation");
    let mut both = vec![lib_use.evidence.clone(), api_use.evidence.clone()];
    both.sort();
    let mut got = api.evidence.clone();
    got.sort();
    assert_eq!(got, both);
    assert_eq!(
        api.confidence,
        Confidence::Exact,
        "its own evidence is Exact"
    );
    let worker = relation(&m, "ctr:services/worker#worker", "ext:stripe").expect("the worker's");
    assert_eq!(worker.evidence, [lib_use.evidence]);
    assert_eq!(worker.confidence, Confidence::Heuristic);
}

#[test]
fn a_library_no_program_depends_on_gives_no_program_a_relation() {
    let m = build(programs_and_libraries(vec![use_of(
        "sendgrid",
        "packages/orphan/src/mail.ts",
        UseVia::Import,
        ExternalCategory::Email,
    )]));
    let to: Vec<&str> = m
        .relations
        .iter()
        .filter(|r| r.to.as_str() == "ext:sendgrid")
        .map(|r| r.from.as_str())
        .collect();
    assert_eq!(to, ["cmp:packages/orphan"]);
}

#[test]
fn lifted_relations_never_run_from_an_element_to_itself_and_ignore_the_order_of_the_facts() {
    let mut facts = programs_and_libraries(vec![
        use_of(
            "stripe",
            "packages/lib/src/pay.ts",
            UseVia::Dependency,
            ExternalCategory::Payments,
        ),
        use_of(
            "stripe",
            "services/api/src/checkout.ts",
            UseVia::Import,
            ExternalCategory::Payments,
        ),
        use_of(
            "postgresql",
            "packages/lib/src/db.ts",
            UseVia::Import,
            ExternalCategory::Database,
        ),
        use_of(
            "postgresql",
            "packages/core/src/db.ts",
            UseVia::EnvName,
            ExternalCategory::Database,
        ),
    ]);
    facts.services = vec![running("docker-compose.yml", "db", "postgres:16")];
    let one = build(facts.clone());
    assert!(
        one.relations.iter().all(|r| r.from != r.to),
        "{:?}",
        one.relations
    );
    // The data store container is the target of the lifted use, from both programs.
    for program in ["ctr:services/api#api", "ctr:services/worker#worker"] {
        let r = relation(&one, program, "ctr:compose#db").expect(program);
        assert_eq!(r.confidence, Confidence::Heuristic, "{program}");
    }
    facts.packages.reverse();
    facts.deployables.reverse();
    facts.uses.reverse();
    for p in &mut facts.packages {
        p.deps.reverse();
    }
    assert_eq!(build(facts), one);
}

// ------------------------------------------------------------------------------- wave 5

/// An entity fact with one key field.
fn entity(root: &str, source: EntitySource, name: &str, path: &str) -> EntityFact {
    EntityFact {
        schema_root: Arc::from(root),
        source,
        name: Arc::from(name),
        provider: None,
        fields: vec![FieldFact {
            name: Arc::from(if source == EntitySource::Sql {
                "id"
            } else {
                "key"
            }),
            ty: Arc::from("INTEGER"),
            primary: true,
            unique: true,
            nullable: false,
            references: None,
            evidence: ev(path, 2),
        }],
        evidence: ev(path, 1),
    }
}

fn entity_ids(m: &ArchModel) -> Vec<String> {
    ids(&m.entities, |e| &e.id)
}

#[test]
fn an_orm_entity_and_the_migration_of_its_package_are_one_entity() {
    let m = build(Facts {
        packages: vec![package("services/api", "api")],
        entities: vec![
            entity(
                "services/api",
                EntitySource::SqlAlchemy,
                "orders",
                "services/api/app/models.py",
            ),
            entity(
                "services/api/migrations",
                EntitySource::Sql,
                "ORDERS",
                "services/api/migrations/001_init.sql",
            ),
        ],
        ..Facts::default()
    });
    assert_eq!(entity_ids(&m), ["ent:services/api#orders"]);
    let e = &m.entities[0];
    assert_eq!(&*e.name, "orders", "the ORM fact's name");
    assert_eq!(e.source, EntitySource::SqlAlchemy);
    assert_eq!(
        e.fields.iter().map(|f| &*f.name).collect::<Vec<_>>(),
        ["key"],
        "the ORM fact's fields"
    );
    let paths: Vec<&str> = e.evidence.iter().map(|x| &*x.path).collect();
    assert_eq!(
        paths,
        [
            "services/api/app/models.py",
            "services/api/migrations/001_init.sql"
        ]
    );
}

#[test]
fn a_migrations_folder_at_the_root_joins_the_orm_entity_of_a_package() {
    let order_events = EntityFact {
        fields: vec![FieldFact {
            name: Arc::from("order_id"),
            ty: Arc::from("INTEGER"),
            primary: false,
            unique: false,
            nullable: false,
            references: Some((Arc::from("orders"), Arc::from("id"))),
            evidence: ev("migrations/001_init.sql", 9),
        }],
        ..entity(
            "migrations",
            EntitySource::Sql,
            "order_events",
            "migrations/001_init.sql",
        )
    };
    let m = build(Facts {
        packages: vec![package("services/api", "api")],
        entities: vec![
            entity(
                "services/api",
                EntitySource::Django,
                "orders",
                "services/api/shop/models.py",
            ),
            entity(
                "migrations",
                EntitySource::Sql,
                "orders",
                "migrations/001_init.sql",
            ),
            order_events,
        ],
        ..Facts::default()
    });
    assert_eq!(
        entity_ids(&m),
        ["ent:migrations#order_events", "ent:services/api#orders"]
    );
    // The table that stays SQL-only follows the migration to the joined entity.
    let events = &m.entities[0];
    assert_eq!(
        events.fields[0]
            .references
            .as_ref()
            .map(|r| r.entity.as_str()),
        Some("ent:services/api#orders")
    );
    assert_eq!(
        ids(&m.relations, |r| &r.id),
        ["rel:ent:migrations#order_events->ent:services/api#orders#references#order_id"]
    );
    assert_eq!(m.entities[1].evidence.len(), 2);
}

#[test]
fn a_migration_of_another_package_joins_nothing() {
    let m = build(Facts {
        packages: vec![
            package("services/api", "api"),
            package("services/billing", "billing"),
        ],
        entities: vec![
            entity(
                "services/api",
                EntitySource::TypeOrm,
                "orders",
                "services/api/src/order.entity.ts",
            ),
            entity(
                "services/billing/migrations",
                EntitySource::Sql,
                "orders",
                "services/billing/migrations/001.sql",
            ),
        ],
        ..Facts::default()
    });
    assert_eq!(
        entity_ids(&m),
        [
            "ent:services/api#orders",
            "ent:services/billing/migrations#orders"
        ]
    );
}

#[test]
fn a_migration_that_two_orm_entities_could_own_joins_neither() {
    let m = build(Facts {
        packages: vec![package("services/a", "a"), package("services/b", "b")],
        entities: vec![
            entity(
                "services/a",
                EntitySource::SqlAlchemy,
                "orders",
                "services/a/models.py",
            ),
            entity(
                "services/b",
                EntitySource::SqlAlchemy,
                "Orders",
                "services/b/models.py",
            ),
            entity(
                "migrations",
                EntitySource::Sql,
                "orders",
                "migrations/001.sql",
            ),
        ],
        ..Facts::default()
    });
    assert_eq!(
        entity_ids(&m),
        [
            "ent:migrations#orders",
            "ent:services/a#orders",
            "ent:services/b#orders"
        ]
    );
    assert!(m.entities.iter().all(|e| e.evidence.len() == 1));
}

/// A use that infrastructure code declares, as W5-T8's detectors write it.
fn declared(product: &str, name: &str, category: ExternalCategory, path: &str) -> UseFact {
    let mut evidence = ev(path, 4);
    evidence.confidence = Confidence::Heuristic;
    UseFact {
        product: Some(Arc::from(product)),
        host: None,
        name: Arc::from(name),
        category,
        via: UseVia::Infrastructure,
        relation: RelationKind::ReadsWrites,
        label: Arc::from("SQL"),
        evidence,
    }
}

#[test]
fn an_infrastructure_use_makes_an_external_system_that_says_it_is_managed() {
    let m = build(Facts {
        deployables: vec![deployable("services/api", "api", ContainerKind::Api)],
        uses: vec![
            declared(
                "postgresql",
                "PostgreSQL",
                ExternalCategory::Database,
                "infra/main.tf",
            ),
            use_of(
                "stripe",
                "services/api/src/pay.ts",
                UseVia::Import,
                ExternalCategory::Payments,
            ),
        ],
        ..Facts::default()
    });
    let pg = m
        .externals
        .iter()
        .find(|e| e.id.as_str() == "ext:postgresql")
        .unwrap();
    assert_eq!(&*pg.name, "PostgreSQL");
    assert_eq!(pg.category, ExternalCategory::Database);
    assert_eq!(pg.note.as_deref(), Some(NOTE_MANAGED));
    assert_eq!(pg.confidence, Confidence::Heuristic);
    let stripe = m.externals.iter().find(|e| &*e.name == "stripe").unwrap();
    assert_eq!(stripe.note, None, "what code calls is not declared");
    // No part owns the Terraform file: a note says so.
    assert!(
        m.notes
            .iter()
            .any(|n| n.text.contains("Which part uses PostgreSQL is not clear")),
        "{:?}",
        m.notes
    );
}

#[test]
fn an_infrastructure_use_of_a_product_the_repository_runs_joins_its_container() {
    let m = build(Facts {
        deployables: vec![deployable("services/api", "api", ContainerKind::Api)],
        services: vec![running("docker-compose.yml", "db", "postgres:16")],
        uses: vec![declared(
            "postgresql",
            "PostgreSQL",
            ExternalCategory::Database,
            "services/api/infra/db.tf",
        )],
        ..Facts::default()
    });
    assert_eq!(m.externals, []);
    assert_eq!(
        ids(&m.relations, |r| &r.id),
        ["rel:ctr:services/api#api->ctr:compose#db#readsWrites"]
    );
    let db = m.containers.iter().find(|c| &*c.name == "db").unwrap();
    assert_eq!(db.note, None);
}

/// A Kubernetes workload as the detector writes it.
fn workload(file: &str, kind: &str, name: &str, image: &str) -> ServiceFact {
    let mut s = running(file, name, image);
    s.definition = Arc::from("k8s");
    s.evidence.matched = Arc::from(format!("{kind} {name}"));
    s
}

#[test]
fn kubernetes_workloads_are_containers_of_their_kind_in_the_environments_of_their_overlays() {
    let api = ServiceFact {
        ports: vec![8080],
        ..workload(
            "k8s/base/deployment.yaml",
            "Deployment",
            "api",
            "example/api:1",
        )
    };
    let cleanup = ServiceFact {
        schedule: Some(Arc::from("0 3 * * *")),
        ..workload(
            "k8s/base/cronjob.yaml",
            "CronJob",
            "cleanup",
            "example/cleanup:1",
        )
    };
    let migrate = workload("k8s/base/job.yaml", "Job", "migrate", "example/api:1");
    let agent = workload(
        "k8s/base/daemonset.yaml",
        "DaemonSet",
        "agent",
        "example/agent:1",
    );
    let mut staging = variant(
        workload(
            "k8s/overlays/staging/kustomization.yaml",
            "Deployment",
            "api",
            "example/api:staging",
        ),
        "staging",
    );
    staging.ports = vec![8080];
    let m = build(Facts {
        services: vec![api, cleanup, migrate, agent, staging],
        ..Facts::default()
    });
    let kind = |id: &str| {
        m.containers
            .iter()
            .find(|c| c.id.as_str() == id)
            .unwrap()
            .kind
    };
    assert_eq!(kind("ctr:k8s#api"), ContainerKind::Api);
    assert_eq!(kind("ctr:k8s#cleanup"), ContainerKind::Job);
    assert_eq!(kind("ctr:k8s#migrate"), ContainerKind::Job);
    assert_eq!(kind("ctr:k8s#agent"), ContainerKind::Worker);
    assert_eq!(m.containers.len(), 4, "the overlay makes no container");
    let env = m
        .environments
        .iter()
        .find(|e| e.id.as_str() == "env:staging")
        .unwrap();
    let d = &env.deployments[0];
    assert_eq!(d.element.as_str(), "ctr:k8s#api");
    assert_eq!(d.platform.as_deref(), Some("Kubernetes"));
    assert_eq!(d.detail.as_deref(), Some("example/api:staging"));
    assert_eq!(
        d.confidence,
        Confidence::Exact,
        "the overlay names its base"
    );
}

#[test]
fn a_cloudformation_function_is_a_function_on_aws_lambda() {
    let function = ServiceFact {
        definition: Arc::from("cloudformation"),
        ..building("sam/template.yaml", "ReceiptsFunction", "sam/receipts")
    };
    let m = build(Facts {
        services: vec![function],
        hosting: vec![HostingFact {
            platform: Arc::from("AWS Lambda"),
            region: None,
            root: Arc::from("sam/receipts"),
            environment: None,
            evidence: ev("sam/template.yaml", 2),
        }],
        ..Facts::default()
    });
    assert_eq!(container_ids(&m), ["ctr:sam/receipts#ReceiptsFunction"]);
    assert_eq!(m.containers[0].kind, ContainerKind::Function);
    let prod = &m.environments[0];
    assert_eq!(prod.id.as_str(), "env:production");
    assert_eq!(prod.deployments[0].platform.as_deref(), Some("AWS Lambda"));
}

#[test]
fn a_dockerfile_that_compose_builds_by_default_describes_the_programs_it_builds() {
    // Two programs of one package at the root, both built by compose from the root Dockerfile.
    let mut img = image("", &[8000]);
    img.dockerfile = Arc::from("Dockerfile");
    img.evidence = ev("Dockerfile", 1);
    let m = build(Facts {
        deployables: vec![
            deployable("", "web", ContainerKind::Api),
            deployable("", "worker", ContainerKind::Worker),
        ],
        services: vec![
            ServiceFact {
                ports: vec![8000],
                ..building("docker-compose.yml", "web", "")
            },
            building("docker-compose.yml", "worker", ""),
        ],
        images: vec![img],
        ..Facts::default()
    });
    assert_eq!(container_ids(&m), ["ctr:.#web", "ctr:.#worker"]);
    for c in &m.containers {
        assert!(
            c.evidence.iter().any(|e| &*e.path == "Dockerfile"),
            "{}: the Dockerfile is evidence",
            c.name
        );
    }
    let worker = m.containers.iter().find(|c| &*c.name == "worker").unwrap();
    assert_eq!(
        worker.ports,
        [] as [u16; 0],
        "an image built twice gives no ports"
    );
}

#[test]
fn a_dockerfile_beside_several_programs_describes_the_one_its_command_starts() {
    let mut img = image("", &[8080]);
    img.dockerfile = Arc::from("Dockerfile");
    img.evidence = ev("Dockerfile", 1);
    img.command = Some(Arc::from("/server"));
    let m = build(Facts {
        deployables: vec![
            deployable("", "server", ContainerKind::Api),
            deployable("", "cli", ContainerKind::Cli),
        ],
        images: vec![img],
        ..Facts::default()
    });
    assert_eq!(container_ids(&m), ["ctr:.#cli", "ctr:.#server"]);
    let server = m.containers.iter().find(|c| &*c.name == "server").unwrap();
    assert_eq!(server.ports, [8080]);
    assert!(server.evidence.iter().any(|e| &*e.path == "Dockerfile"));
}

#[test]
fn a_hosting_file_without_a_deployable_names_its_environment_in_the_note() {
    let hosted = |env: &str| HostingFact {
        platform: Arc::from("AWS ECS"),
        region: None,
        root: Arc::from("infra/modules/app"),
        environment: Some(Arc::from(env)),
        evidence: ev("infra/modules/app/main.tf", 20),
    };
    let m = build(Facts {
        hosting: vec![hosted("staging"), hosted("prod")],
        ..Facts::default()
    });
    let texts: Vec<&str> = m.notes.iter().map(|n| &*n.text).collect();
    assert_eq!(
        texts,
        [
            "infra/modules/app/main.tf deploys infra/modules/app to AWS ECS in production, where no deployable was found.",
            "infra/modules/app/main.tf deploys infra/modules/app to AWS ECS in staging, where no deployable was found.",
        ]
    );
}

/// The contract with the infrastructure detectors (W5-T8): every resource type they map gives a
/// use whose product the catalogue holds, under the catalogue's own name and category.
#[test]
fn every_infrastructure_use_names_a_product_of_the_catalogue() {
    use gitaverse_arch_model::{FileRole, SourceFile, TreeEntry};

    let terraform = r#"
provider "aws" {
  region = "eu-west-1"
}
resource "aws_db_instance" "pg" { engine = "postgres" }
resource "aws_db_instance" "maria" { engine = "mariadb" }
resource "aws_rds_cluster" "aurora" { engine = "aurora-mysql" }
resource "aws_elasticache_cluster" "cache" { engine = "memcached" }
resource "aws_elasticache_replication_group" "sessions" { engine = "redis" }
resource "aws_sqs_queue" "jobs" { name = "jobs" }
resource "aws_sns_topic" "events" { name = "events" }
resource "aws_s3_bucket" "uploads" { bucket = "uploads" }
resource "aws_dynamodb_table" "carts" { name = "carts" }
resource "google_sql_database_instance" "main" { database_version = "POSTGRES_16" }
resource "google_storage_bucket" "assets" { name = "assets" }
resource "google_redis_instance" "cache" { name = "cache" }
resource "azurerm_postgresql_server" "a" { name = "a" }
resource "azurerm_postgresql_flexible_server" "b" { name = "b" }
resource "azurerm_mysql_flexible_server" "c" { name = "c" }
resource "azurerm_mariadb_server" "d" { name = "d" }
resource "azurerm_redis_cache" "e" { name = "e" }
resource "azurerm_storage_account" "f" { name = "f" }
"#;
    let template = r"AWSTemplateFormatVersion: '2010-09-09'
Transform: AWS::Serverless-2016-10-31
Resources:
  Db:
    Type: AWS::RDS::DBInstance
    Properties:
      Engine: postgres
  Cluster:
    Type: AWS::RDS::DBCluster
    Properties:
      Engine: aurora-mysql
  Cache:
    Type: AWS::ElastiCache::CacheCluster
    Properties:
      Engine: memcached
  Sessions:
    Type: AWS::ElastiCache::ReplicationGroup
    Properties:
      Engine: redis
  Carts:
    Type: AWS::DynamoDB::Table
  Simple:
    Type: AWS::Serverless::SimpleTable
  Uploads:
    Type: AWS::S3::Bucket
  Jobs:
    Type: AWS::SQS::Queue
  Events:
    Type: AWS::SNS::Topic
";
    let files = [("infra/main.tf", terraform), ("template.yaml", template)];
    let tree: Vec<TreeEntry> = files
        .iter()
        .map(|(path, text)| TreeEntry {
            path: Arc::from(*path),
            size: u64::try_from(text.len()).ok(),
        })
        .collect();
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile {
            path: Arc::from(*path),
            role: gitaverse_arch_manifests::wanted(path, None)
                .map_or(FileRole::Deployment, |w| w.role),
            text: Arc::from(*text),
        })
        .collect();
    let facts = gitaverse_arch_manifests::detect(&tree, &sources);
    let declared: Vec<&UseFact> = facts
        .uses
        .iter()
        .filter(|u| u.via == UseVia::Infrastructure)
        .collect();
    let per_file = |path: &str| {
        declared
            .iter()
            .filter(|u| &*u.evidence.path == path)
            .count()
    };
    assert_eq!(
        per_file("infra/main.tf"),
        18,
        "every Terraform resource type"
    );
    assert_eq!(
        per_file("template.yaml"),
        9,
        "every CloudFormation resource type"
    );
    let mut products = std::collections::BTreeSet::new();
    for u in &declared {
        let id = u
            .product
            .as_deref()
            .expect("an infrastructure use names its product");
        let p = gitaverse_arch_code::product_by_id(id)
            .unwrap_or_else(|| panic!("the catalogue holds {id}"));
        assert_eq!(*p.name, *u.name, "{id}: the catalogue's name");
        assert_eq!(p.category, u.category, "{id}: the catalogue's category");
        assert_eq!(u.host, None, "{id}");
        products.insert(id);
    }
    assert_eq!(
        products.into_iter().collect::<Vec<_>>(),
        [
            "aws-dynamodb",
            "aws-s3",
            "aws-sns",
            "aws-sqs",
            "azure-blob-storage",
            "google-cloud-storage",
            "mariadb",
            "memcached",
            "mysql",
            "postgresql",
            "redis",
        ]
    );
}

#[test]
fn a_go_module_is_named_after_the_last_segment_of_its_path_which_the_description_keeps() {
    let go = |name: &str| PackageFact {
        ecosystem: Ecosystem::Go,
        manifest: Arc::from("go.mod"),
        evidence: ev("go.mod", 1),
        ..package("", name)
    };
    let m = build(Facts {
        packages: vec![go("github.com/example/go-mini")],
        ..Facts::default()
    });
    assert_eq!(&*m.system.name, "go-mini");
    assert_eq!(
        m.system.description.as_deref(),
        Some("Go module github.com/example/go-mini")
    );
    let names: Vec<&str> = m.components.iter().map(|c| &*c.name).collect();
    assert_eq!(names, ["go-mini"]);
    // A major-version suffix is not the name.
    let m = build(Facts {
        packages: vec![go("github.com/example/shop/v2")],
        ..Facts::default()
    });
    assert_eq!(&*m.system.name, "shop");
    // A module path of one segment, and a package of another ecosystem, stay as they are.
    let m = build(Facts {
        packages: vec![go("shop")],
        ..Facts::default()
    });
    assert_eq!(
        (&*m.system.name, m.system.description.as_deref()),
        ("shop", None)
    );
    let m = build(Facts {
        packages: vec![package("", "@shop/web")],
        ..Facts::default()
    });
    assert_eq!(
        (&*m.system.name, m.system.description.as_deref()),
        ("@shop/web", None)
    );
}

fn helm(name: &str, ports: &[u16]) -> ServiceFact {
    ServiceFact {
        definition: Arc::from("helm"),
        ports: ports.to_vec(),
        ..service("charts/reports/Chart.yaml", name)
    }
}

#[test]
fn a_helm_charts_workload_is_an_api_when_its_values_give_a_port_else_other_both_approximate() {
    let m = build(Facts {
        services: vec![helm("reports", &[]), {
            let mut s = helm("billing", &[8080]);
            s.file = Arc::from("charts/billing/Chart.yaml");
            s.evidence = ev("charts/billing/Chart.yaml", 2);
            s
        }],
        ..Facts::default()
    });
    let kind = |name: &str| {
        let c = m.containers.iter().find(|c| &*c.name == name).unwrap();
        (c.kind, c.confidence)
    };
    assert_eq!(
        kind("reports"),
        (ContainerKind::Other, Confidence::Heuristic)
    );
    assert_eq!(kind("billing"), (ContainerKind::Api, Confidence::Heuristic));
}

#[test]
fn a_helm_charts_data_store_dependency_is_an_inferred_link_from_its_workload() {
    let mut chart = helm("reports", &[]);
    chart.depends_on = vec![Arc::from("postgresql")];
    let mut store = helm("postgresql", &[]);
    store.image = Some(Arc::from("bitnami/postgresql"));
    store.evidence = ev("charts/reports/Chart.yaml", 8);
    let m = build(Facts {
        services: vec![chart, store],
        ..Facts::default()
    });
    let r = relation(&m, "ctr:helm#reports", "ctr:helm#postgresql").expect("a link");
    assert_eq!(r.confidence, Confidence::Heuristic);
    assert_eq!(&*r.label, "depends on");
    assert_eq!(
        r.evidence.first().and_then(|e| e.lines).map(|l| l.start),
        Some(8)
    );
    let db = m
        .containers
        .iter()
        .find(|c| &*c.name == "postgresql")
        .unwrap();
    assert_eq!(
        (db.kind, db.confidence),
        (ContainerKind::Database, Confidence::Exact)
    );
    // A compose `depends_on` stays exact.
    let mut api = running("docker-compose.yml", "api", "api:1");
    api.depends_on = vec![Arc::from("db")];
    let mut db = running("docker-compose.yml", "db", "postgres:16");
    db.evidence = ev("docker-compose.yml", 9);
    let m = build(Facts {
        services: vec![api, db],
        ..Facts::default()
    });
    let r = relation(&m, "ctr:compose#api", "ctr:compose#db").expect("a link");
    assert_eq!(r.confidence, Confidence::Exact);
}
