//! Rust addition: the `gitaverse-core` binary is its own askpass helper (TS ran
//! `process.execPath` with its helper script). Started with `--gitaverse-askpass-helper` and
//! the prompt, as the core's askpass bridge starts it for git and ssh, it relays the prompt to
//! the session's listener and prints the answer, and does nothing else. The listener here is
//! the test's, on loopback or a Unix socket in a temporary directory; no git, no network.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "binary tests: assertions"
)]

use std::io::{BufRead as _, BufReader};
use std::process::{Command, Output, Stdio};
use std::thread::JoinHandle;

use gitaverse_host::ASKPASS_HELPER_ARG;
use serde_json::{Value, json};

const SOCKET_ENV: &str = "GITAVERSE_ASKPASS_SOCKET";
const TOKEN_ENV: &str = "GITAVERSE_ASKPASS_TOKEN";
const TIMEOUT_ENV: &str = "GITAVERSE_ASKPASS_TIMEOUT_MS";
const TOKEN: &str = "00112233445566778899aabbccddeeff";
const PROMPT: &str = "Password for 'https://user@example.test':";

/// The binary with a clean askpass environment plus `env`.
fn helper(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_gitaverse-core"));
    c.args(args)
        .env_remove(SOCKET_ENV)
        .env_remove(TOKEN_ENV)
        .env_remove(TIMEOUT_ENV)
        .stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

/// Answers one request on `stream` with `reply` and returns the request.
fn serve_one<S: std::io::Read + std::io::Write>(stream: S, reply: &Value) -> Value {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut stream = reader.into_inner();
    let mut out = serde_json::to_vec(reply).unwrap();
    out.push(b'\n');
    stream.write_all(&out).unwrap();
    stream.flush().unwrap();
    serde_json::from_str(line.trim()).unwrap()
}

/// A loopback listener answering one request with `reply`: its address, and the request.
fn tcp_listener(reply: Value) -> (String, JoinHandle<Value>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        serve_one(stream, &reply)
    });
    (format!("tcp:127.0.0.1:{port}"), served)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn in_helper_mode_it_relays_the_prompt_and_prints_the_answer() {
    let (address, served) = tcp_listener(json!({ "ok": true, "answer": "s3cret" }));
    let out = helper(
        &[ASKPASS_HELPER_ARG, PROMPT],
        &[
            (SOCKET_ENV, &address),
            (TOKEN_ENV, TOKEN),
            (TIMEOUT_ENV, "10000"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "s3cret\n");
    assert_eq!(text(&out.stderr), "");
    let request = served.join().unwrap();
    assert_eq!(request, json!({ "v": 1, "token": TOKEN, "prompt": PROMPT }));
}

#[cfg(unix)]
#[test]
fn in_helper_mode_it_reaches_a_unix_socket_listener() {
    let dir = tempfile::Builder::new()
        .prefix("ga-askpass-")
        .tempdir()
        .unwrap();
    let path = dir.path().join("askpass.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let served = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        serve_one(stream, &json!({ "ok": true, "answer": "user name" }))
    });
    let address = path.to_string_lossy().into_owned();
    let out = helper(
        &[
            ASKPASS_HELPER_ARG,
            "Username",
            "for",
            "'https://example.test':",
        ],
        &[(SOCKET_ENV, &address), (TOKEN_ENV, TOKEN)],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "user name\n");
    // The prompt words are joined as git's single argument would be.
    assert_eq!(
        served.join().unwrap()["prompt"],
        "Username for 'https://example.test':"
    );
}

#[test]
fn a_declined_prompt_exits_1_with_nothing_printed() {
    let (address, served) = tcp_listener(json!({ "ok": false }));
    let out = helper(
        &[ASKPASS_HELPER_ARG, PROMPT],
        &[(SOCKET_ENV, &address), (TOKEN_ENV, TOKEN)],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stdout), "");
    assert_eq!(text(&out.stderr), "");
    served.join().unwrap();
}

#[test]
fn helper_mode_without_a_session_fails_closed_and_is_not_a_usage_error() {
    let out = helper(&[ASKPASS_HELPER_ARG, PROMPT], &[]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stdout), "");
    assert_eq!(text(&out.stderr), "");
}

#[test]
fn the_helper_argument_after_a_command_is_not_helper_mode() {
    // Only the first argument selects helper mode; elsewhere it is an unknown option.
    let out = helper(&["doctor", ASKPASS_HELPER_ARG], &[]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).starts_with("error: unknown option"));
}
