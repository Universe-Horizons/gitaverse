//! The demo model: valid, every kind, every diagram drawn, and the tones and icons of
//! ui-spec.md sections 0 and 15.1.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::collections::BTreeMap;

use super::*;
use crate::architecture::{
    ArchModel, Diagram, ElementKind, ICONS, LayoutOptions, Tone, arch_layout, export_kinds,
    is_canvas, tone_icon, tone_of,
};
use crate::demo::DEMO_NOW;

fn id(text: &str) -> ElementId {
    ElementId::parse(text).unwrap_or_else(|| panic!("{text} is an id"))
}

#[test]
fn the_demo_model_is_valid_and_canonical() {
    let m = demo_model();
    gitaverse_arch_model::validate(&m).unwrap();
    let mut again = m.clone();
    gitaverse_arch_model::canonicalize(&mut again);
    assert_eq!(again, m);
}

#[test]
fn the_demo_holds_the_ten_kinds_two_environments_four_entities_and_notes() {
    let m = demo_model();
    assert_eq!(export_kinds(&m), Tone::KINDS.to_vec());
    assert_eq!(m.environments.len(), 2);
    assert_eq!(m.entities.len(), 4);
    assert!(!m.notes.is_empty());
    let externals: Vec<&str> = m
        .externals
        .iter()
        .filter(|e| gitaverse_arch_model::tone_of_external(e.category) == Tone::External)
        .map(|e| e.name.as_ref())
        .collect();
    assert_eq!(externals, ["SendGrid", "Stripe"]);
    assert!(m.flows.iter().any(|f| f.kind == FlowKind::Deploy));
    // One approximate part and one guessed part.
    assert_eq!(
        m.containers
            .iter()
            .filter(|c| c.confidence == Confidence::Heuristic)
            .map(|c| c.name.as_ref())
            .collect::<Vec<_>>(),
        ["worker"]
    );
    assert_eq!(
        m.actors
            .iter()
            .filter(|a| a.confidence == Confidence::Guess)
            .map(|a| a.name.as_ref())
            .collect::<Vec<_>>(),
        ["Customer"]
    );
}

#[test]
fn every_diagram_of_the_demo_draws_something() {
    let m = demo_model();
    for d in Diagram::ALL.into_iter().filter(|d| is_canvas(*d)) {
        let l = arch_layout(&m, None, d, &LayoutOptions::default());
        assert!(!l.nodes.is_empty(), "{d:?}");
        assert!(!l.edges.is_empty(), "{d:?}");
        assert_eq!(l.placeholder, None, "{d:?}");
    }
}

#[test]
fn every_part_of_the_demo_has_the_tone_of_the_palette_table() {
    let m = demo_model();
    for (text, tone) in [
        ("act:user", Tone::Actor),
        ("act:developer", Tone::Actor),
        ("ctr:apps/web#web", Tone::Frontend),
        ("ctr:services/api#api", Tone::Service),
        ("ctr:services/worker#worker", Tone::Worker),
        ("ctr:docker-compose.yml#mq", Tone::Queue),
        ("ctr:docker-compose.yml#redis", Tone::Cache),
        ("ctr:docker-compose.yml#db", Tone::Database),
        ("ext:aws-s3", Tone::Storage),
        ("ext:stripe", Tone::External),
        ("ext:sendgrid", Tone::External),
        ("pipe:.github/workflows/deploy.yml", Tone::Pipeline),
        (
            "job:.github/workflows/deploy.yml#build-image",
            Tone::Pipeline,
        ),
        ("ent:services/api/prisma#order", Tone::Database),
        ("sys:system", Tone::Neutral),
        ("env:staging", Tone::Neutral),
    ] {
        assert_eq!(tone_of(&m, &id(text)), tone, "{text}");
    }
}

#[test]
fn components_take_the_tone_of_their_layer() {
    let m = demo_model();
    let l = arch_layout(&m, None, Diagram::Components, &LayoutOptions::default());
    for n in &l.nodes {
        let comp = m
            .components
            .iter()
            .find(|c| Some(&c.id) == n.id.as_ref())
            .unwrap();
        let expected = comp
            .layer
            .as_ref()
            .and_then(|layer| m.layers.iter().position(|x| x == layer))
            .map_or(Tone::Neutral, gitaverse_arch_model::layer_tone);
        assert_eq!(n.tone, expected, "{}", n.key);
        assert_eq!(n.icon, "folder");
    }
    // Apps is the first layer (the service's colour), Shared the second (the cache's).
    let tone = |key: &str| l.nodes.iter().find(|n| n.key == key).unwrap().tone;
    assert_eq!(tone("cmp:apps/web"), Tone::Service);
    assert_eq!(tone("cmp:packages/db"), Tone::Cache);
    assert_eq!(tone("cmp:tools/test-utils"), Tone::Neutral);
}

#[test]
fn every_icon_handed_out_is_in_the_pinned_list() {
    let pinned = [
        "person",
        "kind_frontend",
        "widgets",
        "kind_worker",
        "reorder",
        "bolt",
        "kind_database",
        "kind_storage",
        "cloud",
        "alt_route",
        "folder",
        "description",
        "my_location",
        "key",
        "warning",
    ];
    assert_eq!(ICONS, pinned);
    let kinds = [
        None,
        Some(ElementKind::Actor),
        Some(ElementKind::Container),
        Some(ElementKind::Component),
        Some(ElementKind::Entity),
        Some(ElementKind::Environment),
        Some(ElementKind::External),
        Some(ElementKind::Pipeline),
    ];
    for kind in kinds {
        for tone in Tone::KINDS.into_iter().chain([Tone::Neutral]) {
            assert!(ICONS.contains(&tone_icon(kind, tone)), "{kind:?} {tone:?}");
        }
    }
    let m: ArchModel = demo_model();
    for d in Diagram::ALL.into_iter().filter(|d| is_canvas(*d)) {
        for n in arch_layout(&m, None, d, &LayoutOptions::default()).nodes {
            assert!(ICONS.contains(&n.icon), "{}", n.icon);
        }
    }
    // ui-spec.md section 0: the icon of each kind; the owner's decision D4 of 2026-12-17 gives
    // a frontend, a worker, a database and object storage the mock's four glyphs.
    for (tone, icon) in [
        (Tone::Actor, "person"),
        (Tone::Frontend, "kind_frontend"),
        (Tone::Service, "widgets"),
        (Tone::Worker, "kind_worker"),
        (Tone::Queue, "reorder"),
        (Tone::Cache, "bolt"),
        (Tone::Database, "kind_database"),
        (Tone::Storage, "kind_storage"),
        (Tone::External, "cloud"),
        (Tone::Pipeline, "alt_route"),
        (Tone::Neutral, "widgets"),
    ] {
        assert_eq!(tone_icon(None, tone), icon, "{tone:?}");
    }
    assert_eq!(
        tone_icon(Some(ElementKind::Component), Tone::Service),
        "folder"
    );
    assert_eq!(
        tone_icon(Some(ElementKind::Entity), Tone::Database),
        "description"
    );
    assert_eq!(
        tone_icon(Some(ElementKind::Environment), Tone::Neutral),
        "my_location"
    );
}

#[test]
fn the_demo_shows_statuses_and_ages_without_a_bridge() {
    use std::sync::Arc;

    use crate::architecture::{
        AgeStep, ArchView, BaselineState, Status, arch_layout_of, changes_list, compare,
        part_counts,
    };
    use crate::demo::DEMO_NOW;

    let now = DEMO_NOW;
    let model = Arc::new(demo_model());
    let base = demo_baseline();
    let (diff, merged) = compare(&base, &BTreeMap::new(), &model);
    let counts = part_counts(&diff);
    // Since 30 days ago: two new parts, one changed, one removed.
    assert_eq!((counts.new, counts.changed, counts.removed), (2, 1, 1));
    let commits = demo_baselines(now);
    assert!(commits.days_ago.contains_key(&30) && !commits.days_ago.contains_key(&90));
    assert_eq!(commits.tags.len(), 2);
    let mut v = ArchView {
        model: Some(Arc::clone(&model)),
        raw: Some(model),
        diff: Some(Arc::new(diff)),
        merged: Some(Arc::new(merged)),
        diff_label: Some("30 days ago".to_owned()),
        baseline: BaselineState::Ready {
            label: "30 days ago".to_owned(),
            oid: None,
            time_ms: None,
        },
        head_model: Some(Arc::new(demo_head_model())),
        ages: Some(Arc::new(demo_ages(now))),
        ..ArchView::default()
    };
    let list = changes_list(&v, now).unwrap();
    let names: Vec<(Status, &str)> = list
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .map(|r| (r.status, r.name.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            (Status::New, "RabbitMQ"),
            (Status::New, "worker"),
            (Status::Changed, "Redis"),
            (Status::Removed, "Mailgun"),
        ]
    );
    // Each row says its kind: the queue, the worker, the cache and the external system.
    let kinds: Vec<(&str, &str)> = list
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .map(|r| (r.name.as_str(), r.kind.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("RabbitMQ", "queue"),
            ("worker", "worker"),
            ("Redis", "cache"),
            ("Mailgun", "external system"),
        ]
    );
    let arias: Vec<&str> = list
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .map(|r| r.aria.as_str())
        .collect();
    assert!(arias.contains(&"RabbitMQ, queue, new since 30 days ago, not committed yet"));
    assert!(
        arias.contains(&"Redis, cache, changed since 30 days ago, Image: redis:7.2 → redis:7.4")
    );
    // One part of each step, and the queue not committed yet.
    let mut steps = Vec::new();
    let mut chips = Vec::new();
    for diagram in [Diagram::Containers, Diagram::Components] {
        v.diagram = diagram;
        let l = arch_layout_of(&v, now).unwrap();
        for n in &l.nodes {
            if let Some(a) = &n.age {
                steps.push(a.step);
                chips.push((n.title.clone(), a.chip.clone()));
            }
        }
    }
    steps.sort();
    steps.dedup();
    assert_eq!(steps, AgeStep::ALL.map(Some).to_vec());
    assert!(chips.contains(&("RabbitMQ".to_owned(), "not committed".to_owned())));
    assert!(chips.contains(&("worker".to_owned(), "3 d".to_owned())));
    assert!(chips.contains(&("Amazon S3".to_owned(), "2–3 w".to_owned())));
    assert!(chips.contains(&("Stripe".to_owned(), "6 w".to_owned())));
}

#[test]
fn the_demo_history_removed_mailgun_and_its_link_in_one_commit() {
    let base = demo_baseline();
    let head = demo_model();
    let (d, _) = crate::architecture::compare(&base, &BTreeMap::new(), &head);
    let removed: Vec<ElementId> = d
        .changes
        .iter()
        .filter(|(_, c)| c.status == crate::architecture::Status::Removed)
        .map(|(id, _)| id.clone())
        .collect();
    let mailgun = ElementId::external_product("mailgun");
    assert!(removed.contains(&mailgun));
    let r = demo_removals("base", &removed, DEMO_NOW);
    assert_eq!(r.base, "base");
    assert_eq!(
        r.parts.keys().cloned().collect::<Vec<_>>(),
        removed,
        "every removed part of the demo went in that commit"
    );
    let gone = &r.parts[&mailgun];
    assert!(gone.exact);
    assert_eq!(gone.by_summary, "Drop Mailgun: Stripe sends the receipts");
    assert_ne!(gone.by_oid, gone.last_oid);
    // A part not asked about is not answered.
    assert!(demo_removals("base", &[], DEMO_NOW).parts.is_empty());
}
