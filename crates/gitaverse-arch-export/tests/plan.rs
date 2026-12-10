//! Planning an export: the target, the files written and what happens to each, the bytes outside
//! the markers, running it twice, refused markers.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test assertions")]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_arch_export::{
    Changes, END_MARKER, ExportTarget, FileChange, FileWrite, LINK_END_MARKER, LINK_START_MARKER,
    START_MARKER, choose_target, plan_export, render,
};
use gitaverse_arch_model::{ArchModel, ExportPrefs, ExportSections};
use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;
use support::{fixture, shop_changes};

fn docs() -> ExportTarget {
    ExportTarget::Docs {
        path: "docs/architecture.md".to_owned(),
    }
}

fn existing(files: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
    files
        .iter()
        .map(|(p, t)| ((*p).to_owned(), t.map(ToOwned::to_owned)))
        .collect()
}

fn plan(
    model: &ArchModel,
    target: &ExportTarget,
    files: &[(&str, Option<&str>)],
) -> Vec<FileWrite> {
    plan_export(
        model,
        &ExportSections::default(),
        target,
        &existing(files),
        None,
    )
    .unwrap()
}

/// Runs the plan again on its own output.
fn again(model: &ArchModel, target: &ExportTarget, writes: &[FileWrite]) -> Vec<FileWrite> {
    let files: BTreeMap<String, Option<String>> = writes
        .iter()
        .map(|w| (w.path.clone(), Some(w.after.clone())))
        .collect();
    plan_export(model, &ExportSections::default(), target, &files, None).unwrap()
}

fn region_lines(model: &ArchModel, doc_dir: &str) -> u32 {
    u32::try_from(
        render(model, &ExportSections::default(), doc_dir, None)
            .lines()
            .count(),
    )
    .unwrap()
}

#[test]
fn a_new_document_and_a_link_in_the_readme() {
    let model = fixture("shop");
    let readme = "# Shop\n\nAn online shop.\n";
    let writes = plan(
        &model,
        &docs(),
        &[("README.md", Some(readme)), ("docs/architecture.md", None)],
    );
    assert_eq!(writes.len(), 2);
    let doc = &writes[0];
    assert_eq!(doc.path, "docs/architecture.md");
    assert_eq!(doc.change, FileChange::NewFile);
    assert_eq!(doc.before, None);
    assert!(
        doc.after
            .starts_with("# Architecture\n\n<!-- gitaverse:architecture:start -->\n")
    );
    assert!(doc.after.ends_with("<!-- gitaverse:architecture:end -->\n"));
    assert_eq!(doc.region_lines, region_lines(&model, "docs"));
    assert!(doc.after.contains("](../services/api/package.json#L2)"));
    let link = &writes[1];
    assert_eq!(link.path, "README.md");
    assert_eq!(link.change, FileChange::LinkAdded);
    assert_eq!(link.region_lines, 1);
    assert_eq!(
        link.after,
        format!(
            "{readme}\n{LINK_START_MARKER}\nSee [Architecture](docs/architecture.md).\n{LINK_END_MARKER}\n"
        )
    );
    for w in again(&model, &docs(), &writes) {
        assert_eq!(w.change, FileChange::Unchanged, "{}", w.path);
    }
}

#[test]
fn a_repository_without_a_readme_gets_no_readme_write() {
    let model = fixture("shop");
    let writes = plan(&model, &docs(), &[("README.md", None)]);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].path, "docs/architecture.md");
    let writes = plan(&model, &docs(), &[]);
    assert_eq!(writes.len(), 1);
}

#[test]
fn a_link_is_replaced_in_place() {
    let model = fixture("shop");
    let readme =
        format!("a\n{LINK_START_MARKER}\nSee [Architecture](old.md).\n{LINK_END_MARKER}\nb\n");
    let writes = plan(&model, &docs(), &[("README.md", Some(&readme))]);
    assert_eq!(writes[1].change, FileChange::LinkReplaced);
    assert_eq!(
        writes[1].after,
        format!(
            "a\n{LINK_START_MARKER}\nSee [Architecture](docs/architecture.md).\n{LINK_END_MARKER}\nb\n"
        )
    );
}

#[test]
fn replacing_a_region_keeps_the_bytes_around_it_crlf_included() {
    let model = fixture("shop");
    let before = "# Doc\r\n\r\nHand-written intro.\r\n";
    let after = "\r\nHand-written end.  \r\n\r\n";
    let text = format!("{before}{START_MARKER}\r\nold\r\n{END_MARKER}{after}");
    let writes = plan(&model, &docs(), &[("docs/architecture.md", Some(&text))]);
    let w = &writes[0];
    assert_eq!(w.change, FileChange::RegionReplaced);
    assert!(w.after.starts_with(&format!("{before}{START_MARKER}\r\n")));
    assert!(w.after.ends_with(&format!("{END_MARKER}{after}")));
    assert!(
        !w.after.replace("\r\n", "").contains('\n'),
        "the region takes the file's CRLF"
    );
    assert_eq!(
        again(&model, &docs(), &writes)[0].change,
        FileChange::Unchanged
    );
}

#[test]
fn the_readme_target_with_and_without_markers() {
    let model = fixture("shop");
    let readme = "# Shop\n\nIntro.\n";
    let added = plan(
        &model,
        &ExportTarget::Readme,
        &[("README.md", Some(readme))],
    );
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].change, FileChange::RegionAdded);
    assert!(
        added[0]
            .after
            .starts_with(&format!("{readme}\n{START_MARKER}\n"))
    );
    assert_eq!(added[0].region_lines, region_lines(&model, ""));
    let replaced = plan(
        &model,
        &ExportTarget::Readme,
        &[(
            "README.md",
            Some(&format!("x\n{START_MARKER}\nold\n{END_MARKER}\ny\n")),
        )],
    );
    assert_eq!(replaced[0].change, FileChange::RegionReplaced);
    assert!(
        replaced[0]
            .after
            .starts_with(&format!("x\n{START_MARKER}\n## Architecture"))
    );
    assert!(replaced[0].after.ends_with(&format!("{END_MARKER}\ny\n")));
    for w in again(&model, &ExportTarget::Readme, &added) {
        assert_eq!(w.change, FileChange::Unchanged);
    }
    let created = plan(&model, &ExportTarget::Readme, &[]);
    assert_eq!(created[0].change, FileChange::NewFile);
    assert!(
        created[0]
            .after
            .starts_with(&format!("# shop\n\n{START_MARKER}\n"))
    );
}

#[test]
fn a_start_marker_without_its_end_is_refused() {
    let model = fixture("shop");
    let text = format!("intro\n{START_MARKER}\nhalf\n");
    let err = plan_export(
        &model,
        &ExportSections::default(),
        &ExportTarget::Readme,
        &existing(&[("README.md", Some(&text))]),
        None,
    )
    .unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
    assert!(format!("{err:?}").contains("README.md"), "{err:?}");
}

#[test]
fn a_readme_with_unbalanced_markers_is_refused_for_every_target() {
    let model = fixture("shop");
    for text in [
        format!("intro\n{START_MARKER}\nhalf\n"),
        format!("intro\n{END_MARKER}\n"),
        format!("intro\n{LINK_START_MARKER}\nhalf\n"),
        format!("intro\n{LINK_END_MARKER}\n{LINK_START_MARKER}\n"),
    ] {
        for target in [ExportTarget::Readme, docs()] {
            let err = plan_export(
                &model,
                &ExportSections::default(),
                &target,
                &existing(&[("README.md", Some(&text))]),
                None,
            )
            .unwrap_err();
            assert_eq!(
                err.code(),
                ErrorCode::InvalidArgument,
                "{target:?} {text:?}"
            );
            assert_eq!(err.message().key, "architecture.export.markers");
        }
    }
}

#[test]
fn the_changes_section_goes_into_the_region() {
    let model = fixture("shop");
    let (d, merged) = shop_changes();
    let changes = Changes {
        since: "v1",
        diff: &d,
        merged: &merged,
    };
    let with = plan_export(
        &model,
        &ExportSections::default(),
        &docs(),
        &existing(&[]),
        Some(&changes),
    )
    .unwrap();
    assert!(with[0].after.contains("### What changed since v1"));
    let without = plan(&model, &docs(), &[]);
    assert!(!without[0].after.contains("What changed"));
}

#[test]
fn the_empty_model_says_what_was_looked_for_in_six_sentences() {
    let writes = plan(&fixture("empty"), &docs(), &[]);
    let text = &writes[0].after;
    for sentence in [
        "No actors or external systems were found in this repository.",
        "No deployable units were found in this repository.",
        "No packages or modules were found in this repository.",
        "No schema sources were found in this repository.",
        "No key flows were found in this repository.",
        "No CI/CD workflows were found in this repository.",
    ] {
        assert!(text.contains(sentence), "{sentence}");
    }
    assert!(!text.contains("```mermaid"));
}

#[test]
fn the_target_follows_the_preference_then_the_readme() {
    let pref = |t: &str| ExportPrefs {
        target: Some(Arc::from(t)),
        ..ExportPrefs::default()
    };
    assert_eq!(
        choose_target(None, &pref("README.md")),
        ExportTarget::Readme
    );
    assert_eq!(
        choose_target(Some("# x\n"), &pref("doc/arch.md")),
        ExportTarget::Docs {
            path: "doc/arch.md".to_owned()
        }
    );
    let none = ExportPrefs::default();
    assert_eq!(
        choose_target(Some("# Short\n\nText.\n"), &none),
        ExportTarget::Readme
    );
    assert_eq!(choose_target(None, &none), docs());
    let long = "line\n".repeat(150);
    assert_eq!(choose_target(Some(&long), &none), docs());
    let short_149 = "line\n".repeat(149);
    assert_eq!(choose_target(Some(&short_149), &none), ExportTarget::Readme);
    let linked = format!(
        "# x\n{LINK_START_MARKER}\nSee [Architecture](docs/architecture.md).\n{LINK_END_MARKER}\n"
    );
    assert_eq!(choose_target(Some(&linked), &none), docs());
    let both = format!("{linked}{START_MARKER}\n{END_MARKER}\n");
    assert_eq!(choose_target(Some(&both), &none), ExportTarget::Readme);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_splice_keeps_the_text_before_and_after_the_region(
        before in "[^<]{0,200}",
        after in "[^<]{0,200}",
    ) {
        let model = fixture("empty");
        let text = format!("{before}{START_MARKER}\nold\n{END_MARKER}{after}");
        let writes = plan_export(
            &model,
            &ExportSections::default(),
            &ExportTarget::Readme,
            &existing(&[("README.md", Some(&text))]),
            None,
        )
        .unwrap();
        let out = &writes[0].after;
        let head = format!("{before}{START_MARKER}");
        let tail = format!("{END_MARKER}{after}");
        prop_assert!(out.starts_with(&head));
        prop_assert!(out.ends_with(&tail));
        prop_assert_eq!(out.matches(START_MARKER).count(), 1);
    }
}
