//! Port of `remote/credentials.int.test.ts`: the credential request flow end to end. git
//! (fetch, clone, ls-remote, push) talks smart HTTP to a local server that demands Basic
//! authentication; prompts travel through the real askpass bridge to `credential.requested`
//! events and the test answers with `respond`. Only loopback, obviously fake credentials.
//!
//! The askpass bridge runs a helper program for git's prompts (`gitaverse-askpass`), which only
//! the tests of `gitaverse-git-remote` can locate (`CARGO_BIN_EXE_*`). This test binary is its
//! own helper instead: it is built without the libtest harness (`harness = false`), and `main`
//! runs `run_askpass_helper` when git starts it with `--gitaverse-askpass-helper`. Otherwise
//! `main` is a minimal test runner with libtest's conventions: `--list`, name filters, and the
//! tests count as `#[ignore = "real-git"]` (they run with `--ignored` or `--include-ignored`).

#![allow(
    clippy::needless_pass_by_value,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::exit,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "a test binary with its own runner: it prints like libtest, reads its arguments and \
              environment, and the tests touch fixture repositories with std::fs"
)]

#[path = "support/http_server.rs"]
mod http_server;

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_app_commands::RunOptions;
use gitaverse_app_remote::{
    CloneCallOptions, CredentialFlowEvent, CredentialOutcome, CredentialRequestEvent,
    CredentialResponse, FetchCallOptions, FetchRequest, LsRemoteRequest, PushRequest,
};
use gitaverse_application_testing::remote::{
    RemoteStack, RemoteStackOptions, open_remote_stack, other_clone,
};
use gitaverse_git_engine::remote::{
    AskpassBridge, AskpassBridgeDeps, AskpassRuntime, TaskSpawner, run_askpass_helper,
};
use gitaverse_git_fixtures::real_os::RealClock;
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RemoteOptions, RepoFixture};
use gitaverse_kernel::{CallOptions, ErrorCode, Release, Result, Secret};
use gitaverse_ports::{
    AskpassKind, AskpassStarterPort, CloneKind, CloneOptions, Platform, SecureRandomPort,
};
use gitaverse_testing::RecordingLogger;
use http_server::{HttpGitServer, start_http_git_server};

// libtest options that take a value as the next argument (not a name filter).
const WITH_VALUE: [&str; 6] = [
    "--test-threads",
    "--format",
    "--color",
    "--logfile",
    "--skip",
    "-Z",
];

const HELPER_FLAG: &str = "--gitaverse-askpass-helper";
const USER: &str = "tester";
const PASSWORD: &str = "fake-token-not-a-secret";

fn block<T>(fut: impl Future<Output = T>) -> T {
    futures_lite::future::block_on(fut)
}

/// Test randomness from the standard library's random keys (tests only).
struct TestRandom;

impl SecureRandomPort for TestRandom {
    fn bytes(&self, length: usize) -> Result<Vec<u8>> {
        use std::hash::{BuildHasher, Hasher, RandomState};
        let state = RandomState::new();
        Ok((0..length)
            .map(|i| {
                let mut h = state.build_hasher();
                h.write_usize(i);
                h.finish().to_le_bytes()[0]
            })
            .collect())
    }
}

fn host_platform() -> Platform {
    if cfg!(windows) {
        Platform::Win32
    } else if cfg!(target_os = "macos") {
        Platform::Darwin
    } else {
        Platform::Linux
    }
}

fn thread_spawner() -> TaskSpawner {
    Arc::new(|f| {
        std::thread::spawn(move || futures_lite::future::block_on(f));
    })
}

/// What the test answers to a prompt.
enum Reply {
    /// Leave the prompt waiting.
    Wait,
    /// Decline it (`respond(id, None)`).
    Decline,
    /// Answer it.
    Answer(CredentialResponse),
}

type Answer = Box<dyn Fn(&CredentialRequestEvent) -> Reply + Send + Sync>;

struct Setup {
    s: RemoteStack,
    server: HttpGitServer,
    url: String,
    prompts: Arc<Mutex<Vec<CredentialRequestEvent>>>,
    answer: Arc<Mutex<Answer>>,
    _subscription: Release,
    _bridge_dir: PathBuf,
    _env: IsolatedGitEnv,
}

impl Setup {
    /// Answers every prompt with `f(event)` (`None`: leave it waiting).
    fn answer_with(&self, f: impl Fn(&CredentialRequestEvent) -> Reply + Send + Sync + 'static) {
        *self.answer.lock().unwrap() = Box::new(f);
    }

    fn prompts(&self) -> Vec<CredentialRequestEvent> {
        self.prompts.lock().unwrap().clone()
    }
}

fn login() -> Reply {
    Reply::Answer(CredentialResponse::login(USER, Secret::new(PASSWORD)))
}

fn setup(credential_timeout: Option<Duration>) -> Setup {
    let env = IsolatedGitEnv::new();
    let bridge_dir = env.root().join("askpass");
    std::fs::create_dir_all(&bridge_dir).unwrap();
    let bridge = AskpassBridge::new(AskpassBridgeDeps {
        tmp_dir: bridge_dir.clone(),
        runtime: AskpassRuntime {
            executable: std::env::current_exe().unwrap(),
            args: vec![HELPER_FLAG.to_owned()],
        },
        platform: host_platform(),
        clock: Arc::new(RealClock::new()),
        random: Arc::new(TestRandom),
        spawn: thread_spawner(),
        request_timeout: None,
    });
    let s = block(open_remote_stack(
        RepoFixture::in_env(&env)
            .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
            .remote("origin", RemoteOptions::default()),
        RemoteStackOptions {
            credential_timeout,
            askpass: Some(Arc::new(bridge) as Arc<dyn AskpassStarterPort>),
            ..RemoteStackOptions::default()
        },
    ));
    let bare = s.bare("origin");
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
    s.git_in(&["remote", "set-url", "origin", &url], None);
    let prompts: Arc<Mutex<Vec<CredentialRequestEvent>>> = Arc::default();
    let answer: Arc<Mutex<Answer>> = Arc::new(Mutex::new(Box::new(|_| Reply::Wait)));
    let subscription = {
        let (prompts, answer) = (Arc::clone(&prompts), Arc::clone(&answer));
        let flow = s.remote.credentials.clone();
        s.remote.credentials.events.on(move |e| {
            if let CredentialFlowEvent::Requested(r) = e {
                prompts.lock().unwrap().push(r.clone());
                let reply = (answer.lock().unwrap())(r);
                match reply {
                    Reply::Wait => {}
                    Reply::Decline => flow.respond(&r.request_id, None).unwrap(),
                    Reply::Answer(a) => flow.respond(&r.request_id, Some(a)).unwrap(),
                }
            }
        })
    };
    Setup {
        s,
        server,
        url,
        prompts,
        answer,
        _subscription: subscription,
        _bridge_dir: bridge_dir,
        _env: env,
    }
}

fn fetch(t: &Setup) -> Result<gitaverse_app_remote::FetchOutcome> {
    block(t.s.remote.fetch.fetch(
        &t.s.session,
        &FetchRequest::default(),
        &FetchCallOptions::default(),
    ))
}

// --- the tests -----------------------------------------------------------------------------------------

fn asks_once_per_host_user_name_and_password_in_one_answer_and_the_fetch_succeeds() {
    let logs = RecordingLogger::new();
    let _guard = logs.install();
    let t = setup(None);
    let other = other_clone(&t.s, &t.s.bare("origin"), "other");
    let theirs = other.commit_and_push(&[("b.txt", "b\n")], None);
    t.answer_with(|_| login());
    let r = fetch(&t).unwrap();
    assert_eq!(
        r.updates
            .iter()
            .map(|u| u.to.as_ref().map(|o| o.as_str().to_owned()))
            .collect::<Vec<_>>(),
        [Some(theirs)]
    );
    let prompts = t.prompts();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].kind, AskpassKind::Username);
    assert_eq!(prompts[0].operation, "fetch");
    assert_eq!(prompts[0].host.as_deref(), Some("127.0.0.1"));
    assert!(!serde_json::to_string(&prompts).unwrap().contains(PASSWORD));
    assert!(t.server.requests().iter().any(|x| x.user.is_some()));
    let logged = serde_json::to_string(&logs.records()).unwrap();
    assert!(!logged.contains(PASSWORD));
    block(t.s.dispose());
}

fn a_wrong_password_fails_with_auth_failed() {
    let t = setup(None);
    t.answer_with(|_| {
        Reply::Answer(CredentialResponse::login(
            USER,
            Secret::new("fake-wrong-password"),
        ))
    });
    let e = fetch(&t).unwrap_err();
    assert_eq!(e.code(), ErrorCode::AuthFailed);
    assert!(
        !serde_json::to_string(&e)
            .unwrap()
            .contains("fake-wrong-password")
    );
    block(t.s.dispose());
}

fn declining_fails_with_auth_failed() {
    let t = setup(None);
    t.answer_with(|_| Reply::Decline);
    assert_eq!(fetch(&t).unwrap_err().code(), ErrorCode::AuthFailed);
    block(t.s.dispose());
}

fn an_unanswered_prompt_times_out_is_declined_and_the_fetch_fails() {
    let t = setup(Some(Duration::from_millis(300)));
    let outcomes: Arc<Mutex<Vec<CredentialOutcome>>> = Arc::default();
    let record = Arc::clone(&outcomes);
    let _sub = t.s.remote.credentials.events.on(move |e| {
        if let CredentialFlowEvent::Resolved { outcome, .. } = e {
            record.lock().unwrap().push(*outcome);
        }
    });
    assert_eq!(fetch(&t).unwrap_err().code(), ErrorCode::AuthFailed);
    assert!(
        outcomes
            .lock()
            .unwrap()
            .contains(&CredentialOutcome::TimedOut)
    );
    block(t.s.dispose());
}

fn remembered_answers_serve_later_operations_without_asking() {
    let t = setup(None);
    t.answer_with(|_| {
        Reply::Answer(CredentialResponse::login(USER, Secret::new(PASSWORD)).remembered())
    });
    fetch(&t).unwrap();
    let asked = t.prompts().len();
    block(t.s.remote.remotes.ls_remote(
        Some(&t.s.session),
        "origin",
        &LsRemoteRequest::default(),
        &CallOptions::default(),
    ))
    .unwrap();
    fetch(&t).unwrap();
    assert_eq!(t.prompts().len(), asked);
    assert_eq!(
        t.s.remote.credentials.remembered(),
        ["host:127.0.0.1".to_owned()]
    );
    block(t.s.remote.credentials.forget_all(&CallOptions::default())).unwrap();
    assert!(t.s.remote.credentials.remembered().is_empty());
    block(t.s.dispose());
}

fn clones_over_http_with_prompted_credentials() {
    let t = setup(None);
    t.answer_with(|_| login());
    let dest = t.s.repo.path().parent().unwrap().join("http-clone");
    let r = block(t.s.remote.clone.clone_repository(
        &t.url,
        &dest.to_string_lossy(),
        &CloneOptions::default(),
        &CloneCallOptions::default(),
    ))
    .unwrap();
    assert_eq!(r.kinds, [CloneKind::Full]);
    assert_eq!(t.prompts()[0].operation, "clone");
    assert_eq!(
        t.s.git_in(&["rev-parse", "HEAD"], Some(&dest)),
        t.s.git_in(&["rev-parse", "HEAD"], None)
    );
    block(t.s.dispose());
}

fn pushes_over_http_with_prompted_credentials() {
    let t = setup(None);
    t.answer_with(|_| login());
    t.s.git_in(&["commit", "-q", "--allow-empty", "-m", "empty"], None);
    block(t.s.remote.push.push(
        &t.s.session,
        &PushRequest::default(),
        &RunOptions::default(),
    ))
    .unwrap();
    assert_eq!(t.prompts()[0].operation, "push");
    block(t.s.dispose());
}

// --- the runner ----------------------------------------------------------------------------------------

type Test = (&'static str, fn());

const TESTS: [Test; 7] = [
    (
        "asks_once_per_host_user_name_and_password_in_one_answer_and_the_fetch_succeeds",
        asks_once_per_host_user_name_and_password_in_one_answer_and_the_fetch_succeeds,
    ),
    (
        "a_wrong_password_fails_with_auth_failed",
        a_wrong_password_fails_with_auth_failed,
    ),
    (
        "declining_fails_with_auth_failed",
        declining_fails_with_auth_failed,
    ),
    (
        "an_unanswered_prompt_times_out_is_declined_and_the_fetch_fails",
        an_unanswered_prompt_times_out_is_declined_and_the_fetch_fails,
    ),
    (
        "remembered_answers_serve_later_operations_without_asking",
        remembered_answers_serve_later_operations_without_asking,
    ),
    (
        "clones_over_http_with_prompted_credentials",
        clones_over_http_with_prompted_credentials,
    ),
    (
        "pushes_over_http_with_prompted_credentials",
        pushes_over_http_with_prompted_credentials,
    ),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(HELPER_FLAG) {
        let env = |key: &str| std::env::var(key).ok();
        let mut stdout = std::io::stdout().lock();
        return ExitCode::from(run_askpass_helper(
            args.into_iter().skip(1),
            &env,
            &mut stdout,
        ));
    }
    let flag = |f: &str| args.iter().any(|a| a == f);
    let exact = flag("--exact");
    let mut filters: Vec<&str> = Vec::new();
    let mut skips: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if WITH_VALUE.contains(&a) {
            if a == "--skip"
                && let Some(v) = args.get(i + 1)
            {
                skips.push(v);
            }
            i += 2;
            continue;
        }
        if !a.starts_with('-') {
            filters.push(a);
        }
        i += 1;
    }
    let matches = |name: &str, f: &str| if exact { name == f } else { name.contains(f) };
    let selected: Vec<&Test> = TESTS
        .iter()
        .filter(|(name, _)| filters.is_empty() || filters.iter().any(|f| matches(name, f)))
        .filter(|(name, _)| !skips.iter().any(|f| matches(name, f)))
        .collect();
    if flag("--list") {
        // Every test is a real-git test (ignored by default), so `--ignored` lists them all too.
        for (name, _) in &selected {
            println!("{name}: test");
        }
        return ExitCode::SUCCESS;
    }
    let run = flag("--ignored") || flag("--include-ignored");
    println!("\nrunning {} tests", selected.len());
    let (mut passed, mut failed, mut ignored) = (0, Vec::new(), 0);
    for (name, test) in &selected {
        if !run {
            println!("test {name} ... ignored, real-git");
            ignored += 1;
            continue;
        }
        if catch_unwind(AssertUnwindSafe(test)).is_ok() {
            println!("test {name} ... ok");
            passed += 1;
        } else {
            println!("test {name} ... FAILED");
            failed.push(*name);
        }
    }
    if !failed.is_empty() {
        println!("\nfailures:");
        for name in &failed {
            println!("    {name}");
        }
    }
    println!(
        "\ntest result: {}. {passed} passed; {} failed; {ignored} ignored; 0 measured; {} filtered out\n",
        if failed.is_empty() { "ok" } else { "FAILED" },
        failed.len(),
        TESTS.len() - selected.len()
    );
    if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(101)
    }
}
