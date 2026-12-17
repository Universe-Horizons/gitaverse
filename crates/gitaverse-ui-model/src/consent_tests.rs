//! One consent dialog for two purposes: the request built from each kind of plan, and which one
//! the open dialog shows.

use std::sync::Arc;

use super::*;
use crate::analysis::{AnalysisTarget, ConsentAsk, ExcludeReason};
use crate::architecture::{ArchView, FlowsStatus};
use crate::test_support::{fake_flows_plan, fake_plan};

fn first() -> ConsentAsk {
    ConsentAsk {
        reasons: vec![ConsentReason::First],
        new_paths: 0,
    }
}

#[test]
fn the_request_of_an_analysis_plan_is_the_dialog_as_it_was() {
    let plan = fake_plan(
        AnalysisTarget::Commit("abc".into()),
        first(),
        "claude-opus-5-5",
    );
    let r = ConsentRequest::of_change(&plan, None);
    assert_eq!(r.purpose, ConsentPurpose::Change);
    assert_eq!(r.title, "Send this change to Claude?");
    assert_eq!(r.facts, plan_facts(&plan));
    let facts: Vec<String> = r.facts.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    assert_eq!(
        facts[3],
        "Files sent: 2 (9.6 KiB of hunks, never whole files)"
    );
    assert_eq!(facts[6], "Cost: $0.071 to $0.331 (estimate)");
    let labels: Vec<String> = r.files.iter().map(ConsentFile::label).collect();
    assert_eq!(
        labels,
        [
            "src/cart.ts · Other · about 343 tokens",
            "README.md · Docs · about 115 tokens"
        ]
    );
    assert_eq!(r.excluded.len(), 1);
    assert_eq!(r.excluded[0].reason, ExcludeReason::SecretPath);
    assert_eq!(r.reasons, [ConsentReason::First]);
    assert_eq!(r.again, None, "the first time");
    assert_eq!(
        r.files_heading(),
        "Sent: 2 files (uncheck to leave one out)"
    );
    assert!(r.can_send());
    assert_eq!(ConsentPurpose::Change.send_label(), "Analyse");
    assert_eq!(ConsentPurpose::Change.send_id(), "consent-analyse");
    assert_eq!(
        ConsentPurpose::Change.nothing_sent_text(),
        "Nothing is sent until you press Analyse. Cancelling after that may still be charged."
    );
}

#[test]
fn the_request_of_a_flows_plan_lists_each_files_line_ranges() {
    let mut plan = fake_flows_plan(ConsentAsk {
        reasons: vec![ConsentReason::ModelChanged],
        new_paths: 1,
    });
    let r = ConsentRequest::of_flows(&plan, Some(Arc::from("prompt")));
    assert_eq!(r.purpose, ConsentPurpose::Flows);
    assert_eq!(r.title, "Send these lines to Claude?");
    assert_eq!(r.facts, plan.facts());
    let keys: Vec<&str> = r.facts.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        keys,
        [
            "Sent with",
            "Model",
            "Effort",
            "Files sent",
            "Input tokens",
            "Output tokens",
            "Cost"
        ],
        "the same facts as the analysis's"
    );
    let labels: Vec<String> = r.files.iter().map(ConsentFile::label).collect();
    assert_eq!(
        labels,
        [
            "services/api/src/routes/orders.ts · lines 5-8, 10-17 · about 260 tokens",
            "services/worker/src/index.ts · line 5 · about 90 tokens"
        ]
    );
    assert_eq!(&*r.excluded[0].path, ".env.example");
    assert_eq!(
        r.again.as_deref(),
        Some("Model changed; 1 new file since last time")
    );
    assert_eq!(r.preview.as_deref(), Some("prompt"));
    assert_eq!(ConsentPurpose::Flows.send_label(), "Send");
    assert_eq!(ConsentPurpose::Flows.send_id(), "consent-send");
    plan.included.clear();
    assert!(!ConsentRequest::of_flows(&plan, None).can_send());
}

#[test]
fn the_open_dialog_shows_the_request_of_its_own_purpose() {
    let mut s = AppState::start_screen();
    assert_eq!(consent_request(&s), None, "no dialog");
    s.analysis.status = AnalysisStatus::Consent(Arc::new(fake_plan(
        AnalysisTarget::Commit("abc".into()),
        first(),
        "claude-opus-5-5",
    )));
    s.modal = Some(Modal::AnalysisConsent);
    assert_eq!(
        consent_request(&s).map(|r| r.purpose),
        Some(ConsentPurpose::Change)
    );
    // The flows dialog never shows the analysis's plan.
    s.modal = Some(Modal::FlowsConsent);
    assert_eq!(consent_request(&s), None);
    assert_eq!(
        ConsentPurpose::of(Modal::FlowsConsent),
        Some(ConsentPurpose::Flows)
    );
    assert_eq!(ConsentPurpose::of(Modal::ArchExport), None);
    assert_eq!(ConsentPurpose::Flows.modal(), Modal::FlowsConsent);
    assert_eq!(ConsentPurpose::Change.modal(), Modal::AnalysisConsent);
    let mut v = ArchView::default();
    v.flows.status = FlowsStatus::Review(Arc::new(fake_flows_plan(first())));
    s.architecture.views.insert("demo".to_owned(), v);
    assert_eq!(
        consent_request_for(&s, ConsentPurpose::Flows),
        None,
        "not the active tab"
    );
}
