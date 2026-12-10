//! The mapping of the core's architecture records to the view model's.

use gitaverse_application::architecture as core;
use gitaverse_ui_model::architecture::{
    ArchModel, ArchPhase, ExportChange, ExportChoice, SavedFile,
};

use super::architecture::{
    change_of, choice_of, choice_to_core, discovery_of, excerpt_of, export_file_of, phase_of,
    plan_of, saved_file_of,
};

#[test]
fn every_phase_maps_to_its_own() {
    assert_eq!(phase_of(core::Phase::Listing), ArchPhase::Listing);
    assert_eq!(phase_of(core::Phase::Reading), ArchPhase::Reading);
    assert_eq!(phase_of(core::Phase::Assembling), ArchPhase::Assembling);
}

#[test]
fn every_saved_file_maps_to_its_own() {
    assert_eq!(saved_file_of(core::SavedFile::Missing), SavedFile::Missing);
    assert_eq!(saved_file_of(core::SavedFile::Present), SavedFile::Present);
    assert_eq!(saved_file_of(core::SavedFile::Newer), SavedFile::Newer);
    assert_eq!(saved_file_of(core::SavedFile::Invalid), SavedFile::Invalid);
}

#[test]
fn every_export_change_maps_to_its_own() {
    let pairs = [
        (core::ExportChange::NewFile, ExportChange::NewFile),
        (core::ExportChange::RegionAdded, ExportChange::RegionAdded),
        (
            core::ExportChange::RegionReplaced,
            ExportChange::RegionReplaced,
        ),
        (core::ExportChange::LinkAdded, ExportChange::LinkAdded),
        (core::ExportChange::LinkReplaced, ExportChange::LinkReplaced),
        (core::ExportChange::Unchanged, ExportChange::Unchanged),
    ];
    for (from, to) in pairs {
        assert_eq!(change_of(from), to);
    }
}

#[test]
fn each_export_choice_maps_in_both_directions() {
    let pairs = [
        (core::ExportChoice::Readme, ExportChoice::Readme),
        (core::ExportChoice::Docs, ExportChoice::Docs),
        (
            core::ExportChoice::Other("notes/arch.md".to_owned()),
            ExportChoice::Other("notes/arch.md".to_owned()),
        ),
    ];
    for (c, v) in pairs {
        assert_eq!(choice_of(c.clone()), v);
        assert_eq!(choice_to_core(&v), c);
    }
}

#[test]
fn a_plan_keeps_its_files_text_and_recommendation() {
    let plan = plan_of(core::ExportPlan {
        files: vec![core::ExportFile {
            path: "docs/architecture.md".to_owned(),
            exists: false,
            change: core::ExportChange::NewFile,
            lines: 40,
            region_lines: 38,
        }],
        preview: "# Architecture\n".to_owned(),
        recommended: core::ExportChoice::Docs,
        readme_lines: Some(12),
    });
    assert_eq!(plan.files.len(), 1);
    assert_eq!(&*plan.preview, "# Architecture\n");
    assert_eq!(plan.recommended, ExportChoice::Docs);
    assert_eq!(plan.readme_lines, Some(12));
    let file = export_file_of(core::ExportFile {
        path: "README.md".to_owned(),
        exists: true,
        change: core::ExportChange::LinkAdded,
        lines: 13,
        region_lines: 1,
    });
    assert_eq!(file.path, "README.md");
    assert!(file.exists);
    assert_eq!(file.change, ExportChange::LinkAdded);
    assert_eq!((file.lines, file.region_lines), (13, 1));
}

#[test]
fn an_excerpt_keeps_every_field() {
    let e = excerpt_of(core::Excerpt {
        path: "a/b.txt".to_owned(),
        first_line: 3,
        lines: vec!["x".to_owned(), "y".to_owned()],
        cited_start: 4,
        cited_lines: 1,
        masked: true,
    });
    assert_eq!(e.path, "a/b.txt");
    assert_eq!((e.first_line, e.cited_start, e.cited_lines), (3, 4, 1));
    assert_eq!(e.lines, ["x", "y"]);
    assert!(e.masked);
}

#[test]
fn a_discovery_without_a_saved_document_has_none() {
    let model: ArchModel = gitaverse_ui_model::architecture::demo_model();
    let d = discovery_of(core::Discovered {
        model: model.clone(),
        saved: core::SavedFile::Missing,
        saved_document: None,
    });
    assert_eq!(*d.model, model);
    assert_eq!(d.saved, SavedFile::Missing);
    assert!(d.saved_document.is_none());
}
