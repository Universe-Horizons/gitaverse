//! Real-process checks of `real_os` (no TypeScript counterpart: the TypeScript fixtures were
//! exercised only through the engine suites) and of `blob_oid` against `git hash-object`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
#[cfg(unix)]
use std::time::{Duration, Instant};

use futures_lite::StreamExt as _;
use gitaverse_domain::ObjectFormat;
#[cfg(unix)]
use gitaverse_git_fixtures::real_os::RealClock;
use gitaverse_git_fixtures::real_os::{RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_git_fixtures::{IsolatedGitEnv, blob_oid, deterministic_bytes};
use gitaverse_kernel::{CallOptions, ErrorCode};
#[cfg(unix)]
use gitaverse_ports::KillMode;
use gitaverse_ports::{EnvPort, FileSystemPort, ProcessSpawnerPort, ProcessSpec, ProcessStdin};

fn collect(stream: gitaverse_kernel::BoxStream<'static, Vec<u8>>) -> Vec<u8> {
    smol::block_on(stream.fold(Vec::new(), |mut acc, chunk| {
        acc.extend(chunk);
        acc
    }))
}

fn git_spec(env: &IsolatedGitEnv, args: &[&str], stdin: ProcessStdin) -> ProcessSpec {
    ProcessSpec {
        executable: PathBuf::from("git"),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        cwd: Some(env.home().to_path_buf()),
        env: env.env().clone(),
        stdin,
        windows_hide: Some(true),
    }
}

#[test]
#[ignore = "real-git"]
fn the_spawner_runs_git_with_exactly_the_given_environment_and_stdin() {
    let env = IsolatedGitEnv::new();
    let spawner = RealProcessSpawner::new();
    let child = spawner
        .spawn(
            &git_spec(
                &env,
                &["hash-object", "--stdin"],
                ProcessStdin::Bytes(b"hello\n".to_vec()),
            ),
            &CallOptions::default(),
        )
        .unwrap();
    assert!(child.pid.is_some());
    let stdout = collect(child.stdout);
    let exit = smol::block_on(child.exit);
    assert_eq!(exit.code, Some(0));
    assert_eq!(stdout, b"ce013625030ba8dba906f756967f9e9ca394464a\n");
    let config = spawner
        .spawn(
            &git_spec(
                &env,
                &["config", "--get", "user.name"],
                ProcessStdin::Ignore,
            ),
            &CallOptions::default(),
        )
        .unwrap();
    assert_eq!(collect(config.stdout), b"Fixture User\n");
    assert_eq!(spawner.spawned_count(), 2);
    assert_eq!(spawner.spawned_args()[0], ["hash-object", "--stdin"]);
}

#[test]
#[ignore = "real-git"]
fn the_spawner_pipes_stdin_through_the_control_and_reports_missing_executables() {
    let env = IsolatedGitEnv::new();
    let spawner = RealProcessSpawner::default();
    let child = spawner
        .spawn(
            &git_spec(&env, &["hash-object", "--stdin"], ProcessStdin::Pipe),
            &CallOptions::default(),
        )
        .unwrap();
    smol::block_on(child.control.write_stdin(b"hello\n"));
    child.control.close_stdin();
    smol::block_on(child.control.write_stdin(b""));
    assert_eq!(
        collect(child.stdout),
        b"ce013625030ba8dba906f756967f9e9ca394464a\n"
    );
    assert_eq!(smol::block_on(child.exit).code, Some(0));
    let mut spec = git_spec(&env, &["--version"], ProcessStdin::Ignore);
    spec.executable = PathBuf::from("definitely-not-a-tool-xyz");
    let e = spawner.spawn(&spec, &CallOptions::default()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn tree_kill_cancellation_and_timeout_stop_a_hanging_process() {
    let env = IsolatedGitEnv::new();
    let clock = RealClock::new();
    let spawner = RealProcessSpawner::with_clock(&clock);
    let mut sleep = git_spec(&env, &["60"], ProcessStdin::Ignore);
    sleep.executable = PathBuf::from("sleep");

    // kill(Tree)
    let child = spawner.spawn(&sleep, &CallOptions::default()).unwrap();
    let pid = child.pid.unwrap();
    assert!(gitaverse_git_fixtures::real_os::is_alive(pid));
    child.control.kill(KillMode::Tree);
    let exit = smol::block_on(child.exit);
    assert_eq!(exit.signal.as_deref(), Some("SIGTERM"));

    // cancellation
    let opts = CallOptions::default();
    let child = spawner.spawn(&sleep, &opts).unwrap();
    opts.cancel.cancel();
    assert!(smol::block_on(child.exit).signal.is_some());

    // timeout on the spawner's clock
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(50)),
        ..CallOptions::default()
    };
    let start = Instant::now();
    let child = spawner.spawn(&sleep, &opts).unwrap();
    assert!(smol::block_on(child.exit).signal.is_some());
    assert!(start.elapsed() < Duration::from_secs(30));

    // graceful
    let child = spawner.spawn(&sleep, &CallOptions::default()).unwrap();
    child.control.kill(KillMode::Graceful);
    assert_eq!(
        smol::block_on(child.exit).signal.as_deref(),
        Some("SIGTERM")
    );
}

#[test]
#[ignore = "real-git"]
fn env_and_file_system_see_the_isolated_environment() {
    let env = IsolatedGitEnv::new();
    let real_env = RealEnv::new(env.env().clone());
    assert_eq!(real_env.home_dir(), env.home());
    assert_eq!(real_env.get("GIT_CONFIG_NOSYSTEM").as_deref(), Some("1"));
    let fs = RealFileSystem;
    let config =
        smol::block_on(fs.read_text(&env.home().join(".gitconfig"), &CallOptions::default()))
            .unwrap();
    assert!(config.contains("Fixture User"));
}

#[test]
#[ignore = "real-git"]
fn blob_oid_matches_git_hash_object() {
    let env = IsolatedGitEnv::new();
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let repo = env.root().join(format!("hash-{}", format.as_str()));
        std::fs::create_dir_all(&repo).unwrap();
        let fmt = format!("--object-format={}", format.as_str());
        env.run_ok(&repo, &["init", "-q", &fmt]);
        for size in [0usize, 1, 55, 56, 63, 64, 65, 1000, 70_000] {
            let bytes = deterministic_bytes(size, u32::try_from(size).unwrap() + 1);
            let file = repo.join("blob.bin");
            std::fs::write(&file, &bytes).unwrap();
            let oid = env
                .run_ok(&repo, &["hash-object", "blob.bin"])
                .stdout_text();
            assert_eq!(blob_oid(&bytes, format), oid, "{format:?} size {size}");
        }
    }
}
