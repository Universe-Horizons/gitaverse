//! Colour in every flowchart: one class per node, every class defined where it is used and
//! nothing else defined, the legend listing exactly the tones the document uses, the kind always
//! also in words, the dashed class and "≈ " of an inferred part.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test assertions")]

mod support;

use std::collections::{BTreeMap, BTreeSet};

use gitaverse_arch_model::Tone;
use support::{MODELS, blocks, flowcharts, rendered, shop_with_changes};

fn documents() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = MODELS
        .iter()
        .map(|m| ((*m).to_owned(), rendered(m)))
        .collect();
    out.push(("shop-changes".to_owned(), shop_with_changes()));
    out
}

/// The tone a class name wears (`removed` shows none).
fn tone_of_class(class: &str) -> Option<Tone> {
    let name = class.strip_prefix("k_")?;
    let name = ["_approx", "_new", "_changed"]
        .iter()
        .fold(name, |n, suffix| n.strip_suffix(suffix).unwrap_or(n));
    Tone::KINDS
        .into_iter()
        .chain([Tone::Neutral])
        .find(|t| t.name() == name)
}

#[test]
fn every_node_has_exactly_one_class_and_every_class_is_defined_once() {
    for (name, doc) in documents() {
        for f in flowcharts(&doc) {
            let mut per_node: BTreeMap<&str, usize> = BTreeMap::new();
            for (id, _) in &f.classes {
                *per_node.entry(id.as_str()).or_default() += 1;
            }
            let ids: BTreeSet<&str> = f.nodes.iter().map(|(id, _)| id.as_str()).collect();
            assert_eq!(ids.len(), f.nodes.len(), "{name}: a node is defined twice");
            for id in &ids {
                assert_eq!(per_node.get(id), Some(&1), "{name}: {id} in\n{}", f.text);
            }
            assert_eq!(
                per_node.keys().copied().collect::<BTreeSet<_>>(),
                ids,
                "{name}: a class line names a node the block does not define"
            );
            let used: BTreeSet<&str> = f.classes.iter().map(|(_, c)| c.as_str()).collect();
            let defined: BTreeSet<&str> = f.defs.iter().map(String::as_str).collect();
            assert_eq!(
                used, defined,
                "{name}: classes used and defined differ in\n{}",
                f.text
            );
            let mut sorted = f.defs.clone();
            sorted.sort();
            assert_eq!(f.defs, sorted, "{name}: classDef lines are not sorted");
        }
    }
}

#[test]
fn the_legend_lists_exactly_the_tones_the_document_uses_in_palette_order() {
    for (name, doc) in documents() {
        let charts = flowcharts(&doc);
        let Some((legend, rest)) = charts.split_first() else {
            assert_eq!(name, "empty", "{name} has no flowchart");
            continue;
        };
        assert!(
            legend
                .nodes
                .iter()
                .all(|(id, _)| id.starts_with("g_legend_"))
        );
        let used: BTreeSet<Tone> = rest
            .iter()
            .flat_map(|f| f.classes.iter().filter_map(|(_, c)| tone_of_class(c)))
            .collect();
        let expected: Vec<String> = Tone::KINDS
            .into_iter()
            .chain([Tone::Neutral])
            .filter(|t| used.contains(t))
            .map(|t| format!("g_legend_{}", t.name()))
            .collect();
        let listed: Vec<String> = legend
            .nodes
            .iter()
            .map(|(id, _)| id.clone())
            .filter(|id| {
                ![
                    "g_legend_inferred",
                    "g_legend_new",
                    "g_legend_changed",
                    "g_legend_removed",
                ]
                .contains(&id.as_str())
            })
            .collect();
        assert_eq!(listed, expected, "{name}");
        for (id, label) in &legend.nodes {
            if let Some(tone) = Tone::KINDS
                .into_iter()
                .chain([Tone::Neutral])
                .find(|t| id == &format!("g_legend_{}", t.name()))
            {
                assert_eq!(label, &format!("[\"{}\"]", tone.label()));
            }
        }
        let inferred = rest
            .iter()
            .any(|f| f.classes.iter().any(|(_, c)| c.ends_with("_approx")));
        assert_eq!(
            legend.nodes.iter().any(|(id, _)| id == "g_legend_inferred"),
            inferred || doc.contains("≈ "),
            "{name}"
        );
        assert!(
            !legend.text.contains("-->"),
            "{name}: the legend has no drawn links"
        );
    }
}

#[test]
fn every_node_says_its_kind_in_words() {
    for (name, doc) in documents() {
        for f in flowcharts(&doc).iter().skip(1) {
            for (id, label) in &f.nodes {
                let (first, second) = label
                    .split_once("<br/>")
                    .unwrap_or_else(|| panic!("{name}: {id} has one line: {label}"));
                assert!(first.len() > 2, "{name}: {id} has no name");
                assert!(second.len() > 2, "{name}: {id} has no kind");
                assert_eq!(
                    label.matches('<').count(),
                    1,
                    "{name}: {id} holds a tag: {label}"
                );
            }
        }
    }
}

#[test]
fn an_inferred_part_has_the_dashed_class_and_the_mark() {
    let doc = rendered("shop");
    let mut seen = 0;
    for f in flowcharts(&doc).iter().skip(1) {
        let labels: BTreeMap<&str, &str> = f
            .nodes
            .iter()
            .map(|(id, l)| (id.as_str(), l.as_str()))
            .collect();
        for (id, class) in &f.classes {
            let label = labels[id.as_str()];
            assert_eq!(
                class.ends_with("_approx"),
                label.contains("≈ "),
                "{id}: {class} {label}"
            );
            seen += usize::from(class.ends_with("_approx"));
        }
    }
    assert!(seen >= 3, "the shop's worker and user are inferred");
    assert!(doc.contains("class ctr_services_worker_worker k_worker_approx;"));
    assert!(doc.contains("worker<br/>≈ Worker · BullMQ, Node.js"));
    assert!(doc.contains("class act_user k_actor_approx;"));
}

#[test]
fn a_component_takes_its_layers_colour_in_every_diagram() {
    let doc = rendered("workspace");
    let mut class_of: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in flowcharts(&doc) {
        for (id, class) in f.classes {
            if id.starts_with("cmp_") {
                class_of.entry(id).or_default().insert(class);
            }
        }
    }
    assert!(class_of.len() > 20);
    for (id, classes) in &class_of {
        assert_eq!(classes.len(), 1, "{id} wears {classes:?}");
    }
    // UI is the first layer (the service's colour), Core the fourth (object storage's).
    assert!(class_of["cmp_crates_ui_1"].contains("k_service"));
    assert!(class_of["cmp_crates_core_1"].contains("k_storage"));
}

#[test]
fn a_document_without_flowcharts_has_no_legend() {
    let doc = rendered("empty");
    assert!(!doc.contains("```mermaid"));
    assert!(!doc.contains("Legend"));
}

#[test]
fn entity_and_sequence_diagrams_carry_no_class() {
    for (name, doc) in documents() {
        for b in blocks(&doc) {
            if b.starts_with("erDiagram") || b.starts_with("sequenceDiagram") {
                assert!(!b.contains("classDef"), "{name}");
                assert!(!b.contains("class "), "{name}");
                assert!(!b.contains('#') || !b.contains(":#"), "{name}");
            }
        }
    }
}
