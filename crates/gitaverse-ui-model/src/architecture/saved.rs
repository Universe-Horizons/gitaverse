//! What is shown and what Save would write: the discovered model plus the saved document's
//! cited flows, with the user's corrections applied; and how the view compares with the file.

use std::collections::BTreeMap;

use gitaverse_arch_model::{apply_overrides, carry_flows, same_architecture};

use super::{
    ArchDocument, ArchModel, ArchView, ElementId, ExportPrefs, Override, SavedFile, SavedState,
};

/// `raw` plus the flows from Claude that `saved` holds and whose parts still exist: the model
/// Save writes (never the model with the overrides applied).
pub fn carried_model(raw: &ArchModel, saved: Option<&ArchModel>) -> ArchModel {
    match saved {
        Some(s) => carry_flows(raw, s).0,
        None => raw.clone(),
    }
}

/// What the view shows: `raw` plus the saved model's cited flows, with `overrides` applied; and
/// the overrides whose part is gone (the orphans).
pub fn shown_model(
    raw: &ArchModel,
    saved: Option<&ArchModel>,
    overrides: &BTreeMap<ElementId, Override>,
) -> (ArchModel, Vec<ElementId>) {
    let carried = carried_model(raw, saved);
    if overrides.is_empty() {
        return (carried, Vec::new());
    }
    apply_overrides(&carried, overrides)
}

/// The document Save writes for `view`: `raw` plus the carried flows, the overrides and the
/// export choices; `None` before a model was read.
pub fn document_of(view: &ArchView) -> Option<ArchDocument> {
    let raw = view.raw.as_ref()?;
    let saved = view.saved_document.as_ref().map(|d| &d.model);
    let mut doc = ArchDocument::new(carried_model(raw, saved));
    doc.overrides = (*view.overrides).clone();
    doc.export = view.export_prefs.clone();
    Some(doc)
}

/// How the view compares with `.gitaverse/architecture.json`: Missing when there is no file or
/// it cannot be read; Newer when a newer Gitaverse wrote it; Same when the saved model has the
/// same parts and links as `raw` plus the carried flows (moved line numbers, file counts and a
/// newer detectors number are no difference) and the saved overrides and export choices equal
/// the view's; Differs otherwise.
pub fn saved_state(view: &ArchView) -> SavedState {
    match view.saved_file {
        SavedFile::Missing | SavedFile::Invalid => return SavedState::Missing,
        SavedFile::Newer => return SavedState::Newer,
        SavedFile::Present => {}
    }
    let Some(doc) = view.saved_document.as_ref() else {
        return SavedState::Missing;
    };
    let Some(raw) = view.raw.as_ref() else {
        return SavedState::Same;
    };
    let carried = carried_model(raw, Some(&doc.model));
    let same = same_architecture(&doc.model, &carried)
        && doc.overrides == *view.overrides
        && doc.export == view.export_prefs;
    if same {
        SavedState::Same
    } else {
        SavedState::Differs
    }
}

/// The overrides and export choices of a saved document (empty and default without one).
pub(crate) fn saved_choices(
    doc: Option<&ArchDocument>,
) -> (BTreeMap<ElementId, Override>, ExportPrefs) {
    doc.map_or_else(
        || (BTreeMap::new(), ExportPrefs::default()),
        |d| (d.overrides.clone(), d.export.clone()),
    )
}

#[cfg(test)]
#[path = "saved_tests.rs"]
mod tests;
