//! Curation (ui-spec.md section 11): the user corrects what discovery found. A part can be
//! renamed, given a note, hidden when it is not part of the architecture, and those changes can
//! be undone.
//!
//! The corrections are the overrides of the saved document ([`super::Override`]). They are
//! applied to the model as discovered by [`super::shown_model`], so a new discovery keeps them,
//! a hidden part can be shown again and a rename undone. The store's actions
//! (`AppStore::rename_arch_element` and the others) change them. This module decides what the
//! Details menu offers and what the outline's sections "Hidden" and "No longer found" list, and
//! it writes their texts.
//!
//! The evidence and the relations are never edited: a link gets no menu, only "Undo my changes
//! to this part" when a saved file holds a correction of it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::details::holds;
use super::flows::found_flows;
use super::layout::diagram_of;
use super::outline::push_section;
use super::saved::carried_model;
use super::texts::{
    element_confidence, element_kind_line, element_name, part_name, tone_and_icon, tone_icon,
};
use super::{
    ArchModel, ArchView, Confidence, Diagram, ElementId, ElementKind, OutlineAction, OutlineItem,
    OutlineRow, Override, Tone,
};

/// The accessible name of the Details menu of a part (its `MoreHoriz` button).
pub const PART_MENU_NAME: &str = "More actions for this part";
/// The menu entry that puts a field in place of the part's name.
pub const RENAME_LABEL: &str = "Rename…";
/// The menu entry that opens a field for a note under the header.
pub const NOTE_LABEL: &str = "Add a note…";
/// The menu entry that hides the part.
pub const HIDE_LABEL: &str = "Hide (not part of the architecture)";
/// The menu entry that removes every correction of the part.
pub const UNDO_LABEL: &str = "Undo my changes to this part";
/// The rename field's accessible name.
pub const RENAME_FIELD: &str = "New name";
/// The note field's accessible name and placeholder.
pub const NOTE_FIELD: &str = "Note";
/// The line under a curation field.
pub const EDIT_HINT: &str = "Enter applies, Escape cancels.";
/// The outline's section of the hidden parts (collapsed until opened).
pub const HIDDEN_SECTION: &str = "Hidden";
/// The outline's section of the corrections whose part discovery no longer finds.
pub const GONE_SECTION: &str = "No longer found";
/// The button of a row of [`HIDDEN_SECTION`].
pub const SHOW_AGAIN_LABEL: &str = "Show again";
/// The button of a row of [`GONE_SECTION`].
pub const FORGET_LABEL: &str = "Forget";

/// An entry of the Details menu of a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CurationAction {
    /// "Rename…": a field in place of the name.
    Rename,
    /// "Add a note…": a field under the header.
    Note,
    /// "Hide (not part of the architecture)".
    Hide,
    /// "Undo my changes to this part": only when the part has a correction.
    Undo,
}

impl CurationAction {
    /// The entry's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rename => RENAME_LABEL,
            Self::Note => NOTE_LABEL,
            Self::Hide => HIDE_LABEL,
            Self::Undo => UNDO_LABEL,
        }
    }

    /// A stable lower-case word for element ids and test selectors (`arch-part-hide`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rename => "rename",
            Self::Note => "note",
            Self::Hide => "hide",
            Self::Undo => "undo",
        }
    }
}

/// Whether the model `view` shows holds `id` (a removed part, drawn from the baseline, is not
/// in it).
fn shows(view: &ArchView, id: &ElementId) -> bool {
    view.model.as_deref().is_some_and(|m| holds(m, id))
}

/// The entries of the Details menu of the element `id` of `view`, in the menu's order: a part
/// the view shows can be renamed (not a configuration name: its name is its identity), get a
/// note and be hidden (not the system); "Undo my changes to this part" comes only when it has a
/// correction. A link, and a removed part, get only that last entry, and only then.
pub fn curation_menu(view: &ArchView, id: &ElementId) -> Vec<CurationAction> {
    let mut out = Vec::new();
    if id.kind() != ElementKind::Relation && shows(view, id) {
        if id.kind() != ElementKind::ConfigKey {
            out.push(CurationAction::Rename);
        }
        out.push(CurationAction::Note);
        if id.kind() != ElementKind::System {
            out.push(CurationAction::Hide);
        }
    }
    if view.overrides.contains_key(id) {
        out.push(CurationAction::Undo);
    }
    out
}

/// What the rename field of `id` starts with: the name shown now.
pub fn curation_name(view: &ArchView, id: &ElementId) -> String {
    view.model
        .as_deref()
        .map(|m| element_name(m, id))
        .unwrap_or_default()
}

/// What the note field of `id` starts with: the user's note, or nothing.
pub fn curation_note(view: &ArchView, id: &ElementId) -> String {
    user_note(view, id).unwrap_or_default()
}

/// The user's note about `id`, when there is one.
pub fn user_note(view: &ArchView, id: &ElementId) -> Option<String> {
    view.overrides
        .get(id)
        .and_then(|o| o.note.as_deref())
        .map(ToOwned::to_owned)
}

/// `overrides` with the correction of `id` changed by `change`; a correction left with nothing
/// in it is removed. `None` when nothing changed.
pub(crate) fn changed_overrides(
    overrides: &BTreeMap<ElementId, Override>,
    id: &ElementId,
    change: impl FnOnce(&mut Override),
) -> Option<BTreeMap<ElementId, Override>> {
    let mut out = overrides.clone();
    let mut o = out.remove(id).unwrap_or_default();
    change(&mut o);
    if o != Override::default() {
        out.insert(id.clone(), o);
    }
    (out != *overrides).then_some(out)
}

/// A text as a correction keeps it: trimmed, and `None` when empty.
pub(crate) fn kept_text(text: &str) -> Option<std::sync::Arc<str>> {
    let t = text.trim();
    (!t.is_empty()).then(|| std::sync::Arc::from(t))
}

/// The announcement of a rename of `old` to `new`.
pub fn renamed_text(old: &str, new: &str) -> String {
    format!("Renamed {old} to {new}.")
}

/// The announcement of a rename removed: the part has the name discovery gave it again.
pub fn rename_removed_text(name: &str) -> String {
    format!("{name} has its discovered name again.")
}

/// The announcement of a note added to (or changed on) `name`.
pub fn note_added_text(name: &str) -> String {
    format!("Note added to {name}.")
}

/// The announcement of the note of `name` removed.
pub fn note_removed_text(name: &str) -> String {
    format!("Note removed from {name}.")
}

/// The announcement of `name` hidden.
pub fn hidden_text(name: &str) -> String {
    format!("{name} is hidden. The outline lists it under {HIDDEN_SECTION}.")
}

/// The announcement of `name` shown again.
pub fn shown_text(name: &str) -> String {
    format!("{name} is shown again.")
}

/// The announcement of the corrections of `name` removed.
pub fn undone_text(name: &str) -> String {
    format!("Your changes to {name} were undone.")
}

/// What a correction changes, in words ("renamed to storefront · a note · hidden").
pub fn override_words(o: &Override) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(n) = &o.name {
        parts.push(format!("renamed to {n}"));
    }
    if o.note.is_some() {
        parts.push("a note".to_owned());
    }
    if o.description.is_some() {
        parts.push("a description".to_owned());
    }
    if o.hidden {
        parts.push("hidden".to_owned());
    }
    parts.join(" · ")
}

/// The name of a part that is no longer found: its rename, or the last piece of its id.
pub fn gone_name(id: &ElementId, o: Option<&Override>) -> String {
    if let Some(n) = o.and_then(|o| o.name.as_deref()) {
        return n.to_owned();
    }
    let key = id.key();
    key.rsplit(['#', '/'])
        .find(|p| !p.is_empty())
        .unwrap_or(key)
        .to_owned()
}

/// The name of a part of `view`, hidden or not, for an announcement: the shown name, the
/// correction's name, or the name discovery gave it (in `carried`).
pub(crate) fn name_for(view: &ArchView, carried: Option<&ArchModel>, id: &ElementId) -> String {
    if let Some(m) = view.model.as_deref().filter(|m| holds(m, id)) {
        return element_name(m, id);
    }
    let o = view.overrides.get(id);
    if let Some(n) = o.and_then(|o| o.name.as_deref()) {
        return n.to_owned();
    }
    match carried.filter(|m| holds(m, id)) {
        Some(m) => element_name(m, id),
        None => gone_name(id, o),
    }
}

/// The model `view` would show with nothing hidden: the discovered model and the carried flows,
/// before the corrections (`None` before a model was read).
pub(crate) fn carried_of(view: &ArchView) -> Option<ArchModel> {
    let raw = view.raw.as_deref()?;
    let saved = view.saved_document.as_ref().map(|d| &d.model);
    Some(carried_model(raw, saved, found_flows(view)))
}

/// Appends the curation's sections to the outline `rows` of `view`: "Hidden" (collapsed until
/// opened: [`ArchView::collapsed`] holds it at first) with each hidden part and its "Show
/// again" button, then "No longer found" with each correction whose part is gone and its
/// "Forget" button. The filter's plain words match a row's name and its second text.
pub(crate) fn push_curation_rows(rows: &mut Vec<OutlineRow>, view: &ArchView) {
    let gone: BTreeSet<&ElementId> = view.orphans.iter().collect();
    let hidden: Vec<(&ElementId, &Override)> = view
        .overrides
        .iter()
        .filter(|(id, o)| o.hidden && !gone.contains(id))
        .collect();
    if !hidden.is_empty()
        && let Some(carried) = carried_of(view)
    {
        let items = hidden
            .into_iter()
            .map(|(id, o)| hidden_item(&carried, id, o))
            .collect();
        push_section(rows, HIDDEN_SECTION, items, &view.filter, &view.collapsed);
    }
    let items = view
        .orphans
        .iter()
        .map(|id| gone_item(id, view.overrides.get(id)))
        .collect();
    push_section(rows, GONE_SECTION, items, &view.filter, &view.collapsed);
}

/// The row of the hidden part `id`, drawn as `carried` holds it, with its correction's name.
fn hidden_item(carried: &ArchModel, id: &ElementId, o: &Override) -> (OutlineItem, String) {
    let (tone, icon) = tone_and_icon(carried, id);
    let name = o
        .name
        .as_deref()
        .map_or_else(|| element_name(carried, id), ToOwned::to_owned);
    let detail = element_kind_line(carried, id);
    let mut aria = part_name(carried, id);
    aria.name.clone_from(&name);
    let mut aria = aria.text();
    aria.push_str(", hidden");
    let hay = format!("{name}\n{detail}").to_lowercase();
    let item = OutlineItem {
        section: HIDDEN_SECTION,
        key: format!("hidden:{id}"),
        id: None,
        tone,
        icon,
        name,
        detail,
        confidence: element_confidence(carried, id),
        status: None,
        age: None,
        secret: false,
        diagram: diagram_of(carried, id),
        aria,
        action: Some(OutlineAction::ShowAgain(id.clone())),
    };
    (item, hay)
}

/// The row of the correction of `id`, whose part discovery no longer finds.
fn gone_item(id: &ElementId, o: Option<&Override>) -> (OutlineItem, String) {
    let name = gone_name(id, o);
    let detail = o.map(override_words).unwrap_or_default();
    let mut aria = format!("{name}, no longer found");
    if !detail.is_empty() {
        let _ = write!(aria, ", {detail}");
    }
    let hay = format!("{name}\n{detail}\n{id}").to_lowercase();
    let item = OutlineItem {
        section: GONE_SECTION,
        key: format!("gone:{id}"),
        id: None,
        tone: Tone::Neutral,
        icon: tone_icon(Some(id.kind()), Tone::Neutral),
        name,
        detail,
        confidence: Confidence::Exact,
        status: None,
        age: None,
        secret: false,
        diagram: Diagram::Overview,
        aria,
        action: Some(OutlineAction::Forget(id.clone())),
    };
    (item, hay)
}

#[cfg(test)]
#[path = "curation_tests.rs"]
mod tests;
