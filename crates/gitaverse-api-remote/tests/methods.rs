//! Port of `src/methods.test.ts`: unit tests of the remote method group over fake services:
//! argument mapping of every method, session resolution, operation ids, cancellation, DTO
//! shapes, the credential request/response correlation, progress throttling and event
//! forwarding. Also the run-time half of `src/api-remote.type.test.ts`.
//!
//! Calls go through `call_payload` with JSON parameters (as a TS client sends them); results
//! are compared as their wire JSON.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    clippy::too_many_lines,
    reason = "test assertions"
)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_api::{ApiCall, ApiCallOptions, ErrorDto, Payload};
use gitaverse_api_remote::events::{CredentialRequested, NetworkProgress};
use gitaverse_api_remote::{
    NetworkProgressPayload, REMOTE_COMMAND_KIND_METHODS, REMOTE_EVENT_NAMES, REMOTE_METHOD_NAMES,
    RemoteDeps, RemoteSessions, dto::redacted_text, remote_methods,
};
use gitaverse_application::{
    AutoFetchEvent, AutoFetchStatus, CommandResult, CompositeResult, CompositeStatus,
    CompositeStepOutcome, CredentialContext, CredentialScope, FetchOutcome, PreviousUrl,
    PullResult, PullStatus, PullStrategyKind, PushOutcome, REMOTE_COMMAND_KINDS,
    RemoteSetUrlResult,
};
use gitaverse_domain::{Oid, RepoPath};
use gitaverse_kernel::{AppError, CancellationToken, ErrorCode, Message, Result, Secret};
use gitaverse_ports::{
    AskpassKind, AskpassRequest, AutostashOutcome, CloneKind, CloneResult, FetchRemotes,
    LsRemoteResult, ProgressEvent, ProgressMessage, ProgressPhase, ProgressSource, ProgressUpdate,
    ProxySettings, RefChange, RefChangeKind, Remote, RemoteRef,
};
use gitaverse_testing::{EventuallyOptions, FakeClock, eventually};
use serde_json::{Value, json};
use support::fake_services::{FakeRemoteServices, sample_remote};
use support::unit_rig::{UnitOptions, UnitRig, boot_unit};
use support::{Rt, code, must, run};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

/// `{ repoId, ...params }`.
fn with_repo(rig: &UnitRig, params: &Value) -> Value {
    let mut v = json!({ "repoId": rig.repo_id });
    for (k, x) in params.as_object().into_iter().flatten() {
        v[k] = x.clone();
    }
    v
}

fn send(rig: &UnitRig, method: &str, params: Value, opts: &ApiCallOptions) -> ApiCall<Payload> {
    rig.client.call_payload(method, Payload::Json(params), opts)
}

async fn answer(call: ApiCall<Payload>) -> std::result::Result<Value, ErrorDto> {
    call.await
        .map(|p| p.to_json().expect("an encodable result"))
}

/// Calls a method of the group without a repository id.
async fn call_raw(
    rig: &UnitRig,
    method: &str,
    params: Value,
) -> std::result::Result<Value, ErrorDto> {
    answer(send(rig, method, params, &o())).await
}

/// Calls a method of the group with the rig's repository id (TS `call`).
async fn call(rig: &UnitRig, method: &str, params: Value) -> std::result::Result<Value, ErrorDto> {
    call_raw(rig, method, with_repo(rig, &params)).await
}

async fn until(pred: impl FnMut() -> bool) {
    eventually(pred, EventuallyOptions::default()).await;
}

fn unit(test: impl AsyncFnOnce(&Rt, UnitRig) -> UnitRig) {
    unit_with(UnitOptions::default(), test);
}

fn unit_with(opts: UnitOptions, test: impl AsyncFnOnce(&Rt, UnitRig) -> UnitRig) {
    run(|rt| async move {
        let rig = boot_unit(&rt, opts).await;
        let rig = test(&rt, rig).await;
        rig.dispose().await;
    });
}

fn json_text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap()
}

fn sample_remote_json() -> Value {
    json!({
        "name": "origin",
        "fetchUrl": "https://example.test/o/r.git",
        "pushUrls": [],
        "fetchRefspecs": ["+refs/heads/*:refs/remotes/origin/*"],
        "credentialsInUrl": false,
    })
}

fn app_error(code: ErrorCode, fallback: &'static str) -> AppError {
    AppError::new(code, Message::new("k", fallback))
}

// --- remotes ---------------------------------------------------------------------------------

#[test]
fn remote_list_maps_remotes() {
    unit(async |_, rig| {
        let r = must(call(&rig, "remote.list", json!({})).await);
        assert_eq!(r["remotes"], json!([sample_remote_json()]));
        let calls = rig.fake.calls_to("remotes.list");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].args[0]["id"], json!(rig.repo_id));
        rig
    });
}

#[test]
fn remote_list_redacts_urls_that_still_carry_credentials() {
    unit(async |_, rig| {
        rig.fake.script_value(
            "remotes.list",
            vec![Remote {
                fetch_url: Some("https://me:hunter2pass@example.test/r.git".into()),
                push_urls: vec!["https://me:hunter2pass@example.test/p.git".into()],
                credentials_in_url: true,
                ..sample_remote()
            }],
        );
        let r = must(call(&rig, "remote.list", json!({})).await);
        let text = json_text(&r);
        assert!(!text.contains("hunter2pass"));
        assert!(text.contains("example.test/r.git"));
        rig
    });
}

#[test]
fn remote_add_passes_name_url_and_no_tags_default_omitted_and_the_journal_entry_id() {
    unit(async |_, rig| {
        let r = must(
            call(
                &rig,
                "remote.add",
                json!({ "name": "up", "url": "https://x.test/u.git" }),
            )
            .await,
        );
        assert_eq!(r["opId"], json!("op-1"));
        assert_eq!(r["journalEntryId"], json!("j1"));
        assert_eq!(r["value"]["name"], json!("origin"));
        assert_eq!(
            rig.fake.calls_to("remotes.add")[0].args[1],
            json!({ "name": "up", "url": "https://x.test/u.git" })
        );
        must(
            call(
                &rig,
                "remote.add",
                json!({ "name": "up", "url": "u", "noTags": true }),
            )
            .await,
        );
        assert_eq!(
            rig.fake.calls_to("remotes.add")[1].args[1],
            json!({ "name": "up", "url": "u", "noTags": true })
        );
        rig
    });
}

#[test]
fn remote_remove_rename_set_url_map_their_results() {
    unit(async |_, rig| {
        let removed = must(call(&rig, "remote.remove", json!({ "name": "origin" })).await);
        assert_eq!(removed["journalEntryId"], json!("j2"));
        assert_eq!(
            removed["value"]["url"],
            json!("https://example.test/o/r.git")
        );
        assert_eq!(
            removed["value"]["refs"][0]["ref"],
            json!("refs/remotes/origin/main")
        );
        assert_eq!(removed["value"]["upstreams"][0]["branch"], json!("main"));
        assert_eq!(
            rig.fake.calls_to("remotes.remove")[0].args[1],
            json!("origin")
        );
        let renamed = must(
            call(
                &rig,
                "remote.rename",
                json!({ "from": "origin", "to": "up" }),
            )
            .await,
        );
        assert_eq!(renamed["value"]["name"], json!("up"));
        assert_eq!(
            rig.fake.calls_to("remotes.rename")[0].args[1..3],
            [json!("origin"), json!("up")]
        );
        let set = must(
            call(
                &rig,
                "remote.setUrl",
                json!({ "name": "origin", "url": "https://n.test/a.git", "push": true }),
            )
            .await,
        );
        assert_eq!(set["value"]["previous"], Value::Null);
        assert_eq!(
            rig.fake.calls_to("remotes.setUrl")[0].args[1..4],
            [
                json!("origin"),
                json!("https://n.test/a.git"),
                json!({ "push": true })
            ]
        );
        rig
    });
}

#[test]
fn remote_set_url_never_echoes_a_previous_url_with_credentials() {
    unit(async |_, rig| {
        rig.fake.script_value(
            "remotes.setUrl",
            CommandResult {
                op_id: "o".into(),
                value: RemoteSetUrlResult {
                    remote: sample_remote(),
                    previous: PreviousUrl::Url("https://u:pw0rdpw0rd@h.test/r.git".into()),
                },
                warnings: Vec::new(),
                journal_entry_id: None,
            },
        );
        let r = must(
            call(
                &rig,
                "remote.setUrl",
                json!({ "name": "origin", "url": "https://n.test/a.git" }),
            )
            .await,
        );
        assert!(!json_text(&r).contains("pw0rdpw0rd"));
        rig
    });
}

#[test]
fn uses_the_correlation_id_as_operation_id() {
    unit(async |_, rig| {
        let opts = ApiCallOptions {
            correlation_id: Some("corr-1".into()),
            ..o()
        };
        must(
            answer(send(
                &rig,
                "remote.add",
                json!({ "repoId": rig.repo_id, "name": "up", "url": "u" }),
                &opts,
            ))
            .await,
        );
        assert_eq!(
            rig.fake.calls_to("remotes.add")[0].args[2]["opId"],
            json!("corr-1")
        );
        rig
    });
}

#[test]
fn remote_refs_by_remote_name_needs_an_open_repository() {
    unit(async |_, rig| {
        let r = must(
            call(
                &rig,
                "remote.refs",
                json!({ "remote": "origin", "heads": true, "patterns": ["main"] }),
            )
            .await,
        );
        assert_eq!(
            r,
            json!({
                "refs": [{ "name": "refs/heads/main", "oid": "a".repeat(40) }],
                "head": "refs/heads/main",
            })
        );
        let args = &rig.fake.calls_to("remotes.lsRemote")[0].args;
        assert_eq!(args[0]["id"], json!(rig.repo_id));
        assert_eq!(args[1], json!("origin"));
        assert_eq!(args[2]["heads"], json!(true));
        assert_eq!(args[2]["patterns"], json!(["main"]));
        rig
    });
}

#[test]
fn remote_refs_without_a_repository_accepts_the_url_or_path_each() {
    for remote in [
        "https://example.test/r.git",
        "git@example.test:o/r.git",
        "/srv/git/r.git",
        "C:\\git\\r.git",
        "file:///x/y.git",
    ] {
        unit(async |_, rig| {
            must(call_raw(&rig, "remote.refs", json!({ "remote": remote })).await);
            assert_eq!(
                rig.fake.calls_to("remotes.lsRemote")[0].args[0],
                Value::Null
            );
            rig
        });
    }
}

#[test]
fn remote_refs_without_a_repository_refuses_the_bare_name_no_cwd_relative_paths_each() {
    for remote in ["origin", "relative/path", "..", "upstream"] {
        unit(async |_, rig| {
            let r = call_raw(&rig, "remote.refs", json!({ "remote": remote })).await;
            assert_eq!(code(r), "InvalidArgument", "{remote}");
            assert!(rig.fake.calls_to("remotes.lsRemote").is_empty());
            rig
        });
    }
}

#[test]
fn remote_refs_maps_peeled_tags_and_symrefs() {
    unit(async |_, rig| {
        rig.fake.script_value(
            "remotes.lsRemote",
            LsRemoteResult {
                refs: vec![
                    RemoteRef {
                        name: "refs/tags/v1".into(),
                        oid: oid('a'),
                        peeled: Some(oid('b')),
                        symref: None,
                    },
                    RemoteRef {
                        name: "HEAD".into(),
                        oid: oid('c'),
                        peeled: None,
                        symref: Some("refs/heads/main".into()),
                    },
                ],
                head: None,
            },
        );
        let r = must(call(&rig, "remote.refs", json!({ "remote": "origin" })).await);
        assert_eq!(
            r["refs"],
            json!([
                { "name": "refs/tags/v1", "oid": "a".repeat(40), "peeled": "b".repeat(40) },
                { "name": "HEAD", "oid": "c".repeat(40), "symref": "refs/heads/main" },
            ])
        );
        assert_eq!(r["head"], Value::Null);
        rig
    });
}

// --- session resolution and errors -----------------------------------------------------------

#[test]
fn a_repository_that_is_not_open_answers_not_found_for_every_repository_method() {
    unit(async |_, rig| {
        let mut gone = rig.repo_id.clone();
        let last = gone.pop().unwrap();
        gone.push(if last == 'x' { 'y' } else { 'x' });
        for method in [
            "remote.list",
            "fetch.run",
            "pull.run",
            "push.run",
            "push.preview",
            "lfs.status",
            "proxy.readConfig",
            "autoFetch.status",
        ] {
            let r = call_raw(&rig, method, json!({ "repoId": gone })).await;
            assert_eq!(code(r), "NotFound", "{method}");
        }
        assert!(rig.fake.calls().is_empty());
        rig
    });
}

#[test]
fn a_malformed_repository_id_fails_validation_before_any_service_runs() {
    unit(async |_, rig| {
        let r = call_raw(&rig, "remote.list", json!({ "repoId": "" })).await;
        assert_eq!(code(r), "InvalidArgument");
        assert!(rig.fake.calls().is_empty());
        rig
    });
}

#[test]
fn a_service_error_reaches_the_client_with_its_code_each() {
    for c in [
        ErrorCode::AuthFailed,
        ErrorCode::Cancelled,
        ErrorCode::NotFound,
        ErrorCode::InvalidArgument,
    ] {
        unit(async |_, rig| {
            rig.fake.fail_next("fetch.fetch", c);
            assert_eq!(code(call(&rig, "fetch.run", json!({})).await), c.as_str());
            rig
        });
    }
}

#[test]
fn error_details_are_redacted_at_the_boundary() {
    unit(async |_, rig| {
        rig.fake.script_error::<CommandResult<PushOutcome>>(
            "push.push",
            AppError::new(
                ErrorCode::AuthFailed,
                Message::new("x", "denied for https://me:topsecretvalue@h.test/r.git"),
            ),
        );
        let r = call(&rig, "push.run", json!({})).await;
        assert!(!json_text(&r.unwrap_err()).contains("topsecretvalue"));
        rig
    });
}

#[test]
fn unknown_parameters_are_rejected_strict_schemas() {
    unit(async |_, rig| {
        assert_eq!(
            code(call(&rig, "remote.list", json!({ "extra": 1 })).await),
            "InvalidArgument"
        );
        rig
    });
}

// --- fetch and auto-fetch --------------------------------------------------------------------

#[test]
fn fetch_run_maps_options_and_the_outcome() {
    unit(async |_, rig| {
        let mut warning = gitaverse_application::Warning::new(
            "fetch.notRecorded",
            gitaverse_application::RecordedMessage::new("k", "cannot be undone"),
        );
        warning.details = None;
        rig.fake.script_value(
            "fetch.fetch",
            FetchOutcome {
                remotes: FetchRemotes::Names(vec!["origin".into()]),
                updates: vec![RefChange {
                    ref_name: "refs/remotes/origin/main".into(),
                    kind: RefChangeKind::Updated,
                    from: Some(oid('a')),
                    to: Some(oid('b')),
                }],
                journal_entry_id: Some("jf".into()),
                warnings: vec![warning],
            },
        );
        let r = must(
            call(
                &rig,
                "fetch.run",
                json!({
                    "remotes": ["origin"],
                    "prune": true,
                    "pruneTags": false,
                    "tags": true,
                    "depth": 3,
                    "unshallow": false,
                    "record": false,
                }),
            )
            .await,
        );
        assert_eq!(r["journalEntryId"], json!("jf"));
        assert_eq!(r["value"]["remotes"], json!(["origin"]));
        assert_eq!(r["value"]["updates"][0]["kind"], json!("updated"));
        assert_eq!(r["warnings"][0]["code"], json!("fetch.notRecorded"));
        let args = &rig.fake.calls_to("fetch.fetch")[0].args;
        assert_eq!(
            args[1],
            json!({
                "remotes": ["origin"],
                "prune": true,
                "pruneTags": false,
                "tags": true,
                "depth": 3,
                "unshallow": false,
            })
        );
        assert_eq!(args[2]["record"], json!(false));
        rig
    });
}

#[test]
fn fetch_run_without_options_fetches_everything() {
    unit(async |_, rig| {
        let r = must(call(&rig, "fetch.run", json!({})).await);
        assert_eq!(r["value"], json!({ "remotes": "all", "updates": [] }));
        assert_eq!(r["warnings"], json!([]));
        assert_eq!(rig.fake.calls_to("fetch.fetch")[0].args[1], json!({}));
        rig
    });
}

#[test]
fn cancelling_the_request_aborts_the_signal_the_service_got() {
    unit(async |_, rig| {
        let release = rig.fake.hold("fetch.fetch");
        let opts = ApiCallOptions {
            request_id: Some("req-1".into()),
            ..o()
        };
        let pending = send(&rig, "fetch.run", json!({ "repoId": rig.repo_id }), &opts);
        until(|| rig.fake.calls_to("fetch.fetch").len() == 1).await;
        rig.client.cancel("req-1");
        assert_eq!(code(answer(pending).await), "Cancelled");
        let signal = rig.fake.calls_to("fetch.fetch")[0].cancel.clone().unwrap();
        until(|| signal.is_cancelled()).await;
        release.cancel();
        rig
    });
}

fn receiving(current: u64, done: bool) -> ProgressEvent {
    ProgressEvent::Progress(ProgressUpdate {
        source: ProgressSource::Remote,
        phase: ProgressPhase::Receiving,
        title: "Receiving objects".into(),
        current,
        total: Some(100),
        percent: u8::try_from(current).ok(),
        bytes: None,
        bytes_per_second: None,
        done,
    })
}

#[test]
fn forwards_throttled_progress_as_network_progress_events_scoped_to_the_repository() {
    let opts = UnitOptions {
        progress_throttle: Some(Duration::from_millis(100)),
    };
    unit_with(opts, async |_, rig| {
        let other = rig.connect();
        let seen_by_other: Arc<Mutex<Vec<NetworkProgressPayload>>> = Arc::default();
        let sink = Arc::clone(&seen_by_other);
        let _sub = other.on::<NetworkProgress>(move |p| sink.lock().unwrap().push(p.clone()));
        let clock: FakeClock = rig.session.clock.clone();
        rig.fake.script("fetch.fetch", move |ctx| {
            let clock = clock.clone();
            async move {
                let progress = ctx.on_progress.expect("a progress listener");
                for i in 1..=50 {
                    progress(&receiving(i, false));
                }
                progress(&ProgressEvent::Message(ProgressMessage {
                    source: ProgressSource::Remote,
                    text: "remote: from https://u:abcdefgh@h.test/r".into(),
                }));
                clock.advance(Duration::from_millis(150));
                progress(&receiving(100, true));
                Ok(FetchOutcome {
                    remotes: FetchRemotes::All,
                    updates: Vec::new(),
                    journal_entry_id: None,
                    warnings: Vec::new(),
                })
            }
        });
        must(call(&rig, "fetch.run", json!({})).await);
        until(|| {
            rig.payloads("network.progress")
                .iter()
                .any(|p| p["done"] == json!(true))
        })
        .await;
        let payloads = rig.payloads("network.progress");
        // 50 meters collapse into: the first, the held latest (flushed before the message),
        // done.
        let meters: Vec<&Value> = payloads
            .iter()
            .filter(|p| p["kind"] == json!("progress"))
            .collect();
        assert!(meters.len() <= 4, "{meters:?}");
        assert_eq!(meters[0]["current"], json!(1));
        assert_eq!(meters.last().unwrap()["current"], json!(100));
        assert_eq!(meters.last().unwrap()["done"], json!(true));
        assert!(
            payloads
                .iter()
                .all(|p| p["operation"] == json!("fetch") && p["repoId"] == json!(rig.repo_id))
        );
        let message = payloads
            .iter()
            .position(|p| p["kind"] == json!("message"))
            .unwrap();
        assert!(!json_text(&payloads[message]).contains("abcdefgh"));
        // The meter before the message was flushed first: order is preserved.
        assert!(message > 0);
        assert!(seen_by_other.lock().unwrap().is_empty());
        rig
    });
}

#[test]
fn auto_fetch_configure_status_pause_and_resume() {
    unit(async |_, rig| {
        assert_eq!(
            must(
                call(
                    &rig,
                    "autoFetch.configure",
                    json!({ "intervalMin": 5, "immediate": true })
                )
                .await
            ),
            Value::Null
        );
        assert_eq!(
            rig.fake.calls_to("autoFetch.configure")[0].args[1],
            json!({ "intervalMin": 5.0, "immediate": true })
        );
        assert_eq!(
            must(call(&rig, "autoFetch.status", json!({})).await),
            json!({ "configured": false, "pauses": [] })
        );
        rig.fake.script_auto_fetch_status(|| {
            Some(AutoFetchStatus {
                interval_min: 5.0,
                running: false,
                due: true,
                failures: 2,
                next_at: None,
            })
        });
        assert_eq!(
            must(call(&rig, "autoFetch.status", json!({})).await),
            json!({
                "configured": true,
                "intervalMin": 5,
                "running": false,
                "due": true,
                "failures": 2,
                "nextAt": null,
                "pauses": [],
            })
        );
        assert_eq!(
            must(call_raw(&rig, "autoFetch.pause", json!({ "reason": "offline" })).await),
            json!({ "pauses": ["offline"] })
        );
        assert_eq!(
            must(call_raw(&rig, "autoFetch.pause", json!({ "reason": "user" })).await),
            json!({ "pauses": ["offline", "user"] })
        );
        assert_eq!(
            must(call_raw(&rig, "autoFetch.resume", json!({ "reason": "offline" })).await),
            json!({ "pauses": ["user"] })
        );
        assert_eq!(
            must(call_raw(&rig, "autoFetch.resume", json!({})).await),
            json!({ "pauses": [] })
        );
        rig
    });
}

#[test]
fn auto_fetch_configure_rejects_an_interval_outside_0_60_at_the_boundary() {
    unit(async |_, rig| {
        for interval in [61, -1] {
            assert_eq!(
                code(
                    call(
                        &rig,
                        "autoFetch.configure",
                        json!({ "intervalMin": interval })
                    )
                    .await
                ),
                "InvalidArgument"
            );
        }
        assert!(rig.fake.calls_to("autoFetch.configure").is_empty());
        rig
    });
}

#[test]
fn auto_fetch_configure_surfaces_the_scheduler_error() {
    unit(async |_, rig| {
        rig.fake
            .script_auto_fetch_configure(|| Err(app_error(ErrorCode::InvalidArgument, "bad")));
        assert_eq!(
            code(call(&rig, "autoFetch.configure", json!({ "intervalMin": 5 })).await),
            "InvalidArgument"
        );
        rig
    });
}

#[test]
fn forwards_auto_fetch_events_to_connections_watching_the_repository() {
    unit(async |_, rig| {
        let other = rig.connect();
        let seen_by_other: Arc<Mutex<Vec<Value>>> = Arc::default();
        let sink = Arc::clone(&seen_by_other);
        let _sub = other.on::<gitaverse_api_remote::events::AutoFetchStarted>(move |p| {
            sink.lock().unwrap().push(serde_json::to_value(p).unwrap());
        });
        let events = &rig.fake.auto_fetch_events;
        events.emit(&AutoFetchEvent::Started {
            repo_id: rig.repo_id.clone(),
        });
        events.emit(&AutoFetchEvent::Finished {
            repo_id: rig.repo_id.clone(),
            updates: 2,
        });
        events.emit(&AutoFetchEvent::Failed {
            repo_id: rig.repo_id.clone(),
            error: app_error(ErrorCode::AuthFailed, "no https://u:zzzzzzzz@h.test/"),
            retry_in: Some(Duration::from_secs(120)),
        });
        until(|| !rig.payloads("autoFetch.failed").is_empty()).await;
        let names: Vec<String> = rig.events().into_iter().map(|(n, _)| n).collect();
        assert_eq!(
            names,
            [
                "autoFetch.started",
                "autoFetch.finished",
                "autoFetch.failed"
            ]
        );
        let failed = &rig.events()[2].1;
        assert_eq!(failed["error"]["code"], json!("AuthFailed"));
        assert_eq!(failed["retryInMs"], json!(120_000));
        assert_eq!(rig.events()[1].1["updates"], json!(2));
        assert!(!json_text(&rig.events()).contains("zzzzzzzz"));
        assert!(seen_by_other.lock().unwrap().is_empty());
        rig
    });
}

// --- pull and push ---------------------------------------------------------------------------

#[test]
fn pull_run_maps_mode_and_autostash_and_the_result() {
    unit(async |_, rig| {
        let r = must(
            call(
                &rig,
                "pull.run",
                json!({ "mode": "rebase", "autostash": false }),
            )
            .await,
        );
        assert_eq!(r["journalEntryId"], json!("j5"));
        assert_eq!(r["value"]["status"], json!("upToDate"));
        assert_eq!(r["value"]["strategy"], json!("ffOnly"));
        assert_eq!(r["value"]["conflicts"], json!(0));
        assert_eq!(
            rig.fake.calls_to("pull.pull")[0].args[1],
            json!({ "mode": "rebase", "autostash": false })
        );
        must(call(&rig, "pull.run", json!({})).await);
        assert_eq!(rig.fake.calls_to("pull.pull")[1].args[1], json!({}));
        rig
    });
}

#[test]
fn pull_run_reports_conflicts_and_the_autostash_outcome() {
    unit(async |_, rig| {
        rig.fake.script_value(
            "pull.pull",
            CommandResult {
                op_id: "o".into(),
                warnings: Vec::new(),
                journal_entry_id: None,
                value: PullResult {
                    branch: "refs/heads/main".into(),
                    upstream: "refs/remotes/origin/main".into(),
                    strategy: PullStrategyKind::Rebase,
                    status: PullStatus::Conflicts,
                    before: oid('a'),
                    after: oid('a'),
                    fetched: Vec::new(),
                    conflicts: 3,
                    autostash: Some(AutostashOutcome::Conflicted),
                },
            },
        );
        let r = must(call(&rig, "pull.run", json!({})).await);
        assert_eq!(r["value"]["status"], json!("conflicts"));
        assert_eq!(r["value"]["conflicts"], json!(3));
        assert_eq!(r["value"]["autostash"], json!("conflicted"));
        rig
    });
}

#[test]
fn push_run_maps_every_option() {
    unit(async |_, rig| {
        let r = must(
            call(
                &rig,
                "push.run",
                json!({
                    "branch": "feature",
                    "force": "lease",
                    "expect": null,
                    "setUpstream": { "remote": "origin", "branch": "f2" },
                    "followTags": true,
                    "noVerify": true,
                }),
            )
            .await,
        );
        assert_eq!(r["value"]["remote"], json!("origin"));
        assert_eq!(r["value"]["updates"][0]["status"], json!("fastForward"));
        assert_eq!(r["value"]["forced"], json!(false));
        assert_eq!(
            rig.fake.calls_to("push.push")[0].args[1],
            json!({
                "branch": "feature",
                "force": "lease",
                "expect": null,
                "setUpstream": { "remote": "origin", "branch": "f2" },
                "followTags": true,
                "noVerify": true,
            })
        );
        rig
    });
}

#[test]
fn push_run_keeps_the_no_upstream_prompt_details_of_the_service_error() {
    unit(async |_, rig| {
        rig.fake.script_error::<CommandResult<PushOutcome>>(
            "push.push",
            AppError::new(
                ErrorCode::PreconditionFailed,
                Message::new("push.noUpstream", "no upstream"),
            )
            .with_detail("reason", "noUpstream")
            .with_detail("suggestedRemote", "origin")
            .with_detail("suggestedBranch", "feature"),
        );
        let e = call(&rig, "push.run", json!({})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::PreconditionFailed);
        assert_eq!(e.details["reason"], json!("noUpstream"));
        assert_eq!(e.details["suggestedRemote"], json!("origin"));
        rig
    });
}

#[test]
fn push_run_rejection_details_survive_lease_suggestion() {
    unit(async |_, rig| {
        rig.fake.script_error::<CommandResult<PushOutcome>>(
            "push.push",
            AppError::new(
                ErrorCode::NonFastForward,
                Message::new("push.nff", "rejected"),
            )
            .with_detail("suggestion", "forceWithLease")
            .with_detail("expect", "a".repeat(40)),
        );
        let e = call(&rig, "push.run", json!({})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::NonFastForward);
        assert_eq!(e.details["suggestion"], json!("forceWithLease"));
        rig
    });
}

#[test]
fn push_preview_returns_the_plan_without_pushing() {
    unit(async |_, rig| {
        let r = must(call(&rig, "push.preview", json!({ "setUpstream": true })).await);
        assert_eq!(r["remote"], json!("origin"));
        assert_eq!(r["force"], json!(false));
        assert_eq!(r["setUpstream"], json!(false));
        assert!(rig.fake.calls_to("push.push").is_empty());
        assert_eq!(
            rig.fake.calls_to("push.resolve")[0].args[1],
            json!({ "setUpstream": true })
        );
        rig
    });
}

#[test]
fn push_tags_maps_all_and_lists_push_delete_refs_maps_branches_and_tags() {
    unit(async |_, rig| {
        must(call(&rig, "push.tags", json!({ "tags": "all" })).await);
        must(
            call(
                &rig,
                "push.tags",
                json!({ "remote": "up", "tags": ["v1", "refs/tags/v2"] }),
            )
            .await,
        );
        let args: Vec<Value> = rig
            .fake
            .calls_to("push.pushTags")
            .into_iter()
            .map(|c| c.args[1].clone())
            .collect();
        assert_eq!(
            args,
            [
                json!({ "tags": "all" }),
                json!({ "remote": "up", "tags": ["v1", "refs/tags/v2"] })
            ]
        );
        must(
            call(
                &rig,
                "push.deleteRefs",
                json!({ "remote": "origin", "branches": ["old"], "tags": ["v0"] }),
            )
            .await,
        );
        assert_eq!(
            rig.fake.calls_to("push.deleteRemoteRefs")[0].args[1],
            json!({ "remote": "origin", "branches": ["old"], "tags": ["v0"] })
        );
        rig
    });
}

#[test]
fn push_delete_refs_refuses_an_empty_request_without_calling_the_service() {
    unit(async |_, rig| {
        assert_eq!(
            code(call(&rig, "push.deleteRefs", json!({ "remote": "origin" })).await),
            "InvalidArgument"
        );
        assert_eq!(
            code(
                call(
                    &rig,
                    "push.deleteRefs",
                    json!({ "remote": "origin", "branches": [], "tags": [] })
                )
                .await
            ),
            "InvalidArgument"
        );
        assert!(rig.fake.calls_to("push.deleteRemoteRefs").is_empty());
        rig
    });
}

#[test]
fn push_commit_and_push_completed_result_carries_both_steps() {
    unit(async |_, rig| {
        let r = must(
            call(
                &rig,
                "push.commitAndPush",
                json!({ "commit": { "message": "m", "amend": false }, "push": { "followTags": true } }),
            )
            .await,
        );
        assert_eq!(r["status"], json!("completed"));
        assert_eq!(r["steps"][0]["name"], json!("commit"));
        assert_eq!(r["steps"][0]["status"], json!("ok"));
        assert_eq!(r["steps"][0]["value"]["journalEntryId"], json!("jc"));
        assert_eq!(r["steps"][1]["name"], json!("push"));
        assert_eq!(r["steps"][1]["status"], json!("ok"));
        let args = &rig.fake.calls_to("commitAndPush")[0].args;
        assert_eq!(args[1], json!({ "message": "m", "amend": false }));
        assert_eq!(args[2], json!({ "followTags": true }));
        rig
    });
}

#[test]
fn push_commit_and_push_a_failed_push_is_a_partial_result_the_commit_stays_error_redacted() {
    unit(async |_, rig| {
        rig.fake.script_value(
            "commitAndPush",
            CompositeResult {
                status: CompositeStatus::Partial,
                steps: vec![
                    CompositeStepOutcome::Ok {
                        name: "commit".into(),
                        value: json!({
                            "opId": "c",
                            "value": { "oid": "c".repeat(40) },
                            "warnings": [],
                            "journalEntryId": "jc",
                        }),
                    },
                    CompositeStepOutcome::Failed {
                        name: "push".into(),
                        error: app_error(
                            ErrorCode::AuthFailed,
                            "denied https://u:sssssss1@h.test/r",
                        ),
                    },
                ],
            },
        );
        let r = must(
            call(
                &rig,
                "push.commitAndPush",
                json!({ "commit": { "message": "m" } }),
            )
            .await,
        );
        assert_eq!(r["status"], json!("partial"));
        assert_eq!(r["steps"][0]["status"], json!("ok"));
        assert_eq!(r["steps"][1]["name"], json!("push"));
        assert_eq!(r["steps"][1]["status"], json!("failed"));
        assert_eq!(r["steps"][1]["error"]["code"], json!("AuthFailed"));
        assert!(!json_text(&r).contains("sssssss1"));
        rig
    });
}

#[test]
fn push_commit_and_push_skipped_steps_and_a_first_step_failure() {
    unit(async |_, rig| {
        rig.fake.script_value(
            "commitAndPush",
            CompositeResult {
                status: CompositeStatus::Partial,
                steps: vec![
                    CompositeStepOutcome::Ok {
                        name: "commit".into(),
                        value: json!({ "opId": "c", "value": null, "warnings": [] }),
                    },
                    CompositeStepOutcome::Skipped {
                        name: "push".into(),
                    },
                ],
            },
        );
        let r = must(
            call(
                &rig,
                "push.commitAndPush",
                json!({ "commit": { "message": "m" } }),
            )
            .await,
        );
        assert_eq!(r["steps"][0]["status"], json!("ok"));
        assert_eq!(r["steps"][1]["status"], json!("skipped"));
        rig.fake
            .fail_next("commitAndPush", ErrorCode::InvalidArgument);
        assert_eq!(
            code(
                call(
                    &rig,
                    "push.commitAndPush",
                    json!({ "commit": { "message": "m" } })
                )
                .await
            ),
            "InvalidArgument"
        );
        rig
    });
}

#[test]
fn push_commit_and_push_refuses_an_empty_message_at_the_boundary() {
    unit(async |_, rig| {
        assert_eq!(
            code(
                call(
                    &rig,
                    "push.commitAndPush",
                    json!({ "commit": { "message": "" } })
                )
                .await
            ),
            "InvalidArgument"
        );
        assert!(rig.fake.calls().is_empty());
        rig
    });
}

// --- clone -----------------------------------------------------------------------------------

#[test]
fn maps_every_option_needs_no_repository_and_returns_the_path_and_kinds() {
    unit(async |_, rig| {
        let r = must(
            call_raw(
                &rig,
                "clone.run",
                json!({
                    "url": "https://example.test/r.git",
                    "dest": "/work/r",
                    "depth": 1,
                    "since": 100,
                    "singleBranch": true,
                    "branch": "main",
                    "filter": { "blobLimitBytes": 1024 },
                    "sparsePaths": ["src"],
                    "recurseSubmodules": true,
                    "noCheckout": true,
                    "origin": "up",
                    "noTags": true,
                    "lfsSkipSmudge": true,
                }),
            )
            .await,
        );
        assert_eq!(r, json!({ "path": "/tmp/clone", "kinds": ["full"] }));
        let args = &rig.fake.calls_to("clone.clone")[0].args;
        assert_eq!(args[0], json!("https://example.test/r.git"));
        assert_eq!(args[1], json!("/work/r"));
        assert_eq!(
            args[2],
            json!({
                "depth": 1,
                "since": 100,
                "singleBranch": true,
                "branch": "main",
                "filter": { "blobLimitBytes": 1024 },
                "sparsePaths": ["src"],
                "recurseSubmodules": true,
                "noCheckout": true,
                "origin": "up",
                "noTags": true,
                "lfsSkipSmudge": true,
            })
        );
        rig
    });
}

#[test]
fn refuses_the_non_absolute_destination_each() {
    for dest in ["relative/dir", "./x", "", "dir"] {
        unit(async |_, rig| {
            let r = call_raw(
                &rig,
                "clone.run",
                json!({ "url": "https://x.test/r.git", "dest": dest }),
            )
            .await;
            assert_eq!(code(r), "InvalidArgument", "{dest:?}");
            assert!(rig.fake.calls().is_empty());
            rig
        });
    }
}

#[test]
fn refuses_the_url_argument_injection_each() {
    for url in [
        "--upload-pack=evil",
        "-oProxyCommand=x",
        "https://x.test/\nr",
    ] {
        unit(async |_, rig| {
            let r = call_raw(&rig, "clone.run", json!({ "url": url, "dest": "/work/r" })).await;
            assert_eq!(code(r), "InvalidArgument", "{url:?}");
            assert!(rig.fake.calls().is_empty());
            rig
        });
    }
}

#[test]
fn streams_network_progress_to_every_connection_no_repository_to_scope_to() {
    let opts = UnitOptions {
        progress_throttle: Some(Duration::ZERO),
    };
    unit_with(opts, async |_, rig| {
        let other = rig.connect();
        let seen: Arc<Mutex<Vec<NetworkProgressPayload>>> = Arc::default();
        let sink = Arc::clone(&seen);
        let _sub = other.on::<NetworkProgress>(move |p| sink.lock().unwrap().push(p.clone()));
        rig.fake.script("clone.clone", |ctx| async move {
            let progress = ctx.on_progress.expect("a progress listener");
            progress(&ProgressEvent::Progress(ProgressUpdate {
                source: ProgressSource::Remote,
                phase: ProgressPhase::Receiving,
                title: "Receiving".into(),
                current: 1,
                total: Some(2),
                percent: Some(50),
                bytes: None,
                bytes_per_second: None,
                done: false,
            }));
            Ok(CloneResult {
                path: RepoPath::parse("/work/r").unwrap(),
                kinds: vec![CloneKind::Full],
            })
        });
        let opts = ApiCallOptions {
            correlation_id: Some("clone-1".into()),
            ..o()
        };
        must(
            answer(send(
                &rig,
                "clone.run",
                json!({ "url": "https://x.test/r.git", "dest": "/work/r" }),
                &opts,
            ))
            .await,
        );
        until(|| seen.lock().unwrap().len() == 1).await;
        let NetworkProgressPayload::Progress(p) = seen.lock().unwrap()[0].clone() else {
            panic!("expected a meter");
        };
        assert_eq!(p.operation, "clone");
        assert_eq!(p.op_id, "clone-1");
        assert!(p.repo_id.is_none());
        rig
    });
}

#[test]
fn cancellation_reaches_the_clone() {
    unit(async |_, rig| {
        let _held = rig.fake.hold("clone.clone");
        let opts = ApiCallOptions {
            request_id: Some("c1".into()),
            ..o()
        };
        let p = send(
            &rig,
            "clone.run",
            json!({ "url": "https://x.test/r.git", "dest": "/work/r" }),
            &opts,
        );
        until(|| rig.fake.calls_to("clone.clone").len() == 1).await;
        rig.client.cancel("c1");
        assert_eq!(code(answer(p).await), "Cancelled");
        let signal = rig.fake.calls_to("clone.clone")[0].cancel.clone().unwrap();
        until(|| signal.is_cancelled()).await;
        rig
    });
}

// --- credentials -----------------------------------------------------------------------------

fn prompt() -> AskpassRequest {
    AskpassRequest {
        kind: AskpassKind::Username,
        prompt: "Username for 'https://example.test': ".into(),
        url: Some("https://example.test/r.git".into()),
        host: Some("example.test".into()),
        username: None,
        key_path: None,
    }
}

fn password_prompt() -> AskpassRequest {
    AskpassRequest {
        kind: AskpassKind::Password,
        prompt: "Password for 'https://u@example.test': ".into(),
        url: None,
        host: Some("example.test".into()),
        username: Some("alice".into()),
        key_path: None,
    }
}

type Answer = smol::Task<Result<Option<Secret>>>;

/// Asks like git would, through an operation scope; returns the scope and the pending answer.
fn ask(
    rt: &Rt,
    rig: &UnitRig,
    request: AskpassRequest,
    repo_id: Option<&str>,
    cancel: CancellationToken,
) -> (CredentialScope, Answer) {
    let scope = rig.fake.credentials.scope(CredentialContext {
        operation: "fetch".into(),
        repo_id: repo_id.map(str::to_owned),
    });
    let answer = rt.task((scope.handler())(request, cancel));
    (scope, answer)
}

fn exposed(r: Result<Option<Secret>>) -> Option<String> {
    r.unwrap().map(|s| s.expose().to_owned())
}

fn requested(rig: &UnitRig) -> Vec<Value> {
    rig.payloads("credential.requested")
}

fn request_id(rig: &UnitRig, i: usize) -> String {
    requested(rig)[i]["requestId"].as_str().unwrap().to_owned()
}

async fn respond(
    rig: &UnitRig,
    request_id: &str,
    answer: Value,
) -> std::result::Result<Value, ErrorDto> {
    call_raw(
        rig,
        "credential.respond",
        json!({ "requestId": request_id, "answer": answer }),
    )
    .await
}

#[test]
fn relays_a_prompt_as_credential_requested_and_correlates_credential_respond() {
    unit(async |rt, rig| {
        let (scope, answer) = ask(
            rt,
            &rig,
            prompt(),
            Some(&rig.repo_id),
            CancellationToken::new(),
        );
        until(|| !requested(&rig).is_empty()).await;
        let ev = &requested(&rig)[0];
        assert_eq!(ev["kind"], json!("username"));
        assert_eq!(ev["host"], json!("example.test"));
        assert_eq!(ev["operation"], json!("fetch"));
        assert_eq!(ev["repoId"], json!(rig.repo_id));
        let id = request_id(&rig, 0);
        assert_eq!(rig.fake.credentials.pending().len(), 1);
        let pending = must(call_raw(&rig, "credential.pending", json!({})).await);
        assert_eq!(pending["requests"][0]["requestId"], json!(id));
        must(
            respond(
                &rig,
                &id,
                json!({ "username": "alice", "password": "fake-pass-one" }),
            )
            .await,
        );
        assert_eq!(exposed(answer.await).as_deref(), Some("alice"));
        until(|| !rig.payloads("credential.resolved").is_empty()).await;
        assert_eq!(
            rig.events().last().unwrap().1,
            json!({ "requestId": id, "outcome": "answered" })
        );
        // The password was carried in the same answer: the password prompt does not ask again.
        let second = (scope.handler())(password_prompt(), CancellationToken::new()).await;
        assert_eq!(exposed(second).as_deref(), Some("fake-pass-one"));
        assert_eq!(requested(&rig).len(), 1);
        rig
    });
}

#[test]
fn never_puts_the_password_in_events_results_or_logs() {
    unit(async |rt, rig| {
        let (_scope, answer) = ask(
            rt,
            &rig,
            password_prompt(),
            Some(&rig.repo_id),
            CancellationToken::new(),
        );
        until(|| rig.events().len() == 1).await;
        let id = request_id(&rig, 0);
        let responded = respond(&rig, &id, json!({ "password": "fake-secret-token-xyz" })).await;
        must(responded.clone());
        drop(answer.await);
        until(|| !rig.payloads("credential.resolved").is_empty()).await;
        assert!(!json_text(&rig.events()).contains("fake-secret-token-xyz"));
        assert!(!json_text(&responded.unwrap()).contains("fake-secret-token-xyz"));
        let pending = must(call_raw(&rig, "credential.pending", json!({})).await);
        assert!(!json_text(&pending).contains("fake-secret-token-xyz"));
        rig
    });
}

#[test]
fn an_unknown_or_already_answered_request_id_is_not_found() {
    unit(async |rt, rig| {
        assert_eq!(
            code(respond(&rig, "cred-nope", Value::Null).await),
            "NotFound"
        );
        let (_scope, answer) = ask(rt, &rig, prompt(), None, CancellationToken::new());
        until(|| rig.events().len() == 1).await;
        let id = request_id(&rig, 0);
        must(respond(&rig, &id, Value::Null).await);
        drop(answer.await);
        assert_eq!(code(respond(&rig, &id, Value::Null).await), "NotFound");
        rig
    });
}

#[test]
fn declining_resolves_the_prompt_with_null_and_outcome_declined() {
    unit(async |rt, rig| {
        let (_scope, answer) = ask(rt, &rig, prompt(), None, CancellationToken::new());
        until(|| rig.events().len() == 1).await;
        must(respond(&rig, &request_id(&rig, 0), Value::Null).await);
        assert_eq!(exposed(answer.await), None);
        until(|| !rig.payloads("credential.resolved").is_empty()).await;
        assert_eq!(rig.events().last().unwrap().1["outcome"], json!("declined"));
        rig
    });
}

#[test]
fn an_answer_that_does_not_fit_the_prompt_is_invalid_argument_and_the_request_stays_pending() {
    unit(async |rt, rig| {
        let (_scope, answer) = ask(rt, &rig, prompt(), None, CancellationToken::new());
        until(|| rig.events().len() == 1).await;
        let id = request_id(&rig, 0);
        assert_eq!(
            code(respond(&rig, &id, json!({ "accept": true })).await),
            "InvalidArgument"
        );
        assert_eq!(
            code(respond(&rig, &id, json!({ "password": "x" })).await),
            "InvalidArgument"
        );
        assert_eq!(rig.fake.credentials.pending().len(), 1);
        must(respond(&rig, &id, json!({ "username": "bob" })).await);
        assert_eq!(exposed(answer.await).as_deref(), Some("bob"));
        rig
    });
}

#[test]
fn host_key_confirmation_accept_true_answers_yes_false_declines() {
    unit(async |rt, rig| {
        let host_key = AskpassRequest {
            kind: AskpassKind::HostKey,
            prompt: "Are you sure you want to continue connecting (yes/no)? ".into(),
            url: None,
            host: Some("example.test".into()),
            username: None,
            key_path: None,
        };
        let (_a, a) = ask(rt, &rig, host_key.clone(), None, CancellationToken::new());
        until(|| rig.events().len() == 1).await;
        must(respond(&rig, &request_id(&rig, 0), json!({ "accept": true })).await);
        assert_eq!(exposed(a.await).as_deref(), Some("yes"));
        let (_b, b) = ask(rt, &rig, host_key, None, CancellationToken::new());
        until(|| requested(&rig).len() == 2).await;
        must(respond(&rig, &request_id(&rig, 1), json!({ "accept": false })).await);
        assert_eq!(exposed(b.await), None);
        rig
    });
}

#[test]
fn control_characters_in_the_user_name_or_a_newline_in_the_password_are_refused() {
    unit(async |rt, rig| {
        let (_scope, answer) = ask(rt, &rig, password_prompt(), None, CancellationToken::new());
        until(|| rig.events().len() == 1).await;
        let id = request_id(&rig, 0);
        assert_eq!(
            code(respond(&rig, &id, json!({ "username": "a\nb", "password": "p" })).await),
            "InvalidArgument"
        );
        assert_eq!(
            code(respond(&rig, &id, json!({ "password": "p\nq" })).await),
            "InvalidArgument"
        );
        assert_eq!(rig.fake.credentials.pending().len(), 1);
        must(respond(&rig, &id, json!({ "password": "fine-pass" })).await);
        assert_eq!(exposed(answer.await).as_deref(), Some("fine-pass"));
        rig
    });
}

#[test]
fn an_unanswered_prompt_times_out_on_the_clock_and_is_resolved_timed_out() {
    unit(async |rt, rig| {
        let (_scope, answer) = ask(rt, &rig, prompt(), None, CancellationToken::new());
        until(|| rig.events().len() == 1).await;
        rig.session
            .clock
            .advance_and_settle(Duration::from_millis(60_001))
            .await;
        assert_eq!(exposed(answer.await), None);
        until(|| !rig.payloads("credential.resolved").is_empty()).await;
        assert_eq!(rig.events().last().unwrap().1["outcome"], json!("timedOut"));
        assert_eq!(
            code(respond(&rig, &request_id(&rig, 0), Value::Null).await),
            "NotFound"
        );
        rig
    });
}

#[test]
fn cancelling_the_operation_resolves_the_prompt_cancelled() {
    unit(async |rt, rig| {
        let abort = CancellationToken::new();
        let (_scope, answer) = ask(rt, &rig, prompt(), None, abort.clone());
        until(|| rig.events().len() == 1).await;
        abort.cancel();
        assert_eq!(exposed(answer.await), None);
        until(|| !rig.payloads("credential.resolved").is_empty()).await;
        assert_eq!(
            rig.events().last().unwrap().1["outcome"],
            json!("cancelled")
        );
        rig
    });
}

#[test]
fn a_prompt_of_a_repository_reaches_only_connections_watching_it_one_without_a_repository_reaches_all()
 {
    unit(async |rt, rig| {
        let other = rig.connect();
        let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
        let sink = Arc::clone(&seen);
        let _sub = other.on::<CredentialRequested>(move |e| {
            sink.lock().unwrap().push(serde_json::to_value(e).unwrap());
        });
        let _first = ask(
            rt,
            &rig,
            prompt(),
            Some(&rig.repo_id),
            CancellationToken::new(),
        );
        until(|| rig.events().len() == 1).await;
        support::flush().await;
        assert!(seen.lock().unwrap().is_empty());
        let mut elsewhere = prompt();
        elsewhere.host = Some("other.test".into());
        let _second = ask(rt, &rig, elsewhere, None, CancellationToken::new());
        until(|| seen.lock().unwrap().len() == 1).await;
        assert_eq!(requested(&rig).len(), 2);
        rig
    });
}

#[test]
fn remember_session_answers_later_prompts_of_the_host_forget_session_and_forget_all_clear_it() {
    unit(async |rt, rig| {
        let (_first, first) = ask(rt, &rig, prompt(), None, CancellationToken::new());
        until(|| rig.events().len() == 1).await;
        must(
            respond(
                &rig,
                &request_id(&rig, 0),
                json!({ "username": "u", "password": "rem-pass-1", "remember": "session" }),
            )
            .await,
        );
        drop(first.await);
        assert_eq!(
            must(call_raw(&rig, "credential.remembered", json!({})).await),
            json!({ "keys": ["host:example.test"] })
        );
        let (_again, again) = ask(rt, &rig, prompt(), None, CancellationToken::new());
        assert_eq!(exposed(again.await).as_deref(), Some("u"));
        assert_eq!(requested(&rig).len(), 1);
        must(
            call_raw(
                &rig,
                "credential.forgetSession",
                json!({ "host": "EXAMPLE.test" }),
            )
            .await,
        );
        assert_eq!(
            must(call_raw(&rig, "credential.remembered", json!({})).await),
            json!({ "keys": [] })
        );
        // Remember again, then forget everything.
        let (_third, third) = ask(rt, &rig, prompt(), None, CancellationToken::new());
        until(|| requested(&rig).len() == 2).await;
        must(
            respond(
                &rig,
                &request_id(&rig, 1),
                json!({ "username": "u", "remember": "session" }),
            )
            .await,
        );
        drop(third.await);
        must(call_raw(&rig, "credential.forgetAll", json!({})).await);
        assert_eq!(
            must(call_raw(&rig, "credential.remembered", json!({})).await),
            json!({ "keys": [] })
        );
        rig
    });
}

#[test]
fn the_prompt_text_is_redacted_in_events() {
    unit(async |rt, rig| {
        let _asked = ask(
            rt,
            &rig,
            AskpassRequest {
                kind: AskpassKind::Other,
                prompt: "token for https://me:leakedvalue1@h.test/x: ".into(),
                url: Some("https://me:leakedvalue1@h.test/x".into()),
                host: None,
                username: None,
                key_path: None,
            },
            None,
            CancellationToken::new(),
        );
        until(|| rig.events().len() == 1).await;
        assert!(!json_text(&rig.events()).contains("leakedvalue1"));
        rig
    });
}

#[test]
fn rejected_answers_do_not_register_their_text_for_redaction_accepted_ones_do() {
    unit(async |rt, rig| {
        let (_scope, answer) = ask(rt, &rig, password_prompt(), None, CancellationToken::new());
        until(|| rig.events().len() == 1).await;
        let id = request_id(&rig, 0);
        // A rejected answer (newline in the password) must not mask this text elsewhere.
        let rejected = respond(&rig, &id, json!({ "password": "junk-unregistered\nx" })).await;
        assert!(rejected.is_err());
        assert_eq!(redacted_text("junk-unregistered"), "junk-unregistered");
        must(respond(&rig, &id, json!({ "password": "accepted-registered-pw" })).await);
        drop(answer.await);
        assert!(!redacted_text("see accepted-registered-pw").contains("accepted-registered-pw"));
        rig
    });
}

#[test]
fn a_password_registered_as_secret_is_masked_in_later_error_texts() {
    unit(async |_, rig| {
        let _registered = Secret::new("registered-fake-pw-1");
        rig.fake.script_error::<FetchOutcome>(
            "fetch.fetch",
            AppError::new(
                ErrorCode::AuthFailed,
                Message::new("k", "bad registered-fake-pw-1"),
            ),
        );
        let r = call(&rig, "fetch.run", json!({})).await;
        assert!(!json_text(&r.unwrap_err()).contains("registered-fake-pw-1"));
        rig
    });
}

#[test]
fn refuses_the_malformed_respond_each() {
    let cases = [
        json!({ "requestId": "", "answer": null }),
        json!({ "requestId": "has space", "answer": null }),
        json!({ "requestId": "x".repeat(129), "answer": null }),
        json!({ "requestId": "ok", "answer": { "password": "x".repeat(8193) } }),
        json!({ "requestId": "ok", "answer": { "unknown": 1 } }),
        // TS `answer: undefined`: the key is absent on the wire.
        json!({ "requestId": "ok" }),
    ];
    for params in cases {
        unit(async |_, rig| {
            assert_eq!(
                code(call_raw(&rig, "credential.respond", params.clone()).await),
                "InvalidArgument",
                "{params}"
            );
            rig
        });
    }
}

// --- proxy and LFS ---------------------------------------------------------------------------

#[test]
fn proxy_get_is_null_until_set_proxy_set_passes_settings_and_null_clears() {
    unit(async |_, rig| {
        assert_eq!(
            must(call_raw(&rig, "proxy.get", json!({})).await),
            json!({ "settings": null })
        );
        rig.fake.script_proxy_current(|| {
            Some(ProxySettings {
                url: Some("http://proxy.test:3128".into()),
                no_proxy: Some("localhost".into()),
                ca_info: Some("/etc/ca.pem".into()),
            })
        });
        assert_eq!(
            must(call_raw(&rig, "proxy.get", json!({})).await),
            json!({ "settings": {
                "url": "http://proxy.test:3128",
                "noProxy": "localhost",
                "caInfo": "/etc/ca.pem",
            } })
        );
        must(
            call_raw(
                &rig,
                "proxy.set",
                json!({ "settings": { "url": "http://proxy.test:3128" } }),
            )
            .await,
        );
        must(call_raw(&rig, "proxy.set", json!({ "settings": null })).await);
        let args: Vec<Value> = rig
            .fake
            .calls_to("proxy.configure")
            .into_iter()
            .map(|c| c.args[0].clone())
            .collect();
        assert_eq!(
            args,
            [json!({ "url": "http://proxy.test:3128" }), Value::Null]
        );
        rig
    });
}

#[test]
fn proxy_set_surfaces_the_service_validation_error() {
    unit(async |_, rig| {
        rig.fake
            .script_proxy_configure(|| Err(app_error(ErrorCode::InvalidArgument, "bad")));
        assert_eq!(
            code(
                call_raw(
                    &rig,
                    "proxy.set",
                    json!({ "settings": { "url": "http://u:p@h" } })
                )
                .await
            ),
            "InvalidArgument"
        );
        rig
    });
}

#[test]
fn proxy_get_redacts_credentials_in_the_url() {
    unit(async |_, rig| {
        rig.fake.script_proxy_current(|| {
            Some(ProxySettings {
                url: Some("http://me:proxypass99@proxy.test:3128".into()),
                ..ProxySettings::default()
            })
        });
        let r = must(call_raw(&rig, "proxy.get", json!({})).await);
        assert!(!json_text(&r).contains("proxypass99"));
        rig
    });
}

#[test]
fn proxy_read_config_and_proxy_write_config_map_scope_and_values() {
    unit(async |_, rig| {
        assert_eq!(
            must(call(&rig, "proxy.readConfig", json!({})).await),
            json!({ "proxy": null, "caInfo": null })
        );
        must(
            call(
                &rig,
                "proxy.writeConfig",
                json!({ "proxy": "http://p.test:8080", "caInfo": null, "scope": "local" }),
            )
            .await,
        );
        let args = &rig.fake.calls_to("proxy.write")[0].args;
        assert_eq!(
            args[1],
            json!({ "proxy": "http://p.test:8080", "caInfo": null })
        );
        assert_eq!(args[2], json!("local"));
        assert_eq!(
            code(call(&rig, "proxy.writeConfig", json!({ "scope": "system" })).await),
            "InvalidArgument"
        );
        rig
    });
}

#[test]
fn lfs_status_track_and_untrack() {
    unit(async |_, rig| {
        assert_eq!(
            must(call(&rig, "lfs.status", json!({})).await),
            json!({ "installed": true, "tracked": false, "patterns": [] })
        );
        assert_eq!(
            must(call(&rig, "lfs.track", json!({ "patterns": ["*.psd"] })).await),
            json!({ "added": ["*.psd"] })
        );
        assert_eq!(
            must(call(&rig, "lfs.untrack", json!({ "patterns": ["*.psd"] })).await),
            json!({ "removed": ["*.psd"] })
        );
        assert_eq!(rig.fake.calls_to("lfs.track")[0].args[1], json!(["*.psd"]));
        assert_eq!(
            code(call(&rig, "lfs.track", json!({ "patterns": [] })).await),
            "InvalidArgument"
        );
        assert_eq!(
            code(call(&rig, "lfs.track", json!({ "patterns": ["a\nb"] })).await),
            "InvalidArgument"
        );
        rig
    });
}

// --- lifecycle -------------------------------------------------------------------------------

#[test]
fn releases_every_service_subscription_when_the_server_is_disposed() {
    unit(async |_, rig| {
        assert!(!rig.fake.credentials.events.is_empty());
        assert!(!rig.fake.auto_fetch_events.is_empty());
        rig.server.dispose().await;
        assert!(rig.fake.credentials.events.is_empty());
        assert!(rig.fake.auto_fetch_events.is_empty());
        rig
    });
}

// --- the run-time half of api-remote.type.test.ts --------------------------------------------

#[test]
fn every_remote_command_kind_maps_to_a_method_of_the_table() {
    let kinds: Vec<&str> = REMOTE_COMMAND_KIND_METHODS
        .iter()
        .map(|(k, _)| *k)
        .collect();
    assert_eq!(kinds, REMOTE_COMMAND_KINDS);
    for (_, method) in REMOTE_COMMAND_KIND_METHODS {
        assert!(REMOTE_METHOD_NAMES.contains(&method), "{method}");
    }
}

/// Sessions that know no repository (TS `sessions: { get: () => undefined }`).
struct NoSessions;

impl RemoteSessions for NoSessions {
    fn get(
        &self,
        _id: &gitaverse_domain::RepoId,
    ) -> Option<Arc<gitaverse_application::RepositorySession>> {
        None
    }
}

#[test]
fn the_group_registers_a_handler_for_every_schema_and_an_event_schema_for_every_event() {
    let clock = FakeClock::new();
    let fake = Arc::new(FakeRemoteServices::new(Arc::new(clock.clone())));
    let group = remote_methods(RemoteDeps {
        services: fake,
        sessions: Arc::new(NoSessions),
        clock: Arc::new(clock),
    });
    assert_eq!(group.name(), "remote");
    assert_eq!(group.method_names(), REMOTE_METHOD_NAMES);
    assert_eq!(group.event_names(), REMOTE_EVENT_NAMES);
}
