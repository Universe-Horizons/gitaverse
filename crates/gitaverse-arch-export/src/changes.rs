//! The "What changed since <baseline>" section: the containers diagram of the merged model with
//! each part's and link's status, and a table of every change.

use std::fmt::Write as _;

use gitaverse_arch_model::{ArchModel, AttrChange, Change, ElementId, ElementKind, Status};

use crate::Changes;
use crate::color::Style;
use crate::render::Doc;
use crate::text::{cell, element_kind, name_of, prose};

/// The section, from its heading to the blank line after it.
pub(crate) fn section(doc: &mut Doc<'_>, changes: &Changes<'_>) -> String {
    let since = prose(changes.since);
    let mut out = format!("### What changed since {since}\n\n");
    if changes.diff.is_unchanged() {
        let _ = write!(out, "Nothing changed since {since}.\n\n");
        return out;
    }
    let merged = changes.merged;
    let status = |id: &ElementId| match changes.diff.status_of(id) {
        Some(Status::New) => Style::New,
        Some(Status::Changed) => Style::Changed,
        Some(Status::Removed) => Style::Removed,
        Some(Status::Unchanged) | None => Style::Plain,
    };
    let (chart, _) = doc.containers_chart(merged, &status);
    let block = doc.chart(&chart);
    if !block.is_empty() {
        out.push_str(&block);
        out.push_str("\n\n");
    }
    let mut rows: Vec<(Status, &ElementId, &Change)> = changes
        .diff
        .changes
        .iter()
        .filter(|(_, c)| c.status != Status::Unchanged)
        .map(|(id, c)| (c.status, id, c))
        .collect();
    rows.sort_by(|a, b| rank(a.0).cmp(&rank(b.0)).then(a.1.cmp(b.1)));
    let names = id_names(merged);
    out.push_str("| Part | Status | What changed |\n| --- | --- | --- |\n");
    for (status, id, change) in rows {
        let name = if change.kind == ElementKind::Relation {
            merged.relations.iter().find(|r| &r.id == id).map_or_else(
                || change.name.to_string(),
                |r| Doc::relation_name(merged, r),
            )
        } else if change.name.trim().is_empty() {
            name_of(merged, id)
        } else {
            change.name.to_string()
        };
        let _ = writeln!(
            out,
            "| {} ({}) | {} | {} |",
            cell(&name),
            element_kind(change.kind),
            word(status),
            cell(&what(change, &names))
        );
    }
    out.push('\n');
    out
}

const fn rank(status: Status) -> u8 {
    match status {
        Status::New => 0,
        Status::Changed => 1,
        Status::Removed => 2,
        Status::Unchanged => 3,
    }
}

const fn word(status: Status) -> &'static str {
    match status {
        Status::New => "NEW",
        Status::Changed => "CHANGED",
        Status::Removed => "REMOVED",
        Status::Unchanged => "unchanged",
    }
}

/// What changed in words: where a moved part was, then "Image: postgres:15 → postgres:16" for
/// each attribute, with the names of `names` in place of element ids; "—" for a new or removed
/// part.
fn what(change: &Change, names: &[(String, String)]) -> String {
    let mut parts = Vec::new();
    if let Some(from) = &change.moved_from {
        parts.push(format!("Moved from {from}"));
    }
    for a in &change.attrs {
        parts.push(attr(a, names));
    }
    if parts.is_empty() {
        "—".to_owned()
    } else {
        parts.join("; ")
    }
}

fn attr(a: &AttrChange, names: &[(String, String)]) -> String {
    let side = |v: Option<&std::sync::Arc<str>>| {
        v.filter(|t| !t.trim().is_empty())
            .map_or_else(|| "none".to_owned(), |t| with_names(t, names))
    };
    format!(
        "{}: {} → {}",
        attr_name(&a.key),
        side(a.before.as_ref()),
        side(a.after.as_ref())
    )
}

/// Every element id of `model` with its name ([`name_of`]), the longest ids first (then in id
/// order), for [`with_names`].
pub(crate) fn id_names(model: &ArchModel) -> Vec<(String, String)> {
    let mut ids: Vec<&ElementId> = vec![&model.system.id];
    ids.extend(model.actors.iter().map(|x| &x.id));
    ids.extend(model.externals.iter().map(|x| &x.id));
    ids.extend(model.containers.iter().map(|x| &x.id));
    ids.extend(model.components.iter().map(|x| &x.id));
    ids.extend(model.entities.iter().map(|x| &x.id));
    ids.extend(model.relations.iter().map(|x| &x.id));
    ids.extend(model.environments.iter().map(|x| &x.id));
    for p in &model.pipelines {
        ids.push(&p.id);
        ids.extend(p.jobs.iter().map(|j| &j.id));
    }
    ids.extend(model.flows.iter().map(|x| &x.id));
    let config: Vec<ElementId> = model
        .config
        .iter()
        .map(gitaverse_arch_model::ConfigKey::id)
        .collect();
    ids.extend(config.iter());
    let mut out: Vec<(String, String)> = ids
        .into_iter()
        .map(|id| (id.as_str().to_owned(), name_of(model, id)))
        .collect();
    out.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// `value` (an attribute value of the diff, which writes some values with element ids in them:
/// an environment's deployments, a pipeline's jobs, a job's needs and environment, the
/// reference of an entity's field, a flow's steps) with each id of `names` replaced by its
/// name. An id is read only where it starts the value or follows a character that no id holds
/// (white space, a comma, a semicolon, a parenthesis); `names` comes longest first, so
/// `ctr:a#api-admin` is not read as `ctr:a#api`. An id `names` does not hold stays as it is.
pub(crate) fn with_names(value: &str, names: &[(String, String)]) -> String {
    let mut out = String::with_capacity(value.len());
    let mut at_boundary = true;
    let mut rest = value;
    while let Some(c) = rest.chars().next() {
        if at_boundary
            && let Some((id, name)) = names
                .iter()
                .find(|(id, _)| !id.is_empty() && rest.starts_with(id.as_str()))
        {
            out.push_str(name);
            rest = rest.get(id.len()..).unwrap_or("");
            at_boundary = false;
            continue;
        }
        out.push(c);
        rest = rest.get(c.len_utf8()..).unwrap_or("");
        at_boundary = c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')');
    }
    out
}

/// The words of an attribute key of the diff.
fn attr_name(key: &str) -> String {
    let known = match key {
        "name" => "Name",
        "kind" => "Kind",
        "category" => "Category",
        "product" => "Product",
        "technology" => "Technology",
        "image" => "Image",
        "ports" => "Ports",
        "command" => "Command",
        "config" => "Config names",
        "entrypoints" => "Entry points",
        "fields" => "Fields",
        "label" => "Label",
        "protocol" => "Protocol",
        "cardinality" => "Cardinality",
        "deployments" => "Deployments",
        "triggers" => "Triggers",
        "jobs" => "Jobs",
        "needs" => "Needs",
        "environment" => "Environment",
        "gate" => "Gate",
        "title" => "Title",
        "steps" => "Steps",
        "branches" => "Branches",
        "description" => "Description",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    let mut chars = key.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().chain(chars).collect::<String>()
    })
}

#[cfg(test)]
#[path = "changes_tests.rs"]
mod tests;
