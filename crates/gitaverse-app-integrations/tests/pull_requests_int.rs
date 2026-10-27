//! Port of `integrations/pull-requests.int.test.ts`: pull request checkout on real git (same
//! repository, fork, deleted fork through the PR ref, new worktree) against local bare
//! repositories that stand in for the hosting service (`url.<path>.insteadOf` maps the hosted
//! HTTPS URLs to them), rollback of an added fork remote, branch from issue, and the full flow
//! account → PR list → checkout → decorations through `create_integration_services` with the
//! real remote and local services. No network: the provider is the in-memory fake.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    clippy::assert_is_empty,
    reason = "real-git tests: assertions, and the tests write the fixture repositories with std::fs"
)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_app_commands::RunOptions;
use gitaverse_app_integrations::{
    BranchFromIssueRequest, ConnectAccountRequest, IntegrationServices, IntegrationServicesDeps,
    PullRequestCheckoutMode, PullRequestCheckoutOptions, PullRequestFilter, PullRequestListQuery,
    create_integration_services, remote_port_ref_fetcher,
};
use gitaverse_app_local::{CheckoutPolicy, CheckoutRequest};
use gitaverse_application_testing::remote::{
    RemoteStack, RemoteStackOptions, open_remote_stack, other_clone,
};
use gitaverse_domain::{HeadKind, HeadState};
use gitaverse_git_fixtures::real_os::RealClock;
use gitaverse_git_fixtures::{
    CommitOptions, GitCallOptions, IsolatedGitEnv, RemoteOptions, RepoFixture,
};
use gitaverse_graph::{DecorationProvider, RefDecorator, RefVisibility};
use gitaverse_kernel::{CallOptions, ErrorCode, Secret};
use gitaverse_ports::{HostedCiState, HostedCiStatus, HostedRepoId, RefListOptions};
use gitaverse_testing::{FakeHttpClient, InMemoryDocumentStore};
use support::{
    FakeFactoryOptions, FakeHostingWorld, MemoryCredentialStore, SequenceRandom, block, code_of,
    fake_provider_factory, must, side_of, user,
};

const HOST: &str = "fake.example";
const ORIGIN_URL: &str = "https://fake.example/acme/app.git";
const FORK_URL: &str = "https://fake.example/bob/app.git";
const TOKEN: &str = "fake-token-int-ann";

fn base_id() -> HostedRepoId {
    HostedRepoId {
        host: HOST.into(),
        owner: "acme".into(),
        name: "app".into(),
    }
}

fn fork_id() -> HostedRepoId {
    HostedRepoId {
        host: HOST.into(),
        owner: "bob".into(),
        name: "app".into(),
    }
}

static FORKS: AtomicUsize = AtomicUsize::new(0);

struct Shas {
    feature: String,
    fix: String,
    gone: String,
}

struct World {
    s: RemoteStack,
    services: IntegrationServices,
    shas: Shas,
    fork_path: String,
    _env: IsolatedGitEnv,
}

impl World {
    fn git(&self, args: &[&str]) -> String {
        self.s.git_in(args, None)
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    fn branch(&self) -> String {
        self.git(&["symbolic-ref", "--short", "HEAD"])
    }

    fn upstream_of(&self, b: &str) -> String {
        let r = self
            .s
            .local
            .repo
            .git_with(
                &["rev-parse", "--abbrev-ref", &format!("{b}@{{upstream}}")],
                &GitCallOptions::expect_fail(),
            )
            .unwrap();
        if r.code == 0 {
            String::from_utf8_lossy(&r.stdout).trim().to_owned()
        } else {
            String::new()
        }
    }

    fn remotes(&self) -> Vec<String> {
        self.git(&["remote"])
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn checkout(
        &self,
        n: u64,
        opts: PullRequestCheckoutOptions,
    ) -> gitaverse_kernel::Result<gitaverse_app_integrations::PullRequestCheckoutResult> {
        block(self.services.pull_requests.checkout(
            &self.s.session,
            n,
            &opts,
            &RunOptions::default(),
        ))
    }
}

/// A repository whose `origin` is `https://fake.example/acme/app.git` (rewritten to a local
/// bare repository), with `feature` pushed there, a fork `bob/app` with `fix`, and
/// `refs/pull/3/head` on origin for a PR whose fork was deleted.
fn open() -> World {
    let env = IsolatedGitEnv::new();
    let s = block(open_remote_stack(
        RepoFixture::in_env(&env)
            .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
            .remote("origin", RemoteOptions::default()),
        RemoteStackOptions::default(),
    ));
    let origin_path = s.bare("origin");
    let n = FORKS.fetch_add(1, Ordering::SeqCst) + 1;
    let fork_path = s
        .local
        .repo
        .path()
        .parent()
        .unwrap()
        .join(format!("fork-bob-{n}.git"));
    let origin = origin_path.to_string_lossy().into_owned();
    let fork = fork_path.to_string_lossy().into_owned();
    s.git_in(&["clone", "-q", "--bare", &origin, &fork], None);
    s.git_in(
        &["config", &format!("url.{origin}.insteadOf"), ORIGIN_URL],
        None,
    );
    s.git_in(
        &["config", &format!("url.{fork}.insteadOf"), FORK_URL],
        None,
    );
    s.git_in(&["remote", "set-url", "origin", ORIGIN_URL], None);

    let other = other_clone(&s, &origin_path, "other");
    let feature = other.commit_and_push(&[("feature.txt", "f\n")], Some("refs/heads/feature"));
    other.git(&["checkout", "-q", "main"]);
    let gone = other.commit_and_push(&[("gone.txt", "g\n")], Some("refs/pull/3/head"));
    let fork_clone = other_clone(&s, &fork_path, "bob");
    let fix = fork_clone.commit_and_push(&[("fix.txt", "x\n")], Some("refs/heads/fix"));

    let world = FakeHostingWorld::new(HOST);
    world.add_user("ann", TOKEN, None);
    world.add_repo("acme", "app", |r| r.https_clone_url = ORIGIN_URL.into());
    world.add_repo("bob", "app", |r| {
        r.fork = true;
        r.parent = Some(base_id());
        r.https_clone_url = FORK_URL.into();
    });
    let with_url = |mut side: gitaverse_ports::HostedPrSide, url: Option<&str>| {
        side.clone_url = url.map(str::to_owned);
        side
    };
    world.add_pull(
        &base_id(),
        Some(1),
        with_url(side_of("feature", "0", Some(base_id())), Some(ORIGIN_URL)),
        |p| {
            p.title = "Same repo".into();
            p.author = user("ann");
            p.head.sha.clone_from(&feature);
        },
    );
    world.add_pull(
        &base_id(),
        Some(2),
        with_url(side_of("fix", "0", Some(fork_id())), Some(FORK_URL)),
        |p| {
            p.title = "From fork".into();
            p.author = user("bob");
            p.head.sha.clone_from(&fix);
        },
    );
    world.add_pull(&base_id(), Some(3), side_of("old", "0", None), |p| {
        p.title = "Deleted fork".into();
        p.author = user("carol");
        p.head.sha.clone_from(&gone);
    });
    world.add_issue(&base_id(), Some(42), |i| {
        i.title = "Crash on start".into();
        i.labels = vec!["bug".into()];
    });
    world.state().ci.insert(
        feature.clone(),
        HostedCiStatus {
            sha: feature.clone(),
            state: HostedCiState::Success,
            checks: vec![],
            url: Some("https://ci.example/1".into()),
        },
    );

    let services = must(create_integration_services(&IntegrationServicesDeps {
        http: Arc::new(FakeHttpClient::new()),
        clock: Arc::new(RealClock::new()),
        store: Arc::new(InMemoryDocumentStore::new()),
        tokens: Arc::new(MemoryCredentialStore::default()),
        random: Arc::new(SequenceRandom::default()),
        oauth_clients: None,
        loopback: None,
        remotes: Arc::new(s.remote.remotes.clone()),
        fetch: Arc::clone(&s.remote.fetch) as _,
        branches: Arc::new(s.local.services.branch.clone()),
        worktrees: Arc::new(s.local.services.worktree.clone()),
        ref_fetcher: Some(remote_port_ref_fetcher(Arc::clone(&s.port))),
        providers: vec![fake_provider_factory(&world, FakeFactoryOptions::default())],
        breaker: None,
        oauth_timeout: None,
    }));
    World {
        s,
        services,
        shas: Shas { feature, fix, gone },
        fork_path: fork,
        _env: env,
    }
}

fn dispose(w: World) {
    w.services.dispose();
    block(w.s.dispose());
}

#[test]
#[ignore = "real-git"]
fn same_repository_fetches_origin_creates_the_head_branch_tracking_it_undo_restores() {
    let w = open();
    let before = w.head();
    let r = must(w.checkout(1, PullRequestCheckoutOptions::default()));
    assert_eq!(r.branch, "feature");
    assert_eq!(r.remote, "origin");
    assert!(!r.added_remote);
    assert_eq!(r.start_point, "origin/feature");
    assert_eq!(w.head(), w.shas.feature);
    assert_eq!(w.branch(), "feature");
    assert_eq!(w.upstream_of("feature"), "origin/feature");
    assert_eq!(r.journal_entry_ids.len(), 3);
    // Undo walks back the upstream setting, then the checkout.
    must(block(w.s.undo()));
    assert_eq!(w.upstream_of("feature"), "");
    must(block(w.s.undo()));
    assert_eq!(w.head(), before);
    assert_eq!(w.branch(), "main");
    dispose(w);
}

#[test]
#[ignore = "real-git"]
fn checking_out_the_same_pr_again_reuses_the_tracking_branch() {
    let w = open();
    must(w.checkout(1, PullRequestCheckoutOptions::default()));
    must(block(w.s.local.services.branch.checkout(
        &w.s.session,
        "main",
        &CheckoutRequest {
            policy: CheckoutPolicy::Refuse,
            ..CheckoutRequest::default()
        },
        &RunOptions::default(),
    )));
    let again = must(w.checkout(1, PullRequestCheckoutOptions::default()));
    assert!(again.reused_branch);
    assert_eq!(w.branch(), "feature");
    dispose(w);
}

#[test]
#[ignore = "real-git"]
fn fork_adds_the_fork_remote_with_its_hosted_url_fetches_and_tracks_bob_fix() {
    let w = open();
    let r = must(w.checkout(2, PullRequestCheckoutOptions::default()));
    assert_eq!(r.branch, "bob-fix");
    assert_eq!(r.remote, "bob");
    assert!(r.added_remote);
    assert!(r.tracking);
    assert_eq!(w.remotes(), ["bob", "origin"]);
    assert_eq!(w.git(&["config", "remote.bob.url"]), FORK_URL);
    assert_eq!(w.head(), w.shas.fix);
    assert_eq!(w.upstream_of("bob-fix"), "bob/fix");
    dispose(w);
}

#[test]
#[ignore = "real-git"]
fn deleted_fork_fetches_refs_pull_3_head_from_origin_into_origin_pr_3() {
    let w = open();
    let r = must(w.checkout(3, PullRequestCheckoutOptions::default()));
    assert_eq!(r.branch, "old");
    assert_eq!(r.start_point, "origin/pr/3");
    assert!(!r.added_remote);
    assert_eq!(
        w.git(&["rev-parse", "refs/remotes/origin/pr/3"]),
        w.shas.gone
    );
    assert_eq!(w.head(), w.shas.gone);
    dispose(w);
}

#[test]
#[ignore = "real-git"]
fn worktree_mode_a_new_linked_worktree_on_the_pr_branch_the_main_worktree_is_untouched() {
    let w = open();
    let before = w.head();
    let path = w.s.local.repo.path().parent().unwrap().join("wt-pr-2");
    let path_str = path.to_string_lossy().into_owned();
    let r = must(w.checkout(
        2,
        PullRequestCheckoutOptions {
            mode: Some(PullRequestCheckoutMode::Worktree),
            worktree_path: Some(path_str.clone()),
            ..PullRequestCheckoutOptions::default()
        },
    ));
    assert_eq!(r.worktree_path.as_deref(), Some(path_str.as_str()));
    assert!(path.join("fix.txt").exists());
    assert_eq!(w.s.git_in(&["rev-parse", "HEAD"], Some(&path)), w.shas.fix);
    assert_eq!(w.head(), before);
    assert!(
        w.git(&["worktree", "list", "--porcelain"])
            .contains("branch refs/heads/bob-fix")
    );
    dispose(w);
}

#[test]
#[ignore = "real-git"]
fn rollback_when_the_fork_cannot_be_fetched_the_added_remote_is_removed_again() {
    let w = open();
    let missing = format!("{}/missing", w.fork_path);
    w.git(&["config", &format!("url.{missing}.insteadOf"), FORK_URL]);
    w.git(&[
        "config",
        "--unset",
        &format!("url.{}.insteadOf", w.fork_path),
    ]);
    let r = w.checkout(2, PullRequestCheckoutOptions::default());
    assert!(r.is_err());
    assert_eq!(w.remotes(), ["origin"]);
    dispose(w);
}

#[test]
#[ignore = "real-git"]
fn rollback_local_changes_refuse_the_switch_and_the_fork_remote_goes_away() {
    let w = open();
    std::fs::write(w.s.local.repo.path().join("a.txt"), "local edit\n").unwrap();
    let r = w.checkout(2, PullRequestCheckoutOptions::default());
    assert!(
        [
            ErrorCode::UnstagedChanges,
            ErrorCode::WouldOverwrite,
            ErrorCode::PreconditionFailed
        ]
        .contains(&code_of(&r))
    );
    assert_eq!(w.remotes(), ["origin"]);
    assert_eq!(
        w.git(&["for-each-ref", "--format=%(refname)", "refs/remotes/bob/"]),
        ""
    );
    let autostash = must(w.checkout(
        2,
        PullRequestCheckoutOptions {
            policy: Some(CheckoutPolicy::Autostash),
            ..PullRequestCheckoutOptions::default()
        },
    ));
    assert_eq!(autostash.branch, "bob-fix");
    dispose(w);
}

#[test]
#[ignore = "real-git"]
fn runs_the_whole_flow_against_the_fake_provider_and_real_git() {
    let w = open();
    let o = CallOptions::default();
    let account = must(block(
        w.services
            .accounts
            .connect(&ConnectAccountRequest::new("fake", Secret::new(TOKEN)), &o),
    ));
    assert_eq!(account.login, "ann");
    let mine = must(block(w.services.pull_requests.list(
        &w.s.session,
        &PullRequestListQuery {
            filter: Some(PullRequestFilter::Mine),
            ..PullRequestListQuery::default()
        },
        &o,
    )));
    assert_eq!(mine.items.iter().map(|p| p.number).collect::<Vec<_>>(), [1]);
    let all = must(block(w.services.pull_requests.list(
        &w.s.session,
        &PullRequestListQuery::default(),
        &o,
    )));
    assert_eq!(
        all.items
            .iter()
            .map(|p| p.title.as_str())
            .collect::<Vec<_>>(),
        ["Same repo", "From fork", "Deleted fork"]
    );
    let first = all.items[0].clone();
    must(block(w.services.pull_requests.checkout(
        &w.s.session,
        first,
        &PullRequestCheckoutOptions::default(),
        &RunOptions::default(),
    )));
    assert_eq!(w.branch(), "feature");

    block(w.services.refresh_decorations(&w.s.session, &o));
    let provider = w.services.decorations_for(&w.s.session.id);
    let refs = must(block(w.s.session.engine.refs.list(
        &w.s.session.info,
        &RefListOptions::default(),
        &o,
    )));
    let decorator = RefDecorator::new(vec![provider as Arc<dyn DecorationProvider>]);
    let feature = refs
        .iter()
        .find(|r| r.name.as_str() == "refs/heads/feature")
        .unwrap();
    let labels = decorator.decorate(
        &refs,
        &HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(feature.name.clone()),
            oid: Some(feature.oid.clone()),
        },
        &RefVisibility::all(),
    );
    let feature_label = labels
        .values()
        .flatten()
        .find(|l| l.name == "feature")
        .unwrap();
    let kinds: Vec<&str> = feature_label
        .decorations
        .iter()
        .map(|d| d.kind.as_str())
        .collect();
    assert_eq!(kinds, ["pr", "ci"]);
    assert_eq!(feature_label.decorations[0].text.as_deref(), Some("#1"));
    dispose(w);
}

#[test]
#[ignore = "real-git"]
fn branch_from_issue_creates_the_branch_through_the_journal_and_records_the_link() {
    let w = open();
    let o = CallOptions::default();
    must(block(w.services.accounts.connect(
        &ConnectAccountRequest::new("fake", Secret::new(TOKEN)),
        &o,
    )));
    let issue = must(block(w.services.issues.get(&w.s.session, 42, &o)));
    let r = must(block(w.services.branch_from_issue.create(
        &w.s.session,
        &BranchFromIssueRequest {
            checkout: Some(CheckoutPolicy::Refuse),
            ..BranchFromIssueRequest::new(issue.clone(), base_id(), "fake")
        },
        &RunOptions::default(),
    )));
    assert_eq!(r.branch, "fix/42-crash-on-start");
    assert_eq!(w.branch(), "fix/42-crash-on-start");
    assert_eq!(
        must(block(
            w.services.trackers.links(w.s.session.id.as_str(), &o)
        ))["fix/42-crash-on-start"]
            .number,
        42
    );
    must(block(w.s.undo()));
    assert_eq!(w.branch(), "main");
    let mut plain = BranchFromIssueRequest::new(issue, base_id(), "fake");
    plain.naming.template = Some("{key}-{title}".into());
    plain.start_point = Some("main".into());
    let plain = must(block(w.services.branch_from_issue.create(
        &w.s.session,
        &plain,
        &RunOptions::default(),
    )));
    assert_eq!(plain.branch, "42-crash-on-start");
    assert_eq!(
        w.git(&["rev-parse", "refs/heads/42-crash-on-start"]),
        w.head()
    );
    dispose(w);
}
