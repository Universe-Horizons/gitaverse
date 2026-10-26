//! Scripted askpass authentication end to end (port of `remote/askpass.int.test.ts`): real git
//! talks to a local HTTP server (Basic auth in front of `git http-backend`, 127.0.0.1, fake
//! credentials); credential prompts travel through the real helper program
//! (`gitaverse-askpass`) to the `AskpassBridge` handler.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use gitaverse_git_fixtures::real_os::RealClock;
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RemoteOptions, Repo, RepoFixture};
use gitaverse_git_remote::{
    AskpassBridge, AskpassBridgeDeps, AskpassBridgeSession, AskpassRuntime,
};
use gitaverse_kernel::{ErrorCode, Result, Secret};
use gitaverse_ports::{
    AskpassHandler, AskpassKind, AskpassRequest, AskpassSession, CloneOptions, FetchOptions,
    FetchRemotes, LsRemoteOptions, LsRemoteResult, NetworkOptions, Platform, PushOptions,
    PushRefStatus, SecureRandomPort,
};
use support::servers::{HttpGitServer, start_http_git_server};
use support::{
    IntStack, expect_err, git_ok, git_text, info_of_clone, int_stack, o, origin_of, run, sibling,
    thread_spawner, unwrap,
};

const USER: &str = "fixture-user";
const TOKEN: &str = "fake-token-not-a-real-secret-7f3a";

/// Test randomness, hashed with the standard library's random keys (tests only; the bridge's
/// real source is the host's `SecureRandomPort`).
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

struct World {
    env: IsolatedGitEnv,
    stack: IntStack,
    repo: Repo,
    server: HttpGitServer,
    url: String,
    bridge_dir: tempfile::TempDir,
}

fn world() -> World {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("README.md", "private\n")]))
        .commit(
            "b",
            CommitOptions::with_files([("src/x.ts", "export {};\n")]),
        )
        .remote("origin", RemoteOptions::default())
        .build()
        .unwrap();
    let bare = PathBuf::from(origin_of(&repo));
    let server = start_http_git_server(
        env.git_program(),
        bare.parent().unwrap(),
        env.env(),
        USER,
        TOKEN,
    );
    let url = format!(
        "{}/{}",
        server.url,
        bare.file_name().unwrap().to_string_lossy()
    );
    let bridge_dir = tempfile::Builder::new()
        .prefix("ga-askpass-int-")
        .tempdir()
        .unwrap();
    World {
        env,
        stack,
        repo,
        server,
        url,
        bridge_dir,
    }
}

impl World {
    fn bridge(&self) -> AskpassBridge {
        AskpassBridge::new(AskpassBridgeDeps {
            tmp_dir: self.bridge_dir.path().to_path_buf(),
            runtime: AskpassRuntime {
                executable: PathBuf::from(env!("CARGO_BIN_EXE_gitaverse-askpass")),
                args: Vec::new(),
            },
            platform: host_platform(),
            clock: Arc::new(RealClock::new()),
            random: Arc::new(TestRandom),
            spawn: thread_spawner(&self.stack.logger),
            request_timeout: None,
        })
    }

    /// A session answering with `answer`; records every request.
    fn session(
        &self,
        answer: impl Fn(&AskpassRequest) -> Option<Secret> + Send + Sync + 'static,
    ) -> (Arc<AskpassBridgeSession>, Arc<Mutex<Vec<AskpassRequest>>>) {
        let seen: Arc<Mutex<Vec<AskpassRequest>>> = Arc::default();
        let record = Arc::clone(&seen);
        let handler: AskpassHandler = Arc::new(move |req, _| {
            let a = answer(&req);
            record.lock().unwrap().push(req);
            Box::pin(async move { Ok(a) })
        });
        (Arc::new(self.bridge().start(handler).unwrap()), seen)
    }

    fn ls(&self, session: Option<&Arc<AskpassBridgeSession>>) -> Result<LsRemoteResult> {
        let network = network(session);
        let _g = self.stack.logger.install();
        run(self.stack.remote.ls_remote(
            None,
            &self.url,
            &LsRemoteOptions::default(),
            &network,
            &o(),
        ))
    }
}

fn network(session: Option<&Arc<AskpassBridgeSession>>) -> NetworkOptions {
    NetworkOptions {
        askpass: session.map(|s| Arc::clone(s) as Arc<dyn AskpassSession>),
        ..NetworkOptions::default()
    }
}

fn good(r: &AskpassRequest) -> Option<Secret> {
    match r.kind {
        AskpassKind::Username => Some(Secret::new(USER)),
        AskpassKind::Password => Some(Secret::new(TOKEN)),
        _ => None,
    }
}

fn run_launcher(
    launcher: &str,
    prompt: &str,
    cwd: Option<&Path>,
    env: &BTreeMap<String, String>,
) -> String {
    let mut cmd = Command::new(launcher);
    cmd.arg(prompt).env_clear().envs(env);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    // On POSIX `GIT_ASKPASS` is the prebuilt helper binary itself (no freshly written
    // launcher), so a fork in another test thread can no longer make this exec fail with
    // ETXTBSY; no retry is needed.
    let out = cmd.output().expect("the askpass program runs");
    assert!(out.status.success(), "launcher failed: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn merged(
    base: &BTreeMap<String, String>,
    session: &AskpassBridgeSession,
) -> BTreeMap<String, String> {
    let mut env = base.clone();
    env.extend(session.env().clone());
    env
}

#[test]
#[ignore = "real-git"]
fn the_real_helper_prints_the_handler_answer_for_a_prompt() {
    let w = world();
    let (s, _) = w.session(|_| Some(Secret::new("helper-answer-1")));
    let out = run_launcher(
        &s.env()["GIT_ASKPASS"],
        "Password for 'https://h': ",
        None,
        &merged(w.env.env(), &s),
    );
    assert_eq!(out, "helper-answer-1\n");
    s.release();
}

#[test]
#[ignore = "real-git"]
fn the_launcher_forwards_a_raw_prompt_full_of_shell_and_cmd_metacharacters_verbatim() {
    let w = world();
    let work = tempfile::Builder::new()
        .prefix("raw-")
        .tempdir_in(w.bridge_dir.path())
        .unwrap();
    let prompt =
        "Enter \"&calc&|%PATH%^!x! $(touch pwned1) `touch pwned2`; touch pwned3 '\"' password: ";
    let (s, seen) = w.session(|_| Some(Secret::new("raw-answer")));
    let out = run_launcher(
        &s.env()["GIT_ASKPASS"],
        prompt,
        Some(work.path()),
        &merged(w.env.env(), &s),
    );
    assert_eq!(out, "raw-answer\n");
    let prompts: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.prompt.clone())
        .collect();
    assert_eq!(prompts, [prompt]);
    assert_eq!(created_files(work.path()), Vec::<String>::new());
    s.release();
    run(s.closed());
}

/// Files created in `dir`, except the `.profraw` profile an instrumented helper binary writes
/// into its working directory under `cargo llvm-cov` (its environment is cleared).
fn created_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.ends_with(".profraw"))
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
#[ignore = "real-git"]
fn git_spawns_the_launcher_with_a_hostile_prompt_it_arrives_verbatim_nothing_runs() {
    // Shell and cmd.exe metacharacters in a URL user name, as a repository-controlled submodule
    // URL or redirect could put in a prompt.
    let w = world();
    let work = tempfile::Builder::new()
        .prefix("hostile-")
        .tempdir_in(w.bridge_dir.path())
        .unwrap();
    // No spaces, so the classifier reports the raw user name (the prompt text is redacted).
    let hostile =
        "a\"&calc&|%PATH%^!x!$(touch${IFS}pwned1)`touch${IFS}pwned2`;touch${IFS}pwned3'\"";
    let (s, seen) = w.session(|r| (r.kind == AskpassKind::Password).then(|| Secret::new("pw-1")));
    let mut env = merged(w.env.env(), &s);
    env.insert("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned());
    let mut child = Command::new(w.env.git_program())
        .args(["credential", "fill"])
        .current_dir(work.path())
        .env_clear()
        .envs(&env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("protocol=https\nhost=h.invalid\nusername={hostile}\n\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git credential fill failed");
    assert!(String::from_utf8_lossy(&out.stdout).contains("password=pw-1"));
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].kind, AskpassKind::Password);
    // Newer git percent-encodes the user name in the prompt; older git passes it raw.
    let user = seen[0].username.clone().unwrap_or_default();
    assert!(
        user == hostile || percent_decode(&user) == hostile,
        "{user}"
    );
    assert_eq!(seen[0].host.as_deref(), Some("h.invalid"));
    assert_eq!(created_files(work.path()), Vec::<String>::new());
    for f in ["pwned1", "pwned2", "pwned3"] {
        assert!(!Path::new(f).exists());
    }
    s.release();
    run(s.closed());
}

#[test]
#[ignore = "real-git"]
fn ls_remote_clone_fetch_and_push_authenticate_through_the_bridge() {
    let w = world();
    let (s, seen) = w.session(good);
    let listed = unwrap(w.ls(Some(&s)));
    assert_eq!(
        listed
            .refs
            .iter()
            .find(|r| r.name == "refs/heads/main")
            .map(|r| r.oid.as_str()),
        Some(w.repo.oid("b"))
    );
    {
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen.iter().map(|r| r.kind).collect::<Vec<_>>(),
            [AskpassKind::Username, AskpassKind::Password]
        );
        assert_eq!(seen[0].url.as_deref(), Some(w.server.url.as_str()));
        assert_eq!(seen[0].host.as_deref(), Some("127.0.0.1"));
        assert_eq!(seen[1].username.as_deref(), Some(USER));
    }

    let network = network(Some(&s));
    let _g = w.stack.logger.install();
    let dest = sibling(&w.repo, "-http-clone");
    unwrap(run(w
        .stack
        .remote
        .clone_repository(&w.url, &dest, &CloneOptions::default(), &network, &o())
        .result));
    assert_eq!(
        git_text(&w.repo, &["rev-parse", "HEAD"], Some(&dest)),
        w.repo.oid("b")
    );

    let info = info_of_clone(&dest, &w.repo, "http");
    git_ok(
        &w.repo,
        &["commit", "-q", "--allow-empty", "-m", "over http"],
        Some(&dest),
    );
    let pushed = unwrap(run(w
        .stack
        .remote
        .push(
            &info,
            &PushOptions {
                remote: "origin".to_owned(),
                refspecs: vec!["main".to_owned()],
                ..PushOptions::default()
            },
            &network,
            &o(),
        )
        .result));
    assert_eq!(pushed.updates[0].status, PushRefStatus::FastForward);
    unwrap(run(w
        .stack
        .remote
        .fetch(
            &info,
            &FetchOptions {
                remotes: FetchRemotes::Names(vec!["origin".to_owned()]),
                ..FetchOptions::default()
            },
            &network,
            &o(),
        )
        .result));
    assert!(
        w.server
            .requests()
            .iter()
            .any(|r| r.user.as_deref() == Some(USER) && r.path.ends_with("git-receive-pack"))
    );

    let everything = format!(
        "{}{:?}",
        serde_json::to_string(&w.stack.logger.records()).unwrap(),
        seen.lock().unwrap()
    );
    assert!(!everything.contains(TOKEN));
    s.release();
    run(s.closed());
}

#[test]
#[ignore = "real-git"]
fn a_wrong_password_is_auth_failed_and_the_secret_never_appears_in_the_error() {
    let w = world();
    let wrong = "fake-wrong-password-0000";
    let (s, _) = w.session(move |r| {
        Some(Secret::new(if r.kind == AskpassKind::Username {
            USER
        } else {
            wrong
        }))
    });
    let e = expect_err(w.ls(Some(&s)), ErrorCode::AuthFailed);
    assert!(!serde_json::to_string(&e).unwrap().contains(wrong));
    s.release();
}

#[test]
#[ignore = "real-git"]
fn a_declined_prompt_is_auth_failed() {
    let w = world();
    let (s, seen) = w.session(|_| None);
    expect_err(w.ls(Some(&s)), ErrorCode::AuthFailed);
    assert!(!seen.lock().unwrap().is_empty());
    s.release();
}

#[test]
#[ignore = "real-git"]
fn without_a_session_the_fixture_askpass_answers_nothing_auth_failed_never_a_hang() {
    let w = world();
    expect_err(w.ls(None), ErrorCode::AuthFailed);
}

#[test]
#[ignore = "real-git"]
fn a_released_session_makes_the_helper_fail_auth_failed() {
    let w = world();
    let (s, _) = w.session(good);
    s.release();
    run(s.closed());
    expect_err(w.ls(Some(&s)), ErrorCode::AuthFailed);
}
