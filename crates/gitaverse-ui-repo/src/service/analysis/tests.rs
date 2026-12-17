use std::sync::Arc;

use gitaverse_api::ErrorDto;
use gitaverse_application::analysis as core;
use gitaverse_ports::{Effort as CoreEffort, ModelUsage, SecretBackend};
use gitaverse_ui_model::analysis::{
    AnalysisErrorKind, AnalysisTarget, Backend, CliLogin, CliStatus, ConsentReason, Effort, Entry,
    ExcludeReason, KeySource, ReadMode,
};
use gitaverse_ui_model::{FileArea, FileStatus};

use super::{analysis_error, analysis_of, cli_status_of, plan_of};

#[test]
fn charged_failures_keep_their_usage_and_cost_and_secret_hits_their_rule() {
    let usage = ModelUsage {
        input: 10,
        output: 16_000,
        ..ModelUsage::default()
    };
    let e = analysis_error(&ErrorDto::from_app_error(&core::errors::cut_off(
        &usage,
        Some(0.0042),
    )));
    assert_eq!(e.kind(), AnalysisErrorKind::CutOff);
    assert_eq!(e.usage.map(|u| u.output), Some(16_000));
    assert_eq!(e.cost_usd, Some(0.0042));
    let s = analysis_error(&ErrorDto::from_app_error(&core::errors::secret_in_prompt(
        "commit message",
        "anthropic-key",
    )));
    assert_eq!(s.kind(), AnalysisErrorKind::SecretInPrompt);
    assert_eq!(s.source.as_deref(), Some("commit message"));
    assert_eq!(s.rule.as_deref(), Some("anthropic-key"));
    assert!(s.message.contains("commit message"));
    let r = analysis_error(&ErrorDto::from_app_error(&core::errors::refused(
        Some("cyber"),
        &usage,
        None,
    )));
    assert_eq!(r.kind(), AnalysisErrorKind::Refused);
    assert_eq!(r.category.as_deref(), Some("cyber"));
    assert_eq!(r.cost_usd, None);
    let c = analysis_error(&ErrorDto::from_app_error(
        &gitaverse_kernel::AppError::cancelled(),
    ));
    assert_eq!(c.kind(), AnalysisErrorKind::Cancelled);
}

fn plan() -> core::AnalysisPlan {
    core::AnalysisPlan {
        plan_id: "ab12".to_owned(),
        included: vec![core::PlannedFile {
            path: Arc::from("src/a.rs"),
            bytes: 100,
            est_tokens: 29,
            layer: Arc::from("Core"),
        }],
        excluded: vec![core::Excluded {
            path: Arc::from("conf.rs"),
            reason: core::ExcludeReason::SecretContent,
            detail: Some(core::ExcludeDetail {
                rule: "aws-key".to_owned(),
                line: Some(4),
            }),
            overridable: false,
        }],
        bytes: 9000,
        est_input_tokens: 2572,
        est_output_tokens: (3000, 24_000),
        est_cost: core::CostEstimate {
            low_usd: Some(0.07),
            high_usd: Some(0.49),
        },
        model: "claude-opus-5-5".to_owned(),
        effort: CoreEffort::High,
        max_tokens: 24_000,
        backend: core::AnalysisBackend::ApiKey,
        budget_usd: None,
        consent: core::ConsentNeed::Required {
            reasons: vec![core::ConsentReason::EffortChanged],
            new_paths: 2,
        },
        enabled: core::Enabled::On,
        key: Some(core::KeyStatus {
            source: core::KeySource::Env,
            backend: SecretBackend::Unavailable {
                reason: "no D-Bus".to_owned(),
            },
        }),
        cached: false,
        cuts: core::Cuts::default(),
    }
}

#[test]
fn a_plan_maps_its_consent_exclusions_cost_and_key_source() {
    let p = plan_of(&plan(), AnalysisTarget::Wip(FileArea::Staged));
    assert_eq!(&*p.plan_id, "ab12");
    assert_eq!(p.effort, Effort::High);
    assert_eq!(p.est_cost_usd, Some((0.07, 0.49)));
    assert_eq!(p.consent.reasons, [ConsentReason::EffortChanged]);
    assert_eq!(p.consent.new_paths, 2);
    let x = &p.excluded[0];
    assert_eq!(x.reason, ExcludeReason::SecretContent);
    assert_eq!(x.rule.as_deref(), Some("aws-key"));
    assert_eq!(x.line, Some(4));
    assert_eq!(p.key.as_ref().map(|k| k.source), Some(KeySource::Env));
    assert_eq!(p.backend, Backend::ApiKey);
    let mut cli = plan();
    cli.backend = core::AnalysisBackend::ClaudeCode;
    cli.budget_usd = Some(0.5);
    cli.key = None;
    cli.consent = core::ConsentNeed::Required {
        reasons: vec![core::ConsentReason::BackendChanged],
        new_paths: 0,
    };
    let c = plan_of(&cli, AnalysisTarget::Commit("x".into()));
    assert_eq!(c.backend, Backend::ClaudeCode);
    assert_eq!(c.budget_usd, Some(0.5));
    assert_eq!(c.key, None);
    assert_eq!(c.consent.reasons, [ConsentReason::BackendChanged]);
    let mut every = cli.clone();
    every.consent = core::ConsentNeed::Required {
        reasons: vec![core::ConsentReason::EveryRequest],
        new_paths: 1,
    };
    let e = plan_of(&every, AnalysisTarget::Commit("x".into()));
    assert_eq!(e.consent.reasons, [ConsentReason::EveryRequest]);
    assert_eq!(e.consent.new_paths, 1);
    assert!(c.cost_text().contains("local estimate"));
    assert!(c.backend_text().contains("Claude Code"));
    let mut unknown = plan();
    unknown.est_cost = core::CostEstimate::UNKNOWN;
    assert_eq!(
        plan_of(&unknown, AnalysisTarget::Commit("x".into())).cost_text(),
        "unknown"
    );
}

#[test]
fn a_result_maps_its_catalogue_boards_and_model() {
    let r = core::AnalysisResult {
        result_key: "ff00".to_owned(),
        requested_model: "claude-opus-5-5".to_owned(),
        served_model: "claude-fallback".to_owned(),
        fallback_used: true,
        effort: CoreEffort::Medium,
        verdict: core::Verdict {
            summary: "ok".to_owned(),
            ai_risk: core::AiRisk::Low,
            evidence: vec!["S1".to_owned()],
            signals: core::Signals::default(),
        },
        impact: core::Impact::default(),
        ledger: core::Ledger::default(),
        tour: core::Tour {
            chapters: vec![core::Chapter {
                kind: core::ChapterKind::Core,
                title: "Core".to_owned(),
                mode: core::ReadMode::Skim,
                steps: vec![core::TourStep {
                    hunk: "H1".to_owned(),
                    line_start: 3,
                    line_end: 4,
                    note: "n".to_owned(),
                    question: "q".to_owned(),
                    evidence: vec!["H1".to_owned()],
                }],
            }],
            uncovered: vec![],
        },
        dropped: core::Dropped::default(),
        truncated_text: 0,
        usage: ModelUsage::default(),
        exact_input_tokens: Some(100),
        cost_usd: None,
        backend: core::AnalysisBackend::ClaudeCode,
        cost_reported: true,
        created_at_ms: 1,
        cuts: core::Cuts::default(),
        catalogue: vec![
            core::CatalogueEntry::File {
                id: "F1".to_owned(),
                path: Arc::from("src/a.rs"),
                status: "deleted".to_owned(),
                layer: Arc::from("Core"),
                add: 0,
                del: 4,
            },
            core::CatalogueEntry::Hunk {
                id: "H1".to_owned(),
                file: "F1".to_owned(),
                path: Arc::from("src/a.rs"),
                index: 0,
                old: core::LineSpan { start: 1, lines: 4 },
                new: core::LineSpan { start: 0, lines: 0 },
                pure_deletion: true,
            },
        ],
    };
    let a = analysis_of(&r, AnalysisTarget::Commit("abc".into()));
    assert!(a.model.fallback_used);
    assert_eq!(a.backend, Backend::ClaudeCode);
    assert!(a.cost_reported);
    assert_eq!(&*a.model.served, "claude-fallback");
    assert_eq!(a.tour.chapters[0].mode, ReadMode::Skim);
    assert!(matches!(
        a.catalogue.get("F1"),
        Some(Entry::File {
            status: FileStatus::Deleted,
            ..
        })
    ));
    assert!(matches!(
        a.catalogue.get("H1"),
        Some(Entry::Hunk {
            pure_deletion: true,
            ..
        })
    ));
}

#[test]
fn cli_statuses_map_to_the_dialog_s_states() {
    use gitaverse_ports::{BackendLogin, BackendStatus};
    assert_eq!(cli_status_of(&BackendStatus::NotFound), CliStatus::NotFound);
    let found = cli_status_of(&BackendStatus::Found {
        version: Some("2.1.316 (Claude Code)".into()),
        login: BackendLogin::LoggedOut,
        auth_method: None,
    });
    assert!(matches!(
        found,
        CliStatus::Found {
            login: CliLogin::LoggedOut,
            ..
        }
    ));
    assert!(found.describe().contains("not logged in"));
    assert_eq!(
        cli_status_of(&BackendStatus::NotLocal),
        CliStatus::Unchecked
    );
}
