//! The texts of the Flows tab (ui-spec.md section 10), its cards in every state, the footer, the
//! lines of a result found earlier, the plan's line ranges and the flows the tab offers.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::collections::BTreeMap;
use std::sync::Arc;

use super::super::tests::view_of;
use super::*;
use crate::analysis::{AnalysisSettings, ConsentReason, Usage};
use crate::architecture::{demo_flows, demo_model, shown_model};
use crate::demo::utc_millis;
use crate::test_support::{fake_flows, fake_flows_plan};

/// A repository's view of the demo model on its Flows tab.
fn repo_view() -> ArchView {
    let mut v = view_of(demo_model());
    v.repository = true;
    v.diagram = super::super::Diagram::Flows;
    v
}

#[test]
fn every_text_of_the_flows_tab_is_the_spec_s() {
    assert_eq!(
        FLOWS_STATUS_TEXT,
        "Claude can put these in order as two to four key flows, with what happens when something fails. It is sent the lines listed in the next step, after you confirm. Nothing is sent before that."
    );
    assert_eq!(FIND_FLOWS_LABEL, "Find flows with Claude");
    assert_eq!(FIND_FLOWS_AGAIN_LABEL, "Find flows again");
    assert_eq!(
        FLOWS_NEEDS_GIT_TEXT,
        "Flows with Claude need a git repository, so that ignored files can be left out."
    );
    assert_eq!(FLOWS_CONSENT_TITLE, "Send these lines to Claude?");
    assert_eq!(
        NO_FAILURE_NOTE,
        "No failure or retry handling was cited for this flow."
    );
    assert_eq!(AI_CITED_TEXT, "AI, cited");
    assert_eq!(
        found_on_text(utc_millis(2026, 12, 9, 15, 30)),
        "Found on 9 Dec 2026."
    );
    assert_eq!(
        flows_left_out_text(1).as_deref(),
        Some("1 flow was left out because parts of it no longer exist.")
    );
    assert_eq!(
        flows_left_out_text(2).as_deref(),
        Some("2 flows were left out because parts of them no longer exist.")
    );
    assert_eq!(flows_left_out_text(0), None);
    assert_eq!(
        block_title(BranchKind::Failure, "payment fails"),
        "if payment fails"
    );
    assert_eq!(block_title(BranchKind::Retry, "3 times"), "retry, 3 times");
    assert_eq!(FlowsAction::Find.label(), FIND_FLOWS_LABEL);
    assert_eq!(FlowsAction::FindAgain.label(), FIND_FLOWS_AGAIN_LABEL);
    assert_eq!(FlowsAction::LowerEffort.label(), "Retry at lower effort");
}

#[test]
fn the_footer_says_who_answered_the_tokens_the_cost_and_what_was_dropped() {
    let r = ArchFlows {
        served_model: "claude-opus-5-5".into(),
        backend: Backend::ApiKey,
        usage: Usage {
            input: 12_000,
            output: 1_500,
            cache_creation: 400,
            cache_read: 0,
        },
        cost_usd: Some(0.084),
        dropped: FlowsDropped {
            steps: 3,
            flows: 1,
            descriptions: 0,
        },
        ..ArchFlows::default()
    };
    assert_eq!(
        flows_footer_lines(&r),
        [
            "Answered by claude-opus-5-5 via the Anthropic API",
            "12,400 input, 1,500 output tokens",
            "Cost $0.084 (estimate)",
            "3 steps dropped (cited unknown or unsuitable evidence)",
            "1 flow dropped (cited unknown or unsuitable evidence)",
        ]
    );
    let cli = ArchFlows {
        backend: Backend::ClaudeCode,
        cost_reported: true,
        cost_usd: Some(0.21),
        dropped: FlowsDropped::default(),
        ..r
    };
    let lines = flows_footer_lines(&cli);
    assert_eq!(lines[0], "Answered by claude-opus-5-5 via Claude Code");
    assert_eq!(
        lines[2],
        "Cost $0.210 reported by Claude Code (may be covered by your subscription)"
    );
    assert_eq!(lines.len(), 3, "nothing dropped, no line");
}

#[test]
fn a_result_found_earlier_shows_its_date_and_what_was_left_out() {
    let mut v = repo_view();
    assert!(result_lines(&v).is_empty(), "no result");
    v.flows.status = FlowsStatus::Ready(Arc::new(demo_flows()));
    assert!(result_lines(&v).is_empty(), "found just now: no date");
    v.flows.found_at_ms = Some(utc_millis(2026, 12, 9, 10, 0));
    v.flows.left_out = 1;
    assert_eq!(
        result_lines(&v),
        [
            "Found on 9 Dec 2026.",
            "1 flow was left out because parts of it no longer exist."
        ]
    );
}

#[test]
fn the_card_of_a_folder_without_git_says_why_and_has_no_button() {
    let state = AppState::start_screen();
    let mut v = repo_view();
    v.repository = false;
    let card = flows_card(&state, &v).unwrap();
    assert_eq!(card.title, FLOWS_TITLE);
    assert_eq!(card.lines, [FLOWS_NEEDS_GIT_TEXT]);
    assert!(card.actions.is_empty());
}

#[test]
fn the_status_card_offers_to_find_flows_and_the_turned_off_card_replaces_it() {
    let mut state = AppState::start_screen();
    let v = repo_view();
    let card = flows_card(&state, &v).unwrap();
    assert_eq!(card.title, "Flows with Claude");
    assert_eq!(card.lines, [FLOWS_STATUS_TEXT]);
    assert_eq!(card.actions, [FlowsAction::Find]);
    state.analysis.settings = Some(AnalysisSettings {
        enabled_global: false,
        ..AnalysisSettings::default()
    });
    let card = flows_card(&state, &v).unwrap();
    assert_eq!(card.title, "Analysis is turned off");
    assert_eq!(
        card.alert.as_deref(),
        Some("Analyse with Claude is turned off in the Claude analysis settings.")
    );
    assert_eq!(card.actions, [FlowsAction::Settings]);
    state.analysis.settings = Some(AnalysisSettings {
        enabled_repo: Some(false),
        ..AnalysisSettings::default()
    });
    assert_eq!(
        flows_card(&state, &v).unwrap().alert.as_deref(),
        Some("Analyse with Claude is turned off for this repository.")
    );
}

#[test]
fn the_cards_of_a_run_preparing_waiting_running_and_cancelled() {
    let state = AppState::start_screen();
    let mut v = repo_view();
    v.flows.status = FlowsStatus::Preparing;
    let card = flows_card(&state, &v).unwrap();
    assert_eq!(card.title, "Preparing");
    assert_eq!(card.lines, [FLOWS_PREPARING_TEXT]);
    assert_eq!(card.actions, [FlowsAction::Cancel]);
    let plan = Arc::new(fake_flows_plan(ConsentAsk::default()));
    v.flows.status = FlowsStatus::Review(Arc::clone(&plan));
    let card = flows_card(&state, &v).unwrap();
    assert_eq!(card.title, "Review what will be sent");
    assert_eq!(card.actions, [FlowsAction::Review]);
    v.flows.status = FlowsStatus::Running {
        plan: Arc::clone(&plan),
        phase: None,
    };
    let card = flows_card(&state, &v).unwrap();
    assert_eq!(card.title, "Finding flows");
    assert_eq!(card.status.as_deref(), Some("Finding flows: Starting"));
    assert_eq!(
        card.lines,
        [
            "2 files with claude-opus-5-5, effort Medium.",
            NOT_CHARGED_TEXT
        ]
    );
    assert_eq!(card.actions, [FlowsAction::Cancel]);
    v.flows.status = FlowsStatus::Running {
        plan,
        phase: Some(Phase::Waiting),
    };
    let card = flows_card(&state, &v).unwrap();
    assert_eq!(
        card.status.as_deref(),
        Some("Finding flows: Waiting for Claude")
    );
    assert_eq!(card.phase, Some(Phase::Waiting));
    assert_eq!(card.lines[1], MAY_BE_CHARGED_TEXT);
    v.flows.status = FlowsStatus::Idle;
    v.flows.cancelled_after_send = true;
    let card = flows_card(&state, &v).unwrap();
    assert_eq!(card.title, "Cancelled");
    assert_eq!(
        card.lines,
        ["Cancelled. The request was already sent and may still be charged."]
    );
    assert_eq!(card.actions, [FlowsAction::Find]);
    v.flows.cancelled_after_send = false;
    v.flows.status = FlowsStatus::Ready(Arc::new(fake_flows()));
    assert_eq!(flows_card(&state, &v), None, "the result shows");
    assert_eq!(
        flows_phase_label(Phase::Collecting),
        "Reading the cited lines"
    );
}

#[test]
fn each_failure_card_keeps_its_facts_the_turned_off_ones_included() {
    let state = AppState::start_screen();
    let mut v = repo_view();
    v.flows.plan = Some(Arc::new(fake_flows_plan(ConsentAsk::default())));
    let card_of = |v: &mut ArchView, e: AnalysisError| {
        v.flows.status = FlowsStatus::Failed(Arc::new(e));
        flows_card(&state, v).unwrap()
    };
    let mut cut = AnalysisError::new(AnalysisErrorKind::CutOff, "The answer hit the output cap.");
    cut.usage = Some(Usage {
        input: 2_000,
        output: 12_000,
        cache_creation: 0,
        cache_read: 0,
    });
    cut.cost_usd = Some(0.31);
    let card = card_of(&mut v, cut);
    assert_eq!(card.title, "The answer was cut off");
    assert_eq!(
        card.alert.as_deref(),
        Some("The answer hit the output cap.")
    );
    assert_eq!(
        card.lines,
        ["This run used 2,000 input and 12,000 output tokens; cost $0.310 (estimate)."]
    );
    assert_eq!(card.actions, [FlowsAction::LowerEffort]);
    let mut refused = AnalysisError::new(AnalysisErrorKind::Refused, "Claude declined.");
    refused.category = Some("cyber".to_owned());
    let card = card_of(&mut v, refused);
    assert_eq!(card.title, "Claude declined");
    assert_eq!(card.lines, ["Category: cyber"]);
    let mut unreachable = AnalysisError::new(AnalysisErrorKind::Unreachable, "Timed out.");
    unreachable.maybe_charged = true;
    let card = card_of(&mut v, unreachable);
    assert_eq!(card.title, "Claude could not be reached");
    assert_eq!(card.lines, ["The request may have been charged."]);
    assert_eq!(card.actions, [FlowsAction::Retry]);
    let mut secret = AnalysisError::new(AnalysisErrorKind::SecretInPrompt, "Nothing was sent.");
    secret.source = Some("window W2".to_owned());
    secret.rule = Some("generic-api-key".to_owned());
    let card = card_of(&mut v, secret);
    assert_eq!(card.title, "Not sent: a secret was found");
    assert_eq!(
        card.lines,
        ["Found in the window W2 (rule generic-api-key). The text is not shown."]
    );
    let cases = [
        (
            AnalysisErrorKind::NoKey,
            "Add an API key",
            vec![FlowsAction::AddKey],
        ),
        (
            AnalysisErrorKind::CliNotFound,
            "Claude Code CLI not found",
            vec![FlowsAction::Retry, FlowsAction::Settings],
        ),
        (
            AnalysisErrorKind::CliNotLoggedIn,
            "Log in to Claude Code",
            vec![FlowsAction::Retry, FlowsAction::Settings],
        ),
        (
            AnalysisErrorKind::Disabled,
            "Analysis is turned off",
            vec![FlowsAction::Settings],
        ),
        (
            AnalysisErrorKind::TooLarge,
            "Too large to analyse",
            vec![FlowsAction::Retry],
        ),
    ];
    for (kind, title, actions) in cases {
        let card = card_of(&mut v, AnalysisError::new(kind, "why"));
        assert_eq!(card.title, title);
        assert_eq!(card.actions, actions, "{title}");
    }
    // A Claude Code run's cost is the one the CLI reported.
    let mut cli = AnalysisError::new(AnalysisErrorKind::CutOff, "cut");
    cli.usage = Some(Usage::default());
    cli.cost_usd = Some(0.5);
    assert_eq!(
        charged_text(&cli, Some(Backend::ClaudeCode)).as_deref(),
        Some(
            "This run used 0 input and 0 output tokens; cost $0.500 reported by Claude Code (may be covered by your subscription)."
        )
    );
}

#[test]
fn the_plan_lists_the_line_ranges_of_each_files_windows() {
    let plan = fake_flows_plan(ConsentAsk {
        reasons: vec![ConsentReason::First],
        new_paths: 0,
    });
    assert_eq!(
        plan.ranges("services/api/src/routes/orders.ts"),
        [(5, 8), (10, 17)]
    );
    assert_eq!(
        plan.ranges_text("services/api/src/routes/orders.ts"),
        "lines 5-8, 10-17"
    );
    assert_eq!(plan.ranges_text("services/worker/src/index.ts"), "line 5");
    assert_eq!(plan.ranges_text("README.md"), "");
    assert_eq!(plan.cost_text(), "$0.052 to $0.270 (estimate)");
    let facts = plan.facts();
    assert_eq!(
        facts[3],
        (
            "Files sent",
            "2 (6.2 KiB of numbered lines around what was found)".to_owned()
        )
    );
}

#[test]
fn the_tab_offers_the_runtime_flows_first_then_the_deploy_flow() {
    let model = demo_model();
    let titles: Vec<&str> = tab_flows(&model).iter().map(|f| &*f.title).collect();
    assert_eq!(titles, ["From a tag to production"], "before a result");
    let (with, _) = shown_model(&model, None, &demo_flows().flows, &BTreeMap::new());
    let titles: Vec<&str> = tab_flows(&with).iter().map(|f| &*f.title).collect();
    assert_eq!(
        titles,
        ["Checkout", "Order emails", "From a tag to production"]
    );
    let flows = tab_flows(&with);
    assert_eq!(flow_marker(flows[0]), Some(AI_CITED_TEXT));
    assert_eq!(flow_marker(flows[2]), None, "detected");
    let mut v = view_of(with.clone());
    v.flows.flow = 1;
    assert_eq!(shown_flow(&v).map(|f| &*f.title), Some("Order emails"));
    v.flows.status = FlowsStatus::Ready(Arc::new(demo_flows()));
    assert_eq!(found_flows(&v).len(), 2);
    v.flows.status = FlowsStatus::Preparing;
    assert!(found_flows(&v).is_empty());
    v.flows.previous = Some(Arc::new(demo_flows()));
    assert_eq!(found_flows(&v).len(), 2, "the previous result stays shown");
    assert!(v.flows.busy());
}

// ------------------------------------------------------------------ the footer

#[test]
fn the_footer_is_true_on_every_tab() {
    use super::super::{Diagram, FLOWS_PRIVACY_TEXT, PRIVACY_TEXT, privacy_text};
    assert_eq!(
        FLOWS_PRIVACY_TEXT,
        "Read from your files on this computer. The flows marked \"AI, cited\" came from lines you sent to Claude."
    );
    // Only the detected deploy flow, before any run: nothing was sent.
    let mut v = repo_view();
    assert_eq!(privacy_text(&v), PRIVACY_TEXT);
    // A flow from Claude on the Flows tab.
    let (model, _) = shown_model(
        v.raw.as_deref().expect("a model"),
        None,
        &demo_flows().flows,
        &BTreeMap::new(),
    );
    v.model = Some(Arc::new(model));
    assert_eq!(privacy_text(&v), FLOWS_PRIVACY_TEXT);
    // Every other tab, while the flows from Claude exist.
    v.diagram = Diagram::Containers;
    assert_eq!(privacy_text(&v), PRIVACY_TEXT);
    // Before a model was read.
    v.diagram = Diagram::Flows;
    assert_eq!(privacy_text(&ArchView::default()), PRIVACY_TEXT);
}
