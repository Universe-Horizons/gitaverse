//! What is shown (overrides on the discovered model, carried flows, orphans) and how the view
//! compares with the saved file.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::sync::Arc;

use super::*;
use crate::architecture::demo_model;
use crate::architecture::tests::{ev, view_of};
use crate::architecture::{
    Confidence, ContainerKind, ExportSections, Flow, FlowKind, FlowStep, Origin, StepKind,
};

fn id(text: &str) -> ElementId {
    ElementId::parse(text).unwrap()
}

fn rename(name: &str) -> Override {
    Override {
        name: Some(Arc::from(name)),
        ..Override::default()
    }
}

fn hide() -> Override {
    Override {
        hidden: true,
        ..Override::default()
    }
}

/// A flow from Claude between api and the database.
fn cited_flow() -> Flow {
    let api = id("ctr:services/api#api");
    let db = id("ctr:docker-compose.yml#db");
    Flow {
        id: ElementId::flow("checkout"),
        title: Arc::from("Checkout"),
        kind: FlowKind::Payment,
        participants: vec![api.clone(), db.clone()],
        steps: vec![FlowStep {
            from: api,
            to: db,
            message: Arc::from("write the order"),
            kind: StepKind::Store,
            evidence: vec![ev("services/api/src/orders.ts")],
        }],
        branches: Vec::new(),
        origin: Origin::Model,
        confidence: Confidence::Heuristic,
        note: None,
    }
}

#[test]
fn a_rename_and_a_hidden_part_reach_the_shown_model_and_never_raw() {
    let raw = demo_model();
    let before = raw.clone();
    let overrides: BTreeMap<ElementId, Override> = [
        (id("ctr:services/api#api"), rename("storefront-api")),
        (id("ext:sendgrid"), hide()),
    ]
    .into_iter()
    .collect();
    let (shown, orphans) = shown_model(&raw, None, &[], &overrides);
    assert_eq!(raw, before, "raw is untouched");
    assert!(orphans.is_empty());
    assert!(
        shown
            .containers
            .iter()
            .any(|c| c.name.as_ref() == "storefront-api")
    );
    assert!(
        !shown
            .externals
            .iter()
            .any(|e| e.name.as_ref() == "SendGrid")
    );
    assert!(raw.externals.iter().any(|e| e.name.as_ref() == "SendGrid"));
    // Its relations went with it.
    assert!(!shown.relations.iter().any(|r| r.to == id("ext:sendgrid")));
}

#[test]
fn an_override_whose_part_is_gone_is_an_orphan() {
    let overrides: BTreeMap<ElementId, Override> = [(id("ctr:services/gone#gone"), rename("x"))]
        .into_iter()
        .collect();
    let (shown, orphans) = shown_model(&demo_model(), None, &[], &overrides);
    assert_eq!(orphans, [id("ctr:services/gone#gone")]);
    assert_eq!(shown, demo_model());
}

#[test]
fn a_cited_flow_of_the_saved_model_is_carried_when_its_parts_exist() {
    let raw = demo_model();
    let mut saved = raw.clone();
    saved.flows.push(cited_flow());
    gitaverse_arch_model::canonicalize(&mut saved);
    let (shown, _) = shown_model(&raw, Some(&saved), &[], &BTreeMap::new());
    assert!(
        shown
            .flows
            .iter()
            .any(|f| f.id == ElementId::flow("checkout"))
    );
    // Not when a part of it is gone.
    let mut without_db = raw.clone();
    without_db
        .containers
        .retain(|c| c.id != id("ctr:docker-compose.yml#db"));
    without_db.relations.retain(|r| {
        r.from != id("ctr:docker-compose.yml#db") && r.to != id("ctr:docker-compose.yml#db")
    });
    let (shown, _) = shown_model(&without_db, Some(&saved), &[], &BTreeMap::new());
    assert!(
        !shown
            .flows
            .iter()
            .any(|f| f.id == ElementId::flow("checkout"))
    );
}

fn saved_view(doc: ArchDocument, raw: ArchModel) -> ArchView {
    let mut v = view_of(raw);
    v.saved_file = SavedFile::Present;
    v.overrides = Arc::new(doc.overrides.clone());
    v.export_prefs = doc.export.clone();
    v.saved_document = Some(Arc::new(doc));
    v
}

#[test]
fn the_saved_state_compares_parts_links_overrides_and_export_choices() {
    let raw = demo_model();
    let doc = ArchDocument::new(raw.clone());
    // Same, also when evidence lines moved and more files were listed.
    let mut moved = raw.clone();
    for c in &mut moved.containers {
        for e in &mut c.evidence {
            if let Some(l) = e.lines.as_mut() {
                l.start += 3;
            }
        }
    }
    moved.coverage.files_listed += 40;
    moved.detectors += 1;
    assert_eq!(
        saved_state(&saved_view(doc.clone(), moved)),
        SavedState::Same
    );
    // A part added differs.
    let mut added = raw.clone();
    added.containers.push(crate::architecture::tests::ctr(
        "billing",
        ContainerKind::Api,
    ));
    gitaverse_arch_model::canonicalize(&mut added);
    assert_eq!(
        saved_state(&saved_view(doc.clone(), added)),
        SavedState::Differs
    );
    // An override changed differs.
    let mut v = saved_view(doc.clone(), raw.clone());
    v.overrides = Arc::new(
        [(id("ctr:services/api#api"), rename("storefront"))]
            .into_iter()
            .collect(),
    );
    assert_eq!(saved_state(&v), SavedState::Differs);
    // An export choice changed differs.
    let mut v = saved_view(doc.clone(), raw.clone());
    v.export_prefs.target = Some(Arc::from("README.md"));
    assert_eq!(saved_state(&v), SavedState::Differs);
    let mut v = saved_view(doc.clone(), raw.clone());
    v.export_prefs.sections = ExportSections {
        evidence: false,
        ..ExportSections::default()
    };
    assert_eq!(saved_state(&v), SavedState::Differs);
    // A newer file, an unreadable one, none.
    let mut v = saved_view(doc.clone(), raw.clone());
    v.saved_file = SavedFile::Newer;
    assert_eq!(saved_state(&v), SavedState::Newer);
    v.saved_file = SavedFile::Invalid;
    assert_eq!(saved_state(&v), SavedState::Missing);
    v.saved_file = SavedFile::Missing;
    assert_eq!(saved_state(&v), SavedState::Missing);
}

#[test]
fn the_saved_document_holds_raw_plus_carried_flows_and_the_choices() {
    let raw = demo_model();
    let mut saved = raw.clone();
    saved.flows.push(cited_flow());
    gitaverse_arch_model::canonicalize(&mut saved);
    let mut doc = ArchDocument::new(saved);
    doc.overrides = [(id("ext:sendgrid"), hide())].into_iter().collect();
    let mut v = saved_view(doc, raw.clone());
    v.export_prefs.target = Some(Arc::from("docs/architecture.md"));
    let written = document_of(&v).unwrap();
    // The model is raw plus the carried flow: the hidden part is still in it.
    assert!(
        written
            .model
            .externals
            .iter()
            .any(|e| e.name.as_ref() == "SendGrid")
    );
    assert!(
        written
            .model
            .flows
            .iter()
            .any(|f| f.id == ElementId::flow("checkout"))
    );
    assert_eq!(written.overrides.len(), 1);
    assert_eq!(
        written.export.target.as_deref(),
        Some("docs/architecture.md")
    );
    // Saved as is, the view says Same.
    let mut after = v.clone();
    after.saved_document = Some(Arc::new(written));
    assert_eq!(saved_state(&after), SavedState::Same);
    assert_eq!(document_of(&ArchView::default()), None);
}
