//! Port of `locate/git-locator.test.ts`.

use std::sync::Arc;
use std::time::Duration;

use gitaverse_domain::{ObjectFormat, RepoId, RepoPath, RepositoryInfo};
use gitaverse_kernel::{CallOptions, CancellationToken, DetailValue, ErrorCode, Result};
use gitaverse_ports::{GitVersion, Platform};

use super::git_locator::{
    GitLocator, GitLocatorDeps, MAX_COMMIT_GRAPH_PROBE_BYTES, commit_graph_chunk_ids,
    well_known_git_paths,
};
use super::installation::{
    GitInstallation, RefFormat, RepoCapabilities, capabilities_for, compare_git_versions,
    git_at_least, parse_git_version,
};
use crate::command::EnvPolicy;
use crate::test_support::{
    FakeEnv, FakeProcessSpawner, InMemoryFileSystem, InstOpts, TestEx, fake_installation,
    unwrap_err,
};

fn version_of(spawner: &FakeProcessSpawner, executable: &str, text: &str, exit: i32) {
    spawner
        .on_exact(executable, &["--version"])
        .stdout(text)
        .exit(exit);
}

fn locator(env: FakeEnv, fs: Arc<InMemoryFileSystem>, spawner: &FakeProcessSpawner) -> GitLocator {
    GitLocator::new(GitLocatorDeps {
        env: Arc::new(env),
        fs,
        spawner: Arc::new(spawner.clone()),
        env_policy: EnvPolicy::default(),
    })
}

fn locate(loc: &GitLocator, preferred: Option<&str>, opts: CallOptions) -> Result<GitInstallation> {
    let loc = loc.clone();
    let preferred = preferred.map(str::to_owned);
    TestEx::new().run(async move { loc.locate(preferred.as_deref(), &opts).await })
}

fn searched(e: &gitaverse_kernel::AppError) -> Vec<String> {
    match e.details().get("searched") {
        Some(DetailValue::List(items)) => items
            .iter()
            .map(|i| i.as_str().unwrap().to_owned())
            .collect(),
        other => panic!("no searched list: {other:?}"),
    }
}

fn fs_with(files: &[&str]) -> Arc<InMemoryFileSystem> {
    let fs = InMemoryFileSystem::new();
    let seeded: Vec<(&str, &[u8])> = files.iter().map(|f| (*f, b"bin".as_slice())).collect();
    fs.seed(&seeded);
    Arc::new(fs)
}

// ---- GitLocator.locate ----

#[test]
fn finds_git_on_path_first_absolute_entry_wins_and_filters_the_environment() {
    let env = FakeEnv::new(
        Platform::Linux,
        &[
            ("PATH", "relative/bin::/opt/git/bin:/usr/bin"),
            ("HOME", "/home/u"),
            ("GIT_DIR", "/x"),
            ("EDITOR", "vi"),
        ],
    );
    let fs = fs_with(&[
        "/opt/git/bin/git",
        "/usr/bin/git",
        "/home/u/relative/bin/git",
    ]);
    let spawner = FakeProcessSpawner::new();
    version_of(&spawner, "/opt/git/bin/git", "git version 2.43.0\n", 0);
    let inst = locate(&locator(env, fs, &spawner), None, CallOptions::default()).unwrap();
    assert_eq!(inst.executable.to_string_lossy(), "/opt/git/bin/git");
    assert_eq!(
        inst.version,
        GitVersion {
            major: 2,
            minor: 43,
            patch: 0,
            raw: "2.43.0".to_owned()
        }
    );
    assert!(inst.capabilities.ahead_behind_format);
    assert!(!inst.capabilities.reftable);
    assert!(!inst.capabilities.fsmonitor_builtin);
    assert_eq!(
        inst.capabilities.executable.to_string_lossy(),
        "/opt/git/bin/git"
    );
    assert_eq!(inst.env.len(), 2);
    assert_eq!(inst.env["PATH"], "relative/bin::/opt/git/bin:/usr/bin");
    assert_eq!(inst.env["HOME"], "/home/u");
    assert_eq!(inst.platform, Platform::Linux);
    let probe = &spawner.calls()[0].spec;
    assert!(!probe.env.contains_key("GIT_DIR"));
    assert_eq!(probe.env["LC_ALL"], "C");
    assert_eq!(probe.stdin, gitaverse_ports::ProcessStdin::Ignore);
}

#[test]
fn keeps_gnupghome_and_git_ssh_command_git_trace_only_with_the_trace_opt_in() {
    let vars: &[(&str, &str)] = &[
        ("PATH", "/usr/bin"),
        ("GNUPGHOME", "/home/u/.gnupg-work"),
        ("GIT_SSH_COMMAND", "ssh -o BatchMode=yes"),
        ("GIT_TRACE", "/tmp/trace.log"),
        ("GIT_TRACE_REDACT", "0"),
    ];
    let fs = fs_with(&["/usr/bin/git"]);
    let plain_spawner = FakeProcessSpawner::new();
    version_of(&plain_spawner, "/usr/bin/git", "git version 2.43.0\n", 0);
    let plain = locate(
        &locator(
            FakeEnv::new(Platform::Linux, vars),
            Arc::clone(&fs),
            &plain_spawner,
        ),
        None,
        CallOptions::default(),
    )
    .unwrap();
    assert_eq!(plain.env.len(), 3);
    assert_eq!(plain.env["GNUPGHOME"], "/home/u/.gnupg-work");
    assert_eq!(plain.env["GIT_SSH_COMMAND"], "ssh -o BatchMode=yes");
    assert_eq!(plain.env_policy, EnvPolicy::default());
    assert!(!plain_spawner.calls()[0].spec.env.contains_key("GIT_TRACE"));

    let trace_spawner = FakeProcessSpawner::new();
    version_of(&trace_spawner, "/usr/bin/git", "git version 2.43.0\n", 0);
    let traced_locator = GitLocator::new(GitLocatorDeps {
        env: Arc::new(FakeEnv::new(Platform::Linux, vars)),
        fs,
        spawner: Arc::new(trace_spawner.clone()),
        env_policy: EnvPolicy {
            inherit_trace: true,
        },
    });
    let traced = locate(&traced_locator, None, CallOptions::default()).unwrap();
    assert_eq!(traced.env["GIT_TRACE"], "/tmp/trace.log");
    assert!(!traced.env.contains_key("GIT_TRACE_REDACT"));
    assert!(traced.env_policy.inherit_trace);
    let probe_env = &trace_spawner.calls()[0].spec.env;
    assert_eq!(probe_env["GIT_TRACE"], "/tmp/trace.log");
    assert_eq!(probe_env["GIT_TRACE_REDACT"], "1");
}

#[test]
fn skips_directories_missing_files_and_broken_candidates() {
    let env = FakeEnv::new(Platform::Linux, &[("PATH", "/a:/b:/c:/d")]);
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/a/git");
    fs.seed(&[("/b/git", b"x"), ("/c/git", b"x"), ("/d/git", b"x")]);
    let spawner = FakeProcessSpawner::new();
    version_of(&spawner, "/b/git", "", 126);
    version_of(&spawner, "/c/git", "not git at all\n", 0);
    version_of(&spawner, "/d/git", "git version 2.44.1\n", 0);
    let inst = locate(
        &locator(env, Arc::new(fs), &spawner),
        None,
        CallOptions::default(),
    );
    assert_eq!(inst.unwrap().executable.to_string_lossy(), "/d/git");
}

#[test]
fn prefers_a_newer_git_elsewhere_over_a_too_old_one_and_reports_a_too_old_one_alone() {
    let env = || FakeEnv::new(Platform::Linux, &[("PATH", "/old")]);
    let spawner = FakeProcessSpawner::new();
    version_of(&spawner, "/old/git", "git version 2.25.1\n", 0);
    version_of(&spawner, "/usr/local/bin/git", "git version 2.39.0\n", 0);
    let inst = locate(
        &locator(
            env(),
            fs_with(&["/old/git", "/usr/local/bin/git"]),
            &spawner,
        ),
        None,
        CallOptions::default(),
    );
    assert_eq!(
        inst.unwrap().executable.to_string_lossy(),
        "/usr/local/bin/git"
    );

    let spawner2 = FakeProcessSpawner::new();
    version_of(&spawner2, "/old/git", "git version 2.38.9\n", 0);
    let e = unwrap_err(locate(
        &locator(env(), fs_with(&["/old/git"]), &spawner2),
        None,
        CallOptions::default(),
    ));
    assert_eq!(e.code(), ErrorCode::GitVersionUnsupported);
    assert_eq!(e.details().path(), Some("/old/git"));
    assert_eq!(e.details().git_version(), Some("2.38.9"));
}

#[test]
fn uses_only_the_preferred_path_when_one_is_given() {
    let env = || FakeEnv::new(Platform::Linux, &[("PATH", "/usr/bin")]);
    let fs = fs_with(&["/usr/bin/git", "/custom/git"]);
    let spawner = FakeProcessSpawner::new();
    version_of(&spawner, "/custom/git", "git version 2.47.0\n", 0);
    let inst = locate(
        &locator(env(), Arc::clone(&fs), &spawner),
        Some("/custom/git"),
        CallOptions::default(),
    );
    assert_eq!(inst.unwrap().executable.to_string_lossy(), "/custom/git");
    let e = unwrap_err(locate(
        &locator(env(), fs, &spawner),
        Some("/missing/git"),
        CallOptions::default(),
    ));
    assert_eq!(e.code(), ErrorCode::GitNotFound);
    assert_eq!(searched(&e), ["/missing/git"]);
}

#[test]
fn reports_git_not_found_with_every_searched_candidate() {
    let env = FakeEnv::new(Platform::Linux, &[("PATH", "/a")]);
    let e = unwrap_err(locate(
        &locator(
            env.clone(),
            Arc::new(InMemoryFileSystem::new()),
            &FakeProcessSpawner::new(),
        ),
        None,
        CallOptions::default(),
    ));
    assert_eq!(e.code(), ErrorCode::GitNotFound);
    let mut expected = vec!["/a/git".to_owned()];
    expected.extend(well_known_git_paths(&env));
    assert_eq!(searched(&e), expected);
}

#[test]
fn finds_git_exe_on_windows_path_and_in_program_files_case_insensitively() {
    let env = FakeEnv::new(
        Platform::Win32,
        &[
            ("Path", "\"C:\\Tools\\Git\\cmd\";relative"),
            ("ProgramFiles", "C:\\Program Files"),
            ("SystemRoot", "C:\\Windows"),
        ],
    );
    let fs = InMemoryFileSystem::windows();
    fs.seed(&[("C:\\Program Files\\Git\\cmd\\git.exe", b"x")]);
    let spawner = FakeProcessSpawner::new();
    version_of(
        &spawner,
        "C:\\Program Files\\Git\\cmd\\git.exe",
        "git version 2.45.1.windows.1\n",
        0,
    );
    let inst = locate(
        &locator(env.clone(), Arc::new(fs), &spawner),
        None,
        CallOptions::default(),
    )
    .unwrap();
    assert_eq!(
        inst.executable.to_string_lossy(),
        "C:\\Program Files\\Git\\cmd\\git.exe"
    );
    assert_eq!(inst.version.raw, "2.45.1.windows.1");
    assert!(inst.capabilities.reftable);
    assert!(inst.capabilities.fsmonitor_builtin);
    assert_eq!(inst.env.len(), 2);
    assert_eq!(inst.env["Path"], "\"C:\\Tools\\Git\\cmd\";relative");
    assert_eq!(inst.env["SystemRoot"], "C:\\Windows");
    // PATH entry first (quoted), then well-known locations, without duplicates.
    let e = unwrap_err(locate(
        &locator(env, Arc::new(InMemoryFileSystem::windows()), &spawner),
        None,
        CallOptions::default(),
    ));
    assert_eq!(
        searched(&e),
        [
            "C:\\Tools\\Git\\cmd\\git.exe",
            "C:\\Program Files\\Git\\cmd\\git.exe",
            "C:\\Program Files\\Git\\bin\\git.exe",
        ]
    );
}

#[test]
fn finds_homebrew_git_on_macos_before_the_xcode_select_shim() {
    let env = || FakeEnv::new(Platform::Darwin, &[("PATH", "/usr/bin:/bin")]);
    let spawner = FakeProcessSpawner::new();
    version_of(&spawner, "/opt/homebrew/bin/git", "git version 2.47.1\n", 0);
    let inst = locate(
        &locator(
            env(),
            fs_with(&["/usr/bin/git", "/opt/homebrew/bin/git"]),
            &spawner,
        ),
        None,
        CallOptions::default(),
    )
    .unwrap();
    assert_eq!(inst.executable.to_string_lossy(), "/opt/homebrew/bin/git");
    assert!(inst.capabilities.fsmonitor_builtin);
    version_of(
        &spawner,
        "/usr/bin/git",
        "git version 2.39.3 (Apple Git-145)\n",
        0,
    );
    let apple = locate(
        &locator(env(), fs_with(&["/usr/bin/git"]), &spawner),
        None,
        CallOptions::default(),
    )
    .unwrap();
    assert_eq!(
        (
            apple.version.major,
            apple.version.minor,
            apple.version.patch
        ),
        (2, 39, 3)
    );
    assert_eq!(apple.version.raw, "2.39.3 (Apple Git-145)");
}

#[test]
fn honours_cancellation_and_the_probe_deadline() {
    let env = || FakeEnv::new(Platform::Linux, &[("PATH", "/a")]);
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let e = unwrap_err(locate(
        &locator(env(), fs_with(&["/a/git"]), &FakeProcessSpawner::new()),
        None,
        CallOptions::with_cancel(cancelled),
    ));
    assert_eq!(e.code(), ErrorCode::Cancelled);
    let spawner = FakeProcessSpawner::new();
    spawner.on(&["--version"]).signal("SIGKILL");
    let e = unwrap_err(locate(
        &locator(env(), fs_with(&["/a/git"]), &spawner),
        None,
        CallOptions {
            timeout: Some(Duration::from_millis(5)),
            ..CallOptions::default()
        },
    ));
    assert_eq!(e.code(), ErrorCode::Timeout);
    let fs3 = fs_with(&["/a/git"]);
    fs3.fail_next("stat", ErrorCode::Cancelled);
    let e = unwrap_err(locate(
        &locator(env(), fs3, &FakeProcessSpawner::new()),
        None,
        CallOptions::default(),
    ));
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

#[test]
fn treats_a_spawn_failure_as_a_missing_candidate() {
    let env = || FakeEnv::new(Platform::Linux, &[("PATH", "/a")]);
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(&["--version"])
        .spawn_error(crate::test_support::fake_error(ErrorCode::NotFound));
    let e = unwrap_err(locate(
        &locator(env(), fs_with(&["/a/git"]), &spawner),
        None,
        CallOptions::default(),
    ));
    assert_eq!(e.code(), ErrorCode::GitNotFound);
    let spawner2 = FakeProcessSpawner::new();
    spawner2
        .on(&["--version"])
        .spawn_error(crate::test_support::fake_error(ErrorCode::Io));
    let e = unwrap_err(locate(
        &locator(env(), fs_with(&["/a/git"]), &spawner2),
        None,
        CallOptions::default(),
    ));
    assert_eq!(e.code(), ErrorCode::GitNotFound);
}

/// A minimal commit-graph file with the given chunk ids.
fn commit_graph(ids: &[&str], magic: &str, version: u8) -> Vec<u8> {
    let mut out = vec![0u8; 8 + (ids.len() + 1) * 12];
    out[..4].copy_from_slice(&magic.as_bytes()[..4]);
    out[4] = version;
    out[5] = 1;
    out[6] = u8::try_from(ids.len()).unwrap();
    for (k, id) in ids.iter().enumerate() {
        out[8 + k * 12..8 + k * 12 + 4].copy_from_slice(&id.as_bytes()[..4]);
    }
    out
}

fn graph(ids: &[&str]) -> Vec<u8> {
    commit_graph(ids, "CGPH", 1)
}

fn repo() -> RepositoryInfo {
    RepositoryInfo {
        id: RepoId::parse("r").unwrap(),
        worktree: Some(RepoPath::parse("/w").unwrap()),
        git_dir: RepoPath::parse("/w/.git").unwrap(),
        common_dir: RepoPath::parse("/w/.git").unwrap(),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    }
}

struct Probe {
    spawner: FakeProcessSpawner,
    fs: Arc<InMemoryFileSystem>,
    loc: GitLocator,
}

fn probe_setup(format: &str) -> Probe {
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(&["rev-parse", "--show-object-format"])
        .stdout(format)
        .exit(0);
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed_dir("/w/.git/objects/info");
    let loc = locator(FakeEnv::default(), Arc::clone(&fs), &spawner);
    Probe { spawner, fs, loc }
}

fn probe(loc: &GitLocator, opts: CallOptions) -> Result<RepoCapabilities> {
    let loc = loc.clone();
    let inst = fake_installation(InstOpts::default());
    TestEx::new().run(async move { loc.probe_repo(&inst, &repo(), &opts).await })
}

// ---- GitLocator.probeRepo ----

#[test]
fn detects_sha256_commit_graph_with_bloom_filters_reftable_and_shallow() {
    let p = probe_setup("sha256\n");
    p.fs.seed(&[
        (
            "/w/.git/objects/info/commit-graph",
            &graph(&["OIDF", "OIDL", "CDAT", "BIDX", "BDAT"]),
        ),
        ("/w/.git/reftable/tables.list", b"x"),
        ("/w/.git/shallow", b"abc"),
    ]);
    assert_eq!(
        probe(&p.loc, CallOptions::default()).unwrap(),
        RepoCapabilities {
            object_format: ObjectFormat::Sha256,
            has_commit_graph: true,
            changed_paths_bloom: true,
            ref_format: RefFormat::Reftable,
            is_shallow: true,
        }
    );
    let call = &p.spawner.calls()[0].spec;
    assert_eq!(call.cwd.as_ref().unwrap().to_string_lossy(), "/w");
    assert_eq!(call.env["GIT_OPTIONAL_LOCKS"], "0");
}

#[test]
fn reports_a_plain_repository_without_a_commit_graph() {
    let p = probe_setup("sha1\n");
    assert_eq!(
        probe(&p.loc, CallOptions::default()).unwrap(),
        RepoCapabilities {
            object_format: ObjectFormat::Sha1,
            has_commit_graph: false,
            changed_paths_bloom: false,
            ref_format: RefFormat::Files,
            is_shallow: false,
        }
    );
}

#[test]
fn reads_the_tip_of_a_split_commit_graph_chain() {
    let p = probe_setup("sha1\n");
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let chain = format!("{a}\n{b}\n");
    let ga = format!("/w/.git/objects/info/commit-graphs/graph-{a}.graph");
    let gb = format!("/w/.git/objects/info/commit-graphs/graph-{b}.graph");
    p.fs.seed(&[
        (
            "/w/.git/objects/info/commit-graphs/commit-graph-chain",
            chain.as_bytes(),
        ),
        (&ga, &graph(&["OIDF", "CDAT"])),
        (&gb, &graph(&["OIDF", "CDAT", "BIDX", "BDAT"])),
    ]);
    let caps = probe(&p.loc, CallOptions::default()).unwrap();
    assert!(caps.has_commit_graph);
    assert!(caps.changed_paths_bloom);
}

#[test]
fn a_commit_graph_without_bloom_chunks_a_malformed_one_a_huge_one() {
    let one = probe_setup("sha1\n");
    one.fs.seed(&[(
        "/w/.git/objects/info/commit-graph",
        &graph(&["OIDF", "CDAT"]),
    )]);
    let caps = probe(&one.loc, CallOptions::default()).unwrap();
    assert!(caps.has_commit_graph && !caps.changed_paths_bloom);

    let two = probe_setup("sha1\n");
    two.fs.seed(&[(
        "/w/.git/objects/info/commit-graph",
        &commit_graph(&["BIDX"], "XXXX", 1),
    )]);
    assert!(
        !probe(&two.loc, CallOptions::default())
            .unwrap()
            .has_commit_graph
    );

    let three = probe_setup("sha1\n");
    let huge = vec![0u8; usize::try_from(MAX_COMMIT_GRAPH_PROBE_BYTES).unwrap() + 1];
    three
        .fs
        .seed(&[("/w/.git/objects/info/commit-graph", &huge)]);
    let caps = probe(&three.loc, CallOptions::default()).unwrap();
    assert!(caps.has_commit_graph && !caps.changed_paths_bloom);

    let four = probe_setup("sha1\n");
    four.fs.seed(&[(
        "/w/.git/objects/info/commit-graph",
        &graph(&["BIDX", "BDAT"]),
    )]);
    four.fs.fail_next("readFile", ErrorCode::Io);
    let caps = probe(&four.loc, CallOptions::default()).unwrap();
    assert!(caps.has_commit_graph && !caps.changed_paths_bloom);
}

#[test]
fn maps_probe_failures() {
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(&["rev-parse"])
        .stderr("fatal: not a git repository (or any of the parent directories): .git\n")
        .exit(128);
    spawner
        .on(&["rev-parse"])
        .stderr("fatal: something else\n")
        .exit(128);
    spawner
        .on(&["rev-parse"])
        .spawn_error(crate::test_support::fake_error(ErrorCode::NotFound));
    let loc = locator(
        FakeEnv::default(),
        Arc::new(InMemoryFileSystem::new()),
        &spawner,
    );
    let e = unwrap_err(probe(&loc, CallOptions::default()));
    assert_eq!(e.code(), ErrorCode::NotARepository);
    assert_eq!(e.details().path(), Some("/w/.git"));
    assert_eq!(
        unwrap_err(probe(&loc, CallOptions::default())).code(),
        ErrorCode::GitFailed
    );
    assert_eq!(
        unwrap_err(probe(&loc, CallOptions::default())).code(),
        ErrorCode::GitNotFound
    );
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        unwrap_err(probe(&loc, CallOptions::with_cancel(cancelled))).code(),
        ErrorCode::Cancelled
    );
}

// ---- version and capability helpers ----

fn v(s: &str) -> GitVersion {
    parse_git_version(&format!("git version {s}")).unwrap()
}

#[test]
fn parses_git_version_lines() {
    let p = parse_git_version("git version 2.43.0").unwrap();
    assert_eq!((p.major, p.minor, p.patch), (2, 43, 0));
    let rc = parse_git_version("git version 2.44.0.rc1\n").unwrap();
    assert_eq!(rc.patch, 0);
    assert_eq!(rc.raw, "2.44.0.rc1");
    let three = parse_git_version("git version 3.0\r\nmore").unwrap();
    assert_eq!((three.major, three.minor, three.patch), (3, 0, 0));
    assert_eq!(three.raw, "3.0");
    for bad in [
        "",
        "git version",
        "hub version 2.0.0",
        "git version x.y",
        "version 2.43.0",
    ] {
        assert_eq!(
            unwrap_err(parse_git_version(bad)).code(),
            ErrorCode::ParseError,
            "{bad}"
        );
    }
}

#[test]
fn compares_versions() {
    assert!(compare_git_versions(&v("2.39.0"), &v("2.39.1")).is_lt());
    assert!(compare_git_versions(&v("2.40.0"), &v("2.39.9")).is_gt());
    assert!(compare_git_versions(&v("3.0.0"), &v("2.99.99")).is_gt());
    assert!(git_at_least(&v("2.41.0"), 2, 41, 0));
    assert!(!git_at_least(&v("2.40.9"), 2, 41, 0));
}

#[test]
fn derives_capabilities_from_version_and_platform() {
    let c = capabilities_for(&v("2.40.0"), "/g", Platform::Linux);
    assert!(!c.ahead_behind_format && !c.reftable && !c.fsmonitor_builtin && c.sparse_cone);
    let c = capabilities_for(&v("2.45.0"), "/g", Platform::Win32);
    assert!(c.ahead_behind_format && c.reftable && c.fsmonitor_builtin);
}

#[test]
fn lists_well_known_install_paths_per_platform() {
    assert!(
        well_known_git_paths(&FakeEnv::new(Platform::Linux, &[]))
            .contains(&"/usr/bin/git".to_owned())
    );
    let mac = well_known_git_paths(&FakeEnv::new(Platform::Darwin, &[]));
    let at = |p: &str| mac.iter().position(|m| m == p).unwrap();
    assert!(at("/opt/homebrew/bin/git") < at("/usr/bin/git"));
    let win = well_known_git_paths(&FakeEnv::new(
        Platform::Win32,
        &[
            ("ProgramFiles", "D:\\PF"),
            ("LOCALAPPDATA", "C:\\Users\\me\\AppData\\Local"),
        ],
    ));
    assert!(win.contains(&"D:\\PF\\Git\\cmd\\git.exe".to_owned()));
    assert!(win.contains(&"C:\\Users\\me\\AppData\\Local\\Programs\\Git\\cmd\\git.exe".to_owned()));
    assert_eq!(win.last().unwrap(), "C:\\Program Files\\Git\\cmd\\git.exe");
}

#[test]
fn reads_commit_graph_chunk_tables() {
    assert_eq!(
        commit_graph_chunk_ids(&graph(&["OIDF", "BDAT"])).unwrap(),
        ["OIDF", "BDAT"]
    );
    assert_eq!(
        unwrap_err(commit_graph_chunk_ids(&[0u8; 3])).code(),
        ErrorCode::ParseError
    );
    assert_eq!(
        unwrap_err(commit_graph_chunk_ids(&commit_graph(&[], "CGPH", 2))).code(),
        ErrorCode::ParseError
    );
    assert_eq!(
        unwrap_err(commit_graph_chunk_ids(&graph(&["OIDF"])[..12])).code(),
        ErrorCode::ParseError
    );
}
