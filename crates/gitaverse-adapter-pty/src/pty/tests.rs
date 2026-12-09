//! Port of `node-pty.test.ts`, against a fake backend.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{
    EnvPort, Platform, PtyExit, PtyHandle, PtyPort, PtySignal, PtySpawnOptions, ShellSpec,
};
use gitaverse_testing::{FakeEnv, FakeEnvOptions};

use super::*;

#[derive(Default)]
struct FakeProc {
    events: Mutex<Option<PtyEvents>>,
    written: Mutex<Vec<String>>,
    sizes: Mutex<Vec<(u16, u16)>>,
    killed: Mutex<Vec<Option<PtySignal>>>,
    throw_on: Mutex<Option<&'static str>>,
}

impl FakeProc {
    fn fails(&self, what: &str) -> bool {
        *self.throw_on.lock().unwrap() == Some(what)
    }

    fn emit(&self, data: &str) {
        let events = self.events.lock().unwrap().clone().unwrap();
        events.data(data);
    }

    fn end(&self, exit_code: i32, signal: Option<i32>) {
        let events = self.events.lock().unwrap().clone().unwrap();
        events.exit(PtyExit { exit_code, signal });
    }

    fn killed(&self) -> Vec<Option<PtySignal>> {
        self.killed.lock().unwrap().clone()
    }
}

struct ProcRef(Arc<FakeProc>);

impl PtyBackendProcess for ProcRef {
    fn pid(&self) -> u32 {
        4242
    }

    fn write(&self, data: &str) -> io::Result<()> {
        if self.0.fails("write") {
            return Err(io::Error::other("boom"));
        }
        self.0.written.lock().unwrap().push(data.to_owned());
        Ok(())
    }

    fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        if self.0.fails("resize") {
            return Err(io::Error::other("boom"));
        }
        self.0.sizes.lock().unwrap().push((cols, rows));
        Ok(())
    }

    fn kill(&self, signal: Option<PtySignal>) -> io::Result<()> {
        self.0.killed.lock().unwrap().push(signal);
        if self.0.fails("kill") {
            return Err(io::Error::other("boom"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Call {
    file: PathBuf,
    args: Vec<String>,
    cols: u16,
    rows: u16,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
}

type SpawnError = Box<dyn Fn() -> io::Error + Send + Sync>;

struct FakeBackend {
    proc: Arc<FakeProc>,
    calls: Mutex<Vec<Call>>,
    spawn_error: Option<SpawnError>,
}

impl FakeBackend {
    fn new(spawn_error: Option<SpawnError>) -> Arc<Self> {
        Arc::new(Self {
            proc: Arc::new(FakeProc::default()),
            calls: Mutex::new(Vec::new()),
            spawn_error,
        })
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}

impl PtyBackend for FakeBackend {
    fn spawn(
        &self,
        r: &PtyBackendSpawn<'_>,
        events: PtyEvents,
    ) -> io::Result<Box<dyn PtyBackendProcess>> {
        self.calls.lock().unwrap().push(Call {
            file: r.file.to_path_buf(),
            args: r.args.to_vec(),
            cols: r.cols,
            rows: r.rows,
            cwd: r.cwd.to_path_buf(),
            env: r.env.clone(),
        });
        if let Some(e) = &self.spawn_error {
            return Err(e());
        }
        *self.proc.events.lock().unwrap() = Some(events);
        Ok(Box::new(ProcRef(Arc::clone(&self.proc))))
    }
}

fn env_of(platform: Platform, vars: &[(&str, &str)]) -> Arc<dyn EnvPort> {
    Arc::new(FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        vars: vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect(),
        ..FakeEnvOptions::default()
    }))
}

/// Jobs handed to the defer seam, run by the test (TS microtasks).
type Job = Box<dyn FnOnce() + Send>;

#[derive(Clone, Default)]
struct Microtasks(Arc<Mutex<Vec<Job>>>);

impl Microtasks {
    fn defer(&self) -> Defer {
        let queue = Arc::clone(&self.0);
        Arc::new(move |job| queue.lock().unwrap().push(job))
    }

    fn run(&self) {
        let jobs: Vec<_> = std::mem::take(&mut *self.0.lock().unwrap());
        for job in jobs {
            job();
        }
    }
}

struct Setup {
    pty: PortablePty,
    backend: Arc<FakeBackend>,
    tasks: Microtasks,
}

impl Setup {
    fn proc(&self) -> &FakeProc {
        &self.backend.proc
    }
}

fn setup_with(spawn_error: Option<SpawnError>) -> Setup {
    let backend = FakeBackend::new(spawn_error);
    let tasks = Microtasks::default();
    let env = env_of(
        Platform::Linux,
        &[
            ("PATH", "/bin"),
            ("HOME", "/h"),
            ("GITHUB_TOKEN", "ghp_fake"),
        ],
    );
    let pty = PortablePty::new(env)
        .with_backend(Arc::clone(&backend) as Arc<dyn PtyBackend>)
        .with_is_directory(|p| p != Path::new("/missing"))
        .with_is_executable(|p| p != Path::new("/bin/nope") && p != Path::new("/bin/sh-missing"))
        .with_defer(tasks.defer());
    Setup {
        pty,
        backend,
        tasks,
    }
}

fn setup() -> Setup {
    setup_with(None)
}

fn sh() -> ShellSpec {
    ShellSpec {
        executable: PathBuf::from("/bin/sh"),
        args: vec!["-i".to_owned()],
    }
}

fn shell(exe: &str) -> ShellSpec {
    ShellSpec {
        executable: PathBuf::from(exe),
        args: Vec::new(),
    }
}

fn at(cwd: &str) -> PtySpawnOptions {
    PtySpawnOptions::new(cwd)
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn code(r: &Result<Box<dyn PtyHandle>>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => match e.code() {
            ErrorCode::InvalidArgument => "InvalidArgument",
            ErrorCode::NotFound => "NotFound",
            ErrorCode::Io => "Io",
            ErrorCode::Unsupported => "Unsupported",
            ErrorCode::Cancelled => "Cancelled",
            _ => "other",
        },
    }
}

// --- NodePty.spawn ---

#[test]
fn passes_shell_args_size_cwd_and_an_allowlisted_environment() {
    let s = setup();
    let mut o = at("/work");
    o.env.insert("FOO".to_owned(), "1".to_owned());
    o.cols = 100;
    o.rows = 30;
    assert!(s.pty.spawn(&sh(), &o, &none()).is_ok());
    let calls = s.backend.calls();
    let call = &calls[0];
    assert_eq!(call.file, Path::new("/bin/sh"));
    assert_eq!(call.args, vec!["-i".to_owned()]);
    assert_eq!((call.cols, call.rows), (100, 30));
    assert_eq!(call.cwd, Path::new("/work"));
    let expected: BTreeMap<String, String> = [
        ("PATH", "/bin"),
        ("HOME", "/h"),
        ("TERM", "xterm-256color"),
        ("FOO", "1"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect();
    assert_eq!(call.env, expected);
}

#[test]
fn defaults_to_80x24() {
    let s = setup();
    let h = s.pty.spawn(&sh(), &at("/w"), &none()).unwrap();
    assert_eq!((h.cols(), h.rows()), (80, 24));
    assert_eq!((DEFAULT_COLS, DEFAULT_ROWS), (80, 24));
}

/// `it.each` with 7 rows. `cols: 1.5`, `rows: -3` and `cols: NaN` cannot be expressed with
/// `u16`; `rows: Infinity` becomes the largest `u16`, and `rows: 1001` is added.
#[test]
fn rejects_the_size_j() {
    for (cols, rows) in [(0, 24), (80, 0), (1001, 24), (80, 1001), (80, u16::MAX)] {
        let s = setup();
        let mut o = at("/w");
        o.cols = cols;
        o.rows = rows;
        let r = s.pty.spawn(&sh(), &o, &none());
        assert_eq!(code(&r), "InvalidArgument", "{cols}x{rows}");
        assert_eq!(s.backend.calls(), Vec::<Call>::new());
    }
    let s = setup();
    let mut o = at("/w");
    o.cols = MAX_PTY_SIZE;
    o.rows = 1;
    assert!(s.pty.spawn(&sh(), &o, &none()).is_ok());
}

#[test]
fn rejects_invalid_executable_args_cwd_and_env_without_spawning() {
    let s = setup();
    let mut bad_env = at("/w");
    bad_env.env.insert("A=B".to_owned(), "x".to_owned());
    let codes: Vec<_> = [
        s.pty.spawn(&shell(""), &at("/w"), &none()),
        s.pty.spawn(&shell("a\0b"), &at("/w"), &none()),
        s.pty.spawn(
            &ShellSpec {
                executable: PathBuf::from("sh"),
                args: vec!["a\0".to_owned()],
            },
            &at("/w"),
            &none(),
        ),
        s.pty.spawn(&sh(), &at(""), &none()),
        s.pty.spawn(&sh(), &at("/w\0"), &none()),
        s.pty.spawn(&sh(), &bad_env, &none()),
    ]
    .iter()
    .map(code)
    .collect();
    assert_eq!(codes, vec!["InvalidArgument"; 6]);
    assert_eq!(s.backend.calls(), Vec::<Call>::new());
}

#[test]
fn not_found_for_a_missing_cwd_carrying_the_path() {
    let s = setup();
    let e = s.pty.spawn(&sh(), &at("/missing"), &none()).err().unwrap();
    assert_eq!(
        (e.code(), e.details().path()),
        (ErrorCode::NotFound, Some("/missing"))
    );
}

#[test]
fn maps_enoent_and_message_based_not_found_to_not_found_others_to_io() {
    let errors: Vec<SpawnError> = vec![
        Box::new(|| io::Error::new(io::ErrorKind::NotFound, "x")),
        Box::new(|| io::Error::other("File not found: /bin/zz")),
        Box::new(|| io::Error::other("forkpty(3) failed.")),
    ];
    let codes: Vec<_> = errors
        .into_iter()
        .map(|e| code(&setup_with(Some(e)).pty.spawn(&sh(), &at("/w"), &none())).to_owned())
        .collect();
    assert_eq!(codes, vec!["NotFound", "NotFound", "Io"]);
}

#[test]
fn not_found_before_spawning_when_the_program_is_missing_absolute_and_bare_names() {
    let s = setup();
    let a = s.pty.spawn(&shell("/bin/nope"), &at("/w"), &none());
    let b = s.pty.spawn(&shell("nope"), &at("/w"), &none());
    assert_eq!([code(&a), code(&b)], ["NotFound", "NotFound"]);
    assert_eq!(s.backend.calls(), Vec::<Call>::new());
    assert!(s.pty.spawn(&shell("sh"), &at("/w"), &none()).is_ok());
}

#[test]
fn resolves_relative_programs_and_relative_path_entries_against_the_spawn_cwd() {
    let checked = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let seen = Arc::clone(&checked);
    let backend = FakeBackend::new(None);
    let pty = PortablePty::new(env_of(Platform::Linux, &[("PATH", "bin:/usr/bin")]))
        .with_backend(backend as Arc<dyn PtyBackend>)
        .with_is_directory(|_| true)
        .with_is_executable(move |p| {
            seen.lock().unwrap().push(p.to_path_buf());
            false
        });
    let a = pty.spawn(&shell("./tool"), &at("/work/repo"), &none());
    let b = pty.spawn(&shell("tool"), &at("/work/repo"), &none());
    assert_eq!([code(&a), code(&b)], ["NotFound", "NotFound"]);
    assert_eq!(
        *checked.lock().unwrap(),
        vec![
            PathBuf::from("/work/repo/tool"),
            PathBuf::from("/work/repo/bin/tool"),
            PathBuf::from("/usr/bin/tool"),
        ]
    );
}

#[test]
fn win32_skips_the_posix_lookup_and_kills_without_a_signal_conpty_has_none() {
    let backend = FakeBackend::new(None);
    let pty = PortablePty::new(env_of(Platform::Win32, &[]))
        .with_backend(Arc::clone(&backend) as Arc<dyn PtyBackend>)
        .with_is_directory(|_| true)
        .with_is_executable(|_| false);
    let token = CancellationToken::new();
    let h = pty
        .spawn(
            &shell("cmd.exe"),
            &at("C:\\w"),
            &CallOptions::with_cancel(token.clone()),
        )
        .unwrap();
    let files: Vec<_> = backend.calls().into_iter().map(|c| c.file).collect();
    assert_eq!(files, vec![PathBuf::from("cmd.exe")]);
    h.kill(PtySignal::Term);
    token.cancel();
    assert_eq!(backend.proc.killed(), vec![None, None]);
}

#[test]
fn unsupported_when_the_native_module_cannot_load_and_retries_the_load_next_time() {
    let n = Arc::new(AtomicUsize::new(0));
    let backend = FakeBackend::new(None);
    let pty = PortablePty::new(env_of(Platform::Linux, &[]))
        .with_is_directory(|_| true)
        .with_is_executable(|_| true)
        .with_backend_loader(move || {
            if n.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(io::Error::other("Cannot find module pty.node"));
            }
            Ok(Arc::clone(&backend) as Arc<dyn PtyBackend>)
        });
    let first = pty.spawn(&sh(), &at("/w"), &none());
    assert_eq!(code(&first), "Unsupported");
    assert!(pty.spawn(&sh(), &at("/w"), &none()).is_ok());
}

#[test]
fn cancelled_when_the_signal_is_already_aborted() {
    let s = setup();
    let token = CancellationToken::new();
    token.cancel();
    let r = s
        .pty
        .spawn(&sh(), &at("/w"), &CallOptions::with_cancel(token));
    assert_eq!(code(&r), "Cancelled");
    assert_eq!(s.backend.calls(), Vec::<Call>::new());
}

#[test]
fn kills_the_process_when_the_signal_aborts_later_and_detaches_after_exit() {
    let s = setup();
    let token = CancellationToken::new();
    let _h = s
        .pty
        .spawn(&sh(), &at("/w"), &CallOptions::with_cancel(token.clone()))
        .unwrap();
    token.cancel();
    assert_eq!(s.proc().killed(), vec![Some(PtySignal::Kill)]);
}

#[test]
fn does_not_leave_the_abort_listener_after_the_process_exited() {
    let s = setup();
    let token = CancellationToken::new();
    let h = s
        .pty
        .spawn(&sh(), &at("/w"), &CallOptions::with_cancel(token.clone()))
        .unwrap();
    assert_eq!(token.registration_count(), 1);
    s.proc().end(0, None);
    smol::block_on(h.exit());
    assert_eq!(token.registration_count(), 0);
    token.cancel();
    assert_eq!(s.proc().killed(), Vec::<Option<PtySignal>>::new());
}

#[test]
fn does_not_leak_secrets_from_the_host_environment_into_errors() {
    // In GitHub's token format, built at run time so that the source holds no token (GitHub
    // reports tokens found in public repositories to their issuer).
    let token = format!("ghp_{}", "abcdefghijklmnopqrstuvwxyz0123456789");
    let in_error = token.clone();
    let s = setup_with(Some(Box::new(move || {
        io::Error::other(format!("failed with {in_error}"))
    })));
    let e = s.pty.spawn(&sh(), &at("/w"), &none()).err().unwrap();
    assert!(!format!("{e:?}").contains(&token));
    assert!(!format!("{e}").contains(&token));
}

// --- PtyHandle ---

fn started() -> (Setup, Box<dyn PtyHandle>) {
    let s = setup();
    let h = s.pty.spawn(&sh(), &at("/w"), &none()).unwrap();
    (s, h)
}

fn recorder() -> (Arc<Mutex<Vec<String>>>, PtyDataListener) {
    let got = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&got);
    (
        got,
        Box::new(move |c: &str| sink.lock().unwrap().push(c.to_owned())),
    )
}

#[test]
fn delivers_data_to_every_listener_in_order_until_released() {
    let (s, h) = started();
    let (a, la) = recorder();
    let (b, lb) = recorder();
    let _keep = h.on_data(la);
    let rel = h.on_data(lb);
    s.proc().emit("hé");
    s.proc().emit("llo 👍\r\n");
    rel.release();
    s.proc().emit("!");
    assert_eq!(*a.lock().unwrap(), vec!["hé", "llo 👍\r\n", "!"]);
    assert_eq!(*b.lock().unwrap(), vec!["hé", "llo 👍\r\n"]);
}

#[test]
fn write_forwards_verbatim_including_control_characters() {
    let (s, h) = started();
    assert!(h.write("ls\r").is_ok());
    assert!(h.write("\u{3}").is_ok());
    assert_eq!(*s.proc().written.lock().unwrap(), vec!["ls\r", "\u{3}"]);
}

#[test]
fn write_and_resize_map_backend_failures_to_io() {
    let (s, h) = started();
    *s.proc().throw_on.lock().unwrap() = Some("write");
    assert_eq!(h.write("x").unwrap_err().code(), ErrorCode::Io);
    *s.proc().throw_on.lock().unwrap() = Some("resize");
    assert_eq!(h.resize(10, 10).unwrap_err().code(), ErrorCode::Io);
    assert_eq!((h.cols(), h.rows()), (80, 24));
}

#[test]
fn resize_updates_the_size_and_validates() {
    let (s, h) = started();
    assert!(h.resize(120, 40).is_ok());
    assert_eq!((h.cols(), h.rows()), (120, 40));
    assert_eq!(*s.proc().sizes.lock().unwrap(), vec![(120, 40)]);
    assert_eq!(
        h.resize(0, 5).unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        h.resize(5, 1001).unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(s.proc().sizes.lock().unwrap().len(), 1);
}

#[test]
fn exit_resolves_with_code_and_signal_notifies_listeners_once_then_rejects_writes() {
    let (s, h) = started();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let _keep = h.on_exit(Box::new(move |e| sink.lock().unwrap().push(e)));
    s.proc().end(137, Some(9));
    s.proc().end(0, None);
    let expected = PtyExit {
        exit_code: 137,
        signal: Some(9),
    };
    assert_eq!(smol::block_on(h.exit()), expected);
    assert_eq!(smol::block_on(h.exit()), expected);
    assert_eq!(*seen.lock().unwrap(), vec![expected]);
    assert_eq!(
        h.write("x").unwrap_err().code(),
        ErrorCode::PreconditionFailed
    );
    assert_eq!(
        h.resize(5, 5).unwrap_err().code(),
        ErrorCode::PreconditionFailed
    );
    h.kill(PtySignal::Term);
    assert_eq!(s.proc().killed(), Vec::<Option<PtySignal>>::new());
}

#[test]
fn signal_0_is_not_reported_as_a_signal() {
    let (s, h) = started();
    s.proc().end(0, Some(0));
    assert_eq!(
        smol::block_on(h.exit()),
        PtyExit {
            exit_code: 0,
            signal: None
        }
    );
}

#[test]
fn a_late_on_exit_listener_is_called_asynchronously_exactly_once() {
    let (s, h) = started();
    s.proc().end(3, None);
    smol::block_on(h.exit());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let _keep = h.on_exit(Box::new(move |e| sink.lock().unwrap().push(e)));
    assert_eq!(*seen.lock().unwrap(), Vec::<PtyExit>::new());
    s.tasks.run();
    s.tasks.run();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![PtyExit {
            exit_code: 3,
            signal: None
        }]
    );
}

#[test]
fn a_late_on_exit_listener_released_before_delivery_is_not_called() {
    let (s, h) = started();
    s.proc().end(1, None);
    smol::block_on(h.exit());
    let called = Arc::new(AtomicUsize::new(0));
    let c = Arc::clone(&called);
    h.on_exit(Box::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
    }))
    .release();
    s.tasks.run();
    assert_eq!(called.load(Ordering::SeqCst), 0);
}

#[test]
fn data_after_exit_reaches_nobody() {
    let (s, h) = started();
    let (got, l) = recorder();
    let _keep = h.on_data(l);
    s.proc().end(0, None);
    s.proc().emit("late");
    assert_eq!(*got.lock().unwrap(), Vec::<String>::new());
}

#[test]
fn kill_forwards_the_signal_is_best_effort_and_never_throws() {
    let (s, h) = started();
    h.kill(PtySignal::Hup);
    *s.proc().throw_on.lock().unwrap() = Some("kill");
    h.kill(PtySignal::Term);
    assert_eq!(
        s.proc().killed(),
        vec![Some(PtySignal::Hup), Some(PtySignal::Term)]
    );
}

// --- Rust-only ---

#[test]
fn dropping_the_handle_of_a_live_session_hangs_it_up() {
    let (s, h) = started();
    let exit = h.exit();
    drop(h);
    assert_eq!(s.proc().killed(), vec![Some(PtySignal::Hup)]);
    s.proc().end(0, Some(1));
    assert_eq!(
        smol::block_on(exit),
        PtyExit {
            exit_code: 0,
            signal: Some(1)
        }
    );
}

#[test]
fn dropping_the_handle_after_the_exit_signals_nothing() {
    let (s, h) = started();
    s.proc().end(0, None);
    drop(h);
    assert_eq!(s.proc().killed(), Vec::<Option<PtySignal>>::new());
}

#[test]
fn a_listener_added_after_the_exit_never_receives_data_and_releases_cleanly() {
    let (s, h) = started();
    s.proc().end(0, None);
    let (got, l) = recorder();
    let rel = h.on_data(l);
    s.proc().emit("x");
    rel.release();
    assert_eq!(*got.lock().unwrap(), Vec::<String>::new());
}

#[test]
fn an_exit_listener_released_before_the_exit_is_not_called() {
    let (s, h) = started();
    let called = Arc::new(AtomicUsize::new(0));
    let c = Arc::clone(&called);
    h.on_exit(Box::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
    }))
    .release();
    s.proc().end(0, None);
    assert_eq!(called.load(Ordering::SeqCst), 0);
}

#[test]
fn the_size_error_names_the_maximum() {
    let (_s, h) = started();
    let e = h.resize(0, 0).unwrap_err();
    assert_eq!(e.message().key, "pty.size.invalid");
    assert!(format!("{:?}", e.message()).contains("1000"));
}
