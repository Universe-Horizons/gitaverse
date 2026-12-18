//! The outline (ui-spec.md section 6): every element by kind, in sections with counts, each row
//! with the chip of its kind; a filter narrows it.
//!
//! It is also the accessible list of what the diagrams draw, because canvas lines are invisible
//! to screen readers.

use std::collections::BTreeSet;

use super::layout::diagram_of;
use super::texts::{
    ICON_KEY, ICON_NOTE, category_words, element_confidence, element_kind_line, element_path,
    entity_source_words, env_words, part_name, tone_and_icon,
};
use super::{ArchModel, Confidence, Diagram, ElementId, ElementKind, ModelDiff, Status, Tone};

/// The sections, in order.
pub const SECTIONS: [&str; 11] = [
    "Services",
    "Data stores",
    "External systems",
    "Actors",
    "Components",
    "Data",
    "Environments",
    "Pipelines",
    "Flows",
    "Config names",
    "Notes",
];

/// The filter field's placeholder.
pub const FILTER_PLACEHOLDER: &str = "Filter…";

/// A section heading of the outline.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OutlineSection {
    /// Its name (one of [`SECTIONS`], or the curation's [`super::HIDDEN_SECTION`] and
    /// [`super::GONE_SECTION`]), also its key for [`crate::AppStore::toggle_arch_section`].
    pub name: &'static str,
    /// How many rows it holds (that match the filter).
    pub count: usize,
    /// It is collapsed: its rows are not listed.
    pub collapsed: bool,
}

/// An element's row of the outline.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OutlineItem {
    /// The section it is in.
    pub section: &'static str,
    /// A stable key (the element id, or `note:<n>`).
    pub key: String,
    /// The element; a note's first element, or `None`.
    pub id: Option<ElementId>,
    /// The chip's tone.
    pub tone: Tone,
    /// The chip's icon.
    pub icon: &'static str,
    /// The name (a note's sentence).
    pub name: String,
    /// The faint second part: a path or a category.
    pub detail: String,
    /// How sure discovery is.
    pub confidence: Confidence,
    /// Its status against the baseline: new, changed or removed.
    pub status: Option<Status>,
    /// Its age when it is fairly new ([`super::arch_outline`]).
    pub age: Option<super::AgeView>,
    /// A configuration name that looks like a secret's (it shows the key icon).
    pub secret: bool,
    /// The diagram tab that draws it.
    pub diagram: Diagram,
    /// Its accessible name.
    pub aria: String,
    /// The button a curation row carries ("Show again", "Forget"); `None` for a part's row.
    pub action: Option<OutlineAction>,
}

/// The button of a row of the curation's sections (ui-spec.md section 11).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum OutlineAction {
    /// "Show again": the hidden part comes back ([`crate::AppStore::show_arch_element`]).
    ShowAgain(ElementId),
    /// "Forget": the correction of a part that is no longer found goes
    /// ([`crate::AppStore::reset_arch_override`]).
    Forget(ElementId),
}

/// A row of the outline.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum OutlineRow {
    /// A section heading.
    Section(OutlineSection),
    /// An element.
    Item(OutlineItem),
}

/// The outline of `model`: its sections in [`SECTIONS`] order, each with the rows that match
/// `filter` (empty sections left out), the rows of the `collapsed` sections not listed.
///
/// The filter's words must all match: a plain word matches the name, the path, the kind and the
/// technology; `kind:service` the kind (a tone's name or word, or an element kind: `component`,
/// `entity`, `environment`…), `status:new` the status (`new`, `changed`, `removed`),
/// `age:fresh` the age step (`fresh`, `week`, `month`, `quarter`; only rows with an age, which
/// [`super::arch_outline`] gives), and `confidence:guess` (`exact`, `approximate` or `heuristic`,
/// `guess`) the confidence.
pub fn outline(
    model: &ArchModel,
    diff: Option<&ModelDiff>,
    filter: &str,
    collapsed: &BTreeSet<String>,
) -> Vec<OutlineRow> {
    outline_with(model, diff, filter, collapsed, |_| {})
}

/// [`outline`], each item passed through `mark` (its age, its accessible name) before the filter
/// is applied.
pub(crate) fn outline_with(
    model: &ArchModel,
    diff: Option<&ModelDiff>,
    filter: &str,
    collapsed: &BTreeSet<String>,
    mark: impl Fn(&mut OutlineItem),
) -> Vec<OutlineRow> {
    let mut rows = Vec::new();
    for section in SECTIONS {
        let items: Vec<(OutlineItem, String)> = items_of(model, diff, section)
            .into_iter()
            .map(|(mut item, hay)| {
                mark(&mut item);
                (item, hay)
            })
            .collect();
        push_section(&mut rows, section, items, filter, collapsed);
    }
    rows
}

/// Appends the section `section` with those of `items` (each with its searchable text, lower
/// case) that match `filter`: nothing when none does, its heading alone when it is
/// `collapsed`.
pub(crate) fn push_section(
    rows: &mut Vec<OutlineRow>,
    section: &'static str,
    items: Vec<(OutlineItem, String)>,
    filter: &str,
    collapsed: &BTreeSet<String>,
) {
    let terms: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    let items: Vec<OutlineItem> = items
        .into_iter()
        .filter(|(item, hay)| terms.iter().all(|t| matches(item, hay, t)))
        .map(|(item, _)| item)
        .collect();
    if items.is_empty() {
        return;
    }
    let is_collapsed = collapsed.contains(section);
    rows.push(OutlineRow::Section(OutlineSection {
        name: section,
        count: items.len(),
        collapsed: is_collapsed,
    }));
    if !is_collapsed {
        rows.extend(items.into_iter().map(OutlineRow::Item));
    }
}

/// Whether `item` (whose searchable text is `hay`) matches the lower-case `term`.
fn matches(item: &OutlineItem, hay: &str, term: &str) -> bool {
    if let Some(kind) = term.strip_prefix("kind:") {
        return kinds_of(item).iter().any(|k| k == kind);
    }
    if let Some(step) = term.strip_prefix("age:") {
        return item
            .age
            .as_ref()
            .and_then(|a| a.step)
            .is_some_and(|s| s.word() == step);
    }
    if let Some(status) = term.strip_prefix("status:") {
        let word = match item.status {
            Some(Status::New) => "new",
            Some(Status::Changed) => "changed",
            Some(Status::Removed) => "removed",
            Some(Status::Unchanged) => "unchanged",
            None => return false,
        };
        return word == status;
    }
    if let Some(conf) = term.strip_prefix("confidence:") {
        let words: &[&str] = match item.confidence {
            Confidence::Exact => &["exact"],
            Confidence::Heuristic => &["approximate", "heuristic", "approx"],
            Confidence::Guess => &["guess"],
        };
        return words.contains(&conf);
    }
    hay.contains(term)
}

/// The words `kind:` matches for an item: its element kind ("component", "entity",
/// "environment"…), and for a part of one of the ten kinds that kind's name and word ("service",
/// "storage", "object storage"). A component's layer colour and an entity's database colour are
/// not its kind.
fn kinds_of(item: &OutlineItem) -> Vec<String> {
    if item.key.starts_with("note:") {
        return vec!["note".to_owned()];
    }
    let Some(id) = &item.id else {
        return Vec::new();
    };
    let kind = match id.kind() {
        ElementKind::System => "system",
        ElementKind::Actor => "actor",
        ElementKind::External => "external",
        ElementKind::Container => "container",
        ElementKind::Component => "component",
        ElementKind::Entity => "entity",
        ElementKind::Relation => "link",
        ElementKind::Environment => "environment",
        ElementKind::Pipeline => "pipeline",
        ElementKind::Job => "job",
        ElementKind::Flow => "flow",
        ElementKind::ConfigKey => "config",
    };
    let mut out = vec![kind.to_owned()];
    let by_tone = matches!(
        id.kind(),
        ElementKind::Actor | ElementKind::External | ElementKind::Container | ElementKind::Pipeline
    );
    if by_tone && item.tone != Tone::Neutral {
        out.push(item.tone.name().to_owned());
        out.push(item.tone.word().to_owned());
        out.extend(item.tone.word().split(' ').map(ToOwned::to_owned));
    }
    out
}

/// The rows of one section, each with its searchable text (lower case).
fn items_of(
    model: &ArchModel,
    diff: Option<&ModelDiff>,
    section: &'static str,
) -> Vec<(OutlineItem, String)> {
    let status = |id: &ElementId| super::shown_status(diff, id);
    let element = |id: &ElementId, detail: String, tech: &[std::sync::Arc<str>]| {
        let (tone, icon) = tone_and_icon(model, id);
        let name = super::texts::element_name(model, id);
        let kind_line = element_kind_line(model, id);
        let path = element_path(model, id).unwrap_or_default();
        let hay = format!(
            "{name}\n{detail}\n{kind_line}\n{path}\n{}",
            tech.iter()
                .map(AsRef::as_ref)
                .collect::<Vec<&str>>()
                .join("\n")
        )
        .to_lowercase();
        (
            OutlineItem {
                section,
                key: id.to_string(),
                id: Some(id.clone()),
                tone,
                icon,
                name,
                detail,
                confidence: element_confidence(model, id),
                status: status(id),
                age: None,
                secret: false,
                diagram: diagram_of(model, id),
                aria: part_name(model, id).text(),
                action: None,
            },
            hay,
        )
    };
    let path_of = |id: &ElementId| element_path(model, id).unwrap_or_default();
    match section {
        "Services" => model
            .containers
            .iter()
            .filter(|c| !c.kind.is_data_store())
            .map(|c| element(&c.id, path_of(&c.id), &c.technology))
            .collect(),
        "Data stores" => model
            .containers
            .iter()
            .filter(|c| c.kind.is_data_store())
            .map(|c| element(&c.id, path_of(&c.id), &c.technology))
            .collect(),
        "External systems" => model
            .externals
            .iter()
            .map(|e| element(&e.id, category_words(e.category).to_owned(), &[]))
            .collect(),
        "Actors" => model
            .actors
            .iter()
            .map(|a| element(&a.id, element_kind_line(model, &a.id), &[]))
            .collect(),
        "Components" => model
            .components
            .iter()
            .map(|c| element(&c.id, c.root.to_string(), &c.technology))
            .collect(),
        "Data" => model
            .entities
            .iter()
            .map(|e| element(&e.id, entity_source_words(e.source).to_owned(), &[]))
            .collect(),
        "Environments" => model
            .environments
            .iter()
            .map(|e| element(&e.id, env_words(e.kind).to_owned(), &[]))
            .collect(),
        "Pipelines" => model
            .pipelines
            .iter()
            .map(|p| element(&p.id, p.path.to_string(), &[]))
            .collect(),
        "Flows" => model
            .flows
            .iter()
            .map(|f| element(&f.id, String::new(), &[]))
            .collect(),
        "Config names" => model
            .config
            .iter()
            .map(|k| {
                let id = k.id();
                let users: Vec<String> = k
                    .used_by
                    .iter()
                    .map(|u| super::texts::element_name(model, u))
                    .collect();
                let (mut item, hay) = element(&id, users.join(", "), &[]);
                item.secret = k.secret;
                if k.secret {
                    item.icon = ICON_KEY;
                }
                (item, hay)
            })
            .collect(),
        "Notes" => model
            .notes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let item = OutlineItem {
                    section,
                    key: format!("note:{i}"),
                    id: n.about.first().cloned(),
                    tone: Tone::Neutral,
                    icon: ICON_NOTE,
                    name: n.text.to_string(),
                    detail: String::new(),
                    confidence: Confidence::Exact,
                    status: None,
                    age: None,
                    secret: false,
                    diagram: n
                        .about
                        .first()
                        .map_or(Diagram::Overview, |id| diagram_of(model, id)),
                    aria: n.text.to_string(),
                    action: None,
                };
                let hay = n.text.to_lowercase();
                (item, hay)
            })
            .collect(),
        _ => Vec::new(),
    }
}
