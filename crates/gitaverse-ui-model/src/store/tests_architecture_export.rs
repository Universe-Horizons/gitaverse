//! The Export dialog's "What changed since …" in the store (ui-spec.md section 9): what each
//! Since pins, the disabled check box, the base of the section (the view's baseline, or read),
//! the corrections on it, the remembered pin and its label, which never lacks its date in a
//! request, the link to the view's baseline, and the dialog's pair of request and state.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::architecture::{
    ArchBaseline, ArchBaselines, ArchCommit, ArchDiscovery, ArchDocument, ArchExportChanges,
    ArchExportRequest, ArchModel, ArchTag, ArchView, DAY_MS, EXPORT_CHANGES_DISABLED, ElementId,
    ExportChangesChoice, ExportChoice, ExportDialog, Override, PinnedBaseline, SavedFile, Since,
    demo_baseline, demo_model, export_changes_text, export_view_choice_text,
};
use crate::bridge::GitBridge;
use crate::demo::utc_millis;
use crate::state::{AppState, TabKind};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, FakeState, ManualExecutor, bridge_error};

const SHOP: &str = "/home/ana/code/shop";
const ART: &str = "/home/ana/art";
/// The commit "30 days ago" resolves to.
const OID: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
/// The commit of the tag `v1.2.0`.
const TAG_OID: &str = "b2c3d4e5f60718293a4b5c6d7e8f901234567890";
/// HEAD.
const HEAD_OID: &str = "c3d4e5f60718293a4b5c6d7e8f9012345678901a";
/// "Now": 10 Dec 2026, noon UTC.
const NOW: i64 = utc_millis(2026, 12, 10, 12, 0);
/// The date of [`OID`]: 9 Nov 2026, 23:30 UTC (already 10 Nov east of Greenwich).
const OID_TIME: i64 = utc_millis(2026, 11, 9, 23, 30);
/// What the remembered pin of [`OID`] reads once its date is known.
const LABEL: &str = "a1b2c3d, 9 Nov 2026";

struct World {
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

fn commit(oid: &str, time_ms: i64) -> ArchCommit {
    ArchCommit {
        oid: oid.to_owned(),
        time_ms,
        summary: "a commit".to_owned(),
    }
}

fn baseline(oid: &str, time_ms: i64) -> ArchBaseline {
    ArchBaseline {
        model: Arc::new(demo_baseline()),
        oid: oid.to_owned(),
        time_ms,
    }
}

/// HEAD, the commit 30 days back and, with `tagged`, the tag `v1.2.0`.
fn baselines(tagged: bool) -> ArchBaselines {
    ArchBaselines {
        head: Some(commit(HEAD_OID, NOW - DAY_MS / 24)),
        commits_ago: BTreeMap::new(),
        days_ago: [(30, commit(OID, OID_TIME))].into_iter().collect(),
        tags: if tagged {
            vec![ArchTag {
                name: "v1.2.0".to_owned(),
                commit: commit(TAG_OID, NOW - 12 * DAY_MS),
            }]
        } else {
            Vec::new()
        },
    }
}

/// The history of [`SHOP`]: HEAD's model is the shown one, every other commit (and the tag by
/// its name) the demo's baseline.
fn history(b: &mut FakeState, tagged: bool) {
    let a = &mut b.architecture;
    a.baselines.insert(SHOP.to_owned(), Ok(baselines(tagged)));
    a.at.insert(
        (SHOP.to_owned(), "HEAD".to_owned()),
        Ok(ArchBaseline {
            model: Arc::new(demo_model()),
            oid: HEAD_OID.to_owned(),
            time_ms: NOW - DAY_MS / 24,
        }),
    );
    let tag_time = NOW - 12 * DAY_MS;
    for (rev, oid, time) in [
        (OID, OID, OID_TIME),
        (TAG_OID, TAG_OID, tag_time),
        ("v1.2.0", TAG_OID, tag_time),
    ] {
        a.at.insert((SHOP.to_owned(), rev.to_owned()), Ok(baseline(oid, time)));
    }
}

/// A store with [`SHOP`] open and Architecture shown, its bridge scripted by `f`.
fn world(f: impl FnOnce(&mut FakeState)) -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(NOW).unwrap()),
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
    store.show_architecture();
    ex.settle();
    World { ex, store, bridge }
}

/// [`world`] with the history, tagged.
fn shop() -> World {
    world(|b| history(b, true))
}

/// [`world`] whose discovery holds `doc` as the saved document.
fn saved(doc: ArchDocument) -> World {
    world(|b| {
        history(b, true);
        b.architecture.discoveries.insert(
            SHOP.to_owned(),
            Ok(ArchDiscovery {
                model: Arc::new(demo_model()),
                saved: SavedFile::Present,
                saved_document: Some(Arc::new(doc)),
            }),
        );
    })
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn view(&self) -> ArchView {
        self.st().active_architecture().cloned().expect("a view")
    }

    fn since(&self, since: Since) {
        self.store.set_arch_since(since);
        self.ex.settle();
    }

    fn choice(&self) -> ExportChangesChoice {
        self.view().export_changes.expect("the dialog's choice")
    }

    fn request(&self) -> ArchExportRequest {
        self.view().export.expect("the dialog").0
    }

    fn dialog(&self) -> ExportDialog {
        self.view().export.expect("the dialog").1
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

    fn previews(&self) -> Vec<ArchExportRequest> {
        self.bridge
            .lock()
            .architecture
            .previews
            .iter()
            .map(|(_, r)| r.clone())
            .collect()
    }

    fn last_preview(&self) -> ArchExportRequest {
        self.previews().last().expect("a preview").clone()
    }

    fn open(&self) {
        self.store.open_arch_export();
        self.ex.settle();
    }

    /// Lets the last held `architecture_at` call answer.
    fn release_last_at(&self) {
        let held = self.bridge.lock().architecture.at_held.len();
        self.bridge.release_architecture_at(held - 1);
        self.ex.settle();
    }

    /// Opens the dialog, turns the section on, exports and returns the `since` written.
    fn export_with_changes(&self) -> String {
        self.open();
        self.store.toggle_arch_export_changes(true);
        self.ex.settle();
        assert!(matches!(self.dialog(), ExportDialog::Ready(_)));
        self.store.confirm_arch_export();
        self.ex.settle();
        let writes = self.bridge.lock().architecture.writes.clone();
        let (_, written) = writes.last().expect("a write").clone();
        written.changes.expect("the section").since
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "compared with the choice's optional pins"
)]
fn pin(rev: &str, label: &str) -> Option<PinnedBaseline> {
    Some(PinnedBaseline {
        rev: rev.to_owned(),
        label: label.to_owned(),
    })
}

fn base_with(overrides: &BTreeMap<ElementId, Override>) -> Arc<ArchModel> {
    Arc::new(gitaverse_arch_model::apply_overrides(&demo_baseline(), overrides).0)
}

// ------------------------------------------------------------------ what is pinned

#[test]
fn the_dialog_offers_the_tag_when_since_is_a_tag() {
    let w = shop();
    w.since(Since::Tag("v1.2.0".to_owned()));
    w.open();
    let c = w.choice();
    assert_eq!(c.pinned, pin("v1.2.0", "v1.2.0"));
    assert!(!c.on);
    assert_eq!(c.view_choice, None);
    assert_eq!(c.disabled, None);
    assert_eq!(export_changes_text(&c), "What changed since v1.2.0");
    // Off: the plan is the one without the section.
    assert_eq!(w.last_preview().changes, None);
}

#[test]
fn thirty_days_ago_pins_its_commit_with_the_date() {
    let w = shop();
    assert_eq!(w.view().since, Since::DaysAgo(30));
    w.open();
    let c = w.choice();
    assert_eq!(c.pinned, pin(OID, LABEL));
    assert_eq!(
        export_changes_text(&c),
        "What changed since a1b2c3d, 9 Nov 2026"
    );
}

#[test]
fn the_saved_model_and_nothing_offer_the_newest_tag() {
    let w = shop();
    w.since(Since::Nothing);
    w.open();
    assert_eq!(w.choice().pinned, pin("v1.2.0", "v1.2.0"));
    w.store.cancel_arch_export();
    let w = saved(ArchDocument::new(demo_model()));
    assert_eq!(w.view().since, Since::Saved);
    w.open();
    assert_eq!(w.choice().pinned, pin("v1.2.0", "v1.2.0"));
    assert!(!w.choice().on);
}

#[test]
fn the_check_box_is_disabled_on_a_folder_and_without_anything_to_pin() {
    let w = world(|b| history(b, false));
    w.since(Since::Nothing);
    w.open();
    let c = w.choice();
    assert_eq!(c.pinned, None);
    assert_eq!(c.disabled.as_deref(), Some(EXPORT_CHANGES_DISABLED));
    assert_eq!(export_changes_text(&c), "What changed");
    // Turning it on does nothing.
    let previews = w.previews().len();
    w.store.toggle_arch_export_changes(true);
    w.ex.settle();
    assert!(!w.choice().on);
    assert_eq!(w.previews().len(), previews);
    w.store.cancel_arch_export();

    w.bridge.lock().open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
    assert_eq!(w.ex.run(w.store.open_repository(ART)), Some(true));
    w.ex.settle();
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Folder);
    w.store.show_architecture();
    w.ex.settle();
    w.open();
    assert_eq!(
        w.choice(),
        ExportChangesChoice {
            pinned: None,
            on: false,
            view_choice: None,
            disabled: Some(EXPORT_CHANGES_DISABLED.to_owned()),
        }
    );
}

// ------------------------------------------------------------------ the base of the section

#[test]
fn on_with_the_views_baseline_previews_again_without_a_bridge_call_and_with_the_corrections() {
    let overrides: BTreeMap<ElementId, Override> = [(
        ElementId::container("services/api", "api"),
        Override {
            name: Some(Arc::from("gateway")),
            ..Override::default()
        },
    )]
    .into_iter()
    .collect();
    let mut doc = ArchDocument::new(demo_model());
    doc.overrides = overrides.clone();
    let w = saved(doc);
    w.since(Since::DaysAgo(30));
    w.open();
    let calls = w.at_calls();
    let previews = w.previews().len();
    w.store.toggle_arch_export_changes(true);
    w.ex.settle();
    assert_eq!(w.at_calls(), calls, "the view's baseline: no bridge call");
    assert_eq!(w.previews().len(), previews + 1, "previewed again");
    let changes = w.last_preview().changes.unwrap();
    assert_eq!(changes.since, LABEL);
    assert_eq!(changes.base, base_with(&overrides));
    assert_ne!(
        *changes.base,
        demo_baseline(),
        "the corrections are applied"
    );
    assert!(w.choice().on);
    assert!(matches!(w.dialog(), ExportDialog::Ready(_)));
    // Off again: without the section.
    w.store.toggle_arch_export_changes(false);
    w.ex.settle();
    assert_eq!(w.last_preview().changes, None);
    assert_eq!(w.request().changes, None);
}

#[test]
fn on_with_another_pin_reads_its_base_once() {
    let w = shop();
    w.since(Since::Nothing);
    w.open();
    let calls = w.at_calls().len();
    w.store.toggle_arch_export_changes(true);
    w.ex.settle();
    assert_eq!(w.at_calls()[calls..], ["v1.2.0".to_owned()]);
    assert_eq!(
        w.last_preview().changes,
        Some(ArchExportChanges {
            since: "v1.2.0".to_owned(),
            base: base_with(&BTreeMap::new()),
        })
    );
}

#[test]
fn a_base_that_cannot_be_read_is_the_dialogs_reason_and_turns_the_section_off() {
    let w = shop();
    w.bridge.lock().architecture.at.insert(
        (SHOP.to_owned(), "v1.2.0".to_owned()),
        Err(bridge_error(
            "NotFound",
            "v1.2.0 is not a revision of this repository.",
        )),
    );
    w.since(Since::Nothing);
    w.open();
    let previews = w.previews().len();
    w.store.toggle_arch_export_changes(true);
    w.ex.settle();
    assert_eq!(
        w.dialog(),
        ExportDialog::Failed("v1.2.0 is not a revision of this repository.".to_owned())
    );
    assert!(!w.choice().on);
    assert_eq!(w.previews().len(), previews, "no preview without its base");
    // A target previews again, without "What changed".
    w.store.set_arch_export(ArchExportRequest {
        choice: Some(ExportChoice::Readme),
        ..w.request()
    });
    w.ex.settle();
    assert_eq!(w.last_preview().changes, None);
}

// ------------------------------------------------------------------ the remembered pin

#[test]
fn confirm_remembers_the_pin_and_the_next_open_offers_it_on() {
    let w = shop();
    let since = w.export_with_changes();
    assert_eq!(since, LABEL);
    let v = w.view();
    assert_eq!(v.export, None);
    assert_eq!(v.export_changes, None);
    assert_eq!(v.export_prefs.changes_since.as_deref(), Some(OID));
    // The next Save keeps it.
    w.store.save_architecture();
    w.ex.settle();
    let saved = w.bridge.lock().architecture.saves[0].1.clone();
    assert_eq!(saved.export.changes_since.as_deref(), Some(OID));

    // Opened again as things are: on, with the same label, and nothing to read.
    let calls = w.at_calls();
    w.open();
    let c = w.choice();
    assert_eq!((c.pinned, c.on), (pin(OID, LABEL), true));
    assert_eq!(w.at_calls(), calls);
    assert_eq!(w.last_preview().changes.unwrap().since, since);
    w.store.cancel_arch_export();

    // Off, exported: forgotten.
    w.open();
    w.store.toggle_arch_export_changes(false);
    w.ex.settle();
    w.store.confirm_arch_export();
    w.ex.settle();
    assert_eq!(w.view().export_prefs.changes_since, None);
    w.open();
    assert!(!w.choice().on);
}

#[test]
fn a_remembered_commit_reads_its_base_and_waits_for_its_date_before_any_preview() {
    let w = shop();
    let first = w.export_with_changes();
    w.since(Since::Nothing);
    w.bridge.lock().architecture.hold_at = true;
    let calls = w.at_calls().len();
    let previews = w.previews().len();
    w.open();
    assert_eq!(w.at_calls()[calls..], [OID.to_owned()]);
    let c = w.choice();
    assert_eq!(
        c.pinned,
        pin(OID, "a1b2c3d"),
        "the seven characters until the base arrives"
    );
    assert!(c.on);
    assert_eq!(c.view_choice, pin("v1.2.0", "v1.2.0"));
    assert_eq!(export_changes_text(&c), "What changed since a1b2c3d");
    assert_eq!(w.dialog(), ExportDialog::Preparing);
    assert_eq!(
        w.previews().len(),
        previews,
        "no preview while the label lacks its date"
    );
    // A change of target meanwhile does not preview either; it reads the base again.
    w.store.set_arch_export(ArchExportRequest {
        choice: Some(ExportChoice::Docs),
        ..ArchExportRequest::default()
    });
    w.ex.settle();
    assert_eq!(w.previews().len(), previews);
    w.release_last_at();
    assert_eq!(w.choice().pinned, pin(OID, LABEL));
    assert_eq!(w.previews().len(), previews + 1);
    let last = w.last_preview();
    assert_eq!(last.choice, Some(ExportChoice::Docs));
    assert_eq!(
        last.changes.unwrap().since.as_bytes(),
        first.as_bytes(),
        "the same heading as the export before"
    );
    assert!(matches!(w.dialog(), ExportDialog::Ready(_)));
}

#[test]
fn a_store_built_anew_from_the_saved_document_writes_the_same_heading() {
    let w = shop();
    let first = w.export_with_changes();
    w.store.save_architecture();
    w.ex.settle();
    let doc = w.bridge.lock().architecture.saves[0].1.clone();
    assert_eq!(doc.export.changes_since.as_deref(), Some(OID));

    let again = saved(doc);
    assert_eq!(again.view().since, Since::Saved);
    again.bridge.lock().architecture.hold_at = true;
    let calls = again.at_calls().len();
    again.open();
    assert_eq!(again.at_calls()[calls..], [OID.to_owned()]);
    let c = again.choice();
    assert_eq!((c.pinned, c.on), (pin(OID, "a1b2c3d"), true));
    assert_eq!(again.previews(), Vec::new());
    again.release_last_at();
    assert_eq!(again.choice().pinned, pin(OID, LABEL));
    assert_eq!(
        again.last_preview().changes.unwrap().since.as_bytes(),
        first.as_bytes()
    );
}

// ------------------------------------------------------------------ the dialog's state

#[test]
fn export_stays_the_pair_and_the_choice_goes_with_the_dialog() {
    let w = shop();
    w.open();
    let (request, dialog): (ArchExportRequest, ExportDialog) = w.view().export.unwrap();
    assert_eq!(request.changes, None);
    assert!(matches!(dialog, ExportDialog::Ready(_)));
    assert!(w.view().export_changes.is_some());
    w.store.cancel_arch_export();
    assert_eq!(w.view().export, None);
    assert_eq!(w.view().export_changes, None);
    w.open();
    w.store.close_modal();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.view().export, None);
    assert_eq!(w.view().export_changes, None);
}

#[test]
fn a_request_without_changes_keeps_the_section_on() {
    let w = shop();
    w.open();
    w.store.toggle_arch_export_changes(true);
    w.ex.settle();
    let built = w.request().changes.unwrap();
    let previews = w.previews().len();
    w.store.set_arch_export(ArchExportRequest {
        choice: Some(ExportChoice::Readme),
        changes: None,
        ..ArchExportRequest::default()
    });
    w.ex.settle();
    assert!(w.choice().on);
    assert_eq!(w.previews().len(), previews + 1);
    let last = w.last_preview();
    assert_eq!(last.changes.as_ref(), Some(&built));
    assert_eq!(last.choice, Some(ExportChoice::Readme));
    // A request with other changes cannot slip its own in either.
    w.store.set_arch_export(ArchExportRequest {
        changes: Some(ArchExportChanges {
            since: "30 days ago".to_owned(),
            base: Arc::new(ArchModel::default()),
        }),
        ..ArchExportRequest::default()
    });
    w.ex.settle();
    assert_eq!(w.last_preview().changes.as_ref(), Some(&built));
}

#[test]
fn the_link_switches_to_the_views_baseline() {
    let w = shop();
    w.export_with_changes();
    w.since(Since::Tag("v1.2.0".to_owned()));
    w.bridge.lock().architecture.hold_at = true;
    w.open();
    let c = w.choice();
    assert_eq!(c.pinned, pin(OID, "a1b2c3d"));
    let view = c.view_choice.unwrap();
    assert_eq!(export_view_choice_text(&view), "Use the view's: v1.2.0");
    let calls = w.at_calls().len();
    w.store.use_view_baseline_for_export();
    w.ex.settle();
    let c = w.choice();
    assert_eq!(c.pinned, pin("v1.2.0", "v1.2.0"));
    assert!(c.on);
    assert_eq!(c.view_choice, None);
    assert_eq!(w.at_calls().len(), calls, "the view's baseline is at hand");
    assert_eq!(w.last_preview().changes.unwrap().since, "v1.2.0");
    assert!(matches!(w.dialog(), ExportDialog::Ready(_)));
    w.store.confirm_arch_export();
    w.ex.settle();
    assert_eq!(
        w.view().export_prefs.changes_since.as_deref(),
        Some("v1.2.0")
    );
    assert_eq!(w.st().modal, None);
}
