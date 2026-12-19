//! Architecture in the store (Rust addition, F-197, F-198): showing it, discovery with its
//! progress and cancellation per tab, the refresh rule, the selection, the layout as state, zoom
//! and menus, the excerpts, Save, Export, closing a tab, and the demo without a bridge.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::architecture::{
    ArchDocument, ArchMenu, ArchPhase, ArchStatus, ArchView, ContainerKind, DEMO_EXCERPT_TEXT,
    DEMO_EXPORT_TEXT, DEMO_SAVE_TEXT, Diagram, ElementId, ExcerptState, ExportChoice, ExportDialog,
    NEEDS_A_FOLDER, Override, SAVE_REFUSED_TEXT, SavedFile, SavedState, demo_model, saved_state,
};
use crate::bridge::{ChangedAreas, GitBridge};
use crate::demo::DEMO_NOW;
use crate::keyboard::{KeyInput, handle_key};
use crate::state::{AppState, Modal, Selection, TabKind};
use crate::store::{ARCH_REFRESH_MS, AppStore, StoreDeps, ViewHooks};
use crate::test_support::{FakeBridge, ManualExecutor, bridge_error, fake_discovery};

const SHOP: &str = "/home/ana/code/shop";
const BLOG: &str = "/home/ana/code/blog";

struct World {
    clock: FakeClock,
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

fn world() -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    ex.run(store.start());
    ex.settle();
    World {
        clock,
        ex,
        store,
        bridge,
    }
}

/// [`world`] with [`SHOP`] open.
fn shop() -> World {
    let w = world();
    w.ex.run(w.store.open_repository(SHOP));
    w.ex.settle();
    assert_eq!(w.st().active_tab().unwrap().path.as_deref(), Some(SHOP));
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn view(&self) -> ArchView {
        self.st().active_architecture().cloned().expect("a view")
    }

    fn calls(&self) -> usize {
        self.bridge.lock().architecture.discover_calls.len()
    }

    fn shown(&self) -> ArchView {
        self.store.show_architecture();
        self.ex.settle();
        self.view()
    }

    fn last_toast(&self) -> String {
        self.st()
            .toasts
            .last()
            .map(|t| t.msg.clone())
            .unwrap_or_default()
    }
}

fn id(text: &str) -> ElementId {
    ElementId::parse(text).unwrap()
}

#[test]
fn showing_starts_one_discovery_and_progress_updates_the_phase() {
    let w = shop();
    w.bridge.lock().architecture.hold_discoveries = true;
    w.store.show_architecture();
    assert!(w.st().architecture_shown());
    assert_eq!(
        w.bridge.lock().architecture.discover_calls,
        [(SHOP.to_owned(), Some("r1".to_owned()))]
    );
    assert_eq!(
        w.view().status,
        ArchStatus::Loading {
            phase: ArchPhase::Listing,
            files: 0
        }
    );
    w.bridge
        .emit_architecture_progress(SHOP, ArchPhase::Reading, 212);
    let v = w.view();
    assert_eq!(
        v.status,
        ArchStatus::Loading {
            phase: ArchPhase::Reading,
            files: 212
        }
    );
    assert_eq!(v.announce, "Reading 212 files…");
    // Another folder's progress is not this view's.
    w.bridge
        .emit_architecture_progress(BLOG, ArchPhase::Assembling, 1);
    assert_eq!(w.view().status, v.status);
    // Showing again while it reads starts nothing.
    w.store.hide_architecture();
    w.store.show_architecture();
    assert_eq!(w.calls(), 1);
    w.bridge.release_discovery(0);
    w.ex.settle();
    let v = w.view();
    assert_eq!(v.status, ArchStatus::Ready);
    assert_eq!(v.raw.as_deref(), Some(&demo_model()));
    assert_eq!(v.model.as_deref(), Some(&demo_model()));
    assert_eq!(
        v.announce,
        "Architecture ready: 3 services, 3 data stores, 3 external systems"
    );
    assert_eq!(v.saved_file, SavedFile::Missing);
    // The Overview has no canvas: nothing is laid out.
    assert_eq!(v.layout, None);
    assert_eq!(w.store.arch_layouts_built(), 0);
    // Shown again later, a model that did not go stale is not read again.
    w.store.hide_architecture();
    w.store.show_architecture();
    assert_eq!(w.calls(), 1);
}

#[test]
fn a_tab_without_a_folder_has_no_architecture() {
    let w = world();
    w.store.show_architecture();
    assert_eq!(w.last_toast(), NEEDS_A_FOLDER);
    assert!(w.st().architecture.views.is_empty());
}

#[test]
fn a_discovery_on_a_second_tab_does_not_cancel_the_first() {
    let w = shop();
    w.bridge.lock().architecture.hold_discoveries = true;
    w.store.show_architecture();
    let mut blog = crate::test_support::snapshot();
    "r2".clone_into(&mut blog.repo_id);
    BLOG.clone_into(&mut blog.path);
    "blog".clone_into(&mut blog.name);
    w.bridge
        .lock()
        .open_by_path
        .insert(BLOG.to_owned(), Ok(blog));
    w.ex.run(w.store.open_repository(BLOG));
    w.ex.settle();
    assert_eq!(w.st().active_tab().unwrap().path.as_deref(), Some(BLOG));
    w.store.show_architecture();
    let calls = w.bridge.lock().architecture.discover_calls.clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].0, BLOG);
    let tokens = w.bridge.lock().tokens_of("architecture_discover");
    assert!(tokens.iter().all(|t| !t.is_cancelled()));
    w.bridge.release_discovery(0);
    w.bridge.release_discovery(1);
    w.ex.settle();
    for key in [SHOP, BLOG] {
        assert_eq!(w.st().architecture.views[key].status, ArchStatus::Ready);
    }
    // A refresh of one tab cancels its own discovery only.
    w.store.refresh_architecture();
    w.store.refresh_architecture();
    let tokens = w.bridge.lock().tokens_of("architecture_discover");
    assert_eq!(tokens.len(), 4);
    assert!(tokens[2].is_cancelled());
    assert!(!tokens[3].is_cancelled());
}

#[test]
fn a_failure_shows_why_and_try_again_reads_again() {
    let w = shop();
    w.bridge.lock().architecture.discoveries.insert(
        SHOP.to_owned(),
        Err(bridge_error("PermissionDenied", "permission denied")),
    );
    let v = w.shown();
    assert_eq!(v.status, ArchStatus::Failed("permission denied".to_owned()));
    assert_eq!(v.announce, "Could not read this folder: permission denied");
    assert!(v.announce_error);
    w.bridge
        .lock()
        .architecture
        .discoveries
        .insert(SHOP.to_owned(), Ok(fake_discovery()));
    w.store.refresh_architecture();
    w.ex.settle();
    assert_eq!(w.view().status, ArchStatus::Ready);
    assert!(!w.view().announce_error);
}

#[test]
fn stop_cancels_the_discovery_and_drops_its_answer() {
    let w = shop();
    w.bridge.lock().architecture.hold_discoveries = true;
    w.store.show_architecture();
    w.store.stop_architecture();
    assert_eq!(w.view().status, ArchStatus::Idle);
    assert!(w.bridge.lock().tokens_of("architecture_discover")[0].is_cancelled());
    w.bridge.release_discovery(0);
    w.ex.settle();
    let v = w.view();
    assert_eq!(v.status, ArchStatus::Idle);
    assert!(v.model.is_none());
    // Shown again, it reads again (the first-time card's button does the same).
    w.store.hide_architecture();
    w.store.show_architecture();
    assert_eq!(w.calls(), 2);
}

#[test]
fn an_equal_model_keeps_the_arcs_and_lays_out_nothing() {
    let w = shop();
    w.shown();
    w.store.set_arch_diagram(Diagram::Containers);
    assert_eq!(w.store.arch_layouts_built(), 1);
    let before = w.view();
    w.store.refresh_architecture();
    w.ex.settle();
    let after = w.view();
    assert!(Arc::ptr_eq(
        before.raw.as_ref().unwrap(),
        after.raw.as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(
        before.model.as_ref().unwrap(),
        after.model.as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(
        before.layout.as_ref().unwrap(),
        after.layout.as_ref().unwrap()
    ));
    assert_eq!(w.store.arch_layouts_built(), 1);
    // A different model is shown and laid out again.
    let mut bigger = demo_model();
    bigger.containers.push(crate::architecture::tests::ctr(
        "billing",
        ContainerKind::Api,
    ));
    gitaverse_arch_model::canonicalize(&mut bigger);
    let mut d = fake_discovery();
    d.model = Arc::new(bigger.clone());
    w.bridge
        .lock()
        .architecture
        .discoveries
        .insert(SHOP.to_owned(), Ok(d));
    w.store.refresh_architecture();
    w.ex.settle();
    assert_eq!(w.view().model.as_deref(), Some(&bigger));
    assert_eq!(w.store.arch_layouts_built(), 2);
    assert!(
        w.view()
            .layout
            .unwrap()
            .node_by_key("ctr:svc/billing#billing")
            .is_some()
    );
}

#[test]
fn a_change_marks_the_model_stale_and_refreshes_at_most_every_two_seconds() {
    let w = shop();
    w.shown();
    w.store.set_window_active(true);
    w.ex.settle();
    assert_eq!(w.calls(), 1);
    // Refs alone do not change the files.
    w.bridge.emit_changed_in("r1", ChangedAreas::REFS, None);
    assert!(!w.view().stale);
    w.bridge.emit_changed_in("r1", ChangedAreas::WORKTREE, None);
    assert!(w.view().stale);
    // The last read started at this very moment: the refresh waits for its turn.
    assert_eq!(w.calls(), 1);
    w.clock.advance_ms(ARCH_REFRESH_MS - 1);
    w.ex.settle();
    assert_eq!(w.calls(), 1);
    w.clock.advance_ms(1);
    w.ex.settle();
    assert_eq!(w.calls(), 2);
    assert!(!w.view().stale);
    // Two seconds later, a change reads at once.
    w.clock.advance_ms(ARCH_REFRESH_MS);
    w.bridge.emit_changed_in("r1", ChangedAreas::INDEX, None);
    w.ex.settle();
    assert_eq!(w.calls(), 3);
    // Hidden, the model only goes stale; showing it again reads it.
    w.store.hide_architecture();
    w.clock.advance_ms(ARCH_REFRESH_MS);
    w.bridge.emit_changed_in("r1", ChangedAreas::HEAD, None);
    w.ex.settle();
    assert!(w.view().stale);
    assert_eq!(w.calls(), 3);
    w.store.show_architecture();
    w.ex.settle();
    assert_eq!(w.calls(), 4);
    // With the window in the background nothing is read; coming to the front reads.
    w.store.set_window_active(false);
    w.clock.advance_ms(ARCH_REFRESH_MS);
    w.bridge.emit_changed_in("r1", ChangedAreas::WORKTREE, None);
    w.ex.settle();
    assert_eq!(w.calls(), 4);
    w.store.set_window_active(true);
    w.ex.settle();
    assert_eq!(w.calls(), 5);
}

#[test]
fn only_refresh_asks_the_core_to_read_every_file_again() {
    let w = shop();
    let fresh = |w: &World| w.bridge.lock().architecture.discover_fresh.clone();
    // Showing the view lets the core answer the model it kept for an unchanged folder.
    w.shown();
    w.store.set_window_active(true);
    w.ex.settle();
    assert_eq!(fresh(&w), [false]);
    // Refresh (and Try again, and Read the architecture) reads every file again.
    w.store.refresh_architecture();
    w.ex.settle();
    assert_eq!(fresh(&w), [false, true]);
    // The automatic refresh after a change does not.
    w.clock.advance_ms(ARCH_REFRESH_MS);
    w.bridge.emit_changed_in("r1", ChangedAreas::WORKTREE, None);
    w.ex.settle();
    assert_eq!(fresh(&w), [false, true, false]);
    // Nor does showing a stale view again.
    w.store.hide_architecture();
    w.clock.advance_ms(ARCH_REFRESH_MS);
    w.bridge.emit_changed_in("r1", ChangedAreas::WORKTREE, None);
    w.ex.settle();
    w.store.show_architecture();
    w.ex.settle();
    assert_eq!(fresh(&w), [false, true, false, false]);
}

#[test]
fn selecting_and_opening_an_element() {
    let w = shop();
    w.shown();
    w.store
        .select_arch_element(Some(id("ctr:services/api#api")));
    assert_eq!(w.view().selection, Some(id("ctr:services/api#api")));
    assert_eq!(w.view().diagram, Diagram::Overview);
    w.store
        .open_arch_element(id("ent:services/api/prisma#order"));
    let v = w.view();
    assert_eq!(v.selection, Some(id("ent:services/api/prisma#order")));
    assert_eq!(v.diagram, Diagram::Data);
    assert_eq!(v.layout.as_ref().unwrap().diagram, Diagram::Data);
    w.store.select_arch_element(None);
    assert_eq!(w.view().selection, None);
}

#[test]
fn the_layout_is_computed_once_per_model_diagram_and_option() {
    let w = shop();
    w.shown();
    let built = || w.store.arch_layouts_built();
    w.store.set_arch_diagram(Diagram::Containers);
    assert_eq!(built(), 1);
    let layout = w.view().layout.unwrap();
    // Never for the same diagram, a selection, the filter, the zoom or a menu.
    w.store.set_arch_diagram(Diagram::Containers);
    w.store
        .select_arch_element(Some(id("ctr:services/api#api")));
    w.store.set_arch_filter("redis");
    w.store.set_arch_zoom(1.5);
    w.store.toggle_arch_section("Services");
    w.store.open_arch_menu(ArchMenu::More);
    w.store.close_arch_menu();
    w.store.dismiss_arch_cuts();
    assert_eq!(built(), 1);
    assert!(Arc::ptr_eq(&layout, w.view().layout.as_ref().unwrap()));
    // A new diagram or option is laid out again.
    w.store.set_arch_diagram(Diagram::Data);
    assert_eq!(built(), 2);
    w.store.set_arch_diagram(Diagram::Containers);
    assert_eq!(built(), 3);
    w.store.set_arch_environment(Some(id("env:staging")));
    assert_eq!(built(), 4);
    assert!(w.view().layout.unwrap().nodes.iter().any(|n| n.dimmed));
    w.store.set_arch_diagram(Diagram::Components);
    assert_eq!(built(), 5);
    w.store.set_arch_show_dev(true);
    assert_eq!(built(), 6);
    w.store
        .set_arch_focus_container(Some(id("ctr:services/api#api")));
    assert_eq!(built(), 7);
    w.store.toggle_arch_group("group:Apps");
    assert_eq!(built(), 8);
    assert!(w.view().expanded_groups.contains("group:Apps"));
    // The Overview has none.
    w.store.set_arch_diagram(Diagram::Overview);
    assert_eq!(w.view().layout, None);
    assert_eq!(built(), 8);
}

#[test]
fn the_zoom_is_clamped_and_steps_by_a_tenth() {
    let w = shop();
    w.shown();
    let zoom = || w.view().zoom;
    w.store.set_arch_zoom(5.0);
    assert!((zoom() - 2.0).abs() < 1e-9);
    w.store.set_arch_zoom(0.1);
    assert!((zoom() - 0.25).abs() < 1e-9);
    w.store.set_arch_zoom(f64::NAN);
    assert!((zoom() - 0.25).abs() < 1e-9);
    w.store.reset_arch_zoom();
    w.store.arch_zoom_in();
    assert!((zoom() - 1.1).abs() < 1e-9);
    w.store.arch_zoom_out();
    w.store.arch_zoom_out();
    assert!((zoom() - 0.9).abs() < 1e-9);
    for _ in 0..30 {
        w.store.arch_zoom_in();
    }
    assert!((zoom() - 2.0).abs() < 1e-9);
}

#[test]
fn the_zoom_the_user_chose_is_kept_per_diagram_and_fit_lets_it_go() {
    let w = shop();
    w.shown();
    w.store.set_arch_diagram(Diagram::Containers);
    let built = w.store.arch_layouts_built();
    let entry = |d: Diagram| w.view().user_zoom.get(&d).copied();
    assert_eq!(entry(Diagram::Containers), None, "nothing chosen yet");
    // Each of the four zoom actions records the zoom for the shown diagram.
    w.store.set_arch_zoom(0.7);
    assert_eq!(entry(Diagram::Containers), Some(0.7));
    w.store.arch_zoom_in();
    assert!((entry(Diagram::Containers).unwrap() - 0.8).abs() < 1e-9);
    w.store.arch_zoom_out();
    w.store.arch_zoom_out();
    assert!((entry(Diagram::Containers).unwrap() - 0.6).abs() < 1e-9);
    w.store.reset_arch_zoom();
    assert_eq!(entry(Diagram::Containers), Some(1.0));
    w.store.set_arch_zoom(0.6);
    // Another diagram without an entry keeps the zoom (the view fits it) and records nothing.
    w.store.set_arch_diagram(Diagram::Data);
    assert_eq!(entry(Diagram::Data), None);
    w.store.fit_arch_zoom(0.9);
    assert!((w.view().zoom - 0.9).abs() < 1e-9);
    assert_eq!(
        entry(Diagram::Data),
        None,
        "a fit is not a zoom the user chose"
    );
    // Coming back to Containers restores the zoom chosen there.
    w.store.set_arch_diagram(Diagram::Containers);
    assert!((w.view().zoom - 0.6).abs() < 1e-9);
    // Opening an element of a diagram with an entry restores it too.
    w.store.set_arch_diagram(Diagram::Data);
    w.store.open_arch_element(id("ctr:services/api#api"));
    assert_eq!(w.view().diagram, Diagram::Containers);
    assert!((w.view().zoom - 0.6).abs() < 1e-9);
    // Fit clears the entry, clamped as set_arch_zoom clamps.
    w.store.fit_arch_zoom(0.1);
    assert!((w.view().zoom - 0.25).abs() < 1e-9);
    assert_eq!(entry(Diagram::Containers), None);
    w.store.fit_arch_zoom(f64::NAN);
    assert!((w.view().zoom - 0.25).abs() < 1e-9);
    // None of it laid anything out beyond the changes of diagram.
    assert_eq!(w.store.arch_layouts_built(), built + 4);
    let before = w.store.arch_layouts_built();
    w.store.set_arch_zoom(1.2);
    w.store.fit_arch_zoom(0.8);
    w.store.arch_zoom_in();
    assert_eq!(
        w.store.arch_layouts_built(),
        before,
        "a zoom lays nothing out"
    );
}

#[test]
fn a_menu_closes_first_with_escape() {
    let w = shop();
    w.shown();
    w.store.open_arch_menu(ArchMenu::More);
    assert_eq!(w.view().menu, Some(ArchMenu::More));
    assert!(w.store.close_all_overlays());
    assert_eq!(w.view().menu, None);
    assert!(!w.store.close_all_overlays());
    w.store.open_arch_menu(ArchMenu::Of);
    w.store.close_menus();
    assert_eq!(w.view().menu, None);
    w.store.open_arch_menu(ArchMenu::Of);
    handle_key(&w.store, &KeyInput::new("Escape"));
    assert_eq!(w.view().menu, None);
    assert!(w.st().architecture_shown());
}

#[test]
fn excerpts_are_read_once_and_dropped_with_the_selection() {
    let w = shop();
    w.shown();
    let copied = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&copied);
    let _hooks = w.store.register_view(ViewHooks {
        copy_text: Some(Arc::new(move |t: &str| {
            *sink.lock().unwrap() = t.to_owned();
        })),
        ..ViewHooks::default()
    });
    w.store
        .select_arch_element(Some(id("ctr:services/worker#worker")));
    // The selection itself asked for the first row's lines.
    w.ex.settle();
    assert_eq!(
        w.bridge.lock().architecture.excerpts,
        [(SHOP.to_owned(), "docker-compose.yml".to_owned(), 13, 6)]
    );
    assert!(matches!(
        w.view().excerpts.get(&0),
        Some(ExcerptState::Ready(_))
    ));
    w.store.load_arch_excerpt(0);
    w.store.load_arch_excerpt(99);
    w.ex.settle();
    assert_eq!(w.bridge.lock().architecture.excerpts.len(), 1);
    w.store.copy_arch_evidence(2);
    assert_eq!(*copied.lock().unwrap(), "services/worker/package.json:11");
    w.store
        .select_arch_element(Some(id("ctr:services/api#api")));
    assert!(!w.view().excerpts.contains_key(&1));
    // A failure says why.
    w.bridge.lock().architecture.excerpt_result =
        Err(bridge_error("NotFound", "This file is no longer there."));
    w.store.load_arch_excerpt(1);
    w.ex.settle();
    assert_eq!(
        w.view().excerpts.get(&1),
        Some(&ExcerptState::Failed(
            "This file is no longer there.".to_owned()
        ))
    );
}

#[test]
fn selecting_a_part_reads_its_first_evidence_row_once() {
    let w = shop();
    w.shown();
    let worker = id("ctr:services/worker#worker");
    w.store.select_arch_element(Some(worker.clone()));
    w.ex.settle();
    assert_eq!(w.bridge.lock().architecture.excerpts.len(), 1);
    assert!(matches!(
        w.view().excerpts.get(&0),
        Some(ExcerptState::Ready(_))
    ));
    // The same element again asks for nothing.
    w.store.select_arch_element(Some(worker.clone()));
    w.store.open_arch_element(worker);
    w.ex.settle();
    assert_eq!(w.bridge.lock().architecture.excerpts.len(), 1);
    // Another part: one more read; clearing the selection asks for nothing.
    w.store
        .select_arch_element(Some(id("ctr:services/api#api")));
    w.ex.settle();
    assert_eq!(w.bridge.lock().architecture.excerpts.len(), 2);
    w.store.select_arch_element(None);
    w.ex.settle();
    assert_eq!(w.bridge.lock().architecture.excerpts.len(), 2);
}

#[test]
fn opening_a_part_reads_its_first_evidence_row() {
    let w = shop();
    w.shown();
    w.store.open_arch_element(id("ctr:services/worker#worker"));
    w.ex.settle();
    assert_eq!(w.bridge.lock().architecture.excerpts.len(), 1);
}

#[test]
fn a_selection_without_evidence_asks_for_nothing() {
    let w = shop();
    w.shown();
    w.store
        .select_arch_element(Some(id("ctr:services/ghost#ghost")));
    w.ex.settle();
    assert!(w.bridge.lock().architecture.excerpts.is_empty());
    assert!(w.view().excerpts.is_empty());
}

#[test]
fn selecting_another_part_cancels_the_first_read() {
    let w = shop();
    w.shown();
    w.store
        .select_arch_element(Some(id("ctr:services/worker#worker")));
    // The first read is still pending when the selection moves on.
    w.store
        .select_arch_element(Some(id("ctr:services/api#api")));
    w.ex.settle();
    let view = w.view();
    assert_eq!(
        view.selection,
        Some(id("ctr:services/api#api")),
        "the selection moved"
    );
    assert!(matches!(
        view.excerpts.get(&0),
        Some(ExcerptState::Ready(_))
    ));
    assert_eq!(view.excerpts.len(), 1);
}

#[test]
fn a_path_the_demo_has_no_text_for_gets_the_sentence() {
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(FakeClock::starting_at(
            Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
            Duration::ZERO,
        )),
        bridge: None,
        spawn: ex.spawner(),
    });
    store.show_architecture();
    let made_up = id("ctr:services/ghost#ghost");
    let mut model = demo_model();
    let mut ghost = model.containers[0].clone();
    ghost.id = made_up.clone();
    ghost.evidence[0].path = "services/ghost/Cargo.toml".into();
    model.containers.push(ghost);
    let key = store.state().architecture_key().unwrap();
    store.edit_arch(&key, |v| {
        v.model = Some(Arc::new(model));
        true
    });
    store.select_arch_element(Some(made_up));
    store.load_arch_excerpt(0);
    assert_eq!(
        store
            .state()
            .active_architecture()
            .unwrap()
            .excerpts
            .get(&0),
        Some(&ExcerptState::Failed(DEMO_EXCERPT_TEXT.to_owned()))
    );
}

#[test]
fn save_writes_the_model_as_discovered_and_then_shows_saved() {
    let w = shop();
    w.shown();
    assert_eq!(saved_state(&w.view()), SavedState::Missing);
    // A correction is shown but never saved into the model.
    w.store.update(|s| {
        let v = s.architecture.views.get_mut(SHOP).unwrap();
        let mut o = (*v.overrides).clone();
        o.insert(
            id("ext:sendgrid"),
            Override {
                hidden: true,
                ..Override::default()
            },
        );
        v.overrides = Arc::new(o);
        true
    });
    w.store.save_architecture();
    w.ex.settle();
    let saves = w.bridge.lock().architecture.saves.clone();
    assert_eq!(saves.len(), 1);
    assert_eq!(saves[0].0, SHOP);
    assert_eq!(saves[0].1.model, demo_model());
    assert_eq!(saves[0].1.overrides.len(), 1);
    let v = w.view();
    assert_eq!(v.saved_file, SavedFile::Present);
    assert_eq!(saved_state(&v), SavedState::Same);
    assert_eq!(v.announce, "Saved to .gitaverse/architecture.json");
    // A file from a newer Gitaverse is never overwritten.
    w.store.update(|s| {
        s.architecture.views.get_mut(SHOP).unwrap().saved_file = SavedFile::Newer;
        true
    });
    w.store.save_architecture();
    w.ex.settle();
    assert_eq!(w.bridge.lock().architecture.saves.len(), 1);
    assert_eq!(w.last_toast(), SAVE_REFUSED_TEXT);
}

#[test]
fn the_first_answer_takes_the_saved_corrections_and_choices() {
    let w = shop();
    let mut doc = ArchDocument::new(demo_model());
    doc.overrides.insert(
        id("ctr:services/api#api"),
        Override {
            name: Some(Arc::from("storefront")),
            ..Override::default()
        },
    );
    doc.overrides
        .insert(id("ctr:svc/gone#gone"), Override::default());
    doc.export.target = Some(Arc::from("README.md"));
    let mut d = fake_discovery();
    d.saved = SavedFile::Present;
    d.saved_document = Some(Arc::new(doc));
    w.bridge
        .lock()
        .architecture
        .discoveries
        .insert(SHOP.to_owned(), Ok(d));
    let v = w.shown();
    assert_eq!(v.overrides.len(), 2);
    assert_eq!(v.export_prefs.target.as_deref(), Some("README.md"));
    assert!(
        v.model
            .as_ref()
            .unwrap()
            .containers
            .iter()
            .any(|c| c.name.as_ref() == "storefront")
    );
    assert_eq!(v.orphans, [id("ctr:svc/gone#gone")]);
    assert_eq!(saved_state(&v), SavedState::Same);
}

#[test]
fn the_export_previews_writes_and_remembers_the_choice() {
    let w = shop();
    w.shown();
    w.store.open_arch_export();
    assert_eq!(w.st().modal, Some(Modal::ArchExport));
    w.ex.settle();
    let (request, dialog) = w.view().export.unwrap();
    assert_eq!(request.choice, None);
    assert!(matches!(dialog, ExportDialog::Ready(_)));
    // A change of target previews again, cancelling the earlier preview.
    w.bridge.lock().architecture.hold_previews = true;
    let mut readme = request.clone();
    readme.choice = Some(ExportChoice::Readme);
    w.store.set_arch_export(readme.clone());
    assert_eq!(
        w.view().export,
        Some((readme.clone(), ExportDialog::Preparing))
    );
    let mut docs = request.clone();
    docs.choice = Some(ExportChoice::Docs);
    w.store.set_arch_export(docs.clone());
    let tokens = w.bridge.lock().tokens_of("architecture_export_preview");
    assert_eq!(tokens.len(), 3);
    assert!(tokens[1].is_cancelled() && !tokens[2].is_cancelled());
    w.bridge.release_preview(0);
    w.bridge.release_preview(1);
    w.ex.settle();
    assert!(matches!(
        w.view().export,
        Some((r, ExportDialog::Ready(_))) if r == docs
    ));
    w.store.confirm_arch_export();
    w.ex.settle();
    let writes = w.bridge.lock().architecture.writes.clone();
    assert_eq!(writes, [(SHOP.to_owned(), docs)]);
    let s = w.st();
    assert_eq!(s.modal, None);
    let v = w.view();
    assert_eq!(v.export, None);
    assert_eq!(
        v.export_prefs.target.as_deref(),
        Some("docs/architecture.md")
    );
    assert_eq!(v.announce, "Exported docs/architecture.md and README.md");
    let toast = s.toasts.last().unwrap().clone();
    assert_eq!(toast.msg, "Exported docs/architecture.md and README.md");
    assert_eq!(toast.actions[0].label, "Show changes");
    // The next Save keeps the choice.
    w.store.save_architecture();
    w.ex.settle();
    assert_eq!(
        w.bridge.lock().architecture.saves[0]
            .1
            .export
            .target
            .as_deref(),
        Some("docs/architecture.md")
    );
    // "Show changes" goes back to the history and selects the working changes.
    toast.actions[0].run.run();
    assert!(!w.st().architecture_shown());
    assert_eq!(w.st().sel, Selection::Wip);
}

#[test]
fn cancel_and_escape_write_nothing_and_a_failure_stays_in_the_dialog() {
    let w = shop();
    w.shown();
    w.store.open_arch_export();
    w.store.cancel_arch_export();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.view().export, None);
    w.store.open_arch_export();
    w.ex.settle();
    w.store.close_modal();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.view().export, None);
    w.store.open_arch_export();
    w.ex.settle();
    assert!(w.store.close_all_overlays());
    assert_eq!(w.view().export, None);
    assert!(w.bridge.lock().architecture.writes.is_empty());
    // A failure stays in the dialog.
    w.bridge.lock().architecture.write_result = Err(bridge_error(
        "PathOutside",
        "docs is a link to a folder outside this repository. Nothing was written.",
    ));
    w.store.open_arch_export();
    w.ex.settle();
    w.store.confirm_arch_export();
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::ArchExport));
    assert!(matches!(
        w.view().export,
        Some((_, ExportDialog::Failed(m))) if m.starts_with("docs is a link")
    ));
}

#[test]
fn closing_the_tab_cancels_its_work_and_drops_its_view() {
    let w = shop();
    w.bridge.lock().architecture.hold_discoveries = true;
    w.store.show_architecture();
    let active = w.st().active;
    w.store.close_tab(active);
    assert!(w.bridge.lock().tokens_of("architecture_discover")[0].is_cancelled());
    assert!(!w.st().architecture.views.contains_key(SHOP));
    w.bridge.release_discovery(0);
    w.ex.settle();
    assert!(!w.st().architecture.views.contains_key(SHOP));
}

#[test]
fn the_palette_offers_what_can_act() {
    let w = shop();
    let labels = |w: &World| -> Vec<String> {
        w.store
            .palette_items()
            .into_iter()
            .map(|i| i.label)
            .filter(|l| l.contains("rchitecture") || l == "Show history")
            .collect()
    };
    assert_eq!(labels(&w), ["Show architecture"]);
    w.shown();
    assert_eq!(
        labels(&w),
        [
            "Show history",
            "Refresh architecture",
            "Save architecture to repository",
            "Export architecture diagrams…"
        ]
    );
    let show = w
        .store
        .palette_items()
        .into_iter()
        .find(|i| i.label == "Show history")
        .unwrap();
    assert_eq!(show.keys, "Ctrl Shift A");
    w.store.run_palette_item(&show);
    assert!(!w.st().architecture_shown());
}

#[test]
fn a_folder_tab_shows_its_architecture_and_its_side_panel_keys_work() {
    let w = world();
    w.bridge.lock().open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
    assert_eq!(
        w.ex.run(w.store.open_repository("/home/ana/art")),
        Some(true)
    );
    w.ex.settle();
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Folder);
    // Without Architecture the side-panel keys do nothing on a folder tab.
    let left = w.st().left_open;
    handle_key(&w.store, &KeyInput::new("j").ctrl());
    assert_eq!(w.st().left_open, left);
    handle_key(&w.store, &KeyInput::new("a").ctrl().shift());
    w.ex.settle();
    assert!(w.st().architecture_shown());
    assert_eq!(
        w.bridge.lock().architecture.discover_calls,
        [("/home/ana/art".to_owned(), None)]
    );
    // Ctrl+J flips the view's outline (closed as Architecture opens); `left_open` stays.
    assert!(!w.st().active_architecture().unwrap().outline_open);
    handle_key(&w.store, &KeyInput::new("j").ctrl());
    assert!(w.st().active_architecture().unwrap().outline_open);
    assert_eq!(w.st().left_open, left);
    handle_key(&w.store, &KeyInput::new("k").ctrl());
    assert!(!w.st().right_open);
    assert!(
        w.store
            .palette_items()
            .iter()
            .any(|i| i.label == "Show folder")
    );
    handle_key(&w.store, &KeyInput::new("a").ctrl().shift());
    assert!(!w.st().architecture_shown());
}

#[test]
fn the_demo_shows_its_model_without_a_bridge_and_writes_nothing() {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: None,
        spawn: ex.spawner(),
    });
    store.show_architecture();
    let s = store.state();
    let v = s.active_architecture().unwrap();
    assert!(v.shown);
    assert_eq!(v.status, ArchStatus::Ready);
    assert_eq!(v.model.as_deref(), Some(&demo_model()));
    store.save_architecture();
    assert_eq!(store.state().toasts.last().unwrap().msg, DEMO_SAVE_TEXT);
    store.open_arch_export();
    assert_eq!(store.state().toasts.last().unwrap().msg, DEMO_EXPORT_TEXT);
    assert_eq!(store.state().modal, None);
    store.select_arch_element(Some(id("ctr:services/api#api")));
    store.select_arch_element(Some(id("ctr:services/worker#worker")));
    // The worker's excerpt 0 is ready right after the selection.
    let x = match store
        .state()
        .active_architecture()
        .unwrap()
        .excerpts
        .get(&0)
    {
        Some(ExcerptState::Ready(x)) => Arc::clone(x),
        other => panic!("the worker's evidence is read from the demo's files: {other:?}"),
    };
    assert_eq!(
        (x.path.as_str(), x.cited_start, x.cited_lines),
        ("docker-compose.yml", 13, 6)
    );
    assert_eq!(x.first_line, 10);
    assert_eq!(x.lines[3], "  worker:");
    assert!(x.lines[6].contains("depends_on"));
    store.set_arch_diagram(Diagram::Containers);
    assert_eq!(store.arch_layouts_built(), 1);
    store.toggle_architecture();
    assert!(!store.state().architecture_shown());
}
