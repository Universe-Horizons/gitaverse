//! Curation in the store (ui-spec.md section 11): renaming a part, a note on it, hiding it and
//! showing it again, and undoing those. Each action changes the overrides of the active tab's
//! view, computes the shown model again off the state lock ([`shown_model`]), compares it with
//! the baseline and lays it out again ([`AppStore::relayout`]): with motion on a hidden part
//! leaves and the others close the gap, a part shown again arrives; with motion off the new
//! picture replaces the old one. The view then differs from the saved file until **Save**.
//!
//! What may be changed is [`curation_menu`]'s: a link and its evidence never are, a
//! configuration name is not renamed and the system is not hidden.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::AppStore;
use crate::architecture::{
    ArchView, CurationAction, ElementId, Override, carried_of, changed_overrides, curation_menu,
    element_name, found_flows, hidden_text, holds, kept_text, name_for, note_added_text,
    note_removed_text, rename_removed_text, renamed_text, shown_model, shown_text, undone_text,
};

/// The new overrides of a view and the announcement that says what changed.
type Curated = (BTreeMap<ElementId, Override>, String);

impl AppStore {
    /// Renames the part `id` of the active tab's view to `name` (trimmed); an empty name removes
    /// the rename, and the part has the name discovery gave it again.
    pub fn rename_arch_element(&self, id: &ElementId, name: &str) {
        self.curate(|v| {
            if !curation_menu(v, id).contains(&CurationAction::Rename) {
                return None;
            }
            let old = name_for(v, None, id);
            let name = kept_text(name);
            let text = match &name {
                Some(n) => renamed_text(&old, n),
                None => rename_removed_text(&discovered_name(v, id)),
            };
            let overrides = changed_overrides(&v.overrides, id, |o| o.name = name)?;
            Some((overrides, text))
        });
    }

    /// Sets the user's note on the part `id` of the active tab's view to `text` (trimmed); an
    /// empty text removes it.
    pub fn note_arch_element(&self, id: &ElementId, text: &str) {
        self.curate(|v| {
            if !curation_menu(v, id).contains(&CurationAction::Note) {
                return None;
            }
            let name = name_for(v, None, id);
            let note = kept_text(text);
            let said = if note.is_some() {
                note_added_text(&name)
            } else {
                note_removed_text(&name)
            };
            let overrides = changed_overrides(&v.overrides, id, |o| o.note = note)?;
            Some((overrides, said))
        });
    }

    /// Hides the part `id` of the active tab's view: it leaves the diagrams, the Overview and the
    /// export, with everything that refers to it, and the outline lists it under "Hidden".
    pub fn hide_arch_element(&self, id: &ElementId) {
        self.curate(|v| {
            if !curation_menu(v, id).contains(&CurationAction::Hide) {
                return None;
            }
            let text = hidden_text(&name_for(v, None, id));
            let overrides = changed_overrides(&v.overrides, id, |o| o.hidden = true)?;
            Some((overrides, text))
        });
    }

    /// Shows the hidden part `id` of the active tab's view again; its other corrections stay.
    pub fn show_arch_element(&self, id: &ElementId) {
        self.curate(|v| {
            if !v.overrides.get(id).is_some_and(|o| o.hidden) {
                return None;
            }
            let carried = carried_of(v);
            let text = shown_text(&name_for(v, carried.as_ref(), id));
            let overrides = changed_overrides(&v.overrides, id, |o| o.hidden = false)?;
            Some((overrides, text))
        });
    }

    /// Removes every correction of `id` from the active tab's view: "Undo my changes to this
    /// part" in Details, and "Forget" for a part that is no longer found.
    pub fn reset_arch_override(&self, id: &ElementId) {
        self.curate(|v| {
            if !v.overrides.contains_key(id) {
                return None;
            }
            let name = discovered_name(v, id);
            let mut overrides = (*v.overrides).clone();
            overrides.remove(id);
            Some((overrides, undone_text(&name)))
        });
    }

    /// Applies the corrections `change` gives for the active tab's view (`None`: nothing to
    /// change): the shown model is computed again off the lock from the discovered model, the
    /// carried flows and the new corrections; a selected part that leaves the shown model is let
    /// go of; the menu closes; then the baseline is compared again and the diagram laid out
    /// again. When the view changed meanwhile, it is computed again from the newer view.
    fn curate(&self, change: impl Fn(&ArchView) -> Option<Curated>) {
        let Some(key) = self.arch_key() else {
            return;
        };
        for _ in 0..3 {
            let s = self.state();
            let Some(v) = s.architecture.views.get(&key) else {
                return;
            };
            let Some(raw) = v.raw.clone() else {
                return;
            };
            let Some((overrides, text)) = change(v) else {
                return;
            };
            let before = Arc::clone(&v.overrides);
            let (model, orphans) = shown_model(
                &raw,
                v.saved_document.as_ref().map(|d| &d.model),
                found_flows(v),
                &overrides,
            );
            let old_model = v.model.clone();
            let model = match &old_model {
                Some(old) if **old == model => Arc::clone(old),
                _ => Arc::new(model),
            };
            // The selected part leaves when the new model no longer holds it.
            let leaving = v.selection.clone().filter(|id| {
                old_model.as_deref().is_some_and(|m| holds(m, id)) && !holds(&model, id)
            });
            drop(s);
            let overrides = Arc::new(overrides);
            let mut applied = false;
            self.edit_arch(&key, |v| {
                let current = Arc::ptr_eq(&v.overrides, &before)
                    && v.raw.as_ref().is_some_and(|r| Arc::ptr_eq(r, &raw));
                if !current {
                    return false;
                }
                if leaving.is_some() && v.selection == leaving {
                    v.selection = None;
                    v.excerpts.clear();
                }
                v.overrides = Arc::clone(&overrides);
                v.model = Some(Arc::clone(&model));
                v.orphans = orphans;
                v.menu = None;
                v.announce = text;
                v.announce_error = false;
                applied = true;
                true
            });
            if applied {
                self.arch_recompare(&key);
                self.relayout(&key);
                return;
            }
        }
    }
}

/// The name discovery gave the part `id` of `v` (before any rename); for a part that is no
/// longer found, the name its correction remembers.
fn discovered_name(v: &ArchView, id: &ElementId) -> String {
    carried_of(v)
        .filter(|m| holds(m, id))
        .map_or_else(|| name_for(v, None, id), |m| element_name(&m, id))
}
