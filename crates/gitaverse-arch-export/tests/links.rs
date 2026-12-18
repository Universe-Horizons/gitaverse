//! Evidence links in a rendered document: relative to the document's folder, a line fragment
//! on every target but a Markdown file, spaces encoded.

mod support;

use gitaverse_arch_export::render;
use gitaverse_arch_model::ExportSections;
use support::fixture;

#[test]
fn links_from_the_root_and_from_docs() {
    let model = fixture("shop");
    let root = render(&model, &ExportSections::default(), "", None);
    let docs = render(&model, &ExportSections::default(), "docs", None);
    assert!(root.contains("[services/api/package.json:2](services/api/package.json#L2)"));
    assert!(docs.contains("[services/api/package.json:2](../services/api/package.json#L2)"));
    assert!(root.contains("[services/api/Dockerfile:1-6](services/api/Dockerfile#L1-L6)"));
    // A Markdown target: no fragment (check-docs would read it as a heading), space encoded.
    assert!(root.contains("[docs/deploy guide.md:12-15](docs/deploy%20guide.md)"));
    assert!(docs.contains("[docs/deploy guide.md:12-15](../docs/deploy%20guide.md)"));
    assert!(!docs.contains(".md#L"));
}

#[test]
fn evidence_tables_can_be_left_out() {
    let sections = ExportSections {
        evidence: false,
        ..ExportSections::default()
    };
    let doc = render(&fixture("shop"), &sections, "", None);
    assert!(!doc.contains("<details>"));
    assert!(doc.contains("```mermaid"));
}

#[test]
fn sections_that_are_off_are_left_out() {
    let sections = ExportSections {
        components: false,
        flows: false,
        ..ExportSections::default()
    };
    let doc = render(&fixture("shop"), &sections, "", None);
    assert!(!doc.contains("### Components"));
    assert!(!doc.contains("### Key flows"));
    assert!(doc.contains("### Data model"));
}
