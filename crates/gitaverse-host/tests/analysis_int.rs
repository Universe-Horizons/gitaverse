//! "Analyse with Claude" through `create_core`: prepare, preview and run over the core's own
//! client with a scripted model, an in-memory keychain and a fake environment, so no request
//! leaves the machine and no keychain is touched.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git tests: assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_api::Spawner;
use gitaverse_git_fixtures::{CommitOptions, RepoFixture};
use gitaverse_host::methods::{
    AnalysisKeySet, AnalysisKeyStatus, AnalysisPrepare, AnalysisPreview, AnalysisRun, ReposOpen,
};
use gitaverse_host::test_support::{RealCore, boot_real_core};
use gitaverse_ports::ModelUsage;
use gitaverse_test_support::git_env::IsolatedGitEnv;
use gitaverse_testing::{FakeHttpClient, FakeLanguageModel, InMemorySecretStore, ModelOutcome};
use serde_json::{Value, json};
use support::features::parts;
use support::{call, ok, run};

async fn boot(
    iso: &IsolatedGitEnv,
    spawn: &Spawner,
    model: &Arc<FakeLanguageModel>,
    secrets: &Arc<InMemorySecretStore>,
    http: &Arc<FakeHttpClient>,
) -> RealCore {
    let (m, s, h) = (Arc::clone(model), Arc::clone(secrets), Arc::clone(http));
    boot_real_core(parts(iso), Arc::clone(spawn), move |o| {
        o.overrides.http = Some(h as _);
        o.overrides.features.language_model = Some(m as _);
        o.overrides.features.secret_store = Some(s as _);
    })
    .await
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
        let secrets = Arc::new(InMemorySecretStore::new());
        let http = Arc::new(FakeHttpClient::new());
        let rc = boot(&iso, &spawn, &model, &secrets, &http).await;
        let client = rc.core.client.clone();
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
        rc.core.dispose().await;
    });
}
