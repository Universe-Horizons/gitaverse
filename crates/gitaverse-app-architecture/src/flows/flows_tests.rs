//! The flows service over fakes: an in-memory working folder at `/repo`, a hand-built model of a
//! small shop, an engine whose ignore check a test scripts, scripted language models (one per
//! backend), a keychain that counts its reads, analysis settings a test changes and an in-memory
//! store. No test reaches a model, the keychain or the network; credential-looking text is built
//! at run time.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures_lite::future::block_on;
use gitaverse_app_analysis::{
    AnalysisBackend, ConsentReason, InlinePool, KEY_ACCOUNT, KEY_ENV, KEY_SERVICE, KeySource,
    ModelGateway, Phase, RepoResolver, analysis_reason,
};
use gitaverse_domain::{RepoId, RepositoryInfo, WorkingTreeStatus};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, DetailValue, ErrorCode, Message, Result,
    Secret,
};
use gitaverse_ports::{
    DocumentStorePort, EnvPort, FileSystemPort, GitEngine, ModelStopReason, ModelUsage,
    SecretBackend, SecretStorePort, StatusOptions, StatusPort,
};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder};
use gitaverse_testing::{
    FakeClock, FakeEnv, FakeLanguageModel, InMemoryDocumentStore, InMemoryFileSystem,
    InMemorySecretStore, ModelOutcome,
};
use serde_json::{Value, json};

use super::*;
use crate::fakes_tests::{CountingRandom, FixedAnalysis};
use crate::model::{
    Actor, ActorKind, Confidence, Container, ContainerKind, Entrypoint, EntrypointKind, Evidence,
    External, ExternalCategory, FlowKind, LineSpan, Pipeline, PipelineSystem, Relation,
    RelationKind,
};
use crate::service::{ArchSettingsSource, ArchitectureDeps};

pub(crate) const MODEL: &str = "claude-opus-5-5";
pub(crate) const CHECKOUT: &str = "services/api/src/checkout.ts";
pub(crate) const ORDERS: &str = "services/api/src/orders.ts";
pub(crate) const WEBHOOKS: &str = "services/api/src/webhooks.ts";

pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}

pub(crate) fn quiet(_: Phase) {}

/// A key from the environment, built at run time (no credential shape in the source).
pub(crate) fn env_key() -> String {
    ["flows", "-env", "-placeholder-value-", "0042"].concat()
}

/// Evidence of one line.
pub(crate) fn ev(path: &str, line: u32) -> Evidence {
    Evidence {
        path: Arc::from(path),
        lines: Some(LineSpan {
            start: line,
            lines: 1,
        }),
        matched: Arc::from("x"),
        detector: Arc::from("test"),
        confidence: Confidence::Heuristic,
    }
}

pub(crate) fn api() -> ElementId {
    ElementId::container("services/api", "api")
}

pub(crate) fn db() -> ElementId {
    ElementId::container("compose", "db")
}

pub(crate) fn stripe() -> ElementId {
    ElementId::external_product("stripe")
}

pub(crate) fn user() -> ElementId {
    ElementId::actor("user")
}

pub(crate) fn registry() -> ElementId {
    ElementId::external_product("github-container-registry")
}

pub(crate) fn relation(
    from: &ElementId,
    to: &ElementId,
    kind: RelationKind,
    evidence: Vec<Evidence>,
) -> Relation {
    Relation {
        id: ElementId::relation(from, to, kind, None),
        from: from.clone(),
        to: to.clone(),
        kind,
        label: Arc::from(kind.name()),
        protocol: None,
        cardinality: None,
        evidence,
        confidence: Confidence::Heuristic,
    }
}

pub(crate) fn entry(
    kind: EntrypointKind,
    method: &str,
    path: &str,
    file: &str,
    line: u32,
) -> Entrypoint {
    Entrypoint {
        kind,
        method: Some(Arc::from(method)),
        path: Arc::from(path),
        evidence: ev(file, line),
    }
}

pub(crate) fn container(
    id: ElementId,
    name: &str,
    kind: ContainerKind,
    root: Option<&str>,
) -> Container {
    Container {
        id,
        name: Arc::from(name),
        kind,
        root: root.map(Arc::from),
        technology: Vec::new(),
        image: None,
        product: None,
        ports: Vec::new(),
        command: None,
        config: Vec::new(),
        entrypoints: Vec::new(),
        evidence: vec![ev("docker-compose.yml", 1)],
        confidence: Confidence::Exact,
        note: None,
    }
}

/// The shop: a user, the api (five entry points), a database, Stripe and a registry; the api
/// calls Stripe from the checkout and the webhook files, Stripe calls the webhook, the api reads
/// and writes the database (a manifest's evidence) and a pipeline's file cites a call to the
/// registry.
pub(crate) fn shop_model() -> ArchModel {
    let mut api_ctr = container(api(), "api", ContainerKind::Api, Some("services/api"));
    api_ctr.entrypoints = vec![
        entry(EntrypointKind::Http, "POST", "/checkout", CHECKOUT, 10),
        entry(EntrypointKind::Http, "GET", "/orders", ORDERS, 20),
        entry(EntrypointKind::Http, "POST", "/orders", ORDERS, 30),
        entry(EntrypointKind::Http, "DELETE", "/orders", ORDERS, 150),
        entry(
            EntrypointKind::Webhook,
            "POST",
            "/webhooks/stripe",
            WEBHOOKS,
            9,
        ),
    ];
    let mut model = ArchModel {
        detectors: 2,
        ..ArchModel::default()
    };
    model.actors = vec![Actor {
        id: user(),
        name: Arc::from("Users"),
        kind: ActorKind::Person,
        evidence: Vec::new(),
        confidence: Confidence::Guess,
        note: None,
    }];
    model.externals = vec![
        External {
            id: registry(),
            name: Arc::from("GitHub Container Registry"),
            category: ExternalCategory::Registry,
            product: None,
            evidence: vec![ev(".github/workflows/deploy.yml", 3)],
            confidence: Confidence::Exact,
            note: None,
        },
        External {
            id: stripe(),
            name: Arc::from("Stripe"),
            category: ExternalCategory::Payments,
            product: None,
            evidence: vec![ev(CHECKOUT, 12)],
            confidence: Confidence::Exact,
            note: None,
        },
    ];
    model.containers = vec![
        container(db(), "db", ContainerKind::Database, None),
        api_ctr,
    ];
    model.relations = vec![
        relation(&user(), &api(), RelationKind::Uses, vec![ev(CHECKOUT, 10)]),
        relation(
            &api(),
            &db(),
            RelationKind::ReadsWrites,
            vec![ev("services/api/package.json", 11)],
        ),
        relation(
            &api(),
            &registry(),
            RelationKind::Calls,
            vec![ev(".github/workflows/deploy.yml", 3)],
        ),
        relation(
            &api(),
            &stripe(),
            RelationKind::Calls,
            vec![ev(CHECKOUT, 12), ev(WEBHOOKS, 6)],
        ),
        relation(
            &stripe(),
            &api(),
            RelationKind::Webhook,
            vec![ev(WEBHOOKS, 9)],
        ),
    ];
    model.pipelines = vec![Pipeline {
        id: ElementId::pipeline(".github/workflows/deploy.yml"),
        name: Arc::from("deploy"),
        system: PipelineSystem::GitHubActions,
        path: Arc::from(".github/workflows/deploy.yml"),
        triggers: Vec::new(),
        jobs: Vec::new(),
        evidence: vec![ev(".github/workflows/deploy.yml", 1)],
        note: None,
    }];
    model
}

/// `n` lines, line `i` (from 1) given by `special` or `// <tag> line i`.
pub(crate) fn text(n: u32, tag: &str, special: &[(u32, &str)]) -> String {
    let mut out = String::new();
    for i in 1..=n {
        match special.iter().find(|(l, _)| *l == i) {
            Some((_, t)) => out.push_str(t),
            None => {
                let _ = write!(out, "// {tag} line {i}");
            }
        }
        out.push('\n');
    }
    out
}

/// The shop's files in `/repo`.
pub(crate) fn seed(fs: &InMemoryFileSystem) {
    fs.seed([
        (
            format!("/repo/{CHECKOUT}"),
            text(
                40,
                "checkout",
                &[
                    (10, "checkoutRouter.post('/', async (req, res) => {"),
                    (
                        12,
                        "  const intent = await stripe.paymentIntents.create({ amount });",
                    ),
                    (20, "    res.status(402).json({ error: 'payment failed' });"),
                ],
            ),
        ),
        (
            format!("/repo/{ORDERS}"),
            text(
                200,
                "orders, with a longer comment so these lines weigh more",
                &[],
            ),
        ),
        (
            format!("/repo/{WEBHOOKS}"),
            text(
                30,
                "webhooks",
                &[
                    (9, "webhooksRouter.post('/stripe', async (req, res) => {"),
                    (14, "    return res.status(400).end();"),
                ],
            ),
        ),
        (
            "/repo/services/api/package.json".to_owned(),
            "{\n  \"name\": \"api\"\n}\n".to_owned(),
        ),
        (
            "/repo/.github/workflows/deploy.yml".to_owned(),
            "name: deploy\non: push\nenv:\n  TOKEN: placeholder-value\n".to_owned(),
        ),
    ]);
}

/// A status port whose ignore check a test scripts; the rest is the in-memory engine's.
pub(crate) struct ScriptedStatus {
    inner: Arc<dyn StatusPort>,
    pub(crate) ignored: Mutex<BTreeSet<String>>,
    pub(crate) fail: AtomicBool,
    pub(crate) calls: AtomicUsize,
}

impl StatusPort for ScriptedStatus {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        self.inner.status(repo, status, opts)
    }

    fn ignored_paths<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        paths: &'a [String],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Box::pin(std::future::ready(Err(AppError::new(
                ErrorCode::Io,
                Message::new("testing.ignore", "The ignore rules cannot be read."),
            ))));
        }
        let ignored = self.ignored.lock().unwrap().clone();
        let out = paths
            .iter()
            .filter(|p| ignored.contains(*p))
            .cloned()
            .collect();
        Box::pin(std::future::ready(Ok(out)))
    }
}

/// A keychain that counts its reads of a secret.
pub(crate) struct CountingSecrets {
    pub(crate) inner: InMemorySecretStore,
    pub(crate) gets: AtomicUsize,
}

impl SecretStorePort for CountingSecrets {
    fn get<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
    ) -> BoxFuture<'a, Result<Option<Secret>>> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        self.inner.get(service, account)
    }

    fn set<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
        value: &'a Secret,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.set(service, account, value)
    }

    fn delete<'a>(&'a self, service: &'a str, account: &'a str) -> BoxFuture<'a, Result<()>> {
        self.inner.delete(service, account)
    }

    fn backend(&self) -> BoxFuture<'_, SecretBackend> {
        self.inner.backend()
    }
}

struct OneRepo {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl RepoResolver for OneRepo {
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        (id == &self.info.id).then(|| (self.info.clone(), self.engine.clone()))
    }
}

struct NoLayers;

impl ArchSettingsSource for NoLayers {
    fn layers(&self, _root: &str) -> Option<gitaverse_change_map::LayerMap> {
        None
    }
}

pub(crate) struct Rig {
    pub(crate) service: ArchitectureService,
    pub(crate) fs: Arc<InMemoryFileSystem>,
    pub(crate) api: Arc<FakeLanguageModel>,
    pub(crate) cli: Arc<FakeLanguageModel>,
    pub(crate) secrets: Arc<CountingSecrets>,
    pub(crate) store: Arc<InMemoryDocumentStore>,
    pub(crate) settings: Arc<FixedAnalysis>,
    pub(crate) status: Arc<ScriptedStatus>,
    pub(crate) id: RepoId,
    pub(crate) model: ArchModel,
}

impl Rig {
    pub(crate) fn prepare(&self) -> Result<FlowsPlan> {
        self.prepare_with(&self.model, &[])
    }

    pub(crate) fn prepare_with(&self, model: &ArchModel, toggled: &[String]) -> Result<FlowsPlan> {
        block_on(self.service.prepare_flows(&self.id, model, toggled, &o()))
    }

    pub(crate) fn run(&self, plan: &FlowsPlan, accept: bool) -> Result<FlowsResult> {
        block_on(
            self.service
                .run_flows(&plan.plan.plan_id, accept, &quiet, &o()),
        )
    }

    /// Calls of both models (requests and token counts).
    pub(crate) fn model_calls(&self) -> usize {
        self.api.calls() + self.cli.calls()
    }

    /// Scripts `text` as the next answer of both backends.
    pub(crate) fn answer(&self, text: &str) {
        let usage = ModelUsage {
            input: 1_000,
            output: 500,
            cache_creation: 0,
            cache_read: 0,
        };
        self.cli
            .push(ModelOutcome::text(MODEL, text, usage).with_reported_cost(12_000));
        self.api.push(ModelOutcome::text(MODEL, text, usage));
    }
}

/// A rig over the shop, with a gateway (`gateway`), `key` in the environment, the Claude Code
/// backend and a large token limit; `bare`: the repository has no working folder.
pub(crate) fn rig_with(gateway: bool, key: Option<&str>, bare: bool) -> Rig {
    let data = ScenarioBuilder::new().build();
    let git = InMemoryReadModel::new(&data);
    let mut engine = GitEngine::from(git.engine());
    let status = Arc::new(ScriptedStatus {
        inner: Arc::clone(&engine.status),
        ignored: Mutex::default(),
        fail: AtomicBool::new(false),
        calls: AtomicUsize::new(0),
    });
    engine.status = Arc::clone(&status) as Arc<dyn StatusPort>;
    let mut info = data.repo.clone();
    if bare {
        info.worktree = None;
    }
    let id = info.id.clone();
    let fs = Arc::new(InMemoryFileSystem::default());
    seed(&fs);
    let api = Arc::new(FakeLanguageModel::new());
    let cli = Arc::new(FakeLanguageModel::new());
    let secrets = Arc::new(CountingSecrets {
        inner: InMemorySecretStore::new(),
        gets: AtomicUsize::new(0),
    });
    let mut env = FakeEnv::new();
    env.set(KEY_ENV, key);
    let gw = gateway.then(|| {
        Arc::new(ModelGateway::new(
            Arc::clone(&api) as _,
            Arc::clone(&cli) as _,
            Arc::clone(&secrets) as Arc<dyn SecretStorePort>,
            Arc::new(env) as Arc<dyn EnvPort>,
        ))
    });
    let store = Arc::new(InMemoryDocumentStore::new());
    let settings = Arc::new(FixedAnalysis::default());
    settings.set(|s| {
        s.model = MODEL.to_owned();
        s.max_input_tokens = 150_000;
        s.confirm_above_usd = 0.5;
    });
    let service = ArchitectureService::new(ArchitectureDeps {
        fs: Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        repos: Arc::new(OneRepo { info, engine }),
        settings: Arc::new(NoLayers),
        documents: Arc::clone(&store) as Arc<dyn DocumentStorePort>,
        clock: Arc::new(FakeClock::new()),
        pool: Arc::new(InlinePool),
        gateway: gw,
        analysis_settings: Arc::clone(&settings) as _,
        random: Arc::new(CountingRandom::default()),
    });
    Rig {
        service,
        fs,
        api,
        cli,
        secrets,
        store,
        settings,
        status,
        id,
        model: shop_model(),
    }
}

pub(crate) fn rig() -> Rig {
    rig_with(true, None, false)
}

/// The id of the relation from the api to the database.
pub(crate) fn api_db() -> String {
    ElementId::relation(&api(), &db(), RelationKind::ReadsWrites, None).to_string()
}

/// A good answer for the shop: the checkout with its failure branch, the webhook with its bad
/// signature branch, and a description of the api.
pub(crate) fn good_answer() -> String {
    json!({
        "flows": [
            {
                "title": "Checkout",
                "kind": "payment",
                "steps": [
                    { "from": user().as_str(), "to": api().as_str(), "message": "POST /checkout", "kind": "request", "cites": ["P1"] },
                    { "from": api().as_str(), "to": stripe().as_str(), "message": "Create a payment intent", "kind": "request", "cites": ["W1"] },
                    { "from": stripe().as_str(), "to": api().as_str(), "message": "The intent", "kind": "response", "cites": ["W1"] },
                    { "from": api().as_str(), "to": user().as_str(), "message": "201 with the client secret", "kind": "response", "cites": ["W1"] }
                ],
                "branches": [
                    {
                        "after_step": 1, "kind": "failure", "condition": "the payment fails",
                        "steps": [ { "from": api().as_str(), "to": user().as_str(), "message": "402 payment failed", "kind": "response", "cites": ["W1"] } ],
                        "cites": ["W1"]
                    }
                ],
                "note": ""
            },
            {
                "title": "Stripe webhook",
                "kind": "webhook",
                "steps": [
                    { "from": stripe().as_str(), "to": api().as_str(), "message": "POST /webhooks/stripe", "kind": "request", "cites": ["P5", "W4"] },
                    { "from": api().as_str(), "to": db().as_str(), "message": "Record the event", "kind": "store", "cites": [api_db()] }
                ],
                "branches": [
                    { "after_step": 0, "kind": "failure", "condition": "the signature is wrong", "steps": [], "cites": ["W4"] }
                ],
                "note": ""
            }
        ],
        "descriptions": [
            { "container": api().as_str(), "text": "The shop's HTTP API.", "cites": ["P1"] }
        ]
    })
    .to_string()
}

fn reason(e: &AppError) -> Option<&str> {
    analysis_reason(e)
}

fn detail<'a>(e: &'a AppError, key: &str) -> Option<&'a str> {
    e.details().get(key).and_then(DetailValue::as_str)
}

// ---------------------------------------------------------------------------------------------
// prepare

#[test]
fn prepare_chooses_the_windows_of_entry_points_and_source_relations_in_order() {
    let r = rig();
    let plan = r.prepare().unwrap();
    let windows: Vec<(&str, &str, u32, u32)> = plan
        .windows
        .iter()
        .map(|w| (w.id.as_str(), w.path.as_str(), w.start, w.lines))
        .collect();
    assert_eq!(
        windows,
        [
            ("W1", CHECKOUT, 1, 24),
            ("W2", ORDERS, 8, 35),
            ("W3", ORDERS, 138, 25),
            ("W4", WEBHOOKS, 1, 21),
        ]
    );
    assert_eq!(plan.unreadable.len(), 0);
    assert!(plan.plan.excluded.is_empty(), "{:?}", plan.plan.excluded);
    let included: Vec<&str> = plan.plan.included.iter().map(|f| &*f.path).collect();
    assert_eq!(included, [CHECKOUT, ORDERS, WEBHOOKS]);
    assert!(plan.plan.included.iter().all(|f| &*f.layer == "api"));
    assert_eq!(plan.plan.enabled, Enabled::On);
    assert_eq!(plan.plan.backend, AnalysisBackend::ClaudeCode);
    assert!(plan.plan.budget_usd.is_some());
    assert!(!plan.plan.cached);
    assert_eq!(r.model_calls(), 0, "prepare never calls the model");
}

#[test]
fn no_window_comes_from_a_pipeline_a_workflow_file_or_a_manifest() {
    let r = rig();
    let plan = r.prepare().unwrap();
    assert!(
        plan.windows
            .iter()
            .all(|w| w.path.starts_with("services/api/src/"))
    );
    let prompt = r.service.preview_flows(&plan.plan.plan_id).unwrap();
    assert!(!prompt.contains(".github/workflows"));
    assert!(!prompt.contains("package.json"));
    assert!(
        !prompt.contains("placeholder-value"),
        "a workflow's env value"
    );
    assert_eq!(r.model_calls(), 0);
}

#[test]
fn every_exclusion_reason_is_listed_with_its_reason_and_no_window() {
    let r = rig();
    let leak = ["const tok", "en = \"", "q8Zr0pLm", "2vXk9", "\";"].concat();
    r.fs.seed([
        (
            "/repo/services/api/src/bin.ts".to_owned(),
            b"abc\0def\n".to_vec(),
        ),
        (
            "/repo/services/api/src/ignored.ts".to_owned(),
            b"// ignored\n".to_vec(),
        ),
        (
            "/repo/services/api/src/credentials.ts".to_owned(),
            b"// creds\n".to_vec(),
        ),
        (
            "/repo/services/api/src/leak.ts".to_owned(),
            text(30, "leak", &[(10, leak.as_str())]).into_bytes(),
        ),
        (
            "/repo/services/api/sub/lib.ts".to_owned(),
            b"// sub\n".to_vec(),
        ),
        (
            "/repo/services/api/sub/.git".to_owned(),
            b"gitdir: ../.git/modules/sub\n".to_vec(),
        ),
        (
            "/repo/services/api/src/huge.ts".to_owned(),
            vec![b'a'; 2 * 1024 * 1024 + 1],
        ),
    ]);
    r.status
        .ignored
        .lock()
        .unwrap()
        .insert("services/api/src/ignored.ts".to_owned());
    let mut model = r.model.clone();
    let api_ctr = model.containers.iter_mut().find(|c| c.id == api()).unwrap();
    for (file, line) in [
        ("services/api/src/bin.ts", 1),
        ("services/api/src/ignored.ts", 1),
        ("services/api/src/credentials.ts", 1),
        ("services/api/src/leak.ts", 2),
        ("services/api/sub/lib.ts", 1),
        ("services/api/src/huge.ts", 1),
    ] {
        api_ctr
            .entrypoints
            .push(entry(EntrypointKind::Http, "GET", "/x", file, line));
    }
    let plan = r.prepare_with(&model, &[CHECKOUT.to_owned()]).unwrap();
    let reasons: Vec<(&str, ExcludeReason)> = plan
        .plan
        .excluded
        .iter()
        .map(|e| (&*e.path, e.reason))
        .collect();
    assert_eq!(
        reasons,
        [
            ("services/api/src/bin.ts", ExcludeReason::Binary),
            (CHECKOUT, ExcludeReason::UserExcluded),
            ("services/api/src/credentials.ts", ExcludeReason::SecretPath),
            ("services/api/src/huge.ts", ExcludeReason::TooLarge),
            ("services/api/src/ignored.ts", ExcludeReason::Ignored),
            ("services/api/src/leak.ts", ExcludeReason::SecretContent),
            ("services/api/sub/lib.ts", ExcludeReason::Submodule),
        ]
    );
    let leak_detail = plan.plan.excluded[5].detail.clone().unwrap();
    assert_eq!(leak_detail.rule, "credential-assignment");
    assert_eq!(leak_detail.line, Some(10), "the file's own line number");
    let credentials = plan.plan.excluded[2].detail.clone().unwrap();
    assert_eq!(credentials.rule, "credentials-name");
    for e in &plan.plan.excluded {
        assert_eq!(
            e.overridable,
            e.reason == ExcludeReason::UserExcluded,
            "only the user's choice can be undone: {e:?}"
        );
    }
    assert_eq!(
        plan.plan.cuts.too_large,
        [Arc::from("services/api/src/huge.ts")]
    );
    let paths: BTreeSet<&str> = plan.windows.iter().map(|w| w.path.as_str()).collect();
    assert_eq!(paths, BTreeSet::from([ORDERS, WEBHOOKS]));
    let prompt = r.service.preview_flows(&plan.plan.plan_id).unwrap();
    assert!(!prompt.contains("q8Zr0pLm"));
    assert!(!prompt.contains("checkoutRouter"));
    assert_eq!(plan.unreadable.len(), 0);
}

#[test]
fn a_missing_a_linked_and_an_outside_file_give_no_window_and_are_unreadable_not_excluded() {
    let r = rig();
    r.fs.seed([
        ("/elsewhere/out.ts", "// outside\n"),
        ("/repo/services/api/src/keep.ts", "// keep\n"),
    ]);
    r.fs.symlink(
        "/repo/services/api/src/linked.ts",
        &format!("/repo/{CHECKOUT}"),
    );
    r.fs.symlink("/repo/services/api/linked-dir", "/elsewhere");
    let mut model = r.model.clone();
    let api_ctr = model.containers.iter_mut().find(|c| c.id == api()).unwrap();
    for file in [
        "services/api/src/gone.ts",
        "services/api/src/linked.ts",
        "services/api/linked-dir/out.ts",
    ] {
        api_ctr
            .entrypoints
            .push(entry(EntrypointKind::Http, "GET", "/y", file, 1));
    }
    let plan = r.prepare_with(&model, &[]).unwrap();
    assert_eq!(
        plan.unreadable,
        [
            "services/api/linked-dir/out.ts",
            "services/api/src/gone.ts",
            "services/api/src/linked.ts"
        ]
    );
    assert!(plan.plan.excluded.is_empty(), "{:?}", plan.plan.excluded);
    assert_eq!(plan.windows.len(), 4);
    let prompt = r.service.preview_flows(&plan.plan.plan_id).unwrap();
    assert!(!prompt.contains("// outside"));
    assert!(
        !prompt.contains("\"window\":\"W5\""),
        "no window for the link or the outside file"
    );
}

#[test]
fn an_ignore_check_that_fails_fails_closed() {
    let r = rig();
    r.status.fail.store(true, Ordering::SeqCst);
    let e = r.prepare().unwrap_err();
    assert_eq!(reason(&e), Some("ignore_check_failed"));
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(r.status.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn the_largest_windows_are_left_out_last_first_until_the_estimate_fits() {
    let r = rig();
    let full = r.prepare().unwrap();
    // One token under the full estimate: the largest window (the first orders window) goes.
    r.settings
        .set(|s| s.max_input_tokens = full.plan.est_input_tokens - 1);
    let plan = r.prepare().unwrap();
    let windows: Vec<(&str, &str, u32)> = plan
        .windows
        .iter()
        .map(|w| (w.id.as_str(), w.path.as_str(), w.start))
        .collect();
    assert_eq!(
        windows,
        [
            ("W1", CHECKOUT, 1),
            ("W2", ORDERS, 138),
            ("W3", WEBHOOKS, 1)
        ]
    );
    assert_eq!(plan.plan.excluded.len(), 1);
    let e = &plan.plan.excluded[0];
    assert_eq!((&*e.path, e.reason), (ORDERS, ExcludeReason::OverBudget));
    let detail = e.detail.clone().unwrap();
    assert_eq!(
        (detail.rule.as_str(), detail.line),
        (OVER_BUDGET_RULE, Some(8))
    );
    assert_eq!(plan.plan.cuts.over_budget, [Arc::from(ORDERS)]);
    assert!(plan.plan.est_input_tokens < full.plan.est_input_tokens);
    // Nothing fits: too large, nothing prepared.
    r.settings.set(|s| s.max_input_tokens = 10);
    let e = r.prepare().unwrap_err();
    assert_eq!(reason(&e), Some("too_large"));
}

#[test]
fn the_plan_holds_the_key_status_on_the_api_key_backend_and_none_on_claude_code() {
    let r = rig_with(true, Some(&env_key()), false);
    let plan = r.prepare().unwrap();
    assert_eq!(plan.plan.key, None);
    assert_eq!(
        r.secrets.gets.load(Ordering::SeqCst),
        0,
        "Claude Code never reads the keychain"
    );
    assert_eq!(r.secrets.inner.probes(), 0);
    r.settings.set(|s| s.backend = AnalysisBackend::ApiKey);
    let plan = r.prepare().unwrap();
    let key = plan.plan.key.unwrap();
    assert_eq!(key.source, KeySource::Env);
    assert_eq!(plan.plan.budget_usd, None);
    assert_eq!(r.model_calls(), 0, "no token count before consent");
}

#[test]
fn a_run_reads_the_key_once_and_no_key_comes_before_consent() {
    let r = rig_with(true, None, false);
    r.settings.set(|s| s.backend = AnalysisBackend::ApiKey);
    let plan = r.prepare().unwrap();
    assert_eq!(
        plan.plan.key.as_ref().map(|k| k.source),
        Some(KeySource::None)
    );
    assert!(plan.plan.consent.required());
    let before = r.secrets.gets.load(Ordering::SeqCst);
    let e = r.run(&plan, false).unwrap_err();
    assert_eq!(reason(&e), Some("no_key"), "no key is said before consent");
    assert_eq!(r.secrets.gets.load(Ordering::SeqCst), before + 1);
    assert_eq!(r.model_calls(), 0);

    block_on(
        r.secrets
            .inner
            .set(KEY_SERVICE, KEY_ACCOUNT, &Secret::new(env_key())),
    )
    .unwrap();
    r.answer(&good_answer());
    let before = r.secrets.gets.load(Ordering::SeqCst);
    let e = r.run(&plan, false).unwrap_err();
    assert_eq!(reason(&e), Some("consent_required"));
    let probes = r.secrets.inner.probes();
    let result = r.run(&plan, true).unwrap();
    assert_eq!(
        r.secrets.gets.load(Ordering::SeqCst),
        before + 2,
        "one read per run"
    );
    assert_eq!(
        r.secrets.inner.probes(),
        probes,
        "a run never asks the keychain's status"
    );
    assert_eq!(result.backend, AnalysisBackend::ApiKey);
    assert_eq!(r.api.count_requests().len(), 1, "counted once");
    assert_eq!(r.api.requests().len(), 1, "sent once");
    assert!(r.api.keys().iter().all(|k| k == &env_key()));
}

#[test]
fn each_switch_off_answers_disabled_from_prepare_preview_and_run_and_nothing_is_sent() {
    let r = rig();
    let plan = r.prepare().unwrap();
    for (global, repo, key) in [
        (false, true, "analysis.disabled"),
        (true, false, "analysis.disabledRepo"),
    ] {
        r.settings.set(|s| {
            s.enabled_global = global;
            s.enabled_repo = repo;
        });
        let e = r.prepare().unwrap_err();
        assert_eq!((reason(&e), e.message().key), (Some("disabled"), key));
        let e = r.service.preview_flows(&plan.plan.plan_id).unwrap_err();
        assert_eq!((reason(&e), e.message().key), (Some("disabled"), key));
        let e = r.run(&plan, true).unwrap_err();
        assert_eq!((reason(&e), e.message().key), (Some("disabled"), key));
        let e = block_on(r.service.cached_flows(&r.id, &r.model, &o())).unwrap_err();
        assert_eq!(reason(&e), Some("disabled"));
    }
    assert_eq!(r.model_calls(), 0);
    assert_eq!(
        r.status.calls.load(Ordering::SeqCst),
        1,
        "nothing prepared while off"
    );
}

#[test]
fn without_a_gateway_flows_are_off_and_a_bare_repository_has_none() {
    let r = rig_with(false, None, false);
    let e = r.prepare().unwrap_err();
    assert_eq!(
        (reason(&e), e.message().key),
        (Some("disabled"), "analysis.disabled")
    );
    let r = rig_with(true, None, true);
    let e = r.prepare().unwrap_err();
    assert_eq!(e.code(), ErrorCode::Unsupported);
    let e =
        block_on(
            r.service
                .prepare_flows(&RepoId::parse("not-open").unwrap(), &r.model, &[], &o()),
        )
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
}

// ---------------------------------------------------------------------------------------------
// run

#[test]
fn consent_then_run_verifies_caches_and_records_the_flows_consent() {
    let r = rig();
    let plan = r.prepare().unwrap();
    match &plan.plan.consent {
        ConsentNeed::Required { reasons, .. } => assert_eq!(reasons, &[ConsentReason::First]),
        other @ ConsentNeed::NotNeeded => panic!("{other:?}"),
    }
    r.answer(&good_answer());
    let e = r.run(&plan, false).unwrap_err();
    assert_eq!(reason(&e), Some("consent_required"));
    assert_eq!(r.model_calls(), 0, "nothing sent without consent");
    let phases = Mutex::new(Vec::new());
    let result = block_on(r.service.run_flows(
        &plan.plan.plan_id,
        true,
        &|p| phases.lock().unwrap().push(p),
        &o(),
    ))
    .unwrap();
    assert_eq!(
        *phases.lock().unwrap(),
        [Phase::Waiting, Phase::Validating, Phase::Done]
    );
    let titles: Vec<&str> = result.flows.iter().map(|f| &*f.title).collect();
    assert_eq!(titles, ["Checkout", "Stripe webhook"]);
    assert_eq!(result.flows[0].id.as_str(), "flow:checkout");
    assert_eq!(result.dropped, FlowsDropped::default());
    assert_eq!(result.notes.len(), 0);
    assert!(result.cost_reported);
    assert_eq!(result.cost_usd, Some(0.012));
    assert_eq!(result.served_model, MODEL);
    assert_eq!(
        result.descriptions,
        [(api(), "The shop's HTTP API.".to_owned())]
    );
    // The request is the previewed prompt, with the schema and the spending cap.
    let sent = &r.cli.requests()[0];
    let preview = r.service.preview_flows(&plan.plan.plan_id).unwrap();
    let text: Vec<&str> = sent
        .system
        .iter()
        .chain(&sent.user)
        .map(|b| b.text.as_str())
        .collect();
    assert_eq!(text.join("\n\n"), &*preview);
    assert_eq!(sent.output_schema.as_deref(), Some(FLOWS_SCHEMA));
    assert!(sent.max_budget_micro_usd.is_some());
    // The consent is the flows' own record, of the flows prompt's version.
    let names = r.store.names();
    assert!(
        names.iter().any(|n| n.starts_with("architecture-consent/")),
        "{names:?}"
    );
    assert!(!names.iter().any(|n| n.starts_with("analysis-consent/")));
    let again = r.prepare().unwrap();
    assert_eq!(again.plan.consent, ConsentNeed::NotNeeded);
    assert!(again.plan.cached);
    // A second run of the same request is a cache hit, with no model call.
    let calls = r.model_calls();
    let hit = r.run(&again, false).unwrap();
    assert_eq!(hit, result);
    assert_eq!(r.model_calls(), calls);
}

#[test]
fn every_request_that_sends_asks_even_after_consent() {
    let r = rig();
    let first = r.prepare().unwrap();
    r.answer(&good_answer());
    r.run(&first, true).unwrap();
    assert_eq!(r.model_calls(), 1);
    // An edited cited line: a new request, with the same model, effort, backend, prompt
    // version and about the same bytes. The record would let it through; flows ask anyway.
    r.fs.seed([(
        format!("/repo/{CHECKOUT}"),
        text(
            40,
            "checkout",
            &[(10, "checkoutRouter.post('/v2', async (req, res) => {")],
        ),
    )]);
    let plan = r.prepare().unwrap();
    assert!(!plan.plan.cached);
    assert_eq!(
        plan.plan.consent,
        ConsentNeed::Required {
            reasons: vec![ConsentReason::EveryRequest],
            new_paths: 0,
        }
    );
    let e = r.run(&plan, false).unwrap_err();
    assert_eq!(reason(&e), Some("consent_required"));
    assert_eq!(r.model_calls(), 1, "nothing sent without the dialog");
    r.answer(&good_answer());
    r.run(&plan, true).unwrap();
    assert_eq!(r.model_calls(), 2, "sent once the user accepted");
    // A new file the record does not list is counted.
    r.fs.seed([(
        "/repo/services/api/src/extra.ts".to_owned(),
        text(30, "extra", &[]),
    )]);
    let mut model = r.model.clone();
    model
        .containers
        .iter_mut()
        .find(|c| c.id == api())
        .unwrap()
        .entrypoints
        .push(entry(
            EntrypointKind::Http,
            "GET",
            "/extra",
            "services/api/src/extra.ts",
            15,
        ));
    let wider = r.prepare_with(&model, &[]).unwrap();
    assert_eq!(
        wider.plan.consent,
        ConsentNeed::Required {
            reasons: vec![ConsentReason::EveryRequest],
            new_paths: 1,
        }
    );
    let e = r.run(&wider, false).unwrap_err();
    assert_eq!(reason(&e), Some("consent_required"));
    assert_eq!(r.model_calls(), 2);
}

#[test]
fn a_cached_answer_needs_no_consent_and_sends_nothing() {
    let r = rig();
    let first = r.prepare().unwrap();
    r.answer(&good_answer());
    let result = r.run(&first, true).unwrap();
    let names = r.store.names();
    let plan = r.prepare().unwrap();
    assert!(plan.plan.cached);
    assert_eq!(plan.plan.consent, ConsentNeed::NotNeeded);
    let calls = r.model_calls();
    let phases = Mutex::new(Vec::new());
    let hit = block_on(r.service.run_flows(
        &plan.plan.plan_id,
        false,
        &|p| phases.lock().unwrap().push(p),
        &o(),
    ))
    .unwrap();
    assert_eq!(hit, result);
    assert_eq!(*phases.lock().unwrap(), [Phase::Done]);
    assert_eq!(r.model_calls(), calls, "the cache answers, nothing is sent");
    assert_eq!(r.store.names(), names, "no consent is written for a hit");
}

#[test]
fn a_cut_off_answer_is_not_cached_and_reports_its_cost() {
    let r = rig();
    let plan = r.prepare().unwrap();
    let usage = ModelUsage {
        input: 100,
        output: 16_000,
        cache_creation: 0,
        cache_read: 0,
    };
    r.cli.push(
        ModelOutcome::stopped(MODEL, ModelStopReason::MaxTokens, usage).with_reported_cost(5_000),
    );
    let e = r.run(&plan, true).unwrap_err();
    assert_eq!(reason(&e), Some("cut_off"));
    assert_eq!(
        e.details()
            .get("costMicroUsd")
            .and_then(DetailValue::as_i64),
        Some(5_000)
    );
    assert_eq!(block_on(r.service.flows.cache.count(&o())).unwrap(), 0);
    assert!(!r.prepare().unwrap().plan.cached);
    // An answer that is not JSON is a bad answer, charged too.
    r.cli.push(ModelOutcome::text(MODEL, "no json", usage));
    let e = r.run(&plan, true).unwrap_err();
    assert_eq!(reason(&e), Some("bad_answer"));
}

#[test]
fn cancelling_before_sending_sends_nothing() {
    let r = rig();
    let plan = r.prepare().unwrap();
    r.answer(&good_answer());
    let cancel = CancellationToken::new();
    cancel.cancel();
    let opts = CallOptions {
        cancel,
        ..CallOptions::default()
    };
    let e = block_on(r.service.run_flows(&plan.plan.plan_id, true, &quiet, &opts)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(r.model_calls(), 0);
}

#[test]
fn an_expired_plan_and_a_changed_backend_ask_to_prepare_again() {
    let r = rig();
    let e = r.service.preview_flows("nope").unwrap_err();
    assert_eq!(reason(&e), Some("plan_expired"));
    let plan = r.prepare().unwrap();
    r.settings.set(|s| s.backend = AnalysisBackend::ApiKey);
    let e = r.run(&plan, true).unwrap_err();
    assert_eq!(reason(&e), Some("plan_expired"));
    // At most eight plans are kept.
    r.settings.set(|s| s.backend = AnalysisBackend::ClaudeCode);
    let first = r.prepare().unwrap();
    for _ in 0..MAX_PLANS {
        r.prepare().unwrap();
    }
    let e = r.service.preview_flows(&first.plan.plan_id).unwrap_err();
    assert_eq!(reason(&e), Some("plan_expired"));
}

#[test]
fn a_credential_in_an_element_name_fails_closed_naming_the_source_and_the_rule() {
    let r = rig();
    let mut model = r.model.clone();
    model.externals[1].name = Arc::from(["ghp", "_", &"b".repeat(36)].concat());
    let e = r.prepare_with(&model, &[]).unwrap_err();
    assert_eq!(reason(&e), Some("secret_in_prompt"));
    assert_eq!(detail(&e, "source"), Some("element name"));
    assert_eq!(detail(&e, "rule"), Some("github-token"));
    assert!(!e.message().fallback.contains("bbbb"));
}

#[test]
fn cached_flows_leaves_out_a_flow_whose_parts_are_gone_and_counts_it() {
    let r = rig();
    assert_eq!(
        block_on(r.service.cached_flows(&r.id, &r.model, &o())).unwrap(),
        None
    );
    let plan = r.prepare().unwrap();
    r.answer(&good_answer());
    let result = r.run(&plan, true).unwrap();
    let cached = block_on(r.service.cached_flows(&r.id, &r.model, &o()))
        .unwrap()
        .unwrap();
    assert_eq!(cached.result, result);
    assert_eq!(cached.left_out, 0);
    // The database is gone: the webhook flow (which writes to it) is left out and counted.
    let mut model = r.model.clone();
    model.containers.retain(|c| c.id != db());
    model.relations.retain(|rel| rel.to != db());
    let cached = block_on(r.service.cached_flows(&r.id, &model, &o()))
        .unwrap()
        .unwrap();
    let titles: Vec<&str> = cached.result.flows.iter().map(|f| &*f.title).collect();
    assert_eq!(titles, ["Checkout"]);
    assert_eq!(cached.left_out, 1);
    // The api is gone too: nothing is left.
    model.containers.retain(|c| c.id != api());
    assert_eq!(
        block_on(r.service.cached_flows(&r.id, &model, &o())).unwrap(),
        None
    );
    assert_eq!(r.model_calls(), 1, "no request to look up a result");
}

#[test]
fn clear_cache_removes_the_flows_results_and_keeps_the_consent() {
    let r = rig();
    let plan = r.prepare().unwrap();
    r.answer(&good_answer());
    r.run(&plan, true).unwrap();
    assert_eq!(block_on(r.service.flows.cache.count(&o())).unwrap(), 1);
    block_on(r.service.clear_cache(&o())).unwrap();
    assert_eq!(block_on(r.service.flows.cache.count(&o())).unwrap(), 0);
    assert_eq!(
        block_on(r.service.cached_flows(&r.id, &r.model, &o())).unwrap(),
        None
    );
    assert!(
        r.store
            .names()
            .iter()
            .any(|n| n.starts_with("architecture-consent/"))
    );
}

#[test]
fn the_records_of_the_api_serialise_with_camel_case_names_and_read_back() {
    let r = rig();
    let plan = r.prepare().unwrap();
    let v = serde_json::to_value(&plan).unwrap();
    assert!(v.get("unreadable").is_some());
    assert_eq!(
        v["windows"][0],
        json!({ "id": "W1", "path": CHECKOUT, "start": 1, "lines": 24, "wholeFile": false })
    );
    let back: FlowsPlan = serde_json::from_value(v).unwrap();
    assert_eq!(back, plan);
    r.answer(&good_answer());
    let result = r.run(&plan, true).unwrap();
    let v = serde_json::to_value(&result).unwrap();
    for key in [
        "flows",
        "descriptions",
        "dropped",
        "notes",
        "usage",
        "costUsd",
        "costReported",
        "servedModel",
        "backend",
        "resultKey",
    ] {
        assert!(v.get(key).is_some(), "{key}");
    }
    assert_eq!(
        v["dropped"],
        json!({ "steps": 0, "flows": 0, "descriptions": 0 })
    );
    let back: FlowsResult = serde_json::from_value(v).unwrap();
    assert_eq!(back, result);
    let cached = CachedFlows {
        result,
        made_at_ms: 5,
        left_out: 1,
    };
    let v: Value = serde_json::to_value(&cached).unwrap();
    assert_eq!(
        (v["madeAtMs"].clone(), v["leftOut"].clone()),
        (json!(5), json!(1))
    );
    assert_eq!(serde_json::from_value::<CachedFlows>(v).unwrap(), cached);
}

#[test]
fn the_schema_offers_every_flow_kind_but_the_deploy_flow() {
    let schema: Value = serde_json::from_str(FLOWS_SCHEMA).unwrap();
    let kinds = &schema["properties"]["flows"]["items"]["properties"]["kind"]["enum"];
    let names: Vec<&str> = kinds
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "auth",
            "core",
            "payment",
            "webhook",
            "backgroundJob",
            "other"
        ]
    );
    for n in names {
        let kind: FlowKind = serde_json::from_value(json!(n)).unwrap();
        assert_ne!(kind, FlowKind::Deploy);
    }
}
