//! The saved document: its golden bytes, versions, overrides, export preferences, flows carried
//! over from a saved model, and summaries.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test assertions, and tests read fixture files"
)]

mod support;

use std::collections::BTreeMap;
use std::fs;

use gitaverse_arch_model::{
    ArchDocument, ArchSummary, ElementId, ExportPrefs, ExportSections, MODEL_VERSION, Origin,
    Override, apply_overrides, carry_flows, same_architecture, summary, validate,
};
use gitaverse_kernel::ErrorCode;
use gitaverse_test_support::golden::golden_dir;

use support::{api, s, sendgrid, shop, stripe, worker};

fn recording() -> bool {
    std::env::var_os("GOLDEN_RECORD").is_some_and(|v| v == "1")
}

fn shop_document() -> ArchDocument {
    let mut document = ArchDocument::new(shop());
    document.overrides.insert(
        api(),
        Override {
            name: Some(s("Orders API")),
            description: None,
            note: Some(s("Owned by the payments team")),
            hidden: false,
        },
    );
    document.overrides.insert(
        ElementId::component_package("tools/seed"),
        Override {
            hidden: true,
            ..Override::default()
        },
    );
    document.export = ExportPrefs {
        target: Some(s("docs/architecture.md")),
        sections: ExportSections {
            evidence: false,
            ..ExportSections::default()
        },
        changes_since: Some(s("v1")),
    };
    document
}

#[test]
fn the_shop_document_matches_its_golden_bytes() {
    let path = golden_dir(env!("CARGO_MANIFEST_DIR"), "document").join("shop.expected.json");
    let text = shop_document().to_json().unwrap();
    if recording() {
        fs::write(&path, &text).unwrap();
        return;
    }
    let expected = fs::read_to_string(&path).unwrap();
    assert_eq!(
        text, expected,
        "re-record with GOLDEN_RECORD=1 and review the diff"
    );
    assert_eq!(ArchDocument::from_json(&expected).unwrap(), shop_document());
}

#[test]
fn a_newer_version_is_refused_as_unsupported() {
    let text = shop_document().to_json().unwrap();
    let newer = text.replacen(
        &format!("\"version\": {MODEL_VERSION}"),
        &format!("\"version\": {}", MODEL_VERSION + 1),
        1,
    );
    assert_ne!(newer, text);
    let error = ArchDocument::from_json(&newer).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Unsupported);
    assert_eq!(error.message().key, "architecture.document.newer");
    // Nothing is returned that a caller could write back.
    let error = ArchDocument::from_json(&newer.replace("\"model\"", "\"modelX\"")).unwrap_err();
    assert_eq!(
        error.code(),
        ErrorCode::Unsupported,
        "the version is checked first"
    );
}

#[test]
fn an_unknown_schema_or_broken_text_is_a_parse_error() {
    let text = shop_document().to_json().unwrap();
    for bad in [
        text.replace("gitaverse.architecture", "something.else"),
        text.replacen("\"schema\": \"gitaverse.architecture\",", "", 1),
        text.replacen("\"version\": 1", "\"version\": 0", 1),
        text.replacen("\"version\": 1", "\"version\": \"1\"", 1),
        "not json".to_owned(),
        "[]".to_owned(),
        text.replacen("\"detectors\": 1", "\"detectors\": \"one\"", 1),
        text.replacen("\"id\": \"sys:system\"", "\"id\": \"nope:system\"", 1),
    ] {
        let error = ArchDocument::from_json(&bad).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ParseError, "{error:?}");
    }
}

#[test]
fn a_model_that_breaks_a_rule_is_a_parse_error_when_read() {
    let mut document = shop_document();
    document.model.components[0].layer = Some(s("nowhere/"));
    let text = document.to_json().unwrap();
    let error = ArchDocument::from_json(&text).unwrap_err();
    assert_eq!(error.code(), ErrorCode::ParseError);
    assert_eq!(error.message().key, "architecture.model.layer");
}

#[test]
fn overrides_rename_note_and_hide() {
    let document = shop_document();
    let mut overrides = document.overrides.clone();
    overrides.insert(
        ElementId::system(),
        Override {
            description: Some(s("The shop, as the team sees it")),
            hidden: true,
            ..Override::default()
        },
    );
    overrides.insert(
        stripe(),
        Override {
            hidden: true,
            ..Override::default()
        },
    );
    let (model, orphans) = apply_overrides(&document.model, &overrides);
    assert_eq!(orphans, Vec::<ElementId>::new());
    validate(&model).unwrap();
    let api_container = model.containers.iter().find(|c| c.id == api()).unwrap();
    assert_eq!(&*api_container.name, "Orders API");
    assert_eq!(
        api_container.note.as_deref(),
        Some("Owned by the payments team")
    );
    assert_eq!(
        model.system.description.as_deref(),
        Some("The shop, as the team sees it")
    );
    assert_eq!(model.system.id, ElementId::system(), "the system stays");
    assert!(
        !model
            .components
            .iter()
            .any(|c| c.id == ElementId::component_package("tools/seed"))
    );
    // Hiding Stripe takes its relation, the checkout flow that names it and the hint to it.
    assert!(!model.externals.iter().any(|e| e.id == stripe()));
    assert!(!model.relations.iter().any(|r| r.to == stripe()));
    assert!(
        !model
            .flows
            .iter()
            .any(|f| f.id == ElementId::flow("checkout"))
    );
    assert!(model.config.iter().all(|k| !k.hints.contains(&stripe())));
    // The discovered model is untouched.
    assert!(document.model.externals.iter().any(|e| e.id == stripe()));
}

#[test]
fn hiding_every_component_of_a_layer_drops_the_layer() {
    let model = shop();
    let overrides = BTreeMap::from([(
        ElementId::component_package("packages/shared"),
        Override {
            hidden: true,
            ..Override::default()
        },
    )]);
    let (hidden, _) = apply_overrides(&model, &overrides);
    assert_eq!(hidden.layers, vec![s("services/")]);
    validate(&hidden).unwrap();
}

#[test]
fn an_override_whose_element_is_gone_is_an_orphan() {
    let gone = ElementId::container("services/mailer", "mailer");
    let overrides = BTreeMap::from([
        (
            gone.clone(),
            Override {
                name: Some(s("Mailer")),
                ..Override::default()
            },
        ),
        (
            worker(),
            Override {
                name: Some(s("Jobs")),
                ..Override::default()
            },
        ),
    ]);
    let (model, orphans) = apply_overrides(&shop(), &overrides);
    assert_eq!(orphans, vec![gone]);
    assert_eq!(
        &*model
            .containers
            .iter()
            .find(|c| c.id == worker())
            .unwrap()
            .name,
        "Jobs"
    );
}

#[test]
fn export_preferences_round_trip_with_and_without_a_baseline() {
    let with = shop_document();
    let text = with.to_json().unwrap();
    assert!(text.contains("\"changesSince\": \"v1\""));
    assert_eq!(ArchDocument::from_json(&text).unwrap().export, with.export);

    let mut without = shop_document();
    without.export = ExportPrefs::default();
    let text = without.to_json().unwrap();
    assert!(!text.contains("changesSince"));
    assert!(!text.contains("\"target\""));
    assert_eq!(
        ArchDocument::from_json(&text).unwrap().export,
        ExportPrefs::default()
    );
    assert_eq!(ExportPrefs::default().sections, ExportSections::default());
    let sections = ExportSections::default();
    assert!(
        sections.context
            && sections.containers
            && sections.components
            && sections.data
            && sections.flows
            && sections.pipelines
            && sections.evidence
    );
}

#[test]
fn carry_flows_keeps_cited_flows_whose_parts_exist() {
    let saved = shop();
    let mut model = shop();
    model.flows.clear();
    let (carried, left_out) = carry_flows(&model, &saved);
    assert_eq!(left_out, 0);
    let ids: Vec<&str> = carried.flows.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(
        ids,
        ["flow:checkout"],
        "the deterministic deploy flow is never copied"
    );
    assert_eq!(carried.flows[0].origin, Origin::Model);
    validate(&carried).unwrap();

    // A flow that names an element the model no longer has is left out and counted.
    let mut model = shop();
    model.flows.clear();
    model.externals.retain(|e| e.id != stripe());
    model.relations.retain(|r| r.to != stripe());
    for k in &mut model.config {
        k.hints.retain(|h| *h != stripe());
    }
    validate(&model).unwrap();
    let (carried, left_out) = carry_flows(&model, &saved);
    assert_eq!(left_out, 1);
    assert_eq!(carried.flows.len(), 0);
}

#[test]
fn same_architecture_ignores_what_is_not_architecture() {
    let a = shop();
    let mut b = shop();
    b.detectors = 7;
    b.coverage.files_read += 100;
    b.containers[0].evidence[0].lines = None;
    assert!(same_architecture(&a, &b));
    let mut c = shop();
    c.externals.retain(|e| e.id != sendgrid());
    c.relations.retain(|r| r.to != sendgrid());
    assert!(!same_architecture(&a, &c));
}

#[test]
fn summary_counts_the_parts() {
    assert_eq!(
        summary(&shop()),
        ArchSummary {
            services: 3,
            data_stores: 3,
            external_systems: 3,
            components: 3,
            entities: 2,
            environments: 2,
            pipelines: 1,
            flows: 2,
            notes: 1,
        }
    );
}
