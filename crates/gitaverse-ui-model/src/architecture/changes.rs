//! What changed, wherever a view shows it (ui-spec.md sections 4, 6, 7 and 8): the list of
//! changes (the Overview's first card, and Details without a selection), the outline, the
//! Overview and Details with every status and age of `view`, and the words of a changed
//! attribute.
//!
//! The functions of the earlier waves take a model and a comparison; those here take the view,
//! because a status needs the baseline's name ("new since 7 days ago") and an age needs the
//! history and the time.

use super::ages::{AgeView, age_detail, age_of, age_view, link_age_detail};
use super::details::{DetailChanges, Details, details};
use super::outline::{OutlineRow, outline_with};
use super::overview::{Overview, overview};
use super::since::{
    BASELINE_EVIDENCE_TEXT, baseline_place, compared_label, counts_line, is_part_kind, part_counts,
    shown_status, status_icon, status_sentence, status_word,
};
use super::texts::{element_path, part_name, tone_and_icon};
use super::{ArchModel, ArchView, AttrChange, Change, ElementId, ElementKind, Status, Tone};

/// A row of the list of changes: a part and how it changed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangeRow {
    /// The part it selects.
    pub id: ElementId,
    /// Its status.
    pub status: Status,
    /// The badge's word ("NEW").
    pub word: &'static str,
    /// The badge's icon.
    pub icon: &'static str,
    /// The chip's tone.
    pub tone: Tone,
    /// The chip's icon.
    pub kind_icon: &'static str,
    /// The part's name.
    pub name: String,
    /// What changed: "added 3 days ago" (or "new since 7 days ago"), "Image: redis:7.2 →
    /// redis:7.4", "removed since 7 days ago".
    pub text: String,
    /// Its accessible name.
    pub aria: String,
}

/// The rows of one status.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangeGroup {
    /// The status.
    pub status: Status,
    /// Its rows, by name.
    pub rows: Vec<ChangeRow>,
}

/// The list of changes since the baseline: the Overview's first card and Details without a
/// selection.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangesList {
    /// "Changes since 7 days ago".
    pub heading: String,
    /// "1 new · 1 changed · 1 removed".
    pub counts: String,
    /// The new, the changed and the removed parts, in that order (groups with rows only).
    pub groups: Vec<ChangeGroup>,
    /// "Nothing changed since 7 days ago." when nothing did.
    pub empty: Option<String>,
}

/// The words of a key of a changed attribute: "Image", "Entry points".
fn attr_label(key: &str) -> String {
    match key {
        "entrypoints" => "Entry points".to_owned(),
        "config" => "Config".to_owned(),
        _ => capitalised(key),
    }
}

/// A changed attribute as before → after: "Image: postgres:15 → postgres:16" ("none" for an
/// empty side).
pub fn attr_line(change: &AttrChange) -> String {
    let side = |v: &Option<std::sync::Arc<str>>| {
        v.as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or("none")
            .to_owned()
    };
    format!(
        "{}: {} → {}",
        attr_label(&change.key),
        side(&change.before),
        side(&change.after)
    )
}

/// Where a moved element was: "Moved: it was at services/old." (its path in the baseline, or
/// its old id).
fn moved_line(view: &ArchView, from: &ElementId) -> String {
    let place = view
        .baseline_model
        .as_deref()
        .and_then(|b| element_path(b, from))
        .unwrap_or_else(|| from.to_string());
    format!("Moved: it was at {place}.")
}

/// The age of `id` to show, unless it is removed.
fn shown_age(view: &ArchView, id: &ElementId, now_ms: i64) -> Option<AgeView> {
    if shown_status(view.diff.as_deref(), id) == Some(Status::Removed) {
        return None;
    }
    age_of(view, id).and_then(|a| age_view(&a, now_ms))
}

/// The model `view` draws from: the shown model plus the removed parts when a baseline is
/// compared.
fn drawn_model(view: &ArchView) -> Option<&ArchModel> {
    match (view.diff.as_ref(), view.merged.as_deref()) {
        (Some(_), Some(m)) => Some(m),
        _ => view.model.as_deref(),
    }
}

/// The list of changes of `view` at `now_ms`: every new, changed and removed part (relations
/// and the system aside) in three groups; `None` without a comparison.
pub fn changes_list(view: &ArchView, now_ms: i64) -> Option<ChangesList> {
    let diff = view.diff.as_deref()?;
    let label = compared_label(view)?;
    let model = drawn_model(view)?;
    let row = |id: &ElementId, c: &Change| {
        let (tone, kind_icon) = tone_and_icon(model, id);
        let text = match c.status {
            Status::New => shown_age(view, id, now_ms)
                .map_or_else(|| status_sentence(Status::New, label), |a| a.sentence),
            Status::Changed => {
                let mut parts: Vec<String> = c.attrs.iter().map(attr_line).collect();
                if let Some(from) = &c.moved_from {
                    parts.push(moved_line(view, from));
                }
                parts.join("; ")
            }
            _ => status_sentence(c.status, label),
        };
        ChangeRow {
            id: id.clone(),
            status: c.status,
            word: status_word(c.status),
            icon: status_icon(c.status),
            tone,
            kind_icon,
            name: c.name.to_string(),
            aria: format!("{}, {}, {text}", c.name, status_sentence(c.status, label)),
            text,
        }
    };
    let groups: Vec<ChangeGroup> = [Status::New, Status::Changed, Status::Removed]
        .into_iter()
        .filter_map(|status| {
            let mut rows: Vec<ChangeRow> = diff
                .changes
                .iter()
                .filter(|(id, c)| c.status == status && is_part_kind(id.kind()))
                .map(|(id, c)| row(id, c))
                .collect();
            rows.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
            (!rows.is_empty()).then_some(ChangeGroup { status, rows })
        })
        .collect();
    let empty = groups
        .is_empty()
        .then(|| format!("Nothing changed since {label}."));
    Some(ChangesList {
        heading: format!("Changes since {label}"),
        counts: counts_line(part_counts(diff)),
        groups,
        empty,
    })
}

/// The outline of `view` at `now_ms` (ui-spec.md section 6): [`outline`](super::outline) of the
/// model it draws (the removed parts listed too, with a baseline), each row with its status, its
/// age and an accessible name that says both; the filter also takes `age:fresh`, `age:week`,
/// `age:month` and `age:quarter`.
pub fn arch_outline(view: &ArchView, now_ms: i64) -> Vec<OutlineRow> {
    let Some(model) = drawn_model(view) else {
        return Vec::new();
    };
    let diff = view.diff.as_deref();
    let label = compared_label(view);
    outline_with(model, diff, &view.filter, &view.collapsed, |item| {
        let Some(id) = item.id.clone().filter(|_| !item.key.starts_with("note:")) else {
            return;
        };
        item.age = shown_age(view, &id, now_ms);
        let mut name = part_name(model, &id);
        name.status = item.status.zip(label).map(|(s, l)| status_sentence(s, l));
        name.age = item.age.as_ref().map(|a| a.sentence.clone());
        item.aria = name.text();
    })
}

/// The Overview of `view` at `now_ms` (ui-spec.md section 4): [`overview`] of the shown model,
/// its rows with their statuses and ages, and with a baseline the first card "Changes since 7
/// days ago" ([`changes_list`]). A removed part is listed only in that card.
pub fn arch_overview(view: &ArchView, now_ms: i64) -> Option<Overview> {
    let model = view.model.as_deref()?;
    let mut out = overview(model, view.diff.as_deref());
    for card in &mut out.cards {
        for row in &mut card.rows {
            row.age = shown_age(view, &row.id, now_ms);
        }
    }
    out.changes = changes_list(view, now_ms);
    Some(out)
}

/// Details of the element `id` of `view` at `now_ms` (ui-spec.md section 7): [`details`] of the
/// model it draws (so a removed part has Details too), with its age line ("Fairly new: added 3
/// days ago, in 9f1c2ab."; a link's "This link was added 3 days ago."), the "Changes" section
/// when it has a status ("New: not present in a1b2c3d (9 Nov 2026).", "Removed: last present in
/// …", one line per changed attribute, where a moved part was), the relation rows' statuses in
/// their accessible names, and for a removed part the note that its evidence is read from the
/// baseline commit.
pub fn arch_details(view: &ArchView, id: &ElementId, now_ms: i64) -> Option<Details> {
    let model = drawn_model(view)?;
    let diff = view.diff.as_deref();
    let mut out = details(model, diff, id)?;
    let label = compared_label(view);
    let status = shown_status(diff, id);
    if status != Some(Status::Removed) {
        out.age = age_of(view, id).and_then(|a| {
            age_view(&a, now_ms)?;
            Some(if id.kind() == ElementKind::Relation {
                link_age_detail(&a, now_ms)
            } else {
                age_detail(&a, now_ms)
            })
        });
    }
    if let (Some(status), Some(label), Some(change)) =
        (status, label, diff.and_then(|d| d.changes.get(id)))
    {
        let place = baseline_place(view).unwrap_or_else(|| label.to_owned());
        let lines = match status {
            Status::New => vec![format!("New: not present in {place}.")],
            Status::Removed => vec![format!("Removed: last present in {place}.")],
            _ => {
                let mut lines = vec![format!("{}.", capitalised(&status_sentence(status, label)))];
                lines.extend(change.attrs.iter().map(attr_line));
                if let Some(from) = &change.moved_from {
                    lines.push(moved_line(view, from));
                }
                lines
            }
        };
        out.changes = Some(DetailChanges {
            heading: format!("Changes since {label}"),
            lines,
        });
    }
    if status == Some(Status::Removed) {
        out.evidence_note = Some(BASELINE_EVIDENCE_TEXT);
    }
    if let Some(label) = label {
        for r in &mut out.relations {
            if let Some(s) = r.status {
                r.name = format!("{}, {}", r.name, status_sentence(s, label));
            }
        }
    }
    Some(out)
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect::<String>()
    })
}

#[cfg(test)]
#[path = "changes_tests.rs"]
mod tests;
