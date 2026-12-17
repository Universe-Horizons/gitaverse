//! Curation in the store (ui-spec.md section 11): renaming a part, its note, hiding it and
//! showing it again, undoing those and forgetting a correction whose part is gone; the shown
//! model, the Save button's state, the transitions with motion on and off, a new discovery, the
//! comparison with a baseline, the layouts, the Overview, the export and the saved document.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::architecture::{
    ArchDocument, ArchMenu, ArchView, Diagram, ElementId, Override, SavedFile, SavedState,
    arch_details, arch_overview, demo_model, is_canvas, saved_state,
};
use crate::bridge::GitBridge;
use crate::demo::DEMO_NOW;
use crate::state::AppState;
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, fake_discovery};

const SHOP: &str = "/home/ana/code/shop";
const API: &str = "ctr:services/api#api";
const WORKER: &str = "ctr:services/worker#worker";

struct World {
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

/// [`SHOP`] open, its discovery answering the demo model with a saved file that holds it and
/// `saved` as its corrections; Architecture shown on `diagram`.
fn shop(saved: BTreeMap<ElementId, Override>, diagram: Diagram) -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    let mut doc = ArchDocument::new(demo_model());
    doc.overrides = saved;
    let mut d = fake_discovery();
    d.saved = SavedFile::Present;
    d.saved_document = Some(Arc::new(doc));
    bridge
        .lock()
        .architecture
        .discoveries
        .insert(SHOP.to_owned(), Ok(d));
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    ex.run(store.start());
    ex.settle();
    ex.run(store.open_repository(SHOP));
    ex.settle();
    store.show_architecture();
    ex.settle();
    store.set_arch_diagram(diagram);
    ex.settle();
    World { ex, store, bridge }
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn view(&self) -> ArchView {
        self.st().active_architecture().cloned().expect("a view")
    }

    fn container_name(&self, id: &str) -> Option<String> {
        self.view()
            .model
            .unwrap()
            .containers
            .iter()
            .find(|c| c.id.as_str() == id)
            .map(|c| c.name.to_string())
    }
}

fn id(text: &str) -> ElementId {
    ElementId::parse(text).unwrap()
}

#[test]
fn each_action_changes_the_shown_model_and_the_saved_state() {
    let w = shop(BTreeMap::new(), Diagram::Containers);
    let v = w.view();
    assert_eq!(saved_state(&v), SavedState::Same);
    let raw = v.raw.clone().unwrap();
    // Rename.
    w.store.open_arch_menu(ArchMenu::Part);
    w.store.rename_arch_element(&id(API), "  storefront ");
    let v = w.view();
    assert_eq!(w.container_name(API).as_deref(), Some("storefront"));
    assert_eq!(
        saved_state(&v),
        SavedState::Differs,
        "the Save button's dot"
    );
    assert_eq!(v.announce, "Renamed api to storefront.");
    assert_eq!(v.menu, None, "the menu closes");
    assert!(
        Arc::ptr_eq(v.raw.as_ref().unwrap(), &raw),
        "the discovered model stays"
    );
    assert!(
        v.layout
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|n| n.title == "storefront")
    );
    // An empty name removes the rename: the view says what the file says again.
    w.store.rename_arch_element(&id(API), "   ");
    let v = w.view();
    assert_eq!(w.container_name(API).as_deref(), Some("api"));
    assert!(v.overrides.is_empty());
    assert_eq!(saved_state(&v), SavedState::Same);
    assert_eq!(v.announce, "api has its discovered name again.");
    // A note.
    w.store.note_arch_element(&id(API), "checked by hand");
    let v = w.view();
    assert_eq!(saved_state(&v), SavedState::Differs);
    let d = arch_details(&v, &id(API), DEMO_NOW).unwrap();
    assert_eq!(d.notes.first().map(String::as_str), Some("checked by hand"));
    assert_eq!(v.announce, "Note added to api.");
    // Hide the selected part: it leaves the model and the selection.
    w.store.select_arch_element(Some(id(WORKER)));
    w.store.hide_arch_element(&id(WORKER));
    let v = w.view();
    assert_eq!(w.container_name(WORKER), None);
    assert_eq!(v.selection, None);
    assert_eq!(
        v.announce,
        "worker is hidden. The outline lists it under Hidden."
    );
    assert!(v.layout.as_ref().unwrap().node_of(&id(WORKER)).is_none());
    // Shown again.
    w.store.show_arch_element(&id(WORKER));
    let v = w.view();
    assert_eq!(w.container_name(WORKER).as_deref(), Some("worker"));
    assert_eq!(v.announce, "worker is shown again.");
    assert!(!v.overrides.contains_key(&id(WORKER)));
    // Undo every change to a part.
    w.store.rename_arch_element(&id(API), "storefront");
    w.store.reset_arch_override(&id(API));
    let v = w.view();
    assert!(v.overrides.is_empty());
    assert_eq!(w.container_name(API).as_deref(), Some("api"));
    assert_eq!(v.announce, "Your changes to api were undone.");
    assert_eq!(saved_state(&v), SavedState::Same);
}

#[test]
fn what_cannot_be_changed_changes_nothing() {
    let w = shop(BTreeMap::new(), Diagram::Containers);
    let link = demo_model().relations[0].id.clone();
    let before = w.view();
    w.store.rename_arch_element(&link, "calls");
    w.store.note_arch_element(&link, "a note");
    w.store.hide_arch_element(&link);
    w.store
        .rename_arch_element(&ElementId::config_key("DATABASE_URL"), "DB");
    w.store.hide_arch_element(&ElementId::system());
    w.store.show_arch_element(&id(API));
    w.store.reset_arch_override(&id(API));
    w.store
        .rename_arch_element(&id("ctr:svc/gone#gone"), "gone");
    let after = w.view();
    assert!(after.overrides.is_empty());
    assert!(Arc::ptr_eq(
        before.model.as_ref().unwrap(),
        after.model.as_ref().unwrap()
    ));
}

#[test]
fn hiding_and_showing_move_with_motion_on_and_replace_the_picture_with_motion_off() {
    let w = shop(BTreeMap::new(), Diagram::Containers);
    let worker = id(WORKER);
    w.store.hide_arch_element(&worker);
    let t = w.view().transition.expect("a transition with motion on");
    assert!(t.from.node_of(&worker).is_some() && t.to.node_of(&worker).is_none());
    assert!(t.to.node_of(&id(API)).is_some(), "the others stay");
    w.store.show_arch_element(&worker);
    let t = w.view().transition.expect("a part shown again arrives");
    assert!(t.from.node_of(&worker).is_none() && t.to.node_of(&worker).is_some());
    // Motion off: the new picture simply replaces the old one.
    w.store.set_arch_motion(false);
    w.ex.settle();
    w.store.hide_arch_element(&worker);
    let v = w.view();
    assert!(v.transition.is_none());
    assert!(v.layout.as_ref().unwrap().node_of(&worker).is_none());
    w.store.show_arch_element(&worker);
    let v = w.view();
    assert!(v.transition.is_none());
    assert!(v.layout.as_ref().unwrap().node_of(&worker).is_some());
}

#[test]
fn a_new_discovery_keeps_the_corrections() {
    let w = shop(BTreeMap::new(), Diagram::Containers);
    w.store.rename_arch_element(&id(API), "storefront");
    w.store.hide_arch_element(&id(WORKER));
    let calls = w.bridge.lock().architecture.discover_calls.len();
    w.store.refresh_architecture();
    w.ex.settle();
    assert!(w.bridge.lock().architecture.discover_calls.len() > calls);
    let v = w.view();
    assert_eq!(v.overrides.len(), 2);
    assert_eq!(w.container_name(API).as_deref(), Some("storefront"));
    assert_eq!(w.container_name(WORKER), None);
    assert_eq!(saved_state(&v), SavedState::Differs);
}

#[test]
fn a_hidden_part_leaves_every_layout_the_overview_and_the_export() {
    let w = shop(BTreeMap::new(), Diagram::Containers);
    let worker = id(WORKER);
    w.store.hide_arch_element(&worker);
    for d in Diagram::ALL.into_iter().filter(|d| is_canvas(*d)) {
        w.store.set_arch_diagram(d);
        w.ex.settle();
        let v = w.view();
        let layout = v.layout.expect("a layout");
        assert!(
            layout.nodes.iter().all(|n| n.id.as_ref() != Some(&worker)),
            "{d:?} draws no hidden part"
        );
    }
    let overview = arch_overview(&w.view(), DEMO_NOW).unwrap();
    assert!(
        overview
            .cards
            .iter()
            .flat_map(|c| &c.rows)
            .all(|r| r.id != worker)
    );
    w.store.open_arch_export();
    w.ex.settle();
    let exported = w
        .bridge
        .lock()
        .architecture
        .preview_models
        .last()
        .cloned()
        .expect("a preview");
    assert!(exported.containers.iter().all(|c| c.id != worker));
    assert!(
        exported
            .relations
            .iter()
            .all(|r| r.from != worker && r.to != worker)
    );
}

#[test]
fn a_baseline_is_compared_with_the_same_corrections() {
    let w = shop(BTreeMap::new(), Diagram::Containers);
    // The baseline is the demo model itself: nothing changed.
    w.store.update(|s| {
        let v = s.architecture.views.get_mut(SHOP).unwrap();
        v.baseline_model = Some(Arc::new(demo_model()));
        true
    });
    w.store.hide_arch_element(&id(WORKER));
    w.store.rename_arch_element(&id(API), "storefront");
    let v = w.view();
    let diff = v.diff.expect("a comparison");
    assert!(
        diff.changes
            .values()
            .all(|c| c.status == crate::architecture::Status::Unchanged),
        "a hidden or renamed part is not removed or changed: both sides carry the correction"
    );
    let merged = v.merged.unwrap();
    assert!(merged.containers.iter().all(|c| c.id != id(WORKER)));
}

#[test]
fn orphans_are_listed_and_forgetting_one_removes_it() {
    let mut saved = BTreeMap::new();
    saved.insert(
        id("ctr:svc/gone#gone"),
        Override {
            name: Some(Arc::from("legacy")),
            ..Override::default()
        },
    );
    let w = shop(saved, Diagram::Containers);
    let v = w.view();
    assert_eq!(v.orphans, [id("ctr:svc/gone#gone")]);
    assert_eq!(saved_state(&v), SavedState::Same);
    let model = v.model.clone().unwrap();
    w.store.reset_arch_override(&id("ctr:svc/gone#gone"));
    let v = w.view();
    assert!(v.orphans.is_empty() && v.overrides.is_empty());
    assert_eq!(v.announce, "Your changes to legacy were undone.");
    assert!(
        Arc::ptr_eq(v.model.as_ref().unwrap(), &model),
        "the same picture is not laid out again"
    );
    assert_eq!(saved_state(&v), SavedState::Differs);
}

#[test]
fn save_writes_the_corrections_beside_the_discovered_model() {
    let w = shop(BTreeMap::new(), Diagram::Containers);
    w.store.rename_arch_element(&id(API), "storefront");
    w.store.note_arch_element(&id(API), "checked by hand");
    w.store.hide_arch_element(&id(WORKER));
    w.store.save_architecture();
    w.ex.settle();
    let saves = w.bridge.lock().architecture.saves.clone();
    let doc = &saves.last().expect("a save").1;
    assert_eq!(doc.model, demo_model(), "the model as discovered");
    let api = doc.overrides.get(&id(API)).unwrap();
    assert_eq!(api.name.as_deref(), Some("storefront"));
    assert_eq!(api.note.as_deref(), Some("checked by hand"));
    assert!(doc.overrides.get(&id(WORKER)).unwrap().hidden);
    assert_eq!(saved_state(&w.view()), SavedState::Same);
}
