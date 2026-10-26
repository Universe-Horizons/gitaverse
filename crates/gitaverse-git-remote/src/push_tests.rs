//! Port of `remote/push.test.ts`.

use std::path::Path;
use std::time::Duration;

use gitaverse_kernel::{DetailValue, ErrorCode, Result};
use gitaverse_ports::{
    FileSystemPort, ForceWithLease, KillMode, Lease, LeaseExpect, NetworkOperation, NetworkOptions,
    ProgressEvent, PushOptions, PushRefStatus, PushRefUpdate, PushRejection, PushResult,
};

use crate::fixtures::{
    FakeStack, controllable_stack, drain, expect_err, fake_stack, o, oid_a, reason, run, tail,
    unwrap,
};
use crate::push::{parse_push_porcelain, patterns_compile};

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn opts(remote: &str, refspecs: &[&str]) -> PushOptions {
    PushOptions {
        remote: remote.to_owned(),
        refspecs: strings(refspecs),
        ..PushOptions::default()
    }
}

fn push_result(s: &FakeStack, p: &PushOptions) -> Result<PushResult> {
    run(s
        .remote
        .push(&s.repo, p, &NetworkOptions::default(), &o())
        .result)
}

fn push_args(p: &PushOptions) -> Vec<String> {
    let s = fake_stack();
    s.spawner
        .on(["push"])
        .stdout("To /srv/r.git\nDone\n")
        .exit(0);
    unwrap(push_result(&s, p));
    s.argvs().into_iter().next().expect("one spawn")
}

fn head(rest: &[&str]) -> Vec<String> {
    let mut out = strings(&["--literal-pathspecs", "push", "--porcelain"]);
    out.extend(strings(rest));
    out
}

fn update(
    src: Option<&str>,
    dst: &str,
    status: PushRefStatus,
    summary: &str,
    reason: Option<&str>,
    rejection: Option<PushRejection>,
) -> PushRefUpdate {
    PushRefUpdate {
        src: src.map(str::to_owned),
        dst: dst.to_owned(),
        status,
        summary: summary.to_owned(),
        rejection,
        reason: reason.map(str::to_owned),
    }
}

fn list_len(e: &gitaverse_kernel::AppError, key: &str) -> Option<usize> {
    match e.details().get(key) {
        Some(DetailValue::List(items)) => Some(items.len()),
        _ => None,
    }
}

#[test]
fn constant_patterns_compile() {
    assert!(patterns_compile());
}

// parsePushPorcelain

#[test]
fn parses_every_flag_deletions_reasons_and_crlf_skips_to_done_junk() {
    use PushRefStatus as S;
    use PushRejection as R;
    let out = [
        "To https://example.com/r.git",
        "=\trefs/heads/main:refs/heads/main\t[up to date]",
        " \trefs/heads/a:refs/heads/a\t1111111..2222222",
        "+\trefs/heads/b:refs/heads/b\t1111111...2222222 (forced update)",
        "-\t:refs/heads/gone\t[deleted]",
        "*\tHEAD:refs/tags/v1\t[new tag]\r",
        "!\trefs/heads/c:refs/heads/c\t[rejected] (stale info)",
        "!\trefs/heads/d:refs/heads/d\t[rejected] (non-fast-forward)",
        "!\trefs/heads/e:refs/heads/e\t[rejected] (fetch first)",
        "!\trefs/tags/v0:refs/tags/v0\t[rejected] (already exists)",
        "!\trefs/heads/f:refs/heads/f\t[remote rejected] (pre-receive hook declined)",
        "!\trefs/heads/g:refs/heads/g\t[rejected] (something new)",
        "!\trefs/heads/h:refs/heads/h\t[remote failure]",
        "?\tjunk",
        "!no-tab",
        "!\tnocolon\tx",
        "!\tonlyone",
        "Done",
    ]
    .join("\n");
    assert_eq!(
        parse_push_porcelain(out.as_bytes()),
        [
            update(
                Some("refs/heads/main"),
                "refs/heads/main",
                S::UpToDate,
                "[up to date]",
                None,
                None
            ),
            update(
                Some("refs/heads/a"),
                "refs/heads/a",
                S::FastForward,
                "1111111..2222222",
                None,
                None
            ),
            update(
                Some("refs/heads/b"),
                "refs/heads/b",
                S::Forced,
                "1111111...2222222 (forced update)",
                Some("forced update"),
                None
            ),
            update(None, "refs/heads/gone", S::Deleted, "[deleted]", None, None),
            update(
                Some("HEAD"),
                "refs/tags/v1",
                S::Created,
                "[new tag]",
                None,
                None
            ),
            update(
                Some("refs/heads/c"),
                "refs/heads/c",
                S::Rejected,
                "[rejected] (stale info)",
                Some("stale info"),
                Some(R::StaleInfo)
            ),
            update(
                Some("refs/heads/d"),
                "refs/heads/d",
                S::Rejected,
                "[rejected] (non-fast-forward)",
                Some("non-fast-forward"),
                Some(R::NonFastForward)
            ),
            update(
                Some("refs/heads/e"),
                "refs/heads/e",
                S::Rejected,
                "[rejected] (fetch first)",
                Some("fetch first"),
                Some(R::FetchFirst)
            ),
            update(
                Some("refs/tags/v0"),
                "refs/tags/v0",
                S::Rejected,
                "[rejected] (already exists)",
                Some("already exists"),
                Some(R::AlreadyExists)
            ),
            update(
                Some("refs/heads/f"),
                "refs/heads/f",
                S::Rejected,
                "[remote rejected] (pre-receive hook declined)",
                Some("pre-receive hook declined"),
                Some(R::RemoteRejected)
            ),
            update(
                Some("refs/heads/g"),
                "refs/heads/g",
                S::Rejected,
                "[rejected] (something new)",
                Some("something new"),
                Some(R::Other)
            ),
            update(
                Some("refs/heads/h"),
                "refs/heads/h",
                S::Rejected,
                "[remote failure]",
                None,
                Some(R::RemoteRejected)
            ),
        ]
    );
}

// push argv

#[test]
fn plain_push_of_refspecs() {
    assert_eq!(
        push_args(&opts("origin", &["main", "HEAD:refs/heads/topic"])),
        head(&[
            "--progress",
            "--end-of-options",
            "origin",
            "main",
            "HEAD:refs/heads/topic"
        ])
    );
}

#[test]
fn lease_tracking_set_upstream_tags_follow_tags_atomic_no_verify() {
    assert_eq!(
        push_args(&PushOptions {
            force_with_lease: ForceWithLease::TrackingRefs,
            force_if_includes: true,
            set_upstream: true,
            tags: true,
            follow_tags: true,
            atomic: true,
            no_verify: true,
            ..opts("origin", &["main"])
        }),
        head(&[
            "--force-with-lease",
            "--force-if-includes",
            "--set-upstream",
            "--tags",
            "--follow-tags",
            "--atomic",
            "--no-verify",
            "--progress",
            "--end-of-options",
            "origin",
            "main"
        ])
    );
}

#[test]
fn explicit_leases_expected_oid_must_not_exist_tracking_ref() {
    let lease = |r: &str, expect| Lease {
        ref_name: r.to_owned(),
        expect,
    };
    assert_eq!(
        push_args(&PushOptions {
            force_with_lease: ForceWithLease::Leases(vec![
                lease("refs/heads/main", LeaseExpect::Oid(oid_a())),
                lease("new", LeaseExpect::Absent),
                lease("x", LeaseExpect::TrackingRef),
            ]),
            ..opts("origin", &["main", "new", "x"])
        }),
        head(&[
            &format!("--force-with-lease=refs/heads/main:{}", oid_a()),
            "--force-with-lease=new:",
            "--force-with-lease=x",
            "--progress",
            "--end-of-options",
            "origin",
            "main",
            "new",
            "x"
        ])
    );
}

#[test]
fn delete_of_remote_branches_and_tags_no_refspecs_pushes_per_push_default() {
    assert_eq!(
        push_args(&PushOptions {
            delete: true,
            ..opts("origin", &["refs/heads/old", "refs/tags/v0"])
        }),
        head(&[
            "--delete",
            "--progress",
            "--end-of-options",
            "origin",
            "refs/heads/old",
            "refs/tags/v0"
        ])
    );
    assert_eq!(
        push_args(&opts("origin", &[])),
        head(&["--progress", "--end-of-options", "origin"])
    );
    assert!(
        push_args(&PushOptions {
            tags: true,
            ..opts("origin", &[])
        })
        .contains(&"--tags".to_owned())
    );
}

#[test]
fn refuses_invalid_input_without_spawning() {
    let s = fake_stack();
    let bad = [
        opts("-o", &["main"]),
        opts("origin", &["-x"]),
        opts("origin", &["a b"]),
        PushOptions {
            force_with_lease: ForceWithLease::Leases(Vec::new()),
            ..opts("origin", &["main"])
        },
        // TS `{ expect: 'nothex' }`: an `Oid` cannot hold a non-hex value, so that row has no
        // Rust input.
        PushOptions {
            force_with_lease: ForceWithLease::Leases(vec![Lease {
                ref_name: "-main".to_owned(),
                expect: LeaseExpect::TrackingRef,
            }]),
            ..opts("origin", &["main"])
        },
        PushOptions {
            force_if_includes: true,
            ..opts("origin", &["main"])
        },
        PushOptions {
            delete: true,
            ..opts("origin", &[])
        },
        PushOptions {
            delete: true,
            tags: true,
            ..opts("origin", &["x"])
        },
        PushOptions {
            delete: true,
            ..opts("origin", &["a:b"])
        },
    ];
    for p in &bad {
        expect_err(push_result(&s, p), ErrorCode::InvalidArgument);
    }
    assert_eq!(s.calls_len(), 0);
}

// push outcomes

#[test]
fn success_returns_every_ref_update_and_streams_progress() {
    let s = fake_stack();
    s.spawner
        .on(["push"])
        .stderr(
            "Enumerating objects: 4, done.\nWriting objects: 100% (3/3), 267 bytes | 267.00 KiB/s, done.\n",
        )
        .stdout("To /srv/r.git\n*\trefs/heads/topic:refs/heads/topic\t[new branch]\nDone\n")
        .exit(0);
    let (events, result) = drain(s.remote.push(
        &s.repo,
        &opts("origin", &["topic"]),
        &NetworkOptions::default(),
        &o(),
    ));
    assert_eq!(
        unwrap(result).updates,
        [update(
            Some("refs/heads/topic"),
            "refs/heads/topic",
            PushRefStatus::Created,
            "[new branch]",
            None,
            None
        )]
    );
    let phases: Vec<String> = events
        .iter()
        .map(|e| match e {
            ProgressEvent::Progress(u) => format!("{:?}", u.phase),
            ProgressEvent::Message(_) => "msg".to_owned(),
        })
        .collect();
    assert_eq!(phases, ["Enumerating", "Writing"]);
}

#[test]
fn a_stale_lease_is_stale_info_via_the_classifier_with_every_update_in_the_details() {
    let s = fake_stack();
    s.spawner
        .on(["push"])
        .stderr("error: failed to push some refs to '/srv/r.git'\n")
        .stdout(
            "To /srv/r.git\n!\trefs/heads/main:refs/heads/main\t[rejected] (stale info)\n*\trefs/heads/x:refs/heads/x\t[new branch]\nDone\n",
        )
        .exit(1);
    let e = expect_err(
        push_result(
            &s,
            &PushOptions {
                force_with_lease: ForceWithLease::TrackingRefs,
                ..opts("origin", &["main", "x"])
            },
        ),
        ErrorCode::StaleInfo,
    );
    assert_eq!(
        e.details().get("matcher").and_then(DetailValue::as_str),
        Some("staleInfo")
    );
    assert_eq!(
        e.details().get("rejected"),
        Some(&DetailValue::List(vec![DetailValue::from(
            "refs/heads/main"
        )]))
    );
    assert_eq!(
        e.details().get("partial").and_then(DetailValue::as_bool),
        Some(true)
    );
    assert_eq!(list_len(&e, "updates"), Some(2));
}

#[test]
fn non_fast_forward_fetch_first_and_declined_hooks_are_classified() {
    let cases = [
        ("[rejected] (non-fast-forward)", ErrorCode::NonFastForward),
        ("[rejected] (fetch first)", ErrorCode::NonFastForward),
        (
            "[remote rejected] (pre-receive hook declined)",
            ErrorCode::HookRejected,
        ),
        ("[rejected] (something else)", ErrorCode::GitFailed),
    ];
    for (summary, code) in cases {
        let s = fake_stack();
        s.spawner
            .on(["push"])
            .stdout(format!(
                "To x\n!\trefs/heads/main:refs/heads/main\t{summary}\nDone\n"
            ))
            .exit(1);
        let e = expect_err(push_result(&s, &opts("origin", &["main"])), code);
        assert_eq!(
            e.details().get("partial").and_then(DetailValue::as_bool),
            Some(false),
            "{summary}"
        );
    }
}

#[test]
fn a_protected_branch_message_from_the_remote_is_hook_rejected() {
    let s = fake_stack();
    s.spawner
        .on(["push"])
        .stderr("remote: error: GH006: Protected branch update failed for refs/heads/main.\n")
        .stdout(
            "To x\n!\trefs/heads/main:refs/heads/main\t[remote rejected] (protected branch hook declined)\nDone\n",
        )
        .exit(1);
    let e = expect_err(
        push_result(&s, &opts("origin", &["main"])),
        ErrorCode::HookRejected,
    );
    assert_eq!(reason(&e).as_deref(), Some("protectedBranch"));
}

#[test]
fn exit_1_without_a_porcelain_rejection_goes_through_the_classifier_e_g_no_matching_refspec() {
    let s = fake_stack();
    s.spawner
        .on(["push"])
        .stderr(
            "error: src refspec nope does not match any\nerror: failed to push some refs to 'x'\n",
        )
        .exit(1);
    let e = expect_err(
        push_result(&s, &opts("origin", &["nope"])),
        ErrorCode::GitFailed,
    );
    assert_eq!(list_len(&e, "updates"), Some(0));
}

#[test]
fn fatal_errors_exit_128_are_classified_by_the_executor_auth_unknown_remote() {
    let s = fake_stack();
    s.spawner
        .on(["push"])
        .stderr(
            "fatal: could not read Username for 'https://example.com': terminal prompts disabled\n",
        )
        .exit(128);
    s.spawner
        .on(["push"])
        .stderr(
            "fatal: 'nope' does not appear to be a git repository\nfatal: Could not read from remote repository.\n",
        )
        .exit(128);
    expect_err(
        push_result(&s, &opts("origin", &["main"])),
        ErrorCode::AuthFailed,
    );
    expect_err(
        push_result(&s, &opts("nope", &["main"])),
        ErrorCode::NotFound,
    );
}

#[test]
fn cancel_kills_a_running_push_and_cleans_new_tracking_ref_locks() {
    let s = controllable_stack();
    let NetworkOperation {
        progress,
        mut result,
    } = s.remote.push(
        &s.repo,
        &PushOptions {
            set_upstream: true,
            ..opts("origin", &["main"])
        },
        &NetworkOptions::default(),
        &o(),
    );
    let proc = s.next_process(&mut result);
    assert!(tail(&proc).contains(&"push".to_owned()));
    s.clock.advance(Duration::from_millis(1));
    s.fs.seed([
        ("/work/my repo/.git/config.lock", ""),
        ("/work/my repo/.git/refs/remotes/origin/main.lock", ""),
    ]);
    progress.cancel();
    assert_eq!(run(proc.killed()), KillMode::Tree);
    expect_err(run(result), ErrorCode::Cancelled);
    let exists = |p: &str| run(s.fs.exists(Path::new(p), &o()));
    assert!(!exists("/work/my repo/.git/config.lock"));
    assert!(!exists("/work/my repo/.git/refs/remotes/origin/main.lock"));
}
