//! Curation on GPUI's headless test platform (ui-spec.md section 11): the Details header's
//! `MoreHoriz` menu and what its entries do, the rename field (Enter applies, Escape cancels),
//! the note field, and the outline's sections "Hidden" (with **Show again**) and "No longer
//! found" (with **Forget**).
//!
//! The test platform has no text system and records no accessibility tree, so elements are
//! found by their debug selectors and the store's state is checked; the texts come from
//! `gitaverse_ui_model::architecture`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_architecture::ArchitectureView;
use gitaverse_ui_model::architecture::{
    ArchDocument, ArchMenu, ArchStatus, ArchView, Diagram, ElementId, Override, SavedFile,
    demo_model,
};
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::test_support::{FakeBridge, fake_discovery};
use gitaverse_ui_model::{AppStore, GitBridge, StoreDeps, ThemeKind};
use gitaverse_ui_theme::StoreHandle;
use gpui::{
    AppContext as _, Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, px, size,
};

const SHOP: &str = "/home/ana/code/shop";
const API: &str = "ctr:services/api#api";
const WORKER: &str = "ctr:services/worker#worker";

struct Win<'a> {
    store: Arc<AppStore>,
    view: Entity<ArchitectureView>,
    window: &'a mut VisualTestContext,
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

fn id(text: &str) -> ElementId {
    ElementId::parse(text).unwrap()
}

/// A window with the Architecture view over a store on the test's executor, with a
/// `FakeClock` at the demo's time.
fn open(cx: &mut TestAppContext, bridge: Option<Arc<FakeBridge>>) -> Win<'_> {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = cx.executor();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: bridge.map(|b| b as Arc<dyn GitBridge>),
        spawn: Arc::new(move |f| ex.spawn(f).detach()),
    });
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (view, window) =
        cx.add_window_view(move |window, cx| ArchitectureView::new(handle, window, cx));
    window.simulate_resize(size(px(1440.0), px(900.0)));
    window.update(|window, _| window.activate_window());
    window.run_until_parked();
    Win {
        store,
        view,
        window,
    }
}

/// The demo repository's Architecture on Containers (the demo model, no bridge).
fn demo(cx: &mut TestAppContext) -> Win<'_> {
    let mut w = open(cx, None);
    w.store.open_demo();
    w.store.show_architecture();
    // Architecture opens with its outline closed (the owner's decision D3); these tests use it.
    w.store.toggle_arch_outline();
    w.settle();
    w.store.set_arch_diagram(Diagram::Containers);
    w.settle();
    assert_eq!(w.v().status, ArchStatus::Ready);
    w
}

impl Win<'_> {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.window.run_until_parked();
        }
    }

    fn v(&self) -> ArchView {
        self.store
            .state()
            .active_architecture()
            .cloned()
            .expect("a view")
    }

    fn bounds(&mut self, selector: &str) -> Bounds<Pixels> {
        self.window
            .debug_bounds(leak(selector))
            .unwrap_or_else(|| panic!("no element {selector}"))
    }

    fn has(&mut self, selector: &str) -> bool {
        self.window.debug_bounds(leak(selector)).is_some()
    }

    fn click(&mut self, selector: &str) {
        let b = self.bounds(selector);
        self.window.simulate_click(b.center(), Modifiers::none());
        self.settle();
    }

    fn keys(&mut self, keystrokes: &str) {
        self.window.simulate_keystrokes(keystrokes);
        self.settle();
    }

    fn select(&mut self, target: &ElementId) {
        self.store.select_arch_element(Some(target.clone()));
        self.settle();
    }

    fn name_of(&self, target: &str) -> Option<String> {
        self.v()
            .model
            .unwrap()
            .containers
            .iter()
            .find(|c| c.id.as_str() == target)
            .map(|c| c.name.to_string())
    }

    fn drawn(&self, target: &ElementId) -> bool {
        self.v().layout.expect("a layout").node_of(target).is_some()
    }

    fn editing(&mut self) -> bool {
        let view = self.view.clone();
        self.window
            .update(|_, cx| view.read(cx).details().read(cx).editing())
    }
}

#[gpui::test]
fn the_menu_items_call_the_store(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let api = id(API);
    w.select(&api);
    assert!(w.has("icon-button-arch-part-more"));
    w.click("icon-button-arch-part-more");
    assert_eq!(w.v().menu, Some(ArchMenu::Part));
    assert!(w.has("arch-part-menu"));
    for entry in ["rename", "note", "hide"] {
        assert!(w.has(&format!("menu-item-arch-part-{entry}")), "{entry}");
    }
    assert!(
        !w.has("menu-item-arch-part-undo"),
        "only a part with a correction can undo"
    );
    // Hide: the part leaves the diagram and the selection; the menu closes.
    w.click("menu-item-arch-part-hide");
    let v = w.v();
    assert!(v.overrides.get(&api).is_some_and(|o| o.hidden));
    assert_eq!(v.menu, None);
    assert_eq!(v.selection, None);
    assert!(!w.drawn(&api));
    // A note on the worker, through the field under the header.
    let worker = id(WORKER);
    w.select(&worker);
    w.click("icon-button-arch-part-more");
    w.click("menu-item-arch-part-note");
    assert_eq!(w.v().menu, None);
    assert!(w.has("arch-note-field"));
    w.window.simulate_input("checked by hand");
    w.keys("enter");
    assert_eq!(
        w.v().overrides.get(&worker).and_then(|o| o.note.as_deref()),
        Some("checked by hand")
    );
    assert!(!w.has("arch-note-field"));
    // Now it can be undone.
    w.click("icon-button-arch-part-more");
    assert!(w.has("menu-item-arch-part-undo"));
    w.click("menu-item-arch-part-undo");
    assert!(!w.v().overrides.contains_key(&worker));
    assert_eq!(
        w.v().announce,
        format!(
            "Your changes to {} were undone.",
            w.name_of(WORKER).unwrap()
        )
    );
}

#[gpui::test]
fn the_rename_field_applies_on_enter_and_cancels_on_escape(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let api = id(API);
    let old = w.name_of(API).unwrap();
    w.select(&api);
    assert!(w.has(&format!("arch-details-name:{old}")));
    w.click("icon-button-arch-part-more");
    w.click("menu-item-arch-part-rename");
    assert!(w.editing());
    assert!(w.has("arch-rename-field"), "a field in place of the title");
    assert!(!w.has(&format!("arch-details-name:{old}")));
    w.keys("secondary-a");
    w.window.simulate_input("storefront");
    w.keys("enter");
    assert!(!w.editing());
    assert_eq!(w.name_of(API).as_deref(), Some("storefront"));
    assert!(w.has("arch-details-name:storefront"));
    assert!(
        w.v()
            .layout
            .unwrap()
            .nodes
            .iter()
            .any(|n| n.title == "storefront")
    );
    // Escape cancels: nothing changes.
    w.click("icon-button-arch-part-more");
    w.click("menu-item-arch-part-rename");
    assert!(w.has("arch-rename-field"));
    w.window.simulate_input("-typo");
    w.keys("escape");
    assert!(!w.editing());
    assert!(!w.has("arch-rename-field"));
    assert_eq!(w.name_of(API).as_deref(), Some("storefront"));
    assert!(w.has("arch-details-name:storefront"));
    assert_eq!(w.v().selection, Some(api), "Escape leaves the selection");
}

#[gpui::test]
fn the_hidden_section_shows_and_show_again_works(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let worker = id(WORKER);
    w.store.hide_arch_element(&worker);
    w.settle();
    assert!(!w.drawn(&worker));
    // Only the rows that name the worker, so that the last sections are on screen.
    w.store.set_arch_filter("worker");
    w.settle();
    assert!(w.has("arch-outline-section-Hidden"));
    let row = format!("arch-outline-hidden:{WORKER}");
    assert!(!w.has(&row), "Hidden is collapsed until opened");
    w.click("arch-outline-section-Hidden");
    assert!(w.has(&row));
    w.click(&format!("button-arch-outline-show-{WORKER}"));
    let v = w.v();
    assert!(v.overrides.is_empty());
    assert!(w.drawn(&worker), "shown again");
    assert!(!w.has("arch-outline-section-Hidden"));
}

#[gpui::test]
fn a_correction_no_longer_found_is_listed_and_forgotten(cx: &mut TestAppContext) {
    let gone = id("ctr:svc/legacy#legacy");
    let mut saved = BTreeMap::new();
    saved.insert(
        gone.clone(),
        Override {
            name: Some(Arc::from("legacy")),
            ..Override::default()
        },
    );
    let mut doc = ArchDocument::new(demo_model());
    doc.overrides = saved;
    let mut d = fake_discovery();
    d.saved = SavedFile::Present;
    d.saved_document = Some(Arc::new(doc));
    let bridge = FakeBridge::new();
    bridge
        .lock()
        .architecture
        .discoveries
        .insert(SHOP.to_owned(), Ok(d));
    let ex = cx.executor();
    let mut w = open(cx, Some(bridge));
    ex.spawn(w.store.open_repository(SHOP)).detach();
    w.settle();
    w.store.show_architecture();
    w.store.toggle_arch_outline();
    w.settle();
    assert_eq!(w.v().orphans, std::slice::from_ref(&gone));
    w.store.set_arch_filter("legacy");
    w.settle();
    assert!(w.has("arch-outline-section-No longer found"));
    assert!(w.has(&format!("arch-outline-gone:{gone}")));
    w.click(&format!("button-arch-outline-forget-{gone}"));
    let v = w.v();
    assert!(v.orphans.is_empty() && v.overrides.is_empty());
    assert!(!w.has("arch-outline-section-No longer found"));
}
