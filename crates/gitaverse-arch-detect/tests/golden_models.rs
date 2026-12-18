//! Golden models (G): `discover` over each fixture against `tests/golden/models/<fixture>.expected.json`
//! (`GOLDEN_RECORD=1` rewrites them; review the diff before committing), every model against
//! its fixture's hand-written `truth.json`, the ids of the shop's third version, what changed
//! from its first to its third version, and the layers.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests read fixture and golden files"
)]

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

use gitaverse_arch_model::{
    ArchModel, ContainerKind, ElementKind, EntitySource, Gate, RelationKind, Status, diff, validate,
};
use gitaverse_test_support::golden::{assert_json_matches, read_json};
use serde_json::Value;

use support::{FIXTURES, fixture_dir, fixture_model, golden, recording};

#[test]
fn every_fixture_matches_its_golden_model() {
    for (name, dir) in FIXTURES {
        let model = fixture_model(dir);
        validate(&model).unwrap();
        let path = golden("models").join(format!("{name}.expected.json"));
        if recording() {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut text = serde_json::to_string_pretty(&model).unwrap();
            text.push('\n');
            fs::write(&path, text).unwrap();
            continue;
        }
        assert_json_matches(name, &model, &read_json(&path));
    }
}

// ------------------------------------------------------------------------------- truth.json

fn strs(v: &Value) -> Vec<&str> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn field<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    v.get(key).and_then(Value::as_str)
}

/// Letters and digits only, lower case: `Fly.io` and `fly-io` are one platform.
fn squash(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The kinds a truth file's word covers: "service" is any program that serves or works in the
/// background, "web" a web app, "cli" a command-line program.
fn kind_matches(word: &str, kind: ContainerKind) -> bool {
    match word {
        "service" => matches!(
            kind,
            ContainerKind::Api
                | ContainerKind::Worker
                | ContainerKind::Job
                | ContainerKind::Function
                | ContainerKind::Proxy
        ),
        "web" => kind == ContainerKind::WebApp,
        "cli" => kind == ContainerKind::Cli,
        "tool" => kind == ContainerKind::Tool,
        "other" => kind == ContainerKind::Other,
        "database" => kind == ContainerKind::Database,
        other => panic!("truth kind {other} is not known to this test"),
    }
}

/// Technology a truth file names that the detectors of this wave do not report (the Cargo
/// detector records `axum` as an app framework but not `clap`, a command-line parser). Named
/// here so the gap is visible; remove an entry when a detector learns it.
const KNOWN_TECHNOLOGY_GAPS: [(&str, &str, &str); 1] = [("cargo-mini", "mini-cli", "clap")];

fn container_named<'m>(
    m: &'m ArchModel,
    name: &str,
) -> Option<&'m gitaverse_arch_model::Container> {
    m.containers.iter().find(|c| &*c.name == name)
}

fn check_truth(fixture: &str, m: &ArchModel, truth: &Value) {
    let ctx = |what: &str| format!("{fixture}: {what}");
    assert_eq!(
        Some(&*m.system.name),
        field(truth, "system"),
        "{}",
        ctx("system")
    );
    if let Some(description) = field(truth, "systemDescription") {
        assert_eq!(
            m.system.description.as_deref(),
            Some(description),
            "{}",
            ctx("system description")
        );
    }

    for c in truth["containers"].as_array().unwrap() {
        let name = field(c, "name").unwrap();
        let found = container_named(m, name).unwrap_or_else(|| panic!("{}", ctx(name)));
        assert!(
            kind_matches(field(c, "kind").unwrap(), found.kind),
            "{}: {:?}",
            ctx(name),
            found.kind
        );
        assert_eq!(found.root.as_deref(), field(c, "root"), "{}", ctx(name));
        for t in strs(&c["technology"]) {
            if KNOWN_TECHNOLOGY_GAPS.contains(&(fixture, name, t)) {
                continue;
            }
            assert!(
                found
                    .technology
                    .iter()
                    .any(|x| squash(x).trim_end_matches("js") == squash(t)),
                "{}: technology {t} in {:?}",
                ctx(name),
                found.technology
            );
        }
    }
    for key in ["libraries", "tools"] {
        for l in truth[key].as_array().into_iter().flatten() {
            let (name, root) = (field(l, "name").unwrap(), field(l, "root").unwrap());
            assert!(
                m.components
                    .iter()
                    .any(|c| &*c.name == name && &*c.root == root),
                "{}",
                ctx(&format!("component {name}"))
            );
            assert!(
                !m.containers.iter().any(|c| c.root.as_deref() == Some(root)),
                "{}",
                ctx(&format!("{name} is no container"))
            );
        }
    }
    for s in truth["dataStores"].as_array().unwrap() {
        let name = field(s, "name").unwrap();
        let found = container_named(m, name).unwrap_or_else(|| panic!("{}", ctx(name)));
        assert!(found.kind.is_data_store(), "{}", ctx(name));
        if let Some(kind) = field(s, "kind") {
            assert!(
                kind_matches(kind, found.kind),
                "{}: {:?}",
                ctx(name),
                found.kind
            );
        }
        assert_eq!(
            found.product.as_deref(),
            field(s, "product"),
            "{}",
            ctx(name)
        );
        assert_eq!(found.image.as_deref(), field(s, "image"), "{}", ctx(name));
    }
    let stores = m
        .containers
        .iter()
        .filter(|c| c.kind.is_data_store())
        .count();
    assert_eq!(
        stores,
        truth["dataStores"].as_array().unwrap().len(),
        "{}",
        ctx("no other data store")
    );

    // External systems: precision and recall of at least 0.9, and the link each names.
    let expected: BTreeSet<String> = truth["externals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| format!("ext:{}", field(e, "id").unwrap()))
        .collect();
    let found: BTreeSet<String> = m.externals.iter().map(|e| e.id.to_string()).collect();
    let both = expected.intersection(&found).count();
    #[expect(clippy::cast_precision_loss, reason = "small counts")]
    let ratio = |n: usize, d: usize| if d == 0 { 1.0 } else { n as f64 / d as f64 };
    assert!(
        ratio(both, found.len()) >= 0.9,
        "{}: {found:?}",
        ctx("precision")
    );
    assert!(
        ratio(both, expected.len()) >= 0.9,
        "{}: {found:?}",
        ctx("recall")
    );
    for e in truth["externals"].as_array().unwrap() {
        let to = format!("ext:{}", field(e, "id").unwrap());
        if e.get("managed").and_then(Value::as_bool) == Some(true) {
            let ext = m.externals.iter().find(|x| x.id.as_str() == to);
            assert!(
                ext.and_then(|x| x.note.as_deref())
                    .is_some_and(|n| n.contains("managed service")),
                "{}",
                ctx(&format!("{to} is managed"))
            );
        }
        if let Some(via) = field(e, "viaContainer") {
            let from = container_named(m, via).unwrap().id.to_string();
            assert!(
                m.relations
                    .iter()
                    .any(|r| r.from.as_str() == from && r.to.as_str() == to),
                "{}",
                ctx(&format!("{via} -> {to}"))
            );
        }
        if let Some(via) = field(e, "viaPipeline") {
            let prefix = format!("job:{via}#");
            assert!(
                m.relations
                    .iter()
                    .any(|r| r.from.as_str().starts_with(&prefix) && r.to.as_str() == to),
                "{}",
                ctx(&format!("{via} -> {to}"))
            );
        }
    }

    for name in strs(&truth["entities"]) {
        assert!(m.entities.iter().any(|e| &*e.name == name), "{}", ctx(name));
    }
    let envs: BTreeSet<&str> = m.environments.iter().map(|e| &*e.name).collect();
    let expected_envs: BTreeSet<&str> = truth["environments"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| field(e, "name"))
        .collect();
    assert_eq!(envs, expected_envs, "{}", ctx("environments"));
    for e in truth["environments"].as_array().unwrap() {
        let name = field(e, "name").unwrap();
        let env = m.environments.iter().find(|x| &*x.name == name).unwrap();
        let file = field(e, "file").unwrap();
        assert!(
            env.evidence.iter().any(|x| &*x.path == file),
            "{}",
            ctx(&format!("{name} proven by {file}"))
        );
        if let Some(platform) = field(e, "platform") {
            assert!(
                env.deployments
                    .iter()
                    .any(|d| d.platform.as_deref().map(squash) == Some(squash(platform))),
                "{}",
                ctx(&format!("{name} on {platform}"))
            );
        }
        if let Some(region) = field(e, "region") {
            assert!(
                env.deployments
                    .iter()
                    .any(|d| d.region.as_deref() == Some(region)),
                "{}",
                ctx(&format!("{name} in {region}"))
            );
        }
    }
    let pipes: BTreeSet<&str> = m.pipelines.iter().map(|p| &*p.path).collect();
    let expected_pipes: BTreeSet<&str> = truth["pipelines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| field(p, "path"))
        .collect();
    assert_eq!(pipes, expected_pipes, "{}", ctx("pipelines"));
    for p in truth["pipelines"].as_array().unwrap() {
        let path = field(p, "path").unwrap();
        let pipe = m.pipelines.iter().find(|x| &*x.path == path).unwrap();
        let jobs: BTreeSet<&str> = pipe.jobs.iter().map(|j| &*j.name).collect();
        assert_eq!(
            jobs,
            strs(&p["jobs"]).into_iter().collect(),
            "{}",
            ctx(path)
        );
        for (job, needs) in p["needs"].as_object().into_iter().flatten() {
            let j = pipe.jobs.iter().find(|x| &*x.name == job).unwrap();
            let got: Vec<String> = j.needs.iter().map(ToString::to_string).collect();
            let want: Vec<String> = strs(needs)
                .iter()
                .map(|n| format!("job:{path}#{n}"))
                .collect();
            assert_eq!(got, want, "{}", ctx(job));
        }
        for (job, env) in p["environments"].as_object().into_iter().flatten() {
            let j = pipe.jobs.iter().find(|x| &*x.name == job).unwrap();
            assert_eq!(
                j.environment.as_ref().map(ToString::to_string),
                Some(format!("env:{}", env.as_str().unwrap())),
                "{}",
                ctx(job)
            );
        }
    }
    for name in strs(&truth["configNames"]) {
        assert!(m.config.iter().any(|k| &*k.name == name), "{}", ctx(name));
    }
    for e in truth["dependencyEdges"].as_array().into_iter().flatten() {
        let (from, to) = (field(e, "from").unwrap(), field(e, "to").unwrap());
        let id = |name: &str| {
            m.components
                .iter()
                .find(|c| &*c.name == name)
                .map_or_else(|| panic!("{}", ctx(name)), |c| c.id.clone())
        };
        let (a, b) = (id(from), id(to));
        assert!(
            m.relations
                .iter()
                .any(|r| r.kind == RelationKind::DependsOn && r.from == a && r.to == b),
            "{}",
            ctx(&format!("{from} depends on {to}"))
        );
    }

    let must_not = &truth["mustNot"];
    for c in strs(&must_not["containers"]) {
        if c.starts_with("ctr:") {
            assert!(
                !m.containers.iter().any(|x| x.id.as_str() == c),
                "{}",
                ctx(c)
            );
        } else if let Some(name) = c.strip_prefix("root workspace package ") {
            assert!(container_named(m, name).is_none(), "{}", ctx(c));
            assert!(
                !m.containers.iter().any(|x| x.root.as_deref() == Some("")),
                "{}",
                ctx(c)
            );
        } else if c.contains('/') {
            assert!(
                !m.containers.iter().any(|x| x.root.as_deref() == Some(c)),
                "{}",
                ctx(c)
            );
        } else {
            assert!(container_named(m, c).is_none(), "{}", ctx(c));
        }
    }
    for e in strs(&must_not["externals"]) {
        let token = e.split(' ').next().unwrap();
        assert!(
            !m.externals.iter().any(|x| x.id.as_str().contains(token)
                || x.name.contains(token)
                || x.id.as_str() == format!("ext:{token}")),
            "{}",
            ctx(e)
        );
    }
    let json = serde_json::to_string(m).unwrap();
    for v in strs(&must_not["configValues"]) {
        assert!(!json.contains(v), "{}", ctx(v));
    }
    // A Secret's or a ConfigMap's name is where variables come from, never a config name.
    for n in strs(&must_not["configNames"]) {
        assert!(!m.config.iter().any(|k| &*k.name == n), "{}", ctx(n));
    }
}

#[test]
fn every_model_agrees_with_its_truth() {
    for (name, dir) in FIXTURES {
        let truth: Value = read_json(&fixture_dir(dir).join("truth.json"));
        check_truth(name, &fixture_model(dir), &truth);
    }
}

// ------------------------------------------------------------------------------- the shop

fn id_set<T>(items: &[T], id: impl Fn(&T) -> String) -> BTreeSet<String> {
    items.iter().map(id).collect()
}

#[test]
fn the_shop_v3_has_exactly_its_containers_systems_environments_and_pipelines() {
    let m = fixture_model("polyglot/v3");
    let set = |ids: &[&str]| ids.iter().map(|s| (*s).to_owned()).collect::<BTreeSet<_>>();
    assert_eq!(
        id_set(&m.containers, |c| c.id.to_string()),
        set(&[
            "ctr:services/api#api",
            "ctr:services/worker#worker",
            "ctr:compose#db",
            "ctr:compose#redis",
        ])
    );
    assert_eq!(
        id_set(&m.externals, |e| e.id.to_string()),
        set(&[
            "ext:stripe",
            "ext:sendgrid",
            "ext:github-container-registry"
        ])
    );
    assert_eq!(
        id_set(&m.environments, |e| e.id.to_string()),
        set(&["env:local", "env:staging", "env:production"])
    );
    assert_eq!(
        id_set(&m.pipelines, |p| p.id.to_string()),
        set(&[
            "pipe:.github/workflows/ci.yml",
            "pipe:.github/workflows/deploy.yml"
        ])
    );
    let prod = m
        .environments
        .iter()
        .find(|e| e.id.as_str() == "env:production")
        .unwrap();
    for (element, image) in [
        ("ctr:services/api#api", "ghcr.io/example/shop-api"),
        ("ctr:services/worker#worker", "ghcr.io/example/shop-worker"),
    ] {
        let d = prod
            .deployments
            .iter()
            .find(|d| d.element.as_str() == element)
            .unwrap_or_else(|| panic!("production places {element}"));
        assert_eq!(d.detail.as_deref(), Some(image));
        assert!(
            d.evidence
                .iter()
                .any(|e| &*e.path == "docker-compose.prod.yml"),
            "{element}"
        );
    }
}

#[test]
fn from_v1_to_v3_the_shop_grew_lost_and_changed_what_its_history_says() {
    let (v1, v3) = (fixture_model("polyglot/v1"), fixture_model("polyglot/v3"));
    let d = diff(&v1, &v3);
    let status = |id: &str| {
        d.changes
            .iter()
            .find(|(k, _)| k.as_str() == id)
            .map(|(_, c)| c.status)
    };
    for id in [
        "ctr:services/worker#worker",
        "ctr:compose#redis",
        "ext:sendgrid",
        "ext:stripe",
        "pipe:.github/workflows/deploy.yml",
        "env:staging",
        "env:production",
    ] {
        assert_eq!(status(id), Some(Status::New), "{id}");
    }
    let payment = v3.entities.iter().find(|e| &*e.name == "Payment").unwrap();
    assert_eq!(status(payment.id.as_str()), Some(Status::New));
    for id in ["ctr:services/mailer#mailer", "ext:smtp"] {
        assert_eq!(status(id), Some(Status::Removed), "{id}");
    }
    let db = d
        .changes
        .iter()
        .find(|(k, _)| k.as_str() == "ctr:compose#db")
        .unwrap()
        .1;
    assert_eq!(db.status, Status::Changed);
    let image = db.attrs.iter().find(|a| &*a.key == "image").unwrap();
    assert_eq!(image.before.as_deref(), Some("postgres:15"));
    assert_eq!(image.after.as_deref(), Some("postgres:16"));
    assert_eq!(db.kind, ElementKind::Container);
}

#[test]
fn layers_are_the_top_directories_without_a_usable_layer_map() {
    let layers = |dir: &str| -> Vec<Arc<str>> { fixture_model(dir).layers };
    assert_eq!(
        layers("polyglot/v3"),
        [Arc::from("packages/"), Arc::from("services/")]
    );
    assert_eq!(
        layers("pnpm-mini"),
        [Arc::from("apps/"), Arc::from("libs/")]
    );
    assert_eq!(layers("cargo-mini"), [Arc::from("crates/")]);
    let m = fixture_model("polyglot/v3");
    for c in &m.components {
        let top = format!("{}/", c.root.split('/').next().unwrap());
        assert_eq!(c.layer.as_deref(), Some(top.as_str()), "{}", c.id);
    }
}

// ------------------------------------------------------------------------------- wave 5

#[test]
fn in_py_mini_the_orm_model_and_its_migration_are_one_entity_with_both_pieces_of_evidence() {
    let m = fixture_model("py-mini");
    let orders: Vec<_> = m
        .entities
        .iter()
        .filter(|e| e.name.eq_ignore_ascii_case("orders"))
        .collect();
    assert_eq!(orders.len(), 1, "{:?}", m.entities);
    let orders = orders[0];
    assert_eq!(orders.id.as_str(), "ent:.#orders");
    assert_eq!(orders.source, EntitySource::SqlAlchemy);
    let paths: BTreeSet<&str> = orders.evidence.iter().map(|e| &*e.path).collect();
    assert_eq!(
        paths,
        BTreeSet::from(["app/models.py", "migrations/001_init.sql"])
    );
    // The fields are the model's: its reference to customers is kept.
    let customer = orders
        .fields
        .iter()
        .find(|f| &*f.name == "customer_id")
        .unwrap();
    assert_eq!(
        customer.references.as_ref().map(|r| r.entity.as_str()),
        Some("ent:.#customers")
    );
    // The table that stays SQL-only points at the joined entity.
    let events = m
        .entities
        .iter()
        .find(|e| &*e.name == "order_events")
        .unwrap();
    assert_eq!(events.source, EntitySource::Sql);
    let order_id = events
        .fields
        .iter()
        .find(|f| &*f.name == "order_id")
        .unwrap();
    assert_eq!(
        order_id.references.as_ref().map(|r| r.entity.as_str()),
        Some("ent:.#orders")
    );
    assert!(
        m.relations
            .iter()
            .any(|r| r.kind == RelationKind::References
                && r.from == events.id
                && r.to == orders.id),
        "order_events references orders"
    );
    assert!(
        !m.entities
            .iter()
            .any(|e| e.id.as_str() == "ent:migrations#orders"),
        "the migration makes no entity of its own"
    );
}

#[test]
fn in_infra_mini_workloads_run_in_the_environments_of_their_overlays() {
    let m = fixture_model("infra-mini");
    let kind = |id: &str| {
        m.containers
            .iter()
            .find(|c| c.id.as_str() == id)
            .unwrap()
            .kind
    };
    assert_eq!(kind("ctr:k8s#api"), ContainerKind::Api);
    assert_eq!(kind("ctr:k8s#cleanup"), ContainerKind::Job);
    assert_eq!(
        kind("ctr:sam/functions/receipts#ReceiptsFunction"),
        ContainerKind::Function
    );
    assert_eq!(kind("ctr:helm#postgresql"), ContainerKind::Database);
    for env in ["env:staging", "env:production"] {
        let e = m
            .environments
            .iter()
            .find(|e| e.id.as_str() == env)
            .unwrap();
        for element in ["ctr:k8s#api", "ctr:k8s#cleanup"] {
            let d = e
                .deployments
                .iter()
                .find(|d| d.element.as_str() == element)
                .unwrap_or_else(|| panic!("{env} places {element}"));
            assert_eq!(d.platform.as_deref(), Some("Kubernetes"), "{env} {element}");
            assert_eq!(
                d.confidence,
                gitaverse_arch_model::Confidence::Exact,
                "{env} {element}: the overlay names its base"
            );
        }
    }
    let staging = m
        .environments
        .iter()
        .find(|e| e.id.as_str() == "env:staging")
        .unwrap();
    let api = staging
        .deployments
        .iter()
        .find(|d| d.element.as_str() == "ctr:k8s#api")
        .unwrap();
    assert_eq!(
        api.detail.as_deref(),
        Some("registry.gitlab.com/example/infra-mini/api:staging")
    );
    let production = m
        .environments
        .iter()
        .find(|e| e.id.as_str() == "env:production")
        .unwrap();
    let lambda = production
        .deployments
        .iter()
        .find(|d| d.element.as_str() == "ctr:sam/functions/receipts#ReceiptsFunction")
        .unwrap();
    assert_eq!(lambda.platform.as_deref(), Some("AWS Lambda"));

    let pipe = m
        .pipelines
        .iter()
        .find(|p| &*p.path == ".gitlab-ci.yml")
        .unwrap();
    assert_eq!(pipe.system, gitaverse_arch_model::PipelineSystem::GitLabCi);
    let gate = |name: &str| pipe.jobs.iter().find(|j| &*j.name == name).unwrap().gate;
    assert_eq!(gate("deploy-production"), Some(Gate::ManualTrigger));
    assert_eq!(gate("deploy-staging"), Some(Gate::EnvironmentApproval));
    assert!(
        m.flows
            .iter()
            .any(|f| f.id.as_str() == "flow:deploy/.gitlab-ci.yml"),
        "the deploy flow of the GitLab pipeline"
    );

    // The notes of the Helm and Terraform detectors and of the assembly.
    let notes: Vec<&str> = m.notes.iter().map(|n| &*n.text).collect();
    assert!(
        notes
            .iter()
            .any(|n| n.contains("Helm renders it from the values")),
        "{notes:?}"
    );
    for env in ["staging", "production"] {
        assert!(
            notes.contains(&format!(
                "terraform/modules/app/main.tf deploys terraform/modules/app to AWS ECS in {env}, where no deployable was found."
            ).as_str()),
            "{notes:?}"
        );
    }
}
