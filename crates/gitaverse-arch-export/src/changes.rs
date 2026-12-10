//! The "What changed since <baseline>" section: the containers diagram of the merged model with
//! each part's and link's status, and a table of every change.

use std::fmt::Write as _;

use gitaverse_arch_model::{AttrChange, Change, ElementId, ElementKind, Status};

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
            cell(&what(change))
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
/// each attribute; "—" for a new or removed part.
fn what(change: &Change) -> String {
    let mut parts = Vec::new();
    if let Some(from) = &change.moved_from {
        parts.push(format!("Moved from {from}"));
    }
    for a in &change.attrs {
        parts.push(attr(a));
    }
    if parts.is_empty() {
        "—".to_owned()
    } else {
        parts.join("; ")
    }
}

fn attr(a: &AttrChange) -> String {
    let side = |v: Option<&std::sync::Arc<str>>| {
        v.filter(|t| !t.trim().is_empty())
            .map_or_else(|| "none".to_owned(), ToString::to_string)
    };
    format!(
        "{}: {} → {}",
        attr_name(&a.key),
        side(a.before.as_ref()),
        side(a.after.as_ref())
    )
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
