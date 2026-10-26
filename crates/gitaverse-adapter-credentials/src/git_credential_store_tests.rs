//! Port of `git-credential-store.test.ts`.

use std::path::Path;
use std::time::Duration;

use futures_lite::future::{self, yield_now};
use gitaverse_kernel::{CancellationToken, DetailValue, Secret};
use gitaverse_ports::{KillMode, Platform, ProcessSpec, ProcessStdin};
use gitaverse_testing::process::{
    ArgvMatcher, ControllableProcessSpawner, FakeProcessSpawner, RecordedSpawn,
};
use gitaverse_testing::{
    DocumentStoreOp, FakeClock, FakeEnv, FakeEnvOptions, InMemoryDocumentStore,
};
use serde_json::json;

use super::*;
use crate::remembered_hosts::REMEMBERED_HOSTS_DOCUMENT;

fn is_verb(verb: &'static str) -> ArgvMatcher {
    ArgvMatcher::predicate(move |s: &ProcessSpec| s.args.get(1).map(String::as_str) == Some(verb))
}

fn any() -> ArgvMatcher {
    ArgvMatcher::predicate(|_| true)
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn cancelled_opts() -> CallOptions {
    let token = CancellationToken::new();
    token.cancel();
    CallOptions::with_cancel(token)
}

fn stdin_text(call: &RecordedSpawn) -> String {
    String::from_utf8(call.stdin()).unwrap()
}

fn env_with(platform: Platform, vars: &[(&str, &str)]) -> FakeEnv {
    FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        vars: vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect(),
        ..FakeEnvOptions::default()
    })
}

struct Ctx {
    spawner: FakeProcessSpawner,
    documents: Arc<InMemoryDocumentStore>,
    store: GitCredentialStore,
}

fn setup_with(vars: &[(&str, &str)], opts: GitCredentialStoreOptions) -> Ctx {
    let spawner = FakeProcessSpawner::new();
    let documents = Arc::new(InMemoryDocumentStore::new());
    let mut all = vec![("PATH", "/usr/bin"), ("HOME", "/home/test")];
    all.extend_from_slice(vars);
    let store = GitCredentialStore::new(
        GitCredentialStoreDeps {
            spawner: Arc::new(spawner.clone()),
            env: Arc::new(env_with(Platform::Linux, &all)),
            documents: documents.clone(),
            clock: None,
        },
        opts,
    );
    Ctx {
        spawner,
        documents,
        store,
    }
}

fn setup() -> Ctx {
    setup_with(&[], GitCredentialStoreOptions::default())
}

fn ann() -> GitCredential {
    GitCredential {
        protocol: "https".to_owned(),
        host: "example.org".to_owned(),
        username: Some("ann".to_owned()),
        password: Some(Secret::new("hunter2-pw")),
        ..GitCredential::default()
    }
}

fn host_only(host: &str) -> GitCredential {
    GitCredential {
        protocol: "https".to_owned(),
        host: host.to_owned(),
        ..GitCredential::default()
    }
}

fn code(e: &AppError) -> ErrorCode {
    e.code()
}

// --- fill --------------------------------------------------------------------------------

#[test]
fn frames_the_request_on_stdin_and_parses_the_answer() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(is_verb("fill")).stdout(
            "protocol=https\nhost=example.org\npath=acme/r.git\nusername=ann\npassword=s3cret-fill-pw\n",
        );
        let c = ctx
            .store
            .fill("https://example.org/acme/r.git", &none())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(c.username.as_deref(), Some("ann"));
        assert_eq!(
            c.password.as_ref().map(Secret::expose),
            Some("s3cret-fill-pw")
        );
        assert_eq!(c.host, "example.org");
        let call = &ctx.spawner.calls()[0];
        assert_eq!(call.spec.executable, PathBuf::from("git"));
        assert_eq!(call.args(), ["credential", "fill"]);
        assert_eq!(
            stdin_text(call),
            "protocol=https\nhost=example.org\npath=acme/r.git\n\n"
        );
    });
}

#[test]
fn the_child_environment_never_prompts_is_deterministic_and_keeps_the_allowlisted_host_environment()
{
    smol::block_on(async {
        let ctx = setup_with(
            &[
                ("GIT_TERMINAL_PROMPT", "1"),
                ("LC_ALL", "de_DE"),
                ("GIT_SSH_COMMAND", "ssh -i k"),
                ("GIT_ASKPASS", "/usr/bin/ksshaskpass"),
                ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/bus"),
                ("HTTPS_PROXY", "http://proxy.example:3128"),
            ],
            GitCredentialStoreOptions::default(),
        );
        ctx.spawner
            .on(is_verb("fill"))
            .stdout("password=pw-long-enough\n");
        ctx.store
            .fill("https://example.org/", &none())
            .await
            .unwrap();
        let expected: BTreeMap<String, String> = [
            ("PATH", "/usr/bin"),
            ("HOME", "/home/test"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("LC_ALL", "C"),
            ("GIT_SSH_COMMAND", "ssh -i k"),
            ("GIT_ASKPASS", "/usr/bin/ksshaskpass"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/bus"),
            ("HTTPS_PROXY", "http://proxy.example:3128"),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        assert_eq!(ctx.spawner.calls()[0].spec.env, expected);
    });
}

#[test]
fn variables_that_redirect_git_or_leak_through_traces_are_never_inherited_adr_0002_allowlist() {
    smol::block_on(async {
        let ctx = setup_with(
            &[
                ("GIT_DIR", "/elsewhere/.git"),
                ("GIT_WORK_TREE", "/elsewhere"),
                ("GIT_CONFIG_PARAMETERS", "'credential.helper'='!evil'"),
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "credential.helper"),
                ("GIT_CONFIG_VALUE_0", "!evil"),
                ("GIT_CONFIG_GLOBAL", "/elsewhere/gitconfig"),
                ("GIT_EXEC_PATH", "/elsewhere/libexec"),
                ("GIT_TRACE", "1"),
                ("GIT_TRACE_CURL", "/tmp/trace"),
                ("UNRELATED", "x"),
                ("TMPDIR", "bad\0value"),
            ],
            GitCredentialStoreOptions::default(),
        );
        ctx.spawner
            .on(is_verb("fill"))
            .stdout("password=pw-long-enough\n");
        ctx.store
            .fill("https://example.org/", &none())
            .await
            .unwrap();
        let keys: Vec<String> = ctx.spawner.calls()[0].spec.env.keys().cloned().collect();
        assert_eq!(keys, ["GIT_TERMINAL_PROMPT", "HOME", "LC_ALL", "PATH"]);
    });
}

#[test]
fn explicit_extras_replace_inherited_variables_but_never_the_pinned_ones() {
    smol::block_on(async {
        let extras: BTreeMap<String, String> = [
            ("GIT_ASKPASS", "/bridge/askpass"),
            ("GIT_TERMINAL_PROMPT", "1"),
            ("LC_ALL", "de_DE"),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        let ctx = setup_with(
            &[("GIT_ASKPASS", "/usr/bin/ksshaskpass")],
            GitCredentialStoreOptions {
                env: extras,
                ..GitCredentialStoreOptions::default()
            },
        );
        ctx.spawner
            .on(is_verb("fill"))
            .stdout("password=pw-long-enough\n");
        ctx.store
            .fill("https://example.org/", &none())
            .await
            .unwrap();
        let env = &ctx.spawner.calls()[0].spec.env;
        assert_eq!(env["GIT_ASKPASS"], "/bridge/askpass");
        assert_eq!(env["GIT_TERMINAL_PROMPT"], "0");
        assert_eq!(env["LC_ALL"], "C");
    });
}

#[test]
fn caller_env_wins_askpass_bridge_cwd_and_program_are_honoured() {
    smol::block_on(async {
        let ctx = setup_with(
            &[],
            GitCredentialStoreOptions {
                env: [("GIT_ASKPASS".to_owned(), "/bridge/askpass".to_owned())].into(),
                cwd: Some(PathBuf::from("/repo")),
                program: Some("/opt/git".to_owned()),
            },
        );
        ctx.spawner
            .on(is_verb("fill"))
            .stdout("password=pw-long-enough\n");
        ctx.store
            .fill("https://example.org/", &none())
            .await
            .unwrap();
        let spec = &ctx.spawner.calls()[0].spec;
        assert_eq!(spec.env["GIT_ASKPASS"], "/bridge/askpass");
        assert_eq!(spec.cwd.as_deref(), Some(Path::new("/repo")));
        assert_eq!(spec.executable, PathBuf::from("/opt/git"));
    });
}

#[test]
fn on_windows_an_inherited_variable_of_another_casing_is_replaced_not_duplicated() {
    smol::block_on(async {
        let spawner = FakeProcessSpawner::new();
        spawner
            .on(is_verb("fill"))
            .stdout("password=pw-long-enough\n");
        let env = env_with(
            Platform::Win32,
            &[
                ("git_terminal_prompt", "1"),
                ("Path", "C:\\x"),
                ("git_dir", "C:\\elsewhere"),
                ("Https_Proxy", "p"),
            ],
        );
        let store = GitCredentialStore::new(
            GitCredentialStoreDeps {
                spawner: Arc::new(spawner.clone()),
                env: Arc::new(env),
                documents: Arc::new(InMemoryDocumentStore::new()),
                clock: None,
            },
            GitCredentialStoreOptions::default(),
        );
        store.fill("https://example.org/", &none()).await.unwrap();
        let sent = spawner.calls()[0].spec.env.clone();
        let prompts: Vec<&String> = sent
            .keys()
            .filter(|k| k.to_lowercase() == "git_terminal_prompt")
            .collect();
        assert_eq!(prompts, ["GIT_TERMINAL_PROMPT"]);
        assert_eq!(sent["Path"], "C:\\x");
        assert_eq!(sent["Https_Proxy"], "p");
        assert!(!sent.keys().any(|k| k.to_uppercase() == "GIT_DIR"));
    });
}

#[test]
fn maps_terminal_prompts_disabled_to_ok_none() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner
            .on(is_verb("fill"))
            .stderr("fatal: could not read Username for 'https://example.org': terminal prompts disabled\n")
            .exit(128);
        assert_eq!(
            ctx.store
                .fill("https://example.org/", &none())
                .await
                .unwrap(),
            None
        );
    });
}

#[test]
fn maps_an_empty_answer_askpass_said_nothing_to_ok_none() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner
            .on(is_verb("fill"))
            .stdout("protocol=https\nhost=example.org\nusername=\npassword=\n");
        assert_eq!(
            ctx.store
                .fill("https://example.org/", &none())
                .await
                .unwrap(),
            None
        );
    });
}

#[test]
fn other_failures_are_io_with_exit_code_and_redacted_stderr_tail() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner
            .on(is_verb("fill"))
            .stderr("helper crashed: token=abc123 https://u:pass1234@h/x\n")
            .exit(3);
        let e = ctx
            .store
            .fill("https://example.org/", &none())
            .await
            .unwrap_err();
        assert_eq!(code(&e), ErrorCode::Io);
        assert_eq!(e.details().exit_code(), Some(3));
        assert!(
            !serde_json::to_string(e.details())
                .unwrap()
                .contains("pass1234")
        );
    });
}

#[test]
fn a_signal_death_is_io_not_none() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(is_verb("fill")).signal("SIGSEGV");
        let e = ctx
            .store
            .fill("https://example.org/", &none())
            .await
            .unwrap_err();
        assert_eq!(code(&e), ErrorCode::Io);
        assert_eq!(
            e.details().get("signal").and_then(DetailValue::as_str),
            Some("SIGSEGV")
        );
    });
}

#[test]
fn a_missing_git_is_not_found() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(any()).spawn_error(ErrorCode::NotFound);
        let e = ctx
            .store
            .fill("https://example.org/", &none())
            .await
            .unwrap_err();
        assert_eq!(code(&e), ErrorCode::NotFound);
    });
}

#[test]
fn another_spawn_failure_is_io() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(any()).spawn_error(ErrorCode::Io);
        let e = ctx
            .store
            .fill("https://example.org/", &none())
            .await
            .unwrap_err();
        assert_eq!(code(&e), ErrorCode::Io);
        assert_eq!(e.message().key, "error.credentials.spawn");
    });
}

#[test]
fn rejects_a_bad_url_without_spawning() {
    smol::block_on(async {
        let ctx = setup();
        let e = ctx.store.fill("nope", &none()).await.unwrap_err();
        assert_eq!(code(&e), ErrorCode::InvalidArgument);
        assert!(ctx.spawner.calls().is_empty());
    });
}

#[test]
fn a_url_with_embedded_credentials_is_passed_as_attributes_not_argv() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner
            .on(is_verb("fill"))
            .stdout("password=pw-long-enough\n");
        ctx.store
            .fill("https://ann:hunter2-pw@example.org/x", &none())
            .await
            .unwrap();
        let call = &ctx.spawner.calls()[0];
        assert!(!call.args().join(" ").contains("hunter2"));
        assert!(stdin_text(call).contains("password=hunter2-pw\n"));
    });
}

#[test]
fn cancellation_aborted_before_start() {
    smol::block_on(async {
        let ctx = setup();
        let e = ctx
            .store
            .fill("https://example.org/", &cancelled_opts())
            .await
            .unwrap_err();
        assert_eq!(code(&e), ErrorCode::Cancelled);
        assert!(ctx.spawner.calls().is_empty());
    });
}

#[test]
fn cancellation_killing_a_hanging_helper_returns_cancelled() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(is_verb("fill")).hang();
        let token = CancellationToken::new();
        let opts = CallOptions::with_cancel(token.clone());
        let (result, ()) = future::zip(ctx.store.fill("https://example.org/", &opts), async {
            yield_now().await;
            token.cancel();
        })
        .await;
        assert_eq!(code(&result.unwrap_err()), ErrorCode::Cancelled);
        assert_eq!(ctx.spawner.calls()[0].killed(), Some(KillMode::Tree));
    });
}

#[test]
fn a_timeout_with_a_clock_fails_with_timeout() {
    smol::block_on(async {
        let clock = FakeClock::new();
        let spawner = FakeProcessSpawner::with_clock(Arc::new(clock.clone()));
        spawner.on(is_verb("fill")).hang();
        let store = GitCredentialStore::new(
            GitCredentialStoreDeps {
                spawner: Arc::new(spawner),
                env: Arc::new(FakeEnv::new()),
                documents: Arc::new(InMemoryDocumentStore::new()),
                clock: Some(Arc::new(clock.clone())),
            },
            GitCredentialStoreOptions::default(),
        );
        let opts = CallOptions {
            timeout: Some(Duration::from_millis(5000)),
            ..CallOptions::default()
        };
        let (result, ()) = future::zip(store.fill("https://example.org/", &opts), async {
            yield_now().await;
            clock.advance(Duration::from_millis(5001));
        })
        .await;
        assert_eq!(code(&result.unwrap_err()), ErrorCode::Timeout);
    });
}

#[test]
fn survives_output_bigger_than_the_capture_limit() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner
            .on(is_verb("fill"))
            .stdout("x".repeat(9 * 1024 * 1024));
        let e = ctx
            .store
            .fill("https://example.org/", &none())
            .await
            .unwrap_err();
        assert_eq!(code(&e), ErrorCode::Io);
    });
}

#[test]
fn a_stderr_above_the_capture_limit_is_dropped_and_the_call_goes_on() {
    // Rust only (PARITY.md deviation): stderr past 256 KiB becomes empty and the result
    // stands. TS did the same for a single over-long chunk, but threw a `RangeError` (reported
    // as `error.credentials.failed`) once earlier chunks had been kept.
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner
            .on(is_verb("fill"))
            .stderr("e".repeat(300 * 1024))
            .stdout("username=u\npassword=pw-long-enough\n");
        let filled = ctx
            .store
            .fill("https://example.org/", &none())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(filled.username.as_deref(), Some("u"));
    });
}

#[test]
fn handles_a_huge_password_1_mib() {
    smol::block_on(async {
        let ctx = setup();
        let pw = "p".repeat(1024 * 1024);
        ctx.spawner
            .on(is_verb("fill"))
            .stdout(format!("username=u\npassword={pw}\n"));
        let c = ctx
            .store
            .fill("https://example.org/", &none())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(c.password.map(|p| p.expose().len()), Some(pw.len()));
    });
}

// --- approve and reject ------------------------------------------------------------------

#[test]
fn approve_frames_the_credential_keeps_the_secret_out_of_argv_and_remembers_the_host() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(is_verb("approve"));
        let with_path = GitCredential {
            path: Some("a/b".to_owned()),
            ..ann()
        };
        ctx.store.approve(&with_path, &none()).await.unwrap();
        let call = &ctx.spawner.calls()[0];
        assert_eq!(call.args(), ["credential", "approve"]);
        assert!(!call.args().join(" ").contains("hunter2-pw"));
        assert!(!call.spec.env.values().any(|v| v.contains("hunter2-pw")));
        assert_eq!(
            stdin_text(call),
            "protocol=https\nhost=example.org\npath=a/b\nusername=ann\npassword=hunter2-pw\n\n"
        );
        let doc = ctx
            .documents
            .read(REMEMBERED_HOSTS_DOCUMENT, &none())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            doc.doc,
            json!({
                "version": 1,
                "entries": [{ "protocol": "https", "host": "example.org", "path": "a/b", "username": "ann" }]
            })
        );
        assert!(!doc.doc.to_string().contains("hunter2"));
    });
}

#[test]
fn approve_with_missing_parts_or_injection_never_spawns() {
    smol::block_on(async {
        let ctx = setup();
        let no_password = GitCredential {
            username: Some("a".to_owned()),
            ..host_only("h")
        };
        let no_username = GitCredential {
            password: Some(Secret::new("pw-long-enough")),
            ..host_only("h")
        };
        let injected = GitCredential {
            username: Some("a\nhost=evil".to_owned()),
            ..ann()
        };
        for cred in [no_password, no_username, injected] {
            let e = ctx.store.approve(&cred, &none()).await.unwrap_err();
            assert_eq!(code(&e), ErrorCode::InvalidArgument);
        }
        assert!(ctx.spawner.calls().is_empty());
    });
}

#[test]
fn a_failing_helper_makes_approve_fail_and_nothing_is_remembered() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(is_verb("approve")).stderr("boom").exit(1);
        let e = ctx.store.approve(&ann(), &none()).await.unwrap_err();
        assert_eq!(code(&e), ErrorCode::Io);
        assert_eq!(ctx.documents.version(REMEMBERED_HOSTS_DOCUMENT), None);
    });
}

#[test]
fn failing_to_persist_the_remembered_list_is_reported() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(is_verb("approve"));
        ctx.documents
            .fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        let e = ctx.store.approve(&ann(), &none()).await.unwrap_err();
        assert_eq!(code(&e), ErrorCode::Io);
    });
}

#[test]
fn reject_sends_what_it_was_given_and_drops_the_matching_remembered_entry_only() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(is_verb("approve")).times(3);
        ctx.store.approve(&ann(), &none()).await.unwrap();
        let bob = GitCredential {
            username: Some("bob".to_owned()),
            ..ann()
        };
        ctx.store.approve(&bob, &none()).await.unwrap();
        let other = GitCredential {
            host: "other.org".to_owned(),
            ..ann()
        };
        ctx.store.approve(&other, &none()).await.unwrap();
        ctx.spawner.on(is_verb("reject"));
        let target = GitCredential {
            username: Some("ann".to_owned()),
            ..host_only("example.org")
        };
        ctx.store.reject(&target, &none()).await.unwrap();
        let call = &ctx.spawner.calls()[3];
        assert_eq!(call.args(), ["credential", "reject"]);
        assert_eq!(
            stdin_text(call),
            "protocol=https\nhost=example.org\nusername=ann\n\n"
        );
        let list = ctx.store.remembered_hosts().list(&none()).await.unwrap();
        let names: Vec<String> = list
            .iter()
            .map(|e| format!("{}/{}", e.host, e.username.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(names, ["example.org/bob", "other.org/ann"]);
        assert_eq!(ctx.documents.version(REMEMBERED_HOSTS_DOCUMENT), Some(4));
    });
}

#[test]
fn reject_without_username_forgets_every_remembered_account_of_the_host() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(is_verb("approve")).times(2);
        ctx.store.approve(&ann(), &none()).await.unwrap();
        let bob = GitCredential {
            username: Some("bob".to_owned()),
            ..ann()
        };
        ctx.store.approve(&bob, &none()).await.unwrap();
        ctx.spawner.on(is_verb("reject"));
        ctx.store
            .reject(&host_only("example.org"), &none())
            .await
            .unwrap();
        assert_eq!(
            ctx.store.remembered_hosts().list(&none()).await.unwrap(),
            []
        );
    });
}

#[test]
fn a_failing_reject_keeps_the_entry() {
    smol::block_on(async {
        let ctx = setup();
        ctx.spawner.on(is_verb("approve"));
        ctx.store.approve(&ann(), &none()).await.unwrap();
        ctx.spawner.on(is_verb("reject")).exit(1);
        let e = ctx
            .store
            .reject(&host_only("example.org"), &none())
            .await
            .unwrap_err();
        assert_eq!(code(&e), ErrorCode::Io);
        assert_eq!(
            ctx.store
                .remembered_hosts()
                .list(&none())
                .await
                .unwrap()
                .len(),
            1
        );
    });
}

fn controllable_store(spawner: &ControllableProcessSpawner) -> GitCredentialStore {
    GitCredentialStore::new(
        GitCredentialStoreDeps {
            spawner: Arc::new(spawner.clone()),
            env: Arc::new(FakeEnv::new()),
            documents: Arc::new(InMemoryDocumentStore::new()),
            clock: None,
        },
        GitCredentialStoreOptions::default(),
    )
}

async fn settle() {
    for _ in 0..32 {
        yield_now().await;
    }
}

#[test]
fn an_approve_cancelled_while_git_runs_still_remembers_the_host_git_may_have_stored_it() {
    smol::block_on(async {
        let spawner = ControllableProcessSpawner::new();
        let store = controllable_store(&spawner);
        let token = CancellationToken::new();
        let opts = CallOptions::with_cancel(token.clone());
        let (result, ()) = future::zip(store.approve(&ann(), &opts), async {
            let child = spawner.next().await;
            child.exit(0);
            token.cancel();
        })
        .await;
        assert_eq!(code(&result.unwrap_err()), ErrorCode::Cancelled);
        assert_eq!(
            store.remembered_hosts().list(&none()).await.unwrap(),
            [RememberedHost {
                username: Some("ann".to_owned()),
                ..RememberedHost::new("https", "example.org")
            }]
        );
    });
}

#[test]
fn operations_are_serialised_the_second_spawn_starts_after_the_first_exits() {
    smol::block_on(async {
        let spawner = ControllableProcessSpawner::new();
        let store = controllable_store(&spawner);
        let bob = GitCredential {
            username: Some("bob".to_owned()),
            ..ann()
        };
        let (ann_cred, opts) = (ann(), none());
        let driver = async {
            settle().await;
            assert_eq!(spawner.running().len(), 1);
            spawner.running()[0].exit(0);
            settle().await;
            assert_eq!(spawner.running().len(), 1);
            spawner.running()[0].exit(0);
        };
        let ((first, second), ()) = future::zip(
            future::zip(store.approve(&ann_cred, &opts), store.approve(&bob, &opts)),
            driver,
        )
        .await;
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(spawner.processes().len(), 2);
    });
}

// --- forgetAll ---------------------------------------------------------------------------

async fn seeded(n: usize) -> Ctx {
    let ctx = setup();
    ctx.spawner.on(is_verb("approve")).times(n);
    for i in 0..n {
        let cred = GitCredential {
            host: format!("h{i}.org"),
            ..ann()
        };
        ctx.store.approve(&cred, &none()).await.unwrap();
    }
    ctx
}

#[test]
fn rejects_every_remembered_credential_with_host_and_user_but_no_password_and_empties_the_list() {
    smol::block_on(async {
        let ctx = seeded(3).await;
        ctx.spawner.on(is_verb("reject")).times(3);
        ctx.store.forget_all(&none()).await.unwrap();
        let rejects: Vec<RecordedSpawn> = ctx
            .spawner
            .calls()
            .into_iter()
            .filter(|c| c.args()[1] == "reject")
            .collect();
        assert_eq!(rejects.len(), 3);
        for (i, c) in rejects.iter().enumerate() {
            assert_eq!(
                stdin_text(c),
                format!("protocol=https\nhost=h{i}.org\nusername=ann\n\n")
            );
            assert!(matches!(c.spec.stdin, ProcessStdin::Bytes(_)));
        }
        assert_eq!(
            ctx.store.remembered_hosts().list(&none()).await.unwrap(),
            []
        );
    });
}

#[test]
fn is_a_no_op_without_remembered_hosts() {
    smol::block_on(async {
        let ctx = setup();
        ctx.store.forget_all(&none()).await.unwrap();
        assert!(ctx.spawner.calls().is_empty());
    });
}

#[test]
fn partial_failure_keeps_the_failed_entries_removes_the_rest_and_names_the_hosts() {
    smol::block_on(async {
        let ctx = seeded(3).await;
        ctx.spawner.on(is_verb("reject")).times(1);
        ctx.spawner.on(is_verb("reject")).exit(1).stderr("nope");
        ctx.spawner.on(is_verb("reject")).times(1);
        let e = ctx.store.forget_all(&none()).await.unwrap_err();
        assert_eq!(code(&e), ErrorCode::Io);
        assert_eq!(
            e.details().get("hosts"),
            Some(&DetailValue::from(vec!["https://h1.org".to_owned()]))
        );
        let hosts: Vec<String> = ctx
            .store
            .remembered_hosts()
            .list(&none())
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.host)
            .collect();
        assert_eq!(hosts, ["h1.org"]);
        ctx.spawner.on(is_verb("reject"));
        ctx.store.forget_all(&none()).await.unwrap();
        assert_eq!(
            ctx.store.remembered_hosts().list(&none()).await.unwrap(),
            []
        );
    });
}

#[test]
fn cancellation_between_entries_stops_keeps_the_remainder_and_reports_cancelled() {
    smol::block_on(async {
        let ctx = seeded(3).await;
        let token = CancellationToken::new();
        ctx.spawner.on(is_verb("reject")).times(1);
        let opts = CallOptions::with_cancel(token.clone());
        let wrapped = ctx.store.forget_all(&opts);
        // TS aborted right after the call, before its queued task ran.
        token.cancel();
        assert_eq!(code(&wrapped.await.unwrap_err()), ErrorCode::Cancelled);
        assert_ne!(
            ctx.store.remembered_hosts().list(&none()).await.unwrap(),
            []
        );
    });
}

#[test]
fn cancellation_after_the_first_entry_removes_it_and_keeps_the_others() {
    // Rust-only: cancellation while the loop runs (TS cancelled before it started).
    smol::block_on(async {
        let spawner = ControllableProcessSpawner::new();
        let store = controllable_store(&spawner);
        for i in 0..3 {
            store
                .remembered_hosts()
                .add(
                    &RememberedHost {
                        username: Some("ann".to_owned()),
                        ..RememberedHost::new("https", format!("h{i}.org"))
                    },
                    &none(),
                )
                .await
                .unwrap();
        }
        let token = CancellationToken::new();
        let opts = CallOptions::with_cancel(token.clone());
        let (result, ()) = future::zip(store.forget_all(&opts), async {
            spawner.next().await.exit(0);
            // The second reject is running: cancel it.
            let second = spawner.next().await;
            token.cancel();
            assert_eq!(second.killed().await, KillMode::Tree);
        })
        .await;
        assert_eq!(code(&result.unwrap_err()), ErrorCode::Cancelled);
        let hosts: Vec<String> = store
            .remembered_hosts()
            .list(&none())
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.host)
            .collect();
        assert_eq!(hosts, ["h1.org", "h2.org"]);
        assert_eq!(spawner.processes().len(), 2);
    });
}

#[test]
fn a_spawn_error_mid_way_git_vanished_is_reported_with_the_host_and_keeps_the_list() {
    smol::block_on(async {
        let ctx = seeded(2).await;
        ctx.spawner
            .on(any())
            .spawn_error(ErrorCode::NotFound)
            .persist();
        let e = ctx.store.forget_all(&none()).await.unwrap_err();
        assert_eq!(code(&e), ErrorCode::Io);
        assert_eq!(
            ctx.store
                .remembered_hosts()
                .list(&none())
                .await
                .unwrap()
                .len(),
            2
        );
    });
}
