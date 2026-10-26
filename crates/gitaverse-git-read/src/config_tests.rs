//! Port of `read/config.test.ts`. The TS row with an unknown scope (`'system' as 'local'`) has
//! no Rust input: `ConfigScope` is an enum.

use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::ConfigScope;
use serde_json::json;

use crate::test_support::{err_code, repo, unwrap};
use crate::test_util::unit;

fn entry(scope: &str, origin: &str, key: &str, value: &str) -> String {
    format!("{scope}\0{origin}\0{key}\n{value}\0")
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn json<T: serde::Serialize>(x: &T) -> serde_json::Value {
    serde_json::to_value(x).unwrap()
}

const LIST: [&str; 4] = ["--list", "-z", "--show-scope", "--show-origin"];

#[test]
fn list_repo_one_list_z_show_scope_show_origin_without_the_command_scope() {
    let u = unit();
    u.spawner.on(["config", "--list"]).stdout(format!(
        "{}{}{}",
        entry("global", "file:/home/u/.gitconfig", "user.name", "Ann"),
        entry("local", "file:.git/config", "core.bare", "false"),
        entry("command", "command line:", "core.quotepath", "false"),
    ));
    let list = unwrap(smol::block_on(u.engine.config.list(Some(&repo()), &o())));
    assert_eq!(
        json(&list),
        json!([
            { "scope": "global", "origin": "file:/home/u/.gitconfig", "key": "user.name", "value": "Ann" },
            { "scope": "local", "origin": "file:.git/config", "key": "core.bare", "value": "false" },
        ])
    );
    assert_eq!(
        u.args(0),
        ["config", "--list", "-z", "--show-scope", "--show-origin"]
    );
    assert_eq!(u.calls()[0].spec.cwd, Some("/repo".into()));
}

#[test]
fn list_none_system_and_global_separately_a_missing_file_is_an_empty_scope() {
    let u = unit();
    u.spawner
        .on(["config", "--system"])
        .stderr("fatal: unable to read config file '/etc/gitconfig': No such file or directory\n")
        .exit(128);
    u.spawner.on(["config", "--global"]).stdout(entry(
        "global",
        "file:/h/.gitconfig",
        "user.email",
        "a@b",
    ));
    let list = unwrap(smol::block_on(u.engine.config.list(None, &o())));
    let keys: Vec<&str> = list.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(keys, ["user.email"]);
    let mut system = vec!["config", "--system"];
    system.extend(LIST);
    let mut global = vec!["config", "--global"];
    global.extend(LIST);
    assert_eq!(u.args(0), system);
    assert_eq!(u.args(1), global);
    assert_eq!(u.calls()[0].spec.cwd, None);
}

#[test]
fn list_none_other_exit_128_failures_are_git_failed_git_errors_propagate() {
    let u = unit();
    u.spawner
        .on(["config", "--system"])
        .stderr(format!(
            "{}\nfatal: bad config line 3 in file /etc/gitconfig\n",
            "x".repeat(10_000)
        ))
        .exit(128);
    let failed = smol::block_on(u.engine.config.list(None, &o())).unwrap_err();
    assert_eq!(failed.code(), ErrorCode::GitFailed);
    let tail = failed.details().stderr_tail().unwrap_or_default();
    assert!(tail.len() <= 4096);
    assert!(tail.contains("bad config line 3"));
    u.spawner.on(["config", "--system"]).stdout("");
    u.spawner
        .on(["config", "--global"])
        .stderr("fatal: boom\n")
        .exit(3);
    assert_eq!(
        err_code(smol::block_on(u.engine.config.list(None, &o()))),
        ErrorCode::GitFailed
    );
    u.spawner.on(["config", "--list"]).stdout("weird\0");
    assert_eq!(
        err_code(smol::block_on(u.engine.config.list(Some(&repo()), &o()))),
        ErrorCode::ParseError
    );
}

#[test]
fn get_the_z_value_multi_line_kept_none_on_exit_1() {
    let u = unit();
    u.spawner
        .on(["config", "-z", "--get"])
        .stdout("line one\nline two\0");
    assert_eq!(
        unwrap(smol::block_on(u.engine.config.get(
            &repo(),
            "alias.multi",
            &o()
        ))),
        Some("line one\nline two".to_owned())
    );
    assert_eq!(
        u.args(0),
        ["config", "-z", "--get", "--end-of-options", "alias.multi"]
    );
    u.spawner.on(["config", "-z", "--get"]).exit(1);
    assert_eq!(
        unwrap(smol::block_on(u.engine.config.get(&repo(), "x.y", &o()))),
        None
    );
}

#[test]
fn set_unset_per_scope_values_starting_with_dash_stay_data_unsetting_a_missing_key_succeeds() {
    let u = unit();
    u.spawner.on(["config", "--local"]).exit(0);
    u.spawner.on(["config", "--global"]).exit(0);
    u.spawner
        .on(["config", "--worktree", "--unset-all"])
        .exit(5);
    let config = &u.engine.config;
    unwrap(smol::block_on(config.set(
        &repo(),
        "a.b",
        "-value",
        ConfigScope::Local,
        &o(),
    )));
    unwrap(smol::block_on(config.set(
        &repo(),
        "Section.Sub Section.key",
        "v",
        ConfigScope::Global,
        &o(),
    )));
    unwrap(smol::block_on(config.unset(
        &repo(),
        "a.b",
        ConfigScope::Worktree,
        &o(),
    )));
    assert_eq!(
        u.args(0),
        ["config", "--local", "--end-of-options", "a.b", "-value"]
    );
    assert_eq!(
        u.args(1),
        [
            "config",
            "--global",
            "--end-of-options",
            "Section.Sub Section.key",
            "v",
        ]
    );
    assert_eq!(
        u.args(2),
        [
            "config",
            "--worktree",
            "--unset-all",
            "--end-of-options",
            "a.b"
        ]
    );
    // Writes are not read-only commands.
    assert!(!u.calls()[0].spec.env.contains_key("GIT_OPTIONAL_LOCKS"));
}

#[test]
fn a_locked_config_file_is_io_other_failures_propagate() {
    let u = unit();
    let locked = "error: could not lock config file .git/config: File exists\n";
    u.spawner.on(["config", "--local"]).stderr(locked).exit(255);
    let config = &u.engine.config;
    let e = smol::block_on(config.set(&repo(), "a.b", "c", ConfigScope::Local, &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
    u.spawner.on(["config", "--local"]).stderr(locked).exit(255);
    assert_eq!(
        err_code(smol::block_on(config.unset(
            &repo(),
            "a.b",
            ConfigScope::Local,
            &o()
        ))),
        ErrorCode::Io
    );
    u.spawner
        .on(["config", "--local"])
        .stderr("fatal: not in a git directory\n")
        .exit(128);
    assert_ne!(
        err_code(smol::block_on(config.set(
            &repo(),
            "a.b",
            "c",
            ConfigScope::Local,
            &o()
        ))),
        ErrorCode::Io
    );
}

#[test]
fn invalid_keys_scopes_values_and_credential_keys_are_refused_before_spawning() {
    let u = unit();
    let config = &u.engine.config;
    for key in [
        "", "a", "-a.b", "a.b\n", "a..", ".b", "a.", "a.1b", "a b.c", "a.b_c",
    ] {
        assert_eq!(
            err_code(smol::block_on(config.get(&repo(), key, &o()))),
            ErrorCode::InvalidArgument,
            "{key:?}"
        );
    }
    assert_eq!(
        err_code(smol::block_on(config.set(
            &repo(),
            "a.b",
            "nul\0",
            ConfigScope::Local,
            &o()
        ))),
        ErrorCode::InvalidArgument
    );
    for key in [
        "remote.origin.password",
        "github.token",
        "x.clientSecret",
        "credential.https://h.helper",
        "credential.username",
    ] {
        assert_eq!(
            err_code(smol::block_on(config.set(
                &repo(),
                key,
                "v",
                ConfigScope::Local,
                &o()
            ))),
            ErrorCode::InvalidArgument,
            "{key}"
        );
        assert_eq!(
            err_code(smol::block_on(config.unset(
                &repo(),
                key,
                ConfigScope::Local,
                &o()
            ))),
            ErrorCode::InvalidArgument,
            "{key}"
        );
    }
    assert_eq!(
        err_code(smol::block_on(config.set(
            &repo(),
            "remote.origin.url",
            "https://user:pw@host/x",
            ConfigScope::Local,
            &o(),
        ))),
        ErrorCode::InvalidArgument
    );
    assert!(u.calls().is_empty());
}

#[test]
fn aborted_signals_are_cancelled() {
    let u = unit();
    let token = CancellationToken::new();
    token.cancel();
    let c = CallOptions::with_cancel(token);
    let config = &u.engine.config;
    assert_eq!(
        err_code(smol::block_on(config.list(None, &c))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(config.get(&repo(), "a.b", &c))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(config.set(
            &repo(),
            "a.b",
            "c",
            ConfigScope::Local,
            &c
        ))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(config.unset(
            &repo(),
            "a.b",
            ConfigScope::Local,
            &c
        ))),
        ErrorCode::Cancelled
    );
}
