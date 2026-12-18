//! Change over time in the store (F-199; ui-spec.md section 8): the default baseline, the
//! revision each Since choice reads, superseded and failed baselines, the comparison and its
//! `Arc`s, the corrections on both sides, the transition of a change of baseline and its pulses,
//! motion off, the status filter, "Show removed", `]` and `[`, the excerpts of removed parts, a
//! folder's choices, the history's loads, the live sentence, the folder home's services and the
//! demo.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::architecture::{
    ArchBaseline, ArchBaselines, ArchDiscovery, ArchDocument, ArchModel, ArchRootSummary,
    ArchSource, ArchSummary, ArchView, BaselineState, DAY_MS, Diagram, ElementId, ExcerptState,
    HighlightSource, NO_COMMIT_THAT_OLD, ONLY_SAVED_TEXT, Override, PULSE_MS, SavedFile, Since,
    SinceMenuItem, Status, StatusFilter, TRANSITION_MS, demo_ages, demo_baseline, demo_baselines,
    demo_model, highlight, since_menu,
};
use crate::bridge::{ChangedAreas, GitBridge};
use crate::demo::DEMO_NOW;
use crate::folder_repos::{FolderRepo, FolderRepoKind, FolderScan, ServicesState};
use crate::state::{AppState, TabKind};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, FakeState, ManualExecutor, bridge_error};

const SHOP: &str = "/home/ana/code/shop";
const ART: &str = "/home/ana/art";

struct World {
    clock: FakeClock,
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

fn baseline(model: ArchModel, oid: &str, time_ms: i64) -> ArchBaseline {
    ArchBaseline {
        model: Arc::new(model),
        oid: oid.to_owned(),
        time_ms,
    }
}

/// The history of [`SHOP`]: the demo's commits, HEAD's model (the shown one), every commit's
/// model the demo's baseline, and the demo's ages.
fn history(b: &mut FakeState, baselines: &ArchBaselines) {
    let a = &mut b.architecture;
    a.baselines.insert(SHOP.to_owned(), Ok(baselines.clone()));
    let head = baselines.head.clone().unwrap();
    a.at.insert(
        (SHOP.to_owned(), "HEAD".to_owned()),
        Ok(baseline(demo_model(), &head.oid, head.time_ms)),
    );
    let commits = baselines
        .commits_ago
        .values()
        .chain(baselines.days_ago.values())
        .chain(baselines.tags.iter().map(|t| &t.commit));
    for c in commits {
        a.at.insert(
            (SHOP.to_owned(), c.oid.clone()),
            Ok(baseline(demo_baseline(), &c.oid, c.time_ms)),
        );
    }
    a.at.insert(
        (SHOP.to_owned(), "HEAD~10".to_owned()),
        Ok(baseline(demo_baseline(), "ten", DEMO_NOW - DAY_MS)),
    );
    a.ages.insert(SHOP.to_owned(), Ok(demo_ages(DEMO_NOW)));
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
        clock: Arc::new(clock.clone()),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    ex.run(store.start());
    ex.settle();
    ex.run(store.open_repository(SHOP));
    ex.settle();
    World {
        clock,
        ex,
        store,
        bridge,
    }
}

/// [`world`] with the demo's history, Architecture shown.
fn shop() -> World {
    let w = world(|b| history(b, &demo_baselines(DEMO_NOW)));
    w.store.show_architecture();
    w.ex.settle();
    w
}

/// [`shop`] on the Containers diagram with the changes hidden.
fn containers_hidden() -> World {
    let w = shop();
    w.store.set_arch_since(Since::Nothing);
    w.store.set_arch_diagram(Diagram::Containers);
    w.ex.settle();
    assert!(w.view().diff.is_none());
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn view(&self) -> ArchView {
        self.st().active_architecture().cloned().expect("a view")
    }

    fn at_calls(&self) -> Vec<String> {
        self.bridge
            .lock()
            .architecture
            .at_calls
            .iter()
            .map(|(_, rev)| rev.clone())
            .collect()
    }

    fn last_toast(&self) -> String {
        self.st()
            .toasts
            .last()
            .map(|t| t.msg.clone())
            .unwrap_or_default()
    }

    fn since(&self, since: Since) {
        self.store.set_arch_since(since);
        self.ex.settle();
    }

    fn node_status(&self, title: &str) -> Option<Status> {
        let l = self.view().layout.unwrap();
        l.nodes
            .iter()
            .find(|n| n.title == title)
            .and_then(|n| n.status)
    }
}

fn oid_of_days(n: u32) -> String {
    demo_baselines(DEMO_NOW).days_ago[&n].oid.clone()
}

// ------------------------------------------------------------------ the default and the choices

#[test]
fn the_default_is_30_days_ago_when_the_history_is_that_old() {
    let w = shop();
    let v = w.view();
    assert_eq!(v.since, Since::DaysAgo(30));
    assert!(v.repository);
    assert_eq!(
        v.baseline,
        BaselineState::Ready {
            label: "30 days ago".to_owned(),
            oid: Some(oid_of_days(30)),
            time_ms: Some(demo_baselines(DEMO_NOW).days_ago[&30].time_ms),
        }
    );
    // HEAD's model first, then the 30-day commit.
    assert_eq!(w.at_calls(), ["HEAD".to_owned(), oid_of_days(30)]);
    let d = v.diff.unwrap();
    let c = crate::architecture::part_counts(&d);
    assert_eq!((c.new, c.changed, c.removed), (2, 1, 1));
    assert_eq!(v.diff_label.as_deref(), Some("30 days ago"));
}

#[test]
fn the_default_is_nothing_when_the_history_is_younger() {
    let mut young = demo_baselines(DEMO_NOW);
    young.days_ago.remove(&30);
    let w = world(|b| history(b, &young));
    w.store.show_architecture();
    w.ex.settle();
    let v = w.view();
    assert_eq!(v.since, Since::Nothing);
    assert_eq!(v.baseline, BaselineState::None);
    assert!(v.diff.is_none());
    assert_eq!(w.at_calls(), ["HEAD"]);
    // The model was read: its announcement is not replaced by the default.
    assert!(!v.announce.is_empty() && !v.announce_error);
}

#[test]
fn the_default_is_the_saved_model_when_one_is_saved() {
    let w = world(|b| {
        history(b, &demo_baselines(DEMO_NOW));
        b.architecture.discoveries.insert(
            SHOP.to_owned(),
            Ok(ArchDiscovery {
                model: Arc::new(demo_model()),
                saved: SavedFile::Present,
                saved_document: Some(Arc::new(ArchDocument::new(demo_baseline()))),
            }),
        );
    });
    w.store.show_architecture();
    w.ex.settle();
    let v = w.view();
    assert_eq!(v.since, Since::Saved);
    assert_eq!(
        v.baseline,
        BaselineState::Ready {
            label: "the saved model".to_owned(),
            oid: None,
            time_ms: None,
        }
    );
    // No commit was read for it: only HEAD's model.
    assert_eq!(w.at_calls(), ["HEAD"]);
    assert_eq!(
        v.diff
            .unwrap()
            .status_of(&ElementId::external_product("mailgun")),
        Some(Status::Removed)
    );
}

#[test]
fn each_choice_asks_for_its_revision_or_none() {
    let w = shop();
    let before = w.at_calls().len();
    // The last commit: HEAD's model is there, nothing is asked.
    w.since(Since::LastCommit);
    assert_eq!(w.at_calls().len(), before);
    let v = w.view();
    assert_eq!(v.since, Since::LastCommit);
    assert!(v.diff.unwrap().is_unchanged());
    w.since(Since::CommitsAgo(10));
    w.since(Since::DaysAgo(7));
    w.since(Since::Tag("v1.2.0".to_owned()));
    w.since(Since::Rev("  abc1234 ".to_owned()));
    w.since(Since::Nothing);
    let tag = demo_baselines(DEMO_NOW).tags[0].commit.oid.clone();
    assert_eq!(
        w.at_calls()[before..],
        [
            "HEAD~10".to_owned(),
            oid_of_days(7),
            tag,
            "abc1234".to_owned()
        ]
    );
    let v = w.view();
    assert_eq!(v.since, Since::Nothing);
    assert!(v.diff.is_none() && v.merged.is_none() && v.baseline_model.is_none());
}

#[test]
fn a_typed_whole_commit_id_is_named_short_and_read_whole() {
    let oid = "9f1c2ab0123456789abcdef0123456789abcdef0";
    let w = world(|b| {
        history(b, &demo_baselines(DEMO_NOW));
        b.architecture.at.insert(
            (SHOP.to_owned(), oid.to_owned()),
            Ok(baseline(demo_baseline(), oid, DEMO_NOW - 3 * DAY_MS)),
        );
    });
    w.store.show_architecture();
    w.ex.settle();
    w.since(Since::Rev(oid.to_owned()));
    assert_eq!(w.at_calls().last().map(String::as_str), Some(oid));
    let v = w.view();
    assert_eq!(
        v.baseline,
        BaselineState::Ready {
            label: "9f1c2ab".to_owned(),
            oid: Some(oid.to_owned()),
            time_ms: Some(DEMO_NOW - 3 * DAY_MS),
        }
    );
    assert_eq!(v.diff_label.as_deref(), Some("9f1c2ab"));
    assert!(crate::architecture::since_label(&v).starts_with("Since: 9f1c2ab · "));
    let list = crate::architecture::changes_list(&v, DEMO_NOW).unwrap();
    assert_eq!(list.heading, "Changes since 9f1c2ab");
    assert!(
        list.groups
            .iter()
            .flat_map(|g| &g.rows)
            .all(|r| !r.aria.contains(oid) && !r.text.contains(oid)),
        "{list:?}"
    );
}

#[test]
fn the_last_commit_asks_for_head_while_its_model_is_not_there() {
    let w = world(|b| {
        history(b, &demo_baselines(DEMO_NOW));
        b.architecture
            .at
            .remove(&(SHOP.to_owned(), "HEAD".to_owned()));
    });
    w.store.show_architecture();
    w.ex.settle();
    assert!(w.view().head_model.is_none());
    w.since(Since::LastCommit);
    assert_eq!(w.at_calls().last().map(String::as_str), Some("HEAD"));
    assert_eq!(
        w.view().baseline,
        BaselineState::Unavailable("Architecture needs the desktop app.".to_owned())
    );
}

#[test]
fn a_baseline_that_arrives_after_a_newer_choice_is_dropped() {
    let w = shop();
    w.bridge.lock().architecture.hold_at = true;
    w.store.set_arch_since(Since::DaysAgo(7));
    assert_eq!(w.view().baseline, BaselineState::Loading);
    w.store.set_arch_since(Since::CommitsAgo(10));
    // Meanwhile the diagrams keep the earlier comparison.
    assert_eq!(w.view().diff_label.as_deref(), Some("30 days ago"));
    w.bridge.release_architecture_at(1);
    w.ex.settle();
    w.bridge.release_architecture_at(0);
    w.ex.settle();
    let v = w.view();
    assert_eq!(v.since, Since::CommitsAgo(10));
    assert_eq!(
        v.baseline,
        BaselineState::Ready {
            label: "10 commits ago".to_owned(),
            oid: Some("ten".to_owned()),
            time_ms: Some(DEMO_NOW - DAY_MS),
        }
    );
    assert_eq!(v.diff_label.as_deref(), Some("10 commits ago"));
}

#[test]
fn a_baseline_that_cannot_be_read_says_why() {
    let w = shop();
    let before = w.at_calls().len();
    w.since(Since::DaysAgo(90));
    assert_eq!(w.at_calls().len(), before);
    let v = w.view();
    assert_eq!(
        v.baseline,
        BaselineState::Unavailable(NO_COMMIT_THAT_OLD.to_owned())
    );
    assert!(v.diff.is_none());
    assert_eq!(w.last_toast(), NO_COMMIT_THAT_OLD);
    assert_eq!(v.announce, NO_COMMIT_THAT_OLD);
    assert!(v.announce_error);
    assert_eq!(
        crate::architecture::since_label(&v),
        "Since: 90 days ago (not available)"
    );
    // A revision the core cannot read: its reason.
    w.bridge.lock().architecture.at.insert(
        (SHOP.to_owned(), "nope".to_owned()),
        Err(bridge_error("NotFound", "No commit or tag is called nope.")),
    );
    w.since(Since::Rev("nope".to_owned()));
    assert_eq!(
        w.view().baseline,
        BaselineState::Unavailable("No commit or tag is called nope.".to_owned())
    );
    assert_eq!(w.last_toast(), "No commit or tag is called nope.");
}

#[test]
fn the_live_region_speaks_every_change_of_since() {
    let w = shop();
    w.since(Since::DaysAgo(7));
    assert_eq!(
        w.view().announce,
        "Since 7 days ago: 2 new, 1 changed, 1 removed."
    );
    w.since(Since::LastCommit);
    assert_eq!(w.view().announce, "Nothing changed since the last commit.");
    w.since(Since::Nothing);
    assert_eq!(w.view().announce, "Changes hidden.");
}

// ------------------------------------------------------------------ the comparison

#[test]
fn the_comparison_is_computed_again_only_when_its_inputs_change() {
    let w = shop();
    let v = w.view();
    let (diff, merged) = (v.diff.clone().unwrap(), v.merged.clone().unwrap());
    // Unrelated changes keep the same Arcs.
    w.store.set_arch_labels_always(true);
    w.store.set_arch_diagram(Diagram::Containers);
    w.store.refresh_architecture();
    w.ex.settle();
    let v = w.view();
    assert!(Arc::ptr_eq(v.diff.as_ref().unwrap(), &diff));
    assert!(Arc::ptr_eq(v.merged.as_ref().unwrap(), &merged));
    // A new discovery with another model compares again.
    let mut m = demo_model();
    m.containers
        .retain(|c| c.id != ElementId::container("services/worker", "worker"));
    m.relations.retain(|r| {
        let w = ElementId::container("services/worker", "worker");
        r.from != w && r.to != w
    });
    w.bridge.lock().architecture.discoveries.insert(
        SHOP.to_owned(),
        Ok(ArchDiscovery {
            model: Arc::new(m),
            saved: SavedFile::Missing,
            saved_document: None,
        }),
    );
    w.store.refresh_architecture();
    w.ex.settle();
    let v = w.view();
    assert!(!Arc::ptr_eq(v.diff.as_ref().unwrap(), &diff));
    let c = crate::architecture::part_counts(v.diff.as_ref().unwrap());
    assert_eq!((c.new, c.changed, c.removed), (1, 1, 1));
}

#[test]
fn the_corrections_apply_to_the_baseline_too() {
    let api = ElementId::container("services/api", "api");
    let mut doc = ArchDocument::new(demo_model());
    doc.overrides = [(
        api.clone(),
        Override {
            name: Some(Arc::from("gateway")),
            ..Override::default()
        },
    )]
    .into_iter()
    .collect::<BTreeMap<_, _>>();
    let w = world(|b| {
        history(b, &demo_baselines(DEMO_NOW));
        b.architecture.discoveries.insert(
            SHOP.to_owned(),
            Ok(ArchDiscovery {
                model: Arc::new(demo_model()),
                saved: SavedFile::Present,
                saved_document: Some(Arc::new(doc)),
            }),
        );
    });
    w.store.show_architecture();
    w.ex.settle();
    let v = w.view();
    assert_eq!(v.since, Since::Saved);
    // The shown api is called gateway; so is the baseline's: not "changed".
    let d = v.diff.unwrap();
    assert_eq!(d.status_of(&api), Some(Status::Unchanged));
    assert!(d.is_unchanged());
}

// ------------------------------------------------------------------ the transition

#[test]
fn a_change_of_since_moves_and_the_parts_that_just_became_new_pulse() {
    let w = containers_hidden();
    w.since(Since::DaysAgo(30));
    let v = w.view();
    let t = v.transition.clone().expect("a transition");
    let worker = ElementId::container("services/worker", "worker").to_string();
    let mq = ElementId::container("docker-compose.yml", "mq").to_string();
    assert_eq!(t.pulses.iter().cloned().collect::<Vec<_>>(), {
        let mut p = vec![worker, mq];
        p.sort();
        p
    });
    assert_eq!(t.lasts_ms(), PULSE_MS);
    assert_eq!(w.node_status("worker"), Some(Status::New));
    assert_eq!(w.node_status("Mailgun"), Some(Status::Removed));
    // The move is over at 440 ms, the pulse at 900 ms.
    w.clock.advance_ms(u64::from(TRANSITION_MS));
    w.ex.settle();
    assert!(w.view().transition.is_some());
    w.clock.advance_ms(u64::from(PULSE_MS - TRANSITION_MS));
    w.ex.settle();
    assert!(w.view().transition.is_none());
    // Another baseline with the same new parts: they were new already, nothing pulses.
    w.since(Since::DaysAgo(7));
    let t = w.view().transition.expect("a transition");
    assert!(t.pulses.is_empty());
    assert_eq!(t.lasts_ms(), TRANSITION_MS);
}

#[test]
fn with_motion_off_the_new_picture_replaces_the_old_at_once() {
    for reduce in [false, true] {
        let w = containers_hidden();
        if reduce {
            w.store.set_reduce_motion(true);
        } else {
            w.store.set_arch_motion(false);
        }
        w.since(Since::DaysAgo(30));
        let v = w.view();
        assert!(v.transition.is_none(), "reduce {reduce}");
        assert_eq!(w.node_status("worker"), Some(Status::New));
        assert_eq!(w.node_status("Mailgun"), Some(Status::Removed));
    }
}

#[test]
fn the_status_filter_lays_nothing_out_and_show_removed_moves() {
    let w = shop();
    w.store.set_arch_diagram(Diagram::Containers);
    w.ex.settle();
    let built = w.store.arch_layouts_built();
    w.store.set_arch_status_filter(StatusFilter::New);
    assert_eq!(w.store.arch_layouts_built(), built);
    let v = w.view();
    assert_eq!(v.status_filter, StatusFilter::New);
    let l = v.layout.clone().unwrap();
    assert_eq!(highlight(&v, &l).source, HighlightSource::Filter);
    assert!(v.fade.is_some());
    // Show removed off: a new layout without Mailgun, reached by a transition.
    w.store.set_arch_show_removed(false);
    let v = w.view();
    assert_eq!(w.store.arch_layouts_built(), built + 1);
    assert!(v.transition.is_some());
    assert!(v.layout.unwrap().nodes.iter().all(|n| n.title != "Mailgun"));
    w.store.set_arch_show_removed(true);
    assert_eq!(w.node_status("Mailgun"), Some(Status::Removed));
}

#[test]
fn next_change_walks_the_changed_parts_and_wraps() {
    let w = shop();
    w.store.set_arch_diagram(Diagram::Containers);
    w.ex.settle();
    let l = w.view().layout.unwrap();
    let order: Vec<ElementId> = l
        .lanes
        .iter()
        .flat_map(|lane| lane.nodes.iter())
        .filter_map(|i| l.nodes.get(*i))
        .filter(|n| n.status.is_some())
        .filter_map(|n| n.id.clone())
        .collect();
    assert_eq!(order.len(), 4);
    let mut walked = Vec::new();
    for _ in 0..5 {
        w.store.arch_next_change(true);
        walked.push(w.view().cursor.unwrap());
    }
    let mut want = order.clone();
    want.push(order[0].clone());
    assert_eq!(walked, want);
    // Backwards from the first wraps to the last.
    w.store.arch_next_change(false);
    assert_eq!(w.view().cursor.as_ref(), order.last());
}

// ------------------------------------------------------------------ excerpts

#[test]
fn a_removed_part_s_evidence_is_read_from_the_baseline_commit() {
    let w = shop();
    let mailgun = ElementId::external_product("mailgun");
    w.store.select_arch_element(Some(mailgun));
    w.store.load_arch_excerpt(0);
    w.ex.settle();
    assert_eq!(
        w.bridge.lock().architecture.excerpts_at,
        [(
            SHOP.to_owned(),
            oid_of_days(30),
            "services/api/package.json".to_owned(),
            15,
            1
        )]
    );
    assert!(w.bridge.lock().architecture.excerpts.is_empty());
    assert!(matches!(
        w.view().excerpts.get(&0),
        Some(ExcerptState::Ready(_))
    ));
}

#[test]
fn a_removed_part_of_the_saved_model_has_no_commit_to_read() {
    let w = world(|b| {
        history(b, &demo_baselines(DEMO_NOW));
        b.architecture.discoveries.insert(
            SHOP.to_owned(),
            Ok(ArchDiscovery {
                model: Arc::new(demo_model()),
                saved: SavedFile::Present,
                saved_document: Some(Arc::new(ArchDocument::new(demo_baseline()))),
            }),
        );
    });
    w.store.show_architecture();
    w.ex.settle();
    w.store
        .select_arch_element(Some(ElementId::external_product("mailgun")));
    w.store.load_arch_excerpt(0);
    w.ex.settle();
    assert_eq!(
        w.view().excerpts.get(&0),
        Some(&ExcerptState::Failed(ONLY_SAVED_TEXT.to_owned()))
    );
    assert!(w.bridge.lock().architecture.excerpts_at.is_empty());
}

// ------------------------------------------------------------------ the history

#[test]
fn the_history_loads_once_per_discovery_and_again_after_a_head_change() {
    let w = shop();
    let counts = |w: &World| {
        let b = w.bridge.lock();
        let a = &b.architecture;
        (
            a.baselines_calls.len(),
            a.at_calls.iter().filter(|(_, r)| r == "HEAD").count(),
            a.ages_calls.len(),
        )
    };
    assert_eq!(counts(&w), (1, 1, 1));
    let v = w.view();
    assert!(v.head_model.is_some() && v.ages.is_some() && v.baselines.is_some());
    // A layout or a selection asks for nothing.
    w.store.set_arch_diagram(Diagram::Containers);
    w.ex.settle();
    assert_eq!(counts(&w), (1, 1, 1));
    // HEAD moved (Architecture hidden, so no new discovery): the history loads again.
    w.store.hide_architecture();
    w.bridge.emit_changed_in("r1", ChangedAreas::HEAD, None);
    w.ex.settle();
    assert_eq!(counts(&w), (2, 2, 2));
    // Another area loads nothing.
    w.bridge.emit_changed_in("r1", ChangedAreas::WORKTREE, None);
    w.ex.settle();
    assert_eq!(counts(&w), (2, 2, 2));
    // A new discovery loads it once more.
    w.store.show_architecture();
    w.ex.settle();
    assert_eq!(counts(&w), (3, 3, 3));
}

#[test]
fn the_ages_are_not_asked_for_when_head_is_older_than_90_days() {
    let mut old = demo_baselines(DEMO_NOW);
    if let Some(h) = old.head.as_mut() {
        h.time_ms = DEMO_NOW - 91 * DAY_MS;
    }
    let w = world(|b| history(b, &old));
    w.store.show_architecture();
    w.ex.settle();
    assert!(w.bridge.lock().architecture.ages_calls.is_empty());
    assert!(w.view().ages.is_none());
    // A failed read of the ages leaves none and says nothing.
    let w = world(|b| {
        history(b, &demo_baselines(DEMO_NOW));
        b.architecture
            .ages
            .insert(SHOP.to_owned(), Err(bridge_error("Io", "disk")));
    });
    let toasts = w.st().toasts.len();
    w.store.show_architecture();
    w.ex.settle();
    assert_eq!(w.bridge.lock().architecture.ages_calls.len(), 1);
    assert!(w.view().ages.is_none());
    assert_eq!(w.st().toasts.len(), toasts);
}

#[test]
fn a_folder_without_a_repository_offers_the_saved_model_and_nothing_and_has_no_ages() {
    let w = world(|b| {
        b.open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
    });
    assert_eq!(w.ex.run(w.store.open_repository(ART)), Some(true));
    w.ex.settle();
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Folder);
    w.store.show_architecture();
    w.ex.settle();
    let v = w.view();
    assert!(!v.repository);
    assert_eq!(v.since, Since::Nothing);
    assert!(v.head_model.is_none() && v.ages.is_none());
    let a = w.bridge.lock().architecture.clone();
    assert!(a.baselines_calls.is_empty() && a.at_calls.is_empty() && a.ages_calls.is_empty());
    let menu = since_menu(&v);
    assert_eq!(menu.len(), 1);
    assert!(matches!(&menu[0], SinceMenuItem::Choice(c) if c.since == Since::Nothing));
}

// ------------------------------------------------------------------ the folder home

fn art_repo(rel: &str) -> FolderRepo {
    FolderRepo {
        path: format!("{ART}/{rel}"),
        rel: rel.to_owned(),
        kind: FolderRepoKind::Repository,
        via_symlink: false,
        depth: 1,
    }
}

fn services_of(root: &str) -> ArchRootSummary {
    ArchRootSummary {
        root: root.to_owned(),
        source: ArchSource::Quick,
        services: vec!["api".to_owned()],
        data_stores: Vec::new(),
        externals: Vec::new(),
        caches_only: false,
        counts: ArchSummary {
            services: 1,
            ..ArchSummary::default()
        },
        drift: None,
    }
}

#[test]
fn the_folder_home_asks_for_services_after_each_batch_of_summaries() {
    let repos: Vec<FolderRepo> = (0..20).map(|i| art_repo(&format!("r{i:02}"))).collect();
    let w = world(|b| {
        b.open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
        b.folder_repos.scans.insert(
            ART.to_owned(),
            Ok(FolderScan {
                root: ART.to_owned(),
                repos: repos.clone(),
                ..FolderScan::default()
            }),
        );
        for r in repos.iter().take(19) {
            b.architecture
                .summaries
                .insert(r.path.clone(), services_of(&r.path));
        }
        // The last one has nothing to show.
        let last = &repos[19].path;
        b.architecture.summaries.insert(
            last.clone(),
            ArchRootSummary {
                source: ArchSource::Nothing,
                ..services_of(last)
            },
        );
    });
    assert_eq!(w.ex.run(w.store.open_repository(ART)), Some(true));
    w.ex.settle();
    let calls = w.bridge.lock().architecture.summaries_calls.clone();
    assert_eq!(
        calls.iter().map(Vec::len).collect::<Vec<_>>(),
        [16, 4],
        "one call per batch of summaries"
    );
    let rows = w.st().folder_repos[ART].rows.clone();
    let line = match &rows[0].services {
        ServicesState::Ready(l) => l.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(line.groups[0].text, "1 service");
    assert_eq!(line.source, "quick read");
    assert_eq!(rows[19].services, ServicesState::Nothing);
    assert!(
        crate::folder_repos::row_aria(&rows[0], false, false, DEMO_NOW)
            .ends_with("1 service, from a quick read")
    );
}

#[test]
fn opening_a_repository_s_architecture_from_its_row_shows_it() {
    let w = world(|b| {
        history(b, &demo_baselines(DEMO_NOW));
        b.open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
        b.folder_repos.scans.insert(
            ART.to_owned(),
            Ok(FolderScan {
                root: ART.to_owned(),
                repos: vec![FolderRepo {
                    path: SHOP.to_owned(),
                    ..art_repo("shop")
                }],
                ..FolderScan::default()
            }),
        );
        b.open_by_path.insert(
            SHOP.to_owned(),
            Ok(crate::bridge::RepoSnapshot {
                path: SHOP.to_owned(),
                repo_id: "shop".to_owned(),
                name: "shop".to_owned(),
                ..crate::test_support::snapshot()
            }),
        );
    });
    assert_eq!(w.ex.run(w.store.open_repository(ART)), Some(true));
    w.ex.settle();
    w.store.open_folder_repo_architecture(SHOP);
    w.ex.settle();
    let s = w.st();
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.kind, TabKind::Repo);
    assert_eq!(tab.path.as_deref(), Some(SHOP));
    assert!(s.architecture_shown());
}

// ------------------------------------------------------------------ the demo

#[test]
fn the_demo_shows_statuses_and_ages_without_a_bridge() {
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
    store.set_arch_diagram(Diagram::Containers);
    let s = store.state();
    let v = s.active_architecture().unwrap();
    assert_eq!(v.since, Since::DaysAgo(30));
    assert!(v.repository);
    let c = crate::architecture::part_counts(v.diff.as_ref().unwrap());
    assert_eq!((c.new, c.changed, c.removed), (2, 1, 1));
    let l = v.layout.clone().unwrap();
    let node = |t: &str| l.nodes.iter().find(|n| n.title == t).unwrap();
    assert_eq!(node("worker").status, Some(Status::New));
    assert_eq!(node("Redis").status, Some(Status::Changed));
    assert_eq!(node("Mailgun").status, Some(Status::Removed));
    assert_eq!(
        node("RabbitMQ").age.as_ref().map(|a| a.chip.as_str()),
        Some("not committed")
    );
    assert_eq!(
        node("worker").age.as_ref().map(|a| a.chip.as_str()),
        Some("3 d")
    );
    assert_eq!(
        crate::architecture::since_label(v),
        "Since: 30 days ago · 4 changes"
    );
    // The demo's 90 days are not in its history.
    drop(s);
    store.set_arch_since(Since::DaysAgo(90));
    assert_eq!(
        store.state().active_architecture().unwrap().baseline,
        BaselineState::Unavailable(NO_COMMIT_THAT_OLD.to_owned())
    );
}

#[test]
fn the_demo_reads_a_removed_part_from_the_baselines_files() {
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
    store.set_arch_since(Since::DaysAgo(30));
    store.select_arch_element(Some(ElementId::external_product("mailgun")));
    store.load_arch_excerpt(0);
    let s = store.state();
    let Some(ExcerptState::Ready(x)) = s.active_architecture().unwrap().excerpts.get(&0) else {
        panic!("Mailgun's evidence is read from the baseline's files");
    };
    assert_eq!(x.path, "services/api/package.json");
    assert_eq!((x.cited_start, x.cited_lines), (15, 1));
    let cited = &x.lines[usize::try_from(x.cited_start - x.first_line).unwrap()];
    assert!(cited.contains("mailgun.js"), "{cited}");
    assert!(!x.lines.iter().any(|l| l.contains("sendgrid")));
}

/// What the changes look like on the Containers diagram of `w`: the Since label, the changes
/// list, the legend and its status counts.
fn changes_shown(
    w: &World,
) -> (
    String,
    Option<crate::architecture::ChangesList>,
    crate::architecture::ArchLegend,
    crate::architecture::StatusCounts,
) {
    w.store.set_arch_diagram(Diagram::Containers);
    w.ex.settle();
    let v = w.view();
    let layout = v.layout.clone().unwrap();
    (
        crate::architecture::since_label(&v),
        crate::architecture::changes_list(&v, DEMO_NOW),
        crate::architecture::arch_legend(&v, &layout, false),
        crate::architecture::status_counts(&layout),
    )
}

#[test]
fn flows_found_by_claude_change_no_count_and_no_list_but_save_still_sees_them() {
    use crate::architecture::{SavedState, saved_state};
    let w = world(|b| {
        history(b, &demo_baselines(DEMO_NOW));
        let mut d = crate::test_support::fake_discovery();
        d.saved = SavedFile::Present;
        d.saved_document = Some(Arc::new(ArchDocument::new(demo_model())));
        b.architecture.discoveries.insert(SHOP.to_owned(), Ok(d));
    });
    w.store.show_architecture();
    w.ex.settle();
    // A saved model is the default baseline; the demo's 30 days have its four changes.
    w.store.set_arch_since(Since::DaysAgo(30));
    w.ex.settle();
    let before = changes_shown(&w);
    assert_eq!(before.0, "Since: 30 days ago · 4 changes");
    assert_eq!(saved_state(&w.view()), SavedState::Same);

    w.store.set_arch_diagram(Diagram::Flows);
    w.ex.settle();
    w.store.find_flows();
    w.ex.settle();
    w.store.confirm_consent();
    w.ex.settle();
    let v = w.view();
    let flows = &v.model.as_deref().unwrap().flows;
    let checkout = ElementId::flow("checkout");
    assert!(
        flows
            .iter()
            .any(|f| f.id == checkout && f.origin == crate::architecture::Origin::Model),
        "the flows from Claude are shown"
    );
    let d = v.diff.as_deref().unwrap();
    assert_eq!(d.status_of(&checkout), Some(Status::Unchanged));

    let after = changes_shown(&w);
    assert_eq!(
        after, before,
        "no count, legend or row for a flow from Claude"
    );
    let list = after.1.unwrap();
    assert!(
        list.groups
            .iter()
            .flat_map(|g| &g.rows)
            .all(|r| r.id.kind() != crate::architecture::ElementKind::Flow),
        "{list:?}"
    );
    assert_eq!(
        saved_state(&w.view()),
        SavedState::Differs,
        "Save still lights up"
    );
}
