//! Port of `remote/fetch.test.ts`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_lite::StreamExt;
use gitaverse_kernel::{AppError, CallOptions, DetailValue, ErrorCode};
use gitaverse_ports::{
    FetchOptions, FetchRemotes, FetchResult, FileSystemPort, KillMode, NetworkOperation,
    NetworkOptions, Platform, ProgressEvent, ProgressPhase, ProgressSource, ProxySettings,
    RefChange, RefChangeKind, StallTimeout,
};

use crate::PoolDisposalPolicy;
use crate::fetch::{diff_snapshots, parse_ref_snapshot};
use crate::fixtures::{
    ControllableStack, FakeSession, FakeStack, StackOptions, controllable_stack,
    controllable_stack_with, drain, expect_err, fake_stack, fake_stack_with, flush, o, oid_a,
    oid_b, oid_c, reason, run, tail, unwrap,
};

fn snap(pairs: &[(&str, &gitaverse_domain::Oid)]) -> String {
    pairs.iter().map(|(r, o)| format!("{o} {r}\n")).collect()
}

fn names(list: &[&str]) -> FetchOptions {
    FetchOptions {
        remotes: FetchRemotes::Names(list.iter().map(|s| (*s).to_owned()).collect()),
        ..FetchOptions::default()
    }
}

fn origin() -> FetchOptions {
    names(&["origin"])
}

fn fetch_result(
    s: &FakeStack,
    opts: &FetchOptions,
    network: &NetworkOptions,
) -> gitaverse_kernel::Result<FetchResult> {
    run(s.remote.fetch(&s.repo, opts, network, &o()).result)
}

fn fetch_args(s: &FakeStack) -> Vec<String> {
    s.argvs()
        .into_iter()
        .find(|a| a.iter().any(|x| x == "fetch"))
        .expect("a fetch spawned")
}

fn run_fetch_with(
    opts: &FetchOptions,
    network: &NetworkOptions,
    platform: Platform,
) -> (FakeStack, Vec<String>) {
    let s = fake_stack_with(StackOptions::platform(platform));
    s.spawner.on(["for-each-ref"]).stdout("").times(2);
    s.spawner.on(["fetch"]).exit(0);
    unwrap(fetch_result(&s, opts, network));
    let args = fetch_args(&s);
    (s, args)
}

fn run_fetch(opts: &FetchOptions) -> Vec<String> {
    run_fetch_with(opts, &NetworkOptions::default(), Platform::Linux).1
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

// parseRefSnapshot / diffSnapshots

#[test]
fn parses_refs_skipping_internal_refs_and_junk_lines() {
    let text = format!(
        "{}garbage\nnot-an-oid refs/x\n{} \n",
        snap(&[
            ("refs/heads/main", &oid_a()),
            ("refs/gitaverse/undo", &oid_b()),
            ("refs/tags/ünï", &oid_c()),
        ]),
        oid_a()
    );
    let m = parse_ref_snapshot(text.as_bytes());
    assert_eq!(
        m.into_iter().collect::<Vec<_>>(),
        [
            ("refs/heads/main".to_owned(), oid_a()),
            ("refs/tags/ünï".to_owned(), oid_c())
        ]
    );
}

#[test]
fn reports_created_updated_and_deleted_refs_sorted_by_name() {
    let before = [
        ("refs/remotes/origin/main".to_owned(), oid_a()),
        ("refs/remotes/origin/gone".to_owned(), oid_b()),
        ("refs/tags/same".to_owned(), oid_c()),
    ]
    .into_iter()
    .collect();
    let after = [
        ("refs/remotes/origin/main".to_owned(), oid_b()),
        ("refs/remotes/origin/new".to_owned(), oid_c()),
        ("refs/tags/same".to_owned(), oid_c()),
    ]
    .into_iter()
    .collect();
    let change = |r: &str, kind, from: Option<_>, to: Option<_>| RefChange {
        ref_name: r.to_owned(),
        kind,
        from,
        to,
    };
    assert_eq!(
        diff_snapshots(&before, &after),
        [
            change(
                "refs/remotes/origin/gone",
                RefChangeKind::Deleted,
                Some(oid_b()),
                None
            ),
            change(
                "refs/remotes/origin/main",
                RefChangeKind::Updated,
                Some(oid_a()),
                Some(oid_b())
            ),
            change(
                "refs/remotes/origin/new",
                RefChangeKind::Created,
                None,
                Some(oid_c())
            ),
        ]
    );
}

// fetch argv

#[test]
fn one_remote_progress_end_of_options_kill_class_no_default_timeout() {
    assert_eq!(
        run_fetch(&origin()),
        strings(&[
            "--literal-pathspecs",
            "-c",
            "remote.origin.followRemoteHEAD=never",
            "fetch",
            "--progress",
            "--end-of-options",
            "origin"
        ])
    );
}

#[test]
fn prune_prune_tags_tags_depth() {
    assert_eq!(
        run_fetch(&FetchOptions {
            prune: true,
            tags: Some(true),
            depth: Some(3),
            ..origin()
        }),
        strings(&[
            "--literal-pathspecs",
            "-c",
            "remote.origin.followRemoteHEAD=never",
            "fetch",
            "--prune",
            "--tags",
            "--depth=3",
            "--progress",
            "--end-of-options",
            "origin"
        ])
    );
    assert_eq!(
        run_fetch(&FetchOptions {
            prune_tags: true,
            tags: Some(false),
            ..origin()
        }),
        strings(&[
            "--literal-pathspecs",
            "-c",
            "remote.origin.followRemoteHEAD=never",
            "fetch",
            "--prune",
            "--prune-tags",
            "--no-tags",
            "--progress",
            "--end-of-options",
            "origin"
        ])
    );
    assert!(
        run_fetch(&FetchOptions {
            unshallow: true,
            ..origin()
        })
        .contains(&"--unshallow".to_owned())
    );
}

#[test]
fn several_remotes_use_multiple_all_remotes_use_all() {
    assert_eq!(
        run_fetch(&names(&["origin", "up"])),
        strings(&[
            "--literal-pathspecs",
            "-c",
            "remote.origin.followRemoteHEAD=never",
            "-c",
            "remote.up.followRemoteHEAD=never",
            "fetch",
            "--multiple",
            "--progress",
            "--end-of-options",
            "origin",
            "up"
        ])
    );
    assert_eq!(
        run_fetch(&FetchOptions {
            remotes: FetchRemotes::All,
            prune: true,
            ..FetchOptions::default()
        }),
        strings(&[
            "--literal-pathspecs",
            "fetch",
            "--prune",
            "--all",
            "--progress"
        ])
    );
}

#[test]
fn all_remotes_pin_follow_remote_head_for_every_configured_remote() {
    // The remotes come from the configuration; an unreadable configuration (above: the fake
    // spawner has no answer for it) only drops the pins.
    let s = fake_stack();
    s.spawner
        .on(["config"])
        .stdout("remote.origin.url\n/srv/a.git\0remote.up.url\n/srv/b.git\0");
    s.spawner.on(["for-each-ref"]).stdout("").times(2);
    s.spawner.on(["fetch"]).exit(0);
    unwrap(fetch_result(
        &s,
        &FetchOptions {
            remotes: FetchRemotes::All,
            ..FetchOptions::default()
        },
        &NetworkOptions::default(),
    ));
    assert_eq!(
        fetch_args(&s),
        strings(&[
            "--literal-pathspecs",
            "-c",
            "remote.origin.followRemoteHEAD=never",
            "-c",
            "remote.up.followRemoteHEAD=never",
            "fetch",
            "--all",
            "--progress"
        ])
    );
}

#[test]
fn refspecs_follow_the_single_remote() {
    let args = run_fetch(&FetchOptions {
        refspecs: strings(&[
            "+refs/heads/*:refs/remotes/origin/*",
            "refs/tags/v1:refs/tags/v1",
        ]),
        ..origin()
    });
    assert_eq!(
        args[args.len() - 3..],
        strings(&[
            "origin",
            "+refs/heads/*:refs/remotes/origin/*",
            "refs/tags/v1:refs/tags/v1"
        ])
    );
}

#[test]
fn refuses_invalid_combinations_without_spawning() {
    let s = fake_stack();
    let bad = [
        names(&[]),
        names(&["-x"]),
        names(&["a", "a"]),
        FetchOptions {
            refspecs: strings(&["main"]),
            ..names(&["a", "b"])
        },
        FetchOptions {
            remotes: FetchRemotes::All,
            refspecs: strings(&["main"]),
            ..FetchOptions::default()
        },
        FetchOptions {
            refspecs: strings(&["-x"]),
            ..names(&["a"])
        },
        FetchOptions {
            depth: Some(0),
            ..names(&["a"])
        },
        FetchOptions {
            depth: Some(2),
            unshallow: true,
            ..names(&["a"])
        },
    ];
    for opts in &bad {
        expect_err(
            fetch_result(&s, opts, &NetworkOptions::default()),
            ErrorCode::InvalidArgument,
        );
    }
    assert_eq!(s.calls_len(), 0);
}

// fetch behaviour

#[test]
fn reports_ref_changes_from_before_after_snapshots_and_streams_progress() {
    let s = fake_stack();
    s.spawner
        .on(["for-each-ref"])
        .stdout(snap(&[("refs/remotes/origin/main", &oid_a())]));
    s.spawner
        .on(["fetch"])
        .stderr(
            "remote: Counting objects:  50% (1/2)        \rremote: Counting objects: 100% (2/2), done.        \nFrom /srv/r\n   aaaa..bbbb  main -> origin/main\n",
        )
        .exit(0);
    s.spawner.on(["for-each-ref"]).stdout(snap(&[
        ("refs/remotes/origin/main", &oid_b()),
        ("refs/tags/v1", &oid_c()),
    ]));
    let (events, result) =
        drain(
            s.remote
                .fetch(&s.repo, &origin(), &NetworkOptions::default(), &o()),
        );
    assert_eq!(
        unwrap(result).updates,
        [
            RefChange {
                ref_name: "refs/remotes/origin/main".to_owned(),
                kind: RefChangeKind::Updated,
                from: Some(oid_a()),
                to: Some(oid_b()),
            },
            RefChange {
                ref_name: "refs/tags/v1".to_owned(),
                kind: RefChangeKind::Created,
                from: None,
                to: Some(oid_c()),
            },
        ]
    );
    let kinds: Vec<bool> = events
        .iter()
        .map(|e| matches!(e, ProgressEvent::Progress(_)))
        .collect();
    assert_eq!(kinds, [true, true, false, false]);
    match &events[1] {
        ProgressEvent::Progress(u) => {
            assert_eq!(u.source, ProgressSource::Remote);
            assert_eq!(u.phase, ProgressPhase::Counting);
            assert!(u.done);
        }
        ProgressEvent::Message(m) => panic!("{m:?}"),
    }
    assert_eq!(s.env_of(1).get("GIT_OPTIONAL_LOCKS"), None);
    assert_eq!(
        s.env_of(0).get("GIT_OPTIONAL_LOCKS").map(String::as_str),
        Some("0")
    );
}

#[test]
fn a_failing_after_snapshot_still_succeeds_with_no_updates_logged() {
    let s = fake_stack();
    let _g = s.logger.install();
    s.spawner.on(["for-each-ref"]).stdout("");
    s.spawner.on(["fetch"]).exit(0);
    s.spawner
        .on(["for-each-ref"])
        .stderr("fatal: boom\n")
        .exit(128);
    assert_eq!(
        unwrap(fetch_result(&s, &origin(), &NetworkOptions::default())),
        FetchResult {
            updates: Vec::new()
        }
    );
    assert!(!s.logger.find("remote.fetch.snapshotFailed").is_empty());
}

#[test]
fn a_failing_before_snapshot_fails_the_fetch_without_running_it() {
    let s = fake_stack();
    s.spawner
        .on(["for-each-ref"])
        .stderr("fatal: not a git repository\n")
        .exit(128);
    expect_err(
        fetch_result(&s, &origin(), &NetworkOptions::default()),
        ErrorCode::NotARepository,
    );
    assert_eq!(s.calls_len(), 1);
}

#[test]
fn classifies_network_and_auth_failures() {
    let s = fake_stack();
    s.spawner.on(["for-each-ref"]).stdout("").times(2);
    s.spawner
        .on(["fetch"])
        .stderr("fatal: Authentication failed for 'https://example.com/r.git/'\n")
        .exit(128);
    s.spawner
        .on(["fetch"])
        .stderr(
            "fatal: unable to access 'https://example.com/r.git/': Could not resolve host: example.com\n",
        )
        .exit(128);
    expect_err(
        fetch_result(&s, &origin(), &NetworkOptions::default()),
        ErrorCode::AuthFailed,
    );
    let e = expect_err(
        fetch_result(&s, &origin(), &NetworkOptions::default()),
        ErrorCode::Io,
    );
    assert!(e.is_retryable());
}

fn askpass_env() -> [(&'static str, &'static str); 5] {
    [
        ("GIT_ASKPASS", "/tmp/a/askpass.sh"),
        ("SSH_ASKPASS", "/tmp/a/askpass.sh"),
        ("SSH_ASKPASS_REQUIRE", "force"),
        ("GITAVERSE_ASKPASS_SOCKET", "/tmp/a/s"),
        ("GITAVERSE_ASKPASS_TOKEN", "ab12"),
    ]
}

#[test]
fn injects_the_askpass_and_proxy_environment_askpass_replaces_the_inherited_one() {
    let env = askpass_env();
    let network = NetworkOptions {
        askpass: Some(FakeSession::new(&env, 0)),
        proxy: Some(ProxySettings {
            url: Some("http://proxy:3128".to_owned()),
            ca_info: Some(PathBuf::from("/ca.pem")),
            ..ProxySettings::default()
        }),
        ..NetworkOptions::default()
    };
    let (s, _) = run_fetch_with(&origin(), &network, Platform::Linux);
    let fetch_env = s.env_of(1);
    for (k, v) in env {
        assert_eq!(fetch_env.get(k).map(String::as_str), Some(v), "{k}");
    }
    assert_eq!(
        fetch_env.get("https_proxy").map(String::as_str),
        Some("http://proxy:3128")
    );
    assert_eq!(
        fetch_env.get("GIT_SSL_CAINFO").map(String::as_str),
        Some("/ca.pem")
    );
    assert_eq!(
        fetch_env.get("GIT_TERMINAL_PROMPT").map(String::as_str),
        Some("0")
    );
    assert_eq!(
        s.env_of(0).get("GIT_ASKPASS").map(String::as_str),
        Some("/usr/bin/user-askpass")
    );
}

#[test]
fn refuses_a_foreign_askpass_variable_or_a_bad_proxy_before_running_anything() {
    let s = fake_stack();
    s.spawner.on(["for-each-ref"]).stdout("").persist();
    let foreign = NetworkOptions {
        askpass: Some(FakeSession::new(&[("GIT_SSH_COMMAND", "x")], 0)),
        ..NetworkOptions::default()
    };
    expect_err(
        fetch_result(&s, &names(&["o"]), &foreign),
        ErrorCode::InvalidArgument,
    );
    let proxy = NetworkOptions {
        proxy: Some(ProxySettings {
            url: Some("http://u:p@proxy:1".to_owned()),
            ..ProxySettings::default()
        }),
        ..NetworkOptions::default()
    };
    expect_err(
        fetch_result(&s, &names(&["o"]), &proxy),
        ErrorCode::InvalidArgument,
    );
    assert!(!s.argvs().iter().any(|a| a.iter().any(|x| x == "fetch")));
}

#[test]
fn closes_cat_file_pools_before_a_fetch_on_windows_only_default_policy() {
    let (linux, _) = run_fetch_with(&origin(), &NetworkOptions::default(), Platform::Linux);
    assert!(linux.pools.disposed().is_empty());
    let (win, _) = run_fetch_with(&origin(), &NetworkOptions::default(), Platform::Win32);
    assert_eq!(win.pools.disposed(), ["repo-1"]);
}

#[test]
fn honours_the_always_never_pool_policies() {
    for (policy, expected) in [
        (PoolDisposalPolicy::Always, vec!["repo-1".to_owned()]),
        (PoolDisposalPolicy::Never, Vec::new()),
    ] {
        let s = fake_stack_with(StackOptions {
            platform: Platform::Win32,
            ..StackOptions::deps(move |d| d.pool_disposal = policy)
        });
        s.spawner.on(["for-each-ref"]).stdout("").times(2);
        s.spawner.on(["fetch"]).exit(0);
        unwrap(fetch_result(&s, &origin(), &NetworkOptions::default()));
        assert_eq!(s.pools.disposed(), expected);
    }
}

#[test]
fn caps_buffered_stdout_io_output_too_large() {
    let s = fake_stack_with(StackOptions::deps(|d| d.max_output_bytes = Some(4)));
    s.spawner.on(["for-each-ref"]).stdout("");
    s.spawner.on(["fetch"]).stdout("0123456789").hang();
    let e = expect_err(
        fetch_result(&s, &origin(), &NetworkOptions::default()),
        ErrorCode::Io,
    );
    assert_eq!(reason(&e).as_deref(), Some("outputTooLarge"));
}

#[test]
fn a_pre_aborted_call_is_cancelled_without_spawning() {
    let s = fake_stack();
    let opts = CallOptions::default();
    opts.cancel.cancel();
    expect_err(
        run(s
            .remote
            .fetch(&s.repo, &origin(), &NetworkOptions::default(), &opts)
            .result),
        ErrorCode::Cancelled,
    );
    assert_eq!(s.calls_len(), 0);
}

// fetch cancellation, watchdog and lock policy

type Started = (
    gitaverse_kernel::ResultStream<ProgressEvent>,
    gitaverse_kernel::BoxFuture<'static, gitaverse_kernel::Result<FetchResult>>,
    gitaverse_testing::process::ControllableProcess,
);

fn started(s: &ControllableStack, network: &NetworkOptions, opts: &CallOptions) -> Started {
    let NetworkOperation {
        progress,
        mut result,
    } = s.remote.fetch(&s.repo, &origin(), network, opts);
    let snapshot = s.next_process(&mut result);
    snapshot.emit_stdout(format!("{} refs/remotes/origin/main\n", oid_a()));
    snapshot.exit(0);
    let proc = s.next_process(&mut result);
    assert!(tail(&proc).contains(&"fetch".to_owned()));
    (progress, result, proc)
}

#[test]
fn cancel_kills_the_process_tree_and_returns_cancelled() {
    let s = controllable_stack();
    let (progress, result, proc) = started(&s, &NetworkOptions::default(), &o());
    progress.cancel();
    assert_eq!(run(proc.killed()), KillMode::Tree);
    expect_err(run(result), ErrorCode::Cancelled);
    assert_eq!(
        run(progress.completion()).err().map(|e| e.code()),
        Some(ErrorCode::Cancelled)
    );
}

#[test]
fn the_call_signal_kills_too_a_timeout_reason_stays_timeout() {
    let s = controllable_stack();
    let opts = CallOptions::default();
    let (_progress, result, proc) = started(&s, &NetworkOptions::default(), &opts);
    opts.cancel
        .cancel_with(AppError::timeout(Duration::from_millis(10)));
    assert_eq!(run(proc.killed()), KillMode::Tree);
    expect_err(run(result), ErrorCode::Timeout);
}

fn exists(s: &ControllableStack, path: &str) -> bool {
    run(s.fs.exists(Path::new(path), &o()))
}

#[test]
fn removes_locks_that_appeared_during_a_killed_fetch_keeps_pre_existing_and_out_of_scope_ones() {
    let s = controllable_stack();
    s.fs.seed([("/work/my repo/.git/refs/remotes/origin/old.lock", "")]);
    let (progress, result, proc) = started(&s, &NetworkOptions::default(), &o());
    s.clock.advance(Duration::from_millis(5));
    s.fs.seed([
        ("/work/my repo/.git/refs/remotes/origin/main.lock", ""),
        ("/work/my repo/.git/packed-refs.lock", ""),
        ("/work/my repo/.git/index.lock", ""),
    ]);
    progress.cancel();
    run(proc.killed());
    expect_err(run(result), ErrorCode::Cancelled);
    assert!(!exists(
        &s,
        "/work/my repo/.git/refs/remotes/origin/main.lock"
    ));
    assert!(!exists(&s, "/work/my repo/.git/packed-refs.lock"));
    assert!(exists(
        &s,
        "/work/my repo/.git/refs/remotes/origin/old.lock"
    ));
    assert!(exists(&s, "/work/my repo/.git/index.lock"));
}

#[test]
fn a_failing_fetch_not_killed_never_removes_locks() {
    let s = controllable_stack();
    let (_progress, result, proc) = started(&s, &NetworkOptions::default(), &o());
    s.fs.seed([("/work/my repo/.git/packed-refs.lock", "")]);
    proc.emit_stderr("fatal: couldn't find remote ref nope\n");
    proc.exit(128);
    expect_err(run(result), ErrorCode::NotFound);
    assert!(exists(&s, "/work/my repo/.git/packed-refs.lock"));
}

#[test]
fn watchdog_no_output_for_stall_timeout_kills_the_tree_timeout_network_stalled() {
    let s = controllable_stack_with(StackOptions::deps(|d| {
        d.stall_timeout = StallTimeout::After(Duration::from_secs(1));
    }));
    let (_progress, mut result, proc) = started(&s, &NetworkOptions::default(), &o());
    s.clock.advance(Duration::from_millis(999));
    assert!(flush(&mut result).is_none());
    assert_eq!(proc.kill_mode(), None);
    s.clock.advance(Duration::from_millis(1));
    assert_eq!(run(proc.killed()), KillMode::Tree);
    let e = expect_err(run(result), ErrorCode::Timeout);
    assert_eq!(reason(&e).as_deref(), Some("networkStalled"));
    assert_eq!(
        e.details().get("stallTimeoutMs"),
        Some(&DetailValue::Int(1000))
    );
}

#[test]
fn watchdog_output_re_arms_the_timer() {
    let s = controllable_stack();
    let network = NetworkOptions {
        stall_timeout: StallTimeout::After(Duration::from_secs(1)),
        ..NetworkOptions::default()
    };
    let (progress, mut result, proc) = started(&s, &network, &o());
    for i in 0..5 {
        s.clock.advance(Duration::from_millis(800));
        proc.emit_stderr(format!("Receiving objects:  {}% ({i}/10)\r", i * 10));
        assert!(flush(&mut result).is_none());
    }
    assert_eq!(proc.kill_mode(), None);
    proc.exit(0);
    let after = s.next_process(&mut result);
    after.emit_stdout(format!("{} refs/remotes/origin/main\n", oid_b()));
    after.exit(0);
    let (events, outcome) = run(async move {
        let events: Vec<ProgressEvent> = progress.collect().await;
        (events, result.await)
    });
    assert_eq!(unwrap(outcome).updates.len(), 1);
    assert!(!events.is_empty());
}

#[test]
fn watchdog_never_kills_while_an_askpass_prompt_is_pending() {
    let s = controllable_stack();
    let session = FakeSession::new(&[("GIT_ASKPASS", "/a")], 1);
    let network = NetworkOptions {
        askpass: Some(session.clone()),
        stall_timeout: StallTimeout::After(Duration::from_millis(100)),
        ..NetworkOptions::default()
    };
    let (_progress, mut result, proc) = started(&s, &network, &o());
    s.clock.advance(Duration::from_secs(1));
    assert!(flush(&mut result).is_none());
    assert_eq!(proc.kill_mode(), None);
    session.set_pending(0);
    s.clock.advance(Duration::from_millis(100));
    assert_eq!(run(proc.killed()), KillMode::Tree);
    expect_err(run(result), ErrorCode::Timeout);
}

#[test]
fn watchdog_disabled_with_infinity() {
    let s = controllable_stack();
    let network = NetworkOptions {
        stall_timeout: StallTimeout::Disabled,
        ..NetworkOptions::default()
    };
    let (_progress, mut result, proc) = started(&s, &network, &o());
    s.clock.advance(Duration::from_secs(10_000));
    assert!(flush(&mut result).is_none());
    assert_eq!(proc.kill_mode(), None);
    proc.exit(0);
    let after = s.next_process(&mut result);
    after.exit(0);
    unwrap(run(result));
}
