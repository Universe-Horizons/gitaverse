//! End to end with the export (E): each fixture discovered and rendered with
//! `gitaverse_arch_export::render`, against `tests/golden/e2e/<fixture>.expected.txt` (`.txt` on
//! purpose: `cargo xtask check-docs` reads every `.md`; `GOLDEN_RECORD=1` rewrites them), with
//! no lint issue; the colours of the shop's parts; and the shop's third version with what
//! changed since its first.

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
use gitaverse_arch_model::{ExportSections, diff, mermaid_id, with_removed};

use support::{FIXTURES, fixture_model, golden, golden_text};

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
    let id = |text: &str| mermaid_id(&gitaverse_arch_model::ElementId::parse(text).unwrap());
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

    let id = |text: &str| mermaid_id(&gitaverse_arch_model::ElementId::parse(text).unwrap());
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
}
