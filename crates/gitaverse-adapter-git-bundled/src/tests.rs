//! Port of `bundled-git.test.ts`, plus Rust-only cases for the Node path and architecture
//! rules the TypeScript code got from Node.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_git_exec::{
    EnvPolicy, GitInstallation, GitLocatorDeps, capabilities_for, parse_git_version,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, LogLevel, Result,
};
use gitaverse_ports::Platform;
use gitaverse_testing::process::{ArgvMatcherSpec, ArgvToken, FakeProcessSpawner};
use gitaverse_testing::{
    FakeEnv, FakeEnvOptions, InMemoryFileSystem, InMemoryFileSystemOptions, RecordingLogger,
};

use crate::layout::node_arch;
use crate::strategy::matches_pin;
use crate::{
    BUNDLE_ROOT_ENV_VAR, BundleLayout, BundledGitOptions, BundledGitStrategy, LocateOptions,
    LocatorChain, LocatorStrategy, SystemGitStrategy, bundle_dir_name, default_locator_chain,
    host_arch, platform_name, resolve_bundled_git,
};

/// Two inert dispatchers that live for the whole test binary. While only one dispatcher is
/// registered, tracing-core caches a callsite's interest from the dispatcher of the thread that
/// first reaches it, so a callsite first hit by a parallel test without a logger is cached as
/// `never` and a logging test misses its record. With more dispatchers registered the interest
/// is the union over all of them and is rebuilt when a logger is installed (the same fix as
/// `gitaverse-adapter-os`'s `internal::test_logs`).
static INERT_DISPATCHERS: std::sync::LazyLock<[tracing::Dispatch; 2]> =
    std::sync::LazyLock::new(|| {
        [
            tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()),
            tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()),
        ]
    });

/// A `RecordingLogger` that is reliable when tests run in parallel.
fn logger() -> RecordingLogger {
    std::sync::LazyLock::force(&INERT_DISPATCHERS);
    let logger = RecordingLogger::new();
    tracing::callsite::rebuild_interest_cache();
    logger
}

const ROOT: &str = "/opt/app/git";
const EXE: &str = "/opt/app/git/linux-x64/bin/git";

struct Setup {
    spawner: FakeProcessSpawner,
    deps: GitLocatorDeps,
}

#[derive(Default, Clone, Copy)]
struct SetupOpts<'a> {
    platform: Option<Platform>,
    vars: &'a [(&'a str, &'a str)],
    files: Option<&'a [&'a str]>,
}

fn setup(o: SetupOpts<'_>) -> Setup {
    let platform = o.platform.unwrap_or(Platform::Linux);
    let mut vars = vec![("PATH".to_owned(), Some("/usr/bin".to_owned()))];
    vars.extend(
        o.vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned()))),
    );
    let env = FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        vars,
        ..FakeEnvOptions::default()
    });
    let fs = InMemoryFileSystem::with_options(InMemoryFileSystemOptions {
        windows: platform == Platform::Win32,
        ..InMemoryFileSystemOptions::default()
    });
    for f in o.files.unwrap_or(&[EXE]) {
        fs.seed_file(f, "bin");
    }
    let spawner = FakeProcessSpawner::new();
    Setup {
        deps: GitLocatorDeps {
            env: Arc::new(env),
            fs: Arc::new(fs),
            spawner: Arc::new(spawner.clone()),
            env_policy: EnvPolicy::default(),
        },
        spawner,
    }
}

fn answer(s: &FakeProcessSpawner, executable: &str, text: &str, exit: i32) {
    s.on(ArgvMatcherSpec {
        args: vec![ArgvToken::from("--version")],
        exact: true,
        executable: Some(ArgvToken::from(executable)),
        cwd: None,
    })
    .stdout(text)
    .exit(exit)
    .persist();
}

fn opts(root: &str, arch: &str) -> BundledGitOptions {
    BundledGitOptions {
        bundle_root: Some(root.to_owned()),
        arch: Some(arch.to_owned()),
        ..BundledGitOptions::default()
    }
}

fn run<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

fn locate(s: &dyn LocatorStrategy, o: LocateOptions) -> Result<Option<GitInstallation>> {
    run(s.locate(o, &CallOptions::default()))
}

fn executable(r: &Result<Option<GitInstallation>>) -> Option<String> {
    match r {
        Ok(Some(inst)) => Some(inst.executable.to_string_lossy().into_owned()),
        _ => None,
    }
}

fn is_null(r: &Result<Option<GitInstallation>>) -> bool {
    matches!(r, Ok(None))
}

fn cancelled_opts() -> CallOptions {
    let token = CancellationToken::new();
    token.cancel();
    CallOptions::with_cancel(token)
}

fn fake_inst(executable: &str) -> GitInstallation {
    let version = parse_git_version("git version 2.43.0").unwrap();
    GitInstallation {
        executable: executable.into(),
        capabilities: capabilities_for(&version, executable, Platform::Linux),
        version,
        env: std::collections::BTreeMap::new(),
        platform: Platform::Linux,
        env_policy: EnvPolicy::default(),
    }
}

// ---- resolveBundledGit ----

#[test]
fn platform_arch() {
    // `it.each` rows `%s %s`.
    let rows = [
        (Platform::Linux, "x64", "/r", "/r/linux-x64/bin/git"),
        (Platform::Darwin, "arm64", "/r", "/r/darwin-arm64/bin/git"),
        (
            Platform::Win32,
            "x64",
            "C:\\App\\git",
            "C:\\App\\git\\win32-x64\\cmd\\git.exe",
        ),
    ];
    for (platform, arch, root, expected) in rows {
        assert_eq!(
            resolve_bundled_git(platform, arch, root).map(|l| l.executable),
            Some(expected.to_owned()),
            "{platform:?} {arch}"
        );
    }
}

#[test]
fn puts_the_bundle_under_root_platform_arch() {
    assert_eq!(
        resolve_bundled_git(Platform::Linux, "x64", "/r"),
        Some(BundleLayout {
            dir: "/r/linux-x64".to_owned(),
            executable: "/r/linux-x64/bin/git".to_owned(),
        })
    );
    assert_eq!(
        resolve_bundled_git(Platform::Win32, "arm64", "\\\\srv\\share").map(|l| l.dir),
        Some("\\\\srv\\share\\win32-arm64".to_owned())
    );
    assert_eq!(bundle_dir_name(Platform::Darwin, "arm64"), "darwin-arm64");
}

#[test]
fn rejects_relative_roots_empty_roots_and_path_like_architectures() {
    assert_eq!(resolve_bundled_git(Platform::Linux, "x64", "rel/dir"), None);
    assert_eq!(resolve_bundled_git(Platform::Linux, "x64", ""), None);
    assert_eq!(resolve_bundled_git(Platform::Win32, "x64", "/posix"), None);
    for arch in ["", "../x", "x/y", "x y", "x\\y"] {
        assert_eq!(
            resolve_bundled_git(Platform::Linux, arch, "/r"),
            None,
            "{arch}"
        );
    }
}

fn assert_never_escapes(arch: &str) {
    if let Some(l) = resolve_bundled_git(Platform::Linux, arch, "/r") {
        assert_eq!(l.dir, format!("/r/linux-{arch}"));
        assert_eq!(l.executable, format!("/r/linux-{arch}/bin/git"));
    }
}

#[test]
fn never_escapes_the_root_property() {
    // TS: fast-check over `string()` and `/^[A-Za-z0-9_./\\]{0,8}$/`. Here every string of up
    // to three characters over that alphabet (exhaustive), plus longer and non-ASCII samples.
    let alphabet: Vec<char> = ('A'..='Z')
        .chain('a'..='z')
        .chain('0'..='9')
        .chain(['_', '.', '/', '\\'])
        .collect();
    assert_never_escapes("");
    for a in &alphabet {
        assert_never_escapes(&a.to_string());
        for b in &alphabet {
            assert_never_escapes(&format!("{a}{b}"));
            for c in &alphabet {
                assert_never_escapes(&format!("{a}{b}{c}"));
            }
        }
    }
    for arch in [
        "x64_v2__",
        "..",
        "a/../..",
        "ä",
        "x\u{0}",
        "x\n",
        " x64",
        "x64 ",
        "\u{1F600}",
        "日本",
        "a.b.c.d.",
        "\\\\..\\..",
    ] {
        assert_never_escapes(arch);
    }
}

// ---- BundledGitStrategy ----

#[test]
fn locates_the_bundle_and_returns_the_locator_installation_unchanged() {
    let s = setup(SetupOpts {
        vars: &[("GIT_EXEC_PATH", "/evil/libexec"), ("HOME", "/home/u")],
        files: Some(&[EXE, "/opt/app/git/linux-x64/libexec/git-core/git-add"]),
        ..SetupOpts::default()
    });
    answer(&s.spawner, EXE, "git version 2.45.2\n", 0);
    let strategy = BundledGitStrategy::new(s.deps.clone(), opts(ROOT, "x64"));
    let inst = locate(&strategy, LocateOptions::default())
        .unwrap()
        .expect("bundle not located");
    assert_eq!(inst.executable.to_string_lossy(), EXE);
    assert_eq!(inst.version.raw, "2.45.2");
    assert_eq!(inst.platform, Platform::Linux);
    // Only the allowlisted inherited environment; no exec-path redirection of any origin.
    let env: Vec<(&str, &str)> = inst
        .env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(env, [("HOME", "/home/u"), ("PATH", "/usr/bin")]);
    // TS also asserts `Object.isFrozen`: Rust values are immutable unless owned mutably.
    let spawned: Vec<String> = s
        .spawner
        .calls()
        .iter()
        .map(|c| c.spec.executable.to_string_lossy().into_owned())
        .collect();
    assert_eq!(spawned, [EXE]);
}

#[test]
fn locates_a_windows_bundle_under_cmd_git_exe() {
    let exe = "C:\\g\\win32-x64\\cmd\\git.exe";
    let w = setup(SetupOpts {
        platform: Some(Platform::Win32),
        files: Some(&[exe]),
        ..SetupOpts::default()
    });
    answer(&w.spawner, exe, "git version 2.45.1.windows.1\n", 0);
    let strategy = BundledGitStrategy::new(w.deps.clone(), opts("C:\\g", "x64"));
    let inst = locate(&strategy, LocateOptions::default())
        .unwrap()
        .expect("bundle not located");
    assert_eq!(inst.executable.to_string_lossy(), exe);
    assert_eq!(inst.platform, Platform::Win32);
}

#[test]
fn uses_the_architecture_to_pick_the_bundle() {
    let arm = "/opt/app/git/linux-arm64/bin/git";
    let s = setup(SetupOpts {
        files: Some(&[EXE, arm]),
        ..SetupOpts::default()
    });
    answer(&s.spawner, EXE, "git version 2.45.0\n", 0);
    answer(&s.spawner, arm, "git version 2.45.0\n", 0);
    let strategy = BundledGitStrategy::new(s.deps.clone(), opts(ROOT, "arm64"));
    let r = locate(&strategy, LocateOptions::default());
    assert_eq!(executable(&r).as_deref(), Some(arm));
}

#[test]
fn reads_the_root_from_the_environment_variable() {
    let s = setup(SetupOpts {
        vars: &[(BUNDLE_ROOT_ENV_VAR, ROOT)],
        ..SetupOpts::default()
    });
    answer(&s.spawner, EXE, "git version 2.43.0\n", 0);
    let strategy = BundledGitStrategy::new(
        s.deps.clone(),
        BundledGitOptions {
            arch: Some("x64".to_owned()),
            ..BundledGitOptions::default()
        },
    );
    let r = locate(&strategy, LocateOptions::default());
    assert_eq!(executable(&r).as_deref(), Some(EXE));
}

#[test]
fn returns_null_without_a_root_with_a_relative_root_and_with_the_toggle_on() {
    let s = setup(SetupOpts::default());
    let none = BundledGitStrategy::new(s.deps.clone(), BundledGitOptions::default());
    assert!(is_null(&locate(&none, LocateOptions::default())));
    let rel = BundledGitStrategy::new(
        s.deps.clone(),
        BundledGitOptions {
            bundle_root: Some("rel".to_owned()),
            ..BundledGitOptions::default()
        },
    );
    assert!(is_null(&locate(&rel, LocateOptions::default())));
    answer(&s.spawner, EXE, "git version 2.43.0\n", 0);
    let on = BundledGitStrategy::new(
        s.deps.clone(),
        BundledGitOptions {
            use_system_git: true,
            ..opts(ROOT, "x64")
        },
    );
    assert!(is_null(&locate(&on, LocateOptions::default())));
    assert!(s.spawner.calls().is_empty());
    let off = locate(&on, LocateOptions::use_system_git(false));
    assert!(matches!(off, Ok(Some(_))));
    let per = BundledGitStrategy::new(s.deps.clone(), opts(ROOT, "x64"));
    assert!(is_null(&locate(&per, LocateOptions::use_system_git(true))));
}

#[test]
fn returns_null_for_a_missing_broken_unparsable_or_too_old_bundle() {
    let o = || opts(ROOT, "x64");
    let missing = setup(SetupOpts {
        files: Some(&[]),
        ..SetupOpts::default()
    });
    let strategy = BundledGitStrategy::new(missing.deps.clone(), o());
    assert!(is_null(&locate(&strategy, LocateOptions::default())));

    let broken = setup(SetupOpts::default());
    answer(&broken.spawner, EXE, "", 127);
    let strategy = BundledGitStrategy::new(broken.deps.clone(), o());
    assert!(is_null(&locate(&strategy, LocateOptions::default())));

    let junk = setup(SetupOpts::default());
    answer(&junk.spawner, EXE, "hello\n", 0);
    let strategy = BundledGitStrategy::new(junk.deps.clone(), o());
    assert!(is_null(&locate(&strategy, LocateOptions::default())));

    let old = setup(SetupOpts::default());
    answer(&old.spawner, EXE, "git version 2.30.0\n", 0);
    let log = logger();
    let strategy = BundledGitStrategy::new(old.deps.clone(), o());
    let r = log.with_default(|| locate(&strategy, LocateOptions::default()));
    assert!(is_null(&r));
    assert!(
        log.messages(Some(LogLevel::Debug))
            .contains(&"git.bundled.unusable".to_owned())
    );
    let record = &log.find("git.bundled.unusable")[0];
    assert_eq!(
        record.fields.get("code").and_then(|v| v.as_str()),
        Some("GitVersionUnsupported")
    );
}

#[test]
fn enforces_a_pinned_version() {
    let s = setup(SetupOpts::default());
    answer(&s.spawner, EXE, "git version 2.45.2\n", 0);
    let mk = |v: &str| {
        BundledGitStrategy::new(
            s.deps.clone(),
            BundledGitOptions {
                expected_version: Some(v.to_owned()),
                ..opts(ROOT, "x64")
            },
        )
    };
    let log = logger();
    log.with_default(|| {
        assert!(matches!(
            locate(&mk("2.45.2"), LocateOptions::default()),
            Ok(Some(_))
        ));
        assert!(is_null(&locate(&mk("2.45"), LocateOptions::default())));
        assert!(
            log.messages(Some(LogLevel::Warn))
                .contains(&"git.bundled.versionMismatch".to_owned())
        );
        assert!(is_null(&locate(&mk("latest"), LocateOptions::default())));
    });
}

#[test]
fn propagates_cancellation_and_timeouts() {
    let s = setup(SetupOpts::default());
    let st = BundledGitStrategy::new(s.deps.clone(), opts(ROOT, "x64"));
    let r = run(st.locate(LocateOptions::default(), &cancelled_opts()));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);

    s.spawner
        .on(ArgvMatcherSpec {
            args: vec![ArgvToken::from("--version")],
            exact: true,
            executable: Some(ArgvToken::from(EXE)),
            cwd: None,
        })
        .signal("SIGKILL");
    let t = run(st.locate(
        LocateOptions::default(),
        &CallOptions {
            timeout: Some(Duration::from_millis(20)),
            ..CallOptions::default()
        },
    ));
    assert_eq!(t.unwrap_err().code(), ErrorCode::Timeout);
}

// ---- SystemGitStrategy and LocatorChain ----

#[test]
fn finds_git_on_path_returns_null_when_absent() {
    let s = setup(SetupOpts {
        files: Some(&["/usr/bin/git"]),
        ..SetupOpts::default()
    });
    answer(&s.spawner, "/usr/bin/git", "git version 2.43.0\n", 0);
    let r = locate(
        &SystemGitStrategy::new(s.deps.clone(), None),
        LocateOptions::default(),
    );
    assert_eq!(executable(&r).as_deref(), Some("/usr/bin/git"));
    let none = setup(SetupOpts {
        files: Some(&[]),
        ..SetupOpts::default()
    });
    assert!(is_null(&locate(
        &SystemGitStrategy::new(none.deps.clone(), None),
        LocateOptions::default()
    )));
}

#[test]
fn honours_a_preferred_path_and_propagates_cancellation() {
    let s = setup(SetupOpts {
        files: Some(&["/x/git"]),
        ..SetupOpts::default()
    });
    answer(&s.spawner, "/x/git", "git version 2.43.0\n", 0);
    let r = locate(
        &SystemGitStrategy::new(s.deps.clone(), Some("/x/git".to_owned())),
        LocateOptions::default(),
    );
    assert_eq!(executable(&r).as_deref(), Some("/x/git"));
    let a = run(SystemGitStrategy::new(s.deps.clone(), None)
        .locate(LocateOptions::default(), &cancelled_opts()));
    assert_eq!(a.unwrap_err().code(), ErrorCode::Cancelled);
}

type Answer = Arc<dyn Fn() -> Result<Option<GitInstallation>> + Send + Sync>;

/// A strategy that records its name and answers from a closure (the TS object literals).
struct Scripted {
    name: &'static str,
    answer: Answer,
    calls: Arc<Mutex<Vec<&'static str>>>,
}

impl LocatorStrategy for Scripted {
    fn locate<'a>(
        &'a self,
        _o: LocateOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitInstallation>>> {
        self.calls.lock().unwrap().push(self.name);
        let r = (self.answer)();
        Box::pin(std::future::ready(r))
    }
}

fn scripted(
    name: &'static str,
    calls: &Arc<Mutex<Vec<&'static str>>>,
    answer: impl Fn() -> Result<Option<GitInstallation>> + Send + Sync + 'static,
) -> Arc<dyn LocatorStrategy> {
    Arc::new(Scripted {
        name,
        answer: Arc::new(answer),
        calls: Arc::clone(calls),
    })
}

#[test]
fn tries_strategies_in_order_and_stops_at_the_first_hit() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let chain = LocatorChain::new(vec![
        scripted("a", &calls, || Ok(None)),
        scripted("b", &calls, || Ok(Some(fake_inst("/g")))),
        scripted("c", &calls, || Ok(Some(fake_inst("/g")))),
    ]);
    let r = locate(&chain, LocateOptions::default());
    assert_eq!(r.unwrap(), Some(fake_inst("/g")));
    assert_eq!(*calls.lock().unwrap(), ["a", "b"]);
    assert!(is_null(&locate(
        &LocatorChain::new(Vec::new()),
        LocateOptions::default()
    )));
}

#[test]
fn stops_the_chain_on_an_error_and_on_cancellation() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let chain = LocatorChain::new(vec![
        scripted("e", &calls, || {
            Err(AppError::timeout(Duration::from_secs(1)))
        }),
        scripted("x", &calls, || Ok(None)),
    ]);
    let r = locate(&chain, LocateOptions::default());
    assert_eq!(r.unwrap_err().code(), ErrorCode::Timeout);
    assert_eq!(*calls.lock().unwrap(), ["e"]);
    let c = run(chain.locate(LocateOptions::default(), &cancelled_opts()));
    assert_eq!(c.unwrap_err().code(), ErrorCode::Cancelled);
    assert_eq!(*calls.lock().unwrap(), ["e"]);
}

#[test]
fn default_locator_chain_falls_back_to_system_git_when_the_bundle_is_absent_or_toggled_off() {
    let s = setup(SetupOpts {
        files: Some(&["/usr/bin/git", EXE]),
        ..SetupOpts::default()
    });
    answer(&s.spawner, "/usr/bin/git", "git version 2.43.0\n", 0);
    answer(&s.spawner, EXE, "git version 2.45.0\n", 0);
    let chain = default_locator_chain(s.deps.clone(), opts(ROOT, "x64"));
    let bundled = locate(&chain, LocateOptions::default());
    assert_eq!(executable(&bundled).as_deref(), Some(EXE));
    let sys = locate(&chain, LocateOptions::use_system_git(true));
    assert_eq!(executable(&sys).as_deref(), Some("/usr/bin/git"));
}

// ---- Rust-only: rules TypeScript took from Node ----

#[test]
fn joins_like_node_path_win32_and_path_posix() {
    let cases = [
        (Platform::Linux, "/r/", "/r/linux-x64"),
        (Platform::Linux, "//r/./a/../", "/r/linux-x64"),
        (Platform::Darwin, "/", "/darwin-x64"),
        (Platform::Win32, "C:/App/git/", "C:\\App\\git\\win32-x64"),
        (Platform::Win32, "c:\\", "c:\\win32-x64"),
        (
            Platform::Win32,
            "\\\\srv\\share\\",
            "\\\\srv\\share\\win32-x64",
        ),
        (
            Platform::Win32,
            "\\\\srv\\share\\..\\..\\x",
            "\\\\srv\\share\\x\\win32-x64",
        ),
        // Only a server: Node takes the next segment as the share and adds a separator.
        (Platform::Win32, "\\\\srv", "\\\\srv\\win32-x64\\"),
        // Three leading separators are not UNC: Node collapses them.
        (Platform::Win32, "\\\\\\srv", "\\srv\\win32-x64"),
    ];
    for (platform, root, dir) in cases {
        assert_eq!(
            resolve_bundled_git(platform, "x64", root).map(|l| l.dir),
            Some(dir.to_owned()),
            "{root}"
        );
    }
    assert_eq!(
        resolve_bundled_git(Platform::Win32, "x64", "\\\\srv").map(|l| l.executable),
        Some("\\\\srv\\win32-x64\\cmd\\git.exe".to_owned())
    );
    for root in ["C:", "C:rel", "\\single", "/posix", "rel"] {
        assert_eq!(
            resolve_bundled_git(Platform::Win32, "x64", root),
            None,
            "{root}"
        );
    }
}

#[test]
fn names_architectures_and_platforms_like_node() {
    assert_eq!(node_arch("x86_64", true), "x64");
    assert_eq!(node_arch("aarch64", true), "arm64");
    assert_eq!(node_arch("x86", true), "ia32");
    assert_eq!(node_arch("arm", true), "arm");
    assert_eq!(node_arch("loongarch64", true), "loong64");
    assert_eq!(node_arch("powerpc64", false), "ppc64");
    assert_eq!(node_arch("mips", true), "mipsel");
    assert_eq!(node_arch("mips", false), "mips");
    assert_eq!(node_arch("riscv64", true), "riscv64");
    assert_eq!(node_arch("s390x", false), "s390x");
    // The host's name is always a valid path segment.
    assert!(resolve_bundled_git(Platform::Linux, host_arch(), "/r").is_some());
    assert_eq!(platform_name(Platform::Linux), "linux");
    assert_eq!(platform_name(Platform::Darwin), "darwin");
    assert_eq!(platform_name(Platform::Win32), "win32");
}

#[test]
fn matches_a_pin_like_the_typescript_regex() {
    let inst = |v: &str| {
        let mut i = fake_inst("/g");
        i.version = parse_git_version(&format!("git version {v}")).unwrap();
        i
    };
    assert!(matches_pin(&inst("2.45.2"), "2.45.2"));
    assert!(matches_pin(&inst("2.45.2"), "02.045.2"));
    assert!(matches_pin(&inst("2.45.0"), "2.45"));
    assert!(matches_pin(&inst("2.45.1.windows.1"), "2.45.1"));
    for bad in [
        "2.45.2 ",
        " 2.45.2",
        "2.45.2\n",
        "2",
        "2.45.2.1",
        "2..2",
        "v2.45.2",
        "2.45.x",
        "",
        "2.45.99999999999999999999",
    ] {
        assert!(!matches_pin(&inst("2.45.2"), bad), "{bad:?}");
    }
    assert!(!matches_pin(&inst("2.45.2"), "2.45"));
}
