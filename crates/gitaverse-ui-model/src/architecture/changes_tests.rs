//! What changed, wherever it shows (ui-spec.md sections 4 to 8 and 15.3 to 15.9): removed parts
//! in the layout, the highlight of a status entry, of the age entry and of the status filter,
//! the dots of new and removed links, the legend's groups, the outline, the list of changes,
//! Details, the Overview, and every accessible name of section 15.9.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::*;
use crate::architecture::tests::{cmp, ctr, ev, ext, model, rel, view_of};
use crate::architecture::{
    Actor, ActorKind, ArchAges, ArchFirstSeen, ArchLayout, ArchView, BaselineState, Confidence,
    ContainerKind, DAY_MS, Diagram, ExternalCategory, HighlightSource, LegendGroupKind, LegendKey,
    OutlineRow, RelationKind, Since, StatusFilter, Strength, Tone, arch_layout_of, arch_legend,
    compare, flow_marks, highlight, legend, node_strength,
};

const NOW: i64 = 1_800_000_000_000;
const BY: &str = "9f1c2ab0000000000000000000000000000000ff";
const AFTER: &str = "c0ffee10000000000000000000000000000000ff";

fn cid(name: &str) -> ElementId {
    ElementId::container(&format!("svc/{name}"), name)
}

fn customer() -> Actor {
    Actor {
        id: ElementId::actor("user"),
        name: Arc::from("Customer"),
        kind: ActorKind::Person,
        evidence: Vec::new(),
        confidence: Confidence::Guess,
        note: None,
    }
}

fn redis(image: &str) -> crate::architecture::Container {
    let mut r = ctr("redis", ContainerKind::Cache);
    r.name = Arc::from("Redis");
    r.image = Some(Arc::from(image));
    r
}

fn mailer(place: &str) -> crate::architecture::Container {
    let mut m = ctr("mailer", ContainerKind::Worker);
    m.id = ElementId::container(place, "mailer");
    m.root = Some(Arc::from(place));
    m
}

/// The shop of ui-spec.md section 15.9, 7 days back: api, Redis 7.2, `SendGrid` and a mailer.
fn base() -> ArchModel {
    let sendgrid = ext("sendgrid", "SendGrid", ExternalCategory::Email);
    model(|m| {
        m.actors = vec![customer()];
        m.containers = vec![
            ctr("api", ContainerKind::Api),
            redis("redis:7.2"),
            mailer("svc/mailer"),
        ];
        m.relations = vec![rel(&cid("api"), &sendgrid.id, RelationKind::Sends, "email")];
        m.externals = vec![sendgrid];
    })
}

/// The shop now: a worker (inferred) and Amazon S3 are new, Redis runs 7.4, `SendGrid` is gone,
/// the mailer moved to apps/mailer.
fn head() -> ArchModel {
    let s3 = ext("aws-s3", "Amazon S3", ExternalCategory::ObjectStorage);
    let mut worker = ctr("worker", ContainerKind::Worker);
    worker.confidence = Confidence::Heuristic;
    model(|m| {
        m.actors = vec![customer()];
        m.containers = vec![
            ctr("api", ContainerKind::Api),
            worker,
            redis("redis:7.4"),
            mailer("apps/mailer"),
        ];
        m.relations = vec![
            rel(
                &cid("api"),
                &cid("worker"),
                RelationKind::Publishes,
                "queue emails",
            ),
            rel(&cid("api"), &s3.id, RelationKind::Uses, "files"),
        ];
        m.externals = vec![s3];
    })
}

fn seen(days: i64) -> ArchFirstSeen {
    ArchFirstSeen {
        by_oid: BY.to_owned(),
        by_ms: NOW - days * DAY_MS,
        after_oid: Some(AFTER.to_owned()),
        after_ms: Some(NOW - days * DAY_MS - 1),
        exact: true,
    }
}

/// The shop's view with the worker 3 days old and Amazon S3 12 days old, no baseline.
fn plain() -> ArchView {
    let mut v = view_of(head());
    v.repository = true;
    v.head_model = Some(Arc::new(head()));
    v.ages = Some(Arc::new(ArchAges {
        head: BY.to_owned(),
        parts: [
            (cid("worker"), seen(3)),
            (ElementId::external_product("aws-s3"), seen(12)),
        ]
        .into_iter()
        .collect(),
        cut: false,
    }));
    v.diagram = Diagram::Containers;
    v
}

/// [`plain`] compared with [`base`], "7 days ago", read from c0ffee1 of 2 Dec 2026.
fn shop() -> ArchView {
    let mut v = plain();
    let base = Arc::new(base());
    let (d, merged) = compare(&base, &BTreeMap::new(), v.model.as_deref().unwrap());
    v.since = Since::DaysAgo(7);
    v.baseline = BaselineState::Ready {
        label: "7 days ago".to_owned(),
        oid: Some(AFTER.to_owned()),
        time_ms: Some(crate::demo::utc_millis(2026, 12, 2, 10, 0)),
    };
    v.baseline_model = Some(base);
    v.diff = Some(Arc::new(d));
    v.merged = Some(Arc::new(merged));
    v.diff_label = Some("7 days ago".to_owned());
    v
}

/// `v` with its layout of `diagram`.
fn laid(mut v: ArchView, diagram: Diagram) -> (ArchView, Arc<ArchLayout>) {
    v.diagram = diagram;
    let l = Arc::new(arch_layout_of(&v, NOW).unwrap());
    v.layout = Some(Arc::clone(&l));
    (v, l)
}

fn index(l: &ArchLayout, title: &str) -> usize {
    l.nodes
        .iter()
        .position(|n| n.title == title)
        .unwrap_or_else(|| panic!("no part {title}"))
}

fn name_of(l: &ArchLayout, title: &str) -> String {
    l.nodes[index(l, title)].name.clone()
}

// ------------------------------------------------------------------ the layout

#[test]
fn a_removed_part_is_laid_out_in_its_lane_and_show_removed_leaves_it_out() {
    let (_, l) = laid(shop(), Diagram::Containers);
    let sendgrid = &l.nodes[index(&l, "SendGrid")];
    assert_eq!(sendgrid.status, Some(Status::Removed));
    assert_eq!(l.nodes[index(&l, "worker")].status, Some(Status::New));
    assert_eq!(l.nodes[index(&l, "Redis")].status, Some(Status::Changed));
    assert_eq!(l.nodes[index(&l, "api")].status, None);
    // SendGrid stands in the external services' lane, as it did.
    let lane = &l.lanes[sendgrid.lane];
    assert!(lane.nodes.contains(&index(&l, "SendGrid")));
    let (_, before) = laid(view_of(base()), Diagram::Containers);
    let old = &before.nodes[index(&before, "SendGrid")];
    assert_eq!(lane.label, before.lanes[old.lane].label);
    // Its link carries Removed; the new links New.
    let status_of = |to: &str| {
        let t = index(&l, to);
        l.edges.iter().find(|e| e.to == t).map(|e| e.status)
    };
    assert_eq!(status_of("SendGrid"), Some(Some(Status::Removed)));
    assert_eq!(status_of("worker"), Some(Some(Status::New)));
    assert_eq!(l.since.as_deref(), Some("7 days ago"));
    assert!(l.show_removed);
    assert_eq!(l.hidden_removed, 0);
    // "Show removed" off: SendGrid and its link are left out and counted.
    let mut v = shop();
    v.show_removed = false;
    let (_, l) = laid(v, Diagram::Containers);
    assert!(l.nodes.iter().all(|n| n.title != "SendGrid"));
    assert!(l.edges.iter().all(|e| e.status != Some(Status::Removed)));
    assert!(!l.show_removed);
    assert_eq!(l.hidden_removed, 1);
}

#[test]
fn every_accessible_name_of_the_table() {
    let (_, l) = laid(shop(), Diagram::Containers);
    assert_eq!(
        name_of(&l, "worker"),
        "worker, worker, new since 7 days ago, added 3 days ago, approximate"
    );
    assert_eq!(
        name_of(&l, "Redis"),
        "Redis, cache, changed since 7 days ago"
    );
    assert_eq!(
        name_of(&l, "SendGrid"),
        "SendGrid, external system, removed since 7 days ago"
    );
    assert_eq!(name_of(&l, "api"), "api, service");
    let (_, plain) = laid(plain(), Diagram::Containers);
    assert_eq!(
        name_of(&plain, "Amazon S3"),
        "Amazon S3, object storage, external, added 12 days ago"
    );
    let (_, ctx) = laid(shop(), Diagram::Context);
    assert_eq!(name_of(&ctx, "Customer"), "Customer, actor, a guess");
    // A component of the Core layer, new since a tag.
    let now = model(|m| m.components = vec![cmp("crates/arch-model", Some("Core"))]);
    let mut v = view_of(now);
    let (d, merged) = compare(
        &model(|_| {}),
        &BTreeMap::new(),
        v.model.as_deref().unwrap(),
    );
    v.diff = Some(Arc::new(d));
    v.merged = Some(Arc::new(merged));
    v.diff_label = Some("v1.4.0".to_owned());
    let (_, l) = laid(v, Diagram::Components);
    assert_eq!(
        name_of(&l, "arch-model"),
        "arch-model, component, layer Core, new since v1.4.0"
    );
}

// ------------------------------------------------------------------ the highlight

#[test]
fn a_status_entry_and_the_age_entry_light_their_parts() {
    let (mut v, l) = laid(shop(), Diagram::Containers);
    v.legend_hover = Some(LegendKey::Status(Status::New));
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Legend);
    let mut lit: Vec<&str> = hl
        .lit_nodes
        .iter()
        .map(|i| l.nodes[*i].title.as_str())
        .collect();
    lit.sort_unstable();
    assert_eq!(lit, ["Amazon S3", "worker"]);
    assert!(hl.lit_edges.is_empty());
    v.legend_hover = Some(LegendKey::Age);
    let hl = highlight(&v, &l);
    let mut lit: Vec<&str> = hl
        .lit_nodes
        .iter()
        .map(|i| l.nodes[*i].title.as_str())
        .collect();
    lit.sort_unstable();
    // Amazon S3 is 12 days old; the worker 3: both are fairly new.
    assert_eq!(lit, ["Amazon S3", "worker"]);
}

#[test]
fn the_filter_shows_with_a_selection_and_the_keyboard_and_gives_way_to_the_pointer() {
    let (mut v, l) = laid(shop(), Diagram::Containers);
    let api = cid("api");
    v.status_filter = StatusFilter::Changed;
    v.selection = Some(api.clone());
    v.cursor = Some(cid("worker"));
    v.canvas_focus = true;
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Filter);
    let mut lit: Vec<&str> = hl
        .lit_nodes
        .iter()
        .map(|i| l.nodes[*i].title.as_str())
        .collect();
    lit.sort_unstable();
    // Redis and the mailer changed; api is selected and stays lit under the filter.
    assert_eq!(lit, ["Redis", "api", "mailer"]);
    assert!(hl.lit_edges.is_empty());
    assert_eq!(node_strength(&hl, index(&l, "worker")), Strength::Stepped);
    // A link between two lit parts stays at rest; the others step back.
    for (k, e) in l.edges.iter().enumerate() {
        let between = hl.lit_nodes.contains(&e.from) && hl.lit_nodes.contains(&e.to);
        let s = crate::architecture::edge_strength(&hl, &l, k);
        assert_eq!(s == Strength::Normal, between);
    }
    // What the pointer is on shows instead, for as long as it is.
    v.hover = Some(cid("worker"));
    assert_eq!(highlight(&v, &l).source, HighlightSource::Hover);
    v.hover = None;
    v.legend_hover = Some(LegendKey::Tone(Tone::Cache));
    assert_eq!(highlight(&v, &l).source, HighlightSource::Legend);
    v.legend_hover = None;
    assert_eq!(highlight(&v, &l).source, HighlightSource::Filter);
    // All: the keyboard's part shows again.
    v.status_filter = StatusFilter::All;
    assert_eq!(highlight(&v, &l).source, HighlightSource::Cursor);
    // Without a comparison the filter does nothing.
    let (mut p, pl) = laid(plain(), Diagram::Containers);
    p.status_filter = StatusFilter::New;
    assert_eq!(highlight(&p, &pl).source, HighlightSource::None);
}

#[test]
fn a_removed_link_carries_no_dot_and_a_new_link_says_so() {
    let (v, l) = laid(shop(), Diagram::Containers);
    let hl = highlight(&v, &l);
    let marks = flow_marks(&l, &hl, 1.0, NOW);
    let removed: Vec<usize> = l
        .edges
        .iter()
        .enumerate()
        .filter(|(_, e)| e.status == Some(Status::Removed))
        .map(|(k, _)| k)
        .collect();
    assert_eq!(removed.len(), 1);
    assert!(marks.iter().all(|m| !removed.contains(&m.edge)));
    let to_worker = l
        .edges
        .iter()
        .position(|e| e.to == index(&l, "worker"))
        .unwrap();
    let m = marks.iter().find(|m| m.edge == to_worker).unwrap();
    assert_eq!(m.status, Some(Status::New));
}

// ------------------------------------------------------------------ the legend

#[test]
fn the_legend_counts_the_statuses_and_says_whether_removed_parts_show() {
    let (mut v, l) = laid(shop(), Diagram::Containers);
    let m = v.merged.clone().unwrap();
    let lg = legend(&m, &l, true);
    let kinds: Vec<LegendGroupKind> = lg.groups.iter().map(|g| g.kind).collect();
    assert_eq!(
        kinds,
        [
            LegendGroupKind::Kinds,
            LegendGroupKind::Status,
            LegendGroupKind::Age,
            LegendGroupKind::Lines
        ]
    );
    let status = &lg.groups[1];
    assert_eq!(status.heading, "Status since 7 days ago");
    assert_eq!(status.removed_shown, Some(true));
    let entries: Vec<(String, Option<usize>)> = status
        .entries
        .iter()
        .map(|e| (e.label.clone(), e.count))
        .collect();
    assert_eq!(
        entries,
        [
            ("NEW".to_owned(), Some(2)),
            ("CHANGED".to_owned(), Some(2)),
            ("REMOVED".to_owned(), Some(1)),
        ]
    );
    assert_eq!(status.entries[0].name, "New, 2 parts, show only these");
    assert_eq!(status.entries[2].icon, Some("remove"));
    // The filter's entry is pressed.
    v.status_filter = StatusFilter::Removed;
    let lg = arch_legend(&v, &l, true);
    let pressed: Vec<bool> = lg.groups[1].entries.iter().map(|e| e.pressed).collect();
    assert_eq!(pressed, [false, false, true]);
    // With "Show removed" off, the removed part still counts and the chip says so.
    let mut hidden = shop();
    hidden.show_removed = false;
    let (_, l) = laid(hidden, Diagram::Containers);
    let lg = legend(&m, &l, true);
    let status = lg
        .groups
        .iter()
        .find(|g| g.kind == LegendGroupKind::Status)
        .unwrap();
    assert_eq!(status.entries[2].count, Some(1));
    assert_eq!(status.removed_shown, Some(false));
    // Without a baseline there is no status group.
    let (_, l) = laid(plain(), Diagram::Containers);
    let lg = legend(&m, &l, true);
    assert!(lg.groups.iter().all(|g| g.kind != LegendGroupKind::Status));
}

#[test]
fn the_legend_keeps_its_status_group_while_nothing_is_compared() {
    use crate::architecture::{
        ArchDocument, STATUS_HIDDEN_TEXT, STATUS_READING_TEXT, STATUS_UNAVAILABLE_TEXT,
    };
    let status_of = |v: &ArchView| {
        let (v, l) = laid(v.clone(), Diagram::Containers);
        let lg = arch_legend(&v, &l, true);
        let kinds: Vec<LegendGroupKind> = lg.groups.iter().map(|g| g.kind).collect();
        let g = lg
            .groups
            .iter()
            .find(|g| g.kind == LegendGroupKind::Status)
            .cloned();
        (kinds, g)
    };
    // Since nothing: the group stands after Kinds, with no entries and the mock's sentence.
    let mut v = plain();
    v.since = Since::Nothing;
    let (kinds, g) = status_of(&v);
    assert_eq!(
        kinds,
        [
            LegendGroupKind::Kinds,
            LegendGroupKind::Status,
            LegendGroupKind::Age,
            LegendGroupKind::Lines
        ]
    );
    let g = g.unwrap();
    assert_eq!((g.title, g.heading.as_str()), ("Status", "Status"));
    assert_eq!(g.entries.len(), 0);
    assert_eq!(g.removed_shown, None);
    assert_eq!(g.note, Some(STATUS_HIDDEN_TEXT));
    // The baseline cannot be read.
    v.since = Since::DaysAgo(90);
    v.baseline = BaselineState::Unavailable("no".to_owned());
    assert_eq!(status_of(&v).1.unwrap().note, Some(STATUS_UNAVAILABLE_TEXT));
    // The baseline is being read, and the default is not decided yet.
    v.baseline = BaselineState::Loading;
    assert_eq!(status_of(&v).1.unwrap().note, Some(STATUS_READING_TEXT));
    v.since = Since::Auto;
    v.baseline = BaselineState::None;
    assert_eq!(status_of(&v).1.unwrap().note, Some(STATUS_READING_TEXT));
    // In Components it stands after Layers.
    let (v2, l) = laid(v.clone(), Diagram::Components);
    let lg = arch_legend(&v2, &l, true);
    if let Some(i) = lg
        .groups
        .iter()
        .position(|g| g.kind == LegendGroupKind::Layers)
    {
        assert_eq!(lg.groups[i + 1].kind, LegendGroupKind::Status);
    }
    // A folder without a repository and without a saved model has no such group ...
    let mut folder = plain();
    folder.repository = false;
    folder.since = Since::Nothing;
    assert!(status_of(&folder).1.is_none());
    // ... a folder with a saved model has it.
    folder.saved_document = Some(Arc::new(ArchDocument::new(head())));
    assert_eq!(status_of(&folder).1.unwrap().note, Some(STATUS_HIDDEN_TEXT));
    // With a comparison the group is the one of [`legend`].
    let (v, l) = laid(shop(), Diagram::Containers);
    let m = v.merged.clone().unwrap();
    let with = arch_legend(&v, &l, true);
    let plain_legend = legend(&m, &l, true);
    let shown = with
        .groups
        .iter()
        .find(|g| g.kind == LegendGroupKind::Status)
        .unwrap();
    let made = plain_legend
        .groups
        .iter()
        .find(|g| g.kind == LegendGroupKind::Status)
        .unwrap();
    assert_eq!(shown, made);
    assert_eq!(shown.note, None);
    assert_eq!(shown.entries.len(), 3);
}

// ------------------------------------------------------------------ the outline

fn items(rows: &[OutlineRow]) -> Vec<&crate::architecture::OutlineItem> {
    rows.iter()
        .filter_map(|r| match r {
            OutlineRow::Item(i) => Some(i),
            OutlineRow::Section(_) => None,
        })
        .collect()
}

#[test]
fn the_outline_lists_removed_parts_with_statuses_ages_and_filters() {
    let mut v = shop();
    let rows = arch_outline(&v, NOW);
    let all = items(&rows);
    let item = |name: &str| *all.iter().find(|i| i.name == name).unwrap();
    assert_eq!(item("SendGrid").status, Some(Status::Removed));
    assert_eq!(item("worker").status, Some(Status::New));
    assert_eq!(item("worker").age.as_ref().unwrap().chip, "3 d");
    assert_eq!(item("SendGrid").age, None);
    assert_eq!(
        item("worker").aria,
        "worker, worker, new since 7 days ago, added 3 days ago, approximate"
    );
    for (filter, names) in [
        ("status:new", vec!["worker", "Amazon S3"]),
        ("status:removed", vec!["SendGrid"]),
        ("status:changed", vec!["Redis", "mailer"]),
        ("age:week", vec!["worker"]),
        ("age:month", vec!["Amazon S3"]),
        ("age:fresh", vec![]),
    ] {
        filter.clone_into(&mut v.filter);
        let rows = arch_outline(&v, NOW);
        let mut got: Vec<String> = items(&rows).iter().map(|i| i.name.clone()).collect();
        let mut want: Vec<String> = names.into_iter().map(str::to_owned).collect();
        got.sort();
        want.sort();
        assert_eq!(got, want, "{filter}");
    }
}

// ------------------------------------------------------------------ changes, Details, Overview

#[test]
fn the_list_of_changes_groups_the_parts_by_status() {
    let v = shop();
    let c = changes_list(&v, NOW).unwrap();
    assert_eq!(c.heading, "Changes since 7 days ago");
    assert_eq!(c.counts, "2 new · 2 changed · 1 removed");
    assert_eq!(c.empty, None);
    let rows: Vec<(Status, &str, &str)> = c
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .map(|r| (r.status, r.name.as_str(), r.text.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            (Status::New, "Amazon S3", "added 12 days ago"),
            (Status::New, "worker", "added 3 days ago"),
            (Status::Changed, "Redis", "Image: redis:7.2 → redis:7.4"),
            (Status::Changed, "mailer", "Moved: it was at svc/mailer."),
            (Status::Removed, "SendGrid", "removed since 7 days ago"),
        ]
    );
    assert_eq!(c.groups[0].rows[0].word, "NEW");
    assert_eq!(c.groups[2].rows[0].icon, "remove");
    // Nothing changed.
    let mut same = plain();
    let (d, merged) = compare(same.model.as_deref().unwrap(), &BTreeMap::new(), &head());
    same.diff = Some(Arc::new(d));
    same.merged = Some(Arc::new(merged));
    same.diff_label = Some("7 days ago".to_owned());
    let c = changes_list(&same, NOW).unwrap();
    assert_eq!(c.groups, []);
    assert_eq!(
        c.empty.as_deref(),
        Some("Nothing changed since 7 days ago.")
    );
    // Without a baseline there is no list.
    assert_eq!(changes_list(&plain(), NOW), None);
}

#[test]
fn details_say_how_each_part_changed() {
    let v = shop();
    let d = arch_details(&v, &cid("worker"), NOW).unwrap();
    assert_eq!(d.header.status, Some(Status::New));
    assert_eq!(
        d.age.as_deref(),
        Some("Fairly new: added 3 days ago, in 9f1c2ab.")
    );
    let ch = d.changes.unwrap();
    assert_eq!(ch.heading, "Changes since 7 days ago");
    assert_eq!(ch.lines, ["New: not present in c0ffee1 (2 Dec 2026)."]);
    assert_eq!(d.evidence_note, None);
    let d = arch_details(&v, &cid("redis"), NOW).unwrap();
    assert_eq!(
        d.changes.unwrap().lines,
        ["Changed since 7 days ago.", "Image: redis:7.2 → redis:7.4"]
    );
    let d = arch_details(&v, &ElementId::container("apps/mailer", "mailer"), NOW).unwrap();
    assert_eq!(
        d.changes.unwrap().lines,
        ["Changed since 7 days ago.", "Moved: it was at svc/mailer."]
    );
    let sendgrid = ElementId::external_product("sendgrid");
    let d = arch_details(&v, &sendgrid, NOW).unwrap();
    assert_eq!(d.header.status, Some(Status::Removed));
    assert_eq!(
        d.changes.unwrap().lines,
        ["Removed: last present in c0ffee1 (2 Dec 2026)."]
    );
    assert_eq!(d.evidence_note, Some("Read from the baseline commit."));
    assert_eq!(d.age, None);
    // The relation rows say their status.
    let d = arch_details(&v, &cid("api"), NOW).unwrap();
    let r = d
        .relations
        .iter()
        .find(|r| r.other == cid("worker"))
        .unwrap();
    assert_eq!(r.status, Some(Status::New));
    assert_eq!(
        r.name,
        "api publishes to worker, queue emails, new since 7 days ago"
    );
    // A link's own age.
    let mut aged = shop();
    let link = ElementId::relation(&cid("api"), &cid("worker"), RelationKind::Publishes, None);
    let mut ages = (*aged.ages.clone().unwrap()).clone();
    ages.parts.insert(link.clone(), seen(3));
    aged.ages = Some(Arc::new(ages));
    let d = arch_details(&aged, &link, NOW).unwrap();
    assert_eq!(d.age.as_deref(), Some("This link was added 3 days ago."));
    // The saved model as the baseline: no commit to name.
    let mut saved = shop();
    saved.baseline = BaselineState::Ready {
        label: "the saved model".to_owned(),
        oid: None,
        time_ms: None,
    };
    saved.diff_label = Some("the saved model".to_owned());
    let d = arch_details(&saved, &cid("worker"), NOW).unwrap();
    assert_eq!(
        d.changes.unwrap().lines,
        ["New: not present in the saved model."]
    );
    // Without a baseline: no changes section.
    let d = arch_details(&plain(), &cid("worker"), NOW).unwrap();
    assert_eq!(d.changes, None);
    assert_eq!(d.header.status, None);
}

#[test]
fn the_overview_starts_with_the_changes_and_its_rows_carry_status_and_age() {
    let o = arch_overview(&shop(), NOW).unwrap();
    let c = o.changes.as_ref().unwrap();
    assert_eq!(c.heading, "Changes since 7 days ago");
    let rows: Vec<&crate::architecture::OverviewRow> =
        o.cards.iter().flat_map(|c| c.rows.iter()).collect();
    let row = |name: &str| rows.iter().find(|r| r.name == name).copied();
    assert_eq!(row("worker").unwrap().status, Some(Status::New));
    assert_eq!(row("worker").unwrap().age.as_ref().unwrap().chip, "3 d");
    assert_eq!(row("Redis").unwrap().status, Some(Status::Changed));
    assert_eq!(row("api").unwrap().status, None);
    // A removed part is listed only in the Changes card.
    assert!(row("SendGrid").is_none());
    // Without a baseline: no Changes card, ages still.
    let o = arch_overview(&plain(), NOW).unwrap();
    assert_eq!(o.changes, None);
    let rows: Vec<&crate::architecture::OverviewRow> =
        o.cards.iter().flat_map(|c| c.rows.iter()).collect();
    let s3 = rows.iter().find(|r| r.name == "Amazon S3").unwrap();
    assert_eq!(s3.age.as_ref().unwrap().chip, "12 d");
    let _ = ev("x");
}

#[test]
fn a_changed_attribute_reads_before_and_after() {
    let names = id_names(&head());
    let line = attr_line(
        &AttrChange {
            key: Arc::from("image"),
            before: Some(Arc::from("postgres:15")),
            after: Some(Arc::from("postgres:16")),
        },
        &names,
    );
    assert_eq!(line, "Image: postgres:15 → postgres:16");
    let line = attr_line(
        &AttrChange {
            key: Arc::from("entrypoints"),
            before: None,
            after: Some(Arc::from("GET /")),
        },
        &names,
    );
    assert_eq!(line, "Entry points: added GET /");
}

fn attr(key: &str, before: &str, after: &str) -> AttrChange {
    let text = |t: &str| (!t.is_empty()).then(|| Arc::from(t));
    AttrChange {
        key: Arc::from(key),
        before: text(before),
        after: text(after),
    }
}

#[test]
fn a_changed_list_says_what_was_added_and_removed() {
    let names = id_names(&head());
    // The decisions page's example: the api's configuration names.
    assert_eq!(
        attr_line(
            &attr(
                "config",
                "DATABASE_URL, JWT_SECRET, PORT",
                "DATABASE_URL, JWT_SECRET, PORT, REDIS_URL, STRIPE_SECRET_KEY, \
                 STRIPE_WEBHOOK_SECRET"
            ),
            &names
        ),
        "Config: added REDIS_URL, STRIPE_SECRET_KEY, STRIPE_WEBHOOK_SECRET"
    );
    assert_eq!(
        attr_line(&attr("ports", "3000, 9229", "3000"), &names),
        "Ports: removed 9229"
    );
    assert_eq!(
        attr_line(
            &attr("config", "DATABASE_URL, PORT", "DATABASE_URL, REDIS_URL"),
            &names
        ),
        "Config: added REDIS_URL · removed PORT"
    );
}

#[test]
fn a_single_value_and_a_list_whose_order_alone_changed_read_before_and_after() {
    let names = id_names(&head());
    assert_eq!(
        attr_line(&attr("image", "postgres:15", "postgres:16"), &names),
        "Image: postgres:15 → postgres:16"
    );
    assert_eq!(
        attr_line(&attr("ports", "3000, 9229", "9229, 3000"), &names),
        "Ports: 3000, 9229 → 9229, 3000"
    );
}

// ------------------------------------------------------------------ names, not ids

/// A container `name` at `svc/a` (so `api` and `api-admin` share a root and one id starts the
/// other).
fn at_a(name: &str, kind: ContainerKind) -> crate::architecture::Container {
    let mut c = ctr(name, kind);
    c.id = ElementId::container("svc/a", name);
    c
}

fn on_compose(element: &ElementId) -> crate::architecture::Deployment {
    crate::architecture::Deployment {
        element: element.clone(),
        platform: Some(Arc::from("Docker Compose")),
        region: None,
        detail: None,
        evidence: vec![ev("compose.yml")],
        confidence: Confidence::Exact,
    }
}

fn local(deployed: &[&ElementId]) -> crate::architecture::Environment {
    crate::architecture::Environment {
        id: ElementId::environment("local"),
        name: Arc::from("local"),
        kind: crate::architecture::EnvKind::Local,
        deployments: deployed.iter().map(|e| on_compose(e)).collect(),
        config: Vec::new(),
        evidence: vec![ev("compose.yml")],
        confidence: Confidence::Exact,
        note: None,
    }
}

/// Compose before: db, api and a mailer on `local`. Now: the mailer is gone, `api-admin` and a
/// worker came, all on `local`.
fn compose_view() -> ArchView {
    let db = at_a("db", ContainerKind::Database);
    let api = at_a("api", ContainerKind::Api);
    let mailer = at_a("mailer", ContainerKind::Worker);
    let admin = at_a("api-admin", ContainerKind::WebApp);
    let worker = at_a("worker", ContainerKind::Worker);
    let base = model(|m| {
        m.environments = vec![local(&[&db.id, &api.id, &mailer.id])];
        m.containers = vec![db.clone(), api.clone(), mailer.clone()];
    });
    let now = model(|m| {
        m.environments = vec![local(&[&db.id, &api.id, &admin.id, &worker.id])];
        m.containers = vec![db, api, admin, worker];
    });
    let mut v = view_of(now);
    let (d, merged) = compare(&base, &BTreeMap::new(), v.model.as_deref().unwrap());
    v.since = Since::DaysAgo(7);
    v.baseline = BaselineState::Ready {
        label: "7 days ago".to_owned(),
        oid: None,
        time_ms: None,
    };
    v.baseline_model = Some(Arc::new(base));
    v.diff = Some(Arc::new(d));
    v.merged = Some(Arc::new(merged));
    v.diff_label = Some("7 days ago".to_owned());
    v
}

/// Whether `text` holds an element id.
fn holds_an_id(text: &str) -> bool {
    [
        "ctr:", "cmp:", "ext:", "env:", "job:", "ent:", "pipe:", "flow:", "cfg:", "act:", "rel:",
        "sys:",
    ]
    .iter()
    .any(|p| text.contains(p))
}

#[test]
fn a_changed_environment_names_the_containers_it_runs() {
    let v = compose_view();
    let c = changes_list(&v, NOW).unwrap();
    let rows: Vec<&ChangeRow> = c.groups.iter().flat_map(|g| g.rows.iter()).collect();
    for r in &rows {
        assert!(!holds_an_id(&r.text) && !holds_an_id(&r.aria), "{r:?}");
    }
    let env = rows.iter().find(|r| r.name == "local").unwrap();
    assert_eq!(env.status, Status::Changed);
    assert_eq!(env.kind, "environment");
    // `api-admin` is not read as `api`, and the removed mailer's name resolves.
    assert_eq!(
        env.text,
        "Deployments: added api-admin on Docker Compose, worker on Docker Compose · removed \
         mailer on Docker Compose"
    );
    assert_eq!(
        env.aria,
        format!("local, environment, changed since 7 days ago, {}", env.text)
    );
    // Details of the environment say it the same way.
    let d = arch_details(&v, &ElementId::environment("local"), NOW).unwrap();
    let lines = d.changes.unwrap().lines;
    assert_eq!(
        lines,
        ["Changed since 7 days ago.".to_owned(), env.text.clone()]
    );
}

#[test]
fn an_id_the_model_does_not_hold_stays_as_it_is() {
    let v = compose_view();
    let names = id_names(v.merged.as_deref().unwrap());
    let line = attr_line(
        &AttrChange {
            key: Arc::from("deployments"),
            before: Some(Arc::from("ctr:zz#queue on Docker Compose")),
            after: Some(Arc::from("ctr:svc/a#api-admin on Docker Compose")),
        },
        &names,
    );
    assert_eq!(
        line,
        "Deployments: added api-admin on Docker Compose · removed ctr:zz#queue on Docker Compose"
    );
    // The pairs come longest first, so an id that starts another is read last.
    let at = |id: &str| names.iter().position(|(i, _)| i == id).unwrap();
    assert!(at("ctr:svc/a#api-admin") < at("ctr:svc/a#api"));
    assert!(names.contains(&("ctr:svc/a#mailer".to_owned(), "mailer".to_owned())));
}

#[test]
fn two_parts_of_one_name_read_apart_by_their_kind() {
    let base = model(|m| m.containers = vec![ctr("api", ContainerKind::Api)]);
    let mut worker_component = cmp("libs/worker", None);
    worker_component.name = Arc::from("worker");
    let now = model(|m| {
        m.containers = vec![
            ctr("api", ContainerKind::Api),
            ctr("worker", ContainerKind::Worker),
        ];
        m.components = vec![worker_component];
    });
    let mut v = view_of(now);
    let (d, merged) = compare(&base, &BTreeMap::new(), v.model.as_deref().unwrap());
    v.diff = Some(Arc::new(d));
    v.merged = Some(Arc::new(merged));
    v.diff_label = Some("7 days ago".to_owned());
    v.baseline = BaselineState::Ready {
        label: "7 days ago".to_owned(),
        oid: None,
        time_ms: None,
    };
    let c = changes_list(&v, NOW).unwrap();
    let rows: Vec<&ChangeRow> = c
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .filter(|r| r.name == "worker")
        .collect();
    assert_eq!(rows.len(), 2);
    let said: Vec<(&str, &str)> = rows
        .iter()
        .map(|r| (r.kind.as_str(), r.aria.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            ("component", "worker, component, new since 7 days ago"),
            ("worker", "worker, worker, new since 7 days ago"),
        ]
    );
}

#[test]
fn a_row_s_accessible_name_says_name_kind_status_and_age_once() {
    let v = shop();
    let c = changes_list(&v, NOW).unwrap();
    let rows: Vec<(&str, &str, &str)> = c
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .map(|r| (r.name.as_str(), r.kind.as_str(), r.aria.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                "Amazon S3",
                "object storage",
                "Amazon S3, object storage, external, new since 7 days ago, added 12 days ago"
            ),
            (
                "worker",
                "worker",
                "worker, worker, new since 7 days ago, added 3 days ago, approximate"
            ),
            (
                "Redis",
                "cache",
                "Redis, cache, changed since 7 days ago, Image: redis:7.2 → redis:7.4"
            ),
            (
                "mailer",
                "worker",
                "mailer, worker, changed since 7 days ago, Moved: it was at svc/mailer."
            ),
            (
                "SendGrid",
                "external system",
                "SendGrid, external system, removed since 7 days ago"
            ),
        ]
    );
    // A new part without an age says its status once.
    let mut young = shop();
    young.ages = None;
    let c = changes_list(&young, NOW).unwrap();
    let s3 = c.groups[0]
        .rows
        .iter()
        .find(|r| r.name == "Amazon S3")
        .unwrap();
    assert_eq!(s3.text, "new since 7 days ago");
    assert_eq!(
        s3.aria,
        "Amazon S3, object storage, external, new since 7 days ago"
    );
}

// ------------------------------------------------------------------ removed by

const REMOVED_BY: &str = "4b1dd0e0000000000000000000000000000000ff";
const LAST_HELD: &str = "1a2b3c40000000000000000000000000000000ff";

/// [`shop`] with the search of the history answered for `base`: `SendGrid` removed by
/// [`REMOVED_BY`], exactly or as a range after [`LAST_HELD`].
fn removed_by(base: &str, exact: bool) -> ArchView {
    let mut v = shop();
    v.removals = Some(Arc::new(crate::architecture::ArchRemovals {
        base: base.to_owned(),
        parts: [(
            ElementId::external_product("sendgrid"),
            crate::architecture::ArchRemovedBy {
                by_oid: REMOVED_BY.to_owned(),
                by_summary: "drop SendGrid: Stripe sends the receipts".to_owned(),
                last_oid: LAST_HELD.to_owned(),
                exact,
            },
        )]
        .into_iter()
        .collect(),
    }));
    v
}

fn removed_line(v: &ArchView) -> Vec<String> {
    let d = arch_details(v, &ElementId::external_product("sendgrid"), NOW).unwrap();
    d.changes.unwrap().lines
}

#[test]
fn a_removed_part_names_the_commit_that_removed_it() {
    assert_eq!(
        removed_line(&removed_by(AFTER, true)),
        [
            "Removed: last present in c0ffee1 (2 Dec 2026); removed by 4b1dd0e \"drop SendGrid: \
             Stripe sends the receipts\"."
        ]
    );
}

#[test]
fn a_removed_part_found_in_a_range_names_the_two_commits() {
    assert_eq!(
        removed_line(&removed_by(AFTER, false)),
        ["Removed: last present in c0ffee1 (2 Dec 2026); removed between 1a2b3c4 and 4b1dd0e."]
    );
}

#[test]
fn a_removed_part_not_known_reads_as_before() {
    let plain = ["Removed: last present in c0ffee1 (2 Dec 2026).".to_owned()];
    // Still being asked.
    assert_eq!(removed_line(&shop()), plain);
    // Answered for another baseline.
    assert_eq!(removed_line(&removed_by("feedbeef", true)), plain);
    // Answered, but this part was not found.
    let mut v = removed_by(AFTER, true);
    if let Some(r) = v.removals.as_mut() {
        Arc::make_mut(r).parts.clear();
    }
    assert_eq!(removed_line(&v), plain);
    // The saved model as the baseline: it has no commit.
    let mut v = removed_by(AFTER, true);
    v.since = Since::Saved;
    v.baseline = BaselineState::Ready {
        label: "the saved model".to_owned(),
        oid: None,
        time_ms: None,
    };
    v.diff_label = Some("the saved model".to_owned());
    assert_eq!(
        removed_line(&v),
        ["Removed: last present in the saved model."]
    );
}
