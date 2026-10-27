//! Port of `bundled-git.int.test.ts`: the strategies against a real git, exposed as a bundle.
//!
//! On POSIX the bundle is a relocatable stand-in: `<root>/<platform>-<arch>/bin/git` is a
//! script that forwards to the isolated test git. On Windows `cmd\git.exe` is a launcher that
//! resolves `mingw64` relative to itself, so the whole Git for Windows install is exposed as
//! the bundle through a junction (`mklink /J`, no admin rights needed), as in TypeScript.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_adapter_git_bundled::{
    BundledGitOptions, BundledGitStrategy, LocateOptions, bundle_dir_name, default_locator_chain,
    host_arch,
};
use gitaverse_git_exec::{EnvPolicy, GitCommandBuilder, GitInstallation, GitLocatorDeps};
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_git_fixtures::host_platform;
use gitaverse_git_fixtures::real_os::{RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_kernel::{BoxStream, CallOptions, Result};
use gitaverse_ports::{ProcessSpec, ProcessStdin};
use tempfile::TempDir;

/// Absolute path of the test git (`git_program` may be a bare name resolved on `PATH`).
fn absolute_git(git: &Path, vars: &BTreeMap<String, String>) -> PathBuf {
    if git.is_absolute() {
        return git.to_path_buf();
    }
    let path = vars
        .get("PATH")
        .or_else(|| vars.get("Path"))
        .cloned()
        .unwrap_or_default();
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{}.exe", git.display()), git.display().to_string()]
    } else {
        vec![git.display().to_string()]
    };
    for dir in std::env::split_paths(&path) {
        if !dir.is_absolute() {
            continue;
        }
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    panic!("test git not found: {}", git.display());
}

/// The isolated environment plus a bundle root holding `<platform>-<arch>`.
struct Bundle {
    env: IsolatedGitEnv,
    root: TempDir,
    layout_dir: PathBuf,
}

impl Bundle {
    fn new() -> Self {
        let env = IsolatedGitEnv::new();
        let git = absolute_git(Path::new(env.git_program()), env.env());
        let root = tempfile::Builder::new()
            .prefix("ga-bundle-")
            .tempdir()
            .unwrap();
        let layout_dir = root
            .path()
            .join(bundle_dir_name(host_platform(), host_arch()));
        expose(&git, &layout_dir);
        Self {
            env,
            root,
            layout_dir,
        }
    }

    fn root(&self) -> String {
        self.root.path().to_string_lossy().into_owned()
    }

    fn deps(&self) -> GitLocatorDeps {
        deps_for(self.env.env())
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        // Remove the junction itself first so nothing can ever recurse into the real install.
        if cfg!(windows) {
            let _ = std::fs::remove_dir(&self.layout_dir);
        }
    }
}

#[cfg(unix)]
fn expose(git: &Path, layout_dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let bin = layout_dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let target = bin.join("git");
    std::fs::write(
        &target,
        format!("#!/bin/sh\nexec \"{}\" \"$@\"\n", git.display()),
    )
    .unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(windows)]
fn expose(git: &Path, layout_dir: &Path) {
    let install = windows_git_root(git);
    let status = std::process::Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(layout_dir)
        .arg(&install)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "mklink /J failed");
}

/// Git for Windows install root (the directory holding `cmd\git.exe`) above `git`.
#[cfg(windows)]
fn windows_git_root(git: &Path) -> PathBuf {
    let mut d = git.parent();
    for _ in 0..4 {
        let Some(dir) = d else { break };
        if dir.join("cmd").join("git.exe").is_file() {
            return dir.to_path_buf();
        }
        d = dir.parent();
    }
    panic!("not a Git for Windows layout: {}", git.display());
}

fn deps_for(vars: &BTreeMap<String, String>) -> GitLocatorDeps {
    GitLocatorDeps {
        env: Arc::new(RealEnv::new(vars.clone())),
        fs: Arc::new(RealFileSystem),
        spawner: Arc::new(RealProcessSpawner::new()),
        env_policy: EnvPolicy::default(),
    }
}

fn bundled(root: &str) -> BundledGitOptions {
    BundledGitOptions {
        bundle_root: Some(root.to_owned()),
        ..BundledGitOptions::default()
    }
}

fn located(r: Result<Option<GitInstallation>>, what: &str) -> GitInstallation {
    match r {
        Ok(Some(inst)) => inst,
        other => panic!("{what}: {other:?}"),
    }
}

async fn drain(mut s: BoxStream<'static, Vec<u8>>) -> usize {
    let mut n = 0;
    while let Some(chunk) = s.next().await {
        n += chunk.len();
    }
    n
}

#[test]
#[ignore = "real-git"]
fn locates_the_bundle_and_runs_git_through_the_core_command_path() {
    let b = Bundle::new();
    let deps = b.deps();
    let strategy = BundledGitStrategy::new(deps.clone(), bundled(&b.root()));
    let inst = located(
        smol::block_on(strategy.locate(LocateOptions::default(), &CallOptions::default())),
        "bundle not located",
    );
    assert!(inst.executable.starts_with(&b.layout_dir));
    assert!(inst.version.major >= 2);

    // Same path production uses: the builder (filtered env, pinned variables) and a spawner.
    let work = tempfile::Builder::new()
        .prefix("ga-bundle-init-")
        .tempdir()
        .unwrap();
    let cmd = GitCommandBuilder::new(None, &inst)
        .sub("init")
        .cwd(work.path())
        .build();
    assert!(cmd.rejected.is_none());
    assert_eq!(cmd.executable, inst.executable);
    let child = deps
        .spawner
        .spawn(
            &ProcessSpec {
                executable: cmd.executable.clone(),
                args: cmd.args.clone(),
                cwd: Some(work.path().to_path_buf()),
                env: cmd.env.clone(),
                stdin: ProcessStdin::Ignore,
                windows_hide: Some(true),
            },
            &CallOptions::default(),
        )
        .unwrap();
    let exit = smol::block_on(async move {
        let _ = futures_lite::future::zip(drain(child.stdout), drain(child.stderr)).await;
        child.exit.await
    });
    assert_eq!(exit.code, Some(0));
    let head = std::fs::read_to_string(work.path().join(".git").join("HEAD")).unwrap();
    assert!(head.starts_with("ref: refs/heads/"), "{head}");
}

#[test]
#[ignore = "real-git"]
fn is_null_for_a_root_without_a_bundle_and_falls_back_to_the_system_git() {
    let env = IsolatedGitEnv::new();
    let empty = tempfile::Builder::new()
        .prefix("ga-empty-")
        .tempdir()
        .unwrap();
    let root = empty.path().to_string_lossy().into_owned();
    let deps = deps_for(env.env());
    let opts = CallOptions::default();
    let strategy = BundledGitStrategy::new(deps.clone(), bundled(&root));
    let r = smol::block_on(strategy.locate(LocateOptions::default(), &opts));
    assert!(matches!(r, Ok(None)), "{r:?}");
    let chain = default_locator_chain(deps, bundled(&root));
    let inst = located(
        smol::block_on(chain.locate(LocateOptions::default(), &opts)),
        "no system git",
    );
    assert!(!inst.executable.starts_with(empty.path()));
}

#[test]
#[ignore = "real-git"]
fn honours_the_system_git_toggle() {
    let b = Bundle::new();
    let chain = default_locator_chain(b.deps(), bundled(&b.root()));
    let inst = located(
        smol::block_on(chain.locate(LocateOptions::use_system_git(true), &CallOptions::default())),
        "no system git",
    );
    assert!(!inst.executable.starts_with(&b.layout_dir));
}

/// TS `it.skipIf(win)`: a shell script cannot stand in for `git.exe`.
#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn rejects_a_bundle_that_is_not_executable_git() {
    use std::os::unix::fs::PermissionsExt;
    let env = IsolatedGitEnv::new();
    let bad = tempfile::Builder::new()
        .prefix("ga-bad-")
        .tempdir()
        .unwrap();
    let dir = bad
        .path()
        .join(bundle_dir_name(host_platform(), host_arch()))
        .join("bin");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("git"), "#!/bin/sh\nexit 3\n").unwrap();
    std::fs::set_permissions(dir.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let strategy =
        BundledGitStrategy::new(deps_for(env.env()), bundled(&bad.path().to_string_lossy()));
    let r = smol::block_on(strategy.locate(LocateOptions::default(), &CallOptions::default()));
    assert!(matches!(r, Ok(None)), "{r:?}");
}
