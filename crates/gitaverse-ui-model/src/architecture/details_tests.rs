//! The panels: the legend, the outline, the overview, the details and the Flows tab, against the
//! demo model and small hand-built ones.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::collections::BTreeSet;

use super::*;
use crate::architecture::tests::{ctr, ext, model, rel};
use crate::architecture::{
    ContainerKind, Diagram, ExternalCategory, LayoutOptions, LegendGroupKind, LegendKey,
    LineSample, OutlineRow, RelationKind, arch_layout, demo_model, legend, outline, overview,
};

fn id(text: &str) -> ElementId {
    ElementId::parse(text).unwrap()
}

// ------------------------------------------------------------------ legend

#[test]
fn the_legend_lists_the_kinds_drawn_in_palette_order_with_counts() {
    let m = demo_model();
    let l = arch_layout(&m, None, Diagram::Containers, &LayoutOptions::default());
    let lg = legend(&m, &l, true);
    assert_eq!(lg.groups.len(), 2);
    let kinds = &lg.groups[0];
    assert_eq!(kinds.kind, LegendGroupKind::Kinds);
    assert_eq!(kinds.title, "Kinds");
    let rows: Vec<(String, Option<usize>)> = kinds
        .entries
        .iter()
        .map(|e| (e.label.clone(), e.count))
        .collect();
    assert_eq!(
        rows,
        [
            ("Frontend".to_owned(), Some(1)),
            ("Service or API".to_owned(), Some(1)),
            ("Worker".to_owned(), Some(1)),
            ("Queue".to_owned(), Some(1)),
            ("Cache".to_owned(), Some(1)),
            ("Database".to_owned(), Some(1)),
            ("Object storage".to_owned(), Some(1)),
            ("External API or SaaS".to_owned(), Some(2)),
        ]
    );
    let service = &kinds.entries[1];
    assert_eq!(service.key, Some(LegendKey::Tone(Tone::Service)));
    assert_eq!(service.icon, Some("widgets"));
    assert_eq!(service.name, "Service or API, 1 part, highlight");
    assert_eq!(
        kinds.entries[7].name,
        "External API or SaaS, 2 parts, highlight"
    );
    let lines = &lg.groups[1];
    assert_eq!(lines.title, "Lines");
    let samples: Vec<(Option<LineSample>, &str, Option<LegendKey>)> = lines
        .entries
        .iter()
        .map(|e| (e.sample, e.label.as_str(), e.key))
        .collect();
    assert_eq!(
        samples,
        [
            (Some(LineSample::Solid), "read from a file", None),
            (
                Some(LineSample::Dashed),
                "inferred (≈)",
                Some(LegendKey::Inferred)
            ),
            (
                Some(LineSample::Dot),
                "a moving dot runs the way of the call",
                None
            ),
        ]
    );
}

#[test]
fn the_components_legend_lists_layers_in_their_stacking_order() {
    let m = demo_model();
    let l = arch_layout(&m, None, Diagram::Components, &LayoutOptions::default());
    let lg = legend(&m, &l, true);
    let layers = &lg.groups[0];
    assert_eq!(layers.kind, LegendGroupKind::Layers);
    assert_eq!(layers.title, "Layers");
    let rows: Vec<(&str, Option<Tone>, Option<usize>)> = layers
        .entries
        .iter()
        .map(|e| (e.label.as_str(), e.tone, e.count))
        .collect();
    assert_eq!(
        rows,
        [
            ("Apps", Some(Tone::Service), Some(3)),
            ("Shared", Some(Tone::Cache), Some(3)),
            ("Other", Some(Tone::Neutral), Some(1)),
        ]
    );
    assert_eq!(layers.entries[0].icon, Some("folder"));
    assert_eq!(layers.entries[0].name, "Apps, 3 parts, highlight");
}

// ------------------------------------------------------------------ outline

fn sections(rows: &[OutlineRow]) -> Vec<(&'static str, usize)> {
    rows.iter()
        .filter_map(|r| match r {
            OutlineRow::Section(s) => Some((s.name, s.count)),
            OutlineRow::Item(_) => None,
        })
        .collect()
}

fn names(rows: &[OutlineRow]) -> Vec<&str> {
    rows.iter()
        .filter_map(|r| match r {
            OutlineRow::Item(i) => Some(i.name.as_str()),
            OutlineRow::Section(_) => None,
        })
        .collect()
}

#[test]
fn the_outline_lists_every_section_with_counts_in_order() {
    let m = demo_model();
    let rows = outline(&m, None, "", &BTreeSet::new());
    assert_eq!(
        sections(&rows),
        [
            ("Services", 3),
            ("Data stores", 3),
            ("External systems", 3),
            ("Actors", 2),
            ("Components", 7),
            ("Data", 4),
            ("Environments", 2),
            ("Pipelines", 2),
            ("Flows", 1),
            ("Config names", 8),
            ("Notes", 3),
        ]
    );
    // Every row carries its tone and icon.
    for r in &rows {
        if let OutlineRow::Item(i) = r {
            assert!(crate::architecture::ICONS.contains(&i.icon), "{}", i.name);
            match i.section {
                "Services" | "Data stores" | "External systems" | "Actors" | "Pipelines" => {
                    assert_ne!(i.tone, Tone::Neutral, "{}", i.name);
                }
                _ => {}
            }
        }
    }
    let item = |name: &str| {
        rows.iter()
            .find_map(|r| match r {
                OutlineRow::Item(i) if i.name == name => Some(i.clone()),
                _ => None,
            })
            .unwrap()
    };
    let s3 = item("Amazon S3");
    assert_eq!((s3.tone, s3.icon), (Tone::Storage, "kind_storage"));
    assert_eq!(s3.detail, "Object storage");
    assert_eq!(s3.diagram, Diagram::Containers);
    assert_eq!(s3.aria, "Amazon S3, object storage, external");
    let api = item("api");
    assert_eq!(api.detail, "services/api");
    let key = item("STRIPE_SECRET_KEY");
    assert!(key.secret);
    assert_eq!(key.icon, "key");
    assert_eq!(key.detail, "api");
    assert!(!item("API_URL").secret);
    let order = item("Order");
    assert_eq!((order.tone, order.icon), (Tone::Database, "description"));
    assert_eq!(order.diagram, Diagram::Data);
    let note = item("Where production's data stores run is not stated in this repository.");
    assert_eq!(note.icon, "warning");
    assert_eq!(note.id, Some(id("env:production")));
}

#[test]
fn the_outline_filter_matches_words_and_prefixes() {
    let m = demo_model();
    let none = BTreeSet::new();
    assert_eq!(names(&outline(&m, None, "kind:service", &none)), ["api"]);
    assert_eq!(names(&outline(&m, None, "kind:component", &none)).len(), 7);
    assert_eq!(names(&outline(&m, None, "kind:external", &none)).len(), 3);
    assert_eq!(
        names(&outline(&m, None, "kind:storage", &none)),
        ["Amazon S3"]
    );
    assert_eq!(
        names(&outline(&m, None, "confidence:guess", &none)),
        ["Customer"]
    );
    assert_eq!(
        names(&outline(&m, None, "confidence:approximate", &none)),
        ["worker"]
    );
    assert!(names(&outline(&m, None, "status:new", &none)).is_empty());
    // A plain word: the name, the path, the kind line and the technology.
    assert_eq!(names(&outline(&m, None, "bullmq", &none)), ["worker"]);
    assert_eq!(
        names(&outline(&m, None, "apps/web", &none)),
        ["web", "web"],
        "the container and its package"
    );
    assert_eq!(
        sections(&outline(&m, None, "kind:container redis", &none)),
        [("Data stores", 1)]
    );
    assert!(outline(&m, None, "nothing-matches-this", &none).is_empty());
}

#[test]
fn a_collapsed_section_keeps_its_heading_and_count() {
    let m = demo_model();
    let collapsed: BTreeSet<String> = ["Services".to_owned()].into_iter().collect();
    let rows = outline(&m, None, "", &collapsed);
    let OutlineRow::Section(first) = &rows[0] else {
        panic!("a heading first");
    };
    assert_eq!(
        (first.name, first.count, first.collapsed),
        ("Services", 3, true)
    );
    let OutlineRow::Section(second) = &rows[1] else {
        panic!("the next heading follows at once");
    };
    assert_eq!(second.name, "Data stores");
}

// ------------------------------------------------------------------ overview

#[test]
fn the_overview_summarises_the_services() {
    let m = demo_model();
    let o = overview(&m, None);
    assert_eq!(o.title, "shop");
    let head: Vec<(&str, Tone)> = o
        .headline
        .iter()
        .map(|h| (h.text.as_str(), h.tone))
        .collect();
    assert_eq!(
        head,
        [
            ("3 services", Tone::Service),
            ("3 data stores", Tone::Database),
            ("3 external systems", Tone::External),
            ("2 environments", Tone::Neutral),
            ("2 pipelines", Tone::Pipeline),
            ("4 entities", Tone::Neutral),
        ]
    );
    let titles: Vec<&str> = o.cards.iter().map(|c| c.title).collect();
    assert_eq!(
        titles,
        [
            "Services",
            "Data stores",
            "External systems",
            "Environments",
            "Pipelines"
        ]
    );
    let row = |card: usize, name: &str| {
        o.cards[card]
            .rows
            .iter()
            .find(|r| r.name == name)
            .unwrap()
            .clone()
    };
    let api = row(0, "api");
    assert_eq!(api.detail, "API · Express, Node.js · services/api · :3000");
    assert_eq!((api.tone, api.icon), (Tone::Service, "widgets"));
    assert_eq!(
        row(1, "PostgreSQL").detail,
        "Database · postgres:16 · docker-compose.yml"
    );
    assert_eq!(
        row(2, "Amazon S3").detail,
        "Object storage · used by api, worker"
    );
    assert_eq!(
        row(3, "staging").detail,
        "fly.io · 6 parts · deployed by Deploy"
    );
    assert_eq!(row(3, "staging").icon, "my_location");
    assert_eq!(
        row(4, "Deploy").detail,
        ".github/workflows/deploy.yml · on tag v*, manual start → build-image → deploy-staging → deploy-production"
    );
    assert_eq!(
        row(4, "CI").detail,
        ".github/workflows/ci.yml · on push to main, pull request → lint, test → build"
    );
    assert_eq!(o.notes.len(), 3);
    assert_eq!(
        o.coverage,
        [
            "Read 212 of 1,804 files (1.9 MB). Detectors: compose, dockerfile, env, externals, github-actions, npm, prisma.",
            "Not found: Kubernetes manifests, Terraform.",
        ]
    );
}

#[test]
fn the_coverage_card_says_in_words_what_was_not_found() {
    let m = model(|m| {
        m.containers = vec![ctr("api", ContainerKind::Api)];
        m.coverage.not_found = ["gitlab-ci", "kubernetes", "sea-orm", "future-detector"]
            .into_iter()
            .map(std::sync::Arc::from)
            .collect();
    });
    let o = overview(&m, None);
    assert_eq!(
        o.coverage.get(1).map(String::as_str),
        Some(
            "Not found: future-detector, a GitLab CI pipeline, Kubernetes manifests, SeaORM \
             entities."
        )
    );
}

#[test]
fn an_overview_card_without_rows_is_not_drawn() {
    let m = model(|m| {
        m.containers = vec![ctr("api", ContainerKind::Api)];
    });
    let o = overview(&m, None);
    let titles: Vec<&str> = o.cards.iter().map(|c| c.title).collect();
    assert_eq!(titles, ["Services"]);
    let head: Vec<&str> = o.headline.iter().map(|h| h.text.as_str()).collect();
    assert_eq!(head, ["1 service"]);
    assert_eq!(o.coverage, ["Read 0 of 0 files (0 bytes)."]);
    assert!(o.notes.is_empty());
    assert_eq!(super::super::size_text(12_345), "13 KB");
}

// ------------------------------------------------------------------ details

#[test]
fn the_details_of_a_part_hold_its_header_attributes_evidence_relations_and_notes() {
    let m = demo_model();
    let d = details(&m, None, &id("ctr:services/worker#worker")).unwrap();
    assert_eq!(d.header.name, "worker");
    assert_eq!(
        (d.header.tone, d.header.icon),
        (Tone::Worker, "kind_worker")
    );
    assert_eq!(d.header.kind_line, "Worker · BullMQ, Node.js");
    assert_eq!(d.header.path.as_deref(), Some("services/worker"));
    assert_eq!(
        d.header.confidence_text,
        Some("≈ approximate: inferred from code or dependencies, not stated in a file")
    );
    let attrs: Vec<(&str, &str)> = d
        .attributes
        .iter()
        .map(|a| (a.label, a.value.as_str()))
        .collect();
    assert_eq!(
        attrs,
        [
            ("Technology", "BullMQ, Node.js"),
            ("Command", "node dist/index.js"),
            ("Config", "AMQP_URL, REDIS_URL, S3_BUCKET"),
            ("Entry points", "order-events"),
            ("Runs in", "production (fly.io), staging (fly.io)"),
        ]
    );
    let config = d.attributes.iter().find(|a| a.label == "Config").unwrap();
    assert_eq!(config.refs[0], id("cfg:AMQP_URL"));
    let ev: Vec<(&str, &str, &str)> = d
        .evidence
        .iter()
        .map(|e| (e.place.as_str(), e.matched.as_str(), e.confidence_word))
        .collect();
    assert_eq!(
        ev,
        [
            (
                "docker-compose.yml:13-18",
                "compose service \"worker\"",
                "exact"
            ),
            ("services/worker/package.json:2", "package name", "exact"),
            (
                "services/worker/package.json:11",
                "dependency bullmq",
                "heuristic"
            ),
        ]
    );
    let rels: Vec<(bool, &str, &str, Tone)> = d
        .relations
        .iter()
        .map(|r| {
            (
                r.outgoing,
                r.other_name.as_str(),
                r.text.as_str(),
                r.other_tone,
            )
        })
        .collect();
    assert_eq!(
        rels,
        [
            (true, "Amazon S3", "calls · thumbnails", Tone::Storage),
            (
                true,
                "PostgreSQL",
                "reads and writes · SQL, Prisma",
                Tone::Database
            ),
            (true, "RabbitMQ", "consumes · order events", Tone::Queue),
            (
                true,
                "Redis",
                "reads and writes · queue thumbnails",
                Tone::Cache
            ),
            (false, "Deploy", "deploys", Tone::Pipeline),
        ]
    );
    let mq = d
        .relations
        .iter()
        .find(|r| r.other_name == "RabbitMQ")
        .unwrap();
    assert_eq!(mq.name, "worker consumes from RabbitMQ, order events");
    assert_eq!(mq.other_icon, "reorder");
    assert_eq!(
        d.notes,
        [
            "No health check was found for this service.",
            "Approximate: that worker is a worker is inferred from its dependencies.",
        ]
    );
}

#[test]
fn the_details_of_a_relation_name_its_ends_and_its_evidence() {
    let m = demo_model();
    let r = m
        .relations
        .iter()
        .find(|r| r.kind == RelationKind::Publishes)
        .unwrap();
    let d = details(&m, None, &r.id).unwrap();
    assert_eq!(d.header.name, "api → RabbitMQ");
    assert_eq!(d.header.kind_line, "publishes · order events");
    assert!(d.relations.is_empty());
    let attrs: Vec<(&str, &str)> = d
        .attributes
        .iter()
        .map(|a| (a.label, a.value.as_str()))
        .collect();
    assert_eq!(
        attrs,
        [
            ("Kind", "publishes"),
            ("From", "api"),
            ("To", "RabbitMQ"),
            ("Label", "order events"),
            ("Protocol", "AMQP"),
        ]
    );
    assert_eq!(d.evidence.len(), 1);
    assert_eq!(d.evidence[0].place, "services/api/package.json:12");
    assert_eq!(d.evidence[0].place_dir, "services/api/");
    assert_eq!(d.evidence[0].place_file, "package.json:12");
    assert!(details(&m, None, &id("ctr:services/gone#gone")).is_none());
}

#[test]
fn every_kind_of_element_has_details() {
    let m = demo_model();
    for (text, label) in [
        ("sys:system", "Description"),
        ("act:user", "Role"),
        ("ext:stripe", "Category"),
        ("cmp:packages/db", "Layer"),
        ("ent:services/api/prisma#order", "Source"),
        ("env:production", "Kind"),
        ("pipe:.github/workflows/deploy.yml", "System"),
        ("job:.github/workflows/deploy.yml#deploy-production", "Kind"),
        ("flow:deploy", "Steps"),
        ("cfg:STRIPE_SECRET_KEY", "Looks like"),
    ] {
        let d = details(&m, None, &id(text)).unwrap_or_else(|| panic!("{text}"));
        assert_eq!(d.attributes[0].label, label, "{text}");
    }
    let order = details(&m, None, &id("ent:services/api/prisma#order")).unwrap();
    let fields = order
        .attributes
        .iter()
        .find(|a| a.label == "Fields")
        .unwrap();
    assert_eq!(
        fields.value,
        "id Int PK, status String, total Decimal, userId Int FK"
    );
    let job = details(
        &m,
        None,
        &id("job:.github/workflows/deploy.yml#deploy-production"),
    )
    .unwrap();
    assert!(job.attributes.iter().any(|a| a.label == "Waits for"
        && a.value == "the environment's approval rules, kept by the hosting service"));
    let flow = details(&m, None, &id("flow:deploy")).unwrap();
    assert_eq!(flow.evidence.len(), 6);
    let user = details(&m, None, &id("act:user")).unwrap();
    assert_eq!(
        user.notes,
        ["A guess: a web app exists, so somebody uses it. No file names its users."]
    );
    assert_eq!(
        user.header.confidence_text,
        Some("guess: suggested by a name only, not stated in a file")
    );
}

#[test]
fn evidence_places_and_copy_texts() {
    let mut e = crate::architecture::tests::ev("a.yml");
    assert_eq!(evidence_place(&e), "a.yml:1");
    assert_eq!(evidence_copy_text(&e), "a.yml:1");
    e.lines = Some(LineSpan {
        start: 14,
        lines: 9,
    });
    assert_eq!(evidence_place(&e), "a.yml:14-22");
    assert_eq!(evidence_copy_text(&e), "a.yml:14");
    e.lines = None;
    assert_eq!(evidence_place(&e), "a.yml");
    assert_eq!(evidence_copy_text(&e), "a.yml");
}

#[test]
fn evidence_places_come_in_two_pieces() {
    let mut e = crate::architecture::tests::ev("Cargo.toml");
    e.lines = Some(LineSpan {
        start: 20,
        lines: 3,
    });
    assert_eq!(
        evidence_place_parts(&e),
        (String::new(), "Cargo.toml:20-22".to_owned())
    );
    e.path = "crates/gitaverse-desktop/Cargo.toml".into();
    assert_eq!(
        evidence_place_parts(&e),
        (
            "crates/gitaverse-desktop/".to_owned(),
            "Cargo.toml:20-22".to_owned()
        )
    );
    e.lines = None;
    assert_eq!(
        evidence_place_parts(&e),
        (
            "crates/gitaverse-desktop/".to_owned(),
            "Cargo.toml".to_owned()
        )
    );
}

// ------------------------------------------------------------------ flows

#[test]
fn the_flows_tab_lists_the_deploy_steps_and_the_entry_point_groups() {
    let m = demo_model();
    let f = flows_tab(&m);
    assert_eq!(f.deploy.len(), 1);
    let deploy = &f.deploy[0];
    assert_eq!(deploy.title, "From a tag to production");
    let steps: Vec<(usize, &str, &str, &str)> = deploy
        .steps
        .iter()
        .map(|s| {
            (
                s.number,
                s.from_name.as_str(),
                s.to_name.as_str(),
                s.text.as_str(),
            )
        })
        .collect();
    assert_eq!(
        steps,
        [
            (1, "Developer", "Deploy", "push a tag v*"),
            (2, "Deploy", "build-image", "build and push the images"),
            (3, "build-image", "deploy-staging", "then deploy to staging"),
            (4, "deploy-staging", "staging", "deploy the images"),
            (
                5,
                "deploy-staging",
                "deploy-production",
                "then, after approval, deploy to production"
            ),
            (6, "deploy-production", "production", "deploy the images"),
        ]
    );
    let groups: Vec<(&str, Vec<&str>)> = f
        .groups
        .iter()
        .map(|g| (g.title, g.rows.iter().map(|r| r.text.as_str()).collect()))
        .collect();
    assert_eq!(
        groups,
        [
            ("Sign-in and accounts", vec!["POST /login"]),
            ("Payments", vec!["POST /checkout", "POST /webhooks/stripe"]),
            ("Background jobs", vec!["order-events"]),
            ("Other", vec!["GET /orders"]),
        ]
    );
    assert_eq!(f.groups[0].rows[0].container_name, "api");
    assert_eq!(
        f.groups[0].rows[0].place,
        "services/api/src/routes/auth.ts:8"
    );
}

#[test]
fn entry_points_group_by_kind_vendor_and_path_words() {
    use crate::architecture::EntrypointKind as K;
    let m = model(|m| {
        let mut api = ctr("api", ContainerKind::Api);
        let e = |kind, method: Option<&str>, path: &str| crate::architecture::Entrypoint {
            kind,
            method: method.map(Into::into),
            path: path.into(),
            evidence: crate::architecture::tests::ev("routes.ts"),
        };
        api.entrypoints = vec![
            e(K::Webhook, Some("POST"), "/hooks/github"),
            e(K::Webhook, Some("POST"), "/hooks/auth0"),
            e(K::Schedule, None, "0 3 * * *"),
            e(K::Http, Some("POST"), "/billing/invoices"),
            e(K::Cli, None, "migrate"),
        ];
        let auth = ext("auth0", "Auth0", ExternalCategory::Auth);
        m.relations = vec![rel(
            &auth.id,
            &api.id,
            RelationKind::Webhook,
            "webhook POST /hooks/auth0",
        )];
        m.externals = vec![auth];
        m.containers = vec![api];
    });
    let f = flows_tab(&m);
    let groups: Vec<(&str, Vec<&str>)> = f
        .groups
        .iter()
        .map(|g| (g.title, g.rows.iter().map(|r| r.text.as_str()).collect()))
        .collect();
    assert_eq!(
        groups,
        [
            ("Sign-in and accounts", vec!["POST /hooks/auth0"]),
            ("Payments", vec!["POST /billing/invoices"]),
            ("Webhooks", vec!["POST /hooks/github"]),
            ("Scheduled", vec!["0 3 * * *"]),
            ("Other", vec!["migrate"]),
        ]
    );
    assert!(f.deploy.is_empty());
}
