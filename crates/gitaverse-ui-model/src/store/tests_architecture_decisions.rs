//! The owner's decisions of 2026-12-17 in the store: Architecture opens with the outline
//! closed and Ctrl+J and the palette flip it (D3); the commits that removed the removed parts
//! are asked for once per baseline and parts, never on a folder tab or with the saved model
//! (D8 1); the canvas's hint goes on its first use and only then (D8 3).

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::architecture::{
    ArchBaseline, ArchBaselines, ArchRemovedBy, ArchView, Diagram, ElementId, Since, Status,
    demo_ages, demo_baseline, demo_baselines, demo_model, demo_removals,
};
use crate::bridge::GitBridge;
use crate::demo::DEMO_NOW;
use crate::keyboard::{KeyInput, handle_key};
use crate::state::{AppState, TabKind};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, FakeState, ManualExecutor, bridge_error};

const SHOP: &str = "/home/ana/code/shop";
const BLOG: &str = "/home/ana/code/blog";
const ART: &str = "/home/ana/art";

struct World {
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

fn baseline(model: crate::architecture::ArchModel, oid: &str, time_ms: i64) -> ArchBaseline {
    ArchBaseline {
        model: Arc::new(model),
        oid: oid.to_owned(),
        time_ms,
    }
}

/// The history of `repo`: the demo's commits, HEAD's model, every commit's model the demo's
/// baseline, and the demo's ages.
fn history(b: &mut FakeState, repo: &str, baselines: &ArchBaselines) {
    let a = &mut b.architecture;
    a.baselines.insert(repo.to_owned(), Ok(baselines.clone()));
    let head = baselines.head.clone().unwrap();
    a.at.insert(
        (repo.to_owned(), "HEAD".to_owned()),
        Ok(baseline(demo_model(), &head.oid, head.time_ms)),
    );
    for c in baselines
        .commits_ago
        .values()
        .chain(baselines.days_ago.values())
    {
        a.at.insert(
            (repo.to_owned(), c.oid.clone()),
            Ok(baseline(demo_baseline(), &c.oid, c.time_ms)),
        );
    }
    a.ages.insert(repo.to_owned(), Ok(demo_ages(DEMO_NOW)));
}

/// A store with [`SHOP`] open, its bridge scripted by `f`.
fn world(f: impl FnOnce(&mut FakeState)) -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    f(&mut bridge.lock());
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    ex.run(store.start());
    ex.settle();
    ex.run(store.open_repository(SHOP));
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

    fn show(&self) {
        self.store.show_architecture();
        self.ex.settle();
    }

    fn key(&self, key: &str) {
        handle_key(&self.store, &KeyInput::new(key).ctrl());
        self.ex.settle();
    }

    fn palette(&self, label: &str) {
        let item = self
            .store
            .palette_items()
            .into_iter()
            .find(|i| i.label == label)
            .unwrap_or_else(|| panic!("no palette item {label}"));
        self.store.run_palette_item(&item);
        self.ex.settle();
    }

    fn removal_calls(&self) -> Vec<(String, String, Vec<ElementId>)> {
        self.bridge.lock().architecture.removals_calls.clone()
    }
}

/// Opens [`BLOG`], a second repository, in a tab of its own.
fn open_blog(w: &World) {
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
}

fn oid_of_days(n: u32) -> String {
    demo_baselines(DEMO_NOW).days_ago[&n].oid.clone()
}

// ------------------------------------------------------------------ D3: the outline

#[test]
fn architecture_opens_with_the_outline_closed() {
    let w = world(|_| {});
    w.show();
    let v = w.view();
    assert!(!v.outline_open);
    assert!(!ArchView::default().outline_open);
}

#[test]
fn ctrl_j_and_the_palette_flip_the_outline_while_architecture_is_shown_and_the_left_panel_otherwise()
 {
    let w = world(|_| {});
    let left = w.st().left_open;
    w.show();
    w.key("j");
    assert!(w.view().outline_open);
    assert_eq!(w.st().left_open, left, "the repository's left panel stays");
    w.palette("Toggle left panel");
    assert!(!w.view().outline_open);
    assert_eq!(w.st().left_open, left);
    w.palette("Toggle left panel");
    assert!(w.view().outline_open);
    // The history shown again: both flip the left panel and leave the outline as it is.
    w.store.hide_architecture();
    w.ex.settle();
    w.key("j");
    assert_eq!(w.st().left_open, !left);
    w.palette("Toggle left panel");
    assert_eq!(w.st().left_open, left);
    w.show();
    assert!(w.view().outline_open, "the tab kept its choice");
}

#[test]
fn each_tab_keeps_its_own_outline() {
    let w = world(|_| {});
    w.show();
    w.key("j");
    assert!(w.view().outline_open);
    open_blog(&w);
    w.show();
    assert!(!w.view().outline_open, "another tab opens closed");
    let blog = w.st().active;
    let shop = w
        .st()
        .tabs
        .iter()
        .position(|t| t.path.as_deref() == Some(SHOP))
        .unwrap();
    w.store.activate_tab(shop);
    w.ex.settle();
    assert!(w.view().outline_open);
    w.store.activate_tab(blog);
    w.ex.settle();
    assert!(!w.view().outline_open);
}

// ------------------------------------------------------------------ D8 1: removed by

fn mailgun() -> ElementId {
    ElementId::external_product("mailgun")
}

/// The removed parts of the demo's comparison: Mailgun and its link from the api.
fn removed_ids(v: &ArchView) -> Vec<ElementId> {
    v.diff
        .as_ref()
        .unwrap()
        .changes
        .iter()
        .filter(|(_, c)| c.status == Status::Removed)
        .map(|(id, _)| id.clone())
        .collect()
}

#[test]
fn a_comparison_with_a_commit_asks_once_which_commits_removed_its_removed_parts() {
    let month = oid_of_days(30);
    let answer = demo_removals(&month, &[mailgun()], DEMO_NOW);
    let w = world(|b| {
        history(b, SHOP, &demo_baselines(DEMO_NOW));
        b.architecture
            .removals
            .insert((SHOP.to_owned(), month.clone()), Ok(answer.clone()));
    });
    w.show();
    let v = w.view();
    assert_eq!(v.since, Since::DaysAgo(30));
    let ids = removed_ids(&v);
    assert!(ids.contains(&mailgun()));
    assert_eq!(
        w.removal_calls(),
        [(SHOP.to_owned(), month.clone(), ids.clone())]
    );
    assert_eq!(v.removals.as_deref(), Some(&answer));
    // Details names the commit.
    let d = crate::architecture::arch_details(&v, &mailgun(), DEMO_NOW).unwrap();
    let line = d.changes.unwrap().lines.join(" ");
    assert!(
        line.contains("removed by 05c0ffe \"Drop Mailgun: Stripe sends the receipts\"."),
        "{line}"
    );
    // The same baseline and parts again (a refresh that finds the same model): no new question.
    w.store.refresh_architecture();
    w.ex.settle();
    w.store.set_arch_diagram(Diagram::Containers);
    w.ex.settle();
    assert_eq!(w.removal_calls().len(), 1);
    // Another baseline asks again, for its commit.
    w.store.set_arch_since(Since::DaysAgo(7));
    w.ex.settle();
    let calls = w.removal_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1, oid_of_days(7));
}

#[test]
fn a_failed_search_is_logged_and_changes_nothing() {
    let month = oid_of_days(30);
    let w = world(|b| {
        history(b, SHOP, &demo_baselines(DEMO_NOW));
        b.architecture.removals.insert(
            (SHOP.to_owned(), month),
            Err(bridge_error("Internal", "Something went wrong.")),
        );
    });
    let toasts = w.st().toasts.len();
    w.show();
    assert_eq!(w.removal_calls().len(), 1);
    let v = w.view();
    assert_eq!(v.removals, None);
    assert_eq!(w.st().toasts.len(), toasts, "no toast");
    let d = crate::architecture::arch_details(&v, &mailgun(), DEMO_NOW).unwrap();
    assert_eq!(
        d.changes.unwrap().lines,
        [format!(
            "Removed: last present in {} ({}).",
            &oid_of_days(30)[..7],
            crate::architecture::day_text(demo_baselines(DEMO_NOW).days_ago[&30].time_ms)
        )]
    );
}

#[test]
fn the_saved_model_as_the_baseline_and_a_folder_tab_never_ask() {
    // A repository whose baseline is the saved model: it has no commit.
    let w = world(|b| history(b, SHOP, &demo_baselines(DEMO_NOW)));
    w.show();
    let before = w.removal_calls().len();
    let mut doc = crate::architecture::ArchDocument::new(demo_baseline());
    doc.model = demo_baseline();
    w.store.edit_arch(SHOP, |v| {
        v.saved_document = Some(Arc::new(doc));
        true
    });
    w.store.set_arch_since(Since::Saved);
    w.ex.settle();
    let v = w.view();
    assert_eq!(v.since, Since::Saved);
    assert!(
        !removed_ids(&v).is_empty(),
        "the comparison has removed parts"
    );
    assert_eq!(w.removal_calls().len(), before);
    // A folder tab with a saved model.
    let w = world(|b| {
        b.open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
        let mut found = crate::test_support::fake_discovery();
        found.saved = crate::architecture::SavedFile::Present;
        found.saved_document = Some(Arc::new(crate::architecture::ArchDocument::new(
            demo_baseline(),
        )));
        found.model = Arc::new(demo_model());
        b.architecture.discoveries.insert(ART.to_owned(), Ok(found));
    });
    assert_eq!(w.ex.run(w.store.open_repository(ART)), Some(true));
    w.ex.settle();
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Folder);
    w.show();
    let v = w.view();
    assert!(!v.repository);
    assert_eq!(v.since, Since::Saved);
    assert!(!removed_ids(&v).is_empty());
    assert!(w.removal_calls().is_empty());
}

#[test]
fn the_demo_answers_from_its_own_history() {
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
    ex.settle();
    let s = store.state();
    let v = s.active_architecture().unwrap();
    let r = v.removals.as_deref().unwrap();
    assert_eq!(r.base, oid_of_days(30));
    let gone: &ArchRemovedBy = &r.parts[&mailgun()];
    assert!(gone.exact);
    assert!(gone.by_oid.starts_with("05"));
    let lines = crate::architecture::arch_details(v, &mailgun(), DEMO_NOW)
        .unwrap()
        .changes
        .unwrap()
        .lines;
    assert!(
        lines[0].ends_with("; removed by 05c0ffe \"Drop Mailgun: Stripe sends the receipts\"."),
        "{lines:?}"
    );
}

// ------------------------------------------------------------------ D8 3: the canvas's hint

#[test]
fn the_hint_goes_on_the_first_use_of_the_canvas_and_store_actions_keep_it() {
    let w = world(|b| history(b, SHOP, &demo_baselines(DEMO_NOW)));
    w.show();
    assert!(!w.view().hint_dismissed);
    // Actions that are not a use of the canvas keep it.
    w.store.set_arch_diagram(Diagram::Containers);
    w.store.select_arch_element(Some(mailgun()));
    w.store.select_arch_element(None);
    w.store.arch_zoom_in();
    w.store.fit_arch_zoom(0.8);
    w.store.toggle_arch_legend();
    w.store.toggle_arch_outline();
    w.store.set_arch_since(Since::DaysAgo(7));
    w.ex.settle();
    assert!(!w.view().hint_dismissed);
    // The first use of the canvas.
    w.store.dismiss_arch_hint();
    assert!(w.view().hint_dismissed);
    w.store.dismiss_arch_hint();
    assert!(w.view().hint_dismissed);
    // Another tab has its own.
    open_blog(&w);
    w.show();
    assert!(!w.view().hint_dismissed);
}
