//! `SpawnerExternalLauncher`: the [`ExternalLauncherPort`] over `ProcessSpawnerPort`, so hosts
//! need no extra adapter. Port of `settings/launcher.ts` (the port itself moved to
//! `gitaverse-ports` in the wave 2 consolidation).

use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_kernel::{BoxStream, CallOptions, Result};
use gitaverse_ports::{
    EnvPort, ExternalLauncherPort, LaunchRequest, LaunchedTool, ProcessSpawnerPort, ProcessSpec,
    ProcessStdin,
};

/// [`ExternalLauncherPort`] over a [`ProcessSpawnerPort`]: no shell, the host's environment
/// (`EnvPort::inherited`), no stdin, and a visible window on Windows (the tools are GUI or
/// console programs the user works in).
///
/// The returned `exit` future owns the child: the host keeps it (and polls it, which also
/// drains the tool's output) for as long as the tool runs. A cancellation of `opts.cancel`
/// terminates the program while `exit` is alive.
pub struct SpawnerExternalLauncher {
    spawner: Arc<dyn ProcessSpawnerPort>,
    env: Arc<dyn EnvPort>,
}

impl std::fmt::Debug for SpawnerExternalLauncher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpawnerExternalLauncher")
            .finish_non_exhaustive()
    }
}

impl SpawnerExternalLauncher {
    /// A launcher spawning through `spawner` with the environment of `env`.
    pub fn new(spawner: Arc<dyn ProcessSpawnerPort>, env: Arc<dyn EnvPort>) -> Self {
        Self { spawner, env }
    }
}

/// Reads a stream to its end, discarding the data.
async fn drain(mut stream: BoxStream<'static, Vec<u8>>) {
    while stream.next().await.is_some() {}
}

impl ExternalLauncherPort for SpawnerExternalLauncher {
    fn launch(&self, request: &LaunchRequest, opts: &CallOptions) -> Result<LaunchedTool> {
        let spec = ProcessSpec {
            executable: request.executable.clone(),
            args: request.args.clone(),
            cwd: request.cwd.clone(),
            env: self.env.inherited().clone(),
            stdin: ProcessStdin::Ignore,
            windows_hide: Some(false),
        };
        let child = self.spawner.spawn(&spec, opts)?;
        let pid = child.pid;
        let (stdout, stderr, exit, control) =
            (child.stdout, child.stderr, child.exit, child.control);
        // The pipes must be consumed or a chatty tool would stall on back-pressure. Libraries do
        // not spawn, so they are drained while `exit` is awaited; the exit status ends the
        // race even if a grandchild keeps a pipe open.
        let exit = async move {
            // The child's control handle lives as long as `exit`: spawners terminate the program
            // on a later cancellation of `opts.cancel` through it (the TS child object stayed
            // reachable from the abort listener).
            let _control = control;
            futures_lite::future::or(exit, async move {
                futures_lite::future::zip(drain(stdout), drain(stderr)).await;
                std::future::pending().await
            })
            .await
        };
        Ok(LaunchedTool {
            pid,
            exit: Box::pin(exit),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gitaverse_kernel::ErrorCode;
    use gitaverse_ports::ProcessExit;
    use gitaverse_testing::process::{ArgvMatcherSpec, FakeProcessSpawner};
    use gitaverse_testing::{FakeEnv, FakeEnvOptions};

    use super::*;
    use crate::test_support::{cancelled, o, run};

    fn exe(name: &str) -> ArgvMatcherSpec {
        ArgvMatcherSpec {
            executable: Some(name.into()),
            ..ArgvMatcherSpec::default()
        }
    }

    fn request(executable: &str, args: &[&str], cwd: Option<&str>) -> LaunchRequest {
        LaunchRequest {
            executable: PathBuf::from(executable),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            cwd: cwd.map(PathBuf::from),
        }
    }

    fn launcher(spawner: &FakeProcessSpawner, env: FakeEnv) -> SpawnerExternalLauncher {
        SpawnerExternalLauncher::new(Arc::new(spawner.clone()), Arc::new(env))
    }

    #[test]
    fn spawns_without_a_shell_with_the_host_environment_no_stdin_and_the_given_cwd() {
        let spawner = FakeProcessSpawner::new();
        spawner.on(exe("tool")).stdout("out").stderr("err").exit(3);
        let env = FakeEnv::with_options(FakeEnvOptions {
            vars: vec![
                ("PATH".into(), Some("/bin".into())),
                ("DISPLAY".into(), Some(":0".into())),
            ],
            ..FakeEnvOptions::default()
        });
        let inherited = env.inherited().clone();
        let l = launcher(&spawner, env);
        let tool = l
            .launch(&request("tool", &["a b", "--x"], Some("/repo")), &o())
            .unwrap();
        assert!(tool.pid.is_some());
        assert_eq!(
            run(tool.exit),
            ProcessExit {
                code: Some(3),
                signal: None
            }
        );
        let spec = spawner.calls()[0].spec.clone();
        assert_eq!(spec.executable, PathBuf::from("tool"));
        assert_eq!(spec.args, ["a b", "--x"]);
        assert_eq!(spec.cwd, Some(PathBuf::from("/repo")));
        assert_eq!(spec.stdin, ProcessStdin::Ignore);
        assert_eq!(spec.windows_hide, Some(false));
        assert_eq!(spec.env, inherited);
    }

    #[test]
    fn omits_cwd_when_none_is_given() {
        let spawner = FakeProcessSpawner::new();
        spawner.on(exe("tool")).exit(0);
        let _tool = launcher(&spawner, FakeEnv::new())
            .launch(&request("tool", &[], None), &o())
            .unwrap();
        assert_eq!(spawner.calls()[0].spec.cwd, None);
    }

    #[test]
    fn passes_spawn_errors_through() {
        let spawner = FakeProcessSpawner::new();
        spawner.on(exe("ghost")).spawn_error(ErrorCode::NotFound);
        let r = launcher(&spawner, FakeEnv::new()).launch(&request("ghost", &[], None), &o());
        assert_eq!(r.unwrap_err().code(), ErrorCode::NotFound);
    }

    #[test]
    fn honours_an_already_aborted_signal_and_kills_the_tool_on_abort() {
        let spawner = FakeProcessSpawner::new();
        spawner.on(exe("slow")).hang().persist();
        let l = launcher(&spawner, FakeEnv::new());
        let r0 = l.launch(&request("slow", &[], None), &cancelled());
        assert_eq!(r0.unwrap_err().code(), ErrorCode::Cancelled);
        let opts = o();
        let tool = l.launch(&request("slow", &[], None), &opts).unwrap();
        opts.cancel.cancel();
        assert_eq!(run(tool.exit).signal.as_deref(), Some("SIGKILL"));
    }

    #[test]
    fn drains_output_of_a_chatty_tool_so_it_never_stalls() {
        let spawner = FakeProcessSpawner::new();
        spawner
            .on(exe("chatty"))
            .stdout_chunks((0..200).map(|_| "x".repeat(1000)))
            .exit(0);
        let tool = launcher(&spawner, FakeEnv::new())
            .launch(&request("chatty", &[], None), &o())
            .unwrap();
        assert_eq!(run(tool.exit).code, Some(0));
    }
}
