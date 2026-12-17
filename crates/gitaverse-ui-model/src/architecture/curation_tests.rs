//! Curation without a window (ui-spec.md section 11): what the Details menu offers for each kind
//! of element, how a correction is kept, the user's note in Details, the outline's sections
//! "Hidden" and "No longer found", and the texts.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::collections::BTreeMap;
use std::sync::Arc;

use super::*;
use crate::architecture::tests::view_of;
use crate::architecture::{OutlineRow, arch_details, arch_outline, demo_model, shown_model};

const API: &str = "ctr:services/api#api";
const WORKER: &str = "ctr:services/worker#worker";

fn id(text: &str) -> ElementId {
    ElementId::parse(text).unwrap()
}

/// The demo's view with `overrides` applied, as the store shows it.
fn curated(overrides: BTreeMap<ElementId, Override>) -> ArchView {
    let raw = demo_model();
    let (model, orphans) = shown_model(&raw, None, &[], &overrides);
    let mut v = view_of(raw);
    v.model = Some(Arc::new(model));
    v.overrides = Arc::new(overrides);
    v.orphans = orphans;
    v
}

fn hidden() -> Override {
    Override {
        hidden: true,
        ..Override::default()
    }
}

/// The sections of `rows` with their counts and whether they are collapsed.
fn sections(rows: &[OutlineRow]) -> Vec<(&'static str, usize, bool)> {
    rows.iter()
        .filter_map(|r| match r {
            OutlineRow::Section(s) => Some((s.name, s.count, s.collapsed)),
            OutlineRow::Item(_) => None,
        })
        .collect()
}

fn items_of<'a>(rows: &'a [OutlineRow], section: &str) -> Vec<&'a OutlineItem> {
    rows.iter()
        .filter_map(|r| match r {
            OutlineRow::Item(i) if i.section == section => Some(i),
            _ => None,
        })
        .collect()
}

#[test]
fn the_menu_offers_what_each_kind_of_element_allows() {
    use CurationAction::{Hide, Note, Rename, Undo};
    let v = curated(BTreeMap::new());
    assert_eq!(curation_menu(&v, &id(API)), [Rename, Note, Hide]);
    assert_eq!(
        curation_menu(&v, &ElementId::component_package("packages/types")),
        [Rename, Note, Hide]
    );
    // A configuration name is its identity; the system cannot be hidden.
    assert_eq!(
        curation_menu(&v, &ElementId::config_key("DATABASE_URL")),
        [Note, Hide]
    );
    assert_eq!(curation_menu(&v, &ElementId::system()), [Rename, Note]);
    // A link is never edited, and something the view does not show offers nothing.
    let link = demo_model().relations[0].id.clone();
    assert!(curation_menu(&v, &link).is_empty());
    assert!(curation_menu(&v, &id("ctr:svc/gone#gone")).is_empty());
    // With a correction, "Undo my changes to this part" comes last; for a link only it.
    let mut o = BTreeMap::new();
    o.insert(
        id(API),
        Override {
            note: Some(Arc::from("checked by hand")),
            ..Override::default()
        },
    );
    o.insert(
        link.clone(),
        Override {
            name: Some(Arc::from("calls")),
            ..Override::default()
        },
    );
    let v = curated(o);
    assert_eq!(curation_menu(&v, &id(API)), [Rename, Note, Hide, Undo]);
    assert_eq!(curation_menu(&v, &link), [Undo]);
    let labels: Vec<&str> = [Rename, Note, Hide, Undo]
        .iter()
        .map(|a| a.label())
        .collect();
    assert_eq!(
        labels,
        [
            "Rename…",
            "Add a note…",
            "Hide (not part of the architecture)",
            "Undo my changes to this part"
        ]
    );
}

#[test]
fn a_correction_left_with_nothing_is_removed_and_no_change_is_none() {
    let mut o = BTreeMap::new();
    o.insert(id(API), hidden());
    let shown = changed_overrides(&o, &id(API), |x| x.hidden = false).unwrap();
    assert!(shown.is_empty(), "an empty correction is not kept");
    assert_eq!(changed_overrides(&o, &id(API), |x| x.hidden = true), None);
    let named = changed_overrides(&o, &id(WORKER), |x| x.name = kept_text("  jobs  ")).unwrap();
    assert_eq!(
        named.get(&id(WORKER)).unwrap().name.as_deref(),
        Some("jobs")
    );
    assert_eq!(kept_text("   "), None);
}

#[test]
fn the_rename_and_note_fields_start_from_what_is_shown() {
    let mut o = BTreeMap::new();
    o.insert(
        id(API),
        Override {
            name: Some(Arc::from("storefront")),
            note: Some(Arc::from("checked by hand")),
            ..Override::default()
        },
    );
    let v = curated(o);
    assert_eq!(curation_name(&v, &id(API)), "storefront");
    assert_eq!(curation_note(&v, &id(API)), "checked by hand");
    assert_eq!(curation_note(&v, &id(WORKER)), "");
}

#[test]
fn the_users_note_is_the_first_note_in_details_whatever_the_kind() {
    let types = ElementId::component_package("packages/types");
    let mut o = BTreeMap::new();
    for target in [id(API), types.clone()] {
        o.insert(
            target,
            Override {
                note: Some(Arc::from("checked by hand")),
                ..Override::default()
            },
        );
    }
    let v = curated(o);
    for target in [id(API), types] {
        let d = arch_details(&v, &target, 0).unwrap();
        assert_eq!(d.notes.first().map(String::as_str), Some("checked by hand"));
        assert_eq!(
            d.notes.iter().filter(|n| *n == "checked by hand").count(),
            1,
            "once, even where the model keeps the note itself"
        );
    }
}

#[test]
fn the_outline_lists_hidden_parts_collapsed_and_gone_corrections_with_their_buttons() {
    let mut o = BTreeMap::new();
    o.insert(
        id(WORKER),
        Override {
            name: Some(Arc::from("jobs")),
            hidden: true,
            ..Override::default()
        },
    );
    o.insert(
        id("ctr:svc/gone#gone"),
        Override {
            name: Some(Arc::from("legacy")),
            ..Override::default()
        },
    );
    let mut v = curated(o);
    assert_eq!(v.orphans, [id("ctr:svc/gone#gone")]);
    let rows = arch_outline(&v, 0);
    let s = sections(&rows);
    assert_eq!(
        &s[s.len() - 2..],
        [("Hidden", 1, true), ("No longer found", 1, false)]
    );
    assert!(
        items_of(&rows, "Services")
            .iter()
            .all(|i| i.id != Some(id(WORKER))),
        "a hidden part is not among the services"
    );
    let gone = items_of(&rows, GONE_SECTION);
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].name, "legacy");
    assert_eq!(gone[0].detail, "renamed to legacy");
    assert_eq!(gone[0].aria, "legacy, no longer found, renamed to legacy");
    assert_eq!(
        gone[0].action,
        Some(OutlineAction::Forget(id("ctr:svc/gone#gone")))
    );
    assert_eq!(gone[0].id, None, "the row selects nothing");
    // Opened, "Hidden" lists the part with its rename and its kind's colour.
    v.collapsed.clear();
    let rows = arch_outline(&v, 0);
    let hidden_rows = items_of(&rows, HIDDEN_SECTION);
    assert_eq!(hidden_rows.len(), 1);
    let h = hidden_rows[0];
    assert_eq!(h.name, "jobs");
    assert_eq!(h.key, format!("hidden:{WORKER}"));
    assert_eq!(h.action, Some(OutlineAction::ShowAgain(id(WORKER))));
    assert_eq!(
        h.tone,
        crate::architecture::tone_of(&demo_model(), &id(WORKER))
    );
    assert!(h.aria.starts_with("jobs, ") && h.aria.ends_with(", hidden"));
    // The filter's words narrow these sections too.
    v.filter = "legacy".to_owned();
    let s = sections(&arch_outline(&v, 0));
    assert_eq!(s, [("No longer found", 1, false)]);
}

#[test]
fn without_corrections_the_outline_has_no_curation_section() {
    let v = curated(BTreeMap::new());
    let s = sections(&arch_outline(&v, 0));
    assert!(
        s.iter()
            .all(|(n, _, _)| *n != HIDDEN_SECTION && *n != GONE_SECTION)
    );
    assert!(v.collapsed.contains(HIDDEN_SECTION), "collapsed at first");
}

#[test]
fn the_texts_name_the_part_and_what_changed() {
    assert_eq!(
        renamed_text("api", "storefront"),
        "Renamed api to storefront."
    );
    assert_eq!(
        rename_removed_text("api"),
        "api has its discovered name again."
    );
    assert_eq!(note_added_text("api"), "Note added to api.");
    assert_eq!(note_removed_text("api"), "Note removed from api.");
    assert_eq!(
        hidden_text("worker"),
        "worker is hidden. The outline lists it under Hidden."
    );
    assert_eq!(shown_text("worker"), "worker is shown again.");
    assert_eq!(undone_text("api"), "Your changes to api were undone.");
    let all = Override {
        name: Some(Arc::from("jobs")),
        description: None,
        note: Some(Arc::from("n")),
        hidden: true,
    };
    assert_eq!(override_words(&all), "renamed to jobs · a note · hidden");
    assert_eq!(gone_name(&id("ctr:svc/gone#gone"), None), "gone");
    assert_eq!(gone_name(&id("ctr:svc/gone#gone"), Some(&all)), "jobs");
}
