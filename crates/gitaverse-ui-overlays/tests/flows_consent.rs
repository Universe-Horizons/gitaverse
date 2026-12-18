//! The consent dialog for flows (Rust addition, F-200; ADR-0009), with a real repository behind
//! the fake bridge: the same dialog as "Analyse with Claude", titled "Send these lines to
//! Claude?", each file with the line ranges that go, the same facts; it opens with the exact
//! prompt shown (local); unchecking a file prepares again and shows the new prompt; Hide prompt
//! closes it; Send confirms; Escape sends nothing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty
)]

mod support;

use gitaverse_ui_model::architecture::{Diagram, FlowsStatus};
use gitaverse_ui_model::consent::{ConsentPurpose, consent_request};
use gitaverse_ui_model::test_support::FakeBridge;
use gitaverse_ui_model::{AppState, Modal};
use gitaverse_ui_overlays::dialog_title;
use gitaverse_ui_overlays::modals::FLOWS_CONSENT_TITLE;
use gpui::TestAppContext;

use support::{Win, open};

const SHOP: &str = "/home/ana/code/shop";
const ORDERS: &str = "services/api/src/routes/orders.ts";
const WORKER: &str = "services/worker/src/index.ts";

/// `shop` on its Flows tab, with the flows consent dialog open.
fn asking(cx: &mut TestAppContext) -> Win<'_> {
    let mut w = open(cx, Some(FakeBridge::new()));
    w.click(&format!("repo-row-{SHOP}"));
    w.store.show_architecture();
    w.settle();
    w.store.set_arch_diagram(Diagram::Flows);
    w.store.find_flows();
    w.settle();
    assert_eq!(w.st().modal, Some(Modal::FlowsConsent));
    w
}

fn bridge<'a>(w: &'a Win<'_>) -> &'a FakeBridge {
    w.bridge.as_deref().unwrap()
}

fn runs(w: &Win<'_>) -> Vec<(String, bool)> {
    bridge(w).lock().architecture.flows.runs.clone()
}

fn flows_status(s: &AppState) -> FlowsStatus {
    s.active_architecture().unwrap().flows.status.clone()
}

#[gpui::test]
fn the_dialog_for_flows_shows_its_title_the_files_with_their_ranges_and_the_facts(
    cx: &mut TestAppContext,
) {
    let mut w = asking(cx);
    assert!(w.has("dialog-flows-consent"));
    assert!(!w.has("dialog-analysis-consent"));
    assert_eq!(dialog_title(&w.st()).as_deref(), Some(FLOWS_CONSENT_TITLE));
    assert_eq!(FLOWS_CONSENT_TITLE, "Send these lines to Claude?");
    // The dialog reads the request: its files with the line ranges of their windows.
    let request = consent_request(&w.st()).unwrap();
    assert_eq!(request.purpose, ConsentPurpose::Flows);
    let labels: Vec<String> = request
        .files
        .iter()
        .map(gitaverse_ui_model::consent::ConsentFile::label)
        .collect();
    assert_eq!(
        labels,
        [
            format!("{ORDERS} · lines 5-8, 10-17 · about 260 tokens"),
            format!("{WORKER} · line 5 · about 90 tokens"),
        ]
    );
    assert!(w.has("check-consent-file-0"));
    assert!(w.has("check-consent-file-1"));
    let facts: Vec<String> = request
        .facts
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect();
    assert!(facts[0].starts_with("Sent with: Sent to the Anthropic API"));
    assert_eq!(facts[1], "Model: claude-opus-5-5");
    assert_eq!(
        facts[3],
        "Files sent: 2 (6.2 KiB of numbered lines around what was found)"
    );
    assert_eq!(facts[6], "Cost: $0.052 to $0.270 (estimate)");
    // Send, not Analyse; the never-sent file is listed.
    assert!(w.has("button-consent-send"));
    assert!(!w.has("button-consent-analyse"));
    // The exact prompt is shown at once: Hide prompt, not Preview exact prompt.
    assert!(
        request.preview.is_some(),
        "the dialog opens with the prompt"
    );
    assert!(w.has("button-consent-preview-close"));
    assert!(!w.has("button-consent-preview-open"));
    assert!(w.has("button-dialog-cancel"));
    assert_eq!(&*request.excluded[0].path, ".env.example");
    assert!(runs(&w).is_empty(), "nothing is sent before Send");
}

#[gpui::test]
fn unchecking_a_file_prepares_again_and_preview_is_local(cx: &mut TestAppContext) {
    let mut w = asking(cx);
    w.click("check-consent-file-1");
    let prepares = bridge(&w).lock().architecture.flows.prepares.clone();
    assert_eq!(prepares.len(), 2);
    assert_eq!(prepares.last().unwrap().1, [WORKER]);
    assert_eq!(consent_request(&w.st()).unwrap().files.len(), 1);
    assert!(!w.has("check-consent-file-1"));
    // The new plan's prompt is shown in place of the old one.
    assert!(
        w.st()
            .active_architecture()
            .unwrap()
            .flows
            .preview
            .is_some()
    );
    assert!(w.has("button-consent-preview-close"));
    w.click("button-consent-preview-close");
    assert!(w.has("button-consent-preview-open"));
    w.click("button-consent-preview-open");
    assert!(w.has("button-consent-preview-close"));
    let previews = bridge(&w).lock().architecture.flows.previews.clone();
    assert_eq!(
        previews.len(),
        3,
        "the first plan, the new plan, the button"
    );
    assert!(runs(&w).is_empty(), "the preview sends nothing");
    assert!(
        bridge(&w).lock().analysis.calls.is_empty(),
        "the analysis is untouched"
    );
}

#[gpui::test]
fn send_confirms_and_the_flows_are_ready(cx: &mut TestAppContext) {
    let mut w = asking(cx);
    w.click("button-consent-send");
    assert_eq!(runs(&w), [("f1a2b3".to_owned(), true)]);
    assert!(!w.has("dialog-flows-consent"));
    assert_eq!(w.st().modal, None);
    assert!(matches!(flows_status(&w.st()), FlowsStatus::Ready(_)));
}

#[gpui::test]
fn escape_and_cancel_send_nothing(cx: &mut TestAppContext) {
    let mut w = asking(cx);
    w.keys("escape");
    assert_eq!(w.st().modal, None);
    assert_eq!(flows_status(&w.st()), FlowsStatus::Idle);
    w.store.find_flows();
    w.settle();
    assert!(w.has("dialog-flows-consent"));
    w.click("button-dialog-cancel");
    assert_eq!(w.st().modal, None);
    assert_eq!(flows_status(&w.st()), FlowsStatus::Idle);
    assert!(runs(&w).is_empty());
}
