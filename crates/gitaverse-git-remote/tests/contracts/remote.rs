//! Contract of `RemotePort` (ADR-0003 layer C; port of `remote.contract.ts`), written against
//! local bare remotes only. Cases see the port, the repository info and the fixture repository
//! (ground truth through real git); nothing here knows the implementation.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_domain::Oid;
use gitaverse_git_fixtures::{FixtureEnv, Repo};
use gitaverse_kernel::{DetailValue, ErrorCode};
use gitaverse_ports::{
    CloneKind, CloneOptions, FetchOptions, FetchRemotes, ForceWithLease, Lease, LeaseExpect,
    LsRemoteOptions, NetworkOptions, PushOptions, PushRefStatus, RefChange, RefChangeKind, Remote,
    RemoteAddOptions, RemotePort, RemoteSetUrlOptions,
};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S, ContractSubject};

use crate::support::{expect_err, git_ok, git_text, o, origin_of, parent_of, sibling, unwrap};

/// The scenario's ground truth: the fixture repository and the environment it lives in.
pub struct RemoteFixture {
    pub repo: Repo,
    pub env: FixtureEnv,
}

impl std::fmt::Debug for RemoteFixture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteFixture")
            .field("repo", &self.repo)
            .field("env", &self.env.root())
            .finish()
    }
}

/// What a binding's factory returns (TS `RemoteSubject`).
pub type Subject = ContractSubject<Arc<dyn RemotePort>, RemoteFixture>;
type Make = ContractMake<Subject>;

fn net() -> NetworkOptions {
    NetworkOptions::default()
}

/// A second clone of `origin` that can push "someone else's" work.
fn other_clone(repo: &Repo) -> PathBuf {
    let dir = sibling(repo, "-other");
    git_ok(
        repo,
        &["clone", "-q", &origin_of(repo), &dir.to_string_lossy()],
        Some(&parent_of(repo)),
    );
    dir
}

fn origin_fetch() -> FetchOptions {
    FetchOptions {
        remotes: FetchRemotes::Names(vec!["origin".to_owned()]),
        ..FetchOptions::default()
    }
}

fn push_opts(refspecs: &[&str]) -> PushOptions {
    PushOptions {
        remote: "origin".to_owned(),
        refspecs: refspecs.iter().map(|s| (*s).to_owned()).collect(),
        ..PushOptions::default()
    }
}

fn oid(s: &str) -> Oid {
    Oid::parse(s).expect("an object id")
}

pub async fn lists_adds_renames_re_points_and_removes_remotes(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let (port, info, repo) = (&s.port, &s.info, &s.repo.repo);
    let origin = origin_of(repo);
    assert_eq!(
        unwrap(port.list(info, &o()).await),
        [Remote {
            name: "origin".to_owned(),
            fetch_url: Some(origin.clone()),
            push_urls: Vec::new(),
            fetch_refspecs: vec!["+refs/heads/*:refs/remotes/origin/*".to_owned()],
            credentials_in_url: false,
        }]
    );
    let added = unwrap(
        port.add(
            info,
            &RemoteAddOptions {
                name: "up.stream".to_owned(),
                url: origin.clone(),
                no_tags: true,
            },
            &o(),
        )
        .await,
    );
    assert_eq!(added.name, "up.stream");
    assert_eq!(added.fetch_url.as_deref(), Some(origin.as_str()));
    assert_eq!(
        git_text(repo, &["config", "remote.up.stream.tagOpt"], None),
        "--no-tags"
    );
    expect_err(
        port.add(
            info,
            &RemoteAddOptions {
                name: "origin".to_owned(),
                url: origin.clone(),
                no_tags: false,
            },
            &o(),
        )
        .await,
        ErrorCode::PreconditionFailed,
    );
    let renamed = unwrap(port.rename(info, "up.stream", "fork", &o()).await);
    assert_eq!(
        renamed.fetch_refspecs,
        ["+refs/heads/*:refs/remotes/fork/*"]
    );
    let push_to = unwrap(
        port.set_url(
            info,
            "fork",
            "/srv/push-here.git",
            &RemoteSetUrlOptions { push: true },
            &o(),
        )
        .await,
    );
    assert_eq!(push_to.push_urls, ["/srv/push-here.git"]);
    assert_eq!(
        unwrap(
            port.set_url(
                info,
                "fork",
                "https://example.com/fork.git",
                &RemoteSetUrlOptions::default(),
                &o(),
            )
            .await
        )
        .fetch_url
        .as_deref(),
        Some("https://example.com/fork.git")
    );
    unwrap(port.remove(info, "fork", &o()).await);
    assert_eq!(
        unwrap(port.list(info, &o()).await)
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["origin"]
    );
    expect_err(port.remove(info, "fork", &o()).await, ErrorCode::NotFound);
    expect_err(
        port.rename(info, "nope", "x", &o()).await,
        ErrorCode::NotFound,
    );
}

pub async fn ls_remote_reports_refs_head_symref_and_peeled_tags(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let (port, info, repo) = (&s.port, &s.info, &s.repo.repo);
    git_ok(repo, &["tag", "-a", "-m", "release", "v1", "HEAD~1"], None);
    git_ok(repo, &["push", "-q", "origin", "v1"], None);
    let r = unwrap(
        port.ls_remote(
            Some(info),
            "origin",
            &LsRemoteOptions::default(),
            &net(),
            &o(),
        )
        .await,
    );
    assert_eq!(r.head.as_deref(), Some("refs/heads/main"));
    let main = r.refs.iter().find(|x| x.name == "refs/heads/main");
    assert_eq!(main.map(|m| m.oid.as_str()), Some(repo.oid("b")));
    let tag = r.refs.iter().find(|x| x.name == "refs/tags/v1");
    assert_eq!(
        tag.and_then(|t| t.peeled.as_ref()).map(Oid::as_str),
        Some(repo.oid("b"))
    );
    let by_url = unwrap(
        port.ls_remote(
            None,
            &origin_of(repo),
            &LsRemoteOptions {
                heads: true,
                ..LsRemoteOptions::default()
            },
            &net(),
            &o(),
        )
        .await,
    );
    assert_eq!(
        by_url
            .refs
            .iter()
            .map(|x| x.name.as_str())
            .collect::<Vec<_>>(),
        ["refs/heads/main"]
    );
    expect_err(
        port.ls_remote(
            Some(info),
            "nope",
            &LsRemoteOptions::default(),
            &net(),
            &o(),
        )
        .await,
        ErrorCode::NotFound,
    );
}

pub async fn fetch_updates_remote_tracking_refs_prunes_and_fetches_tags(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let (port, info, repo) = (&s.port, &s.info, &s.repo.repo);
    let other = other_clone(repo);
    git_ok(
        repo,
        &["commit", "-q", "--allow-empty", "-m", "theirs"],
        Some(&other),
    );
    git_ok(
        repo,
        &["push", "-q", "origin", "main:refs/heads/new", "main"],
        Some(&other),
    );
    git_ok(repo, &["tag", "lightweight"], Some(&other));
    git_ok(repo, &["push", "-q", "origin", "lightweight"], Some(&other));
    let first = unwrap(
        port.fetch(
            info,
            &FetchOptions {
                tags: Some(true),
                ..origin_fetch()
            },
            &net(),
            &o(),
        )
        .result
        .await,
    );
    let theirs = oid(&git_text(repo, &["rev-parse", "HEAD"], Some(&other)));
    let change = |r: &str, kind, from: Option<Oid>, to: Option<Oid>| RefChange {
        ref_name: r.to_owned(),
        kind,
        from,
        to,
    };
    assert_eq!(
        first.updates,
        [
            change(
                "refs/remotes/origin/main",
                RefChangeKind::Updated,
                Some(oid(repo.oid("b"))),
                Some(theirs.clone())
            ),
            change(
                "refs/remotes/origin/new",
                RefChangeKind::Created,
                None,
                Some(theirs.clone())
            ),
            change(
                "refs/tags/lightweight",
                RefChangeKind::Created,
                None,
                Some(theirs.clone())
            ),
        ]
    );
    git_ok(
        repo,
        &["push", "-q", "origin", ":refs/heads/new"],
        Some(&other),
    );
    let second = unwrap(
        port.fetch(
            info,
            &FetchOptions {
                prune: true,
                ..origin_fetch()
            },
            &net(),
            &o(),
        )
        .result
        .await,
    );
    assert_eq!(
        second.updates,
        [change(
            "refs/remotes/origin/new",
            RefChangeKind::Deleted,
            Some(theirs),
            None
        )]
    );
}

pub async fn push_creates_fast_forwards_and_deletes_remote_branches_and_tags(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let (port, info, repo) = (&s.port, &s.info, &s.repo.repo);
    let created = unwrap(
        port.push(
            info,
            &PushOptions {
                set_upstream: true,
                ..push_opts(&["feature", "main"])
            },
            &net(),
            &o(),
        )
        .result
        .await,
    );
    let mut statuses: Vec<(String, PushRefStatus)> = created
        .updates
        .iter()
        .map(|u| (u.dst.clone(), u.status))
        .collect();
    statuses.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        statuses,
        [
            ("refs/heads/feature".to_owned(), PushRefStatus::Created),
            ("refs/heads/main".to_owned(), PushRefStatus::FastForward),
        ]
    );
    assert_eq!(
        git_text(repo, &["config", "branch.feature.remote"], None),
        "origin"
    );
    git_ok(repo, &["tag", "v2"], None);
    let tags = unwrap(
        port.push(
            info,
            &PushOptions {
                tags: true,
                ..push_opts(&[])
            },
            &net(),
            &o(),
        )
        .result
        .await,
    );
    assert_eq!(
        tags.updates
            .iter()
            .find(|u| u.dst == "refs/tags/v2")
            .map(|u| u.status),
        Some(PushRefStatus::Created)
    );
    let deleted = unwrap(
        port.push(
            info,
            &PushOptions {
                delete: true,
                ..push_opts(&["feature", "refs/tags/v2"])
            },
            &net(),
            &o(),
        )
        .result
        .await,
    );
    assert_eq!(
        deleted.updates.iter().map(|u| u.status).collect::<Vec<_>>(),
        [PushRefStatus::Deleted, PushRefStatus::Deleted]
    );
    assert_eq!(
        git_text(repo, &["ls-remote", "origin", "feature", "v2"], None),
        ""
    );
}

pub async fn push_non_fast_forward_then_a_stale_lease_is_stale_info_and_a_fresh_lease_wins(
    make: &Make,
) {
    let s = make.make(S::TrackedBranch).await;
    let (port, info, repo) = (&s.port, &s.info, &s.repo.repo);
    let other = other_clone(repo);
    git_ok(
        repo,
        &["commit", "-q", "--allow-empty", "-m", "theirs"],
        Some(&other),
    );
    git_ok(repo, &["push", "-q", "origin", "main"], Some(&other));
    let non_ff = expect_err(
        port.push(info, &push_opts(&["main"]), &net(), &o())
            .result
            .await,
        ErrorCode::NonFastForward,
    );
    assert_eq!(
        non_ff.details().get("rejected"),
        Some(&DetailValue::List(vec![DetailValue::from(
            "refs/heads/main"
        )]))
    );
    // Our tracking ref is stale (we never fetched theirs): the lease must refuse.
    expect_err(
        port.push(
            info,
            &PushOptions {
                force_with_lease: ForceWithLease::TrackingRefs,
                ..push_opts(&["main"])
            },
            &net(),
            &o(),
        )
        .result
        .await,
        ErrorCode::StaleInfo,
    );
    let theirs = oid(&git_text(repo, &["rev-parse", "HEAD"], Some(&other)));
    let forced = unwrap(
        port.push(
            info,
            &PushOptions {
                force_with_lease: ForceWithLease::Leases(vec![Lease {
                    ref_name: "refs/heads/main".to_owned(),
                    expect: LeaseExpect::Oid(theirs),
                }]),
                ..push_opts(&["main"])
            },
            &net(),
            &o(),
        )
        .result
        .await,
    );
    assert_eq!(
        forced.updates.first().map(|u| u.status),
        Some(PushRefStatus::Forced)
    );
    assert!(
        git_text(repo, &["ls-remote", "origin", "refs/heads/main"], None).contains(repo.oid("c"))
    );
}

pub async fn clone_copies_a_repository_and_reports_its_kinds(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let (port, repo) = (&s.port, &s.repo.repo);
    let dest = sibling(repo, "-cloned");
    let r = unwrap(
        port.clone_repository(
            &origin_of(repo),
            &dest,
            &CloneOptions::default(),
            &net(),
            &o(),
        )
        .result
        .await,
    );
    assert_eq!(Path::new(r.path.as_str()), dest);
    assert_eq!(r.kinds, [CloneKind::Full]);
    assert_eq!(
        git_text(repo, &["rev-parse", "HEAD"], Some(&dest)),
        repo.oid("b")
    );
    expect_err(
        port.clone_repository(
            &origin_of(repo),
            &dest,
            &CloneOptions::default(),
            &net(),
            &o(),
        )
        .result
        .await,
        ErrorCode::PreconditionFailed,
    );
}

/// Binds the suite: one `#[test]` per case.
macro_rules! remote_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::remote, $make;
            lists_adds_renames_re_points_and_removes_remotes,
            ls_remote_reports_refs_head_symref_and_peeled_tags,
            fetch_updates_remote_tracking_refs_prunes_and_fetches_tags,
            push_creates_fast_forwards_and_deletes_remote_branches_and_tags,
            push_non_fast_forward_then_a_stale_lease_is_stale_info_and_a_fresh_lease_wins,
            clone_copies_a_repository_and_reports_its_kinds,
        );
    };
}
