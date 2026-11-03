//! `AnalysisService` on real fixture repositories (isolated git environments, so the user's
//! global excludes and config stay out) with scripted models (one per backend), an in-memory
//! keychain, a fake environment and an in-memory document store. The rig selects the `api-key`
//! backend unless a test chooses `claude-code`. No test reaches the network, and every
//! credential here is a fake assembled at run time.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the fixtures are written with std::fs (the crate \
              under test still does no I/O)"
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use gitaverse_app_analysis::{
    AiRisk, AnalysisBackend, AnalysisDeps, AnalysisService, AnalysisSettings,
    AnalysisSettingsSource, CatalogueEntry, ConsentNeed, ConsentReason, Enabled, ExcludeReason,
    InlinePool, KeySource, Phase, PrepareRequest, RepoResolver, analysis_reason,
};
use gitaverse_application_testing::commands::real_git_engine;
use gitaverse_domain::{Oid, RepoId, RepositoryInfo};
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, Repo, RepoFixture};
use gitaverse_kernel::{CallOptions, Result as KResult, Secret};
use gitaverse_ports::{
    DiffSpec, Effort, GitEngine, ModelStopReason, ModelUsage, SecretBackend, SecureRandomPort,
};
use gitaverse_testing::{
    FakeClock, FakeEnv, FakeEnvOptions, FakeLanguageModel, InMemoryDocumentStore,
    InMemorySecretStore, ModelOutcome,
};
use serde_json::json;

const MODEL: &str = "claude-opus-5-5";

fn fake_key(seed: &str) -> String {
    format!("sk-ant-{seed}{}", "x9Q".repeat(9))
}

struct Fixed {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl RepoResolver for Fixed {
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        (id == &self.info.id).then(|| (self.info.clone(), self.engine.clone()))
    }
}

struct Settings(std::sync::Mutex<AnalysisSettings>);

impl AnalysisSettingsSource for Settings {
    fn read(&self, _repo_path: &str) -> AnalysisSettings {
        self.0.lock().unwrap().clone()
    }
}

struct Counter(AtomicU8);

impl SecureRandomPort for Counter {
    fn bytes(&self, length: usize) -> KResult<Vec<u8>> {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        Ok(vec![n; length])
    }
}

struct Rig {
    service: AnalysisService,
    model: Arc<FakeLanguageModel>,
    cli: Arc<FakeLanguageModel>,
    secrets: Arc<InMemorySecretStore>,
    store: Arc<InMemoryDocumentStore>,
    settings: Arc<Settings>,
    info: RepositoryInfo,
    repo: Repo,
    _env: IsolatedGitEnv,
}

impl Rig {
    fn set(&self, f: impl FnOnce(&mut AnalysisSettings)) {
        f(&mut self.settings.0.lock().unwrap());
    }

    fn req(&self, spec: DiffSpec) -> PrepareRequest {
        PrepareRequest {
            repo: self.info.id.clone(),
            spec,
            toggled: Vec::new(),
            wip_probe: None,
        }
    }

    fn head(&self) -> Oid {
        let out = self.repo.git(&["rev-parse", "HEAD"]).unwrap().stdout;
        Oid::parse(String::from_utf8_lossy(&out).trim()).unwrap()
    }

    fn commit_spec(&self) -> DiffSpec {
        DiffSpec::Commit {
            oid: self.head(),
            parent: None,
        }
    }

    fn write(&self, rel: &str, content: impl AsRef<[u8]>) {
        let p = self.repo.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    fn commit_all(&self, message: &str, force: &[&str]) {
        for f in force {
            self.repo.git(&["add", "-f", f]).unwrap();
        }
        self.repo.git(&["add", "-A"]).unwrap();
        self.repo.git(&["commit", "-q", "-m", message]).unwrap();
    }
}

fn base_files() -> CommitOptions {
    CommitOptions::with_files([
        (".gitignore", ".env\nbuild/\n*.log\n"),
        (
            "crates/demo-core/src/lib.rs",
            "pub trait Shape {\n    fn area(&self) -> f64;\n}\n\npub fn describe(s: &dyn Shape) -> String {\n    format!(\"{}\", s.area())\n}\n",
        ),
        (
            "crates/demo-core/src/square.rs",
            "use crate::Shape;\n\npub struct Square(pub f64);\n\nimpl Shape for Square {\n    fn area(&self) -> f64 {\n        self.0 * self.0\n    }\n}\n",
        ),
        ("docs/guide.md", "# Guide\n\nShapes.\n"),
    ])
}

async fn rig_with(env_key: Option<&str>) -> Rig {
    let env = IsolatedGitEnv::new();
    let repo = RepoFixture::in_env(&env)
        .commit("base", base_files())
        .build()
        .unwrap();
    let engine = real_git_engine(&repo).await;
    let info = engine
        .discovery
        .discover(repo.path(), &CallOptions::default())
        .await
        .unwrap();
    let model = Arc::new(FakeLanguageModel::new());
    let cli = Arc::new(FakeLanguageModel::new());
    let secrets = Arc::new(InMemorySecretStore::new());
    let store = Arc::new(InMemoryDocumentStore::new());
    let settings = Arc::new(Settings(std::sync::Mutex::new(AnalysisSettings {
        backend: AnalysisBackend::ApiKey,
        ..AnalysisSettings::default()
    })));
    let vars = env_key
        .map(|k| vec![("ANTHROPIC_API_KEY".to_owned(), Some(k.to_owned()))])
        .unwrap_or_default();
    let service = AnalysisService::new(AnalysisDeps {
        repos: Arc::new(Fixed {
            info: info.clone(),
            engine,
        }),
        settings: Arc::clone(&settings) as Arc<dyn AnalysisSettingsSource>,
        model: Arc::clone(&model) as _,
        claude_code: Arc::clone(&cli) as _,
        secrets: Arc::clone(&secrets) as _,
        env: Arc::new(FakeEnv::with_options(FakeEnvOptions {
            vars,
            ..FakeEnvOptions::default()
        })),
        documents: Arc::clone(&store) as _,
        clock: Arc::new(FakeClock::new()),
        random: Arc::new(Counter(AtomicU8::new(1))),
        pool: Arc::new(InlinePool),
    });
    Rig {
        service,
        model,
        cli,
        secrets,
        store,
        settings,
        info,
        repo,
        _env: env,
    }
}

async fn rig() -> Rig {
    rig_with(Some(&fake_key("env"))).await
}

/// A commit that changes the trait's method (dependents), adds a function and a doc line.
fn change_trait(r: &Rig) {
    r.write(
        "crates/demo-core/src/lib.rs",
        "pub trait Shape {\n    fn area(&self, scale: f64) -> f64;\n}\n\npub fn describe(s: &dyn Shape) -> String {\n    format!(\"{}\", s.area(1.0))\n}\n\npub fn unit() -> f64 {\n    1.0\n}\n",
    );
    r.write("docs/guide.md", "# Guide\n\nShapes and units.\n");
    r.commit_all("Scale areas\n\nThe area now takes a scale.", &[]);
}

fn ok_answer() -> String {
    json!({
        "verdict": {"summary": "Scales areas.", "risk": "low", "evidence": ["F1"]},
        "impact": {"dependents": [], "chains": []},
        "ledger": {"gained": [], "lost": [], "changed": [], "needs_review": []},
        "tour": {"chapters": []}
    })
    .to_string()
}

fn usage() -> ModelUsage {
    ModelUsage {
        input: 1_000,
        output: 500,
        cache_creation: 0,
        cache_read: 0,
    }
}

fn opts() -> CallOptions {
    CallOptions::default()
}

fn no_progress() -> impl Fn(Phase) + Send + Sync {
    |_| {}
}

#[test]
fn prepare_lists_exclusions_with_rules_and_never_calls_the_model() {
    smol::block_on(async {
        let r = rig().await;
        r.write(".env", "K=v\n");
        r.write("certs/server.pem", "not really a key\n");
        r.write("build/out.txt", "ignored output\n");
        r.write("assets/logo.bin", [0_u8, 159, 146, 150, 0, 1, 2]);
        r.write(
            "crates/demo-core/src/config.rs",
            format!(
                "pub const URL: &str = \"x\";\npub const KEY: &str = \"{}\";\n",
                fake_key("leak")
            ),
        );
        r.write("Cargo.lock", "# generated\n");
        r.write("crates/demo-core/src/fine.rs", "pub fn fine() {}\n");
        r.commit_all("add files", &[".env", "build/out.txt"]);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        let reason = |p: &str| {
            plan.excluded
                .iter()
                .find(|e| &*e.path == p)
                .map(|e| (e.reason, e.overridable))
        };
        assert_eq!(reason(".env"), Some((ExcludeReason::SecretPath, false)));
        assert_eq!(
            reason("certs/server.pem"),
            Some((ExcludeReason::SecretPath, false))
        );
        assert_eq!(
            reason("build/out.txt"),
            Some((ExcludeReason::Ignored, false))
        );
        assert_eq!(
            reason("assets/logo.bin"),
            Some((ExcludeReason::Binary, false))
        );
        assert_eq!(reason("Cargo.lock"), Some((ExcludeReason::Generated, true)));
        let secret = plan
            .excluded
            .iter()
            .find(|e| &*e.path == "crates/demo-core/src/config.rs")
            .unwrap();
        assert_eq!(secret.reason, ExcludeReason::SecretContent);
        let detail = secret.detail.as_ref().unwrap();
        assert_eq!(
            (detail.rule.as_str(), detail.line),
            ("anthropic-key", Some(2))
        );
        assert!(!serde_json::to_string(&plan).unwrap().contains("sk-ant-"));
        assert_eq!(
            plan.included.iter().map(|f| &*f.path).collect::<Vec<_>>(),
            ["crates/demo-core/src/fine.rs"]
        );
        let text = r.service.preview(&plan.plan_id).unwrap();
        assert!(text.contains("crates/demo-core/src/fine.rs"));
        assert!(!text.contains("K=v") && !text.contains("sk-ant-"));
        assert_eq!(
            r.model.calls(),
            0,
            "prepare and preview never reach the model"
        );
        assert_eq!(plan.enabled, Enabled::On);
        assert_eq!(plan.key.as_ref().unwrap().source, KeySource::Env);
        assert!(
            matches!(&plan.consent, ConsentNeed::Required { reasons, .. } if reasons == &[ConsentReason::First])
        );
        assert!(plan.est_cost.high_usd.unwrap() > plan.est_cost.low_usd.unwrap());
    });
}

#[test]
fn consent_then_run_validates_caches_and_reuses_the_result() {
    smol::block_on(async {
        let r = rig().await;
        change_trait(&r);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        let e = r
            .service
            .run(&plan.plan_id, false, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("consent_required"));
        assert_eq!(r.model.calls(), 0);

        r.model
            .push(ModelOutcome::text(MODEL, ok_answer(), usage()));
        let phases = std::sync::Mutex::new(Vec::new());
        let record = |p: Phase| phases.lock().unwrap().push(p);
        let result = r
            .service
            .run(&plan.plan_id, true, &record, &opts())
            .await
            .unwrap();
        assert_eq!(
            *phases.lock().unwrap(),
            [
                Phase::Counting,
                Phase::Waiting,
                Phase::Validating,
                Phase::Done
            ]
        );
        assert_eq!(result.verdict.ai_risk, AiRisk::Low);
        assert!(!result.fallback_used);
        assert_eq!(result.dropped.total(), 0);
        assert!(result.exact_input_tokens.is_some());
        assert!(result.cost_usd.is_some());
        // Count happened only after consent; the request sent is the previewed prompt.
        let sent = r.model.requests();
        assert_eq!(sent.len(), 1);
        assert_eq!(r.model.count_requests().len(), 1);
        let preview = r.service.preview(&plan.plan_id).unwrap();
        let joined: Vec<&str> = sent[0]
            .system
            .iter()
            .chain(&sent[0].user)
            .map(|b| b.text.as_str())
            .collect();
        assert_eq!(&*preview, joined.join("\n\n"));
        assert_eq!(sent[0].effort, Effort::Medium);
        assert_eq!(sent[0].max_tokens, 16_000);
        assert!(sent[0].output_schema.is_some() && sent[0].fallback);
        assert!(sent[0].system[1].cache && !sent[0].system[0].cache);
        // Dependents: the implementer in square.rs is a candidate.
        assert!(result.catalogue.iter().any(|c| matches!(
            c,
            CatalogueEntry::Dependent { path, .. } if &**path == "crates/demo-core/src/square.rs"
        )));
        // Every hunk is listed as uncovered (the answer had no tour).
        let hunks = result
            .catalogue
            .iter()
            .filter(|c| matches!(c, CatalogueEntry::Hunk { .. }))
            .count();
        assert_eq!(result.tour.uncovered.len(), hunks);

        // The consent is recorded: the next prepare asks nothing; the second run is a cache hit.
        let again = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        assert_eq!(again.consent, ConsentNeed::NotNeeded);
        assert!(again.cached);
        let hit = r
            .service
            .run(&again.plan_id, false, &no_progress(), &opts())
            .await
            .unwrap();
        assert_eq!(hit, result);
        assert_eq!(r.model.requests().len(), 1);
        let cached = r
            .service
            .cached_commit(&r.info.id, &r.head(), &opts())
            .await
            .unwrap();
        assert_eq!(cached, Some(result));

        // Another effort: asked again, and a different cache key.
        r.set(|s| s.effort = Effort::High);
        let high = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        assert!(
            matches!(&high.consent, ConsentNeed::Required { reasons, .. } if reasons.contains(&ConsentReason::EffortChanged))
        );
        assert!(!high.cached);
    });
}

#[test]
fn a_disabled_analysis_or_a_missing_key_sends_nothing() {
    smol::block_on(async {
        let r = rig_with(None).await;
        change_trait(&r);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        assert_eq!(plan.key.as_ref().unwrap().source, KeySource::None);
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("no_key"));
        r.set(|s| s.enabled_repo = false);
        let off = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        assert_eq!(off.enabled, Enabled::OffRepo);
        assert!(off.included.is_empty());
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("disabled"));
        r.set(|s| s.enabled_global = false);
        let off = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        assert_eq!(off.enabled, Enabled::OffGlobal);
        assert_eq!(r.model.calls(), 0);
    });
}

#[test]
fn the_environment_key_wins_over_the_stored_one_and_storing_needs_a_keychain() {
    smol::block_on(async {
        let r = rig().await;
        r.service
            .set_key(Secret::new(fake_key("stored")))
            .await
            .unwrap();
        assert_eq!(r.service.key_status().await.source, KeySource::Env);
        change_trait(&r);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        r.model
            .push(ModelOutcome::text(MODEL, ok_answer(), usage()));
        r.service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap();
        assert!(r.model.keys().iter().all(|k| k.starts_with("sk-ant-env")));

        let bare = rig_with(None).await;
        bare.service
            .set_key(Secret::new(fake_key("stored")))
            .await
            .unwrap();
        assert_eq!(bare.service.key_status().await.source, KeySource::Stored);
        bare.service.clear_key().await.unwrap();
        assert_eq!(bare.service.key_status().await.source, KeySource::None);
        bare.secrets.set_backend(SecretBackend::Unavailable {
            reason: "no Secret Service".into(),
        });
        let e = bare
            .service
            .set_key(Secret::new(fake_key("stored")))
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("keychain_unavailable"));
        assert!(
            bare.service
                .set_key(Secret::new("has space"))
                .await
                .is_err()
        );
    });
}

#[test]
fn cut_off_and_refused_answers_report_their_cost_and_are_not_cached() {
    smol::block_on(async {
        let r = rig().await;
        change_trait(&r);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        r.model.push(ModelOutcome::stopped(
            MODEL,
            ModelStopReason::MaxTokens,
            usage(),
        ));
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("cut_off"));
        assert!(e.details().get("usage").is_some());
        assert!(
            e.details()
                .get("costMicroUsd")
                .and_then(gitaverse_kernel::DetailValue::as_i64)
                .unwrap()
                > 0
        );
        r.model.push(ModelOutcome::stopped(
            MODEL,
            ModelStopReason::Refusal {
                category: Some("cyber".into()),
            },
            usage(),
        ));
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("refused"));
        r.model.push(ModelOutcome::text(MODEL, "not json", usage()));
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("bad_answer"));
        assert_eq!(r.service.cached_count(&opts()).await.unwrap(), 0);
        assert_eq!(
            r.service
                .cached_commit(&r.info.id, &r.head(), &opts())
                .await
                .unwrap(),
            None
        );
    });
}

#[test]
fn a_fallback_model_is_named_and_its_cost_is_unknown() {
    smol::block_on(async {
        let r = rig().await;
        change_trait(&r);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        r.model
            .push(ModelOutcome::text("claude-opus-4-8", ok_answer(), usage()));
        let result = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap();
        assert!(result.fallback_used);
        assert_eq!(result.served_model, "claude-opus-4-8");
        assert_eq!(result.requested_model, MODEL);
        assert_eq!(result.cost_usd, None);
    });
}

#[test]
fn two_concurrent_runs_of_one_change_send_one_request() {
    smol::block_on(async {
        let r = rig().await;
        change_trait(&r);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        r.model
            .push(ModelOutcome::text(MODEL, ok_answer(), usage()));
        r.model.hold();
        let (p1, o1) = (no_progress(), opts());
        let first = r.service.run(&plan.plan_id, true, &p1, &o1);
        let second = async {
            // Let the first run reach the model before the second starts.
            while r.model.waiting() == 0 {
                smol::future::yield_now().await;
            }
            let out = r
                .service
                .run(&plan.plan_id, true, &no_progress(), &opts())
                .await;
            r.model.release();
            out
        };
        let (a, b) = futures_lite::future::zip(first, second).await;
        assert!(a.is_ok());
        assert_eq!(analysis_reason(&b.unwrap_err()), Some("already_running"));
        assert_eq!(r.model.requests().len(), 1);
    });
}

#[test]
fn over_the_token_limit_leaves_out_docs_first_and_keeps_ids() {
    smol::block_on(async {
        let r = rig().await;
        change_trait(&r);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        let bytes = plan.bytes;
        // The fake counts bytes / 4: a limit just under that forces one round of pruning.
        let docs_bytes = plan
            .included
            .iter()
            .find(|f| &*f.path == "docs/guide.md")
            .unwrap()
            .bytes;
        r.set(|s| s.max_input_tokens = bytes / 4 - docs_bytes / 8);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        r.model
            .push(ModelOutcome::text(MODEL, ok_answer(), usage()));
        let result = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap();
        assert_eq!(result.cuts.over_budget, [Arc::from("docs/guide.md")]);
        assert_eq!(r.model.count_requests().len(), 2);
        let sent = &r.model.requests()[0];
        assert!(!sent.user[0].text.contains("Shapes and units"));
        assert!(
            sent.user[0]
                .text
                .contains("docs/guide.md\",\"reason\":\"over the token limit\"")
        );
        // The remaining file keeps its id from the unpruned catalogue.
        assert!(result.catalogue.iter().all(|c| match c {
            CatalogueEntry::File { path, .. } => &**path != "docs/guide.md",
            _ => true,
        }));

        r.set(|s| s.max_input_tokens = 1);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("too_large"));
    });
}

#[test]
fn a_commit_message_with_a_credential_blocks_the_send() {
    smol::block_on(async {
        let r = rig().await;
        r.write("crates/demo-core/src/fine.rs", "pub fn fine() {}\n");
        r.commit_all(&format!("rotate key\n\nold: {}", fake_key("msg")), &[]);
        let e = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("secret_in_prompt"));
        assert_eq!(
            e.details()
                .get("source")
                .and_then(gitaverse_kernel::DetailValue::as_str),
            Some("commit message")
        );
        assert!(!format!("{e:?}").contains("sk-ant-"));
        assert_eq!(r.model.calls(), 0);
    });
}

#[test]
fn working_copy_changes_are_analysed_and_found_again_by_probe() {
    smol::block_on(async {
        let r = rig().await;
        r.write("crates/demo-core/src/square.rs", "use crate::Shape;\n\npub struct Square(pub f64);\n\nimpl Shape for Square {\n    fn area(&self) -> f64 {\n        self.0 * self.0 * 1.0\n    }\n}\n");
        let mut req = r.req(DiffSpec::Worktree);
        req.wip_probe = Some("tree:abc|status:1".into());
        let plan = r.service.prepare(&req, &opts()).await.unwrap();
        assert_eq!(plan.included.len(), 1);
        r.model
            .push(ModelOutcome::text(MODEL, ok_answer(), usage()));
        let result = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap();
        let found = r
            .service
            .cached_wip(&r.info.id, "unstaged", "tree:abc|status:1", &opts())
            .await
            .unwrap();
        assert_eq!(found, Some(result));
        assert_eq!(
            r.service
                .cached_wip(&r.info.id, "unstaged", "tree:other", &opts())
                .await
                .unwrap(),
            None
        );
    });
}

#[test]
fn marks_are_never_set_by_default_and_clearing_the_cache_removes_everything() {
    smol::block_on(async {
        let r = rig().await;
        change_trait(&r);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        r.model
            .push(ModelOutcome::text(MODEL, ok_answer(), usage()));
        let result = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap();
        let marks = r
            .service
            .marks(&r.info.id, &result.result_key, &opts())
            .await
            .unwrap();
        assert!(marks.is_empty());
        r.service
            .set_mark(
                &r.info.id,
                &result.result_key,
                "abc",
                gitaverse_app_analysis::Mark::LooksRight,
                &opts(),
            )
            .await
            .unwrap();
        assert_eq!(r.service.cached_count(&opts()).await.unwrap(), 1);
        r.service.clear_cache(&opts()).await.unwrap();
        assert!(r.store.names().iter().all(|n| !n.starts_with("analysis/")));
        assert!(
            r.store
                .names()
                .iter()
                .any(|n| n.starts_with("analysis-consent/"))
        );
        assert_eq!(r.service.cached_count(&opts()).await.unwrap(), 0);
    });
}

#[test]
fn the_claude_code_backend_needs_no_key_counts_locally_and_reports_its_cost() {
    smol::block_on(async {
        // No environment key, and no keychain at all: the CLI backend needs neither.
        let r = rig_with(None).await;
        r.secrets.set_backend(SecretBackend::Unavailable {
            reason: "none in this test".into(),
        });
        r.set(|s| s.backend = AnalysisBackend::ClaudeCode);
        change_trait(&r);
        let probes = r.secrets.probes();
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        assert_eq!(plan.backend, AnalysisBackend::ClaudeCode);
        assert_eq!(plan.key, None, "no key status for the CLI backend");
        assert_eq!(r.secrets.probes(), probes, "the keychain is not touched");
        // The local estimate prices the CLI's cache write and read: above the API's.
        assert!(plan.est_cost.high_usd.is_some());
        let budget = plan.budget_usd.unwrap();
        assert!(budget >= 0.5, "at least the consent threshold: {budget}");

        r.cli
            .push(ModelOutcome::text(MODEL, ok_answer(), usage()).with_reported_cost(10_280));
        let phases = std::sync::Mutex::new(Vec::new());
        let record = |p: Phase| phases.lock().unwrap().push(p);
        let result = r
            .service
            .run(&plan.plan_id, true, &record, &opts())
            .await
            .unwrap();
        assert_eq!(
            *phases.lock().unwrap(),
            [Phase::Waiting, Phase::Validating, Phase::Done],
            "no counting step"
        );
        assert_eq!(r.cli.count_requests().len(), 0, "no count_tokens");
        assert_eq!(r.model.calls(), 0, "the API backend is not used");
        let sent = r.cli.requests();
        assert_eq!(sent.len(), 1);
        let cap = sent[0].max_budget_micro_usd.unwrap();
        assert!(
            (f64::from(u32::try_from(cap).unwrap()) / 1_000_000.0 - budget).abs() < 1e-6,
            "the cap sent is the plan's: {cap} vs {budget}"
        );
        assert_eq!(r.cli.keys(), [String::new()], "no key is passed");
        assert_eq!(result.backend, AnalysisBackend::ClaudeCode);
        assert!(result.cost_reported);
        assert!((result.cost_usd.unwrap() - 0.01028).abs() < 1e-9);
        assert_eq!(result.exact_input_tokens, None);

        // The cache key includes the backend: the API backend does not reuse the CLI's result,
        // and switching asks for consent again.
        r.set(|s| s.backend = AnalysisBackend::ApiKey);
        r.secrets.set_backend(SecretBackend::Keychain {
            name: "test".into(),
        });
        r.service
            .set_key(Secret::new(fake_key("stored")))
            .await
            .unwrap();
        let api = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        assert!(!api.cached, "another backend, another cache key");
        assert!(
            matches!(&api.consent, ConsentNeed::Required { reasons, .. } if reasons.contains(&ConsentReason::BackendChanged))
        );
        assert_eq!(api.budget_usd, None);
        // A plan prepared for the CLI is not sent by the API after a switch.
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("plan_expired"));
    });
}

#[test]
fn claude_code_states_and_a_missing_structured_output_are_reported() {
    smol::block_on(async {
        let r = rig_with(None).await;
        r.set(|s| s.backend = AnalysisBackend::ClaudeCode);
        change_trait(&r);
        let plan = r
            .service
            .prepare(&r.req(r.commit_spec()), &opts())
            .await
            .unwrap();
        let cli_error = |reason: &str| {
            gitaverse_kernel::AppError::new(
                gitaverse_kernel::ErrorCode::AuthFailed,
                gitaverse_kernel::Message::new("claude.cli.test", "scripted"),
            )
            .with_detail("claudeCode", reason.to_owned())
        };
        r.cli
            .push(ModelOutcome::Error(cli_error("not_logged_in").into()));
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("cli_not_logged_in"));
        r.cli
            .push(ModelOutcome::Error(cli_error("not_found").into()));
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("cli_not_found"));
        r.cli.push(
            ModelOutcome::stopped(
                MODEL,
                ModelStopReason::Other {
                    reason: "no_structured_output".into(),
                },
                usage(),
            )
            .with_reported_cost(2_000),
        );
        let e = r
            .service
            .run(&plan.plan_id, true, &no_progress(), &opts())
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&e), Some("bad_answer"));
        assert_eq!(
            e.details()
                .get("costMicroUsd")
                .and_then(gitaverse_kernel::DetailValue::as_i64),
            Some(2_000),
            "a paid answer that could not be used still shows its cost"
        );
        assert_eq!(r.service.cached_count(&opts()).await.unwrap(), 0);
        let status = r.service.cli_status(&opts()).await.unwrap();
        assert_eq!(status, gitaverse_ports::BackendStatus::NotLocal);
        assert_eq!(r.cli.status_calls(), 1);
        assert_eq!(r.model.status_calls(), 0);
    });
}
