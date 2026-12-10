//! "Export architecture diagrams" (Rust addition, F-198; ui-spec.md section 9), with a real
//! repository behind the fake bridge: the plan's files and preview, a chip for every kind of
//! the model, choosing another target or section (which previews again), another file with its
//! path, nothing to write, a failure that keeps the dialog open, writing, Export, Escape, Tab
//! kept inside the dialog, and "What changed since …": disabled with its tooltip, turned on
//! (kept by the other choices) and the link to the view's baseline.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ui_model::Modal;
use gitaverse_ui_model::architecture::{
    ArchBaseline, ArchBaselines, ArchCommit, ArchTag, EXPORT_CHANGES_DISABLED, ExportChange,
    ExportChangesChoice, ExportChoice, ExportDialog, Since, demo_baseline, export_changes_text,
    export_file_text, export_kinds, export_view_choice_text,
};
use gitaverse_ui_model::test_support::{FakeBridge, bridge_error, fake_export_plan};
use gitaverse_ui_overlays::dialog_title;
use gitaverse_ui_overlays::modals::{CHANGES_ID, OTHER_FILE_DEFAULT, VIEW_CHOICE_ID, tone_key};
use gpui::TestAppContext;

use support::{Win, open};

const SHOP: &str = "/home/ana/code/shop";

/// The repository `shop` with its Architecture shown and the Export dialog open on the fake
/// bridge's plan.
fn export(cx: &mut TestAppContext) -> Win<'_> {
    export_with(cx, FakeBridge::new())
}

fn export_with(cx: &mut TestAppContext, bridge: std::sync::Arc<FakeBridge>) -> Win<'_> {
    let mut w = open(cx, Some(bridge));
    w.click(&format!("repo-row-{SHOP}"));
    w.store.show_architecture();
    w.settle();
    assert!(w.st().active_architecture().unwrap().model.is_some());
    w.store.open_arch_export();
    w.settle();
    assert_eq!(w.st().modal, Some(Modal::ArchExport));
    w
}

fn bridge<'a>(w: &'a Win<'_>) -> &'a FakeBridge {
    w.bridge.as_deref().unwrap()
}

/// How many exports the bridge was asked to write.
fn writes(w: &Win<'_>) -> usize {
    bridge(w).lock().architecture.writes.len()
}

/// The dialog's state in the store.
fn dialog_state(w: &Win<'_>) -> Option<ExportDialog> {
    w.st()
        .active_architecture()
        .and_then(|v| v.export.clone())
        .map(|(_, state)| state)
}

/// The requests the bridge was asked to preview.
fn previews(w: &Win<'_>) -> Vec<gitaverse_ui_model::architecture::ArchExportRequest> {
    bridge(w)
        .lock()
        .architecture
        .previews
        .iter()
        .map(|(_, r)| r.clone())
        .collect()
}

#[gpui::test]
fn the_dialog_shows_the_plans_files_its_preview_and_a_chip_for_every_kind(cx: &mut TestAppContext) {
    let mut w = export(cx);
    assert!(w.has("dialog-arch-export"));
    assert_eq!(
        dialog_title(&w.st()).as_deref(),
        Some("Export architecture diagrams")
    );
    assert!(matches!(dialog_state(&w), Some(ExportDialog::Ready(_))));
    for f in &fake_export_plan().files {
        let selector = format!("arch-file-{}:{}", f.path, export_file_text(f));
        assert!(w.has(&selector), "{selector}");
    }
    assert!(w.has("arch-export-preview"));
    // The README's size recommends docs/architecture.md, chosen since nothing else is.
    assert!(w.has("choice-arch-target-docs"));
    assert!(w.has("choice-arch-target-readme"));
    assert!(w.has("choice-arch-target-other"));
    // "Colours": one chip per kind of the model, nothing else.
    let model = w.st().active_architecture().unwrap().model.clone().unwrap();
    let kinds = export_kinds(&model);
    assert!(
        kinds.len() >= 9,
        "the demo model holds every kind: {kinds:?}"
    );
    for tone in &kinds {
        let selector = format!("arch-colour-{}", tone_key(*tone));
        assert!(w.has(&selector), "{selector}");
    }
    assert!(!w.has("arch-colour-neutral"));
    assert!(w.has("check-arch-section-context") && w.has("check-arch-section-evidence"));
    assert!(w.has("button-arch-export-confirm") && w.has("button-arch-export-cancel"));
    // Nothing was written by opening it.
    assert_eq!(writes(&w), 0);
    assert_eq!(previews(&w).len(), 1);
}

#[gpui::test]
fn choosing_another_target_or_section_previews_again(cx: &mut TestAppContext) {
    let mut w = export(cx);
    w.click("choice-arch-target-readme");
    let asked = previews(&w);
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].choice, Some(ExportChoice::Readme));
    assert!(matches!(dialog_state(&w), Some(ExportDialog::Ready(_))));
    // The chosen target again asks for nothing.
    w.click("choice-arch-target-readme");
    assert_eq!(previews(&w).len(), 2);
    w.click("check-arch-section-evidence");
    let asked = previews(&w);
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[2].choice, Some(ExportChoice::Readme));
    assert!(!asked[2].sections.evidence);
    assert!(asked[2].sections.context);
}

#[gpui::test]
fn another_file_previews_the_path_typed_in_its_field(cx: &mut TestAppContext) {
    let mut w = export(cx);
    // The path field shows only while "Another file…" is chosen.
    assert!(!w.has("arch-path-field"));
    w.click("choice-arch-target-other");
    assert_eq!(
        previews(&w).last().unwrap().choice,
        Some(ExportChoice::Other(OTHER_FILE_DEFAULT.to_owned()))
    );
    assert!(w.has("arch-path-field"));
    let path = w.field("arch-path");
    assert_eq!(w.value(&path), OTHER_FILE_DEFAULT);
    w.type_into(&path, "docs/design/system.md");
    // Typing alone previews nothing; Enter does.
    assert_eq!(previews(&w).len(), 2);
    w.keys("enter");
    assert_eq!(
        previews(&w).last().unwrap().choice,
        Some(ExportChoice::Other("docs/design/system.md".to_owned()))
    );
    assert_eq!(
        w.st().modal,
        Some(Modal::ArchExport),
        "Enter does not export"
    );
    assert_eq!(writes(&w), 0);
}

#[gpui::test]
fn nothing_to_write_disables_export(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    let mut plan = fake_export_plan();
    for f in &mut plan.files {
        f.change = ExportChange::Unchanged;
    }
    bridge.lock().architecture.preview_result = Ok(plan);
    let mut w = export_with(cx, bridge);
    assert!(w.has("arch-export-nothing"));
    w.click("button-arch-export-confirm");
    assert_eq!(writes(&w), 0);
    assert_eq!(w.st().modal, Some(Modal::ArchExport));
}

#[gpui::test]
fn a_failure_keeps_the_dialog_open_with_its_reason(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().architecture.write_result = Err(bridge_error(
        "WouldLeaveFolder",
        "docs is a link to a folder outside this repository. Nothing was written.",
    ));
    let mut w = export_with(cx, bridge);
    w.click("button-arch-export-confirm");
    assert_eq!(writes(&w), 1);
    assert_eq!(w.st().modal, Some(Modal::ArchExport));
    assert!(matches!(dialog_state(&w), Some(ExportDialog::Failed(_))));
    assert!(w.has(
        "arch-export-error:docs is a link to a folder outside this repository. Nothing was written."
    ));
    // No plan: Export does nothing; choosing a target asks for one again.
    w.click("button-arch-export-confirm");
    assert_eq!(writes(&w), 1);
    w.click("choice-arch-target-readme");
    assert!(matches!(dialog_state(&w), Some(ExportDialog::Ready(_))));
}

#[gpui::test]
fn while_writing_both_buttons_are_disabled(cx: &mut TestAppContext) {
    let mut w = export(cx);
    let key = w.st().architecture_key().unwrap();
    w.set(|s| {
        let v = s.architecture.views.get_mut(&key).unwrap();
        let request = v.export.clone().unwrap().0;
        v.export = Some((request, ExportDialog::Writing));
    });
    assert!(w.has("arch-export-waiting:Writing…"));
    w.click("button-arch-export-cancel");
    w.click("button-arch-export-confirm");
    assert_eq!(w.st().modal, Some(Modal::ArchExport));
    assert_eq!(dialog_state(&w), Some(ExportDialog::Writing));
    assert_eq!(writes(&w), 0);
}

#[gpui::test]
fn export_writes_the_plan_and_closes(cx: &mut TestAppContext) {
    let mut w = export(cx);
    w.click("button-arch-export-confirm");
    let writes = bridge(&w).lock().architecture.writes.clone();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, SHOP);
    assert_eq!(w.st().modal, None);
    assert!(w.st().active_architecture().unwrap().export.is_none());
    assert!(
        w.toasts()
            .contains(&"Exported docs/architecture.md and README.md".to_owned()),
        "{:?}",
        w.toasts()
    );
}

#[gpui::test]
fn cancel_and_escape_close_it_and_write_nothing(cx: &mut TestAppContext) {
    let mut w = export(cx);
    w.click("button-arch-export-cancel");
    assert_eq!(w.st().modal, None);
    assert!(w.st().active_architecture().unwrap().export.is_none());
    w.store.open_arch_export();
    w.settle();
    assert!(w.has("dialog-arch-export"));
    w.keys("escape");
    assert_eq!(w.st().modal, None);
    assert!(w.st().active_architecture().unwrap().export.is_none());
    assert!(
        w.st().architecture_shown(),
        "Escape leaves Architecture shown"
    );
    assert_eq!(writes(&w), 0);
}

#[gpui::test]
fn tab_and_shift_tab_stay_inside_the_dialog(cx: &mut TestAppContext) {
    let mut w = export(cx);
    let modals = w.modals();
    let dialog = modals.read_with(w.window, gpui::Focusable::focus_handle);
    let background = w.root.read_with(w.window, |r, _| r.background.clone());
    // Three targets, seven sections, Cancel and Export, and more: twice round.
    for key in ["tab", "shift-tab"] {
        for i in 0..14 {
            w.keys(key);
            let (outside, inside) = w.window.update(|window, cx| {
                (
                    background.is_focused(window),
                    dialog.contains_focused(window, cx) && !dialog.is_focused(window),
                )
            });
            assert!(!outside && inside, "{key} #{} left the dialog", i + 1);
        }
    }
}

// ------------------------------------------------------------------ what changed

/// A whole commit id of the fake history.
fn oid(n: u8) -> String {
    format!("{n:02x}").repeat(20)
}

/// A bridge whose repository has the tags `v2` (newest) and `v1`, each readable by its name
/// and its commit.
fn tagged() -> std::sync::Arc<FakeBridge> {
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        let a = &mut b.architecture;
        let mut tags = Vec::new();
        for (n, name) in [(2, "v2"), (1, "v1")] {
            let commit = ArchCommit {
                oid: oid(n),
                time_ms: 1_000_000 * i64::from(n),
                summary: format!("Release {name}"),
            };
            for rev in [name.to_owned(), commit.oid.clone()] {
                a.at.insert(
                    (SHOP.to_owned(), rev),
                    Ok(ArchBaseline {
                        model: std::sync::Arc::new(demo_baseline()),
                        oid: commit.oid.clone(),
                        time_ms: commit.time_ms,
                    }),
                );
            }
            tags.push(ArchTag {
                name: name.to_owned(),
                commit,
            });
        }
        a.baselines.insert(
            SHOP.to_owned(),
            Ok(ArchBaselines {
                tags,
                ..ArchBaselines::default()
            }),
        );
    }
    bridge
}

/// The dialog's choice of "What changed".
fn changes_choice(w: &Win<'_>) -> ExportChangesChoice {
    w.st()
        .active_architecture()
        .and_then(|v| v.export_changes.clone())
        .expect("the dialog's choice")
}

#[gpui::test]
fn what_changed_is_disabled_with_its_tooltip_when_nothing_can_be_pinned(cx: &mut TestAppContext) {
    let mut w = export(cx);
    let check = format!("check-{CHANGES_ID}");
    assert!(w.has(&check));
    assert!(w.has(&format!("arch-changes-disabled:{EXPORT_CHANGES_DISABLED}")));
    assert!(!w.has(&format!("button-{VIEW_CHOICE_ID}")));
    // Hovering it shows the tooltip after its delay.
    assert!(!w.has("tooltip"));
    let center = w.bounds(&check).center();
    w.window
        .simulate_mouse_move(center, None, gpui::Modifiers::none());
    w.window
        .executor()
        .advance_clock(gitaverse_ui_theme::widgets::TOOLTIP_DELAY);
    w.settle();
    assert!(w.has("tooltip"));
    w.click(&check);
    assert!(!changes_choice(&w).on);
    assert_eq!(
        previews(&w).len(),
        1,
        "a disabled check box asks for nothing"
    );
}

#[gpui::test]
fn what_changed_turns_on_with_the_newest_tag_and_choosing_a_section_keeps_it(
    cx: &mut TestAppContext,
) {
    let mut w = export_with(cx, tagged());
    let check = format!("check-{CHANGES_ID}");
    assert!(w.has(&check));
    assert!(!w.has(&format!("arch-changes-disabled:{EXPORT_CHANGES_DISABLED}")));
    assert_eq!(
        export_changes_text(&changes_choice(&w)),
        "What changed since v2"
    );
    assert_eq!(previews(&w).last().unwrap().changes, None);
    w.click(&check);
    assert!(changes_choice(&w).on);
    let on = previews(&w).last().unwrap().clone();
    assert_eq!(on.changes.as_ref().unwrap().since, "v2");
    assert!(matches!(dialog_state(&w), Some(ExportDialog::Ready(_))));
    // A target and a section keep the section of what changed.
    w.click("choice-arch-target-readme");
    w.click("check-arch-section-evidence");
    let last = previews(&w).last().unwrap().clone();
    assert_eq!(last.choice, Some(ExportChoice::Readme));
    assert!(!last.sections.evidence);
    assert_eq!(last.changes, on.changes);
    // Off again.
    w.click(&check);
    assert!(!changes_choice(&w).on);
    assert_eq!(previews(&w).last().unwrap().changes, None);
}

#[gpui::test]
fn the_link_uses_the_views_baseline_once_since_has_moved_on(cx: &mut TestAppContext) {
    let mut w = export_with(cx, tagged());
    w.click(&format!("check-{CHANGES_ID}"));
    w.click("button-arch-export-confirm");
    assert_eq!(w.st().modal, None);
    w.store.set_arch_since(Since::Tag("v1".to_owned()));
    w.settle();
    w.store.open_arch_export();
    w.settle();
    let c = changes_choice(&w);
    assert!(c.on);
    assert_eq!(export_changes_text(&c), "What changed since v2");
    let link = format!("button-{VIEW_CHOICE_ID}");
    assert!(w.has(&link));
    assert_eq!(
        export_view_choice_text(c.view_choice.as_ref().unwrap()),
        "Use the view's: v1"
    );
    w.click(&link);
    let c = changes_choice(&w);
    assert_eq!(export_changes_text(&c), "What changed since v1");
    assert_eq!(c.view_choice, None);
    assert!(!w.has(&link));
    assert_eq!(
        previews(&w).last().unwrap().changes.as_ref().unwrap().since,
        "v1"
    );
}
