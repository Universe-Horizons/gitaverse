//! The `AskpassBridge` cases of `remote/askpass-bridge.test.ts` (the `classifyPrompt` and
//! `scripts` cases are unit tests of the crate). They create real private directories and
//! local sockets (a Unix socket, or loopback TCP), and play the helper over them; no process
//! is spawned and no credential is real.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

use std::collections::BTreeMap;
use std::future::{Future, poll_fn};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::net::TcpStream;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_io::Async;
use futures_lite::future::{yield_now, zip};
use futures_lite::{AsyncReadExt, AsyncWriteExt};
use gitaverse_git_remote::{
    AskpassBridge, AskpassBridgeDeps, AskpassBridgeSession, AskpassRuntime, TaskSpawner,
    run_askpass_helper,
};
use gitaverse_kernel::{AppError, BoxFuture, ErrorCode, Result, Secret, deferred};
use gitaverse_ports::{
    AskpassHandler, AskpassKind, AskpassRequest, AskpassSession, Platform, SecureRandomPort,
};
use gitaverse_testing::{FakeClock, RecordingLogger};

/// Futures the bridge hands to its spawner, run on the test thread by [`Tasks::run`] (so the
/// thread's log subscriber sees the listener's records).
#[derive(Clone, Default)]
struct Tasks(Arc<Mutex<Vec<BoxFuture<'static, ()>>>>);

impl Tasks {
    fn spawner(&self) -> TaskSpawner {
        let tasks = self.clone();
        Arc::new(move |f| tasks.0.lock().unwrap().push(f))
    }

    /// Runs `f` to completion while polling every spawned task.
    fn run<F: Future>(&self, f: F) -> F::Output {
        let mut f = pin!(f);
        smol::block_on(poll_fn(|cx| {
            let mut tasks = std::mem::take(&mut *self.0.lock().unwrap());
            tasks.retain_mut(|t| t.as_mut().poll(cx).is_pending());
            let out = f.as_mut().poll(cx);
            let mut slot = self.0.lock().unwrap();
            if !slot.is_empty() {
                // Spawned while polling: poll them on the next round.
                cx.waker().wake_by_ref();
            }
            slot.extend(tasks);
            out
        }))
    }
}

/// Test randomness (not cryptographic): a counter hashed with a random key.
#[derive(Default)]
struct TestRandom {
    fixed: Option<u8>,
    counter: AtomicU64,
}

impl SecureRandomPort for TestRandom {
    fn bytes(&self, length: usize) -> Result<Vec<u8>> {
        if let Some(b) = self.fixed {
            return Ok(vec![b; length]);
        }
        let state = RandomState::new();
        Ok((0..length)
            .map(|_| {
                let mut h = state.build_hasher();
                h.write_u64(self.counter.fetch_add(1, Ordering::Relaxed));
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

struct Setup {
    base: tempfile::TempDir,
    clock: Arc<FakeClock>,
    logger: RecordingLogger,
    tasks: Tasks,
}

/// The base directory. macOS's per-user temporary directory (`/var/folders/.../T/`) is long
/// enough to push the socket past the `sun_path` limit, so the bridge would fall back to TCP;
/// `/tmp` keeps the Unix socket these cases are about.
fn short_tempdir() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix("ga-askpass-test-");
    if cfg!(target_os = "macos") {
        builder.tempdir_in("/tmp").unwrap()
    } else {
        builder.tempdir().unwrap()
    }
}

impl Setup {
    fn new() -> Self {
        Self {
            base: short_tempdir(),
            clock: Arc::new(FakeClock::new()),
            logger: RecordingLogger::new(),
            tasks: Tasks::default(),
        }
    }

    fn deps(&self) -> AskpassBridgeDeps {
        AskpassBridgeDeps {
            tmp_dir: self.base.path().to_path_buf(),
            runtime: AskpassRuntime {
                executable: PathBuf::from(env!("CARGO_BIN_EXE_gitaverse-askpass")),
                args: Vec::new(),
            },
            platform: host_platform(),
            clock: self.clock.clone(),
            random: Arc::new(TestRandom::default()),
            spawn: self.tasks.spawner(),
            request_timeout: None,
        }
    }

    fn started(&self, handler: AskpassHandler) -> AskpassBridgeSession {
        start(handler, self.deps())
    }
}

fn start(handler: AskpassHandler, deps: AskpassBridgeDeps) -> AskpassBridgeSession {
    AskpassBridge::new(deps).start(handler).expect("started")
}

fn handler(
    f: impl Fn(
        AskpassRequest,
        gitaverse_kernel::CancellationToken,
    ) -> BoxFuture<'static, Result<Option<Secret>>>
    + Send
    + Sync
    + 'static,
) -> AskpassHandler {
    Arc::new(f)
}

fn answering(value: Option<&'static str>) -> AskpassHandler {
    handler(move |_, _| Box::pin(async move { Ok(value.map(Secret::new)) }))
}

fn env_of(session: &AskpassBridgeSession, key: &str) -> String {
    session.env().get(key).cloned().unwrap_or_default()
}

async fn exchange<S>(stream: Async<S>, payload: &[u8]) -> String
where
    for<'a> &'a S: std::io::Read + std::io::Write,
{
    let mut s = &stream;
    if s.write_all(payload).await.is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    match s.read_to_end(&mut buf).await {
        Ok(_) => String::from_utf8_lossy(&buf).trim().to_owned(),
        Err(_) => String::from_utf8_lossy(&buf).into_owned(),
    }
}

/// Plays the helper: sends one request and returns the reply line (`""` when refused/closed).
async fn ask_raw(address: &str, payload: &[u8]) -> String {
    if let Some(rest) = address.strip_prefix("tcp:") {
        let Ok(stream) =
            Async::<TcpStream>::connect(rest.parse::<std::net::SocketAddr>().unwrap()).await
        else {
            return String::new();
        };
        return exchange(stream, payload).await;
    }
    #[cfg(unix)]
    {
        match Async::<std::os::unix::net::UnixStream>::connect(address).await {
            Ok(stream) => exchange(stream, payload).await,
            Err(_) => String::new(),
        }
    }
    #[cfg(not(unix))]
    String::new()
}

async fn ask(address: &str, payload: serde_json::Value) -> String {
    ask_raw(address, format!("{payload}\n").as_bytes()).await
}

fn declined() -> String {
    "{\"ok\":false}".to_owned()
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn start_private_files_and_the_askpass_environment() {
    let t = Setup::new();
    let session = t.started(answering(None));
    let keys: Vec<&String> = session.env().keys().collect();
    // POSIX runs the helper binary directly (no launcher), so the timeout is in the
    // environment; Windows writes the `sh` launcher, which carries it.
    let mut expected = vec![
        "GITAVERSE_ASKPASS_SOCKET",
        "GITAVERSE_ASKPASS_TOKEN",
        "GIT_ASKPASS",
        "SSH_ASKPASS",
        "SSH_ASKPASS_REQUIRE",
    ];
    if cfg!(unix) {
        expected.insert(1, "GITAVERSE_ASKPASS_TIMEOUT_MS");
    }
    assert_eq!(keys, expected);
    assert_eq!(
        env_of(&session, "SSH_ASKPASS"),
        env_of(&session, "GIT_ASKPASS")
    );
    assert_eq!(env_of(&session, "SSH_ASKPASS_REQUIRE"), "force");
    let token = env_of(&session, "GITAVERSE_ASKPASS_TOKEN");
    assert_eq!(token.len(), 64);
    assert!(
        token
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    let program = PathBuf::from(env_of(&session, "GIT_ASKPASS"));
    #[cfg(unix)]
    let dir = {
        assert_eq!(
            program,
            PathBuf::from(env!("CARGO_BIN_EXE_gitaverse-askpass"))
        );
        assert_eq!(env_of(&session, "GITAVERSE_ASKPASS_TIMEOUT_MS"), "310000");
        let dir = PathBuf::from(env_of(&session, "GITAVERSE_ASKPASS_SOCKET"))
            .parent()
            .unwrap()
            .to_path_buf();
        assert_eq!(mode(&dir), 0o700);
        dir
    };
    #[cfg(not(unix))]
    let dir = {
        let script = std::fs::read_to_string(&program).unwrap();
        assert!(script.contains(env!("CARGO_BIN_EXE_gitaverse-askpass")));
        program.parent().unwrap().to_path_buf()
    };
    assert!(dir.is_dir());
    assert_eq!(session.pending(), 0);
    session.release();
    session.release();
    t.tasks.run(session.closed());
    assert!(!dir.exists());
}

/// A runtime with arguments (a host's own executable in a helper mode, or TS's Node and
/// `askpass.cjs`) needs the launcher: a private 0700 script that runs it with the prompt.
#[test]
fn a_runtime_with_arguments_gets_a_private_launcher() {
    let t = Setup::new();
    let deps = AskpassBridgeDeps {
        runtime: AskpassRuntime {
            executable: PathBuf::from("/opt/host/bin/host"),
            args: vec!["--askpass-helper".to_owned()],
        },
        ..t.deps()
    };
    let session = start(answering(None), deps);
    let launcher = PathBuf::from(env_of(&session, "GIT_ASKPASS"));
    assert_eq!(launcher.file_name().unwrap(), "askpass.sh");
    assert!(!session.env().contains_key("GITAVERSE_ASKPASS_TIMEOUT_MS"));
    #[cfg(unix)]
    {
        assert_eq!(mode(&launcher), 0o700);
        assert_eq!(mode(launcher.parent().unwrap()), 0o700);
    }
    let script = std::fs::read_to_string(&launcher).unwrap();
    assert!(script.contains("'/opt/host/bin/host' '--askpass-helper' \"$@\""));
    assert!(script.contains("GITAVERSE_ASKPASS_TIMEOUT_MS=310000"));
    let dir = launcher.parent().unwrap().to_path_buf();
    session.release();
    t.tasks.run(session.closed());
    assert!(!dir.exists());
}

#[test]
fn answers_an_authenticated_request_with_the_handler_secret() {
    let t = Setup::new();
    let _g = t.logger.install();
    let seen: Arc<Mutex<Vec<AskpassRequest>>> = Arc::default();
    let record = Arc::clone(&seen);
    let session = t.started(handler(move |req, _| {
        record.lock().unwrap().push(req);
        Box::pin(async { Ok(Some(Secret::new("fake-token-0001"))) })
    }));
    let reply = t.tasks.run(ask(
        &env_of(&session, "GITAVERSE_ASKPASS_SOCKET"),
        serde_json::json!({
            "v": 1,
            "token": env_of(&session, "GITAVERSE_ASKPASS_TOKEN"),
            "prompt": "Password for 'https://u@example.com': ",
        }),
    ));
    let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(
        v,
        serde_json::json!({ "ok": true, "answer": "fake-token-0001" })
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].kind, AskpassKind::Password);
    assert_eq!(seen[0].host.as_deref(), Some("example.com"));
    assert_eq!(seen[0].username.as_deref(), Some("u"));
    let logs = serde_json::to_string(&t.logger.records()).unwrap();
    assert!(!logs.contains("fake-token-0001"));
    session.release();
    t.tasks.run(session.closed());
}

#[test]
fn declines_a_wrong_token_malformed_json_non_string_prompt_and_handler_declines_errors() {
    let t = Setup::new();
    let _g = t.logger.install();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let session = t.started(handler(move |_, _| {
        let n = counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            match n {
                1 => Err(AppError::cancelled()),
                2 => Ok(Some(Secret::new("two\nlines"))),
                3 => panic!("handler defect"),
                _ => Ok(None),
            }
        })
    }));
    let address = env_of(&session, "GITAVERSE_ASKPASS_SOCKET");
    let token = env_of(&session, "GITAVERSE_ASKPASS_TOKEN");
    let bad: Vec<serde_json::Value> = vec![
        serde_json::json!({ "v": 1, "token": "ab".repeat(32), "prompt": "Password: " }),
        serde_json::json!({ "v": 1, "token": "zz", "prompt": "Password: " }),
        serde_json::json!({ "v": 1, "token": "abc", "prompt": "Password: " }),
        // The real token with one extra (or one missing) hex digit is not the token.
        serde_json::json!({ "v": 1, "token": format!("{token}0"), "prompt": "Password: " }),
        serde_json::json!({ "v": 1, "token": &token[..token.len() - 1], "prompt": "Password: " }),
        serde_json::json!({ "v": 1, "token": token, "prompt": 7 }),
    ];
    t.tasks.run(async {
        for payload in bad {
            assert_eq!(ask(&address, payload).await, declined());
        }
        assert_eq!(ask_raw(&address, b"not json\n").await, declined());
        assert_eq!(ask_raw(&address, b"null\n").await, declined());
    });
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    t.tasks.run(async {
        for _ in 0..4 {
            let payload = serde_json::json!({ "v": 1, "token": token, "prompt": "Password: " });
            assert_eq!(ask(&address, payload).await, declined());
        }
    });
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert!(!t.logger.find("askpass.rejected").is_empty());
    assert!(!t.logger.find("askpass.handlerFailed").is_empty());
    session.release();
    t.tasks.run(session.closed());
}

#[test]
fn drops_oversized_requests() {
    let t = Setup::new();
    let session = t.started(answering(None));
    let reply = t.tasks.run(ask_raw(
        &env_of(&session, "GITAVERSE_ASKPASS_SOCKET"),
        "x".repeat(70 * 1024).as_bytes(),
    ));
    assert_eq!(reply, "");
    session.release();
    t.tasks.run(session.closed());
}

#[test]
fn counts_pending_prompts_and_declines_on_request_timeout() {
    let t = Setup::new();
    let (release, released) = deferred::<()>();
    let released = Arc::new(Mutex::new(Some(released)));
    let session = start(
        handler(move |_, cancel| {
            let released = released.lock().unwrap().take();
            Box::pin(async move {
                let late = async move {
                    if let Some(r) = released {
                        r.await;
                    }
                    Ok(Some(Secret::new("late-answer-x")))
                };
                let aborted = async move {
                    cancel.cancelled().await;
                    Ok(Some(Secret::new("aborted-answer")))
                };
                futures_lite::future::or(late, aborted).await
            })
        }),
        AskpassBridgeDeps {
            request_timeout: Some(Duration::from_secs(1)),
            ..t.deps()
        },
    );
    let address = env_of(&session, "GITAVERSE_ASKPASS_SOCKET");
    let token = env_of(&session, "GITAVERSE_ASKPASS_TOKEN");
    let (reply, ()) = t.tasks.run(zip(
        ask(
            &address,
            serde_json::json!({ "v": 1, "token": token, "prompt": "Username for 'https://h': " }),
        ),
        async {
            while session.pending() == 0 {
                yield_now().await;
            }
            assert_eq!(session.pending(), 1);
            t.clock.advance(Duration::from_secs(1));
        },
    ));
    assert_eq!(reply, declined());
    assert_eq!(session.pending(), 0);
    release.resolve(());
    session.release();
    t.tasks.run(session.closed());
}

#[test]
fn release_aborts_pending_prompts_and_refuses_new_connections() {
    let t = Setup::new();
    let aborted = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&aborted);
    // The handler observes the cancellation synchronously (TS: an `abort` listener); after the
    // release the connection, and with it the pending handler future, is dropped.
    let session = t.started(handler(move |_, cancel| {
        let flag = Arc::clone(&flag);
        let registration = cancel.on_cancel(move |_| flag.store(true, Ordering::SeqCst));
        Box::pin(async move {
            let _registration = registration;
            cancel.cancelled().await;
            Ok(None)
        })
    }));
    let address = env_of(&session, "GITAVERSE_ASKPASS_SOCKET");
    let token = env_of(&session, "GITAVERSE_ASKPASS_TOKEN");
    t.tasks.run(zip(
        ask(
            &address,
            serde_json::json!({ "v": 1, "token": token, "prompt": "Password: " }),
        ),
        async {
            while session.pending() == 0 {
                yield_now().await;
            }
            session.release();
        },
    ));
    assert!(aborted.load(Ordering::SeqCst));
    t.tasks.run(session.closed());
    assert_eq!(
        t.tasks.run(ask(&address, serde_json::json!({ "v": 1 }))),
        ""
    );
}

#[test]
fn falls_back_to_loopback_tcp_when_the_socket_path_would_be_too_long() {
    let t = Setup::new();
    let long = t.base.path().join("x".repeat(120));
    std::fs::create_dir(&long).unwrap();
    let session = start(
        answering(Some("tcp-answer-1")),
        AskpassBridgeDeps {
            tmp_dir: long,
            ..t.deps()
        },
    );
    let address = env_of(&session, "GITAVERSE_ASKPASS_SOCKET");
    let port = address
        .strip_prefix("tcp:127.0.0.1:")
        .expect("a loopback TCP address");
    assert!(port.parse::<u16>().is_ok());
    let reply = t.tasks.run(ask(
        &address,
        serde_json::json!({
            "v": 1,
            "token": env_of(&session, "GITAVERSE_ASKPASS_TOKEN"),
            "prompt": "Password: ",
        }),
    ));
    let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(
        v,
        serde_json::json!({ "ok": true, "answer": "tcp-answer-1" })
    );
    session.release();
    t.tasks.run(session.closed());
}

#[test]
fn uses_injected_randomness_for_the_token() {
    let t = Setup::new();
    let session = start(
        answering(None),
        AskpassBridgeDeps {
            random: Arc::new(TestRandom {
                fixed: Some(0xab),
                ..TestRandom::default()
            }),
            ..t.deps()
        },
    );
    assert_eq!(env_of(&session, "GITAVERSE_ASKPASS_TOKEN"), "ab".repeat(32));
    session.release();
    t.tasks.run(session.closed());
}

#[test]
fn io_when_the_directory_cannot_be_created_nothing_left_behind() {
    let t = Setup::new();
    let missing = t.base.path().join("missing").join("deeper");
    let r = AskpassBridge::new(AskpassBridgeDeps {
        tmp_dir: missing.clone(),
        ..t.deps()
    })
    .start(answering(None));
    assert_eq!(r.err().map(|e| e.code()), Some(ErrorCode::Io));
    assert!(!missing.exists());
}

#[test]
fn refuses_a_runtime_path_with_control_characters_it_cannot_be_one_launcher_line() {
    let t = Setup::new();
    for platform in [Platform::Win32, Platform::Linux] {
        let r = AskpassBridge::new(AskpassBridgeDeps {
            platform,
            runtime: AskpassRuntime {
                executable: PathBuf::from("C:\\a\nb\\node.exe"),
                args: Vec::new(),
            },
            ..t.deps()
        })
        .start(answering(None));
        assert_eq!(r.err().map(|e| e.code()), Some(ErrorCode::InvalidArgument));
    }
    assert_eq!(std::fs::read_dir(t.base.path()).unwrap().count(), 0);
}

#[test]
fn the_helper_fails_closed_when_the_bridge_is_unreachable() {
    let env: BTreeMap<&str, &str> = BTreeMap::from([
        ("GITAVERSE_ASKPASS_SOCKET", "tcp:127.0.0.1:1"),
        ("GITAVERSE_ASKPASS_TOKEN", "ab"),
        ("GITAVERSE_ASKPASS_TIMEOUT_MS", "2000"),
    ]);
    let lookup = |k: &str| env.get(k).map(|v| (*v).to_owned());
    let mut out = Vec::new();
    assert_eq!(
        run_askpass_helper(vec!["Password:".to_owned()], &lookup, &mut out),
        1
    );
    assert_eq!(out, b"");
}

#[test]
fn the_bridge_is_an_askpass_starter_port_that_honours_the_call_token() {
    // Rust-only: `AskpassStarterPort` (TS application `remote/ports.ts`) over the bridge.
    use gitaverse_ports::AskpassStarterPort;
    let t = Setup::new();
    let port: Arc<dyn AskpassStarterPort> = Arc::new(AskpassBridge::new(t.deps()));
    let cancelled = gitaverse_kernel::CallOptions::default();
    cancelled.cancel.cancel();
    let refused = t.tasks.run(port.start(answering(None), &cancelled));
    assert_eq!(refused.err().map(|e| e.code()), Some(ErrorCode::Cancelled));
    let session = t
        .tasks
        .run(port.start(answering(None), &gitaverse_kernel::CallOptions::default()))
        .expect("started");
    assert!(session.env().contains_key("GIT_ASKPASS"));
    assert_eq!(session.pending(), 0);
}
