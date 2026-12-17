//! Flows with Claude through `create_core`'s own client: prepare, preview and run on a
//! repository made from the polyglot v3 fixture, with the scripted models of both backends, an
//! in-memory keychain and a fake HTTP client, so no request leaves the machine and no `claude`
//! runs. Also the size of the Claude Code command line with the real flows prompt and schema.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git tests: assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_adapter_claude::{analysis_args, check_args};
use gitaverse_application::architecture::model::ArchModel;
use gitaverse_application::architecture::{FLOWS_SCHEMA, FLOWS_SYSTEM_RULES, FLOWS_SYSTEM_TASK};
use gitaverse_git_fixtures::arch::polyglot_repo;
use gitaverse_host::methods::{
    ArchitectureDiscover, ArchitectureFlowsCached, ArchitectureFlowsPrepare,
    ArchitectureFlowsPreview, ArchitectureFlowsRun, SettingsSet,
};
use gitaverse_ports::{Effort, ModelRequest, ModelUsage, TextBlock};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use gitaverse_testing::{FakeHttpClient, FakeLanguageModel, InMemorySecretStore, ModelOutcome};
use serde_json::{Value, json};
use support::features::{BootOptions, FeatureCore, TransportKind, boot_feature_core};
use support::{call, ok, run};

struct Rig {
    core: FeatureCore,
    api: Arc<FakeLanguageModel>,
    cli: Arc<FakeLanguageModel>,
    secrets: Arc<InMemorySecretStore>,
    http: Arc<FakeHttpClient>,
    repo_id: String,
    model: ArchModel,
}

async fn boot(iso: &IsolatedGitEnv, spawn: &gitaverse_api::Spawner) -> Rig {
    let api = Arc::new(FakeLanguageModel::new());
    let cli = Arc::new(FakeLanguageModel::new());
    let secrets = Arc::new(InMemorySecretStore::new());
    let http = Arc::new(FakeHttpClient::new());
    let (a, c, s, h) = (
        Arc::clone(&api),
        Arc::clone(&cli),
        Arc::clone(&secrets),
        Arc::clone(&http),
    );
    let core = boot_feature_core(
        iso,
        TransportKind::InProcess,
        spawn,
        BootOptions {
            events: vec!["architecture.flows.progress"],
            ..BootOptions::default()
        },
        move |o| {
            o.overrides.http = Some(h as _);
            o.overrides.features.language_model = Some(a as _);
            o.overrides.features.claude_code = Some(c as _);
            o.overrides.features.secret_store = Some(s as _);
        },
    )
    .await;
    let repo = iso.root().join("shop");
    polyglot_repo(iso, &repo, "v3").unwrap();
    let repo_id = core.open(&repo).await;
    let found = ok(call::<ArchitectureDiscover>(
        &core.client,
        json!({ "root": repo.to_string_lossy(), "repoId": repo_id }),
    )
    .await);
    let model: ArchModel = serde_json::from_value(found["model"].clone()).unwrap();
    Rig {
        core,
        api,
        cli,
        secrets,
        http,
        repo_id,
        model,
    }
}

const API_DB: &str = "rel:ctr:services/api#api->ctr:compose#db#readsWrites";
const API_QUEUE: &str = "rel:ctr:services/api#api->ctr:compose#redis#publishes";
const API: &str = "ctr:services/api#api";
const USER: &str = "act:user";
const DB: &str = "ctr:compose#db";
const REDIS: &str = "ctr:compose#redis";

/// A scripted answer about the shop's sign-up, citing ids of the request.
fn answer() -> String {
    json!({
        "flows": [{
            "title": "Sign up",
            "kind": "auth",
            "steps": [
                { "from": USER, "to": API, "message": "POST /auth/signup", "kind": "request", "cites": ["P3"] },
                { "from": API, "to": DB, "message": "Create the user", "kind": "store", "cites": [API_DB] },
                { "from": API, "to": REDIS, "message": "Queue the welcome email", "kind": "publish", "cites": [API_QUEUE] }
            ],
            "branches": [],
            "note": ""
        }],
        "descriptions": [
            { "container": API, "text": "The shop's HTTP API.", "cites": ["P3"] }
        ]
    })
    .to_string()
}

fn usage() -> ModelUsage {
    ModelUsage {
        input: 3_000,
        output: 600,
        cache_creation: 0,
        cache_read: 0,
    }
}

fn prepare_params(r: &Rig) -> Value {
    json!({ "repoId": r.repo_id, "model": r.model, "excluded": [] })
}

fn sent_text(request: &ModelRequest) -> String {
    request
        .system
        .iter()
        .chain(&request.user)
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[test]
fn prepare_preview_and_run_round_trip_with_a_scripted_model() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let r = boot(&iso, &spawn).await;
        let client = r.core.client.clone();
        assert!(!r.model.containers.is_empty(), "the fixture has containers");

        // The plan, local: the windows of the shop's route files, nothing unreadable.
        let plan = ok(call::<ArchitectureFlowsPrepare>(&client, prepare_params(&r)).await);
        let plan_id = plan["plan"]["planId"].as_str().unwrap().to_owned();
        let windows = plan["windows"].as_array().unwrap();
        assert_eq!(windows[0]["id"], "W1");
        let paths: Vec<&str> = windows
            .iter()
            .map(|w| w["path"].as_str().unwrap())
            .collect();
        assert!(
            paths.contains(&"services/api/src/routes/auth.ts"),
            "{paths:?}"
        );
        assert!(paths.contains(&"services/worker/src/index.ts"), "{paths:?}");
        assert_eq!(plan["unreadable"], json!([]));
        assert_eq!(plan["plan"]["backend"], "claude-code");
        assert!(plan["plan"]["key"].is_null(), "no key for the CLI backend");
        assert_eq!(plan["plan"]["consent"]["kind"], "required");
        let preview =
            ok(call::<ArchitectureFlowsPreview>(&client, json!({ "planId": plan_id })).await);
        let text = preview["text"].as_str().unwrap().to_owned();
        assert!(
            text.contains("authRouter.post('/signup'"),
            "numbered source lines"
        );
        assert!(text.contains("# windows"));
        assert_eq!(
            r.cli.calls() + r.api.calls(),
            0,
            "prepare and preview stay local"
        );

        // No consent, nothing sent.
        let refused = call::<ArchitectureFlowsRun>(
            &client,
            json!({ "planId": plan_id, "acceptConsent": false }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.details["analysis"], Value::from("consent_required"));
        assert_eq!(r.cli.calls() + r.api.calls(), 0);

        // With consent, one request: the previewed prompt, the schema, no HTTP, no key.
        r.cli.push(
            ModelOutcome::text("claude-opus-5-5", answer(), usage()).with_reported_cost(14_000),
        );
        let result = ok(call::<ArchitectureFlowsRun>(
            &client,
            json!({ "planId": plan_id, "acceptConsent": true }),
        )
        .await);
        assert_eq!(result["flows"][0]["title"], "Sign up");
        assert_eq!(result["flows"][0]["origin"], "model");
        assert_eq!(result["flows"][0]["steps"].as_array().unwrap().len(), 3);
        assert_eq!(
            result["dropped"],
            json!({ "steps": 0, "flows": 0, "descriptions": 0 })
        );
        assert_eq!(result["backend"], "claude-code");
        assert_eq!(result["costReported"], true);
        assert_eq!(result["servedModel"], "claude-opus-5-5");
        let requests = r.cli.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            sent_text(&requests[0]),
            text,
            "what was previewed is what was sent"
        );
        assert_eq!(requests[0].output_schema.as_deref(), Some(FLOWS_SCHEMA));
        assert_eq!(r.api.calls(), 0, "the API backend is not used");
        assert!(r.http.requests().is_empty(), "never HTTP");
        assert_eq!(r.secrets.probes(), 0, "the keychain is never probed");

        // The phases reached every connection, in order, ending with done.
        support::eventually(|| support::seen(&r.core.events, "architecture.flows.progress")).await;
        support::eventually(|| {
            support::payloads(&r.core.events, "architecture.flows.progress")
                .iter()
                .any(|p| p["phase"] == "done")
        })
        .await;
        let phases: Vec<String> = support::payloads(&r.core.events, "architecture.flows.progress")
            .iter()
            .map(|p| p["phase"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(phases, ["waiting", "validating", "done"]);

        // The paid result is kept: found again against the model, then prepared as a cache hit.
        let cached = ok(call::<ArchitectureFlowsCached>(
            &client,
            json!({ "repoId": r.repo_id, "model": r.model }),
        )
        .await);
        assert_eq!(cached["result"]["flows"][0]["title"], "Sign up");
        assert_eq!(cached["leftOut"], 0);
        let again = ok(call::<ArchitectureFlowsPrepare>(&client, prepare_params(&r)).await);
        assert_eq!(again["plan"]["cached"], true);
        assert_eq!(again["plan"]["consent"]["kind"], "notNeeded");
        assert_eq!(r.cli.requests().len(), 1);
        r.core.dispose().await;
    });
}

#[test]
fn with_analysis_off_prepare_answers_the_disabled_reason_and_nothing_is_sent() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let r = boot(&iso, &spawn).await;
        let client = r.core.client.clone();
        let plan = ok(call::<ArchitectureFlowsPrepare>(&client, prepare_params(&r)).await);
        let plan_id = plan["plan"]["planId"].as_str().unwrap().to_owned();
        ok(call::<SettingsSet>(
            &client,
            json!({ "key": "analysis.enabled", "value": false }),
        )
        .await);
        let off = call::<ArchitectureFlowsPrepare>(&client, prepare_params(&r))
            .await
            .unwrap_err();
        assert_eq!(off.details["analysis"], Value::from("disabled"));
        assert_eq!(off.message.key, "analysis.disabled");
        let preview = call::<ArchitectureFlowsPreview>(&client, json!({ "planId": plan_id }))
            .await
            .unwrap_err();
        assert_eq!(preview.details["analysis"], Value::from("disabled"));
        let sent = call::<ArchitectureFlowsRun>(
            &client,
            json!({ "planId": plan_id, "acceptConsent": true }),
        )
        .await
        .unwrap_err();
        assert_eq!(sent.details["analysis"], Value::from("disabled"));
        let cached = call::<ArchitectureFlowsCached>(
            &client,
            json!({ "repoId": r.repo_id, "model": r.model }),
        )
        .await
        .unwrap_err();
        assert_eq!(cached.details["analysis"], Value::from("disabled"));
        assert_eq!(r.cli.calls() + r.api.calls(), 0);
        assert!(r.http.requests().is_empty(), "never HTTP");
        r.core.dispose().await;
    });
}

#[test]
fn the_api_key_backend_without_a_key_stops_before_any_request() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let r = boot(&iso, &spawn).await;
        let client = r.core.client.clone();
        ok(call::<SettingsSet>(
            &client,
            json!({ "key": "analysis.backend", "value": "api-key" }),
        )
        .await);
        let plan = ok(call::<ArchitectureFlowsPrepare>(&client, prepare_params(&r)).await);
        assert_eq!(plan["plan"]["backend"], "api-key");
        assert_eq!(plan["plan"]["key"]["source"], "none");
        let plan_id = plan["plan"]["planId"].as_str().unwrap().to_owned();
        let e = call::<ArchitectureFlowsRun>(
            &client,
            json!({ "planId": plan_id, "acceptConsent": true }),
        )
        .await
        .unwrap_err();
        assert_eq!(e.details["analysis"], Value::from("no_key"));
        assert_eq!(r.cli.calls() + r.api.calls(), 0);
        assert!(r.http.requests().is_empty(), "never HTTP");
        r.core.dispose().await;
    });
}

#[test]
fn the_cli_command_line_fits_every_platform_with_the_real_flows_prompt_and_schema() {
    // The prompt goes on stdin; the command line carries the two fixed system blocks and the
    // schema. `check_args` enforces the Linux and Windows limits; this keeps the real texts well
    // inside them, as the analysis does.
    let req = ModelRequest {
        model: "claude-opus-5-5".to_owned(),
        effort: Effort::Max,
        max_tokens: 32_000,
        system: vec![
            TextBlock::new(FLOWS_SYSTEM_RULES),
            TextBlock::new(FLOWS_SYSTEM_TASK),
        ],
        user: vec![TextBlock::new("x".repeat(4 * 1024 * 1024))],
        output_schema: Some(Arc::from(FLOWS_SCHEMA)),
        fallback: true,
        max_budget_micro_usd: Some(100_000_000),
    };
    let args = analysis_args(&req);
    check_args(&args).unwrap();
    let total: usize = args.iter().map(String::len).sum();
    assert!(
        FLOWS_SCHEMA.len() < 64 * 1024,
        "schema {} bytes",
        FLOWS_SCHEMA.len()
    );
    assert!(FLOWS_SYSTEM_RULES.len() + FLOWS_SYSTEM_TASK.len() < 64 * 1024);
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
