//! Notes and "What was read": the last section of every document says which budgets were hit,
//! what was looked for and not found, the coverage notes that cite something and what is always
//! left out, with no count of files; the notes elements carry share one bullet per text.

#![allow(clippy::unwrap_used, reason = "test assertions")]

mod support;

use std::sync::Arc;

use gitaverse_arch_export::render;
use gitaverse_arch_model::{ArchModel, Cut, ExportSections, Note, NoteKind};
use support::{MODELS, fixture, rendered, shop_with_changes};

const LEFT_OUT: &str = "- Left out on purpose: test data folders (fixtures, testdata, golden, \
                        snapshots), test code, build scripts, benches and examples.";

fn documents() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = MODELS
        .iter()
        .map(|m| ((*m).to_owned(), rendered(m)))
        .collect();
    out.push(("shop-changes".to_owned(), shop_with_changes()));
    out
}

fn render_all(model: &ArchModel) -> String {
    render(model, &ExportSections::default(), "", None)
}

/// The section "What was read", from its heading to the end marker.
fn what_was_read(doc: &str) -> &str {
    let start = doc.find("### What was read\n\n").unwrap();
    let end = doc.find("<!-- gitaverse:architecture:end -->").unwrap();
    &doc[start..end]
}

/// The bullets of the section `heading`, when the document has it.
fn bullets<'a>(doc: &'a str, heading: &str) -> Vec<&'a str> {
    let Some(start) = doc.find(&format!("### {heading}\n")) else {
        return Vec::new();
    };
    doc[start..]
        .lines()
        .skip(1)
        .take_while(|l| !l.starts_with("### ") && !l.starts_with("<!--"))
        .filter(|l| l.starts_with("- "))
        .collect()
}

#[test]
fn every_document_ends_with_what_was_read_and_its_fixed_bullet() {
    for (name, doc) in documents() {
        let section = what_was_read(&doc);
        assert!(section.contains(LEFT_OUT), "{name}");
        // It is the last section, after the closing notes.
        let last_heading = doc.lines().rfind(|l| l.starts_with("### "));
        assert_eq!(last_heading, Some("### What was read"), "{name}");
        assert!(
            section.ends_with(&format!("{LEFT_OUT}\n\n")),
            "{name}: {section}"
        );
    }
}

#[test]
fn the_empty_document_has_the_section_too() {
    let doc = rendered("empty");
    let section = what_was_read(&doc);
    assert!(section.contains(
        "- Looked for and not found: Cargo manifests, compose files, Dockerfiles, HTTP routes \
         and queue consumers, configuration names, external systems, GitHub Actions workflows, \
         hosting files (fly.toml, vercel.json, netlify.toml, render.yaml), npm manifests, \
         Prisma schemas, a Procfile, SQL migrations."
    ));
    // The hand-written "none were found" note is gone: the section says it.
    assert!(!doc.contains("### Notes"));
}

#[test]
fn cuts_give_one_bullet_per_limit_and_none_of_their_detail() {
    let doc = rendered("workspace");
    let section = what_was_read(&doc);
    let model = fixture("workspace");
    assert_eq!(model.coverage.cuts.len(), 3, "two cuts share a limit");
    assert_eq!(
        bullets(&doc, "What was read")
            .iter()
            .filter(|b| b.starts_with("- Not everything was read"))
            .copied()
            .collect::<Vec<_>>(),
        [
            "- Not everything was read: the limit on elements per kind was reached.",
            "- Not everything was read: the limit on files read was reached.",
        ]
    );
    for cut in &model.coverage.cuts {
        assert!(!doc.contains(cut.detail.as_ref()), "{}", cut.detail);
    }
    assert!(!section.contains("left out)"));
}

#[test]
fn a_model_with_a_cut_says_so() {
    let mut model = fixture("shop");
    model.coverage.cuts.push(Cut {
        limit: Arc::from("bytes in all"),
        detail: Arc::from("2000000 bytes is the limit (9 files were left out)"),
    });
    let doc = render_all(&model);
    assert!(
        what_was_read(&doc)
            .contains("- Not everything was read: the limit on bytes in all was reached.")
    );
    assert!(!doc.contains("2000000"));
    assert!(!rendered("shop").contains("Not everything was read"));
}

#[test]
fn not_found_gives_the_words_and_an_unknown_name_as_it_is() {
    let doc = rendered("shop");
    assert!(what_was_read(&doc).contains(
        "- Looked for and not found: Cargo manifests, Kubernetes manifests, a Procfile, SQL \
         migrations.\n"
    ));
    let mut model = fixture("shop");
    model.coverage.not_found = ["future-detector", "gitlab-ci", "sea-orm", "terraform"]
        .into_iter()
        .map(Arc::from)
        .collect();
    assert!(what_was_read(&render_all(&model)).contains(
        "- Looked for and not found: future-detector, a GitLab CI pipeline, SeaORM entities, \
         Terraform files.\n"
    ));
    model.coverage.not_found.clear();
    assert!(!render_all(&model).contains("Looked for and not found"));
}

#[test]
fn a_coverage_note_that_cites_evidence_is_in_the_section_and_not_under_notes() {
    let doc = rendered("workspace");
    let text =
        "- 2 test programs are not deployables: workspace-test-askpass, workspace-test-child";
    assert!(what_was_read(&doc).contains(text));
    assert_eq!(doc.matches(text).count(), 1);
    assert!(!bullets(&doc, "Notes").contains(&text));
    // A coverage note about an element is listed there too, and not under its section.
    let mut model = fixture("shop");
    model.notes.push(Note {
        kind: NoteKind::Coverage,
        text: Arc::from(
            "services/api/fly.toml is not valid TOML (line 3), so nothing was read from it",
        ),
        about: vec![model.containers[0].id.clone()],
        evidence: Vec::new(),
    });
    let doc = render_all(&model);
    let line = "- services/api/fly.toml is not valid TOML (line 3), so nothing was read from it";
    assert!(what_was_read(&doc).contains(line));
    assert_eq!(doc.matches(line).count(), 1);
}

#[test]
fn a_coverage_note_without_about_and_evidence_is_nowhere() {
    let doc = rendered("workspace");
    let model = fixture("workspace");
    let counts: Vec<&Note> = model
        .notes
        .iter()
        .filter(|n| n.kind == NoteKind::Coverage && n.about.is_empty() && n.evidence.is_empty())
        .collect();
    assert_eq!(counts.len(), 2, "the pipeline's two count notes");
    for n in counts {
        assert!(!doc.contains(n.text.as_ref()), "{}", n.text);
    }
    assert!(!doc.contains("754"));
    assert!(!doc.contains("822"));
    assert!(!doc.contains("were not read"));
}

#[test]
fn no_document_holds_a_count_of_files() {
    for (name, doc) in documents() {
        // A count of files: a number, then "file(s)" or "test source file(s)".
        let words: Vec<&str> = doc.split_whitespace().collect();
        for three in words.windows(3) {
            if let [number, next, after] = three {
                let files = next.starts_with("file") || (*next == "test" && *after == "source");
                assert!(
                    !(number.chars().all(|c| c.is_ascii_digit()) && files),
                    "{name} holds {number} {next} {after}"
                );
            }
        }
    }
}

#[test]
fn elements_with_the_same_note_share_one_bullet() {
    // The workspace's two programs carry the same note.
    let doc = rendered("workspace");
    assert_eq!(
        bullets(&doc, "Containers and deployment"),
        ["- app, cli: Where this runs is not stated in this repository"]
    );
    // Different texts stay apart; the same text in one section is one bullet, in model order.
    let mut model = fixture("shop");
    let same = Arc::from("Looked for a health check: none.");
    for c in &mut model.containers {
        c.note = None;
    }
    let names: Vec<String> = model
        .containers
        .iter()
        .map(|c| c.name.to_string())
        .collect();
    model.containers[0].note = Some(Arc::clone(&same));
    model.containers[2].note = Some(Arc::clone(&same));
    model.containers[1].note = Some(Arc::from("Looked for a port: none."));
    let doc = render_all(&model);
    let list = bullets(&doc, "Containers and deployment");
    assert!(
        list.contains(
            &format!(
                "- {}, {}: Looked for a health check: none.",
                names[0], names[2]
            )
            .as_str()
        ),
        "{list:?}"
    );
    assert!(list.contains(&format!("- {}: Looked for a port: none.", names[1]).as_str()));
    assert_eq!(doc.matches("Looked for a health check: none.").count(), 1);
}
