//! Port of `process/node-process-spawner.int.test.ts` and of the real-process cases of
//! `process/process.test.ts` (`NodeProcessSpawner (unit)`). The child is this crate's
//! `gitaverse-os-test-child` program (the TS tests ran `node -e <script>`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_lite::StreamExt as _;
use futures_lite::future::block_on;
use gitaverse_adapter_os::{OsProcessSpawner, OsProcessSpawnerOptions};
use gitaverse_kernel::{BoxStream, CallOptions, ErrorCode};
use gitaverse_ports::{
    ChildProcessHandle, KillMode, ProcessSpawnerPort, ProcessSpec, ProcessStdin,
};

const CHILD: &str = env!("CARGO_BIN_EXE_gitaverse-os-test-child");
const IS_WINDOWS: bool = cfg!(windows);

fn child_dir() -> String {
    Path::new(CHILD)
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

/// The test child with `args`, in an environment that holds only `PATH` (to its directory)
/// and `extra`.
fn child(args: &[&str], extra: &[(&str, &str)]) -> ProcessSpec {
    let mut env = BTreeMap::from([("PATH".to_owned(), child_dir())]);
    for (k, v) in extra {
        env.insert((*k).to_owned(), (*v).to_owned());
    }
    ProcessSpec {
        executable: PathBuf::from(CHILD),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        env,
        ..ProcessSpec::default()
    }
}

fn spawner() -> OsProcessSpawner {
    OsProcessSpawner::with_options(OsProcessSpawnerOptions {
        kill_grace: Duration::from_millis(500),
        ..OsProcessSpawnerOptions::default()
    })
}

fn spawn_ok(spec: &ProcessSpec) -> ChildProcessHandle {
    spawner().spawn(spec, &CallOptions::default()).unwrap()
}

async fn collect(mut stream: BoxStream<'static, Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk);
    }
    out
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Output and exit of a handle, streams read concurrently.
fn run(handle: ChildProcessHandle) -> (String, String, gitaverse_ports::ProcessExit) {
    let ChildProcessHandle {
        stdout,
        stderr,
        exit,
        ..
    } = handle;
    let ((out, err), exit) = block_on(futures_lite::future::zip(
        futures_lite::future::zip(collect(stdout), collect(stderr)),
        exit,
    ));
    (text(&out), text(&err), exit)
}

fn ready(stdout: &mut BoxStream<'static, Vec<u8>>) {
    let first = block_on(stdout.next()).expect("the child printed nothing");
    assert!(!first.is_empty());
}

#[cfg(unix)]
fn is_alive(pid: u32) -> bool {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
}

#[cfg(unix)]
fn eventually(mut pred: impl FnMut() -> bool, what: &str) {
    for _ in 0..500 {
        if pred() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("condition not met in time: {what}");
}

// --- NodeProcessSpawner (unit) ------------------------------------------------------------

#[test]
fn passes_env_verbatim_nothing_is_inherited_from_the_parent() {
    let (out, _, exit) = run(spawn_ok(&child(&["env"], &[("ONLY", "this")])));
    assert_eq!(exit.code, Some(0));
    // An instrumented (coverage) test child sets `__LLVM_PROFILE_RT_INIT_ONCE` in its own
    // environment at startup, before it prints it; that one is not inherited.
    let vars: BTreeMap<&str, &str> = out
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| !k.starts_with("__LLVM_PROFILE_"))
        .collect();
    assert_eq!(vars.get("ONLY"), Some(&"this"));
    assert_eq!(vars.get("HOME"), None);
    // Only what we passed (the platform may add a few, e.g. SYSTEMROOT on Windows).
    if !IS_WINDOWS {
        assert_eq!(vars.keys().copied().collect::<Vec<_>>(), ["ONLY", "PATH"]);
    }
}

#[test]
fn never_passes_the_anthropic_credentials_even_when_the_spec_holds_them() {
    // Sentinels set only in the spec under test, never in this process's environment.
    let (out, _, exit) = run(spawn_ok(&child(
        &["env"],
        &[
            ("ANTHROPIC_API_KEY", "sk-ant-sentinel-spawn-not-real"),
            ("anthropic_auth_token", "sentinel-token"),
            ("KEEP", "me"),
        ],
    )));
    assert_eq!(exit.code, Some(0));
    assert!(!out.to_ascii_uppercase().contains("ANTHROPIC_"), "{out}");
    assert!(!out.contains("sk-ant-sentinel"));
    assert!(out.lines().any(|l| l == "KEEP=me"));
}

#[test]
fn passes_arguments_verbatim_no_shell_no_quoting() {
    let args = [
        "a b",
        "\"q\"",
        "'s'",
        "$HOME",
        "`x`",
        "*",
        "ü ñ 文",
        "--x=1",
        "",
    ];
    let mut all = vec!["argv"];
    all.extend(args);
    let (out, _, exit) = run(spawn_ok(&child(&all, &[])));
    let parsed: Vec<String> = serde_json::from_str(&out).unwrap();
    assert_eq!(parsed, args);
    assert_eq!(exit.code, Some(0));
    assert_eq!(exit.signal, None);
}

#[test]
fn returns_cancelled_when_the_signal_already_aborted() {
    let opts = CallOptions::default();
    opts.cancel.cancel();
    let e = spawner()
        .spawn(&child(&["exit", "0"], &[]), &opts)
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

#[test]
fn returns_not_found_for_a_missing_executable_or_cwd() {
    let s = spawner();
    let o = CallOptions::default();
    let missing = ProcessSpec {
        executable: PathBuf::from("definitely-not-a-program-ga"),
        env: BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]),
        ..ProcessSpec::default()
    };
    assert_eq!(
        s.spawn(&missing, &o).unwrap_err().code(),
        ErrorCode::NotFound
    );
    let abs = ProcessSpec {
        executable: PathBuf::from("/nonexistent/ga/bin"),
        ..ProcessSpec::default()
    };
    assert_eq!(s.spawn(&abs, &o).unwrap_err().code(), ErrorCode::NotFound);
    let cwd = ProcessSpec {
        cwd: Some(PathBuf::from("/nonexistent/ga/dir")),
        ..child(&["exit", "0"], &[])
    };
    let e = s.spawn(&cwd, &o).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
    assert_eq!(e.message().key, "error.process.cwdNotFound");
}

#[test]
fn a_bare_name_is_not_found_when_the_child_env_has_no_path() {
    let spec = ProcessSpec {
        executable: PathBuf::from("gitaverse-os-test-child"),
        args: vec!["exit".into(), "0".into()],
        ..ProcessSpec::default()
    };
    let e = spawner().spawn(&spec, &CallOptions::default()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
}

#[test]
fn resolves_a_bare_name_on_the_child_path() {
    let spec = ProcessSpec {
        executable: PathBuf::from("gitaverse-os-test-child"),
        ..child(&["exit", "3"], &[])
    };
    let (_, _, exit) = run(spawn_ok(&spec));
    assert_eq!(exit.code, Some(3));
}

#[test]
fn rejects_nul_bytes_and_equals_in_env_names_with_invalid_argument() {
    let base = child(&["exit", "0"], &[]);
    let mut specs = Vec::new();
    specs.push(ProcessSpec {
        args: vec!["a\0b".into()],
        ..base.clone()
    });
    let mut eq = base.clone();
    eq.env.insert("A=B".into(), "1".into());
    specs.push(eq);
    let mut nul = base.clone();
    nul.env.insert("A".into(), "x\0".into());
    specs.push(nul);
    specs.push(ProcessSpec {
        cwd: Some(PathBuf::from("/tmp\0x")),
        ..base.clone()
    });
    specs.push(ProcessSpec {
        executable: PathBuf::from("no\0de"),
        ..base
    });
    for spec in specs {
        let e = spawner().spawn(&spec, &CallOptions::default()).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
    }
}

#[test]
fn reports_io_when_the_os_refuses_to_start_the_file() {
    let dir = tempfile::tempdir().unwrap();
    // Windows resolves only `.com`/`.exe` names, so there the file needs the extension to be
    // found and handed to `CreateProcessW`.
    let not_exe = dir.path().join(if cfg!(windows) {
        "not-a-binary.exe"
    } else {
        "not-a-binary"
    });
    std::fs::write(&not_exe, "garbage").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&not_exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let spec = ProcessSpec {
        executable: not_exe,
        ..ProcessSpec::default()
    };
    // execve fails with ENOEXEC (no shebang), `CreateProcessW` with ERROR_BAD_EXE_FORMAT: a
    // synchronous spawn failure.
    match spawner().spawn(&spec, &CallOptions::default()) {
        Err(e) => assert_eq!(e.code(), ErrorCode::Io),
        Ok(handle) => assert_ne!(run(handle).2.code, Some(0)),
    }
}

// --- NodeProcessSpawner with real processes -----------------------------------------------

#[test]
fn preserves_the_order_of_each_stream_while_stdout_and_stderr_interleave() {
    let (out, err, exit) = run(spawn_ok(&child(&["interleave", "2000"], &[])));
    let expected = |p: &str| {
        (0..2000).fold(String::new(), |mut acc, i| {
            acc.push_str(p);
            acc.push_str(&i.to_string());
            acc.push('\n');
            acc
        })
    };
    assert_eq!(out, expected("o"));
    assert_eq!(err, expected("e"));
    assert_eq!(exit.code, Some(0));
    assert_eq!(exit.signal, None);
}

#[test]
fn applies_back_pressure_50_mb_through_a_slow_consumer() {
    let handle = spawn_ok(&child(&["pattern", "50"], &[]));
    let ChildProcessHandle {
        mut stdout, exit, ..
    } = handle;
    let mut total: usize = 0;
    let mut reads = 0usize;
    block_on(async {
        while let Some(chunk) = stdout.next().await {
            for (i, b) in chunk.iter().enumerate() {
                assert_eq!(usize::from(*b), (total + i) & 0xff, "byte {}", total + i);
            }
            total += chunk.len();
            reads += 1;
            if reads.is_multiple_of(64) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    });
    assert_eq!(total, 50 * 1024 * 1024);
    let exit = block_on(exit);
    assert_eq!(exit.code, Some(0));
}

#[test]
fn the_child_blocks_while_nobody_reads() {
    let handle = spawn_ok(&child(&["fill", "200"], &[]));
    let ChildProcessHandle {
        stdout, mut exit, ..
    } = handle;
    std::thread::sleep(Duration::from_millis(300));
    // 12.5 MB cannot fit in the pipe: the child is still writing.
    assert!(block_on(futures_lite::future::poll_once(&mut exit)).is_none());
    let out = block_on(collect(stdout));
    assert_eq!(out.len(), 200 * 64 * 1024);
    assert_eq!(block_on(exit).code, Some(0));
}

#[test]
fn writes_stdin_incrementally_and_closes_it() {
    let handle = spawn_ok(&child(&["stdin-echo"], &[]));
    let control = Arc::clone(&handle.control);
    block_on(control.write_stdin("hello ".as_bytes()));
    block_on(control.write_stdin("wörld".as_bytes()));
    control.close_stdin();
    control.close_stdin();
    let (out, _, exit) = run(handle);
    assert_eq!(out, "got:hello wörld");
    assert_eq!(exit.code, Some(0));
    // Writing after close is a no-op that resolves.
    block_on(control.write_stdin(&[1]));
}

#[test]
fn feeds_spec_stdin_bytes_and_closes_the_pipe() {
    let input = vec![97u8; 3 * 1024 * 1024];
    let spec = ProcessSpec {
        stdin: ProcessStdin::Bytes(input.clone()),
        ..child(&["stdin-count"], &[])
    };
    let (out, _, _) = run(spawn_ok(&spec));
    assert_eq!(out, input.len().to_string());
}

#[test]
fn stdin_ignore_gives_the_child_no_input() {
    let spec = ProcessSpec {
        stdin: ProcessStdin::Ignore,
        ..child(&["stdin-eof"], &[])
    };
    let handle = spawn_ok(&spec);
    let control = Arc::clone(&handle.control);
    block_on(control.write_stdin(&[1]));
    control.close_stdin();
    let (out, _, _) = run(handle);
    assert_eq!(out, "eof");
}

#[test]
fn survives_the_child_exiting_before_reading_its_stdin_epipe() {
    let handle = spawn_ok(&child(&["exit", "0"], &[]));
    let control = Arc::clone(&handle.control);
    let (_, _, exit) = run(handle);
    assert_eq!(exit.code, Some(0));
    block_on(control.write_stdin(&vec![0u8; 1024 * 1024]));
    control.close_stdin();
}

#[test]
fn reports_exit_codes() {
    for code in [0, 1, 2, 128, 255] {
        let (_, _, exit) = run(spawn_ok(&child(&["exit", &code.to_string()], &[])));
        assert_eq!(exit.code, Some(code));
        assert_eq!(exit.signal, None);
    }
}

#[cfg(unix)]
#[test]
fn reports_the_terminating_signal() {
    let (_, _, exit) = run(spawn_ok(&child(&["self-kill"], &[])));
    assert_eq!(exit.code, None);
    assert_eq!(exit.signal.as_deref(), Some("SIGKILL"));
}

#[test]
fn kill_graceful_sends_sigterm_to_the_child() {
    let mut handle = spawn_ok(&child(&["ready-sleep"], &[]));
    ready(&mut handle.stdout);
    let control = Arc::clone(&handle.control);
    control.kill(KillMode::Graceful);
    control.kill(KillMode::Graceful);
    let exit = block_on(handle.exit);
    if IS_WINDOWS {
        assert_ne!(exit.code, Some(0));
    } else {
        assert_eq!(exit.code, None);
        assert_eq!(exit.signal.as_deref(), Some("SIGTERM"));
    }
    control.kill(KillMode::Graceful);
}

#[cfg(unix)]
#[test]
fn kill_tree_terminates_grandchildren() {
    let mut handle = spawn_ok(&child(&["grandchild"], &[]));
    let mut line = String::new();
    while !line.contains('\n') {
        let chunk = block_on(handle.stdout.next()).expect("no pid line");
        line.push_str(&text(&chunk));
    }
    let grandchild: u32 = line.trim().parse().unwrap();
    assert!(is_alive(grandchild));
    handle.control.kill(KillMode::Tree);
    handle.control.kill(KillMode::Tree);
    let _ = block_on(handle.exit);
    eventually(|| !is_alive(grandchild), "grandchild still alive");
}

#[cfg(unix)]
#[test]
fn kill_tree_escalates_to_sigkill_for_children_that_ignore_sigterm() {
    let spec = ProcessSpec {
        executable: PathBuf::from("sh"),
        args: vec![
            "-c".into(),
            "trap '' TERM; printf ready; while :; do sleep 1; done".into(),
        ],
        env: BTreeMap::from([("PATH".to_owned(), "/bin:/usr/bin".to_owned())]),
        ..ProcessSpec::default()
    };
    let mut handle = spawn_ok(&spec);
    ready(&mut handle.stdout);
    handle.control.kill(KillMode::Tree);
    let exit = block_on(handle.exit);
    assert_eq!(exit.signal.as_deref(), Some("SIGKILL"));
}

#[cfg(unix)]
#[test]
fn the_sigkill_escalation_fires_after_the_spawner_and_the_handle_are_dropped() {
    // Rust only: the escalation timer must outlive the spawner's clock handles (TS used an
    // unref'd Node timer, which fired for as long as the process lived).
    struct KillGroupOnDrop(rustix::process::Pid);
    impl Drop for KillGroupOnDrop {
        fn drop(&mut self) {
            let _ = rustix::process::kill_process_group(self.0, rustix::process::Signal::KILL);
        }
    }
    let spec = ProcessSpec {
        executable: PathBuf::from("sh"),
        args: vec![
            "-c".into(),
            "trap '' TERM; printf ready; while :; do sleep 1; done".into(),
        ],
        env: BTreeMap::from([("PATH".to_owned(), "/bin:/usr/bin".to_owned())]),
        ..ProcessSpec::default()
    };
    let spawner = OsProcessSpawner::with_options(OsProcessSpawnerOptions {
        kill_grace: Duration::from_millis(200),
        ..OsProcessSpawnerOptions::default()
    });
    let mut handle = spawner.spawn(&spec, &CallOptions::default()).unwrap();
    let pid = handle.pid.unwrap();
    let _cleanup =
        KillGroupOnDrop(rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap());
    ready(&mut handle.stdout);
    handle.control.kill(KillMode::Tree);
    drop(handle);
    drop(spawner);
    eventually(|| !is_alive(pid), "the SIGTERM-ignoring group survived");
}

#[test]
fn kills_the_tree_when_the_signal_aborts_and_exit_still_resolves() {
    let opts = CallOptions::default();
    let mut handle = spawner()
        .spawn(&child(&["ready-sleep"], &[]), &opts)
        .unwrap();
    ready(&mut handle.stdout);
    opts.cancel.cancel();
    let exit = block_on(handle.exit);
    assert_ne!(exit.code, Some(0));
}

#[test]
fn kills_the_tree_after_the_timeout() {
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(100)),
        ..CallOptions::default()
    };
    let handle = spawner().spawn(&child(&["sleep"], &[]), &opts).unwrap();
    let exit = block_on(handle.exit);
    assert_ne!(exit.code, Some(0));
}

#[test]
fn runs_in_a_cwd_with_spaces_and_non_ascii_characters() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(dir.path())
        .unwrap()
        .join("dír with spaces ü");
    std::fs::create_dir(&cwd).unwrap();
    let spec = ProcessSpec {
        cwd: Some(cwd.clone()),
        ..child(&["cwd"], &[])
    };
    let (out, _, _) = run(spawn_ok(&spec));
    // `canonicalize` gives a verbatim `\\?\C:\...` path on Windows; the child's working
    // directory is the plain form.
    let expected = cwd.to_string_lossy();
    assert_eq!(out, expected.strip_prefix(r"\\?\").unwrap_or(&expected));
}

#[test]
fn exposes_the_pid_and_handles_many_short_lived_processes() {
    let handles: Vec<ChildProcessHandle> = (0..20)
        .map(|_| spawn_ok(&child(&["argv", "x"], &[])))
        .collect();
    for h in &handles {
        assert!(h.pid.is_some_and(|p| p > 0));
    }
    let outs: Vec<String> = handles.into_iter().map(|h| run(h).0).collect();
    assert_eq!(outs, vec![r#"["x"]"#.to_owned(); 20]);
}

#[test]
fn an_unread_stderr_does_not_lose_stdout_after_an_early_break() {
    let ChildProcessHandle {
        mut stdout,
        stderr,
        exit,
        ..
    } = spawn_ok(&child(&["lines", "1000"], &[]));
    assert!(block_on(stdout.next()).is_some());
    // Dropping the stream before its end hands the pipe to `exit`, which drains it.
    drop(stdout);
    let (err, exit) = block_on(futures_lite::future::zip(collect(stderr), exit));
    assert!(err.is_empty());
    assert_eq!(exit.code, Some(0));
}
