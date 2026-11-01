//! Port of `node-pty.int.test.ts`: real shells in real ptys (`/bin/sh` on POSIX, `cmd.exe` on
//! Windows), each in its own temporary directory, with a fake environment (never the host's).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_lite::FutureExt;
use gitaverse_adapter_pty::{PortablePty, select_shell};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{EnvPort, Platform, PtyExit, PtyHandle, PtyPort, PtySignal, PtySpawnOptions};
use gitaverse_testing::{FakeEnv, FakeEnvOptions};
use tempfile::TempDir;

const IS_WIN: bool = cfg!(windows);

fn env() -> Arc<dyn EnvPort> {
    let vars: Vec<(String, Option<String>)> = if IS_WIN {
        vec![
            ("SystemRoot".into(), Some("C:\\Windows".into())),
            (
                "COMSPEC".into(),
                Some("C:\\Windows\\System32\\cmd.exe".into()),
            ),
        ]
    } else {
        vec![
            ("PATH".into(), Some("/usr/local/bin:/usr/bin:/bin".into())),
            (
                "HOME".into(),
                Some(std::env::temp_dir().to_string_lossy().into_owned()),
            ),
            ("SHELL".into(), Some("/bin/sh".into())),
            // macOS's /bin/sh (bash 3.2) mangles non-ASCII input in the C locale.
            ("LANG".into(), Some("en_US.UTF-8".into())),
            ("GITHUB_TOKEN".into(), Some("ghp_fake_not_real".into())),
        ]
    };
    Arc::new(FakeEnv::with_options(FakeEnvOptions {
        platform: Some(if IS_WIN {
            Platform::Win32
        } else {
            Platform::Linux
        }),
        vars,
        ..FakeEnvOptions::default()
    }))
}

fn temp_cwd() -> TempDir {
    tempfile::Builder::new()
        .prefix("ga-pty-")
        .tempdir()
        .unwrap()
}

/// A live session that is killed and awaited when the test ends (TS `afterEach`).
struct Live {
    handle: Box<dyn PtyHandle>,
    _cwd: TempDir,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.handle.kill(PtySignal::Kill);
        let _ = wait_exit(self.handle.as_ref());
    }
}

impl std::ops::Deref for Live {
    type Target = dyn PtyHandle;
    fn deref(&self) -> &Self::Target {
        self.handle.as_ref()
    }
}

fn start_with(extra: &[(&str, &str)], size: Option<(u16, u16)>) -> Live {
    let cwd = temp_cwd();
    let env = env();
    let mut options = PtySpawnOptions::new(cwd.path());
    options.env = extra
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect::<BTreeMap<_, _>>();
    if let Some((cols, rows)) = size {
        options.cols = cols;
        options.rows = rows;
    }
    let handle = PortablePty::new(Arc::clone(&env))
        .spawn(
            &select_shell(env.as_ref()),
            &options,
            &CallOptions::default(),
        )
        .unwrap_or_else(|e| panic!("spawn failed: {e:?}"));
    Live { handle, _cwd: cwd }
}

fn start() -> Live {
    start_with(&[], None)
}

fn wait_exit(h: &dyn PtyHandle) -> PtyExit {
    smol::block_on(h.exit().or(async {
        smol::Timer::after(Duration::from_secs(20)).await;
        panic!("timeout waiting for the exit");
    }))
}

struct Collector(Arc<Mutex<String>>);

impl Collector {
    fn new(h: &dyn PtyHandle) -> Self {
        let buf = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&buf);
        h.on_data(Box::new(move |c: &str| sink.lock().unwrap().push_str(c)))
            .detach();
        Self(buf)
    }

    fn text(&self) -> String {
        self.0.lock().unwrap().clone()
    }

    /// Waits until `found` holds for the output (TS `until`, a regular expression there).
    fn until(&self, what: &str, timeout: Duration, found: impl Fn(&str) -> bool) -> String {
        let end = Instant::now() + timeout;
        loop {
            let text = self.text();
            if found(&text) {
                return text;
            }
            assert!(
                Instant::now() <= end,
                "timeout waiting for {what}; got {text:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn until_contains(&self, needle: &str) -> String {
        self.until(needle, Duration::from_secs(10), |t| t.contains(needle))
    }

    /// `needle` followed by `\n` or `\r\n` (TS `/needle\r?\n/`).
    fn until_line(&self, needle: &str) -> String {
        let lf = format!("{needle}\n");
        let crlf = format!("{needle}\r\n");
        self.until(needle, Duration::from_secs(10), |t| {
            t.contains(&lf) || t.contains(&crlf)
        })
    }
}

#[test]
fn echo_round_trip_including_unicode() {
    let h = start();
    let out = Collector::new(&*h);
    assert!(h.pid() > 0);
    if IS_WIN {
        h.write("echo MARK_héllo_ñ\r\n").unwrap();
        out.until_contains("MARK_héllo_ñ");
    } else {
        h.write("echo MARK_$((6*7))_héllo_ñ\n").unwrap();
        out.until_line("MARK_42_héllo_ñ");
    }
}

#[test]
fn runs_in_the_requested_cwd_and_gets_only_allowlisted_environment_plus_extras() {
    let h = start_with(&[("GA_EXTRA", "visible")], None);
    let out = Collector::new(&*h);
    if IS_WIN {
        h.write("echo EXTRA=%GA_EXTRA% TOK=%GITHUB_TOKEN%\r\n")
            .unwrap();
        out.until_contains("EXTRA=visible TOK=%GITHUB_TOKEN%");
    } else {
        h.write("echo \"EXTRA=$GA_EXTRA TOK=[$GITHUB_TOKEN] TERM=$TERM\"; pwd\n")
            .unwrap();
        out.until_line("EXTRA=visible TOK=[] TERM=xterm-256color");
        out.until_contains("ga-pty-");
    }
}

#[cfg(not(windows))]
#[test]
fn resize_is_visible_to_the_shell_stty_size_and_updates_the_handle() {
    let h = start_with(&[], Some((80, 24)));
    let out = Collector::new(&*h);
    h.resize(132, 43).unwrap();
    assert_eq!((h.cols(), h.rows()), (132, 43));
    h.write("stty size\n").unwrap();
    out.until_line("43 132");
}

#[test]
fn reports_the_exit_code_then_rejects_writes() {
    let h = start();
    h.write(if IS_WIN { "exit 7\r\n" } else { "exit 7\n" })
        .unwrap();
    let exit = wait_exit(&*h);
    assert_eq!(exit.exit_code, 7);
    assert_eq!(
        h.write("x").unwrap_err().code(),
        ErrorCode::PreconditionFailed
    );
}

#[test]
fn kill_ends_the_session_signal_is_reported_on_posix() {
    let h = start();
    h.kill(PtySignal::Kill);
    let exit = wait_exit(&*h);
    if !IS_WIN {
        assert!(exit.signal.is_some_and(|s| s > 0), "{exit:?}");
    }
}

#[test]
fn abort_signal_kills_the_process() {
    let cwd = temp_cwd();
    let env = env();
    let token = CancellationToken::new();
    let handle = PortablePty::new(Arc::clone(&env))
        .spawn(
            &select_shell(env.as_ref()),
            &PtySpawnOptions::new(cwd.path()),
            &CallOptions::with_cancel(token.clone()),
        )
        .unwrap();
    let h = Live { handle, _cwd: cwd };
    token.cancel();
    let exit = wait_exit(&*h);
    if !IS_WIN {
        assert_eq!(exit.signal, Some(9));
    }
    assert!(h.write("x").is_err());
}

/// The line text of a burst line: the whole line, or what follows the shell prompt `$ `
/// (TS `/(?:^|\$ )(line-\d+)\r?$/gm`).
fn burst_line(line: &str) -> Option<&str> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let candidate = if line.starts_with("line-") {
        line
    } else {
        let at = line.rfind("$ ")?;
        line.get(at + 2..)?
    };
    let digits = candidate.strip_prefix("line-")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(candidate)
}

#[test]
fn streams_a_large_burst_of_output_without_loss() {
    if IS_WIN {
        return;
    }
    let h = start();
    let out = Collector::new(&*h);
    h.write("i=0; while [ $i -lt 3000 ]; do echo \"line-$i\"; i=$((i+1)); done; echo DONE_$i\n")
        .unwrap();
    out.until("DONE_3000", Duration::from_secs(20), |t| {
        t.contains("DONE_3000")
    });
    // Every line arrives exactly as printed (the first may follow the shell prompt).
    let text = out.text();
    let seen: BTreeSet<&str> = text.split('\n').filter_map(burst_line).collect();
    assert_eq!(seen.len(), 3000);
    assert!(seen.contains("line-0") && seen.contains("line-2999"));
}

#[cfg(not(windows))]
#[test]
fn not_found_for_a_missing_executable() {
    let cwd = temp_cwd();
    let env = env();
    let r = PortablePty::new(Arc::clone(&env)).spawn(
        &gitaverse_ports::ShellSpec {
            executable: cwd.path().join("no-such-shell"),
            args: Vec::new(),
        },
        &PtySpawnOptions::new(cwd.path()),
        &CallOptions::default(),
    );
    assert_eq!(r.err().map(|e| e.code()), Some(ErrorCode::NotFound));
}

// --- Rust-only ---

#[cfg(not(windows))]
#[test]
fn dropping_the_handle_hangs_up_the_shell() {
    let cwd = temp_cwd();
    let env = env();
    let handle = PortablePty::new(Arc::clone(&env))
        .spawn(
            &select_shell(env.as_ref()),
            &PtySpawnOptions::new(cwd.path()),
            &CallOptions::default(),
        )
        .unwrap();
    let exit = handle.exit();
    drop(handle);
    let exit = smol::block_on(exit.or(async {
        smol::Timer::after(Duration::from_secs(20)).await;
        panic!("timeout waiting for the exit");
    }));
    assert!(exit.signal.is_some(), "{exit:?}");
}

#[cfg(not(windows))]
#[test]
fn output_written_just_before_the_exit_is_delivered_before_the_exit() {
    let h = start();
    let out = Collector::new(&*h);
    let at_exit = Arc::new(Mutex::new(None::<String>));
    let (snapshot, buf) = (Arc::clone(&at_exit), Arc::clone(&out.0));
    h.on_exit(Box::new(move |_| {
        *snapshot.lock().unwrap() = Some(buf.lock().unwrap().clone());
    }))
    .detach();
    h.write("printf 'LAST_%s\\n' $((40+2)); exit 3\n").unwrap();
    assert_eq!(wait_exit(&*h).exit_code, 3);
    let seen = at_exit.lock().unwrap().clone().unwrap();
    assert!(seen.contains("LAST_42"), "{seen:?}");
}

#[cfg(not(windows))]
#[test]
fn a_relative_program_is_found_on_a_relative_path_entry_of_the_cwd() {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    let cwd = temp_cwd();
    let bin: PathBuf = cwd.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let tool = bin.join("tool");
    // It waits for a line first, so its output cannot precede the listener.
    std::fs::write(&tool, "#!/bin/sh\nread go\necho TOOL_RAN_$((1+1))\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let env: Arc<dyn EnvPort> = Arc::new(FakeEnv::with_options(FakeEnvOptions {
        platform: Some(Platform::Linux),
        vars: vec![("PATH".into(), Some("bin:/usr/bin:/bin".into()))],
        ..FakeEnvOptions::default()
    }));
    let handle = PortablePty::new(env)
        .spawn(
            &gitaverse_ports::ShellSpec {
                executable: PathBuf::from("tool"),
                args: Vec::new(),
            },
            &PtySpawnOptions::new(cwd.path()),
            &CallOptions::default(),
        )
        .unwrap();
    let out = Collector::new(handle.as_ref());
    let h = Live { handle, _cwd: cwd };
    h.write("go\n").unwrap();
    assert_eq!(wait_exit(&*h).exit_code, 0);
    out.until_contains("TOOL_RAN_2");
}

#[cfg(not(windows))]
#[test]
fn the_anthropic_key_never_reaches_the_shell_even_as_an_extra() {
    // A sentinel set only through the spawn options under test, never in this process.
    let h = start_with(
        &[
            ("ANTHROPIC_API_KEY", "sk-ant-sentinel-pty-not-real"),
            ("ANTHROPIC_AUTH_TOKEN", "sentinel-token"),
        ],
        None,
    );
    let out = Collector::new(&*h);
    h.write("printf 'KEY=%s TOK=%s\\n' \"${ANTHROPIC_API_KEY-unset}\" \"${ANTHROPIC_AUTH_TOKEN-unset}\"\n")
        .unwrap();
    let text = out.until_line("KEY=unset TOK=unset");
    assert!(!text.contains("KEY=sk-ant"));
}
