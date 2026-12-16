//! End to end with the export (E): each fixture discovered and rendered with
//! `gitaverse_arch_export::render`, against `tests/golden/e2e/<fixture>.expected.txt` (`.txt` on
//! purpose: `cargo xtask check-docs` reads every `.md`; `GOLDEN_RECORD=1` rewrites them), with
//! no lint issue; the colours of the shop's parts; the shop's layers in the legend and what was
//! read; and the shop's third version with what changed since its first, named without ids.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests read fixture and golden files"
)]

mod support;

use gitaverse_arch_export::{Changes, lint, render};
use std::collections::{BTreeMap, BTreeSet};

use gitaverse_arch_model::{
    ElementId, ExportSections, diff, mermaid_id, tone_of_container, tone_of_external, with_removed,
};

use support::{FIXTURES, NEW_FIXTURES, fixture_model, golden, golden_text};

/// The Mermaid blocks of a document.
fn blocks(doc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in doc.lines() {
        match (&mut current, line.trim()) {
            (None, "```mermaid") => current = Some(String::new()),
            (Some(_), "```") => out.extend(current.take()),
            (Some(text), _) => {
                text.push_str(line);
                text.push('\n');
            }
            (None, _) => {}
        }
    }
    out
}

/// The node definitions of a flowchart block: `(node id, label)`.
fn nodes(block: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in block.lines().skip(1) {
        let t = line.trim();
        let skip = [
            "classDef ",
            "class ",
            "subgraph ",
            "linkStyle ",
            "style ",
            "direction ",
        ];
        if t == "end" || skip.iter().any(|s| t.starts_with(s)) {
            continue;
        }
        if ["-->", "-.->", "~~~", "---", "==>"]
            .iter()
            .any(|a| t.contains(a))
        {
            continue;
        }
        let id: String = t
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let rest = &t[id.len()..];
        if id.is_empty() || !rest.starts_with(['[', '(', '{', '>']) {
            continue;
        }
        let (Some(a), Some(b)) = (rest.find('"'), rest.rfind('"')) else {
            continue;
        };
        out.push((id, rest[a + 1..b].to_owned()));
    }
    out
}

/// The class a node wears in a block (`class <node> <class>;`).
fn class_of(block: &str, node: &str) -> Option<String> {
    block.lines().find_map(|l| {
        let t = l.trim().strip_prefix("class ")?;
        let (n, c) = t.split_once(' ')?;
        (n == node).then(|| c.trim_end_matches(';').to_owned())
    })
}

/// The text of the section `heading` (a `### ` line) up to the next `### ` heading.
fn section<'a>(doc: &'a str, heading: &str) -> &'a str {
    let start = doc
        .find(&format!("\n### {heading}\n"))
        .unwrap_or_else(|| panic!("the section {heading:?}"));
    let body = &doc[start + 1..];
    let end = body[4..].find("\n### ").map_or(body.len(), |i| i + 4);
    &body[..end]
}

/// The cells of the rows of the Markdown tables of `text`, header and separator rows left out.
fn table_cells(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| l.starts_with('|') && !l.starts_with("| ---") && !l.starts_with("| Part |"))
        .flat_map(|l| {
            l.trim_matches('|')
                .split(" | ")
                .map(|c| c.trim().to_owned())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Every element id of `model`, as text.
fn ids_of(model: &gitaverse_arch_model::ArchModel) -> Vec<String> {
    let mut ids = vec![model.system.id.as_str().to_owned()];
    ids.extend(model.actors.iter().map(|x| x.id.as_str().to_owned()));
    ids.extend(model.externals.iter().map(|x| x.id.as_str().to_owned()));
    ids.extend(model.containers.iter().map(|x| x.id.as_str().to_owned()));
    ids.extend(model.components.iter().map(|x| x.id.as_str().to_owned()));
    ids.extend(model.entities.iter().map(|x| x.id.as_str().to_owned()));
    ids.extend(model.relations.iter().map(|x| x.id.as_str().to_owned()));
    ids.extend(model.environments.iter().map(|x| x.id.as_str().to_owned()));
    for p in &model.pipelines {
        ids.push(p.id.as_str().to_owned());
        ids.extend(p.jobs.iter().map(|j| j.id.as_str().to_owned()));
    }
    ids.extend(model.flows.iter().map(|x| x.id.as_str().to_owned()));
    ids.extend(model.config.iter().map(|c| c.id().as_str().to_owned()));
    ids
}

/// Whether `text` holds what reads as an element id: a kind prefix (`ctr:`, `ext:`, …) at the
/// start or after a character that is not a letter, followed by something other than a space.
fn holds_id_shape(text: &str) -> bool {
    const PREFIXES: [&str; 12] = [
        "ctr", "ext", "env", "cmp", "job", "pipe", "ent", "act", "cfg", "flow", "rel", "sys",
    ];
    PREFIXES.iter().any(|p| {
        let needle = format!("{p}:");
        text.match_indices(&needle).any(|(at, _)| {
            let before_ok = text[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphabetic());
            let after_ok = text[at + needle.len()..]
                .chars()
                .next()
                .is_some_and(|c| c != ' ');
            before_ok && after_ok
        })
    })
}

#[test]
fn every_fixture_renders_as_its_golden_document_and_lints_clean() {
    for (name, dir) in FIXTURES {
        let m = fixture_model(dir);
        let doc = render(&m, &ExportSections::default(), "", None);
        assert_eq!(lint(&doc), [], "{name}");
        golden_text(&golden("e2e").join(format!("{name}.expected.txt")), &doc);
    }
}

#[test]
fn the_shop_wears_the_colours_of_its_kinds() {
    let m = fixture_model("polyglot/v3");
    let doc = render(&m, &ExportSections::default(), "", None);
    let blocks = blocks(&doc);
    let containers = blocks
        .iter()
        .find(|b| b.contains("ctr_services_api_api") && b.contains("ctr_compose_db"))
        .expect("the containers diagram");
    let id = |text: &str| mermaid_id(&ElementId::parse(text).unwrap());
    for (element, class) in [
        ("ctr:services/api#api", "k_service"),
        ("ctr:compose#db", "k_database"),
        ("ctr:compose#redis", "k_cache"),
        ("ext:stripe", "k_external"),
        ("ext:sendgrid", "k_external"),
    ] {
        assert_eq!(
            class_of(containers, &id(element)).as_deref(),
            Some(class),
            "{element}"
        );
    }
    let legend = blocks.first().expect("the legend");
    for word in ["Service or API", "Database", "Cache", "External"] {
        assert!(legend.contains(word), "the legend lists {word}");
    }
    let mut seen = 0;
    for b in blocks.iter().filter(|b| b.starts_with("flowchart")).skip(1) {
        for (node, label) in nodes(b) {
            seen += 1;
            let lines: Vec<&str> = label.split("<br/>").collect();
            assert!(
                lines.len() >= 2 && !lines[1].is_empty(),
                "{node}: the kind on the second line of {label:?}"
            );
        }
    }
    assert!(seen > 10, "{seen} nodes");
}

#[test]
fn the_shop_names_its_layers_in_the_legend_and_says_what_was_read() {
    let m = fixture_model("polyglot/v3");
    let doc = render(&m, &ExportSections::default(), "", None);
    let blocks = blocks(&doc);
    let legend = blocks.first().expect("the legend");
    // The class each layer's legend entry wears.
    let layer_class = |layer: &str| {
        let (node, _) = nodes(legend)
            .into_iter()
            .find(|(_, label)| *label == format!("Layer: {layer}"))
            .unwrap_or_else(|| panic!("the legend holds Layer: {layer}"));
        class_of(legend, &node).expect("the class of the legend entry")
    };
    let (services, packages) = (layer_class("services/"), layer_class("packages/"));
    assert_ne!(services, packages);
    for (class, layer) in [(&services, "services/"), (&packages, "packages/")] {
        assert!(class.starts_with("layer_"), "{layer} wears {class}");
    }
    let id = |text: &str| mermaid_id(&ElementId::parse(text).unwrap());
    for (element, class) in [
        ("cmp:services/api", &services),
        ("cmp:packages/shared", &packages),
    ] {
        let node = id(element);
        let worn: Vec<String> = blocks.iter().filter_map(|b| class_of(b, &node)).collect();
        assert!(!worn.is_empty(), "{element} is drawn");
        assert!(
            worn.iter().all(|c| c == class),
            "{element} wears {worn:?}, not {class}"
        );
    }
    let read = section(&doc, "What was read");
    assert!(
        read.contains(
            "- Looked for and not found: Cargo manifests, CloudFormation and SAM templates, \
             Diesel schemas, Django models, .NET solutions and projects, a GitLab CI pipeline, \
             Go modules, Helm charts, Maven and Gradle builds, Kubernetes manifests, a Procfile, \
             Pulumi projects, Python projects, SeaORM entities, SQL migrations, SQLAlchemy \
             models, Terraform files, TypeORM entities.\n"
        ),
        "{read}"
    );
    assert!(read.contains("- Left out on purpose: "), "{read}");
}

#[test]
fn the_shop_since_v1_shows_what_is_new_changed_and_removed() {
    let (v1, v3) = (fixture_model("polyglot/v1"), fixture_model("polyglot/v3"));
    let d = diff(&v1, &v3);
    let merged = with_removed(&v1, &v3, &d);
    let changes = Changes {
        since: "v1",
        diff: &d,
        merged: &merged,
    };
    let doc = render(&v3, &ExportSections::default(), "", Some(&changes));
    assert_eq!(lint(&doc), []);
    golden_text(&golden("e2e").join("polyglot-v1-to-v3.expected.txt"), &doc);

    let id = |text: &str| mermaid_id(&ElementId::parse(text).unwrap());
    let wears = |element: &str, suffix: &str| {
        blocks(&doc).iter().any(|b| {
            class_of(b, &id(element)).is_some_and(|c| {
                if suffix == "removed" {
                    c == "removed"
                } else {
                    c.ends_with(suffix)
                }
            })
        })
    };
    for element in [
        "ctr:services/worker#worker",
        "ctr:compose#redis",
        "ext:sendgrid",
        "ext:stripe",
    ] {
        assert!(wears(element, "_new"), "{element} is new");
    }
    assert!(wears("ctr:compose#db", "_changed"), "db changed");
    assert!(
        wears("ctr:services/mailer#mailer", "removed"),
        "mailer removed"
    );

    // The table of what changed names parts, never by their element ids.
    let cells = table_cells(section(&doc, "What changed since v1"));
    assert!(cells.len() > 30, "{} cells", cells.len());
    let ids: Vec<String> = ids_of(&v1).into_iter().chain(ids_of(&v3)).collect();
    for c in &cells {
        assert!(!holds_id_shape(c), "an element id in {c:?}");
        for i in &ids {
            assert!(!c.contains(i.as_str()), "{i} in {c:?}");
        }
    }
    let local = cells
        .iter()
        .position(|c| c == "local (environment)")
        .expect("the row of the environment local");
    assert!(
        cells[local + 2].starts_with("Deployments: db on Docker Compose, api on Docker Compose"),
        "{}",
        cells[local + 2]
    );
}

/// The kind of a class a node wears: `k_database_approx` and `k_service_new` are `database` and
/// `service`; `None` for a class of no kind (a layer, `removed`).
fn kind_of_class(class: &str) -> Option<&str> {
    let kind = class.strip_prefix("k_")?;
    Some(
        ["_approx", "_new", "_changed"]
            .iter()
            .find_map(|s| kind.strip_suffix(s))
            .unwrap_or(kind),
    )
}

#[test]
fn the_new_fixtures_wear_the_colours_of_their_kinds_and_the_legend_lists_what_is_drawn() {
    for dir in NEW_FIXTURES {
        let m = fixture_model(dir);
        let doc = render(&m, &ExportSections::default(), "", None);
        let blocks = blocks(&doc);
        // The kind each container and external system must wear.
        let mut expected: BTreeMap<String, &str> = BTreeMap::new();
        for c in &m.containers {
            expected.insert(mermaid_id(&c.id), tone_of_container(c.kind).name());
        }
        for e in &m.externals {
            expected.insert(mermaid_id(&e.id), tone_of_external(e.category).name());
        }
        let (legend, drawn) = blocks.split_first().expect("the legend");
        let mut worn: BTreeSet<String> = BTreeSet::new();
        let mut checked = 0;
        for b in drawn {
            for line in b.lines() {
                let Some((node, class)) = line
                    .trim()
                    .strip_prefix("class ")
                    .and_then(|t| t.split_once(' '))
                else {
                    continue;
                };
                let class = class.trim_end_matches(';');
                let Some(kind) = kind_of_class(class) else {
                    continue;
                };
                worn.insert(kind.to_owned());
                if let Some(want) = expected.get(node) {
                    checked += 1;
                    assert_eq!(kind, *want, "{dir}: {node} wears {class}");
                }
            }
        }
        assert!(
            checked >= m.containers.len() + m.externals.len(),
            "{dir}: {checked} nodes checked"
        );
        let listed: BTreeSet<String> = nodes(legend)
            .into_iter()
            .filter_map(|(node, _)| {
                node.strip_prefix("g_legend_")
                    .filter(|k| *k != "inferred" && !k.starts_with("layer_"))
                    .map(str::to_owned)
            })
            .collect();
        assert_eq!(
            listed, worn,
            "{dir}: the legend lists exactly the kinds drawn"
        );
    }

    // What infrastructure declares wears the colour of what it is.
    let m = fixture_model("infra-mini");
    let doc = render(&m, &ExportSections::default(), "", None);
    let blocks = blocks(&doc);
    let id = |text: &str| mermaid_id(&ElementId::parse(text).unwrap());
    for (element, kind) in [
        ("ctr:k8s#api", "service"),
        ("ctr:k8s#cleanup", "worker"),
        ("ctr:sam/functions/receipts#ReceiptsFunction", "service"),
        ("ctr:helm#postgresql", "database"),
        ("ext:mysql", "database"),
        ("ext:aws-dynamodb", "database"),
        ("ext:aws-s3", "storage"),
        ("ext:aws-sqs", "queue"),
    ] {
        let worn: Vec<String> = blocks
            .iter()
            .filter_map(|b| class_of(b, &id(element)))
            .collect();
        assert!(!worn.is_empty(), "{element} is drawn");
        assert!(
            worn.iter().all(|c| kind_of_class(c) == Some(kind)),
            "{element} wears {worn:?}, not {kind}"
        );
    }
}

#[test]
fn every_detector_of_every_fixture_says_in_words_what_it_looked_for() {
    for (name, dir) in FIXTURES {
        let m = fixture_model(dir);
        for d in &m.coverage.detectors {
            assert_ne!(
                gitaverse_arch_model::looked_for(d),
                &**d,
                "{name}: the detector {d} has no plain words"
            );
        }
    }
}
