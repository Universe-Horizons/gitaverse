//! Conflict prevention on real repositories (F-098): `merge-tree` checks of HEAD against target
//! branches (local and remote-tracking, patterns, the upstream by default), nothing written but
//! objects, and the re-check after a fetch through a local bare remote (port of
//! `prevention.int.test.ts`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::assert_is_empty,
    reason = "real-git tests: files and git are touched directly, failures panic, plain \
              emptiness assertions as in the TS suites"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_app_rewrite::{
    PreventionOptions, PreventionReport, PreventionStatus, PreventionWatchOptions,
};
use gitaverse_app_session::RefreshCause;
use gitaverse_domain::ChangeArea;
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, IsolatedGitEnv, RemoteOptions, RepoFixture,
    RepoFixtureBuilder,
};
use gitaverse_kernel::CancellationToken;
use support::{RewriteStack, expect_ok, open_rewrite_stack, poll_until, run};

fn open(
    env: &IsolatedGitEnv,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> RewriteStack {
    open_rewrite_stack(build(RepoFixture::in_env(env)))
}

fn files(pairs: &[(&str, &str)]) -> CommitOptions {
    CommitOptions::with_files(pairs.iter().map(|(p, c)| (*p, *c)))
}

/// A branch at `base`, checked out.
fn from_base() -> BranchOptions {
    BranchOptions {
        at: Some("base".to_owned()),
        checkout: true,
    }
}

/// work (HEAD) changes a.txt; clash changes it too; clean changes b.txt; ahead is ahead of work.
fn targets(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", files(&[("a.txt", "a\n"), ("b.txt", "b\n")]))
        .branch("clash", BranchOptions::checkout())
        .commit("c", files(&[("a.txt", "clash\n")]))
        .branch("clean", from_base())
        .commit("k", files(&[("b.txt", "clean\n")]))
        .branch("work", from_base())
        .commit("w", files(&[("a.txt", "work\n")]))
        .branch("ahead", BranchOptions::checkout())
        .commit("h", files(&[("h.txt", "h\n")]))
        .checkout("work", CheckoutOptions::default())
}

fn opts(list: Option<&[&str]>) -> PreventionOptions {
    PreventionOptions {
        targets: list.map(|l| l.iter().map(|t| (*t).to_owned()).collect()),
        ..PreventionOptions::default()
    }
}

#[test]
#[ignore = "real-git"]
fn classifies_every_target_and_writes_nothing_but_objects() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, targets);
    let before = s.state();
    let r = expect_ok(run(s.rw.conflict_prevention.check(
        s.session(),
        &opts(Some(&["clash", "clean", "ahead", "main", "work"])),
    )));
    assert_eq!(r.source.as_str(), s.label("w"));
    assert!(r.conflicted);
    let by_name: BTreeMap<&str, _> = r.targets.iter().map(|t| (t.name.as_str(), t)).collect();
    assert_eq!(by_name["clash"].status, PreventionStatus::Conflicts);
    assert_eq!(by_name["clash"].conflicts, ["a.txt"]);
    assert_eq!(by_name["clean"].status, PreventionStatus::Clean);
    assert_eq!(by_name["ahead"].status, PreventionStatus::FastForward);
    assert_eq!(by_name["main"].status, PreventionStatus::UpToDate);
    assert!(!by_name.contains_key("work"));
    assert_eq!(s.state(), before);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn checks_the_upstream_by_default_also_after_a_fetch_from_a_local_bare_remote() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        targets(b).remote("origin", RemoteOptions::default())
    });
    s.git(&["push", "-q", "origin", "clean:shared"]);
    s.git(&["fetch", "-q", "origin"]);
    s.git(&["branch", "-q", "--set-upstream-to=origin/shared", "work"]);
    let r = expect_ok(run(s
        .rw
        .conflict_prevention
        .check(s.session(), &opts(None))));
    assert_eq!(
        r.targets
            .iter()
            .map(|t| (t.name.as_str(), t.status))
            .collect::<Vec<_>>(),
        [("origin/shared", PreventionStatus::Clean)]
    );

    let reports: Arc<Mutex<Vec<PreventionReport>>> = Arc::default();
    let sink = Arc::clone(&reports);
    let watch = s.rw.conflict_prevention.attach(
        s.session(),
        PreventionWatchOptions {
            targets: None,
            debounce: Some(Duration::ZERO),
            on_report: Arc::new(move |rep| sink.lock().unwrap().push(rep.clone())),
            on_error: None,
        },
    );
    let timeout = Duration::from_secs(5);
    run(futures_lite::future::or(
        async {
            watch.run(CancellationToken::new()).await;
            panic!("the watch ended before it was released");
        },
        async {
            poll_until(timeout, || !reports.lock().unwrap().is_empty()).await;
            // Someone pushes a clashing change to the upstream; our fetch brings it in.
            s.git(&["push", "-q", "-f", "origin", "clash:shared"]);
            s.git(&["fetch", "-q", "origin"]);
            s.session()
                .refresh
                .force_refresh(&[ChangeArea::Refs], RefreshCause::Manual)
                .await;
            poll_until(timeout, || {
                reports.lock().unwrap().last().is_some_and(|r| r.conflicted)
            })
            .await;
        },
    ));
    watch.release();
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn reports_nothing_for_no_matching_targets() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, targets);
    let r = expect_ok(run(s
        .rw
        .conflict_prevention
        .check(s.session(), &opts(Some(&["nope/*"])))));
    assert!(r.targets.is_empty());
    assert!(!r.conflicted);
    let none = expect_ok(run(s
        .rw
        .conflict_prevention
        .check(s.session(), &opts(None))));
    assert!(none.targets.is_empty());
    s.dispose();
}
