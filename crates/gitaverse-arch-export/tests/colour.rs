//! Colour in every flowchart: one class per node, every class defined where it is used and
//! nothing else defined, a component in its layer's class, the legend listing exactly the kinds
//! and the layers the document uses, the kind always also in words, the dashed class and "≈ " of
//! an inferred part.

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

/// A class name without its style's suffix (`_approx`, `_new`, `_changed`).
fn base_class(class: &str) -> &str {
    ["_approx", "_new", "_changed"]
        .iter()
        .fold(class, |n, suffix| n.strip_suffix(suffix).unwrap_or(n))
}

/// The kind a class name names (`k_<kind>`), when it names one.
fn kind_of_class(class: &str) -> Option<Tone> {
    let name = base_class(class).strip_prefix("k_")?;
    Tone::KINDS
        .into_iter()
        .chain([Tone::Neutral])
        .find(|t| t.name() == name)
}

/// The layer rank a class name names (`layer_<rank>`), when it names one.
fn layer_of_class(class: &str) -> Option<usize> {
    base_class(class).strip_prefix("layer_")?.parse().ok()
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

/// The ids of the legend's last entries: "inferred" and the statuses.
const OTHER_ENTRIES: [&str; 4] = [
    "g_legend_inferred",
    "g_legend_new",
    "g_legend_changed",
    "g_legend_removed",
];

#[test]
fn the_legend_lists_exactly_the_kinds_and_the_layers_the_document_uses() {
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
        let worn: Vec<&str> = rest
            .iter()
            .flat_map(|f| f.classes.iter().map(|(_, c)| c.as_str()))
            .collect();
        // The kinds: exactly the k_<kind> classes nodes wear, in palette order then neutral.
        let kinds: BTreeSet<Tone> = worn.iter().filter_map(|c| kind_of_class(c)).collect();
        let expected_kinds: Vec<String> = Tone::KINDS
            .into_iter()
            .chain([Tone::Neutral])
            .filter(|t| kinds.contains(t))
            .map(|t| format!("g_legend_{}", t.name()))
            .collect();
        // The layers: exactly the layer_<rank> classes nodes wear, in rank order.
        let ranks: BTreeSet<usize> = worn.iter().filter_map(|c| layer_of_class(c)).collect();
        let expected_layers: Vec<String> = ranks
            .iter()
            .map(|r| format!("g_legend_layer_{r}"))
            .collect();
        let listed: Vec<&String> = legend
            .nodes
            .iter()
            .map(|(id, _)| id)
            .filter(|id| !OTHER_ENTRIES.contains(&id.as_str()))
            .collect();
        let (listed_layers, listed_kinds): (Vec<&String>, Vec<&String>) = listed
            .into_iter()
            .partition(|id| id.starts_with("g_legend_layer_"));
        assert_eq!(
            listed_kinds,
            expected_kinds.iter().collect::<Vec<_>>(),
            "{name}"
        );
        assert_eq!(
            listed_layers,
            expected_layers.iter().collect::<Vec<_>>(),
            "{name}"
        );
        // The kinds come first, the layers after them, then the other entries.
        let order: Vec<&str> = legend.nodes.iter().map(|(id, _)| id.as_str()).collect();
        let expected_order: Vec<&str> = expected_kinds
            .iter()
            .chain(&expected_layers)
            .map(String::as_str)
            .chain(OTHER_ENTRIES.into_iter().filter(|id| order.contains(id)))
            .collect();
        assert_eq!(order, expected_order, "{name}");
        let model = support::fixture(if name == "shop-changes" {
            "shop"
        } else {
            &name
        });
        for (id, label) in &legend.nodes {
            if let Some(tone) = Tone::KINDS
                .into_iter()
                .chain([Tone::Neutral])
                .find(|t| id == &format!("g_legend_{}", t.name()))
            {
                assert_eq!(label, &format!("[\"{}\"]", tone.label()));
                assert!(
                    legend
                        .classes
                        .contains(&(id.clone(), format!("k_{}", tone.name())))
                );
            }
            if let Some(rank) = id.strip_prefix("g_legend_layer_") {
                let rank: usize = rank.parse().unwrap();
                assert_eq!(
                    label,
                    &format!("[\"Layer: {}\"]", model.layers[rank]),
                    "{name}"
                );
                assert!(
                    legend
                        .classes
                        .contains(&(id.clone(), format!("layer_{rank}")))
                );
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
fn the_legend_puts_the_layers_in_rows_of_their_own() {
    let doc = rendered("workspace");
    let legend = &flowcharts(&doc)[0];
    let rows: Vec<&str> = legend
        .text
        .lines()
        .filter(|l| l.contains("~~~"))
        .map(str::trim)
        .collect();
    // No invisible link joins a kind or "inferred" to a layer: the layers have rows of their own.
    for row in &rows {
        let (a, b) = row.split_once(" ~~~ ").unwrap();
        assert_eq!(
            a.starts_with("g_legend_layer_"),
            b.starts_with("g_legend_layer_"),
            "{row}"
        );
    }
    assert!(rows.contains(&"g_legend_layer_0 ~~~ g_legend_layer_1"));
    assert!(rows.contains(&"g_legend_layer_3 ~~~ g_legend_layer_4"));
}

#[test]
fn the_workspace_legend_names_its_five_layers_and_no_kind_only_layers_wear() {
    let doc = rendered("workspace");
    let legend = &flowcharts(&doc)[0];
    let ids: Vec<&str> = legend.nodes.iter().map(|(id, _)| id.as_str()).collect();
    let layers: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| id.starts_with("g_legend_layer_"))
        .collect();
    assert_eq!(
        layers,
        [
            "g_legend_layer_0",
            "g_legend_layer_1",
            "g_legend_layer_2",
            "g_legend_layer_3",
            "g_legend_layer_4"
        ]
    );
    assert!(legend.text.contains("g_legend_layer_3[\"Layer: Core\"]"));
    // The layers borrow the colours of the service, the cache, the queue, object storage and
    // the database; no container, external system or entity of the workspace is one of the last
    // four, so the legend does not list them as kinds.
    for kind in ["queue", "cache", "database", "storage"] {
        assert!(
            !ids.contains(&format!("g_legend_{kind}").as_str()),
            "the legend lists {kind}"
        );
    }
    // The command-line program is a service: that kind is listed for it.
    assert!(ids.contains(&"g_legend_service"));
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
fn a_component_takes_its_layers_class_in_every_diagram() {
    let doc = rendered("workspace");
    let model = support::fixture("workspace");
    let mut class_of: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in flowcharts(&doc) {
        for (id, class) in f.classes {
            if id.starts_with("cmp_") || id.starts_with("g_more_") {
                class_of.entry(id).or_default().insert(class);
            }
        }
    }
    assert!(class_of.len() > 20);
    for (id, classes) in &class_of {
        assert_eq!(classes.len(), 1, "{id} wears {classes:?}");
    }
    // Every component wears layer_<rank> of its layer, never a kind's class.
    for c in &model.components {
        let node = gitaverse_arch_model::mermaid_id(&c.id);
        let Some(classes) = class_of.get(&node) else {
            continue;
        };
        let rank = c
            .layer
            .as_ref()
            .and_then(|l| model.layers.iter().position(|x| x == l));
        let expected = match rank {
            Some(r) if r < 10 => format!("layer_{r}"),
            _ => "k_neutral".to_owned(),
        };
        let class = classes.iter().next().unwrap();
        assert_eq!(base_class(class), expected, "{node}");
    }
    // UI is the first layer, Core the fourth.
    assert!(class_of["cmp_crates_ui_1"].contains("layer_0"));
    assert!(class_of["cmp_crates_core_1"].contains("layer_3"));
    // A folded group wears its layer's class too.
    let folds: Vec<(&String, &BTreeSet<String>)> = class_of
        .iter()
        .filter(|(id, _)| id.starts_with("g_more_"))
        .collect();
    assert!(!folds.is_empty(), "the workspace folds a layer");
    for (id, classes) in folds {
        let expected = match id.strip_prefix("g_more_").unwrap() {
            "other" => "k_neutral".to_owned(),
            rank => format!("layer_{rank}"),
        };
        assert!(classes.contains(&expected), "{id} wears {classes:?}");
    }
}

#[test]
fn a_component_without_a_layer_wears_the_neutral_class() {
    let doc = rendered("shop");
    let model = support::fixture("shop");
    let loose: Vec<String> = model
        .components
        .iter()
        .filter(|c| c.layer.is_none())
        .map(|c| gitaverse_arch_model::mermaid_id(&c.id))
        .collect();
    assert!(
        !loose.is_empty(),
        "the shop has a component without a layer"
    );
    for f in flowcharts(&doc) {
        for (id, class) in &f.classes {
            if loose.contains(id) {
                assert_eq!(base_class(class), "k_neutral", "{id}");
            } else if id.starts_with("cmp_") {
                assert!(class.starts_with("layer_"), "{id} wears {class}");
            }
        }
    }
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

/// The `#rrggbb` colours of a line.
fn hexes(line: &str) -> Vec<&str> {
    line.match_indices('#')
        .filter_map(|(i, _)| line.get(i..i + 7))
        .filter(|h| h.chars().skip(1).all(|c| c.is_ascii_hexdigit()))
        .collect()
}

#[test]
fn the_only_colours_are_the_palettes_and_the_four_status_colours() {
    let palette: BTreeSet<&str> = Tone::KINDS
        .into_iter()
        .chain([Tone::Neutral])
        .map(gitaverse_arch_export::doc_color)
        .flat_map(|c| [c.fill, c.stroke, c.ink])
        .collect();
    let mut status: BTreeSet<&str> = BTreeSet::new();
    let docs = documents();
    for (name, doc) in &docs {
        for line in doc.lines() {
            for hex in hexes(line) {
                if palette.contains(hex) {
                    continue;
                }
                // Any other colour belongs to a status: a removed part, a new or changed border,
                // a styled link.
                let t = line.trim();
                assert!(
                    t.starts_with("classDef removed ")
                        || t.starts_with("linkStyle ")
                        || (t.starts_with("classDef ")
                            && (t.contains("_new ") || t.contains("_changed "))),
                    "{name}: {hex} in {t}"
                );
                status.insert(hex);
            }
        }
    }
    assert_eq!(status.len(), 4, "{status:?}");
}
