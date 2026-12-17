//! The mapping of the core's flows records to the view model's.

use std::sync::Arc;

use gitaverse_api::ErrorDto;
use gitaverse_application::analysis as analysis_core;
use gitaverse_application::architecture as core;
use gitaverse_application::architecture::model::{ElementId, Flow, FlowKind, Origin};
use gitaverse_ports::{Effort as CoreEffort, ModelUsage};
use gitaverse_ui_model::analysis::{
    AnalysisErrorKind, Backend, ConsentReason, Effort, Enabled, ExcludeReason,
};

use super::analysis::analysis_error;
use super::architecture_flows::{cached_flows_of, flows_of, flows_plan_of};

fn plan() -> core::FlowsPlan {
    core::FlowsPlan {
        plan: analysis_core::AnalysisPlan {
            plan_id: "ab12".to_owned(),
            included: vec![analysis_core::PlannedFile {
                path: Arc::from("services/api/src/routes/auth.ts"),
                bytes: 600,
                est_tokens: 170,
                layer: Arc::from("Core"),
            }],
            excluded: vec![
                analysis_core::Excluded {
                    path: Arc::from("services/api/.env"),
                    reason: analysis_core::ExcludeReason::SecretPath,
                    detail: None,
                    overridable: false,
                },
                analysis_core::Excluded {
                    path: Arc::from("services/api/src/config.ts"),
                    reason: analysis_core::ExcludeReason::SecretContent,
                    detail: Some(analysis_core::ExcludeDetail {
                        rule: "aws-key".to_owned(),
                        line: Some(7),
                    }),
                    overridable: false,
                },
            ],
            bytes: 9000,
            est_input_tokens: 2572,
            est_output_tokens: (1500, 8000),
            est_cost: analysis_core::CostEstimate {
                low_usd: Some(0.04),
                high_usd: Some(0.36),
            },
            model: "claude-opus-5-5".to_owned(),
            effort: CoreEffort::High,
            max_tokens: 16_000,
            backend: analysis_core::AnalysisBackend::ClaudeCode,
            budget_usd: Some(0.5),
            consent: analysis_core::ConsentNeed::Required {
                reasons: vec![analysis_core::ConsentReason::First],
                new_paths: 1,
            },
            enabled: analysis_core::Enabled::OffRepo,
            key: None,
            cached: false,
            cuts: analysis_core::Cuts::default(),
        },
        windows: vec![
            core::WindowRef {
                id: "W1".to_owned(),
                path: "services/api/src/routes/auth.ts".to_owned(),
                start: 12,
                lines: 19,
                whole_file: false,
            },
            core::WindowRef {
                id: "W2".to_owned(),
                path: "services/api/src/routes/auth.ts".to_owned(),
                start: 41,
                lines: 18,
                whole_file: true,
            },
        ],
        unreadable: vec![],
    }
}

fn flow() -> Flow {
    Flow {
        id: ElementId::parse("flow:sign-up").unwrap(),
        title: Arc::from("Sign up"),
        kind: FlowKind::Auth,
        participants: vec![],
        steps: vec![],
        branches: vec![],
        origin: Origin::Model,
        confidence: gitaverse_application::architecture::model::Confidence::Heuristic,
        note: None,
    }
}

fn result() -> core::FlowsResult {
    core::FlowsResult {
        flows: vec![flow()],
        descriptions: vec![(
            ElementId::parse("ctr:api").unwrap(),
            "The HTTP API.".to_owned(),
        )],
        dropped: core::FlowsDropped {
            steps: 2,
            flows: 1,
            descriptions: 3,
        },
        notes: vec!["Sign up: No failure or retry handling was cited for this flow.".to_owned()],
        usage: ModelUsage {
            input: 3000,
            output: 600,
            cache_creation: 10,
            cache_read: 20,
        },
        cost_usd: Some(0.014),
        cost_reported: true,
        served_model: "claude-opus-5-5".to_owned(),
        backend: analysis_core::AnalysisBackend::ClaudeCode,
        result_key: "k1".to_owned(),
    }
}

#[test]
fn a_plan_with_windows_maps_its_windows_files_cost_consent_and_availability() {
    let p = flows_plan_of(&plan());
    assert_eq!(&*p.plan_id, "ab12");
    assert_eq!(p.windows.len(), 2);
    assert_eq!(&*p.windows[0].id, "W1");
    assert_eq!(&*p.windows[1].path, "services/api/src/routes/auth.ts");
    assert_eq!((p.windows[1].start, p.windows[1].lines), (41, 18));
    assert!(!p.windows[0].whole_file);
    assert!(p.windows[1].whole_file, "whole_file is handed on");
    assert_eq!(
        p.ranges_text("services/api/src/routes/auth.ts"),
        "lines 12-30, 41-58"
    );
    assert_eq!(p.included.len(), 1);
    assert_eq!(p.included[0].bytes, 600);
    assert_eq!(p.excluded[0].reason, ExcludeReason::SecretPath);
    assert_eq!(p.excluded[0].rule, None);
    assert_eq!(p.excluded[1].reason, ExcludeReason::SecretContent);
    assert_eq!(p.excluded[1].rule.as_deref(), Some("aws-key"));
    assert_eq!(p.excluded[1].line, Some(7));
    assert_eq!(p.est_cost_usd, Some((0.04, 0.36)));
    assert_eq!(p.est_output_tokens, (1500, 8000));
    assert_eq!(p.effort, Effort::High);
    assert_eq!(p.backend, Backend::ClaudeCode);
    assert_eq!(p.budget_usd, Some(0.5));
    assert_eq!(p.consent.reasons, [ConsentReason::First]);
    assert_eq!(p.consent.new_paths, 1);
    assert_eq!(p.enabled, Enabled::OffRepo);
    assert!(p.backend_text().contains("Claude Code"));
}

#[test]
fn a_plan_with_an_unknown_price_has_no_cost_range() {
    let mut core_plan = plan();
    core_plan.plan.est_cost = analysis_core::CostEstimate {
        low_usd: None,
        high_usd: None,
    };
    core_plan.windows.clear();
    let p = flows_plan_of(&core_plan);
    assert_eq!(p.est_cost_usd, None);
    assert_eq!(p.windows.len(), 0);
    assert_eq!(p.cost_text(), "unknown");
}

#[test]
fn a_result_keeps_its_flows_drops_usage_cost_and_key() {
    let r = flows_of(result());
    assert_eq!(r.flows.len(), 1);
    assert_eq!(&*r.flows[0].title, "Sign up");
    assert_eq!(r.descriptions.len(), 1);
    assert_eq!(
        (r.dropped.steps, r.dropped.flows, r.dropped.descriptions),
        (2, 1, 3)
    );
    assert_eq!(r.dropped.total(), 6);
    assert_eq!(r.notes.len(), 1);
    assert_eq!(
        (
            r.usage.input,
            r.usage.output,
            r.usage.cache_creation,
            r.usage.cache_read
        ),
        (3000, 600, 10, 20)
    );
    assert_eq!(r.cost_usd, Some(0.014));
    assert!(r.cost_reported);
    assert_eq!(&*r.served_model, "claude-opus-5-5");
    assert_eq!(r.backend, Backend::ClaudeCode);
    assert_eq!(&*r.result_key, "k1");
}

#[test]
fn a_cached_result_keeps_its_time_in_milliseconds_and_what_was_left_out() {
    let c = cached_flows_of(core::CachedFlows {
        result: result(),
        made_at_ms: 1_765_000_000_123,
        left_out: 2,
    });
    assert_eq!(c.made_at_ms, 1_765_000_000_123);
    assert_eq!(c.left_out, 2);
    assert_eq!(&*c.result.result_key, "k1");
}

#[test]
fn a_charged_failure_keeps_its_usage_and_cost_and_a_secret_hit_its_source_and_rule() {
    let usage = ModelUsage {
        input: 10,
        output: 16_000,
        ..ModelUsage::default()
    };
    let e = analysis_error(&ErrorDto::from_app_error(&analysis_core::errors::cut_off(
        &usage,
        Some(0.0042),
    )));
    assert_eq!(e.kind(), AnalysisErrorKind::CutOff);
    assert_eq!(e.usage.map(|u| u.output), Some(16_000));
    assert_eq!(e.cost_usd, Some(0.0042));
    let s = analysis_error(&ErrorDto::from_app_error(
        &analysis_core::errors::secret_in_prompt("window W3", "anthropic-key"),
    ));
    assert_eq!(s.kind(), AnalysisErrorKind::SecretInPrompt);
    assert_eq!(s.source.as_deref(), Some("window W3"));
    assert_eq!(s.rule.as_deref(), Some("anthropic-key"));
    let d = analysis_error(&ErrorDto::from_app_error(&analysis_core::errors::disabled(
        true,
    )));
    assert_eq!(d.kind(), AnalysisErrorKind::Disabled);
}
