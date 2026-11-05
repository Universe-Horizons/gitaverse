//! `ClaudeCodeCli` over the real OS process spawner with a fake `claude`: a shell script in a
//! temporary directory, placed on an injected search path. The script records its argv, its
//! working directory, its stdin and the credential variables it sees, then prints canned JSON.
//! The real `claude` and the network are never used.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    reason = "process tests: assertions, and the fake program is written with std::fs"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gitaverse_adapter_claude::{CLI_REASON, ClaudeCodeCli, ClaudeCodeOptions, MAYBE_CHARGED};
use gitaverse_adapter_os::{OsProcessSpawner, SystemClock};
use gitaverse_kernel::{CallOptions, CancellationToken, DetailValue, ErrorCode, Secret};
use gitaverse_ports::{
    BackendLogin, BackendStatus, Effort, LanguageModelPort, ModelRequest, ModelStopReason,
    TextBlock,
};
use gitaverse_testing::{FakeEnv, FakeEnvOptions};
use serde_json::json;

const SCRIPT: &str = r#"#!/bin/sh
dir=$(dirname "$0")
: > "$dir/argv"
for a in "$@"; do printf '%s\000' "$a" >> "$dir/argv"; done
printf '%s' "$PWD" > "$dir/cwd"
printf 'KEY=%s TOK=%s MAXOUT=%s' "${ANTHROPIC_API_KEY-unset}" "${ANTHROPIC_AUTH_TOKEN-unset}" "${CLAUDE_CODE_MAX_OUTPUT_TOKENS-unset}" > "$dir/env"
case "$1" in
  --version) echo "9.9.9 (Claude Code)"; exit 0 ;;
  auth) cat "$dir/auth.json"; exit "$(cat "$dir/auth.exit")" ;;
esac
for a in "$@"; do
  if [ "$a" = "--bare" ]; then
    echo '{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}'
    exit 1
  fi
done
[ "$1" = "-p" ] || { echo "not print mode" >&2; exit 64; }
cat > "$dir/stdin"
mode=$(cat "$dir/mode")
if [ "$mode" = "hang" ]; then exec sleep 30; fi
cat "$dir/out"
echo "a note on stderr" >&2
exit "$(cat "$dir/exit")"
"#;

struct Rig {
    dir: tempfile::TempDir,
    tmp: tempfile::TempDir,
    cli: ClaudeCodeCli,
}

impl Rig {
    fn new(timeout: Duration) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let program = dir.path().join("claude");
        std::fs::write(&program, SCRIPT).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = FakeEnv::with_options(FakeEnvOptions {
            vars: vec![
                (
                    "ANTHROPIC_API_KEY".into(),
                    // Assembled at run time, so no key-shaped literal sits in the source.
                    Some(["sk", "ant", "sentinel-cli-not-real"].join("-")),
                ),
                ("ANTHROPIC_AUTH_TOKEN".into(), Some("sentinel-token".into())),
                ("PATH".into(), Some("/nonexistent-real-path".into())),
            ],
            home_dir: Some(tmp.path().join("home")),
            tmp_dir: Some(tmp.path().to_path_buf()),
            ..FakeEnvOptions::default()
        });
        let search = format!("{}:/usr/bin:/bin", dir.path().display());
        let cli = ClaudeCodeCli::with_options(
            Arc::new(OsProcessSpawner::new()),
            Arc::new(env),
            Arc::new(SystemClock::new()),
            ClaudeCodeOptions {
                search_path: Some(search),
                timeout,
                probe_timeout: Duration::from_secs(10),
                ..ClaudeCodeOptions::default()
            },
        );
        let rig = Self { dir, tmp, cli };
        rig.answer("normal", &success().to_string(), 0);
        rig.auth(
            &json!({"loggedIn": true, "authMethod": "claude.ai", "email": "a@b.example"}),
            0,
        );
        rig
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn answer(&self, mode: &str, out: &str, exit: i32) {
        std::fs::write(self.file("mode"), mode).unwrap();
        std::fs::write(self.file("out"), out).unwrap();
        std::fs::write(self.file("exit"), exit.to_string()).unwrap();
    }

    fn auth(&self, v: &serde_json::Value, exit: i32) {
        std::fs::write(self.file("auth.json"), v.to_string()).unwrap();
        std::fs::write(self.file("auth.exit"), exit.to_string()).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.file(name)).unwrap_or_default()
    }

    fn argv(&self) -> Vec<String> {
        let raw = self.read("argv");
        // Every argument ends with a NUL, so empty arguments survive the split.
        let mut parts: Vec<String> = raw.split('\0').map(str::to_owned).collect();
        parts.pop();
        parts
    }

    fn send(&self, opts: &CallOptions) -> gitaverse_kernel::Result<gitaverse_ports::ModelResponse> {
        smol::block_on(self.cli.messages(&request(), &Secret::new(""), opts))
    }

    /// Entries left in the temporary directory (the private working directories).
    fn leftovers(&self) -> Vec<String> {
        std::fs::read_dir(self.tmp.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("gitaverse-claude-"))
            .collect()
    }
}

fn request() -> ModelRequest {
    ModelRequest {
        model: "claude-opus-5-5".to_owned(),
        effort: Effort::Low,
        max_tokens: 8_000,
        system: vec![TextBlock::new("rules line 1\nrules line 2")],
        user: vec![
            TextBlock::new("<gitaverse-data>\n+ fn added() {}\n</gitaverse-data>"),
            TextBlock::new("Produce the JSON."),
        ],
        output_schema: Some(Arc::from(r#"{"type":"object"}"#)),
        fallback: false,
        max_budget_micro_usd: Some(500_000),
    }
}

fn success() -> serde_json::Value {
    json!({
        "type": "result", "subtype": "success", "is_error": false,
        "result": "ignored", "structured_output": {"verdict": {"summary": "ok"}},
        "stop_reason": "tool_use", "num_turns": 2, "session_id": "s-1",
        "total_cost_usd": 0.01028,
        "usage": {"input_tokens": 2, "cache_creation_input_tokens": 1099,
                  "cache_read_input_tokens": 0, "output_tokens": 74},
        "modelUsage": {"claude-opus-5-5": {"costUSD": 0.01028}},
        "api_error_status": null, "terminal_reason": "completed"
    })
}

fn cli_reason(e: &gitaverse_kernel::AppError) -> Option<&str> {
    e.details().get(CLI_REASON).and_then(DetailValue::as_str)
}

fn charged(e: &gitaverse_kernel::AppError) -> Option<bool> {
    e.details()
        .get(MAYBE_CHARGED)
        .and_then(DetailValue::as_bool)
}

fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

#[test]
fn a_success_sends_the_prompt_on_stdin_with_the_locked_down_argv() {
    let r = Rig::new(Duration::from_secs(30));
    let res = r.send(&CallOptions::default()).unwrap();
    assert_eq!(res.stop, ModelStopReason::EndTurn);
    assert!(res.text.contains("\"summary\":\"ok\""));
    assert_eq!(res.reported_cost_micro_usd, Some(10_280));
    assert_eq!(res.usage.cache_creation, 1099);

    let argv = r.argv();
    assert_eq!(argv.first().map(String::as_str), Some("-p"));
    assert!(!argv.iter().any(|a| a == "--bare"));
    for flag in ["--strict-mcp-config", "--no-session-persistence"] {
        assert!(argv.iter().any(|a| a == flag), "{flag}");
    }
    let after = |f: &str| {
        let i = argv.iter().position(|a| a == f).unwrap();
        argv[i + 1].clone()
    };
    assert_eq!(after("--tools"), "");
    assert_eq!(after("--setting-sources"), "");
    assert_eq!(after("--model"), "claude-opus-5-5");
    assert_eq!(after("--effort"), "low");
    assert_eq!(after("--max-budget-usd"), "0.50");
    assert_eq!(after("--system-prompt"), "rules line 1\nrules line 2");
    assert!(
        !argv.iter().any(|a| a.contains("fn added")),
        "the prompt is not in argv"
    );
    assert_eq!(
        r.read("stdin"),
        "<gitaverse-data>\n+ fn added() {}\n</gitaverse-data>\n\nProduce the JSON."
    );

    let cwd = r.read("cwd");
    // The script prints the resolved path: on macOS the temporary directory lives behind the
    // `/var` -> `/private/var` symlink.
    let tmp = std::fs::canonicalize(r.tmp.path()).expect("canonical temporary directory");
    assert!(
        cwd.starts_with(&tmp.to_string_lossy().into_owned()),
        "a private directory under the temporary directory: {cwd}"
    );
    assert!(!exists(&cwd), "the working directory is deleted afterwards");
    assert!(r.leftovers().is_empty(), "the working directory is gone");
}

#[test]
fn the_child_never_sees_the_anthropic_key_or_token() {
    let r = Rig::new(Duration::from_secs(30));
    r.send(&CallOptions::default()).unwrap();
    assert_eq!(r.read("env"), "KEY=unset TOK=unset MAXOUT=8000");
}

#[test]
fn is_error_and_not_logged_in_map_to_their_kinds() {
    let r = Rig::new(Duration::from_secs(30));
    r.answer(
        "normal",
        &json!({"type": "result", "subtype": "success", "is_error": true,
                "result": "Not logged in · Please run /login"})
        .to_string(),
        1,
    );
    let e = r.send(&CallOptions::default()).unwrap_err();
    assert_eq!(cli_reason(&e), Some("not_logged_in"));
    assert_eq!(e.code(), ErrorCode::AuthFailed);

    r.answer(
        "normal",
        &json!({"type": "result", "subtype": "error_during_execution", "is_error": true,
                "result": "boom", "total_cost_usd": 0.002})
        .to_string(),
        1,
    );
    let e = r.send(&CallOptions::default()).unwrap_err();
    assert_eq!(cli_reason(&e), Some("failed"));
    assert_eq!(charged(&e), Some(true));
    assert_eq!(
        e.details()
            .get("costMicroUsd")
            .and_then(DetailValue::as_i64),
        Some(2000)
    );
}

#[test]
fn a_missing_structured_output_is_reported_as_no_answer() {
    let r = Rig::new(Duration::from_secs(30));
    let mut v = success();
    v.as_object_mut().unwrap().remove("structured_output");
    r.answer("normal", &v.to_string(), 0);
    let res = r.send(&CallOptions::default()).unwrap();
    assert_eq!(
        res.stop,
        ModelStopReason::Other {
            reason: "no_structured_output".into()
        }
    );
}

#[test]
fn a_nonzero_exit_without_json_reports_the_exit_and_stderr() {
    let r = Rig::new(Duration::from_secs(30));
    r.answer("normal", "", 3);
    let e = r.send(&CallOptions::default()).unwrap_err();
    assert_eq!(cli_reason(&e), Some("exited"));
    let how = format!("{:?}", e.message().param("how"));
    assert!(how.contains("code 3"), "{how}");
    assert!(format!("{:?}", e.message().param("stderr")).contains("a note on stderr"));
    assert_eq!(charged(&e), Some(true));
    r.answer("normal", "garbage", 0);
    let e = r.send(&CallOptions::default()).unwrap_err();
    assert_eq!(cli_reason(&e), Some("bad_output"));
    assert!(r.leftovers().is_empty(), "the working directory is gone");
}

#[test]
fn a_hung_cli_is_killed_at_the_deadline() {
    let r = Rig::new(Duration::from_millis(400));
    r.answer("hang", "", 0);
    let started = std::time::Instant::now();
    let e = r.send(&CallOptions::default()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout);
    assert_eq!(cli_reason(&e), Some("timeout"));
    assert_eq!(charged(&e), Some(true));
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(r.leftovers().is_empty(), "the working directory is gone");
}

#[test]
fn cancel_kills_the_child() {
    let r = Rig::new(Duration::from_secs(60));
    r.answer("hang", "", 0);
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let started = std::time::Instant::now();
    let (result, ()) = smol::block_on(futures_lite::future::zip(
        r.cli.messages(&request(), &Secret::new(""), &opts),
        async {
            smol::Timer::after(Duration::from_millis(300)).await;
            token.cancel();
        },
    ));
    let e = result.unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(charged(&e), Some(true));
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(r.leftovers().is_empty(), "the working directory is gone");
}

#[test]
fn the_status_reports_version_and_login_without_sending_a_prompt() {
    let r = Rig::new(Duration::from_secs(30));
    let s = smol::block_on(r.cli.status(&CallOptions::default())).unwrap();
    assert_eq!(
        s,
        BackendStatus::Found {
            version: Some("9.9.9 (Claude Code)".into()),
            login: BackendLogin::LoggedIn,
            auth_method: Some("claude.ai".into()),
        }
    );
    assert!(!r.file("stdin").exists(), "no prompt was run");
    assert!(
        !format!("{s:?}").contains("a@b.example"),
        "never the account"
    );
    r.auth(&json!({"loggedIn": false, "authMethod": "none"}), 1);
    let s = smol::block_on(r.cli.status(&CallOptions::default())).unwrap();
    assert!(matches!(
        s,
        BackendStatus::Found {
            login: BackendLogin::LoggedOut,
            auth_method: None,
            ..
        }
    ));
}

#[test]
fn a_missing_program_is_not_found() {
    let r = Rig::new(Duration::from_secs(30));
    let cli = ClaudeCodeCli::with_options(
        Arc::new(OsProcessSpawner::new()),
        Arc::new(FakeEnv::with_options(FakeEnvOptions {
            tmp_dir: Some(r.tmp.path().to_path_buf()),
            ..FakeEnvOptions::default()
        })),
        Arc::new(SystemClock::new()),
        ClaudeCodeOptions {
            search_path: Some(r.tmp.path().join("empty").display().to_string()),
            ..ClaudeCodeOptions::default()
        },
    );
    let e = smol::block_on(cli.messages(&request(), &Secret::new(""), &CallOptions::default()))
        .unwrap_err();
    assert_eq!(cli_reason(&e), Some("not_found"));
    assert!(e.message().fallback.contains("Claude Code CLI not found"));
    assert_eq!(
        smol::block_on(cli.status(&CallOptions::default())).unwrap(),
        BackendStatus::NotFound
    );
    assert!(r.leftovers().is_empty(), "the working directory is gone");
}

#[test]
fn an_oversized_system_prompt_is_refused_before_spawning() {
    let r = Rig::new(Duration::from_secs(30));
    let mut req = request();
    req.system = vec![TextBlock::new("x".repeat(200 * 1024))];
    let e = smol::block_on(
        r.cli
            .messages(&req, &Secret::new(""), &CallOptions::default()),
    )
    .unwrap_err();
    assert_eq!(cli_reason(&e), Some("argv_too_large"));
    assert!(!r.file("argv").exists(), "nothing was spawned");
}
