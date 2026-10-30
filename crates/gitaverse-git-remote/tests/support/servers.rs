//! Local git servers for integration tests (port of `remote/__fixtures__/servers.ts`), bound to
//! 127.0.0.1 on ephemeral ports and serving bare repositories from a fixture directory. Nothing
//! here touches the network beyond loopback.
//!
//! - [`start_http_git_server`]: `git http-backend` (CGI) behind a minimal HTTP/1.1 server that
//!   demands HTTP Basic authentication with one fake user/token pair.
//! - [`start_git_daemon`]: `git daemon --export-all` (the `git://` protocol).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// One request the HTTP server saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenRequest {
    pub method: String,
    pub path: String,
    /// The authenticated user, `None` when the credentials were missing or wrong.
    pub user: Option<String>,
}

/// A running local HTTP git server; dropping it stops it.
pub struct HttpGitServer {
    /// Base URL; append `/<repo>.git`.
    pub url: String,
    pub requests: Arc<Mutex<Vec<SeenRequest>>>,
    stop: Arc<AtomicBool>,
    port: u16,
}

impl HttpGitServer {
    pub fn requests(&self) -> Vec<SeenRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for HttpGitServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

struct Request {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut parts = line.trim_end().split(' ');
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = BTreeMap::new();
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (k, v) = h.split_once(':')?;
        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
    }
    let mut body = Vec::new();
    if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.eq_ignore_ascii_case("chunked"))
    {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size).ok()?;
            let n = usize::from_str_radix(size.trim().split(';').next()?, 16).ok()?;
            if n == 0 {
                let mut end = String::new();
                reader.read_line(&mut end).ok()?;
                break;
            }
            let mut chunk = vec![0; n];
            reader.read_exact(&mut chunk).ok()?;
            body.extend_from_slice(&chunk);
            let mut crlf = [0; 2];
            reader.read_exact(&mut crlf).ok()?;
        }
    } else if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        body = vec![0; len];
        reader.read_exact(&mut body).ok()?;
    }
    Some(Request {
        method,
        target,
        headers,
        body,
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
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

struct HttpConfig {
    git: OsString,
    root: PathBuf,
    env: BTreeMap<String, String>,
    expected: String,
    user: String,
}

fn serve_connection(stream: TcpStream, config: &HttpConfig, requests: &Mutex<Vec<SeenRequest>>) {
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let mut writer = writer;
    let mut reader = BufReader::new(stream);
    let Some(req) = read_request(&mut reader) else {
        return;
    };
    let (path, query) = req
        .target
        .split_once('?')
        .unwrap_or((req.target.as_str(), ""));
    let authorized = req.headers.get("authorization") == Some(&config.expected);
    let user = authorized.then(|| config.user.clone());
    requests.lock().unwrap().push(SeenRequest {
        method: req.method.clone(),
        path: path.to_owned(),
        user: user.clone(),
    });
    if user.is_none() {
        let body = "auth required\n";
        let _ = write!(
            writer,
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"gitaverse-test\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = writer.flush();
        let _ = writer.shutdown(Shutdown::Both);
        return;
    }
    let mut cmd = Command::new(&config.git);
    cmd.arg("http-backend")
        .env_clear()
        .envs(&config.env)
        .env("GIT_PROJECT_ROOT", &config.root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", &req.method)
        .env("PATH_INFO", percent_decode(path))
        .env("QUERY_STRING", query)
        .env(
            "CONTENT_TYPE",
            req.headers.get("content-type").cloned().unwrap_or_default(),
        )
        .env("REMOTE_USER", &config.user)
        .env("REMOTE_ADDR", "127.0.0.1")
        .env("CONTENT_LENGTH", req.body.len().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(enc) = req.headers.get("content-encoding") {
        cmd.env("HTTP_CONTENT_ENCODING", enc);
    }
    if let Some(proto) = req.headers.get("git-protocol") {
        cmd.env("HTTP_GIT_PROTOCOL", proto);
    }
    let Ok(mut child) = cmd.spawn() else {
        let _ = writer.write_all(
            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let body = req.body;
        thread::spawn(move || {
            let _ = stdin.write_all(&body);
        });
    }
    let mut out = Vec::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_end(&mut out);
    }
    let _ = child.wait();
    let split = out
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| (at, 4))
        .or_else(|| out.windows(2).position(|w| w == b"\n\n").map(|at| (at, 2)));
    let Some((at, sep)) = split else {
        let _ = writer.write_all(
            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    let head = String::from_utf8_lossy(&out[..at]).into_owned();
    let body = &out[at + sep..];
    let mut status = "200 OK".to_owned();
    let mut headers = String::new();
    for line in head.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case("status") {
            v.trim().clone_into(&mut status);
        } else {
            let _ = write!(headers, "{}: {}\r\n", k.trim(), v.trim());
        }
    }
    let _ = write!(
        writer,
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = writer.write_all(body);
    let _ = writer.flush();
    let _ = writer.shutdown(Shutdown::Both);
}

/// Starts an HTTP smart-protocol server with Basic auth over `git http-backend`.
pub fn start_http_git_server(
    git: &OsString,
    root: &Path,
    env: &BTreeMap<String, String>,
    user: &str,
    password: &str,
) -> HttpGitServer {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().expect("address").port();
    let config = Arc::new(HttpConfig {
        git: git.clone(),
        root: root.to_path_buf(),
        env: env.clone(),
        expected: format!("Basic {}", base64(format!("{user}:{password}").as_bytes())),
        user: user.to_owned(),
    });
    let requests: Arc<Mutex<Vec<SeenRequest>>> = Arc::default();
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (config, requests, stop) = (
            Arc::clone(&config),
            Arc::clone(&requests),
            Arc::clone(&stop),
        );
        thread::spawn(move || {
            for stream in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let (config, requests) = (Arc::clone(&config), Arc::clone(&requests));
                thread::spawn(move || serve_connection(stream, &config, &requests));
            }
        });
    }
    HttpGitServer {
        url: format!("http://127.0.0.1:{port}"),
        requests,
        stop,
        port,
    }
}

/// A running `git daemon`; dropping it kills it.
pub struct GitDaemon {
    /// Base URL; append `/<repo>.git`.
    pub url: String,
    child: Child,
}

impl Drop for GitDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    let l = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    l.local_addr().expect("address").port()
}

/// Starts `git daemon` serving `root` on 127.0.0.1.
///
/// Runs `<exec-path>/git-daemon` itself: `git daemon` starts it as a child process, so killing
/// `git` would leave the daemon running after the test.
pub fn start_git_daemon(git: &OsString, root: &Path, env: &BTreeMap<String, String>) -> GitDaemon {
    let exec_path = Command::new(git)
        .arg("--exec-path")
        .env_clear()
        .envs(env)
        .output()
        .expect("git --exec-path runs");
    let daemon =
        PathBuf::from(String::from_utf8_lossy(&exec_path.stdout).trim()).join("git-daemon");
    for _ in 0..5 {
        let port = free_port();
        let mut child = Command::new(&daemon)
            .args([
                "--reuseaddr",
                "--listen=127.0.0.1",
                &format!("--port={port}"),
                "--export-all",
                "--informative-errors",
                &format!("--base-path={}", root.display()),
            ])
            .arg(root)
            .env_clear()
            .envs(env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("git daemon spawns");
        for _ in 0..100 {
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return GitDaemon {
                    url: format!("git://127.0.0.1:{port}"),
                    child,
                };
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    panic!("git daemon did not start");
}
