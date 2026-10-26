//! [`AskpassBridge`] (Bridge pattern; port of `remote/askpass-bridge.ts`): git and ssh call back
//! into our process for credentials.
//!
//! `start(handler)` creates a private directory (mode 0700) with a launcher script and a local
//! listener: a Unix socket inside that directory, or loopback TCP when the socket path would be
//! too long and on Windows. The returned environment points `GIT_ASKPASS` and `SSH_ASKPASS`
//! (with `SSH_ASKPASS_REQUIRE=force`) at the launcher, which runs the helper program
//! ([`run_askpass_helper`](crate::run_askpass_helper)). When git needs a user name, password or
//! passphrase it runs the helper with the prompt; the helper sends the prompt and a random
//! session token to the listener, our handler answers, and the helper prints the answer on
//! stdout for git. The answer travels only through that private channel and git's pipe; it is
//! never logged, put in argv, in the environment or in an error.
//!
//! The listener is a future the host runs: [`AskpassBridgeDeps::spawn`] receives it when a
//! session starts (library code spawns nothing itself).

use std::collections::BTreeMap;
use std::fmt;
use std::future::{Future, poll_fn};
use std::io;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Poll, Waker};
use std::time::Duration;

use async_io::Async;
use futures_lite::future::{self, FutureExt};
use futures_lite::{AsyncReadExt, AsyncWriteExt};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result, Secret,
    TimerSource,
};
use gitaverse_ports::{
    AskpassHandler, AskpassKind, AskpassSession, AskpassStarterPort, Platform, SecureRandomPort,
};

use super::helper::{ASKPASS_SOCKET_ENV, ASKPASS_TIMEOUT_ENV, ASKPASS_TOKEN_ENV};
use super::prompt::classify_prompt;
use crate::validate::has_control;

/// Longest request line accepted from a helper.
const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Unix socket paths longer than this fall back to loopback TCP (`sun_path` is 104–108 bytes).
#[cfg(unix)]
const MAX_SOCKET_PATH_BYTES: usize = 100;
/// How long one prompt may wait for the handler by default.
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_mins(5);
/// The helper waits this much longer than a request may take.
const HELPER_EXTRA_WAIT: Duration = Duration::from_secs(10);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs a long-lived future for the library (the host's executor: GPUI's background executor,
/// `smol` in tests). The askpass listener is handed to it when a session starts.
pub type TaskSpawner = Arc<dyn Fn(BoxFuture<'static, ()>) + Send + Sync>;

/// The program the launcher runs: the helper binary (`gitaverse-askpass`), or the host's own
/// executable with the arguments that select its helper mode. The prompt follows `args`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AskpassRuntime {
    /// Absolute path of the program.
    pub executable: PathBuf,
    /// Arguments placed before the prompt.
    pub args: Vec<String>,
}

/// Dependencies of [`AskpassBridge`].
#[derive(Clone)]
pub struct AskpassBridgeDeps {
    /// Parent of the private helper directory (the host's temporary directory).
    pub tmp_dir: PathBuf,
    /// What the launcher runs.
    pub runtime: AskpassRuntime,
    /// The host platform (launcher style; Windows always listens on loopback TCP).
    pub platform: Platform,
    /// Request timeouts.
    pub clock: Arc<dyn TimerSource>,
    /// The directory suffix and the session token (TS `randomBytes`).
    pub random: Arc<dyn SecureRandomPort>,
    /// Runs each session's listener.
    pub spawn: TaskSpawner,
    /// How long one prompt may wait for the handler (default 5 minutes); then it is declined.
    pub request_timeout: Option<Duration>,
}

impl fmt::Debug for AskpassBridgeDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AskpassBridgeDeps")
            .field("tmp_dir", &self.tmp_dir)
            .field("runtime", &self.runtime)
            .field("platform", &self.platform)
            .field("request_timeout", &self.request_timeout)
            .finish_non_exhaustive()
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The launcher git runs (`GIT_ASKPASS` must name one executable without arguments).
///
/// It is a POSIX `sh` script on every platform. On Windows a `.cmd` launcher would have to
/// forward the prompt with `%*`, and cmd.exe expands that before it parses `&`, `|` and quotes,
/// while the prompt carries text a repository controls (URL user names from `.gitmodules`,
/// redirect targets): a prompt containing `"&calc&` would run commands. Git for Windows runs
/// shebang scripts through its bundled `sh` (the same way it runs hooks), and its bundled ssh
/// (an MSYS program) does too; `"$@"` forwards the prompt verbatim without any shell parsing.
/// A non-MSYS ssh (Win32-OpenSSH) cannot run the script and fails closed: no credentials are
/// offered and git reports `AuthFailed`. MSYS argument conversion is disabled so the prompt and
/// the helper path reach the Windows program unchanged.
pub fn launcher_script(
    platform: Platform,
    runtime: &AskpassRuntime,
    helper_timeout: Duration,
) -> String {
    let ms = helper_timeout.as_millis();
    let windows = platform == Platform::Win32;
    let path = |p: &str| {
        if windows {
            p.replace('\\', "/")
        } else {
            p.to_owned()
        }
    };
    let mut words = vec![sh_quote(&path(&runtime.executable.to_string_lossy()))];
    words.extend(runtime.args.iter().map(|a| sh_quote(&path(a))));
    let prefix = if windows {
        "MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' "
    } else {
        ""
    };
    format!(
        "#!/bin/sh\n{prefix}{ASKPASS_TIMEOUT_ENV}={ms} exec {} \"$@\"\n",
        words.join(" ")
    )
}

fn io_error(key: &'static str, fallback: &'static str, cause: &io::Error) -> AppError {
    AppError::new(ErrorCode::Io, Message::new(key, fallback)).with_cause(cause)
}

fn invalid_runtime() -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.askpass.runtime",
            "The runtime path cannot be used in the askpass launcher.",
        ),
    )
}

/// A connected helper.
enum Conn {
    #[cfg(unix)]
    Unix(Async<std::os::unix::net::UnixStream>),
    Tcp(Async<TcpStream>),
}

impl Conn {
    async fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            #[cfg(unix)]
            Self::Unix(s) => {
                let mut r = s;
                r.read(buf).await
            }
            Self::Tcp(s) => {
                let mut r = s;
                r.read(buf).await
            }
        }
    }

    async fn write_all(&self, data: &[u8]) -> io::Result<()> {
        match self {
            #[cfg(unix)]
            Self::Unix(s) => {
                let mut w = s;
                w.write_all(data).await?;
                w.flush().await
            }
            Self::Tcp(s) => {
                let mut w = s;
                w.write_all(data).await?;
                w.flush().await
            }
        }
    }

    fn end(&self) {
        // Half-closes: the helper reads the reply up to the end.
        let _ = match self {
            #[cfg(unix)]
            Self::Unix(s) => s.get_ref().shutdown(Shutdown::Write),
            Self::Tcp(s) => s.get_ref().shutdown(Shutdown::Write),
        };
    }
}

/// The session's listener.
enum Listener {
    #[cfg(unix)]
    Unix(Async<std::os::unix::net::UnixListener>),
    Tcp(Async<TcpListener>),
}

impl Listener {
    async fn accept(&self) -> io::Result<Conn> {
        match self {
            #[cfg(unix)]
            Self::Unix(l) => Ok(Conn::Unix(l.accept().await?.0)),
            Self::Tcp(l) => Ok(Conn::Tcp(l.accept().await?.0)),
        }
    }
}

/// Binds the listener and returns the address the helper connects to.
fn listen(platform: Platform, dir: &Path) -> io::Result<(Listener, String)> {
    #[cfg(unix)]
    if platform != Platform::Win32 {
        let socket = dir.join("s");
        if let Some(text) = socket.to_str()
            && text.len() <= MAX_SOCKET_PATH_BYTES
        {
            let l = std::os::unix::net::UnixListener::bind(&socket)?;
            return Ok((Listener::Unix(Async::new(l)?), text.to_owned()));
        }
    }
    #[cfg(not(unix))]
    let _ = (platform, dir);
    let l = Async::<TcpListener>::bind(([127, 0, 0, 1], 0))?;
    let port = l.get_ref().local_addr()?.port();
    Ok((Listener::Tcp(l), format!("tcp:127.0.0.1:{port}")))
}

#[derive(Default)]
struct SessionState {
    released: bool,
    pending: BTreeMap<u64, CancellationToken>,
    next_id: u64,
    serve_waker: Option<Waker>,
}

struct Shared {
    token: Vec<u8>,
    handler: AskpassHandler,
    clock: Arc<dyn TimerSource>,
    request_timeout: Duration,
    dir: PathBuf,
    state: Mutex<SessionState>,
}

impl Shared {
    fn token_matches(&self, candidate: Option<&str>) -> bool {
        let Some(candidate) = candidate else {
            return false;
        };
        // Exact length: one extra (or one missing) hex digit is not the token.
        if candidate.is_empty()
            || candidate.len() != self.token.len() * 2
            || !candidate
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return false;
        }
        let given: Vec<u8> = candidate
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|pair| {
                std::str::from_utf8(pair)
                    .ok()
                    .and_then(|s| u8::from_str_radix(s, 16).ok())
            })
            .collect();
        // Constant time over the token's length.
        given.len() == self.token.len()
            && given
                .iter()
                .zip(&self.token)
                .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
                == 0
    }

    fn release(&self) {
        let (tokens, waker) = {
            let mut state = lock(&self.state);
            if state.released {
                return;
            }
            state.released = true;
            let tokens: Vec<CancellationToken> = state.pending.values().cloned().collect();
            (tokens, state.serve_waker.take())
        };
        for t in tokens {
            t.cancel();
        }
        if let Some(w) = waker {
            w.wake();
        }
    }
}

const DECLINED: &str = "{\"ok\":false}";

fn reply_line(answer: Option<&Secret>) -> String {
    match answer {
        None => format!("{DECLINED}\n"),
        Some(secret) => format!(
            "{{\"ok\":true,\"answer\":{}}}\n",
            serde_json::to_string(secret.expose()).unwrap_or_else(|_| "null".to_owned())
        ),
    }
}

fn kind_name(kind: AskpassKind) -> &'static str {
    match kind {
        AskpassKind::Username => "username",
        AskpassKind::Password => "password",
        AskpassKind::Passphrase => "passphrase",
        AskpassKind::HostKey => "hostKey",
        AskpassKind::Other => "other",
    }
}

/// Answers one request line; `None` declines.
async fn answer(shared: &Arc<Shared>, conn: &Conn, line: &[u8]) -> Option<Secret> {
    // A malformed request is declined (the helper then fails and git reports AuthFailed).
    let message: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(line)).ok()?;
    let token = message.get("token").and_then(serde_json::Value::as_str);
    let prompt = message.get("prompt").and_then(serde_json::Value::as_str);
    let (true, Some(prompt)) = (shared.token_matches(token), prompt) else {
        tracing::warn!(reason = "badRequest", "askpass.rejected");
        return None;
    };
    let request = classify_prompt(prompt);
    let cancel = CancellationToken::new();
    let timeout = shared.request_timeout;
    let timer = {
        let cancel = cancel.clone();
        shared.clock.set_timeout(
            timeout,
            Box::new(move || {
                cancel.cancel_with(AppError::timeout(timeout));
            }),
        )
    };
    let id = {
        let mut state = lock(&shared.state);
        let id = state.next_id;
        state.next_id += 1;
        if state.released {
            cancel.cancel();
        }
        state.pending.insert(id, cancel.clone());
        id
    };
    tracing::debug!(
        kind = kind_name(request.kind),
        host = request.host.as_deref().unwrap_or(""),
        "askpass.request"
    );
    let handled = AssertUnwindSafe((shared.handler)(request, cancel.clone())).catch_unwind();
    // The helper hanging up cancels the prompt (the handler is still awaited).
    let hang_up = {
        let cancel = cancel.clone();
        async move {
            let mut buf = [0_u8; 256];
            while let Ok(n) = conn.read(&mut buf).await {
                if n == 0 {
                    break;
                }
            }
            cancel.cancel();
            future::pending::<HandlerOutcome>().await
        }
    };
    let outcome = handled.or(hang_up).await;
    drop(timer);
    lock(&shared.state).pending.remove(&id);
    match outcome {
        Ok(Ok(Some(secret)))
            if !cancel.is_cancelled() && !secret.expose().contains(['\r', '\n', '\0']) =>
        {
            Some(secret)
        }
        Ok(_) => None,
        Err(_) => {
            // A panicking handler is a defect in the caller; the prompt is declined, not the
            // session.
            tracing::error!("askpass.handlerFailed");
            None
        }
    }
}

type HandlerOutcome = std::thread::Result<Result<Option<Secret>>>;

/// Serves one helper connection: one request line, one reply line.
async fn serve_conn(shared: Arc<Shared>, conn: Conn) {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0_u8; 4096];
    let end = loop {
        let n = match conn.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        buffer.extend_from_slice(chunk.get(..n).unwrap_or_default());
        if buffer.len() > MAX_REQUEST_BYTES {
            return;
        }
        if let Some(end) = buffer.iter().position(|b| *b == b'\n') {
            break end;
        }
    };
    let line = buffer.get(..end).unwrap_or_default();
    let secret = answer(&shared, &conn, line).await;
    if conn
        .write_all(reply_line(secret.as_ref()).as_bytes())
        .await
        .is_ok()
    {
        conn.end();
    }
}

/// The listener loop: accepts helpers and serves them concurrently until the session is
/// released, then closes the listener and deletes the helper directory.
async fn serve(shared: Arc<Shared>, listener: Listener, closed: async_channel::Sender<()>) {
    let listener = Arc::new(listener);
    let mut connections: Vec<BoxFuture<'static, ()>> = Vec::new();
    let mut accept: Option<BoxFuture<'static, io::Result<Conn>>> = None;
    poll_fn(|cx| {
        {
            let mut state = lock(&shared.state);
            if state.released {
                return Poll::Ready(());
            }
            state.serve_waker = Some(cx.waker().clone());
        }
        loop {
            let pending = accept.get_or_insert_with(|| {
                let l = Arc::clone(&listener);
                Box::pin(async move { l.accept().await })
            });
            match pending.as_mut().poll(cx) {
                Poll::Ready(Ok(conn)) => {
                    accept = None;
                    connections.push(Box::pin(serve_conn(Arc::clone(&shared), conn)));
                }
                Poll::Ready(Err(e)) => {
                    accept = None;
                    tracing::debug!(error = %e, "askpass.acceptFailed");
                    cx.waker().wake_by_ref();
                    break;
                }
                Poll::Pending => break,
            }
        }
        connections.retain_mut(|c| c.as_mut().poll(cx).is_pending());
        Poll::Pending
    })
    .await;
    drop(accept);
    drop(connections);
    drop(listener);
    if let Err(e) = std::fs::remove_dir_all(&shared.dir)
        && e.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(error = %e, "askpass.cleanupFailed");
    }
    drop(closed);
}

/// One running bridge; see [`AskpassBridge::start`]. Dropping it releases it.
pub struct AskpassBridgeSession {
    env: BTreeMap<String, String>,
    shared: Arc<Shared>,
    closed: async_channel::Receiver<()>,
}

impl fmt::Debug for AskpassBridgeSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AskpassBridgeSession")
            .field("env", &self.env)
            .field("pending", &self.pending())
            .finish_non_exhaustive()
    }
}

impl AskpassBridgeSession {
    /// Stops the listener (pending prompts are cancelled, new connections refused) and deletes
    /// the helper files; idempotent.
    pub fn release(&self) {
        self.shared.release();
    }

    /// Resolves once the listener is closed and the helper directory deleted.
    pub fn closed(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        let rx = self.closed.clone();
        async move {
            let _ = rx.recv().await;
        }
    }
}

impl AskpassSession for AskpassBridgeSession {
    fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    fn pending(&self) -> usize {
        lock(&self.shared.state).pending.len()
    }
}

impl Drop for AskpassBridgeSession {
    fn drop(&mut self) {
        self.shared.release();
    }
}

/// Starts askpass sessions. One session serves any number of git commands; release it when the
/// operation (or the application) ends.
#[derive(Debug, Clone)]
pub struct AskpassBridge {
    deps: AskpassBridgeDeps,
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new().create(path)
}

#[cfg(unix)]
fn write_launcher(path: &Path, script: &str) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(path)?;
    file.write_all(script.as_bytes())?;
    file.sync_all()
}

#[cfg(not(unix))]
fn write_launcher(path: &Path, script: &str) -> io::Result<()> {
    std::fs::write(path, script)
}

impl AskpassBridge {
    /// A bridge over `deps`.
    pub fn new(deps: AskpassBridgeDeps) -> Self {
        Self { deps }
    }

    /// Creates the helper files and the listener, hands the listener to
    /// [`AskpassBridgeDeps::spawn`] and returns the session.
    ///
    /// # Errors
    ///
    /// `Io` when the randomness, the directory, the launcher or the listener cannot be created
    /// (nothing is left behind), or `InvalidArgument` when the runtime path is not UTF-8 or
    /// contains control characters (it cannot be written on one launcher line).
    pub fn start(&self, handler: AskpassHandler) -> Result<AskpassBridgeSession> {
        let d = &self.deps;
        let runtime_ok = d
            .runtime
            .executable
            .to_str()
            .is_some_and(|p| !has_control(p))
            && d.runtime.args.iter().all(|a| !has_control(a));
        if !runtime_ok {
            return Err(invalid_runtime());
        }
        let suffix = d.random.bytes(6)?;
        let dir = d
            .tmp_dir
            .join(format!("gitaverse-askpass-{}", hex(&suffix)));
        create_private_dir(&dir).map_err(|e| {
            io_error(
                "error.askpass.directory",
                "The askpass directory could not be created.",
                &e,
            )
        })?;
        match self.prepare(&dir, handler) {
            Ok(session) => Ok(session),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    fn prepare(&self, dir: &Path, handler: AskpassHandler) -> Result<AskpassBridgeSession> {
        let d = &self.deps;
        let token = d.random.bytes(32)?;
        let request_timeout = d.request_timeout.unwrap_or(DEFAULT_REQUEST_TIMEOUT);
        let listen_error = |e: &io::Error| {
            io_error(
                "error.askpass.listen",
                "The askpass listener could not be started.",
                e,
            )
        };
        let helper_timeout = request_timeout + HELPER_EXTRA_WAIT;
        // A runtime without arguments is the helper binary itself (`gitaverse-askpass`), which
        // git and ssh can run directly on POSIX: no launcher is written, so nothing freshly
        // written is ever executed and a fork in another thread of the host (which inherits the
        // write descriptor until its exec) cannot make git's exec fail with ETXTBSY. The timeout
        // travels in the environment instead. Windows keeps the `sh` launcher (MSYS rules), as
        // does a runtime with arguments (`GIT_ASKPASS` names one program without arguments).
        let direct = d.platform != Platform::Win32 && d.runtime.args.is_empty();
        let program = if direct {
            d.runtime
                .executable
                .to_str()
                .ok_or_else(invalid_runtime)?
                .to_owned()
        } else {
            let launcher = dir.join("askpass.sh");
            let script = launcher_script(d.platform, &d.runtime, helper_timeout);
            write_launcher(&launcher, &script).map_err(|e| listen_error(&e))?;
            launcher
                .to_str()
                .ok_or_else(|| listen_error(&io::Error::from(io::ErrorKind::InvalidData)))?
                .to_owned()
        };
        let (listener, address) = listen(d.platform, dir).map_err(|e| listen_error(&e))?;
        let mut env = BTreeMap::from([
            ("GIT_ASKPASS".to_owned(), program.clone()),
            ("SSH_ASKPASS".to_owned(), program),
            ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
            (ASKPASS_SOCKET_ENV.to_owned(), address),
            (ASKPASS_TOKEN_ENV.to_owned(), hex(&token)),
        ]);
        if direct {
            env.insert(
                ASKPASS_TIMEOUT_ENV.to_owned(),
                helper_timeout.as_millis().to_string(),
            );
        }
        let shared = Arc::new(Shared {
            token,
            handler,
            clock: Arc::clone(&d.clock),
            request_timeout,
            dir: dir.to_path_buf(),
            state: Mutex::new(SessionState::default()),
        });
        let (closed_tx, closed_rx) = async_channel::bounded::<()>(1);
        (d.spawn)(Box::pin(serve(Arc::clone(&shared), listener, closed_tx)));
        Ok(AskpassBridgeSession {
            env,
            shared,
            closed: closed_rx,
        })
    }
}

impl AskpassStarterPort for AskpassBridge {
    fn start<'a>(
        &'a self,
        handler: AskpassHandler,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<dyn AskpassSession>>> {
        let started = opts.cancel.check().and_then(|()| {
            AskpassBridge::start(self, handler).map(|s| Arc::new(s) as Arc<dyn AskpassSession>)
        });
        Box::pin(std::future::ready(started))
    }
}

#[cfg(test)]
mod tests {
    //! The `scripts` cases of `remote/askpass-bridge.test.ts` (the bridge cases need sockets
    //! and live in `tests/askpass_bridge.rs`).

    use super::*;

    fn runtime(exe: &str, args: &[&str]) -> AskpassRuntime {
        AskpassRuntime {
            executable: PathBuf::from(exe),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    const WAIT: Duration = Duration::from_millis(1234);

    #[test]
    fn posix_launcher_quotes_paths_and_runs_the_helper_with_the_runtime() {
        let s = launcher_script(
            Platform::Linux,
            &runtime("/opt/my node/node's", &["/tmp/a b/askpass.cjs"]),
            WAIT,
        );
        assert_eq!(
            s,
            "#!/bin/sh\nGITAVERSE_ASKPASS_TIMEOUT_MS=1234 exec '/opt/my node/node'\\''s' '/tmp/a b/askpass.cjs' \"$@\"\n"
        );
    }

    #[test]
    fn windows_launcher_is_an_sh_script_never_cmd_forward_slashes_no_msys_conversion() {
        let s = launcher_script(
            Platform::Win32,
            &runtime("C:\\Program Files\\n'x\\node.exe", &["C:\\t\\askpass.cjs"]),
            WAIT,
        );
        assert_eq!(
            s,
            "#!/bin/sh\nMSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' GITAVERSE_ASKPASS_TIMEOUT_MS=1234 exec 'C:/Program Files/n'\\''x/node.exe' 'C:/t/askpass.cjs' \"$@\"\n"
        );
    }

    #[test]
    fn windows_runtime_paths_with_percent_and_quotes_are_quoted_for_sh_not_refused() {
        let s = launcher_script(
            Platform::Win32,
            &runtime("C:\\100%\\\"n\"\\node.exe", &["C:\\t\\a.cjs"]),
            WAIT,
        );
        assert!(s.contains("exec 'C:/100%/\"n\"/node.exe' 'C:/t/a.cjs' \"$@\""));
    }

    #[test]
    fn no_launcher_expands_its_arguments_through_cmd_exe_syntax() {
        for platform in [Platform::Win32, Platform::Linux, Platform::Darwin] {
            let s = launcher_script(
                platform,
                &runtime("C:\\n\\node.exe", &["C:\\t\\askpass.cjs"]),
                WAIT,
            );
            assert!(s.starts_with("#!/bin/sh\n"));
            for bad in ["%*", "%0", "%1", "%9", "@echo", "\r"] {
                assert!(!s.contains(bad), "{bad} in {s}");
            }
            assert!(s.contains("\"$@\""));
        }
    }

    #[test]
    fn the_helper_reads_its_address_and_token_from_the_environment_and_has_a_timeout() {
        assert_eq!(ASKPASS_SOCKET_ENV, "GITAVERSE_ASKPASS_SOCKET");
        assert_eq!(ASKPASS_TOKEN_ENV, "GITAVERSE_ASKPASS_TOKEN");
        let s = launcher_script(Platform::Linux, &runtime("/h", &[]), WAIT);
        assert!(s.contains("GITAVERSE_ASKPASS_TIMEOUT_MS=1234"));
    }

    #[test]
    fn replies_are_one_json_line_and_carry_the_answer_only_when_given() {
        assert_eq!(reply_line(None), "{\"ok\":false}\n");
        let line = reply_line(Some(&Secret::new("fake-answer-\"q\"")));
        let v: serde_json::Value = serde_json::from_str(line.trim_end()).expect("JSON");
        assert_eq!(v["ok"], true);
        assert_eq!(v["answer"], "fake-answer-\"q\"");
    }
}
