//! The "What changed" section: status classes, labels, link styles, the legend's status
//! entries and the table; the sentence when nothing changed; nothing of it without changes.

#![allow(clippy::unwrap_used, reason = "test assertions")]

mod support;

use gitaverse_arch_export::{Changes, render};
use gitaverse_arch_model::{ExportSections, diff, with_removed};
use support::{fixture, flowcharts, rendered, shop_changes, shop_with_changes};

fn section(doc: &str) -> &str {
    let start = doc.find("### What changed since v1").unwrap();
    let end = doc.find("### System context").unwrap();
    &doc[start..end]
}

#[test]
fn new_changed_and_removed_parts_wear_their_status() {
    let doc = shop_with_changes();
    let changes = section(&doc);
    for line in [
        "class ctr_services_worker_worker k_worker_new;",
        "class ext_sendgrid k_external_new;",
        "class ctr_compose_db k_database_changed;",
        "class ctr_services_legacy_legacy removed;",
        "class ctr_services_api_api k_service;",
        "worker<br/>NEW · ≈ Worker · BullMQ, Node.js",
        "SendGrid<br/>NEW · External email",
        "db<br/>CHANGED · Database · PostgreSQL",
        "legacy<br/>REMOVED · API · Node.js",
    ] {
        assert!(changes.contains(line), "missing {line}");
    }
    // Links: their prefixes and one linkStyle line per status, indexes in output order.
    let chart = &flowcharts(changes)[0];
    let links: Vec<&str> = chart
        .text
        .lines()
        .filter(|l| l.contains("-->") || l.contains("-.->"))
        .collect();
    let index = |needle: &str| links.iter().position(|l| l.contains(needle)).unwrap();
    // A new link's "+" is written as its entity code: Mermaid 11 reads a label that starts with
    // "+ " as a Markdown list and shows "Unsupported markdown: list" instead.
    let new = [
        index("\"#43; takes jobs\""),
        index("\"#43; sends #quot;receipt#quot; email\""),
    ];
    let removed = index("\"− reads orders (SQL)\"");
    assert!(
        chart
            .text
            .contains(&format!("linkStyle {},{} stroke:", new[0], new[1]))
    );
    assert!(chart.text.contains(&format!("linkStyle {removed} ")));
    assert_eq!(
        chart.text.matches("linkStyle").count(),
        2,
        "no changed link in the shop"
    );
}

#[test]
fn the_legend_lists_the_three_statuses() {
    let doc = shop_with_changes();
    let legend = &flowcharts(&doc)[0];
    let ids: Vec<&str> = legend.nodes.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        &ids[ids.len() - 3..],
        ["g_legend_new", "g_legend_changed", "g_legend_removed"]
    );
    assert!(
        legend
            .classes
            .contains(&("g_legend_new".to_owned(), "k_neutral_new".to_owned()))
    );
    assert!(legend.classes.contains(&(
        "g_legend_changed".to_owned(),
        "k_neutral_changed".to_owned()
    )));
    assert!(
        legend
            .classes
            .contains(&("g_legend_removed".to_owned(), "removed".to_owned()))
    );
}

#[test]
fn the_table_lists_every_change() {
    let doc = shop_with_changes();
    let changes = section(&doc);
    for row in [
        "| worker (container) | NEW | — |",
        "| SendGrid (external system) | NEW | — |",
        "| db (container) | CHANGED | Image: postgres:15 → postgres:16 |",
        "| legacy (container) | REMOVED | — |",
        "| legacy → db: reads orders (link) | REMOVED | — |",
        "| worker → redis: takes jobs (link) | NEW | — |",
        "| @shop/worker (component) | NEW | — |",
        "| SENDGRID_API_KEY (configuration name) | NEW | — |",
    ] {
        assert!(changes.contains(row), "missing {row}");
    }
    // An environment that changed has its row although the diagram does not draw it, and the
    // row names what is deployed instead of giving its ids.
    assert!(changes.contains(
        "| production (environment) | CHANGED | Deployments: api on fly.io in ams → \
         api on fly.io in ams, worker on fly.io in ams |"
    ));
}

#[test]
fn no_cell_of_the_table_holds_an_element_id() {
    let doc = shop_with_changes();
    let changes = section(&doc);
    let (_, merged) = shop_changes();
    let mut ids: Vec<String> = vec![merged.system.id.to_string()];
    ids.extend(merged.actors.iter().map(|x| x.id.to_string()));
    ids.extend(merged.externals.iter().map(|x| x.id.to_string()));
    ids.extend(merged.containers.iter().map(|x| x.id.to_string()));
    ids.extend(merged.components.iter().map(|x| x.id.to_string()));
    ids.extend(merged.entities.iter().map(|x| x.id.to_string()));
    ids.extend(merged.relations.iter().map(|x| x.id.to_string()));
    ids.extend(merged.environments.iter().map(|x| x.id.to_string()));
    for p in &merged.pipelines {
        ids.push(p.id.to_string());
        ids.extend(p.jobs.iter().map(|j| j.id.to_string()));
    }
    ids.extend(merged.flows.iter().map(|x| x.id.to_string()));
    ids.extend(merged.config.iter().map(|k| k.id().to_string()));
    let rows: Vec<&str> = changes
        .lines()
        .filter(|l| l.starts_with("| ") && !l.starts_with("| Part |"))
        .collect();
    assert!(rows.len() >= 8);
    for row in rows {
        for id in &ids {
            assert!(!row.contains(id.as_str()), "{id} in {row}");
        }
    }
}

#[test]
fn the_same_model_on_both_sides_is_one_sentence() {
    let shop = fixture("shop");
    let d = diff(&shop, &shop);
    let merged = with_removed(&shop, &shop, &d);
    let changes = Changes {
        since: "v1",
        diff: &d,
        merged: &merged,
    };
    let doc = render(&shop, &ExportSections::default(), "", Some(&changes));
    assert!(
        doc.contains(
            "### What changed since v1\n\nNothing changed since v1.\n\n### System context"
        )
    );
}

#[test]
fn without_changes_there_is_no_status() {
    for name in ["shop", "workspace", "empty"] {
        let doc = rendered(name);
        for absent in [
            "_new",
            "_changed",
            "classDef removed",
            "linkStyle",
            "What changed",
            "NEW",
            "REMOVED",
        ] {
            assert!(!doc.contains(absent), "{name} holds {absent}");
        }
    }
}
