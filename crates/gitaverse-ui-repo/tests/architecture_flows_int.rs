//! Flows with Claude through the real core behind the bridge, over a temporary copy of the
//! polyglot shop (version 3) of the fixtures, with the scripted models of both backends, an
//! in-memory keychain and a fake HTTP client: no request leaves the machine and no `claude`
//! runs. `prepare` and `preview` send nothing, `run` sends once after consent, `cached` reads
//! the stored result without a request, and clearing the cache removes it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-core integration tests: assertions, folders on disk"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_git_fixtures::arch::polyglot_repo;
use gitaverse_ports::{ModelRequest, ModelUsage};
use gitaverse_testing::{FakeHttpClient, FakeLanguageModel, InMemorySecretStore, ModelOutcome};
use gitaverse_ui_model::analysis::{AnalysisErrorKind, Backend, Phase};
use gitaverse_ui_model::architecture::{ArchModel, Origin};
use gitaverse_ui_model::{BridgeEvent, GitBridge};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use serde_json::json;
use support::{eventually, o, ok, parts, run};

const API_DB: &str = "rel:ctr:services/api#api->ctr:compose#db#readsWrites";
const API_QUEUE: &str = "rel:ctr:services/api#api->ctr:compose#redis#publishes";
const API: &str = "ctr:services/api#api";
const USER: &str = "act:user";
const DB: &str = "ctr:compose#db";
const REDIS: &str = "ctr:compose#redis";

/// What a test holds on to: the bridge over a real core, the fakes behind it, the shop's path
/// and its model as discovered.
struct Rig {
    rc: gitaverse_host::test_support::RealCore,
    bridge: RepoBridge,
    api: Arc<FakeLanguageModel>,
    cli: Arc<FakeLanguageModel>,
    secrets: Arc<InMemorySecretStore>,
    http: Arc<FakeHttpClient>,
    path: String,
    model: Arc<ArchModel>,
}

async fn boot(iso: &IsolatedGitEnv, spawn: &gitaverse_api::Spawner) -> Rig {
    let root = iso.root().join("shop");
    polyglot_repo(iso, &root, "v3").unwrap();
    let path = root.to_string_lossy().into_owned();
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
    let rc =
        gitaverse_host::test_support::boot_real_core(parts(iso), Arc::clone(spawn), move |opts| {
            opts.overrides.http = Some(h as _);
            opts.overrides.features.language_model = Some(a as _);
            opts.overrides.features.claude_code = Some(c as _);
            opts.overrides.features.secret_store = Some(s as _);
        })
        .await;
    let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
    bridge.set_worktree_files(Arc::new(OsFileSystem::new()));
    bridge.set_home_dir(iso.home().to_string_lossy().into_owned());
    let found = ok(bridge
        .architecture_discover(path.clone(), None, false, o())
        .await);
    Rig {
        rc,
        bridge,
        api,
        cli,
        secrets,
        http,
        path,
        model: found.model,
    }
}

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

fn sent_text(request: &ModelRequest) -> String {
    request
        .system
        .iter()
        .chain(&request.user)
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

impl Rig {
    /// Requests that reached either model, the HTTP client or the keychain.
    fn sent(&self) -> usize {
        self.cli.calls() + self.api.calls() + self.http.requests().len() + self.secrets.probes()
    }
}

#[test]
fn prepare_and_preview_send_nothing_and_run_with_consent_returns_the_flows() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let r = boot(&iso, &spawn).await;
        let events: Arc<Mutex<Vec<BridgeEvent>>> = Arc::default();
        let into = Arc::clone(&events);
        let _sub = r
            .bridge
            .subscribe(Box::new(move |e| into.lock().unwrap().push(e.clone())));

        // The plan: the windows of the shop's route files, with the cost and the consent.
        let plan = ok_plan(
            r.bridge
                .architecture_flows_prepare(r.path.clone(), Arc::clone(&r.model), vec![], o())
                .await,
        );
        let paths: Vec<&str> = plan.windows.iter().map(|w| &*w.path).collect();
        assert!(
            paths.contains(&"services/api/src/routes/auth.ts"),
            "{paths:?}"
        );
        assert!(plan.windows.iter().all(|w| w.lines > 0 && w.start > 0));
        assert_eq!(&*plan.windows[0].id, "W1");
        assert_eq!(plan.backend, Backend::ClaudeCode);
        assert!(!plan.consent.reasons.is_empty(), "the first send asks");
        assert_ne!(plan.included.len(), 0);
        let preview = ok(r
            .bridge
            .architecture_flows_preview(plan.plan_id.to_string(), o())
            .await);
        assert!(
            preview.contains("authRouter.post('/signup'"),
            "numbered source lines"
        );
        assert_eq!(r.sent(), 0, "prepare and preview stay local");

        // Without the user's yes nothing is sent.
        let refused = r
            .bridge
            .architecture_flows_run(plan.plan_id.to_string(), false, o())
            .await
            .unwrap_err();
        assert_eq!(refused.kind(), AnalysisErrorKind::ConsentRequired);
        assert_eq!(r.sent(), 0);

        // With it, one request: exactly the previewed prompt.
        r.cli.push(
            ModelOutcome::text("claude-opus-5-5", answer(), usage()).with_reported_cost(14_000),
        );
        let flows = r
            .bridge
            .architecture_flows_run(plan.plan_id.to_string(), true, o())
            .await
            .unwrap();
        assert_eq!(flows.flows.len(), 1);
        assert_eq!(&*flows.flows[0].title, "Sign up");
        assert_eq!(flows.flows[0].origin, Origin::Model);
        assert_eq!(flows.flows[0].steps.len(), 3);
        assert_eq!(flows.dropped.total(), 0);
        assert_eq!(flows.descriptions.len(), 1);
        assert_eq!(flows.usage.input, 3_000);
        assert!(flows.cost_reported);
        assert_eq!(&*flows.served_model, "claude-opus-5-5");
        let requests = r.cli.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(sent_text(&requests[0]), &*preview);
        assert_eq!(r.api.calls(), 0, "the API backend is not used");
        assert!(r.http.requests().is_empty(), "never HTTP");

        // The phases reached the bridge, in order.
        eventually(|| {
            let seen = Arc::clone(&events);
            async move { phases(&seen).contains(&Phase::Done) }
        })
        .await;
        let seen = phases(&events);
        assert_eq!(seen, [Phase::Waiting, Phase::Validating, Phase::Done]);
        r.rc.core.dispose().await;
    });
}

fn ok_plan(
    r: Result<
        gitaverse_ui_model::architecture::ArchFlowsPlan,
        gitaverse_ui_model::analysis::AnalysisError,
    >,
) -> gitaverse_ui_model::architecture::ArchFlowsPlan {
    r.unwrap_or_else(|e| panic!("expected a plan, got {:?}: {}", e.kind(), e.message))
}

fn phases(events: &Mutex<Vec<BridgeEvent>>) -> Vec<Phase> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            BridgeEvent::ArchitectureFlowsProgress { phase, .. } => Some(*phase),
            _ => None,
        })
        .collect()
}

#[test]
fn the_cached_lookup_returns_the_flows_without_a_request_and_clearing_the_cache_removes_them() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let r = boot(&iso, &spawn).await;
        // Nothing stored yet.
        let none = ok(r
            .bridge
            .architecture_flows_cached(r.path.clone(), Arc::clone(&r.model), o())
            .await);
        assert!(none.is_none());

        let plan = ok_plan(
            r.bridge
                .architecture_flows_prepare(r.path.clone(), Arc::clone(&r.model), vec![], o())
                .await,
        );
        r.cli
            .push(ModelOutcome::text("claude-opus-5-5", answer(), usage()));
        r.bridge
            .architecture_flows_run(plan.plan_id.to_string(), true, o())
            .await
            .unwrap();
        assert_eq!(r.cli.requests().len(), 1);

        // Found again against the model: no request, no file read by the model.
        let before = r.cli.calls() + r.api.calls();
        let cached = ok(r
            .bridge
            .architecture_flows_cached(r.path.clone(), Arc::clone(&r.model), o())
            .await)
        .expect("the paid result is kept");
        assert_eq!(&*cached.result.flows[0].title, "Sign up");
        assert_eq!(cached.left_out, 0);
        assert!(cached.made_at_ms > 1_000_000_000_000, "in milliseconds");
        assert_eq!(r.cli.calls() + r.api.calls(), before, "no request");
        assert!(r.http.requests().is_empty(), "never HTTP");

        // A fresh preparation of the same prompt is a cache hit: no consent, no new request.
        let again = ok_plan(
            r.bridge
                .architecture_flows_prepare(r.path.clone(), Arc::clone(&r.model), vec![], o())
                .await,
        );
        assert_eq!(again.consent.reasons.len(), 0);

        // Clearing the cache (the wave 4 path) removes the stored flows.
        ok(r.bridge.analysis_clear_cache(o()).await);
        let gone = ok(r
            .bridge
            .architecture_flows_cached(r.path.clone(), Arc::clone(&r.model), o())
            .await);
        assert!(gone.is_none(), "the cache was emptied");
        assert_eq!(r.cli.requests().len(), 1, "nothing was sent again");
        r.rc.core.dispose().await;
    });
}

#[test]
fn analysis_turned_off_answers_the_disabled_reason_and_sends_nothing() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let r = boot(&iso, &spawn).await;
        let plan = ok_plan(
            r.bridge
                .architecture_flows_prepare(r.path.clone(), Arc::clone(&r.model), vec![], o())
                .await,
        );
        ok(r.bridge
            .set_analysis_setting(
                None,
                gitaverse_ui_model::analysis::AnalysisSettingChange::EnabledGlobal(false),
                o(),
            )
            .await);
        let off = r
            .bridge
            .architecture_flows_prepare(r.path.clone(), Arc::clone(&r.model), vec![], o())
            .await
            .unwrap_err();
        assert_eq!(off.kind(), AnalysisErrorKind::Disabled);
        let run_off = r
            .bridge
            .architecture_flows_run(plan.plan_id.to_string(), true, o())
            .await
            .unwrap_err();
        assert_eq!(run_off.kind(), AnalysisErrorKind::Disabled);
        assert_eq!(r.sent(), 0);
        r.rc.core.dispose().await;
    });
}
