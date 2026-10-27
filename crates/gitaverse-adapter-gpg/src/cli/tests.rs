//! Port of `gpg-cli.test.ts` (the `renderKeyParameters` cases are in `params/tests.rs`).

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::zip;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Priority, Result, Secret,
};
use gitaverse_ports::{
    ChildProcessHandle, GpgKey, GpgKeySpec, KillMode, Platform, ProcessSpawnerPort, ProcessSpec,
    ProcessStdin,
};
use gitaverse_testing::process::{ArgvMatcher, ControllableProcessSpawner, FakeProcessSpawner};
use gitaverse_testing::{FakeClock, FakeEnv, FakeEnvOptions};

use super::{GpgCli, GpgCliOptions, created_fingerprint, parse_version};

const FPR: &str = "1C63DF6FD75DB0E8F8C79480DF3335369248B2D5";

fn listing() -> String {
    [
        "sec:u:255:22:DF3335369248B2D5:1792555600:::u:::scSC:::+::ed25519:::0:",
        &format!("fpr:::::::::{FPR}:"),
        "uid:u::::1792555600::H::Ann <ann@example.org>::::::::::0:",
        "",
    ]
    .join("\n")
}

fn block<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

fn err_of<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    match r {
        Ok(v) => panic!("expected Err, got {v:?}"),
        Err(e) => e,
    }
}

fn value_of<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("expected Ok, got {:?}", e.code()),
    }
}

fn vars(pairs: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect()
}

fn env_with(platform: Platform, pairs: &[(&str, &str)]) -> Arc<FakeEnv> {
    Arc::new(FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        vars: vars(pairs),
        ..FakeEnvOptions::default()
    }))
}

#[derive(Default)]
struct Setup<'a> {
    vars: &'a [(&'a str, &'a str)],
    home_dir: Option<&'a str>,
    program: Option<&'a str>,
}

fn setup_with(opts: &Setup<'_>) -> (FakeProcessSpawner, GpgCli) {
    let spawner = FakeProcessSpawner::new();
    let mut all = vec![("PATH", "/usr/bin"), ("HOME", "/home/test")];
    all.extend_from_slice(opts.vars);
    let env = env_with(Platform::Linux, &all);
    let gpg = GpgCli::new(
        Arc::new(spawner.clone()),
        env,
        GpgCliOptions {
            program: opts.program.map(PathBuf::from),
            home_dir: opts.home_dir.map(PathBuf::from),
            clock: None,
        },
    );
    (spawner, gpg)
}

fn setup() -> (FakeProcessSpawner, GpgCli) {
    setup_with(&Setup::default())
}

fn is_list() -> ArgvMatcher {
    ArgvMatcher::predicate(|s| s.args.iter().any(|a| a == "--list-secret-keys"))
}

fn is_gen() -> ArgvMatcher {
    ArgvMatcher::predicate(|s| s.args.iter().any(|a| a == "--gen-key"))
}

fn is_version() -> ArgvMatcher {
    ArgvMatcher::predicate(|s| s.args.first().is_some_and(|a| a == "--version"))
}

fn cancelled_opts() -> CallOptions {
    let token = CancellationToken::new();
    token.cancel();
    CallOptions::with_cancel(token)
}

fn plain_gpg(spawner: Arc<dyn ProcessSpawnerPort>) -> GpgCli {
    GpgCli::new(spawner, Arc::new(FakeEnv::new()), GpgCliOptions::default())
}

fn env_of(spawner: &FakeProcessSpawner, i: usize) -> BTreeMap<String, String> {
    spawner.calls()[i].spec.env.clone()
}

fn ann() -> GpgKeySpec {
    GpgKeySpec {
        name: "Ann".to_owned(),
        email: "ann@example.org".to_owned(),
        ..GpgKeySpec::default()
    }
}

// ---- listSecretKeys ----

#[test]
fn spawns_gpg_with_colon_listing_arguments_and_parses_the_output() {
    let (spawner, gpg) = setup();
    spawner.on(is_list()).stdout(listing());
    let keys = value_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].fingerprint, FPR);
    assert_eq!(keys[0].key_id, "DF3335369248B2D5");
    assert_eq!(
        spawner.argvs()[0],
        [
            "--batch",
            "--no-tty",
            "--with-colons",
            "--fixed-list-mode",
            "--fingerprint",
            "--list-secret-keys"
        ]
    );
    let call = &spawner.calls()[0];
    assert_eq!(call.spec.executable, PathBuf::from("gpg"));
    assert_eq!(call.spec.stdin, ProcessStdin::Ignore);
    assert_eq!(call.spec.windows_hide, Some(true));
    spawner.verify_all_consumed();
}

#[test]
fn parses_chunked_output_split_at_arbitrary_points() {
    let (spawner, gpg) = setup();
    let bytes = listing().into_bytes();
    spawner.on(is_list()).stdout_chunks(bytes.chunks(7));
    assert_eq!(
        value_of(block(gpg.list_secret_keys(&CallOptions::default()))).len(),
        1
    );
    // Also a cut inside a multi-byte character.
    let (spawner, gpg) = setup();
    let text = listing().replace("Ann", "Ánn");
    let bytes = text.as_bytes();
    let cut = text.find('Á').unwrap() + 1;
    spawner
        .on(is_list())
        .stdout_chunks([&bytes[..cut], &bytes[cut..]]);
    let keys = value_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(keys[0].user_ids, ["Ánn <ann@example.org>"]);
}

#[test]
fn uses_a_custom_program() {
    let (spawner, gpg) = setup_with(&Setup {
        program: Some("/opt/gnupg/bin/gpg2"),
        ..Setup::default()
    });
    spawner.on(is_list()).stdout("");
    assert_eq!(
        value_of(block(gpg.list_secret_keys(&CallOptions::default()))),
        Vec::<GpgKey>::new()
    );
    assert_eq!(
        spawner.calls()[0].spec.executable,
        PathBuf::from("/opt/gnupg/bin/gpg2")
    );
}

#[test]
fn passes_gnupghome_only_when_home_dir_is_set() {
    let (spawner, gpg) = setup();
    spawner.on(is_list()).stdout("");
    value_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert!(!env_of(&spawner, 0).contains_key("GNUPGHOME"));

    let (spawner, gpg) = setup_with(&Setup {
        home_dir: Some("/tmp/with space/gnupg"),
        ..Setup::default()
    });
    spawner.on(is_list()).stdout("");
    value_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(env_of(&spawner, 0)["GNUPGHOME"], "/tmp/with space/gnupg");
    assert!(!spawner.calls()[0].args().join(" ").contains("gnupg"));
}

#[test]
fn home_dir_overrides_an_inherited_gnupghome_other_inherited_variables_are_kept() {
    let (spawner, gpg) = setup_with(&Setup {
        home_dir: Some("/mine"),
        vars: &[("GNUPGHOME", "/theirs")],
        ..Setup::default()
    });
    spawner.on(is_list()).stdout("");
    value_of(block(gpg.list_secret_keys(&CallOptions::default())));
    let env = env_of(&spawner, 0);
    assert_eq!(env["GNUPGHOME"], "/mine");
    assert_eq!(env["PATH"], "/usr/bin");
    assert_eq!(env["LC_ALL"], "C");
}

#[test]
fn keeps_an_inherited_gnupghome_when_home_dir_is_not_set() {
    let (spawner, gpg) = setup_with(&Setup {
        vars: &[("GNUPGHOME", "/theirs")],
        ..Setup::default()
    });
    spawner.on(is_list()).stdout("");
    value_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(env_of(&spawner, 0)["GNUPGHOME"], "/theirs");
}

#[test]
fn maps_a_missing_gpg_to_not_found() {
    let (spawner, gpg) = setup();
    spawner.on(is_list()).spawn_error(ErrorCode::NotFound);
    let e = err_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::NotFound);
}

#[test]
fn maps_other_spawn_failures_to_io_and_keeps_the_cause() {
    let (spawner, gpg) = setup();
    spawner.on(is_list()).spawn_error(ErrorCode::Internal);
    let e = err_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(e.message().key, "error.gpg.spawn");
    let cause = e.cause().expect("a cause");
    assert!(cause.message.starts_with("Internal"), "{cause:?}");
}

#[test]
fn maps_a_non_zero_exit_to_io_with_the_stderr_tail_and_exit_code() {
    let (spawner, gpg) = setup();
    spawner
        .on(is_list())
        .stderr("gpg: fatal: bad keyring")
        .exit(2);
    let e = err_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(e.details().exit_code(), Some(2));
    assert!(e.details().stderr_tail().unwrap().contains("bad keyring"));
    assert_eq!(
        e.details().command().unwrap().last().map(String::as_str),
        Some("--list-secret-keys")
    );
}

#[test]
fn treats_the_no_secret_key_exit_of_old_gpg_versions_as_an_empty_keyring() {
    let (spawner, gpg) = setup();
    spawner
        .on(is_list())
        .stderr("gpg: error reading key: No secret key")
        .exit(2);
    assert_eq!(
        value_of(block(gpg.list_secret_keys(&CallOptions::default()))),
        Vec::<GpgKey>::new()
    );
}

#[test]
fn a_signal_terminated_gpg_is_an_io_error() {
    let (spawner, gpg) = setup();
    spawner.on(is_list()).signal("SIGSEGV");
    let e = err_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(
        e.details().get("signal").and_then(|v| v.as_str()),
        Some("SIGSEGV")
    );
    assert_eq!(e.details().exit_code(), None);
}

#[test]
fn maps_unparsable_output_to_parse_error() {
    let (spawner, gpg) = setup();
    spawner
        .on(is_list())
        .stdout("sec:u:255:22:NOTHEX:1700000000\n");
    let e = err_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::ParseError);
}

#[test]
fn returns_cancelled_without_spawning_when_the_signal_is_already_aborted() {
    let (spawner, gpg) = setup();
    let e = err_of(block(gpg.list_secret_keys(&cancelled_opts())));
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert!(spawner.calls().is_empty());
}

#[test]
fn kills_gpg_and_returns_cancelled_when_aborted_mid_run() {
    let spawner = ControllableProcessSpawner::exiting_on_kill();
    let gpg = plain_gpg(Arc::new(spawner.clone()));
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let (result, ()) = block(zip(gpg.list_secret_keys(&opts), async {
        let proc = spawner.next().await;
        proc.emit_stdout("sec:u:255");
        token.cancel();
        assert_eq!(proc.killed().await, KillMode::Tree);
    }));
    assert_eq!(err_of(result).code(), ErrorCode::Cancelled);
}

#[test]
fn returns_the_timeout_carried_by_an_abort_reason() {
    let spawner = ControllableProcessSpawner::exiting_on_kill();
    let gpg = plain_gpg(Arc::new(spawner.clone()));
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let (result, ()) = block(zip(gpg.list_secret_keys(&opts), async {
        spawner.next().await;
        token.cancel_with(AppError::timeout(Duration::from_millis(5)));
    }));
    assert_eq!(err_of(result).code(), ErrorCode::Timeout);
}

#[test]
fn fails_instead_of_buffering_unbounded_output() {
    let spawner = ControllableProcessSpawner::exiting_on_kill();
    let gpg = plain_gpg(Arc::new(spawner.clone()));
    let opts = CallOptions::default();
    let (result, ()) = block(zip(gpg.list_secret_keys(&opts), async {
        let proc = spawner.next().await;
        let chunk = vec![b'a'; 8 * 1024 * 1024];
        for _ in 0..9 {
            proc.emit_stdout(&chunk);
        }
        assert_eq!(proc.killed().await, KillMode::Tree);
    }));
    let e = err_of(result);
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(e.message().key, "error.gpg.tooMuchOutput");
}

#[test]
fn handles_very_long_stderr_by_keeping_only_a_bounded_tail_in_the_error() {
    let (spawner, gpg) = setup();
    spawner.on(is_list()).stderr("x".repeat(100_000)).exit(1);
    let e = err_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert!(e.details().stderr_tail().unwrap().len() <= 4096);
}

// Rust-only: stderr beyond MAX_STDERR_BYTES keeps its last bytes (TS threw a RangeError while
// copying the chunks, which surfaced as a generic Io failure without the tail).
#[test]
fn stderr_beyond_the_cap_keeps_its_end() {
    let (spawner, gpg) = setup();
    let mut stderr = "x".repeat(super::MAX_STDERR_BYTES * 3);
    stderr.push_str("gpg: the real reason");
    spawner.on(is_list()).stderr(stderr).exit(2);
    let e = err_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(e.message().key, "error.gpg.failed");
    assert!(
        e.details()
            .stderr_tail()
            .unwrap()
            .ends_with("gpg: the real reason")
    );
}

// Rust-only: dropping the call's future kills gpg.
#[test]
fn dropping_a_call_kills_the_running_gpg() {
    let spawner = ControllableProcessSpawner::new();
    let gpg = plain_gpg(Arc::new(spawner.clone()));
    let opts = CallOptions::default();
    {
        let mut call = Box::pin(gpg.list_secret_keys(&opts));
        assert!(
            futures_lite::future::block_on(futures_lite::future::poll_once(&mut call)).is_none()
        );
    }
    let proc = spawner.try_next().expect("spawned");
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
}

// Rust-only: a home directory that is not valid Unicode cannot become GNUPGHOME.
#[cfg(unix)]
#[test]
fn a_non_unicode_home_dir_is_an_invalid_argument() {
    use std::os::unix::ffi::OsStrExt as _;
    let spawner = FakeProcessSpawner::new();
    let gpg = GpgCli::new(
        Arc::new(spawner.clone()),
        Arc::new(FakeEnv::new()),
        GpgCliOptions {
            home_dir: Some(PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/\xff"))),
            ..GpgCliOptions::default()
        },
    );
    let e = err_of(block(gpg.list_secret_keys(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert!(spawner.calls().is_empty());
}

// ---- child environment ----

#[test]
fn on_win32_replaces_differently_cased_gnupghome_and_lc_all_instead_of_duplicating_them() {
    let spawner = FakeProcessSpawner::new();
    let env = env_with(
        Platform::Win32,
        &[
            ("Path", "C:\\Windows"),
            ("GnuPGHome", "C:\\theirs"),
            ("lc_all", "de_DE"),
            ("GPG_TTY", "con"),
        ],
    );
    let gpg = GpgCli::new(
        Arc::new(spawner.clone()),
        env,
        GpgCliOptions {
            home_dir: Some(PathBuf::from("C:\\mine")),
            ..GpgCliOptions::default()
        },
    );
    spawner.on(is_list()).stdout("");
    value_of(block(gpg.list_secret_keys(&CallOptions::default())));
    let expected: BTreeMap<String, String> = [
        ("Path", "C:\\Windows"),
        ("GPG_TTY", "con"),
        ("LC_ALL", "C"),
        ("GNUPGHOME", "C:\\mine"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect();
    assert_eq!(env_of(&spawner, 0), expected);
}

#[test]
fn on_win32_keeps_a_differently_cased_inherited_gnupghome_when_home_dir_is_not_set() {
    let spawner = FakeProcessSpawner::new();
    let env = env_with(Platform::Win32, &[("GnuPGHome", "C:\\theirs")]);
    spawner.on(is_list()).stdout("");
    let gpg = GpgCli::new(Arc::new(spawner.clone()), env, GpgCliOptions::default());
    value_of(block(gpg.list_secret_keys(&CallOptions::default())));
    let expected: BTreeMap<String, String> = [("GnuPGHome", "C:\\theirs"), ("LC_ALL", "C")]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    assert_eq!(env_of(&spawner, 0), expected);
}

#[test]
fn on_linux_variable_names_are_case_sensitive_so_only_exact_matches_are_replaced() {
    let spawner = FakeProcessSpawner::new();
    let env = env_with(
        Platform::Linux,
        &[("gnupghome", "/lower"), ("GNUPGHOME", "/theirs")],
    );
    spawner.on(is_list()).stdout("");
    let gpg = GpgCli::new(
        Arc::new(spawner.clone()),
        env,
        GpgCliOptions {
            home_dir: Some(PathBuf::from("/mine")),
            ..GpgCliOptions::default()
        },
    );
    value_of(block(gpg.list_secret_keys(&CallOptions::default())));
    let expected: BTreeMap<String, String> = [
        ("gnupghome", "/lower"),
        ("GNUPGHOME", "/mine"),
        ("LC_ALL", "C"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect();
    assert_eq!(env_of(&spawner, 0), expected);
}

// ---- timeouts ----

/// Wraps a spawner so the test can see the `CallOptions` each spawn received.
struct Observed {
    inner: Arc<dyn ProcessSpawnerPort>,
    seen: Mutex<Vec<CallOptions>>,
}

impl ProcessSpawnerPort for Observed {
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle> {
        self.seen.lock().unwrap().push(opts.clone());
        self.inner.spawn(spec, opts)
    }
}

fn observed(inner: Arc<dyn ProcessSpawnerPort>) -> Arc<Observed> {
    Arc::new(Observed {
        inner,
        seen: Mutex::new(Vec::new()),
    })
}

fn with_clock(spawner: Arc<dyn ProcessSpawnerPort>, clock: &FakeClock) -> GpgCli {
    GpgCli::new(
        spawner,
        Arc::new(FakeEnv::new()),
        GpgCliOptions {
            clock: Some(Arc::new(clock.clone())),
            ..GpgCliOptions::default()
        },
    )
}

#[test]
fn with_a_clock_enforces_timeout_itself_kills_gpg_and_fails_with_timeout() {
    let clock = FakeClock::new();
    let inner = ControllableProcessSpawner::exiting_on_kill();
    let obs = observed(Arc::new(inner.clone()));
    let gpg = with_clock(obs.clone(), &clock);
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(250)),
        priority: Some(Priority::Background),
        ..CallOptions::default()
    };
    let (result, ()) = block(zip(gpg.list_secret_keys(&opts), async {
        let proc = inner.next().await;
        {
            let seen = obs.seen.lock().unwrap();
            assert_eq!(seen[0].timeout, None);
            assert_eq!(seen[0].priority, Some(Priority::Background));
        }
        assert_eq!(clock.pending_timers(), 1);
        clock.advance_ms(249);
        assert_eq!(proc.kill_mode(), None);
        clock.advance_ms(1);
        assert_eq!(proc.killed().await, KillMode::Tree);
    }));
    let e = err_of(result);
    assert_eq!(e.code(), ErrorCode::Timeout);
    assert_eq!(
        e.details()
            .get("timeoutMs")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(250)
    );
    assert_eq!(clock.pending_timers(), 0);
}

#[test]
fn with_a_clock_releases_the_deadline_timer_when_gpg_finishes_in_time() {
    let clock = FakeClock::new();
    let spawner = FakeProcessSpawner::new();
    spawner.on(is_list()).stdout(listing());
    let gpg = with_clock(Arc::new(spawner), &clock);
    let opts = CallOptions {
        timeout: Some(Duration::from_secs(1)),
        ..CallOptions::default()
    };
    assert_eq!(value_of(block(gpg.list_secret_keys(&opts))).len(), 1);
    assert_eq!(clock.pending_timers(), 0);
}

#[test]
fn with_a_clock_a_zero_timeout_fails_with_timeout_before_spawning() {
    let spawner = FakeProcessSpawner::new();
    let gpg = with_clock(Arc::new(spawner.clone()), &FakeClock::new());
    let opts = CallOptions {
        timeout: Some(Duration::ZERO),
        ..CallOptions::default()
    };
    assert_eq!(err_of(block(gpg.version(&opts))).code(), ErrorCode::Timeout);
    assert!(spawner.calls().is_empty());
}

#[test]
fn with_a_clock_the_caller_signal_still_wins_and_reports_cancelled() {
    let clock = FakeClock::new();
    let inner = ControllableProcessSpawner::exiting_on_kill();
    let gpg = with_clock(Arc::new(inner.clone()), &clock);
    let token = CancellationToken::new();
    let opts = CallOptions {
        timeout: Some(Duration::from_secs(1)),
        cancel: token.clone(),
        ..CallOptions::default()
    };
    let (result, ()) = block(zip(gpg.list_secret_keys(&opts), async {
        inner.next().await;
        token.cancel();
    }));
    assert_eq!(err_of(result).code(), ErrorCode::Cancelled);
    assert_eq!(clock.pending_timers(), 0);
}

#[test]
fn without_a_clock_hands_timeout_and_a_signal_linked_to_the_caller_to_the_spawner() {
    let inner = ControllableProcessSpawner::exiting_on_kill();
    let obs = observed(Arc::new(inner.clone()));
    let token = CancellationToken::new();
    let gpg = plain_gpg(obs.clone());
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(42)),
        cancel: token.clone(),
        correlation_id: Some("c1".to_owned()),
        ..CallOptions::default()
    };
    let (result, ()) = block(zip(gpg.list_secret_keys(&opts), async {
        inner.next().await;
        let seen = obs.seen.lock().unwrap()[0].clone();
        assert_eq!(seen.timeout, Some(Duration::from_millis(42)));
        assert_eq!(seen.correlation_id.as_deref(), Some("c1"));
        // The spawner receives a linked token that follows the caller's one while gpg runs.
        assert!(!seen.cancel.same_as(&token));
        assert!(!seen.cancel.is_cancelled());
        token.cancel();
        assert!(seen.cancel.is_cancelled());
    }));
    assert_eq!(err_of(result).code(), ErrorCode::Cancelled);
}

// ---- version ----

#[test]
fn extracts_the_version_from_the_first_line() {
    let (spawner, gpg) = setup();
    spawner
        .on(is_version())
        .stdout("gpg (GnuPG) 2.4.4\nlibgcrypt 1.10.3\nCopyright (C) 2024 g10 Code GmbH\n");
    assert_eq!(
        value_of(block(gpg.version(&CallOptions::default()))).as_deref(),
        Some("2.4.4")
    );
    assert_eq!(spawner.argvs()[0], ["--version"]);
}

#[test]
fn parses_version_lines() {
    for (line, expected) in [
        ("gpg (GnuPG) 2.2.27", "2.2.27"),
        ("gpg (GnuPG/MacGPG2) 2.2.34", "2.2.34"),
        ("gpg.exe (GnuPG) 2.4.5-unstable", "2.4.5-unstable"),
        ("gpg (GnuPG) 2.4.4\r", "2.4.4"),
        ("something unexpected", "something unexpected"),
    ] {
        let (spawner, gpg) = setup();
        spawner.on(is_version()).stdout(format!("{line}\nmore\n"));
        assert_eq!(
            value_of(block(gpg.version(&CallOptions::default()))).as_deref(),
            Some(expected),
            "{line:?}"
        );
    }
}

// Rust-only: the hand-written matcher against the TS regular expression's edge cases.
#[test]
fn version_matcher_follows_the_typescript_regular_expression() {
    for (stdout, expected) in [
        ("GPG (GnuPG) 2.1", "2.1"),
        ("gpg.EXE\t(x)\t2.5 extra", "2.5"),
        ("gpg.exe(GnuPG) 2.4", "gpg.exe(GnuPG) 2.4"),
        ("gpgx (GnuPG) 2.4", "gpgx (GnuPG) 2.4"),
        ("gpg (GnuPG)", "gpg (GnuPG)"),
        ("  padded  \r\nmore", "padded"),
        ("é", "é"),
    ] {
        assert_eq!(parse_version(stdout).unwrap(), expected, "{stdout:?}");
    }
    assert_eq!(
        parse_version("\nsecond").unwrap_err().code(),
        ErrorCode::ParseError
    );
}

#[test]
fn returns_null_when_gpg_is_not_installed() {
    let (spawner, gpg) = setup();
    spawner.on(is_version()).spawn_error(ErrorCode::NotFound);
    assert_eq!(value_of(block(gpg.version(&CallOptions::default()))), None);
}

#[test]
fn fails_with_parse_error_on_empty_output_and_io_on_a_failing_gpg() {
    let (spawner, gpg) = setup();
    spawner.on(is_version()).stdout("");
    let e = err_of(block(gpg.version(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::ParseError);
    let (spawner, gpg) = setup();
    spawner.on(is_version()).exit(1);
    let e = err_of(block(gpg.version(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::Io);
}

#[test]
fn version_propagates_cancellation() {
    let (_spawner, gpg) = setup();
    let e = err_of(block(gpg.version(&cancelled_opts())));
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

// ---- generateKey ----

fn scripted(home_dir: Option<&str>) -> (FakeProcessSpawner, GpgCli) {
    let (spawner, gpg) = setup_with(&Setup {
        home_dir,
        ..Setup::default()
    });
    spawner
        .on(is_gen())
        .stdout(format!("[GNUPG:] KEY_CREATED B {FPR}\n"))
        .stderr("gpg: key created");
    spawner.on(is_list()).stdout(listing());
    (spawner, gpg)
}

#[test]
fn sends_the_parameter_file_on_stdin_never_in_argv_then_lists_the_new_key() {
    let (spawner, gpg) = scripted(None);
    let spec = GpgKeySpec {
        name: "Ann Example".to_owned(),
        email: "ann@example.org".to_owned(),
        comment: Some("work".to_owned()),
        ..GpgKeySpec::default()
    };
    let key = value_of(block(gpg.generate_key(&spec, &CallOptions::default())));
    assert_eq!(key.fingerprint, FPR);
    let calls = spawner.calls();
    let gen_call = &calls[0];
    assert_eq!(
        gen_call.args(),
        ["--batch", "--no-tty", "--status-fd", "1", "--gen-key"]
    );
    let stdin = String::from_utf8(gen_call.stdin()).unwrap();
    for part in [
        "Name-Real: Ann Example\n",
        "Name-Comment: work\n",
        "Name-Email: ann@example.org\n",
        "Key-Type: EDDSA\n",
        "Expire-Date: 0\n",
        "%no-protection\n",
    ] {
        assert!(stdin.contains(part), "{part}");
    }
    assert!(stdin.ends_with("%commit\n"));
    for arg in gen_call.args() {
        assert!(!arg.contains("Ann"));
        assert!(!arg.contains("ann@example.org"));
    }
    assert!(gen_call.stdin_closed());
    assert_eq!(calls[1].args().last().map(String::as_str), Some(FPR));
    assert!(calls[1].args().iter().any(|a| a == "--list-secret-keys"));
    spawner.verify_all_consumed();
}

#[test]
fn passes_the_passphrase_on_stdin_only_and_enables_loopback_pinentry() {
    let (spawner, gpg) = scripted(None);
    let spec = GpgKeySpec {
        passphrase: Some(Secret::new("correct horse battery staple")),
        ..ann()
    };
    value_of(block(gpg.generate_key(&spec, &CallOptions::default())));
    let calls = spawner.calls();
    assert_eq!(
        calls[0].args(),
        [
            "--batch",
            "--no-tty",
            "--status-fd",
            "1",
            "--pinentry-mode",
            "loopback",
            "--gen-key"
        ]
    );
    let stdin = String::from_utf8(calls[0].stdin()).unwrap();
    assert!(stdin.contains("Passphrase: correct horse battery staple\n"));
    assert!(!stdin.contains("%no-protection"));
    for call in &calls {
        let visible = format!("{:?}{:?}", call.args(), call.spec.env);
        assert!(!visible.contains("correct horse"));
    }
}

#[test]
fn honours_home_dir_for_key_generation_as_well() {
    let (spawner, gpg) = scripted(Some("/tmp/gh"));
    value_of(block(gpg.generate_key(&ann(), &CallOptions::default())));
    for call in spawner.calls() {
        assert_eq!(call.spec.env["GNUPGHOME"], "/tmp/gh");
    }
}

#[test]
fn generate_key_maps_a_missing_gpg_to_not_found() {
    let (spawner, gpg) = setup();
    spawner.on(is_gen()).spawn_error(ErrorCode::NotFound);
    let e = err_of(block(gpg.generate_key(&ann(), &CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::NotFound);
}

#[test]
fn maps_a_failing_gpg_to_io_and_does_not_leak_the_passphrase_into_the_error() {
    let (spawner, gpg) = setup();
    spawner
        .on(is_gen())
        .stderr("gpg: key generation failed: pinentry cancelled")
        .exit(2);
    let spec = GpgKeySpec {
        passphrase: Some(Secret::new("hunter2-secret")),
        ..ann()
    };
    let e = err_of(block(gpg.generate_key(&spec, &CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(e.details().exit_code(), Some(2));
    let json = serde_json::to_string(&e).unwrap();
    assert!(!json.contains("hunter2-secret"));
    assert!(!format!("{e:?}").contains("hunter2-secret"));
}

#[test]
fn fails_with_io_when_gpg_reports_no_created_key() {
    let (spawner, gpg) = setup();
    spawner.on(is_gen()).stdout("[GNUPG:] PROGRESS primegen\n");
    let e = err_of(block(gpg.generate_key(&ann(), &CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(e.message().key, "error.gpg.noKeyCreated");
}

#[test]
fn fails_with_io_when_the_new_key_is_not_in_the_following_listing() {
    let (spawner, gpg) = setup();
    spawner
        .on(is_gen())
        .stdout(format!("[GNUPG:] KEY_CREATED B {}\n", "AB".repeat(20)));
    spawner.on(is_list()).stdout(listing());
    let e = err_of(block(gpg.generate_key(&ann(), &CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(e.message().key, "error.gpg.keyMissing");
}

#[test]
fn propagates_a_listing_failure_after_creation() {
    let (spawner, gpg) = setup();
    spawner
        .on(is_gen())
        .stdout(format!("[GNUPG:] KEY_CREATED B {FPR}\n"));
    spawner.on(is_list()).exit(2);
    let e = err_of(block(gpg.generate_key(&ann(), &CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::Io);
}

#[test]
fn rejects_an_unusable_spec_with_invalid_argument_without_spawning() {
    let (spawner, gpg) = setup();
    for (name, email) in [
        ("", "a@b.org"),
        ("A", ""),
        ("A\nKey-Type: RSA", "a@b.org"),
        ("A", "a@b.org\n%commit"),
        ("A", "not-an-email"),
        ("A <x>", "a@b.org"),
    ] {
        let spec = GpgKeySpec {
            name: name.to_owned(),
            email: email.to_owned(),
            ..GpgKeySpec::default()
        };
        let e = err_of(block(gpg.generate_key(&spec, &CallOptions::default())));
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{name:?} {email:?}");
    }
    assert!(spawner.calls().is_empty());
}

#[test]
fn generate_key_propagates_cancellation_before_spawning() {
    let (spawner, gpg) = setup();
    let spec = GpgKeySpec {
        name: "A".to_owned(),
        email: "a@b.org".to_owned(),
        ..GpgKeySpec::default()
    };
    let e = err_of(block(gpg.generate_key(&spec, &cancelled_opts())));
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert!(spawner.calls().is_empty());
}

// Rust-only: the hand-written KEY_CREATED matcher against the TS regular expression.
#[test]
fn key_created_matcher_follows_the_typescript_regular_expression() {
    let hex40 = "0123456789abcdef0123456789ABCDEF01234567";
    let cases = [
        (format!("[GNUPG:] KEY_CREATED B {hex40}"), Some(hex40)),
        (
            format!("[GNUPG:] PROGRESS x\r\n[GNUPG:] KEY_CREATED P {hex40} handle\n"),
            Some(hex40),
        ),
        (format!("[GNUPG:] KEY_CREATED B {hex40}-x"), Some(hex40)),
        (format!("[GNUPG:] KEY_CREATED B {hex40}g"), None),
        (format!("[GNUPG:] KEY_CREATED B {hex40}_"), None),
        (format!("[GNUPG:] KEY_CREATED B  {hex40}"), None),
        (format!("[GNUPG:] KEY_CREATED  {hex40}"), None),
        (format!("x[GNUPG:] KEY_CREATED B {hex40}"), None),
        ("[GNUPG:] KEY_CREATED B 0123456789ABCDE".to_owned(), None),
        (format!("[GNUPG:] KEY_CREATED B {}", "A".repeat(65)), None),
    ];
    for (text, expected) in &cases {
        assert_eq!(created_fingerprint(text), *expected, "{text:?}");
    }
    let sixty_four = "A".repeat(64);
    assert_eq!(
        created_fingerprint(&format!("[GNUPG:] KEY_CREATED B {sixty_four}")),
        Some(sixty_four.as_str())
    );
}
