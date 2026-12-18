//! The layout: deterministic, no overlaps, the lanes of each diagram, Components' layers and
//! bands, the caps, the group nodes, transitive reduction, placeholders, bounded work and the
//! keyboard.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::collections::BTreeSet;
use std::sync::Arc;

use proptest::prelude::*;

use super::*;
use crate::architecture::demo_model;
use crate::architecture::tests::{cmp, ctr, model, rel};

fn all_layouts(m: &ArchModel) -> Vec<ArchLayout> {
    Diagram::ALL
        .into_iter()
        .filter(|d| is_canvas(*d))
        .map(|d| arch_layout(m, None, d, &LayoutOptions::default()))
        .collect()
}

fn check_geometry(l: &ArchLayout) {
    for e in &l.edges {
        assert!(e.from < l.nodes.len() && e.to < l.nodes.len(), "{}", e.key);
    }
    for (i, a) in l.nodes.iter().enumerate() {
        for b in l.nodes.iter().skip(i + 1) {
            assert!(!a.rect.overlaps(&b.rect), "{} and {} overlap", a.key, b.key);
        }
        assert!(a.rect.right() <= l.width && a.rect.bottom() <= l.height);
        let lane = &l.lanes[a.lane];
        assert!(lane.nodes.contains(&i));
    }
    for (i, a) in l.lanes.iter().enumerate() {
        for b in l.lanes.iter().skip(i + 1) {
            assert!(
                !a.rect.overlaps(&b.rect),
                "lanes {} and {}",
                a.label,
                b.label
            );
        }
    }
    // Neighbours and the links of each part, against a brute-force reading of the links.
    for i in 0..l.nodes.len() {
        let mut ns: BTreeSet<usize> = BTreeSet::new();
        let mut es = Vec::new();
        for (k, e) in l.edges.iter().enumerate() {
            if e.from == i {
                ns.insert(e.to);
            }
            if e.to == i {
                ns.insert(e.from);
            }
            if e.from == i || e.to == i {
                es.push(k);
            }
        }
        assert_eq!(l.neighbours[i], ns.into_iter().collect::<Vec<_>>());
        assert_eq!(l.edges_of[i], es);
    }
}

#[test]
fn the_same_model_gives_the_same_picture_even_shuffled() {
    let m = demo_model();
    let first = all_layouts(&m);
    assert_eq!(first, all_layouts(&m));
    let mut shuffled = m.clone();
    shuffled.relations.reverse();
    shuffled.containers.reverse();
    shuffled.externals.reverse();
    shuffled.components.reverse();
    shuffled.entities.reverse();
    shuffled.pipelines.reverse();
    gitaverse_arch_model::canonicalize(&mut shuffled);
    assert_eq!(first, all_layouts(&shuffled));
}

#[test]
fn every_diagram_of_the_demo_has_sound_geometry() {
    for l in all_layouts(&demo_model()) {
        check_geometry(&l);
    }
}

#[test]
fn containers_puts_external_data_stores_with_the_data_stores() {
    let m = demo_model();
    let l = arch_layout(&m, None, Diagram::Containers, &LayoutOptions::default());
    let labels: Vec<&str> = l.lanes.iter().map(|x| x.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Clients and web apps",
            "APIs",
            "Workers and jobs",
            "Data stores",
            "External services"
        ]
    );
    let lane_of = |key: &str| {
        let n = &l.nodes[l.node_by_key(key).unwrap()];
        l.lanes[n.lane].label.as_str()
    };
    assert_eq!(lane_of("ext:aws-s3"), "Data stores");
    assert_eq!(lane_of("ext:stripe"), "External services");
    assert_eq!(lane_of("ctr:docker-compose.yml#db"), "Data stores");
    assert_eq!(lane_of("ctr:services/worker#worker"), "Workers and jobs");
    // An external part has the softer corners; the repository's own part does not.
    let s3 = &l.nodes[l.node_by_key("ext:aws-s3").unwrap()];
    assert_eq!(s3.shape, Shape::External);
    assert_eq!(s3.kind_line, "External · Object storage");
    let api = &l.nodes[l.node_by_key("ctr:services/api#api").unwrap()];
    assert_eq!(api.shape, Shape::Part);
    assert_eq!(api.kind_line, "API · Express, Node.js");
    assert_eq!(api.path.as_deref(), Some("services/api"));
    assert!((api.rect.w - CARD_W).abs() < 1e-9 && (api.rect.h - CARD_H).abs() < 1e-9);
    // The columns are LANE_GAP apart, the cards of a column ROW_GAP apart.
    let first = &l.lanes[0];
    assert!((first.rect.x - MARGIN).abs() < 1e-9);
    assert!((l.lanes[1].rect.x - (MARGIN + CARD_W + LANE_GAP)).abs() < 1e-9);
    let stores = &l.lanes[3];
    let a = &l.nodes[stores.nodes[0]].rect;
    let b = &l.nodes[stores.nodes[1]].rect;
    assert!((b.y - (a.bottom() + ROW_GAP)).abs() < 1e-9);
    assert!((a.y - (MARGIN + LANE_HEAD)).abs() < 1e-9);
}

#[test]
fn an_environment_dims_what_is_not_deployed_there_and_names_the_platform() {
    let m = demo_model();
    let options = LayoutOptions {
        environment: ElementId::parse("env:production"),
        ..LayoutOptions::default()
    };
    let l = arch_layout(&m, None, Diagram::Containers, &options);
    let node = |key: &str| &l.nodes[l.node_by_key(key).unwrap()];
    assert!(!node("ctr:services/api#api").dimmed);
    assert_eq!(node("ctr:services/api#api").extra, ["fly.io · fra"]);
    assert!(node("ctr:docker-compose.yml#db").dimmed);
    assert!((node("ctr:services/api#api").rect.h - (CARD_H + ENTITY_LINE)).abs() < 1e-9);
    check_geometry(&l);
}

/// Three layers listed bottom-up: App depends on Adapters and Core, Adapters on Core.
fn layered() -> ArchModel {
    model(|m| {
        m.layers = vec!["Core".into(), "Adapters".into(), "App".into()];
        m.components = vec![
            cmp("crates/app", Some("App")),
            cmp("crates/adapter-a", Some("Adapters")),
            cmp("crates/adapter-b", Some("Adapters")),
            cmp("crates/core-a", Some("Core")),
            cmp("crates/core-b", Some("Core")),
            cmp("crates/core-c", Some("Core")),
            cmp("tools/xtask", None),
        ];
        let id = |d: &str| ElementId::component_package(d);
        let dep = |a: &str, b: &str| rel(&id(a), &id(b), RelationKind::DependsOn, "depends on");
        m.relations = vec![
            dep("crates/app", "crates/adapter-a"),
            dep("crates/app", "crates/adapter-b"),
            dep("crates/app", "crates/core-a"),
            dep("crates/adapter-a", "crates/core-a"),
            dep("crates/adapter-b", "crates/core-b"),
            // core-a depends on core-b, which depends on core-c; and core-a on core-c, implied.
            dep("crates/core-a", "crates/core-b"),
            dep("crates/core-b", "crates/core-c"),
            dep("crates/core-a", "crates/core-c"),
        ];
    })
}

#[test]
fn components_stacks_a_layer_above_the_layers_it_depends_on() {
    let l = arch_layout(
        &layered(),
        None,
        Diagram::Components,
        &LayoutOptions::default(),
    );
    assert_eq!(l.orientation, Orientation::Bands);
    let labels: Vec<&str> = l.groups.iter().map(|g| g.label.as_str()).collect();
    assert_eq!(labels, ["App", "Adapters", "Core", "Other"]);
    for w in l.groups.windows(2) {
        assert!(w[0].rect.bottom() <= w[1].rect.y);
    }
    // The tones follow the legend order of the model's layers, not the stacking.
    let tones: Vec<Tone> = l.groups.iter().map(|g| g.tone).collect();
    assert_eq!(
        tones,
        [Tone::Queue, Tone::Cache, Tone::Service, Tone::Neutral]
    );
    // Within Core: a part another part of the layer depends on stands a band lower.
    let y = |key: &str| l.nodes[l.node_by_key(key).unwrap()].rect.y;
    assert!(y("cmp:crates/core-a") < y("cmp:crates/core-b"));
    assert!(y("cmp:crates/core-b") < y("cmp:crates/core-c"));
    // Transitive reduction: core-a → core-c is implied by core-a → core-b → core-c.
    let drawn: Vec<(&str, &str)> = l
        .edges
        .iter()
        .map(|e| (l.nodes[e.from].key.as_str(), l.nodes[e.to].key.as_str()))
        .collect();
    assert!(!drawn.contains(&("cmp:crates/core-a", "cmp:crates/core-c")));
    assert!(drawn.contains(&("cmp:crates/core-a", "cmp:crates/core-b")));
    assert!(!drawn.contains(&("cmp:crates/app", "cmp:crates/core-a")));
    let card = &l.nodes[0].rect;
    assert!((card.w - COMPONENT_W).abs() < 1e-9 && (card.h - COMPONENT_H).abs() < 1e-9);
    check_geometry(&l);
}

#[test]
fn a_band_holds_six_cards_at_the_most() {
    let m = model(|m| {
        m.layers = vec!["Core".into()];
        m.components = (0..8)
            .map(|i| cmp(&format!("crates/c{i}"), Some("Core")))
            .collect();
    });
    let l = arch_layout(&m, None, Diagram::Components, &LayoutOptions::default());
    let sizes: Vec<usize> = l.lanes.iter().map(|b| b.nodes.len()).collect();
    assert_eq!(sizes, [BAND_MAX, 2]);
    assert_eq!(l.groups.len(), 1);
    assert_eq!(l.groups[0].lanes, [0, 1]);
    let a = &l.nodes[l.lanes[0].nodes[0]].rect;
    let b = &l.nodes[l.lanes[0].nodes[1]].rect;
    assert!((b.x - (a.right() + SLOT_GAP)).abs() < 1e-9);
    let below = &l.nodes[l.lanes[1].nodes[0]].rect;
    assert!((below.y - (a.bottom() + BAND_GAP)).abs() < 1e-9);
    check_geometry(&l);
}

fn big_layer(n: usize) -> ArchModel {
    model(|m| {
        m.layers = vec!["Core".into()];
        m.components = (0..n)
            .map(|i| cmp(&format!("crates/c{i:02}"), Some("Core")))
            .collect();
        // c00 depends on every other part, so it is the most connected.
        let hub = ElementId::component_package("crates/c00");
        m.relations = (1..n)
            .map(|i| {
                rel(
                    &hub,
                    &ElementId::component_package(&format!("crates/c{i:02}")),
                    RelationKind::DependsOn,
                    "depends on",
                )
            })
            .collect();
    })
}

#[test]
fn components_folds_a_large_layer_into_a_group_node_that_opens() {
    let m = big_layer(30);
    let l = arch_layout(&m, None, Diagram::Components, &LayoutOptions::default());
    assert_eq!(l.nodes.len(), MAX_PER_LAYER + 1);
    let group = &l.nodes[l.node_by_key("group:Core").unwrap()];
    assert_eq!(group.shape, Shape::Group);
    assert_eq!(group.holds, 5);
    assert_eq!(group.title, "5 more in Core");
    assert_eq!(group.id, None);
    assert_eq!(group.tone, Tone::Service);
    // The links to folded parts end at the group node, once.
    let g = l.node_by_key("group:Core").unwrap();
    assert_eq!(l.edges.iter().filter(|e| e.to == g).count(), 1);
    assert!(l.node_by_key("cmp:crates/c00").is_some(), "the hub is kept");
    check_geometry(&l);
    let open = LayoutOptions {
        expanded: [group_key("Core")].into_iter().collect(),
        ..LayoutOptions::default()
    };
    let l = arch_layout(&m, None, Diagram::Components, &open);
    assert_eq!(l.nodes.len(), 30);
    assert!(l.node_by_key("group:Core").is_none());
    check_geometry(&l);
}

#[test]
fn development_links_are_drawn_only_when_asked() {
    let m = model(|m| {
        m.components = vec![cmp("crates/a", None), cmp("crates/b", None)];
        let (a, b) = (
            ElementId::component_package("crates/a"),
            ElementId::component_package("crates/b"),
        );
        let mut r = rel(&a, &b, RelationKind::DependsOn, "dev");
        r.id = ElementId::relation(&a, &b, RelationKind::DependsOn, Some("dev"));
        m.relations = vec![r];
    });
    let l = arch_layout(&m, None, Diagram::Components, &LayoutOptions::default());
    assert!(l.edges.is_empty());
    let dev = LayoutOptions {
        show_dev: true,
        ..LayoutOptions::default()
    };
    assert_eq!(
        arch_layout(&m, None, Diagram::Components, &dev).edges.len(),
        1
    );
}

#[test]
fn the_focus_container_narrows_components() {
    let m = demo_model();
    let options = LayoutOptions {
        focus_container: ElementId::parse("ctr:apps/web#web"),
        ..LayoutOptions::default()
    };
    let l = arch_layout(&m, None, Diagram::Components, &options);
    let keys: BTreeSet<&str> = l.nodes.iter().map(|n| n.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "cmp:apps/web",
            "cmp:packages/api-client",
            "cmp:packages/types"
        ]
        .into_iter()
        .collect()
    );
}

#[test]
fn the_caps_count_what_is_not_drawn() {
    let m = model(|m| {
        m.containers = (0..100)
            .map(|i| ctr(&format!("svc{i:03}"), ContainerKind::Api))
            .collect();
        let ids: Vec<ElementId> = m.containers.iter().map(|c| c.id.clone()).collect();
        // 250 links among the first 30 (each has more links than the other 70).
        let mut rels = Vec::new();
        'outer: for (i, a) in ids.iter().take(30).enumerate() {
            for b in ids.iter().take(30).skip(i + 1) {
                rels.push(rel(a, b, RelationKind::Calls, "calls"));
                if rels.len() == 250 {
                    break 'outer;
                }
            }
        }
        m.relations = rels;
    });
    let l = arch_layout(&m, None, Diagram::Containers, &LayoutOptions::default());
    assert_eq!(l.nodes.len(), MAX_PARTS);
    assert_eq!(l.hidden_parts, 20);
    assert_eq!(l.edges.len(), MAX_LINKS);
    assert_eq!(l.hidden_links, 50);
    assert_eq!(
        left_out_text(&l).as_deref(),
        Some("20 more parts and 50 links are not drawn; the outline lists them all.")
    );
    check_geometry(&l);
    assert_eq!(
        left_out_text(&arch_layout(
            &demo_model(),
            None,
            Diagram::Containers,
            &LayoutOptions::default()
        )),
        None
    );
}

#[test]
fn the_left_out_line_counts_in_words() {
    let mut l = ArchLayout {
        hidden_parts: 34,
        hidden_links: 120,
        ..ArchLayout::default()
    };
    assert_eq!(
        left_out_text(&l).as_deref(),
        Some("34 more parts and 120 links are not drawn; the outline lists them all.")
    );
    l.hidden_parts = 1;
    l.hidden_links = 0;
    assert_eq!(
        left_out_text(&l).as_deref(),
        Some("1 more part is not drawn; the outline lists them all.")
    );
    l.hidden_parts = 0;
    l.hidden_links = 3;
    assert_eq!(
        left_out_text(&l).as_deref(),
        Some("3 more links are not drawn; the outline lists them all.")
    );
}

#[test]
fn an_empty_diagram_says_what_was_looked_for() {
    let m = model(|_| {});
    for (d, text) in [
        (
            Diagram::Context,
            "No actors or external systems were found in this repository.",
        ),
        (
            Diagram::Containers,
            "No deployable units were found in this repository.",
        ),
        (
            Diagram::Components,
            "No packages or modules were found in this repository.",
        ),
        (
            Diagram::Data,
            "No schema sources were found in this repository.",
        ),
        (
            Diagram::Pipelines,
            "No CI/CD workflows were found in this repository.",
        ),
    ] {
        let l = arch_layout(&m, None, d, &LayoutOptions::default());
        assert!(l.nodes.is_empty(), "{d:?}");
        assert_eq!(l.placeholder.as_deref(), Some(text), "{d:?}");
        assert_eq!(placeholder_text(d), text);
    }
    for d in [Diagram::Overview, Diagram::Flows] {
        assert_eq!(
            arch_layout(&m, None, d, &LayoutOptions::default()),
            ArchLayout {
                diagram: d,
                ..ArchLayout::default()
            }
        );
    }
}

/// Every card of every canvas diagram of `m` (with `options`) has room for its rows: the name
/// row, the kind line and its card lines, its border and 4 px above and below.
fn check_rows_fit(m: &ArchModel, options: &LayoutOptions, what: &str) {
    for d in Diagram::ALL.into_iter().filter(|d| is_canvas(*d)) {
        let l = arch_layout(m, None, d, options);
        for n in &l.nodes {
            let lines = f64::from(u32::try_from(n.card_lines().len()).unwrap());
            let need = CARD_NAME_ROW + CARD_LINE * (1.0 + lines) + 2.0 + 8.0;
            assert!(
                need <= n.rect.h + 1e-9,
                "{what}, {d:?}: the card of {} is {} high and needs {need}",
                n.key,
                n.rect.h
            );
            assert!((n.rows_height() + CARD_CHROME - need).abs() < 1e-9);
        }
    }
}

#[test]
fn every_card_has_room_for_its_rows() {
    let m = demo_model();
    check_rows_fit(&m, &LayoutOptions::default(), "the demo");
    let env = m.environments.first().map(|e| e.id.clone());
    assert!(env.is_some());
    let with_env = LayoutOptions {
        environment: env,
        ..LayoutOptions::default()
    };
    check_rows_fit(&m, &with_env, "the demo in an environment");
    // A part with a path and the platform of the environment shows both.
    let l = arch_layout(&m, None, Diagram::Containers, &with_env);
    assert!(
        l.nodes
            .iter()
            .any(|n| n.path.is_some() && !n.extra.is_empty() && n.card_lines().len() == 2)
    );
    // An entity of 12 fields and a system of 9 services.
    let mut big = demo_model();
    let entity = big.entities.first_mut().unwrap();
    let field = entity.fields.first().cloned().unwrap();
    while entity.fields.len() < 12 {
        let mut f = field.clone();
        f.name = Arc::from(format!("extra{}", entity.fields.len()));
        f.primary = false;
        f.references = None;
        entity.fields.push(f);
    }
    let template = big
        .containers
        .iter()
        .find(|c| !c.kind.is_data_store())
        .cloned()
        .unwrap();
    while big
        .containers
        .iter()
        .filter(|c| !c.kind.is_data_store())
        .count()
        < 9
    {
        let mut c = template.clone();
        let name = format!("svc{}", big.containers.len());
        c.id = ElementId::container(&format!("services/{name}"), &name);
        c.name = Arc::from(name);
        big.containers.push(c);
    }
    check_rows_fit(&big, &LayoutOptions::default(), "a large entity and system");
    let ctx = arch_layout(&big, None, Diagram::Context, &LayoutOptions::default());
    let sys = &ctx.nodes[ctx.node_by_key("sys:system").unwrap()];
    assert_eq!(sys.card_lines().len(), MAX_SERVICES + 1);
    // The cards of an entity and of a component show no path; a part's does.
    let data = arch_layout(&big, None, Diagram::Data, &LayoutOptions::default());
    for n in &data.nodes {
        assert!(n.path.is_some() && n.card_lines().len() == n.extra.len());
    }
    assert!(
        data.nodes
            .iter()
            .any(|n| n.card_lines().len() == MAX_FIELDS + 1)
    );
    let comps = arch_layout(&m, None, Diagram::Components, &LayoutOptions::default());
    assert!(comps.nodes.iter().all(|n| n.card_lines().is_empty()));
    let api = arch_layout(&m, None, Diagram::Containers, &LayoutOptions::default());
    let api = &api.nodes[api.node_by_key("ctr:services/api#api").unwrap()];
    assert_eq!(api.card_lines(), [api.path.as_deref().unwrap()]);
}

#[test]
fn context_lifts_relations_to_the_system_and_lists_its_services() {
    let m = demo_model();
    let l = arch_layout(&m, None, Diagram::Context, &LayoutOptions::default());
    let labels: Vec<&str> = l.lanes.iter().map(|x| x.label.as_str()).collect();
    assert_eq!(labels, ["Actors", "System", "External systems"]);
    let sys = &l.nodes[l.node_by_key("sys:system").unwrap()];
    assert_eq!(sys.shape, Shape::System);
    assert_eq!(sys.extra, ["web", "api", "worker"]);
    assert!(sys.rect.h >= CARD_H);
    // api → Stripe and Stripe → api become the system and Stripe, both ways.
    let pairs: BTreeSet<(&str, &str)> = l
        .edges
        .iter()
        .map(|e| (l.nodes[e.from].key.as_str(), l.nodes[e.to].key.as_str()))
        .collect();
    assert!(pairs.contains(&("sys:system", "ext:stripe")));
    assert!(pairs.contains(&("ext:stripe", "sys:system")));
    assert!(pairs.contains(&("act:user", "sys:system")));
    check_geometry(&l);
}

#[test]
fn data_stands_entities_by_reference_depth_with_their_fields() {
    let m = demo_model();
    let l = arch_layout(&m, None, Diagram::Data, &LayoutOptions::default());
    let lane = |key: &str| l.nodes[l.node_by_key(key).unwrap()].lane;
    assert!(lane("ent:services/api/prisma#orderitem") < lane("ent:services/api/prisma#order"));
    assert!(lane("ent:services/api/prisma#order") < lane("ent:services/api/prisma#user"));
    let product = &l.nodes[l.node_by_key("ent:services/api/prisma#product").unwrap()];
    assert_eq!(product.shape, Shape::Entity);
    assert_eq!(product.extra.len(), MAX_FIELDS + 1);
    assert_eq!(product.extra[0], "id  Int  PK");
    assert_eq!(product.extra[MAX_FIELDS], "… 2 more");
    let h = ENTITY_HEAD + ENTITY_LINE * 7.0;
    assert!((product.rect.h - h).abs() < 1e-9);
    let order = &l.nodes[l.node_by_key("ent:services/api/prisma#order").unwrap()];
    assert_eq!(order.extra[1], "userId  Int  FK");
    check_geometry(&l);
}

#[test]
fn ci_cd_stands_triggers_jobs_by_depth_and_environments() {
    let m = demo_model();
    let l = arch_layout(&m, None, Diagram::Pipelines, &LayoutOptions::default());
    let labels: Vec<&str> = l.lanes.iter().map(|x| x.label.as_str()).collect();
    assert_eq!(labels, ["Triggers", "Jobs", "Then", "Then", "Environments"]);
    let lane = |key: &str| l.nodes[l.node_by_key(key).unwrap()].lane;
    assert_eq!(lane("job:.github/workflows/deploy.yml#build-image"), 1);
    assert_eq!(
        lane("job:.github/workflows/deploy.yml#deploy-production"),
        3
    );
    assert_eq!(lane("env:production"), 4);
    let trigger = &l.nodes[l
        .node_by_key("trigger:pipe:.github/workflows/deploy.yml#0")
        .unwrap()];
    assert_eq!(trigger.title, "tag v*");
    assert_eq!(trigger.id, None);
    assert_eq!(trigger.name, "tag v*, trigger");
    check_geometry(&l);
}

#[test]
fn a_large_model_is_laid_out_in_bounded_steps() {
    // 500 components in five layers, each depending on the next five (a stable pseudo-random
    // pattern), and 500 containers.
    let m = model(|m| {
        m.layers = (0..5).map(|i| format!("L{i}").into()).collect();
        m.components = (0..500)
            .map(|i| cmp(&format!("crates/c{i:03}"), Some(&format!("L{}", i % 5))))
            .collect();
        let id = |i: usize| ElementId::component_package(&format!("crates/c{i:03}"));
        let mut seed: u64 = 7;
        for i in 0..500 {
            for _ in 0..2 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let j = usize::try_from(seed >> 33).unwrap() % 500;
                if j != i {
                    m.relations
                        .push(rel(&id(i), &id(j), RelationKind::DependsOn, "depends on"));
                }
            }
        }
        m.containers = (0..500)
            .map(|i| ctr(&format!("s{i:03}"), ContainerKind::Worker))
            .collect();
        m.relations.dedup_by(|a, b| a.id == b.id);
    });
    for d in [Diagram::Components, Diagram::Containers] {
        let l = arch_layout(&m, None, d, &LayoutOptions::default());
        assert!(l.nodes.len() <= MAX_PARTS, "{d:?}");
        assert!(l.edges.len() <= MAX_LINKS, "{d:?}");
        assert!(l.hidden_parts > 0, "{d:?}");
        assert!(l.visits < 3_000_000, "{d:?}: {} visits", l.visits);
        check_geometry(&l);
    }
}

#[test]
fn the_keys_move_to_the_nearest_part_in_their_direction() {
    let m = demo_model();
    let l = arch_layout(&m, None, Diagram::Containers, &LayoutOptions::default());
    let at = |key: &str| l.node_by_key(key).unwrap();
    let first = arch_first(&l).unwrap();
    assert_eq!(first, l.lanes[0].nodes[0]);
    assert_eq!(arch_last(&l), l.lanes.last().unwrap().nodes.last().copied());
    // Down runs along the column.
    let stores = &l.lanes[3].nodes;
    assert_eq!(arch_move(&l, stores[0], Move::Down), Some(stores[1]));
    assert_eq!(arch_move(&l, stores[1], Move::Up), Some(stores[0]));
    // Right crosses to the next column.
    let web = at("ctr:apps/web#web");
    let next = arch_move(&l, web, Move::Right).unwrap();
    assert_eq!(l.nodes[next].lane, 1);
    assert_eq!(arch_move(&l, web, Move::Left), None);
}

proptest! {
    #[test]
    fn the_keys_never_leave_the_drawn_parts(
        diagram in 0usize..5,
        start in 0usize..40,
        moves in proptest::collection::vec(0u8..4, 0..30),
    ) {
        let m = demo_model();
        let d = [Diagram::Context, Diagram::Containers, Diagram::Components, Diagram::Data, Diagram::Pipelines][diagram];
        let l = arch_layout(&m, None, d, &LayoutOptions::default());
        let mut at = start % l.nodes.len();
        for k in moves {
            let dir = [Move::Up, Move::Down, Move::Left, Move::Right][usize::from(k)];
            if let Some(next) = arch_move(&l, at, dir) {
                prop_assert!(next < l.nodes.len());
                prop_assert_ne!(next, at);
                at = next;
            }
        }
    }
}

#[test]
fn diagram_of_names_the_tab_that_draws_an_element() {
    let m = demo_model();
    for (text, d) in [
        ("act:user", Diagram::Context),
        ("sys:system", Diagram::Context),
        ("ctr:services/api#api", Diagram::Containers),
        ("ext:stripe", Diagram::Containers),
        ("cmp:apps/web", Diagram::Components),
        ("ent:services/api/prisma#order", Diagram::Data),
        ("pipe:.github/workflows/ci.yml", Diagram::Pipelines),
        ("env:staging", Diagram::Pipelines),
        ("flow:deploy", Diagram::Flows),
        ("cfg:API_URL", Diagram::Overview),
    ] {
        assert_eq!(
            diagram_of(&m, &ElementId::parse(text).unwrap()),
            d,
            "{text}"
        );
    }
    let r = m
        .relations
        .iter()
        .find(|r| r.kind == RelationKind::References)
        .unwrap();
    assert_eq!(diagram_of(&m, &r.id), Diagram::Data);
}

#[test]
fn a_node_carries_its_accessible_name_description_and_tooltip() {
    let m = demo_model();
    let l = arch_layout(&m, None, Diagram::Containers, &LayoutOptions::default());
    let node = |key: &str| &l.nodes[l.node_by_key(key).unwrap()];
    assert_eq!(node("ctr:services/api#api").name, "api, service");
    assert_eq!(
        node("ext:aws-s3").name,
        "Amazon S3, object storage, external"
    );
    assert_eq!(
        node("ctr:services/worker#worker").name,
        "worker, worker, approximate"
    );
    assert_eq!(
        node("ctr:services/worker#worker").description,
        "Worker · BullMQ, Node.js, services/worker"
    );
    assert_eq!(
        node("ctr:services/worker#worker").tooltip(),
        "worker\nWorker · BullMQ, Node.js\nservices/worker"
    );
    let c = arch_layout(&m, None, Diagram::Context, &LayoutOptions::default());
    assert_eq!(
        c.nodes[c.node_by_key("act:user").unwrap()].name,
        "Customer, actor, a guess"
    );
    let k = arch_layout(&m, None, Diagram::Components, &LayoutOptions::default());
    assert_eq!(
        k.nodes[k.node_by_key("cmp:apps/web").unwrap()].name,
        "web, component, layer Apps"
    );
}

// ------------------------------------------------------------------ Components as the mock

/// Components' bands (ui-spec.md section 5, the mock): every layer's background has the same
/// left edge and width, each band is centred in it (the room left and right of it equal within
/// half a pixel), every card lies inside its layer's background, every link ends on its card's
/// edge and no route passes through a card.
fn check_bands(l: &ArchLayout) {
    assert_eq!(l.orientation, Orientation::Bands);
    let first = l.groups.first().expect("a layer").rect;
    for g in &l.groups {
        assert!(
            (g.rect.x - first.x).abs() < 1e-9 && (g.rect.w - first.w).abs() < 1e-9,
            "{} is {:?}, the first layer {first:?}",
            g.key,
            g.rect
        );
        for &li in &g.lanes {
            let lane = &l.lanes[li];
            let cards: Vec<Rect> = lane.nodes.iter().map(|i| l.nodes[*i].rect).collect();
            let left = cards.iter().map(|r| r.x).fold(f64::INFINITY, f64::min);
            let right = cards
                .iter()
                .map(Rect::right)
                .fold(f64::NEG_INFINITY, f64::max);
            let (room_l, room_r) = (left - g.rect.x, g.rect.right() - right);
            assert!(
                (room_l - room_r).abs() <= 0.5,
                "band {li} of {}: {room_l} left of it, {room_r} right",
                g.key
            );
            for r in &cards {
                assert!(
                    r.x >= g.rect.x
                        && r.right() <= g.rect.right()
                        && r.y >= g.rect.y
                        && r.bottom() <= g.rect.bottom(),
                    "a card {r:?} outside {} {:?}",
                    g.key,
                    g.rect
                );
            }
        }
    }
    for e in &l.edges {
        let to = l.nodes[e.to].rect;
        let tip = e.route.arrow[0];
        let on_edge = (tip.y - to.y).abs() < 1e-6
            || (tip.y - to.bottom()).abs() < 1e-6
            || (tip.x - to.x).abs() < 1e-6
            || (tip.x - to.right()).abs() < 1e-6;
        assert!(to.contains(tip) && on_edge, "{} ends at {tip:?}", e.key);
        for n in &l.nodes {
            let inside = Rect {
                x: n.rect.x + 0.5,
                y: n.rect.y + 0.5,
                w: n.rect.w - 1.0,
                h: n.rect.h - 1.0,
            };
            for (_, p) in &e.route.table {
                assert!(!inside.contains(*p), "{} crosses {} at {p:?}", e.key, n.key);
            }
        }
    }
    check_geometry(l);
}

/// Three layers of three, two and one cards, as the demo's Apps, Shared and Other.
fn three_two_one() -> ArchModel {
    model(|m| {
        m.layers = vec!["Shared".into(), "Apps".into()];
        m.components = vec![
            cmp("apps/web", Some("Apps")),
            cmp("apps/api", Some("Apps")),
            cmp("apps/worker", Some("Apps")),
            cmp("packages/db", Some("Shared")),
            cmp("packages/types", Some("Shared")),
            cmp("tools/test-utils", None),
        ];
        let id = |d: &str| ElementId::component_package(d);
        let dep = |a: &str, b: &str| rel(&id(a), &id(b), RelationKind::DependsOn, "depends on");
        m.relations = vec![
            dep("apps/web", "packages/types"),
            dep("apps/api", "packages/db"),
            dep("apps/worker", "packages/db"),
            dep("apps/worker", "tools/test-utils"),
        ];
    })
}

#[test]
fn every_layer_is_as_wide_as_the_widest_and_centres_its_bands() {
    let l = arch_layout(
        &three_two_one(),
        None,
        Diagram::Components,
        &LayoutOptions::default(),
    );
    let sizes: Vec<usize> = l.lanes.iter().map(|b| b.nodes.len()).collect();
    assert_eq!(sizes, [3, 2, 1]);
    check_bands(&l);
    // The picture keeps its width: the widest band and the margins.
    let widest = 3.0 * COMPONENT_W + 2.0 * SLOT_GAP + 2.0 * GROUP_PAD;
    assert!((l.groups[0].rect.w - widest).abs() < 1e-9);
    assert!((l.width - (widest + 2.0 * MARGIN)).abs() < 1e-9);
    // The one card of Other stands in the middle.
    let lone = l.nodes[l.lanes[2].nodes[0]].rect;
    assert!((lone.center().x - l.groups[2].rect.center().x).abs() < 1e-9);
    // The order within a band is that of the crossings' sweeps, left to right.
    let xs: Vec<f64> = l.lanes[0]
        .nodes
        .iter()
        .map(|i| l.nodes[*i].rect.x)
        .collect();
    assert!(xs.windows(2).all(|w| w[0] < w[1]));
    // The strip above a layer's first band stays LANE_HEAD.
    for g in &l.groups {
        let band = &l.lanes[g.lanes[0]];
        assert!((band.rect.y - (g.rect.y + LANE_HEAD)).abs() < 1e-9);
    }
}

#[test]
fn the_demo_and_larger_layers_keep_their_bands_centred() {
    let demo = demo_model();
    for options in [
        LayoutOptions::default(),
        LayoutOptions {
            show_dev: true,
            ..LayoutOptions::default()
        },
    ] {
        check_bands(&arch_layout(&demo, None, Diagram::Components, &options));
    }
    check_bands(&arch_layout(
        &layered(),
        None,
        Diagram::Components,
        &LayoutOptions::default(),
    ));
    let big = big_layer(30);
    check_bands(&arch_layout(
        &big,
        None,
        Diagram::Components,
        &LayoutOptions::default(),
    ));
    let open = LayoutOptions {
        expanded: [group_key("Core")].into_iter().collect(),
        ..LayoutOptions::default()
    };
    check_bands(&arch_layout(&big, None, Diagram::Components, &open));
}

/// Components named `names`, in no layer.
fn named(names: &[&str]) -> ArchModel {
    model(|m| {
        m.components = names
            .iter()
            .map(|n| cmp(&format!("crates/{n}"), None))
            .collect();
    })
}

/// What the cards of `m`'s Components draw, by full name.
fn card_titles(
    m: &ArchModel,
    diff: Option<&ModelDiff>,
    options: &LayoutOptions,
) -> BTreeMap<String, String> {
    arch_layout(m, diff, Diagram::Components, options)
        .nodes
        .iter()
        .map(|n| (n.title.clone(), n.card_title.clone()))
        .collect()
}

fn pairs(items: &[(&str, &str)]) -> BTreeMap<String, String> {
    items
        .iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

#[test]
fn a_component_card_leaves_out_the_prefix_every_name_shares() {
    let m = named(&["acme-core", "acme-ui-model", "acme-git-read"]);
    assert_eq!(
        card_titles(&m, None, &LayoutOptions::default()),
        pairs(&[
            ("acme-core", "core"),
            ("acme-ui-model", "ui-model"),
            ("acme-git-read", "git-read"),
        ])
    );
    // The prefix is cut back to its last separator: "acme-adapter-" is shared by two only.
    let m = named(&["acme-adapter-claude", "acme-adapter-git", "acme-ui-model"]);
    assert_eq!(
        card_titles(&m, None, &LayoutOptions::default()),
        pairs(&[
            ("acme-adapter-claude", "adapter-claude"),
            ("acme-adapter-git", "adapter-git"),
            ("acme-ui-model", "ui-model"),
        ])
    );
    // The full name stays everywhere else: the title, the tooltip and the accessible name.
    let l = arch_layout(&m, None, Diagram::Components, &LayoutOptions::default());
    let n = &l.nodes[l.node_by_key("cmp:crates/acme-ui-model").unwrap()];
    assert_eq!(n.title, "acme-ui-model");
    assert!(
        n.tooltip().starts_with("acme-ui-model\n"),
        "{}",
        n.tooltip()
    );
    assert!(n.name.starts_with("acme-ui-model, "), "{}", n.name);
}

#[test]
fn nothing_is_left_out_when_a_name_is_the_prefix_or_two_parts_share_it() {
    let full = |names: &[&str]| -> BTreeMap<String, String> {
        names
            .iter()
            .map(|n| ((*n).to_owned(), (*n).to_owned()))
            .collect()
    };
    for names in [
        &["acme", "acme-core", "acme-ui-model", "acme-git-read"][..],
        &["acme-core", "acme-ui-model"][..],
        &["a-core", "a-ui", "a-git"][..],
        &["core", "ui", "git"][..],
    ] {
        assert_eq!(
            card_titles(&named(names), None, &LayoutOptions::default()),
            full(names),
            "{names:?}"
        );
    }
    // The demo's seven components keep their names, and so does every other diagram's card.
    let demo = demo_model();
    for l in all_layouts(&demo) {
        for n in &l.nodes {
            assert_eq!(n.card_title, n.title, "{:?} {}", l.diagram, n.key);
        }
    }
    let k = arch_layout(&demo, None, Diagram::Components, &LayoutOptions::default());
    assert_eq!(k.nodes.len(), 7);
}

#[test]
fn a_removed_component_counts_for_the_prefix_while_it_is_drawn() {
    let base = named(&["acme-core", "acme-ui-model", "acme-git-read", "legacy-cli"]);
    let shown = named(&["acme-core", "acme-ui-model", "acme-git-read"]);
    let (diff, merged) = super::super::since::compare(&base, &BTreeMap::new(), &shown);
    let drawn = card_titles(&merged, Some(&diff), &LayoutOptions::default());
    assert_eq!(
        drawn.get("legacy-cli").map(String::as_str),
        Some("legacy-cli")
    );
    assert_eq!(
        drawn.get("acme-core").map(String::as_str),
        Some("acme-core"),
        "the removed legacy-cli shares no prefix"
    );
    let hidden = LayoutOptions {
        show_removed: false,
        ..LayoutOptions::default()
    };
    assert_eq!(
        card_titles(&merged, Some(&diff), &hidden),
        pairs(&[
            ("acme-core", "core"),
            ("acme-ui-model", "ui-model"),
            ("acme-git-read", "git-read"),
        ])
    );
}

#[test]
fn the_shared_prefix_ends_after_a_separator_on_a_character_boundary() {
    assert_eq!(shared_prefix(&["a.b.c", "a.b.d", "a.b.e"]), Some(4));
    assert_eq!(shared_prefix(&["über-a", "über-b", "über-c"]), Some(6));
    assert_eq!(shared_prefix(&["é-core", "é-ui", "é-git"]), None);
    assert_eq!(shared_prefix(&["src/x", "src/y", "src/z"]), Some(4));
    assert_eq!(shared_prefix(&["ns::a", "ns::b", "ns::c"]), Some(4));
    assert_eq!(shared_prefix(&["my_a", "my_b", "my_c"]), Some(3));
    assert_eq!(shared_prefix(&["acme-x", "acme-y", "acmez"]), None);
    assert_eq!(shared_prefix(&[]), None);
}
