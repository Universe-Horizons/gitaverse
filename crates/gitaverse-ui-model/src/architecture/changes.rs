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
    BASELINE_EVIDENCE_TEXT, BaselineState, baseline_place, compared_label, counts_line,
    is_part_kind, part_counts, short_oid, shown_status, status_icon, status_sentence, status_word,
};
use super::texts::{element_name, element_path, part_name, tone_and_icon};
use super::{
    ArchModel, ArchView, AttrChange, Change, ConfigKey, ElementId, ElementKind, ListChange, Status,
    Tone, list_change, with_names,
};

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
    /// The part's kind in words, as its accessible name says it ("queue", "cache", "external
    /// system", "component", "job"; a component's layer left out), so two parts of one name
    /// read apart.
    pub kind: String,
    /// What changed: "added 3 days ago" (or "new since 7 days ago"), "Image: redis:7.2 →
    /// redis:7.4", "removed since 7 days ago".
    pub text: String,
    /// Its accessible name: the part's name, its kind, its status sentence and its age sentence
    /// (ui-spec.md section 15.9), then for a changed part what changed ("Redis, cache, changed
    /// since 30 days ago, Image: redis:7.2 → redis:7.4").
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

/// A changed attribute in words (the owner's decision D5 of 2026-12-17). A list says what it
/// gained and lost: "Config: added `REDIS_URL`, `STRIPE_SECRET_KEY`", "Ports: removed 9229",
/// "Config: added `REDIS_URL` · removed `PORT`". A single value, and a list whose items only
/// changed order, read before → after: "Image: postgres:15 → postgres:16" ("none" for an empty
/// side). Each item, and each side, has the names of `names` ([`id_names`]) in place of the
/// element ids the diff writes in some values ("Deployments: added redis on Docker Compose").
pub fn attr_line(change: &AttrChange, names: &[(String, String)]) -> String {
    let label = attr_label(&change.key);
    if let Some(text) = list_change(change).and_then(|list| gained_and_lost(&list, names)) {
        return format!("{label}: {text}");
    }
    let side = |v: &Option<std::sync::Arc<str>>| {
        v.as_deref()
            .filter(|t| !t.is_empty())
            .map_or_else(|| "none".to_owned(), |t| with_names(t, names))
    };
    format!(
        "{label}: {} → {}",
        side(&change.before),
        side(&change.after)
    )
}

/// "added a, b · removed c", each item with the names of `names` in place of element ids;
/// `None` when the list gained and lost nothing (only its order changed).
fn gained_and_lost(list: &ListChange, names: &[(String, String)]) -> Option<String> {
    let items = |items: &[String]| {
        items
            .iter()
            .map(|item| with_names(item, names))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut parts = Vec::new();
    if !list.added.is_empty() {
        parts.push(format!("added {}", items(&list.added)));
    }
    if !list.removed.is_empty() {
        parts.push(format!("removed {}", items(&list.removed)));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Every element id of `model` with its name ([`element_name`]), the longest ids first (then
/// in id order), for [`attr_line`]: the system, the actors, the external systems, the
/// containers, the components, the entities, the relations, the environments, the pipelines
/// and their jobs, the flows and the configuration names.
pub fn id_names(model: &ArchModel) -> Vec<(String, String)> {
    let mut ids: Vec<ElementId> = vec![model.system.id.clone()];
    ids.extend(model.actors.iter().map(|x| x.id.clone()));
    ids.extend(model.externals.iter().map(|x| x.id.clone()));
    ids.extend(model.containers.iter().map(|x| x.id.clone()));
    ids.extend(model.components.iter().map(|x| x.id.clone()));
    ids.extend(model.entities.iter().map(|x| x.id.clone()));
    ids.extend(model.relations.iter().map(|x| x.id.clone()));
    ids.extend(model.environments.iter().map(|x| x.id.clone()));
    for p in &model.pipelines {
        ids.push(p.id.clone());
        ids.extend(p.jobs.iter().map(|j| j.id.clone()));
    }
    ids.extend(model.flows.iter().map(|x| x.id.clone()));
    ids.extend(model.config.iter().map(ConfigKey::id));
    let mut out: Vec<(String, String)> = ids
        .iter()
        .map(|id| (id.as_str().to_owned(), element_name(model, id)))
        .collect();
    out.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    out.dedup_by(|a, b| a.0 == b.0);
    out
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
    let names = id_names(model);
    let row = |id: &ElementId, c: &Change| {
        let (tone, kind_icon) = tone_and_icon(model, id);
        let age = shown_age(view, id, now_ms);
        let text = match c.status {
            Status::New => age.as_ref().map_or_else(
                || status_sentence(Status::New, label),
                |a| a.sentence.clone(),
            ),
            Status::Changed => {
                let mut parts: Vec<String> = c.attrs.iter().map(|a| attr_line(a, &names)).collect();
                if let Some(from) = &c.moved_from {
                    parts.push(moved_line(view, from));
                }
                parts.join("; ")
            }
            _ => status_sentence(c.status, label),
        };
        let mut said = part_name(model, id);
        let kind = if id.kind() == ElementKind::Component {
            "component".to_owned()
        } else {
            said.kind.clone()
        };
        said.status = Some(status_sentence(c.status, label));
        said.age = age.map(|a| a.sentence);
        let mut aria = said.text();
        if c.status == Status::Changed && !text.is_empty() {
            aria = format!("{aria}, {text}");
        }
        ChangeRow {
            id: id.clone(),
            status: c.status,
            word: status_word(c.status),
            icon: status_icon(c.status),
            tone,
            kind_icon,
            name: c.name.to_string(),
            kind,
            aria,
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
/// `age:month` and `age:quarter`. The curation's sections follow (ui-spec.md section 11):
/// "Hidden", collapsed until opened, and "No longer found", each row with its button.
pub fn arch_outline(view: &ArchView, now_ms: i64) -> Vec<OutlineRow> {
    let Some(model) = drawn_model(view) else {
        return Vec::new();
    };
    let diff = view.diff.as_deref();
    let label = compared_label(view);
    let mut rows = outline_with(model, diff, &view.filter, &view.collapsed, |item| {
        let Some(id) = item.id.clone().filter(|_| !item.key.starts_with("note:")) else {
            return;
        };
        item.age = shown_age(view, &id, now_ms);
        let mut name = part_name(model, &id);
        name.status = item.status.zip(label).map(|(s, l)| status_sentence(s, l));
        name.age = item.age.as_ref().map(|a| a.sentence.clone());
        item.aria = name.text();
    });
    super::push_curation_rows(&mut rows, view);
    rows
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
/// …" with the commit that removed it when the history says, one line per changed attribute,
/// where a moved part was), the relation rows' statuses in
/// their accessible names, for a removed part the note that its evidence is read from the
/// baseline commit, and the user's note first among the notes (ui-spec.md section 11).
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
            Status::Removed => vec![removed_line(view, id, &place)],
            _ => {
                let names = id_names(model);
                let mut lines = vec![format!("{}.", capitalised(&status_sentence(status, label)))];
                lines.extend(change.attrs.iter().map(|a| attr_line(a, &names)));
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
    // The user's note comes first; a kind that keeps no note in the model shows it here too.
    if let Some(note) = super::user_note(view, id)
        && !out.notes.contains(&note)
    {
        out.notes.insert(0, note);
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

/// The line of a removed part's Changes: "Removed: last present in {place}." and, when the
/// search of the history found the commit that removed it from the baseline's commit (the
/// owner's decision D8 of 2026-12-17), `; removed by 4b1dd0e "<its first line>".` or, for a
/// range, `; removed between 1a2b3c4 and 4b1dd0e.` (the newest commit known to hold it first).
/// Not found yet, not found, or with the saved model as the baseline (it has no commit), the
/// line is as before.
fn removed_line(view: &ArchView, id: &ElementId, place: &str) -> String {
    let base = match &view.baseline {
        BaselineState::Ready { oid: Some(oid), .. } => Some(oid.as_str()),
        _ => None,
    };
    let found = view
        .removals
        .as_deref()
        .filter(|r| base == Some(r.base.as_str()))
        .and_then(|r| r.parts.get(id));
    match found {
        Some(r) if r.exact => format!(
            "Removed: last present in {place}; removed by {} \"{}\".",
            short_oid(&r.by_oid),
            r.by_summary
        ),
        Some(r) => format!(
            "Removed: last present in {place}; removed between {} and {}.",
            short_oid(&r.last_oid),
            short_oid(&r.by_oid)
        ),
        None => format!("Removed: last present in {place}."),
    }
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
