//! The lint over the rendered documents, over arbitrary text, and the size caps of the
//! components diagrams.

#![allow(clippy::unwrap_used, reason = "test assertions")]

mod support;

use gitaverse_arch_export::lint;
use proptest::prelude::*;
use support::{MODELS, fixture, flowcharts, rendered, shop_with_changes};

#[test]
fn every_rendered_document_passes_the_lint() {
    for name in MODELS {
        assert_eq!(lint(&rendered(name)), Vec::new(), "{name}");
    }
    assert_eq!(lint(&shop_with_changes()), Vec::new(), "shop-changes");
}

#[test]
fn a_components_diagram_holds_at_most_25_nodes_and_says_what_it_folded() {
    let model = fixture("workspace");
    let doc = rendered("workspace");
    let section = &doc[doc.find("### Components").unwrap()..doc.find("### Data model").unwrap()];
    let charts = flowcharts(section);
    assert_eq!(
        charts.len(),
        2,
        "one per container: the desktop app and the CLI"
    );
    for chart in &charts {
        assert!(chart.nodes.len() <= 25, "{} nodes", chart.nodes.len());
    }
    // The desktop app holds every component: the kept ones plus the folded counts are all of them.
    let app = &charts[0];
    let members = model
        .components
        .iter()
        .filter(|c| {
            c.containers
                .iter()
                .any(|x| x.as_str() == "ctr:crates/app#app")
        })
        .count();
    assert!(members > 25);
    let mut drawn = 0;
    let mut folded = 0;
    for (id, label) in &app.nodes {
        if id.starts_with("g_more_") {
            let n: usize = label
                .trim_start_matches("[\"")
                .split(' ')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            assert!(label.contains(" more in "), "{label}");
            folded += n;
        } else {
            drawn += 1;
        }
    }
    assert_eq!(app.nodes.len(), 25);
    assert_eq!(drawn + folded, members);
    // The CLI fits: nothing is folded.
    assert!(
        charts[1]
            .nodes
            .iter()
            .all(|(id, _)| !id.starts_with("g_more_"))
    );
}

#[test]
fn development_and_implied_links_are_left_out() {
    let doc = rendered("workspace");
    // core-2 -> core-3 is a dev dependency; ui-1 -> application-1 is implied by ui-1 -> api-1
    // -> application-1.
    assert!(!doc.contains("cmp_crates_core_2 --> cmp_crates_core_3"));
    assert!(!doc.contains("cmp_crates_ui_1 --> cmp_crates_application_1"));
    let shop = rendered("shop");
    assert!(
        !shop.contains("cmp_services_worker --> cmp_packages_shared"),
        "dev"
    );
    assert!(
        !shop.contains("cmp_services_api --> cmp_packages_db"),
        "implied"
    );
    assert!(shop.contains("cmp_services_api --> cmp_packages_shared"));
}

fn mermaid_like() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("```mermaid\n".to_owned()),
        Just("```\n".to_owned()),
        Just("flowchart LR\n".to_owned()),
        Just("sequenceDiagram\n".to_owned()),
        Just("erDiagram\n".to_owned()),
        Just("subgraph ".to_owned()),
        Just("end\n".to_owned()),
        Just("alt x\n".to_owned()),
        Just("classDef k fill:#".to_owned()),
        Just("class a k;\n".to_owned()),
        Just("linkStyle 9 ".to_owned()),
        Just("a[\"".to_owned()),
        Just("\"]".to_owned()),
        Just(" --> ".to_owned()),
        Just("|\"".to_owned()),
        Just("{{(([[".to_owned()),
        Just(":::".to_owned()),
        "\\PC{0,12}",
    ];
    proptest::collection::vec(piece, 0..40).prop_map(|v| v.concat())
}

proptest! {
    #[test]
    fn the_lint_never_panics_on_arbitrary_text(text in "\\PC*") {
        let _ = lint(&text);
        let _ = lint(&format!("```mermaid\n{text}\n```\n"));
    }

    #[test]
    fn the_lint_never_panics_on_mermaid_like_text(text in mermaid_like()) {
        let _ = lint(&text);
    }
}

#[test]
fn a_diagram_over_the_size_limit_is_folded_and_says_so() {
    let mut model = fixture("shop");
    let template = model.containers[2].clone();
    for i in 0..3000 {
        let mut c = template.clone();
        let name = format!("service-with-a-rather-long-name-{i:04}");
        c.id = gitaverse_arch_model::ElementId::container(&format!("services/{name}"), &name);
        c.name = name.as_str().into();
        model.containers.push(c);
    }
    gitaverse_arch_model::canonicalize(&mut model);
    let doc = gitaverse_arch_export::render(
        &model,
        &gitaverse_arch_model::ExportSections::default(),
        "",
        None,
    );
    assert_eq!(lint(&doc), Vec::new());
    assert!(
        doc.contains("This diagram leaves out "),
        "the containers diagram says so"
    );
    for block in support::blocks(&doc) {
        assert!(block.chars().count() <= 45_000);
    }
}
