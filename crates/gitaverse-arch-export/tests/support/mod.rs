//! The fixtures of the export's tests: hand-written models read from `tests/fixtures/`.

#![allow(
    dead_code,
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests read fixture files; each test binary uses a part of the support module"
)]

use std::fs;
use std::path::PathBuf;

use gitaverse_arch_export::{Changes, render};
use gitaverse_arch_model::{
    ArchModel, ExportSections, ModelDiff, canonicalize, diff, validate, with_removed,
};
use gitaverse_test_support::golden::golden_dir;

/// The three models of the golden documents.
pub(crate) const MODELS: [&str; 3] = ["shop", "workspace", "empty"];

/// `tests/fixtures/<name>.model.json`, canonical and valid.
pub(crate) fn fixture(name: &str) -> ArchModel {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(format!("{name}.model.json"));
    let text =
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let mut model: ArchModel = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("{} is not a model: {e}", path.display()));
    canonicalize(&mut model);
    validate(&model).unwrap_or_else(|e| panic!("{} does not validate: {e:?}", path.display()));
    model
}

/// `tests/golden/render`.
pub(crate) fn render_dir() -> PathBuf {
    golden_dir(env!("CARGO_MANIFEST_DIR"), "render")
}

/// True when the golden files are being recorded.
pub(crate) fn recording() -> bool {
    std::env::var_os("GOLDEN_RECORD").is_some_and(|v| v == "1")
}

/// Compares `actual` with `tests/golden/render/<name>.expected.txt`, or records it.
pub(crate) fn golden(name: &str, actual: &str) {
    let path = render_dir().join(format!("{name}.expected.txt"));
    if recording() {
        fs::create_dir_all(render_dir()).unwrap();
        fs::write(&path, actual).unwrap();
        return;
    }
    let expected = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "cannot read {}: {e} (record with GOLDEN_RECORD=1)",
            path.display()
        )
    });
    if expected != actual {
        let first = expected
            .lines()
            .zip(actual.lines())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| expected.lines().count().min(actual.lines().count()));
        panic!(
            "{name}: the rendered document differs from {} at line {} \
             (record with GOLDEN_RECORD=1 and review the diff)",
            path.display(),
            first + 1
        );
    }
}

/// The shop's comparison with `shop-before`: the diff and the merged model.
pub(crate) fn shop_changes() -> (ModelDiff, ArchModel) {
    let before = fixture("shop-before");
    let after = fixture("shop");
    let d = diff(&before, &after);
    let merged = with_removed(&before, &after, &d);
    (d, merged)
}

/// The shop rendered with its changes since "v1", at the repository's root.
pub(crate) fn shop_with_changes() -> String {
    let (d, merged) = shop_changes();
    let changes = Changes {
        since: "v1",
        diff: &d,
        merged: &merged,
    };
    render(
        &fixture("shop"),
        &ExportSections::default(),
        "",
        Some(&changes),
    )
}

/// `name` rendered with every section at the repository's root.
pub(crate) fn rendered(name: &str) -> String {
    render(&fixture(name), &ExportSections::default(), "", None)
}

/// The Mermaid blocks of a document: the text inside each fence.
pub(crate) fn blocks(document: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in document.lines() {
        match &mut current {
            None if line.trim() == "```mermaid" => current = Some(String::new()),
            None => {}
            Some(_) if line.trim() == "```" => out.push(current.take().unwrap()),
            Some(text) => {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    out
}

/// One node definition or class line of a flowchart block.
#[derive(Debug, Default)]
pub(crate) struct Flow {
    /// The block's text.
    pub(crate) text: String,
    /// The ids of the nodes it defines, in order, with their labels.
    pub(crate) nodes: Vec<(String, String)>,
    /// `class <id> <name>;` lines: id and class.
    pub(crate) classes: Vec<(String, String)>,
    /// The names its `classDef` lines define, in order.
    pub(crate) defs: Vec<String>,
}

/// The flowchart blocks of a document, read line by line.
pub(crate) fn flowcharts(document: &str) -> Vec<Flow> {
    blocks(document)
        .into_iter()
        .filter(|b| b.starts_with("flowchart"))
        .map(|text| {
            let mut f = Flow {
                text: text.clone(),
                ..Flow::default()
            };
            for line in text.lines().skip(1) {
                let t = line.trim().trim_end_matches(';');
                let word = t.split_whitespace().next().unwrap_or("");
                match word {
                    "classDef" => f.defs.push(t.split_whitespace().nth(1).unwrap().to_owned()),
                    "class" => {
                        let mut parts = t.split_whitespace().skip(1);
                        f.classes.push((
                            parts.next().unwrap().to_owned(),
                            parts.next().unwrap().to_owned(),
                        ));
                    }
                    "subgraph" | "end" | "linkStyle" => {}
                    _ if t.contains("-->") || t.contains("-.->") || t.contains("~~~") => {}
                    _ => {
                        let end = t.find(['[', '(', '{']).unwrap();
                        f.nodes.push((t[..end].to_owned(), t[end..].to_owned()));
                    }
                }
            }
            f
        })
        .collect()
}
