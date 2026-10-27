//! Port of `integrations/decorations.test.ts`: `PrDecorationProvider` (F-004, F-119, F-124)
//! and `PrDecorationLoader`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    reason = "test code: failures are assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gitaverse_app_integrations::{
    DefaultTrackerService, IssueLink, IssueLinkSource, PrBranchEntry, PrDecorationEvent,
    PrDecorationLoader, PrDecorationLoaderDeps, PrDecorationProvider, PrDecorationSnapshot,
    RemoteMatcher, RemoteMatcherDeps,
};
use gitaverse_domain::{HeadKind, HeadState, Oid, Ref, RefName};
use gitaverse_graph::{
    Decoration, DecorationProvider, DecorationValue, RefDecorator, RefVisibility,
};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, ErrorCode, Result};
use gitaverse_ports::{
    HostedCiState, HostedCiStatus, HostedPrSide, HostedPrState, HostedPullRequest, HostedRepoId,
    HostedReviewState,
};
use gitaverse_testing::DocumentStoreOp;
use support::{
    FakeRepo, Harness, HarnessOptions, block, code_of, err, harness, lock, must, plain_ref, user,
};

fn base() -> HostedRepoId {
    HostedRepoId {
        host: "fake.example".into(),
        owner: "acme".into(),
        name: "app".into(),
    }
}

fn fork() -> HostedRepoId {
    HostedRepoId {
        host: "fake.example".into(),
        owner: "bob".into(),
        name: "app".into(),
    }
}

fn sha(c: &str) -> String {
    c.repeat(40)
}

fn r(name: &str, oid: &str, upstream: Option<&str>) -> Ref {
    plain_ref(name, oid, upstream)
}

fn side(r: &str, c: &str, repo: Option<HostedRepoId>) -> HostedPrSide {
    HostedPrSide {
        ref_name: r.into(),
        sha: sha(c),
        repo,
        clone_url: None,
    }
}

fn pr(n: u64, head: HostedPrSide, f: impl FnOnce(&mut HostedPullRequest)) -> HostedPullRequest {
    let mut p = HostedPullRequest {
        number: n,
        title: format!("PR {n}"),
        body: String::new(),
        state: HostedPrState::Open,
        draft: false,
        author: user("ann"),
        web_url: format!("https://fake.example/acme/app/pull/{n}"),
        head,
        base: side("main", "0", Some(base())),
        checkout_ref: None,
        labels: vec![],
        assignees: vec![],
        reviewers: vec![],
        review_state: HostedReviewState::Approved,
        mergeable: Some(true),
        created_at: 1,
        updated_at: i64::try_from(n).unwrap(),
        merged_at: None,
    };
    f(&mut p);
    p
}

fn text(s: &str) -> DecorationValue {
    DecorationValue::Text(s.into())
}

fn num(n: u32) -> DecorationValue {
    DecorationValue::Number(f64::from(n))
}

fn deco(kind: &str, t: &str, data: &[(&str, DecorationValue)]) -> Decoration {
    data.iter()
        .fold(Decoration::new(kind).with_text(t), |d, (k, v)| {
            d.with_data(*k, v.clone())
        })
}

struct Fixture {
    open: HostedPullRequest,
    merged: HostedPullRequest,
    snapshot: PrDecorationSnapshot,
}

fn fixture() -> Fixture {
    let open = pr(7, side("feature", "b", Some(base())), |p| p.draft = true);
    let merged = pr(5, side("done", "d", Some(base())), |p| {
        p.state = HostedPrState::Merged;
    });
    let closed_old = pr(4, side("feature", "9", Some(base())), |p| {
        p.state = HostedPrState::Closed;
        p.updated_at = 1;
    });
    let ci = |c: &str, state: HostedCiState, url: Option<&str>| HostedCiStatus {
        sha: sha(c),
        state,
        checks: vec![],
        url: url.map(str::to_owned),
    };
    let entry = |branch: &str, p: &HostedPullRequest| PrBranchEntry {
        remote: "origin".into(),
        branch: branch.into(),
        pull_request: p.clone(),
    };
    let snapshot = PrDecorationSnapshot {
        provider_id: "fake".into(),
        entries: vec![
            entry("feature", &closed_old),
            entry("feature", &open),
            entry("done", &merged),
        ],
        ci: BTreeMap::from([
            (
                sha("b"),
                ci("b", HostedCiState::Failure, Some("https://ci/b")),
            ),
            (sha("e"), ci("e", HostedCiState::None, None)),
            (sha("f"), ci("f", HostedCiState::Success, None)),
        ]),
        issue_links: BTreeMap::from([(
            "fix/42-x".to_owned(),
            IssueLink {
                provider_id: "fake".into(),
                host: "fake.example".into(),
                owner: "acme".into(),
                name: "app".into(),
                number: 42,
                key: "#42".into(),
                title: "x".into(),
                web_url: "https://i/42".into(),
            },
        )]),
        partial: false,
    };
    Fixture {
        open,
        merged,
        snapshot,
    }
}

fn kinds(d: &[Decoration]) -> Vec<String> {
    d.iter().map(|x| x.kind.clone()).collect()
}

#[test]
fn badges_remote_branches_tracking_local_branches_ci_and_issue_links() {
    let f = fixture();
    let p = PrDecorationProvider::new();
    let changes = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&changes);
    let _l = p.events.on(move |e| {
        let PrDecorationEvent::Changed { entries } = e;
        lock(&sink).push(*entries);
    });
    p.update(f.snapshot.clone());
    assert_eq!(*lock(&changes), [3]);
    assert_eq!(
        p.decorations_for(&r("refs/remotes/origin/feature", "b", None)),
        [
            deco(
                "pr",
                "#7",
                &[
                    ("number", num(7)),
                    ("url", text(&f.open.web_url)),
                    ("state", text("open")),
                    ("draft", DecorationValue::Bool(true)),
                    ("review", text("approved")),
                    ("provider", text("fake")),
                ]
            ),
            deco(
                "ci",
                "failure",
                &[
                    ("state", text("failure")),
                    ("sha", text(&sha("b"))),
                    ("url", text("https://ci/b")),
                ]
            ),
        ]
    );
    assert_eq!(
        kinds(&p.decorations_for(&r(
            "refs/heads/local-name",
            "b",
            Some("refs/remotes/origin/feature")
        ))),
        ["pr", "ci"]
    );
    assert_eq!(
        p.decorations_for(&r("refs/heads/done", "d", Some("refs/remotes/origin/done"))),
        [deco(
            "mergedPr",
            "#5",
            &[
                ("number", num(5)),
                ("url", text(&f.merged.web_url)),
                ("provider", text("fake")),
            ]
        )]
    );
    assert_eq!(
        p.decorations_for(&r("refs/heads/fix/42-x", "e", None)),
        [deco(
            "issue",
            "#42",
            &[
                ("number", num(42)),
                ("url", text("https://i/42")),
                ("provider", text("fake")),
            ]
        )]
    );
    assert_eq!(
        p.decorations_for(&r("refs/heads/plain", "f", None)),
        [deco(
            "ci",
            "success",
            &[("state", text("success")), ("sha", text(&sha("f")))]
        )]
    );
    assert!(p.decorations_for(&r("refs/tags/v1", "b", None)).is_empty());
    assert!(
        p.decorations_for(&r("refs/heads/x", "1", Some("refs/heads/main")))
            .is_empty()
    );
    assert!(
        p.decorations_for(&r("refs/heads/constructor", "1", None))
            .is_empty()
    );
}

#[test]
fn plugs_into_ref_decorator_and_clears() {
    let f = fixture();
    let p = Arc::new(PrDecorationProvider::new());
    p.update(f.snapshot);
    let d = RefDecorator::new(vec![Arc::clone(&p) as Arc<dyn DecorationProvider>]);
    let labels = d.decorate(
        &[
            r(
                "refs/heads/feature",
                "b",
                Some("refs/remotes/origin/feature"),
            ),
            r("refs/remotes/origin/feature", "b", None),
        ],
        &HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(RefName::parse("refs/heads/feature").unwrap()),
            oid: Some(Oid::parse(&sha("b")).unwrap()),
        },
        &RefVisibility::all(),
    );
    let row = labels.get(&Oid::parse(&sha("b")).unwrap()).unwrap();
    assert_eq!(kinds(&row[0].decorations), ["pr", "ci"]);
    p.clear();
    assert!(p.snapshot().entries.is_empty());
    assert!(
        p.decorations_for(&r("refs/remotes/origin/feature", "b", None))
            .is_empty()
    );
}

#[test]
fn a_throwing_listener_does_not_prevent_the_update() {
    let f = fixture();
    let p = PrDecorationProvider::new();
    let _l = p.events.on(|_| panic!("ui"));
    p.update(f.snapshot.clone());
    assert_eq!(*p.snapshot(), f.snapshot);
}

struct Setup {
    h: Harness,
    repo: FakeRepo,
    loader: PrDecorationLoader,
    trackers: Arc<DefaultTrackerService>,
}

#[derive(Default)]
struct SetupOptions {
    no_trackers: bool,
    trackers: Option<Arc<dyn IssueLinkSource>>,
    merged_limit: Option<usize>,
    max_ci: Option<usize>,
}

fn setup(o: SetupOptions) -> Setup {
    let h = harness(HarnessOptions::default());
    h.world.add_repo("bob", "app", |r| {
        r.fork = true;
        r.parent = Some(base());
    });
    h.world
        .add_pull(&base(), Some(1), side("feature", "b", Some(base())), |_| {});
    h.world
        .add_pull(&base(), Some(2), side("fix", "c", Some(fork())), |_| {});
    h.world
        .add_pull(&base(), Some(3), side("gone", "e", None), |_| {});
    h.world
        .add_pull(&base(), Some(4), side("old", "d", Some(base())), |p| {
            p.state = HostedPrState::Merged;
        });
    h.world.state().ci.insert(
        sha("b"),
        HostedCiStatus {
            sha: sha("b"),
            state: HostedCiState::Success,
            checks: vec![],
            url: None,
        },
    );
    let repo = FakeRepo::new();
    repo.add_remote("origin", "https://fake.example/acme/app.git")
        .add_remote("bob", "https://fake.example/bob/app.git");
    let matcher = Arc::new(RemoteMatcher::new(RemoteMatcherDeps {
        registry: h.registry.clone(),
        accounts: Arc::new(h.accounts.clone()),
        remotes: repo.lister(),
    }));
    let trackers = Arc::new(DefaultTrackerService::new(Arc::clone(&h.store) as _));
    let loader = PrDecorationLoader::new(PrDecorationLoaderDeps {
        matcher,
        trackers: if o.no_trackers {
            None
        } else {
            Some(
                o.trackers
                    .unwrap_or_else(|| Arc::clone(&trackers) as Arc<dyn IssueLinkSource>),
            )
        },
        max_ci_lookups: o.max_ci,
        merged_limit: o.merged_limit,
    });
    Setup {
        h,
        repo,
        loader,
        trackers,
    }
}

fn load(t: &Setup, o: &CallOptions) -> Result<PrDecorationSnapshot> {
    block(t.loader.load(&t.repo.session, o))
}

#[test]
fn loads_open_and_merged_prs_onto_the_remotes_of_their_head_repositories_ci_and_links() {
    let t = setup(SetupOptions::default());
    must(block(t.trackers.link(
        t.repo.session.id.as_str(),
        "fix/9",
        &IssueLink {
            provider_id: "fake".into(),
            host: "fake.example".into(),
            owner: "acme".into(),
            name: "app".into(),
            number: 9,
            key: "#9".into(),
            title: "t".into(),
            web_url: "u".into(),
        },
        &CallOptions::default(),
    )));
    let snap = must(load(&t, &CallOptions::default()));
    let entries: Vec<String> = snap
        .entries
        .iter()
        .map(|e| format!("{}/{}#{}", e.remote, e.branch, e.pull_request.number))
        .collect();
    assert_eq!(entries, ["origin/feature#1", "bob/fix#2", "origin/old#4"]);
    let mut keys: Vec<String> = snap.ci.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, [sha("b"), sha("c"), sha("e")]);
    assert_eq!(snap.ci[&sha("b")].state, HostedCiState::Success);
    assert_eq!(snap.issue_links.keys().collect::<Vec<_>>(), ["fix/9"]);
    assert!(!snap.partial);
    assert_eq!(snap.provider_id, "fake");
}

#[test]
fn caps_ci_lookups_skips_merged_prs_when_disabled_and_works_without_trackers() {
    let t = setup(SetupOptions {
        merged_limit: Some(0),
        max_ci: Some(1),
        no_trackers: true,
        ..SetupOptions::default()
    });
    let snap = must(load(&t, &CallOptions::default()));
    let numbers: Vec<u64> = snap.entries.iter().map(|e| e.pull_request.number).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(snap.ci.keys().cloned().collect::<Vec<_>>(), [sha("b")]);
    assert!(snap.issue_links.is_empty());
}

/// Links that fail (TS replaces `trackers.links`).
struct FailingLinks;

impl IssueLinkSource for FailingLinks {
    fn links<'a>(
        &'a self,
        _repo_id: &'a str,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BTreeMap<String, IssueLink>>> {
        Box::pin(async { Err(err(ErrorCode::Io)) })
    }
}

#[test]
fn best_effort_merged_list_ci_and_link_failures_mark_partial_an_open_circuit_stops_ci() {
    let t = setup(SetupOptions {
        trackers: Some(Arc::new(FailingLinks)),
        ..SetupOptions::default()
    });
    // The first list call is the open PRs: let it pass, fail the merged one.
    let n = Arc::new(Mutex::new(0));
    t.h.world
        .set_hook(Some(Arc::new(move |method: &str, _o: &CallOptions| {
            if method == "pullRequests.list" {
                let mut n = lock(&n);
                *n += 1;
                if *n == 2 {
                    return Some(err(ErrorCode::Io).retryable(true));
                }
            }
            if method == "ciStatus" {
                return Some(
                    err(ErrorCode::Io)
                        .retryable(true)
                        .with_detail("reason", "circuitOpen"),
                );
            }
            None
        })));
    let snap = must(load(&t, &CallOptions::default()));
    assert!(snap.partial);
    assert!(snap.issue_links.is_empty());
    let numbers: Vec<u64> = snap.entries.iter().map(|e| e.pull_request.number).collect();
    assert_eq!(numbers, [1, 2]);
    assert!(snap.ci.is_empty());
    assert!(t.h.world.calls_of("ciStatus").is_empty());
}

#[test]
fn a_non_circuit_ci_failure_continues_with_the_next_head() {
    let t = setup(SetupOptions::default());
    t.h.world.fail_next("ciStatus", err(ErrorCode::NotFound), 1);
    let snap = must(load(&t, &CallOptions::default()));
    assert!(snap.partial);
    assert_eq!(snap.ci.len(), 2);
}

#[test]
fn cancellation_stops_ci_lookups_open_pr_and_remote_errors_fail_the_load() {
    let t = setup(SetupOptions::default());
    let cancel = CancellationToken::new();
    let c = cancel.clone();
    t.h.world
        .set_hook(Some(Arc::new(move |method: &str, _o: &CallOptions| {
            if method == "ciStatus" {
                c.cancel();
            }
            None
        })));
    let r = load(&t, &CallOptions::with_cancel(cancel));
    assert!(must(r).partial);
    let u = setup(SetupOptions::default());
    u.h.world
        .fail_next("pullRequests.list", err(ErrorCode::AuthFailed), 1);
    assert_eq!(
        code_of(&load(&u, &CallOptions::default())),
        ErrorCode::AuthFailed
    );
    let v = setup(SetupOptions::default());
    v.repo.state().remotes.clear();
    assert_eq!(
        code_of(&load(&v, &CallOptions::default())),
        ErrorCode::NotFound
    );
    let w = setup(SetupOptions::default());
    w.h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(code_of(&load(&w, &CallOptions::default())), ErrorCode::Io);
}
