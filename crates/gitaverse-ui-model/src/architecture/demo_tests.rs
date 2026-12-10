//! The demo model: valid, every kind, every diagram drawn, and the tones and icons of
//! ui-spec.md sections 0 and 15.1.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use super::*;
use crate::architecture::{
    ArchModel, Diagram, ElementKind, ICONS, LayoutOptions, Tone, arch_layout, export_kinds,
    is_canvas, tone_icon, tone_of,
};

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
        "desktop_windows",
        "widgets",
        "construction",
        "reorder",
        "bolt",
        "inventory_2",
        "unarchive",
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
    // ui-spec.md section 0: the icon of each kind.
    for (tone, icon) in [
        (Tone::Actor, "person"),
        (Tone::Frontend, "desktop_windows"),
        (Tone::Service, "widgets"),
        (Tone::Worker, "construction"),
        (Tone::Queue, "reorder"),
        (Tone::Cache, "bolt"),
        (Tone::Database, "inventory_2"),
        (Tone::Storage, "unarchive"),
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
