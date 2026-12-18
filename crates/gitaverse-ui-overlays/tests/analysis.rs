//! "Analyse with Claude" dialogs (Rust addition, ADR-0007), with a real repository behind the
//! fake bridge: consent (the facts, unchecking a file, the read-only prompt preview, Analyse,
//! Escape), and the settings dialog: the backend choice, the Claude Code CLI's status (checked
//! on opening and on "Check"), and the API key field (shown only for the API key backend),
//! whose key goes to the bridge and never into the state.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ui_model::analysis::KeyBackend;
use gitaverse_ui_model::test_support::{FakeBridge, fake_plan};
use gitaverse_ui_model::{AnalysisStatus, Modal};
use gitaverse_ui_overlays::dialog_title;
use gitaverse_ui_overlays::modals::{CONSENT_TITLE, SETTINGS_TITLE, consent_facts};
use gpui::TestAppContext;

use support::{Win, open};

const SHOP: &str = "/home/ana/code/shop";

fn shop(cx: &mut TestAppContext) -> Win<'_> {
    let mut w = open(cx, Some(FakeBridge::new()));
    w.click(&format!("repo-row-{SHOP}"));
    w.store.select_wip();
    w.settle();
    w
}

fn bridge<'a>(w: &'a Win<'_>) -> &'a FakeBridge {
    w.bridge.as_deref().unwrap()
}

#[gpui::test]
fn consent_shows_what_goes_and_sends_only_after_analyse(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.analyse();
    w.settle();
    assert!(w.has("dialog-analysis-consent"));
    assert_eq!(dialog_title(&w.st()).as_deref(), Some(CONSENT_TITLE));
    assert_eq!(bridge(&w).lock().analysis.runs.len(), 0);
    // Unchecking a file prepares again without it.
    w.click("check-consent-file-1");
    let prepares = bridge(&w).lock().analysis.prepares.clone();
    assert_eq!(prepares.last().unwrap().1, ["README.md"]);
    let AnalysisStatus::Consent(plan) = &w.st().analysis.status else {
        panic!("still asking");
    };
    assert_eq!(plan.included.len(), 1);
    // The prompt preview is local and read-only.
    w.click("button-consent-preview-open");
    assert!(w.st().analysis.preview.is_some());
    assert!(w.has("button-consent-preview-close"));
    assert_eq!(bridge(&w).lock().analysis.runs.len(), 0);
    w.click("button-consent-analyse");
    assert_eq!(bridge(&w).lock().analysis.runs.len(), 1);
    assert!(bridge(&w).lock().analysis.runs[0].1, "consent accepted");
    assert!(!w.has("dialog-analysis-consent"));
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Ready(_)));
}

#[gpui::test]
fn the_analysis_dialog_keeps_its_title_and_its_analyse_button(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.analyse();
    w.settle();
    assert_eq!(w.st().modal, Some(Modal::AnalysisConsent));
    assert_eq!(
        dialog_title(&w.st()).as_deref(),
        Some("Send this change to Claude?")
    );
    assert!(w.has("button-consent-analyse"));
    assert!(!w.has("button-consent-send"), "Send is the flows dialog's");
    assert!(!w.has("dialog-flows-consent"));
}

#[gpui::test]
fn escape_cancels_consent_and_sends_nothing(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.analyse();
    w.settle();
    assert!(w.has("dialog-analysis-consent"));
    w.keys("escape");
    assert_eq!(w.st().modal, None);
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Idle));
    assert_eq!(bridge(&w).lock().analysis.runs.len(), 0);
}

#[gpui::test]
fn the_consent_facts_state_tokens_and_cost_as_estimates() {
    let plan = fake_plan(
        gitaverse_ui_model::analysis::AnalysisTarget::Commit("abc".into()),
        gitaverse_ui_model::analysis::ConsentAsk::default(),
        "claude-opus-5-5",
    );
    let facts = consent_facts(&plan);
    let text: Vec<String> = facts.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    assert!(text[0].starts_with("Sent with: Sent to the Anthropic API"));
    assert_eq!(text[1], "Model: claude-opus-5-5");
    assert!(text[4].ends_with("(estimate)"));
    assert!(text[5].contains("thinking included"));
    assert_eq!(text[6], "Cost: $0.071 to $0.331 (estimate)");
    let mut cli = plan.clone();
    cli.backend = gitaverse_ui_model::analysis::Backend::ClaudeCode;
    cli.budget_usd = Some(0.5);
    cli.key = None;
    let text: Vec<String> = consent_facts(&cli)
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect();
    assert!(text[0].contains("Claude Code"), "{}", text[0]);
    assert!(text[0].contains("$0.500"), "the spending cap: {}", text[0]);
    assert!(text[0].contains("subscription"));
    assert_eq!(text[6], "Cost: $0.071 to $0.331 (local estimate)");
}

#[gpui::test]
fn settings_default_to_claude_code_show_its_status_and_hide_the_key(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.open_analysis_settings();
    w.settle();
    assert!(w.has("seg-backend-claude-code"));
    let calls = bridge(&w).lock().analysis.calls.clone();
    assert_eq!(
        calls.iter().filter(|c| **c == "cliStatus").count(),
        1,
        "checked once on opening: {calls:?}"
    );
    assert!(w.st().analysis.cli_status.ready());
    assert!(
        !w.has("button-analysis-key-save"),
        "no key field for Claude Code"
    );
    bridge(&w).lock().analysis.cli_status = Some(gitaverse_ui_model::analysis::CliStatus::NotFound);
    w.click("button-analysis-cli-check");
    let calls = bridge(&w).lock().analysis.calls.clone();
    assert_eq!(calls.iter().filter(|c| **c == "cliStatus").count(), 2);
    assert_eq!(
        w.st().analysis.cli_status,
        gitaverse_ui_model::analysis::CliStatus::NotFound
    );
    assert!(
        w.st()
            .analysis
            .cli_status
            .describe()
            .contains("Claude Code CLI not found")
    );
    w.click("seg-backend-api-key");
    assert!(
        w.has("button-analysis-key-save"),
        "the key field for the API key backend"
    );
    assert!(!w.has("button-analysis-cli-check"));
    let changes = bridge(&w).lock().analysis.changes.clone();
    assert_eq!(
        changes,
        [
            gitaverse_ui_model::analysis::AnalysisSettingChange::Backend(
                gitaverse_ui_model::analysis::Backend::ApiKey
            )
        ]
    );
}

#[gpui::test]
fn the_api_key_goes_to_the_bridge_and_the_field_is_emptied(cx: &mut TestAppContext) {
    const SENTINEL: &str = "sk-ant-sentinel-dialog-00000000000000000000";
    let mut w = shop(cx);
    w.store.open_analysis_settings();
    w.settle();
    assert!(w.has("dialog-analysis-settings"));
    assert_eq!(dialog_title(&w.st()).as_deref(), Some(SETTINGS_TITLE));
    w.click("seg-backend-api-key");
    let modals = w.modals();
    let key = modals
        .read_with(w.window, |m, _| m.analysis_key_field())
        .expect("the key field");
    w.type_into(&key, SENTINEL);
    // While typed, the key is only in the dialog's masked field.
    assert!(!format!("{:?}", w.st()).contains(SENTINEL));
    w.click("button-analysis-key-save");
    assert!(bridge(&w).lock().analysis.key_set);
    assert_eq!(w.value(&key), "", "the draft is emptied after Save");
    let s = w.st();
    assert!(s.analysis.key_saved);
    assert!(!format!("{s:?}").contains(SENTINEL));
    assert!(!format!("{:?}", bridge(&w).lock().clone()).contains(SENTINEL));
}

#[gpui::test]
fn save_is_off_without_a_keychain(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    bridge(&w).lock().analysis.key_status = Some(gitaverse_ui_model::analysis::KeyStatus {
        source: gitaverse_ui_model::analysis::KeySource::None,
        backend: KeyBackend::Unavailable("no Secret Service".into()),
    });
    w.store.open_analysis_settings();
    w.settle();
    w.click("seg-backend-api-key");
    let modals = w.modals();
    let key = modals
        .read_with(w.window, |m, _| m.analysis_key_field())
        .unwrap();
    w.type_into(&key, "sk-ant-x");
    w.click("button-analysis-key-save");
    assert!(
        !bridge(&w).lock().analysis.key_set,
        "disabled: nothing stored"
    );
}

#[gpui::test]
fn settings_save_effort_and_switches(cx: &mut TestAppContext) {
    let mut w = shop(cx);
    w.store.open_analysis_settings();
    w.settle();
    w.click("seg-effort-high");
    w.click("check-analysis-enabled-repo");
    let changes = bridge(&w).lock().analysis.changes.clone();
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert_eq!(
        w.st().analysis.settings.as_ref().unwrap().enabled_repo,
        Some(false)
    );
    w.keys("escape");
    assert_eq!(w.st().modal, None);
    assert_ne!(w.st().modal, Some(Modal::AnalysisSettings));
}
