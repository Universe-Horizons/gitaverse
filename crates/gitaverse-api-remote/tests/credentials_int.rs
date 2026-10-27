//! Port of `src/credentials.int.test.ts`: the credential request flow through the API. git
//! talks smart HTTP to a local server (127.0.0.1, ephemeral port) that demands Basic
//! authentication with one obviously fake user/password pair; prompts travel through an askpass
//! bridge to `credential.requested` events and the test answers with the `credential.respond`
//! method, over both transports. Nothing leaves loopback.
//!
//! The askpass bridge is the test's script bridge (`support/askpass.rs`, Unix only), because
//! the engine's bridge is out of reach of the API crates' tests (rust-port-plan.md §3).

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, fixture repositories, a local HTTP server"
)]

#[path = "support/askpass.rs"]
mod askpass;
#[path = "support/http_server.rs"]
mod http_server;
mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use askpass::ScriptAskpass;
use gitaverse_api::{ApiCallOptions, ApiClient, ErrorDto, Method, NoParams, Payload, Spawner};
use gitaverse_api_remote::CredentialRequestDto;
use gitaverse_api_remote::events::CredentialRequested;
use gitaverse_api_remote::methods as m;
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RemoteOptions, RepoFixture};
use gitaverse_kernel::Release;
use gitaverse_ports::{AskpassKind, AskpassStarterPort, CloneKind};
use gitaverse_testing::{EventuallyOptions, RecordingLogger, eventually};
use http_server::{HttpGitServer, start_http_git_server};
use serde_json::{Value, json};
use support::rig::{RemoteRig, RemoteRigOptions, TRANSPORT_KINDS, TransportKind, boot_remote};
use support::{Rt, code, must, run};

const USER: &str = "tester";
const PASSWORD: &str = "fake-token-not-a-secret";

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn p<M: Method>(v: Value) -> M::Params {
    serde_json::from_value(v).unwrap_or_else(|e| panic!("{}: bad test parameters: {e}", M::NAME))
}

async fn call<M: Method>(r: &RemoteRig, params: Value) -> Result<M::Result, ErrorDto> {
    r.client.call::<M>(p::<M>(params), &o()).await
}

/// How the test answers a prompt: `None` leaves it waiting, `Some(Value::Null)` declines.
type Answer = Box<dyn Fn(&CredentialRequestDto) -> Option<Value> + Send + Sync>;

struct Setup {
    r: RemoteRig,
    server: HttpGitServer,
    url: String,
    prompts: Arc<Mutex<Vec<CredentialRequestDto>>>,
    answer: Arc<Mutex<Answer>>,
    _subscription: Release,
}

impl Setup {
    /// Answers every prompt through `credential.respond`.
    fn answer_with(
        &self,
        f: impl Fn(&CredentialRequestDto) -> Option<Value> + Send + Sync + 'static,
    ) {
        *self.answer.lock().unwrap() = Box::new(f);
    }

    fn prompts(&self) -> Vec<CredentialRequestDto> {
        self.prompts.lock().unwrap().clone()
    }

    fn outcomes(&self) -> Vec<String> {
        self.r
            .events()
            .into_iter()
            .filter(|(n, _)| n == "credential.resolved")
            .map(|(_, p)| p["outcome"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// Answers prompts from the client's event callback: the call runs on its own task (a call
/// dropped before it resolves would be cancelled).
fn responder(
    client: &ApiClient,
    spawn: &Spawner,
    prompts: &Arc<Mutex<Vec<CredentialRequestDto>>>,
    answer: &Arc<Mutex<Answer>>,
) -> Release {
    let (c, spawn, prompts, answer) = (
        client.clone(),
        Arc::clone(spawn),
        Arc::clone(prompts),
        Arc::clone(answer),
    );
    client.on::<CredentialRequested>(move |e| {
        prompts.lock().unwrap().push(e.clone());
        let reply = (answer.lock().unwrap())(e);
        if let Some(a) = reply {
            let call = c.call_payload(
                "credential.respond",
                Payload::Json(json!({ "requestId": e.request_id, "answer": a })),
                &ApiCallOptions::default(),
            );
            spawn(Box::pin(async move {
                drop(call.await);
            }));
        }
    })
}

async fn setup(
    rt: &Rt,
    env: &IsolatedGitEnv,
    kind: TransportKind,
    credential_timeout: Option<Duration>,
) -> Setup {
    let askpass = Arc::new(ScriptAskpass::new(&env.root().join("askpass")));
    let r = boot_remote(
        rt,
        RepoFixture::in_env(env)
            .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
            .remote("origin", RemoteOptions::default()),
        kind,
        RemoteRigOptions {
            credential_timeout,
            askpass: Some(askpass as Arc<dyn AskpassStarterPort>),
            ..RemoteRigOptions::default()
        },
    )
    .await;
    let bare = r.bare();
    let server = start_http_git_server(
        env.git_program(),
        bare.parent().unwrap(),
        env.env(),
        USER,
        PASSWORD,
    );
    let url = format!(
        "{}/{}",
        server.url,
        bare.file_name().unwrap().to_string_lossy()
    );
    r.git(&["remote", "set-url", "origin", &url], None);
    let prompts: Arc<Mutex<Vec<CredentialRequestDto>>> = Arc::default();
    let answer: Arc<Mutex<Answer>> = Arc::new(Mutex::new(Box::new(|_| None)));
    let subscription = responder(&r.client, &rt.spawn, &prompts, &answer);
    Setup {
        r,
        server,
        url,
        prompts,
        answer,
        _subscription: subscription,
    }
}

/// Runs `test` on a fresh setup for every transport kind.
fn flows(credential_timeout: Option<Duration>, test: impl AsyncFn(&Rt, &Setup, TransportKind)) {
    let test = &test;
    for kind in TRANSPORT_KINDS {
        run(|rt| async move {
            let env = IsolatedGitEnv::new();
            let t = setup(&rt, &env, kind, credential_timeout).await;
            test(&rt, &t, kind).await;
            t.r.dispose().await;
        });
    }
}

fn login(_: &CredentialRequestDto) -> Option<Value> {
    Some(json!({ "username": USER, "password": PASSWORD }))
}

fn long() -> EventuallyOptions {
    EventuallyOptions {
        timeout: Duration::from_secs(10),
        ..EventuallyOptions::default()
    }
}

#[test]
#[ignore = "real-git"]
fn asks_once_per_host_user_name_and_password_in_one_answer_and_the_fetch_succeeds() {
    let logs = RecordingLogger::new();
    let _guard = logs.install();
    flows(None, async |_, t, _| {
        t.answer_with(login);
        let res = must(call::<m::FetchRun>(&t.r, json!({ "repoId": t.r.repo_id })).await);
        assert!(res.value.updates.is_empty());
        let prompts = t.prompts();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].kind, AskpassKind::Username);
        assert_eq!(prompts[0].operation, "fetch");
        assert_eq!(prompts[0].host.as_deref(), Some("127.0.0.1"));
        assert_eq!(prompts[0].repo_id.as_deref(), Some(t.r.repo_id.as_str()));
        assert!(t.server.requests().iter().any(|x| x.user.is_some()));
        // The secret never appears in what clients saw, nor in the logs.
        assert!(
            !serde_json::to_string(&t.r.events())
                .unwrap()
                .contains(PASSWORD)
        );
        assert!(
            !serde_json::to_string(&logs.records())
                .unwrap()
                .contains(PASSWORD)
        );
    });
}

#[test]
#[ignore = "real-git"]
fn a_wrong_password_fails_with_auth_failed_and_the_error_does_not_echo_it() {
    let logs = RecordingLogger::new();
    let _guard = logs.install();
    flows(None, async |_, t, _| {
        t.answer_with(|_| Some(json!({ "username": USER, "password": "fake-wrong-password" })));
        let res = call::<m::FetchRun>(&t.r, json!({ "repoId": t.r.repo_id })).await;
        let e = res.unwrap_err();
        assert_eq!(e.code.as_str(), "AuthFailed");
        assert!(
            !serde_json::to_string(&e)
                .unwrap()
                .contains("fake-wrong-password")
        );
        assert!(
            !serde_json::to_string(&logs.records())
                .unwrap()
                .contains("fake-wrong-password")
        );
    });
}

#[test]
#[ignore = "real-git"]
fn declining_fails_with_auth_failed_and_resolves_the_prompt_as_declined() {
    flows(None, async |_, t, _| {
        t.answer_with(|_| Some(Value::Null));
        assert_eq!(
            code(call::<m::FetchRun>(&t.r, json!({ "repoId": t.r.repo_id })).await),
            "AuthFailed"
        );
        eventually(|| !t.outcomes().is_empty(), long()).await;
        assert_eq!(t.outcomes()[0], "declined");
    });
}

#[test]
#[ignore = "real-git"]
fn an_unanswered_prompt_times_out_is_declined_and_the_fetch_fails() {
    flows(Some(Duration::from_millis(300)), async |_, t, _| {
        assert_eq!(
            code(call::<m::FetchRun>(&t.r, json!({ "repoId": t.r.repo_id })).await),
            "AuthFailed"
        );
        eventually(|| t.outcomes().contains(&"timedOut".to_owned()), long()).await;
        // A late answer to the expired request is NotFound.
        let id = t.prompts()[0].request_id.clone();
        assert_eq!(
            code(
                call::<m::CredentialRespond>(&t.r, json!({ "requestId": id, "answer": null }))
                    .await
            ),
            "NotFound"
        );
    });
}

#[test]
#[ignore = "real-git"]
fn cancelling_the_fetch_while_the_prompt_is_open_declines_the_prompt() {
    flows(None, async |_, t, _| {
        let pending = t.r.client.call::<m::FetchRun>(
            p::<m::FetchRun>(json!({ "repoId": t.r.repo_id })),
            &ApiCallOptions {
                request_id: Some("cancel-while-asking".into()),
                ..o()
            },
        );
        eventually(|| t.prompts().len() == 1, long()).await;
        t.r.client.cancel("cancel-while-asking");
        assert_eq!(code(pending.await), "Cancelled");
        eventually(|| t.outcomes().contains(&"cancelled".to_owned()), long()).await;
        let pending = must(
            t.r.client
                .call::<m::CredentialPending>(NoParams {}, &o())
                .await,
        );
        assert!(pending.requests.is_empty());
    });
}

#[test]
#[ignore = "real-git"]
fn remember_session_serves_later_operations_without_asking_forget_all_clears_it() {
    flows(None, async |_, t, _| {
        t.answer_with(|_| {
            Some(json!({ "username": USER, "password": PASSWORD, "remember": "session" }))
        });
        must(call::<m::FetchRun>(&t.r, json!({ "repoId": t.r.repo_id })).await);
        let asked = t.prompts().len();
        must(
            call::<m::RemoteRefs>(&t.r, json!({ "repoId": t.r.repo_id, "remote": "origin" })).await,
        );
        must(call::<m::FetchRun>(&t.r, json!({ "repoId": t.r.repo_id })).await);
        assert_eq!(t.prompts().len(), asked);
        let remembered = must(
            t.r.client
                .call::<m::CredentialRemembered>(NoParams {}, &o())
                .await,
        );
        assert_eq!(remembered.keys, ["host:127.0.0.1"]);
        must(
            t.r.client
                .call::<m::CredentialForgetAll>(NoParams {}, &o())
                .await,
        );
        let remembered = must(
            t.r.client
                .call::<m::CredentialRemembered>(NoParams {}, &o())
                .await,
        );
        assert!(remembered.keys.is_empty());
    });
}

#[test]
#[ignore = "real-git"]
fn clones_over_http_with_prompted_credentials_the_prompt_has_no_repository_every_connection_sees_it()
 {
    flows(None, async |_, t, kind| {
        t.answer_with(login);
        let dest = t.r.root().join(format!("http-clone-{kind:?}"));
        let res = must(
            call::<m::CloneRun>(
                &t.r,
                json!({ "url": t.url, "dest": dest.to_string_lossy() }),
            )
            .await,
        );
        assert_eq!(res.kinds, [CloneKind::Full]);
        assert_eq!(t.prompts()[0].operation, "clone");
        assert!(t.prompts()[0].repo_id.is_none());
        assert_eq!(
            t.r.git(&["rev-parse", "HEAD"], Some(&dest)),
            t.r.git(&["rev-parse", "HEAD"], None)
        );
    });
}

#[test]
#[ignore = "real-git"]
fn pushes_over_http_with_prompted_credentials() {
    flows(None, async |_, t, _| {
        t.answer_with(login);
        t.r.git(&["commit", "-q", "--allow-empty", "-m", "empty"], None);
        must(call::<m::PushRun>(&t.r, json!({ "repoId": t.r.repo_id })).await);
        assert_eq!(t.prompts()[0].operation, "push");
    });
}

#[test]
#[ignore = "real-git"]
fn remote_refs_by_url_asks_for_credentials_too() {
    flows(None, async |_, t, _| {
        t.answer_with(login);
        let res =
            must(call::<m::RemoteRefs>(&t.r, json!({ "remote": t.url, "heads": true })).await);
        assert!(res.refs.iter().any(|x| x.name == "refs/heads/main"));
        assert_eq!(t.prompts()[0].operation, "lsRemote");
    });
}
