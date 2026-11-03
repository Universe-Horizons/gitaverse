//! "Analyse with Claude" through `create_core`: prepare, preview and run over the core's own
//! client with scripted models for both backends, an in-memory keychain and a fake environment,
//! so no request leaves the machine, no `claude` runs and no keychain is touched. Also the size
//! of the Claude Code CLI's command line with the real system prompt and schema.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git tests: assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_adapter_claude::{analysis_args, check_args};
use gitaverse_api::Spawner;
use gitaverse_application::analysis::SCHEMA;
use gitaverse_application::analysis::prompt::{BOARDS, RULES};
use gitaverse_git_fixtures::{CommitOptions, RepoFixture};
use gitaverse_host::methods::{
    AnalysisCliStatus, AnalysisKeySet, AnalysisKeyStatus, AnalysisPrepare, AnalysisPreview,
    AnalysisRun, ReposOpen, SettingsSet,
};
use gitaverse_host::test_support::{RealCore, boot_real_core};
use gitaverse_ports::{BackendLogin, BackendStatus, Effort, ModelRequest, ModelUsage, TextBlock};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use gitaverse_testing::{FakeHttpClient, FakeLanguageModel, InMemorySecretStore, ModelOutcome};
use serde_json::{Value, json};
use support::features::parts;
use support::{call, ok, run};

async fn boot(
    iso: &IsolatedGitEnv,
    spawn: &Spawner,
    models: (&Arc<FakeLanguageModel>, &Arc<FakeLanguageModel>),
    secrets: &Arc<InMemorySecretStore>,
    http: &Arc<FakeHttpClient>,
) -> RealCore {
    let (m, c, s, h) = (
        Arc::clone(models.0),
        Arc::clone(models.1),
        Arc::clone(secrets),
        Arc::clone(http),
    );
    boot_real_core(parts(iso), Arc::clone(spawn), move |o| {
        o.overrides.http = Some(h as _);
        o.overrides.features.language_model = Some(m as _);
        o.overrides.features.claude_code = Some(c as _);
        o.overrides.features.secret_store = Some(s as _);
    })
    .await
}

fn answer() -> String {
    json!({
        "verdict": {"summary": "Adds two.", "risk": "low", "evidence": ["F1"]},
        "impact": {"dependents": [], "chains": []},
        "ledger": {"gained": [], "lost": [], "changed": [], "needs_review": []},
        "tour": {"chapters": []}
    })
    .to_string()
}

fn two_commits(iso: &IsolatedGitEnv) -> gitaverse_git_fixtures::Repo {
    RepoFixture::in_env(iso)
        .commit(
            "a",
            CommitOptions::with_files([("src/lib.rs", "pub fn one() -> u32 {\n    1\n}\n")]),
        )
        .commit(
            "b",
            CommitOptions::with_files([(
                "src/lib.rs",
                "pub fn one() -> u32 {\n    1\n}\n\npub fn two() -> u32 {\n    2\n}\n",
            )]),
        )
        .build()
        .unwrap()
}

#[test]
fn prepare_preview_and_run_round_trip_with_a_scripted_model() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = RepoFixture::in_env(&iso)
            .commit(
                "a",
                CommitOptions::with_files([("src/lib.rs", "pub fn one() -> u32 {\n    1\n}\n")]),
            )
            .commit(
                "b",
                CommitOptions::with_files([(
                    "src/lib.rs",
                    "pub fn one() -> u32 {\n    1\n}\n\npub fn two() -> u32 {\n    2\n}\n",
                )]),
            )
            .build()
            .unwrap();
        let model = Arc::new(FakeLanguageModel::new());
        let cli = Arc::new(FakeLanguageModel::new());
        let secrets = Arc::new(InMemorySecretStore::new());
        let http = Arc::new(FakeHttpClient::new());
        let rc = boot(&iso, &spawn, (&model, &cli), &secrets, &http).await;
        let client = rc.core.client.clone();
        ok(call::<SettingsSet>(
            &client,
            json!({ "key": "analysis.backend", "value": "api-key" }),
        )
        .await);
        let opened =
            ok(call::<ReposOpen>(&client, json!({ "path": repo.path().to_string_lossy() })).await);
        let repo_id = opened["repoId"].as_str().unwrap().to_owned();
        let status = ok(call::<AnalysisKeyStatus>(&client, json!({})).await);
        assert_eq!(status["source"], "none");
        let sentinel = format!("sk-ant-host{}", "Q7z".repeat(9));
        ok(call::<AnalysisKeySet>(&client, json!({ "key": sentinel })).await);
        assert!(secrets.contains("gitaverse", "anthropic-api-key"));
        let status = ok(call::<AnalysisKeyStatus>(&client, json!({})).await);
        assert_eq!(status["source"], "stored");
        assert!(!status.to_string().contains("sk-ant-"));

        let oid = repo.oid("b").to_owned();
        let plan = ok(call::<AnalysisPrepare>(
            &client,
            json!({ "repoId": repo_id, "spec": { "kind": "commit", "oid": oid } }),
        )
        .await);
        let plan_id = plan["planId"].as_str().unwrap().to_owned();
        assert_eq!(plan["included"][0]["path"], "src/lib.rs");
        assert_eq!(plan["consent"]["kind"], "required");
        let preview = ok(call::<AnalysisPreview>(&client, json!({ "planId": plan_id })).await);
        assert!(preview["text"].as_str().unwrap().contains("pub fn two"));
        assert_eq!(model.calls(), 0, "prepare and preview stay local");

        let refused = call::<AnalysisRun>(
            &client,
            json!({ "repoId": repo_id, "planId": plan_id, "acceptConsent": false }),
        )
        .await;
        let err = refused.unwrap_err();
        assert_eq!(err.details["analysis"], Value::from("consent_required"));

        model.push(ModelOutcome::text(
            "claude-opus-5-5",
            json!({
                "verdict": {"summary": "Adds two.", "risk": "low", "evidence": ["F1"]},
                "impact": {"dependents": [], "chains": []},
                "ledger": {"gained": [], "lost": [], "changed": [], "needs_review": []},
                "tour": {"chapters": []}
            })
            .to_string(),
            ModelUsage {
                input: 900,
                output: 300,
                cache_creation: 0,
                cache_read: 0,
            },
        ));
        let result = ok(call::<AnalysisRun>(
            &client,
            json!({ "repoId": repo_id, "planId": plan_id, "acceptConsent": true }),
        )
        .await);
        assert_eq!(result["verdict"]["aiRisk"], "low");
        assert_eq!(result["servedModel"], "claude-opus-5-5");
        assert_eq!(model.requests().len(), 1);
        assert!(model.keys().iter().all(|k| k == &sentinel));
        assert!(http.requests().is_empty(), "the scripted model, never HTTP");
        assert_eq!(cli.calls(), 0, "the CLI backend is not used");
        rc.core.dispose().await;
    });
}

#[test]
fn the_default_backend_is_claude_code_with_no_key_and_a_reported_cost() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = two_commits(&iso);
        let model = Arc::new(FakeLanguageModel::new());
        let cli = Arc::new(FakeLanguageModel::new());
        cli.set_status(BackendStatus::Found {
            version: Some("2.1.316 (Claude Code)".into()),
            login: BackendLogin::LoggedIn,
            auth_method: Some("claude.ai".into()),
        });
        let secrets = Arc::new(InMemorySecretStore::new());
        let http = Arc::new(FakeHttpClient::new());
        let rc = boot(&iso, &spawn, (&model, &cli), &secrets, &http).await;
        let client = rc.core.client.clone();
        let status = ok(call::<AnalysisCliStatus>(&client, json!({})).await);
        assert_eq!(status["kind"], "found");
        assert_eq!(status["login"], "loggedIn");
        let opened =
            ok(call::<ReposOpen>(&client, json!({ "path": repo.path().to_string_lossy() })).await);
        let repo_id = opened["repoId"].as_str().unwrap().to_owned();
        let plan = ok(call::<AnalysisPrepare>(
            &client,
            json!({ "repoId": repo_id, "spec": { "kind": "commit", "oid": repo.oid("b") } }),
        )
        .await);
        assert_eq!(plan["backend"], "claude-code");
        assert!(plan["key"].is_null(), "no key for the CLI backend");
        assert!(plan["budgetUsd"].as_f64().unwrap() >= 0.5);
        let plan_id = plan["planId"].as_str().unwrap().to_owned();
        cli.push(
            ModelOutcome::text(
                "claude-opus-5-5",
                answer(),
                ModelUsage {
                    input: 2,
                    output: 74,
                    cache_creation: 1099,
                    cache_read: 0,
                },
            )
            .with_reported_cost(10_280),
        );
        let result = ok(call::<AnalysisRun>(
            &client,
            json!({ "repoId": repo_id, "planId": plan_id, "acceptConsent": true }),
        )
        .await);
        assert_eq!(result["backend"], "claude-code");
        assert_eq!(result["costReported"], true);
        assert!(result["exactInputTokens"].is_null());
        assert_eq!(cli.requests().len(), 1);
        assert_eq!(cli.count_requests().len(), 0);
        assert_eq!(model.calls(), 0, "the API backend is not used");
        assert_eq!(secrets.probes(), 0, "the keychain is never probed");
        assert!(http.requests().is_empty(), "never HTTP");
        rc.core.dispose().await;
    });
}

#[test]
fn the_cli_command_line_fits_every_platform_with_the_real_prompt_and_schema() {
    // The prompt goes on stdin; the command line carries the fixed system prompt and the schema.
    // Linux caps one string at 128 KiB (MAX_ARG_STRLEN), Windows a whole command line at 32 Ki
    // UTF-16 units; `check_args` enforces both and this keeps the real texts well inside them.
    let req = ModelRequest {
        model: "claude-opus-5-5".to_owned(),
        effort: Effort::Max,
        max_tokens: 32_000,
        system: vec![TextBlock::new(RULES), TextBlock::new(BOARDS)],
        user: vec![TextBlock::new("x".repeat(4 * 1024 * 1024))],
        output_schema: Some(Arc::from(SCHEMA)),
        fallback: true,
        max_budget_micro_usd: Some(100_000_000),
    };
    let args = analysis_args(&req);
    check_args(&args).unwrap();
    let total: usize = args.iter().map(String::len).sum();
    assert!(SCHEMA.len() < 64 * 1024, "schema {} bytes", SCHEMA.len());
    assert!(RULES.len() + BOARDS.len() < 64 * 1024);
    assert!(
        total < 24 * 1024,
        "argv {total} bytes leaves room under 32 KiB"
    );
    assert!(
        !args.iter().any(|a| a.len() > 1024 * 1024),
        "the 4 MiB prompt is not on the command line"
    );
    assert!(!args.iter().any(|a| a == "--bare"));
}
