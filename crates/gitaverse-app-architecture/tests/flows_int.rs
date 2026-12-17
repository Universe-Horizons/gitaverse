//! Flows with Claude on real files and real git (an isolated environment): the shop of the
//! architecture fixtures (v3) as a repository, discovered for real, with scripted language
//! models (one per backend), an in-memory keychain, a fake environment and an in-memory document
//! store. No test reaches a model, the keychain or the network; credential-looking text is built
//! at run time (the tree's secret scan reads this file too).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the fixture is edited with std::fs (the crate under \
              test still does no I/O)"
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_app_analysis::{
    AnalysisBackend, AnalysisSettings, AnalysisSettingsSource, ConsentNeed, ConsentReason,
    ExcludeReason, InlinePool, KEY_ENV, ModelGateway, Phase, RepoResolver, analysis_reason,
    repo_key,
};
use gitaverse_app_architecture::model::{ArchModel, BranchKind, ElementId, FlowKind, Origin};
use gitaverse_app_architecture::{
    ArchSettingsSource, ArchitectureDeps, ArchitectureService, FlowsPlan, FlowsResult, Progress,
};
use gitaverse_application_testing::{RealGitEngineOptions, real_git_engine_factory};
use gitaverse_change_map::LayerMap;
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_git_fixtures::arch::polyglot_repo;
use gitaverse_git_fixtures::{FixtureEnv, GitRunOptions, IsolatedGitEnv, run_git_ok};
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ErrorCode, Result};
use gitaverse_ports::{
    DocumentStorePort, Effort, EnvPort, FileSystemPort, GitEngine, ModelStopReason, ModelUsage,
    SecretStorePort, SecureRandomPort,
};
use gitaverse_testing::{
    FakeClock, FakeEnv, FakeLanguageModel, InMemoryDocumentStore, InMemorySecretStore, ModelOutcome,
};
use serde_json::{Value, json};

const MODEL: &str = "claude-opus-5-5";
const CHECKOUT: &str = "services/api/src/routes/checkout.ts";
const WEBHOOKS: &str = "services/api/src/routes/webhooks.ts";
const ORDERS: &str = "services/api/src/routes/orders.ts";
const WORKER: &str = "services/worker/src/index.ts";
/// The word every value of the shop's env and compose files starts with.
const MARKER: &str = "placeholder-value";

struct Fixed {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl RepoResolver for Fixed {
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        (id == &self.info.id).then(|| (self.info.clone(), self.engine.clone()))
    }
}

struct NoLayers;

impl ArchSettingsSource for NoLayers {
    fn layers(&self, _root: &str) -> Option<LayerMap> {
        None
    }
}

struct Settings(Mutex<AnalysisSettings>);

impl AnalysisSettingsSource for Settings {
    fn read(&self, _repo_path: &str) -> AnalysisSettings {
        self.0.lock().unwrap().clone()
    }
}

struct Counter(Mutex<u8>);

impl SecureRandomPort for Counter {
    fn bytes(&self, length: usize) -> Result<Vec<u8>> {
        let mut n = self.0.lock().unwrap();
        *n = n.wrapping_add(1);
        Ok(vec![*n; length])
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn quiet(_: Progress) {}

fn no_phase(_: Phase) {}

fn git(env: &IsolatedGitEnv, root: &Path, args: &[&str]) {
    let env = FixtureEnv::from(env);
    let options = GitRunOptions {
        cwd: Some(root),
        ..GitRunOptions::new(env.env())
    };
    run_git_ok(env.git(), args, &options).unwrap();
}

struct Rig {
    _env: IsolatedGitEnv,
    root: PathBuf,
    service: ArchitectureService,
    api: Arc<FakeLanguageModel>,
    cli: Arc<FakeLanguageModel>,
    store: Arc<InMemoryDocumentStore>,
    settings: Arc<Settings>,
    info: RepositoryInfo,
    model: ArchModel,
}

impl Rig {
    fn id(&self) -> &RepoId {
        &self.info.id
    }

    fn set(&self, f: impl FnOnce(&mut AnalysisSettings)) {
        f(&mut self.settings.0.lock().unwrap());
    }

    async fn discover(&self) -> ArchModel {
        self.service
            .discover(&self.root.to_string_lossy(), Some(self.id()), &quiet, &o())
            .await
            .unwrap()
            .model
    }

    async fn prepare(&self) -> Result<FlowsPlan> {
        self.prepare_without(&[]).await
    }

    async fn prepare_without(&self, toggled: &[String]) -> Result<FlowsPlan> {
        self.service
            .prepare_flows(self.id(), &self.model, toggled, &o())
            .await
    }

    async fn run(&self, plan: &FlowsPlan, accept: bool) -> Result<FlowsResult> {
        self.service
            .run_flows(&plan.plan.plan_id, accept, &no_phase, &o())
            .await
    }

    fn calls(&self) -> usize {
        self.api.calls() + self.cli.calls()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn usage() -> ModelUsage {
    ModelUsage {
        input: 4_000,
        output: 900,
        cache_creation: 0,
        cache_read: 0,
    }
}

/// The shop v3 as a repository, with a `.env` holding a value (git ignores it), discovered, and
/// the service over the OS file system and the real engine.
async fn rig() -> Rig {
    let env = IsolatedGitEnv::new();
    let root = env.root().join("shop");
    polyglot_repo(&env, &root, "v3").unwrap();
    std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(
        root.join(".env"),
        format!("STRIPE_SECRET_KEY={MARKER}-local-stripe\n"),
    )
    .unwrap();
    git(&env, &root, &["add", ".gitignore"]);
    git(&env, &root, &["commit", "-q", "-m", "Ignore the env file"]);

    let engines = real_git_engine_factory(&env, RealGitEngineOptions::default())
        .await
        .unwrap();
    let engine = engines.engine();
    let info = engine.discovery.discover(&root, &o()).await.unwrap();
    let api = Arc::new(FakeLanguageModel::new());
    let cli = Arc::new(FakeLanguageModel::new());
    let mut fake_env = FakeEnv::new();
    let key = ["flows", "-int", "-placeholder-value-", "7"].concat();
    fake_env.set(KEY_ENV, Some(&key));
    let gateway = Arc::new(ModelGateway::new(
        Arc::clone(&api) as _,
        Arc::clone(&cli) as _,
        Arc::new(InMemorySecretStore::new()) as Arc<dyn SecretStorePort>,
        Arc::new(fake_env) as Arc<dyn EnvPort>,
    ));
    let settings = Arc::new(Settings(Mutex::new(AnalysisSettings {
        model: MODEL.to_owned(),
        ..AnalysisSettings::default()
    })));
    let store = Arc::new(InMemoryDocumentStore::new());
    let service = ArchitectureService::new(ArchitectureDeps {
        fs: Arc::new(OsFileSystem::new()) as Arc<dyn FileSystemPort>,
        repos: Arc::new(Fixed {
            info: info.clone(),
            engine,
        }),
        settings: Arc::new(NoLayers),
        documents: Arc::clone(&store) as Arc<dyn DocumentStorePort>,
        clock: Arc::new(FakeClock::new()),
        pool: Arc::new(InlinePool),
        gateway: Some(gateway),
        analysis_settings: Arc::clone(&settings) as Arc<dyn AnalysisSettingsSource>,
        random: Arc::new(Counter(Mutex::new(0))),
    });
    let mut rig = Rig {
        _env: env,
        root,
        service,
        api,
        cli,
        store,
        settings,
        info,
        model: ArchModel::default(),
    };
    rig.model = rig.discover().await;
    rig
}

fn api() -> ElementId {
    ElementId::container("services/api", "api")
}

fn worker() -> ElementId {
    ElementId::container("services/worker", "worker")
}

/// The id the prompt gives the window of `path` that holds `line`.
fn window(plan: &FlowsPlan, path: &str, line: u32) -> String {
    plan.windows
        .iter()
        .find(|w| w.path == path && w.start <= line && line < w.start + w.lines)
        .unwrap_or_else(|| panic!("no window of {path}:{line} in {:?}", plan.windows))
        .id
        .clone()
}

/// The id the prompt gives the entry point of `container` at `path` (P1, P2, ... in the order
/// of the model's containers and their entry points).
fn entry_point(model: &ArchModel, path: &str) -> String {
    let mut n = 0;
    for c in &model.containers {
        for e in &c.entrypoints {
            n += 1;
            if &*e.path == path {
                return format!("P{n}");
            }
        }
    }
    panic!("no entry point {path}")
}

fn step(from: &str, to: &str, message: &str, kind: &str, cites: &[&str]) -> Value {
    json!({ "from": from, "to": to, "message": message, "kind": kind, "cites": cites })
}

/// A hand-written good answer for the shop: the checkout with its failure branch, the Stripe
/// webhook with its bad signature, and the email job with its retries.
fn good_answer(r: &Rig, plan: &FlowsPlan) -> String {
    let (a, w) = (api(), worker());
    let (a, w) = (a.as_str(), w.as_str());
    let checkout = window(plan, CHECKOUT, 12);
    let hooks = window(plan, WEBHOOKS, 12);
    let jobs = window(plan, WORKER, 9);
    let p_checkout = entry_point(&r.model, "/checkout");
    let p_hook = entry_point(&r.model, "/webhooks/stripe");
    json!({
        "flows": [
            {
                "title": "Checkout",
                "kind": "payment",
                "steps": [
                    step("act:user", a, "POST /checkout", "request", &[&p_checkout]),
                    step(a, "ext:stripe", "Create a payment intent", "request", &[&checkout]),
                    step(a, "ctr:compose#redis", "Queue the receipt email", "publish", &[&checkout]),
                    step(a, "act:user", "201 with the client secret", "response", &[&checkout])
                ],
                "branches": [
                    {
                        "after_step": 1, "kind": "failure", "condition": "the payment fails",
                        "steps": [ step(a, "act:user", "402 payment failed", "response", &[&checkout]) ],
                        "cites": [checkout]
                    }
                ],
                "note": ""
            },
            {
                "title": "Stripe webhook",
                "kind": "webhook",
                "steps": [
                    step("ext:stripe", a, "POST /webhooks/stripe", "request", &[&p_hook, &hooks]),
                    step(a, "ctr:compose#db", "Record the event once", "store", &[&hooks])
                ],
                "branches": [
                    { "after_step": 0, "kind": "failure", "condition": "the signature is wrong", "steps": [], "cites": [hooks] }
                ],
                "note": ""
            },
            {
                "title": "Email job",
                "kind": "backgroundJob",
                "steps": [
                    step(w, "ctr:compose#redis", "Take the next email job", "consume", &[&jobs]),
                    step(w, "ext:sendgrid", "Send the email", "async", &[&jobs])
                ],
                "branches": [
                    { "after_step": 1, "kind": "retry", "condition": "sending fails, five attempts", "steps": [], "cites": [jobs] }
                ],
                "note": ""
            }
        ],
        "descriptions": []
    })
    .to_string()
}

fn reason(e: &AppError) -> Option<&str> {
    analysis_reason(e)
}

#[test]
fn prepare_and_preview_never_call_the_model_and_the_first_run_needs_consent() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        let paths: Vec<&str> = plan.windows.iter().map(|w| w.path.as_str()).collect();
        assert!(paths.contains(&CHECKOUT) && paths.contains(&WEBHOOKS) && paths.contains(&WORKER));
        assert!(
            paths.iter().all(|p| p.starts_with("services/")),
            "{paths:?}"
        );
        assert_eq!(plan.unreadable.len(), 0);
        r.service.preview_flows(&plan.plan.plan_id).unwrap();
        // The API key backend counts tokens only after consent, never in prepare.
        r.set(|s| s.backend = AnalysisBackend::ApiKey);
        let api_plan = r.prepare().await.unwrap();
        r.service.preview_flows(&api_plan.plan.plan_id).unwrap();
        assert_eq!(r.calls(), 0, "prepare and preview are local");
        r.set(|s| s.backend = AnalysisBackend::ClaudeCode);

        match &plan.plan.consent {
            ConsentNeed::Required { reasons, .. } => {
                assert!(reasons.contains(&ConsentReason::First));
            }
            ConsentNeed::NotNeeded => panic!("the first run asks"),
        }
        r.cli
            .push(ModelOutcome::text(MODEL, good_answer(&r, &plan), usage()));
        let e = r.run(&plan, false).await.unwrap_err();
        assert_eq!(reason(&e), Some("consent_required"));
        assert_eq!(r.calls(), 0, "nothing is sent without consent");
    });
}

#[test]
fn consent_then_run_sends_the_previewed_prompt_and_verifies_the_flows() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        let preview = r.service.preview_flows(&plan.plan.plan_id).unwrap();
        r.cli.push(
            ModelOutcome::text(MODEL, good_answer(&r, &plan), usage()).with_reported_cost(31_000),
        );
        let result = r.run(&plan, true).await.unwrap();
        let sent = r.cli.requests();
        assert_eq!(sent.len(), 1);
        let text: Vec<&str> = sent[0]
            .system
            .iter()
            .chain(&sent[0].user)
            .map(|b| b.text.as_str())
            .collect();
        assert_eq!(
            text.join("\n\n"),
            &*preview,
            "the previewed prompt is the one sent"
        );

        assert_eq!(
            result.dropped.steps + result.dropped.flows,
            0,
            "{:?}",
            result.dropped
        );
        let flows: Vec<(&str, FlowKind)> =
            result.flows.iter().map(|f| (&*f.title, f.kind)).collect();
        assert_eq!(
            flows,
            [
                ("Checkout", FlowKind::Payment),
                ("Stripe webhook", FlowKind::Webhook),
                ("Email job", FlowKind::BackgroundJob)
            ]
        );
        let checkout = &result.flows[0];
        assert_eq!(checkout.origin, Origin::Model);
        assert_eq!(checkout.note, None);
        assert_eq!(checkout.branches[0].kind, BranchKind::Failure);
        assert_eq!(&*checkout.branches[0].condition, "the payment fails");
        let cited: Vec<&str> = checkout.steps[1]
            .evidence
            .iter()
            .map(|e| &*e.path)
            .collect();
        assert_eq!(cited, [CHECKOUT], "a window became evidence");
        let lines = checkout.steps[1].evidence[0].lines.unwrap();
        assert!(lines.start <= 12 && 12 < lines.start + lines.lines);
        let webhook = &result.flows[1];
        assert_eq!(webhook.participants[0].as_str(), "ext:stripe");
        assert!(
            webhook.steps[0]
                .evidence
                .iter()
                .any(|e| &*e.path == WEBHOOKS)
        );
        assert_eq!(result.cost_usd, Some(0.031));
        assert!(result.cost_reported);
        // The flows become part of the model the view shows.
        let saved = ArchModel {
            flows: result.flows.clone(),
            ..ArchModel::default()
        };
        let (shown, left_out) = gitaverse_app_architecture::model::carry_flows(&r.model, &saved);
        assert_eq!(left_out, 0);
        gitaverse_app_architecture::model::validate(&shown).unwrap();

        // The same plan again: answered from the cache, no request.
        let calls = r.calls();
        let again = r.run(&plan, false).await.unwrap();
        assert_eq!(again, result);
        assert_eq!(r.calls(), calls);
        let prepared = r.prepare().await.unwrap();
        assert!(prepared.plan.cached);
        assert_eq!(prepared.plan.consent, ConsentNeed::NotNeeded);
    });
}

#[test]
fn an_unrelated_file_keeps_the_cached_flows_and_a_changed_effort_asks_again() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        r.cli
            .push(ModelOutcome::text(MODEL, good_answer(&r, &plan), usage()));
        let result = r.run(&plan, true).await.unwrap();
        r.write("docs/notes.md", "# Notes\n\nNothing about the code.\n");
        let model = r.discover().await;
        let cached = r
            .service
            .cached_flows(r.id(), &model, &o())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cached.result, result);
        assert_eq!(cached.left_out, 0);
        assert_eq!(r.calls(), 1);

        r.set(|s| s.effort = Effort::High);
        let plan = r.prepare().await.unwrap();
        match &plan.plan.consent {
            ConsentNeed::Required { reasons, .. } => {
                assert!(
                    reasons.contains(&ConsentReason::EffortChanged),
                    "{reasons:?}"
                );
            }
            ConsentNeed::NotNeeded => panic!("a changed effort asks again"),
        }
        assert!(!plan.plan.cached, "another effort is another request");
    });
}

#[test]
fn a_changed_analysis_prompt_version_never_asks_again_for_flows() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        r.cli
            .push(ModelOutcome::text(MODEL, good_answer(&r, &plan), usage()));
        r.run(&plan, true).await.unwrap();
        // The analysis' own consent, of another prompt version.
        let name = format!("analysis-consent/{}", repo_key(&r.info));
        let doc = json!({
            "atMs": 1, "promptVersion": 999, "model": MODEL, "effort": "medium", "bytes": 1,
            "paths": [], "backend": "claude-code"
        });
        r.store.write(&name, &doc, None, &o()).await.unwrap();
        let again = r.prepare().await.unwrap();
        assert_eq!(again.plan.consent, ConsentNeed::NotNeeded);
    });
}

#[test]
fn every_request_that_sends_asks_even_after_consent() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        r.cli
            .push(ModelOutcome::text(MODEL, good_answer(&r, &plan), usage()));
        r.run(&plan, true).await.unwrap();
        assert_eq!(r.calls(), 1);
        // An edited cited line, everything else the same: the record would let it through.
        let path = r.root.join(CHECKOUT);
        let text = std::fs::read_to_string(&path).unwrap();
        r.write(CHECKOUT, &text.replacen('\n', " // edited\n", 1));
        let plan = r.prepare().await.unwrap();
        assert!(!plan.plan.cached, "another request");
        assert_eq!(
            plan.plan.consent,
            ConsentNeed::Required {
                reasons: vec![ConsentReason::EveryRequest],
                new_paths: 0,
            }
        );
        r.cli
            .push(ModelOutcome::text(MODEL, good_answer(&r, &plan), usage()));
        let e = r.run(&plan, false).await.unwrap_err();
        assert_eq!(reason(&e), Some("consent_required"));
        assert_eq!(r.calls(), 1, "nothing sent without the dialog");
        r.run(&plan, true).await.unwrap();
        assert_eq!(r.calls(), 2, "sent once accepted");
    });
}

#[test]
fn a_cached_answer_needs_no_consent_and_sends_nothing() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        r.cli
            .push(ModelOutcome::text(MODEL, good_answer(&r, &plan), usage()));
        let result = r.run(&plan, true).await.unwrap();
        let again = r.prepare().await.unwrap();
        assert!(again.plan.cached);
        assert_eq!(again.plan.consent, ConsentNeed::NotNeeded);
        let phases = Mutex::new(Vec::new());
        let hit = r
            .service
            .run_flows(
                &again.plan.plan_id,
                false,
                &|p| phases.lock().unwrap().push(p),
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(hit, result);
        assert_eq!(*phases.lock().unwrap(), [Phase::Done]);
        assert_eq!(r.calls(), 1, "the cache answers, nothing is sent");
    });
}

#[cfg(unix)]
#[test]
fn a_path_under_a_linked_folder_inside_the_repository_is_unreadable_and_prepare_goes_on() {
    smol::block_on(async {
        let r = rig().await;
        // `services/api/linked` points at `src`, inside the repository: git refuses any path
        // under it ("beyond a symbolic link"), so it must never be asked.
        std::os::unix::fs::symlink("src", r.root.join("services/api/linked")).unwrap();
        let linked = "services/api/linked/routes/checkout.ts";
        assert!(r.root.join(linked).is_file(), "the link resolves");
        let mut model = r.model.clone();
        let ctr = model.containers.iter_mut().find(|c| c.id == api()).unwrap();
        let mut e = ctr
            .entrypoints
            .iter()
            .find(|e| e.evidence.lines.is_some())
            .unwrap()
            .clone();
        e.evidence.path = Arc::from(linked);
        ctr.entrypoints.push(e);
        let plan = r
            .service
            .prepare_flows(r.id(), &model, &[], &o())
            .await
            .unwrap();
        assert_eq!(plan.unreadable, [linked]);
        assert!(plan.windows.iter().all(|w| w.path != linked));
        assert!(plan.windows.iter().any(|w| w.path == CHECKOUT));
        assert!(plan.plan.excluded.iter().all(|x| &*x.path != linked));
        assert_eq!(r.calls(), 0);
    });
}

#[test]
fn unchecking_a_file_prepares_without_its_windows() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare_without(&[ORDERS.to_owned()]).await.unwrap();
        assert!(plan.windows.iter().all(|w| w.path != ORDERS));
        assert!(
            plan.plan
                .excluded
                .iter()
                .any(|e| &*e.path == ORDERS && e.reason == ExcludeReason::UserExcluded)
        );
        let prompt = r.service.preview_flows(&plan.plan.plan_id).unwrap();
        assert!(!prompt.contains(&format!("\"path\":\"{ORDERS}\",\"start\"")));
    });
}

#[test]
fn no_env_value_and_no_marker_word_is_ever_in_the_prompt() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        let prompt = r.service.preview_flows(&plan.plan.plan_id).unwrap();
        assert!(
            !prompt.contains(MARKER),
            "a value of an env or compose file"
        );
        assert!(!prompt.contains("local-stripe"));
        // `process.env.NAME` in code is a name; no env file is a window.
        assert!(!prompt.contains("\".env"));
        assert!(prompt.contains("process.env.STRIPE_SECRET_KEY"));
        assert!(!prompt.contains("docker-compose"));
    });
}

#[test]
fn a_credential_looking_line_in_a_window_excludes_that_file() {
    smol::block_on(async {
        let r = rig().await;
        let original = std::fs::read_to_string(r.root.join(ORDERS)).unwrap();
        let leak = ["const api_k", "ey = '", "Zq81", "Lw0pXr7", "';"].concat();
        r.write(ORDERS, &format!("{leak}\n{original}"));
        let plan = r.prepare().await.unwrap();
        let excluded = plan
            .plan
            .excluded
            .iter()
            .find(|e| &*e.path == ORDERS)
            .unwrap();
        assert_eq!(excluded.reason, ExcludeReason::SecretContent);
        let detail = excluded.detail.clone().unwrap();
        assert_eq!(
            (detail.rule.as_str(), detail.line),
            ("credential-assignment", Some(1))
        );
        assert!(plan.windows.iter().all(|w| w.path != ORDERS));
        let prompt = r.service.preview_flows(&plan.plan.plan_id).unwrap();
        assert!(!prompt.contains("Lw0pXr7"));
    });
}

#[test]
fn a_cut_off_answer_is_not_cached_and_reports_its_cost() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        r.cli.push(
            ModelOutcome::stopped(MODEL, ModelStopReason::MaxTokens, usage())
                .with_reported_cost(44_000),
        );
        let e = r.run(&plan, true).await.unwrap_err();
        assert_eq!(reason(&e), Some("cut_off"));
        assert_eq!(
            e.details()
                .get("costMicroUsd")
                .and_then(gitaverse_kernel::DetailValue::as_i64),
            Some(44_000)
        );
        assert_eq!(
            r.service
                .cached_flows(r.id(), &r.model, &o())
                .await
                .unwrap(),
            None
        );
        assert!(!r.prepare().await.unwrap().plan.cached);
    });
}

#[test]
fn two_concurrent_runs_send_one_request() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        r.cli
            .push(ModelOutcome::text(MODEL, good_answer(&r, &plan), usage()));
        r.cli.hold();
        let first = r.run(&plan, true);
        let second = async {
            while r.cli.waiting() == 0 {
                futures_lite::future::yield_now().await;
            }
            let out = r.run(&plan, true).await;
            r.cli.release();
            out
        };
        let (first, second) = futures_lite::future::zip(first, second).await;
        assert_eq!(first.unwrap().flows.len(), 3);
        let e = second.unwrap_err();
        assert_eq!(reason(&e), Some("already_running"));
        assert_eq!(e.code(), ErrorCode::OperationInProgress);
        assert_eq!(r.cli.requests().len(), 1);
    });
}

#[test]
fn an_answer_citing_unknown_ids_keeps_the_valid_flows_and_counts_the_rest() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        let mut answer: Value = serde_json::from_str(&good_answer(&r, &plan)).unwrap();
        let flows = answer["flows"].as_array_mut().unwrap();
        // The email job cites windows that do not exist; one checkout step cites a made-up
        // relation.
        for s in flows[2]["steps"].as_array_mut().unwrap() {
            s["cites"] = json!(["W99"]);
        }
        flows[0]["steps"][2]["cites"] = json!(["rel:act:user->ext:stripe#calls"]);
        r.cli
            .push(ModelOutcome::text(MODEL, answer.to_string(), usage()));
        let result = r.run(&plan, true).await.unwrap();
        let titles: Vec<&str> = result.flows.iter().map(|f| &*f.title).collect();
        assert_eq!(titles, ["Checkout", "Stripe webhook"]);
        assert_eq!(result.flows[0].steps.len(), 3);
        assert_eq!((result.dropped.flows, result.dropped.steps), (1, 3));
    });
}

#[test]
fn cancelling_before_sending_sends_nothing() {
    smol::block_on(async {
        let r = rig().await;
        let plan = r.prepare().await.unwrap();
        r.cli
            .push(ModelOutcome::text(MODEL, good_answer(&r, &plan), usage()));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let opts = CallOptions {
            cancel,
            ..CallOptions::default()
        };
        let e = r
            .service
            .run_flows(&plan.plan.plan_id, true, &no_phase, &opts)
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Cancelled);
        assert_eq!(r.calls(), 0);
    });
}
