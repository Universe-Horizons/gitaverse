//! Shared setup of the real-git tests: a `smol` executor as the core's spawner, a real core in
//! an isolated git environment (TS `boot` of `service.int.test.ts`), fixture repositories and
//! polling.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary uses a part of the shared helpers"
)]

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_api::Spawner;
use gitaverse_git_fixtures::{IsolatedGitEnv, Repo, ScenarioName};
use gitaverse_host::test_support::{IsolatedParts, RealCore, boot_real_core};
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::BridgeResult;
use gitaverse_ui_repo::RepoService;

/// Runs `test` on a fresh `smol` executor whose spawner the core uses.
pub fn run<F, Fut>(test: F) -> Fut::Output
where
    F: FnOnce(Spawner) -> Fut,
    Fut: Future,
{
    gitaverse_testing::keep_tracing_interest();
    let ex = Arc::new(smol::Executor::new());
    let spawner: Spawner = {
        let ex = Arc::clone(&ex);
        Arc::new(move |fut| ex.spawn(fut).detach())
    };
    let fut = test(spawner);
    smol::block_on(ex.run(fut))
}

/// The fixture parts `boot_real_core` needs.
pub fn parts(iso: &IsolatedGitEnv) -> IsolatedParts<'_> {
    IsolatedParts {
        env: iso.env(),
        home: iso.home(),
        git: iso.git_program(),
    }
}

/// A real core and a service over its client (TS `boot`).
pub struct Booted {
    pub service: Arc<RepoService>,
    pub rc: RealCore,
}

impl Booted {
    pub async fn dispose(self) {
        self.rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&self.rc.app_data_dir);
    }
}

pub async fn boot(iso: &IsolatedGitEnv, spawn: &Spawner) -> Booted {
    let rc = boot_real_core(parts(iso), Arc::clone(spawn), |_| {}).await;
    Booted {
        service: Arc::new(RepoService::new(rc.core.client.clone())),
        rc,
    }
}

/// A scenario repository in the isolated environment.
pub fn scenario(iso: &IsolatedGitEnv, name: ScenarioName) -> Repo {
    name.build(iso).unwrap()
}

/// The repository path as the core reports it.
pub fn path_of(repo: &Repo) -> String {
    repo.path().to_string_lossy().into_owned()
}

/// Unwraps a bridge result or fails the test (TS `must`).
pub fn ok<T>(r: BridgeResult<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("expected ok, got {}: {}", e.code, e.message),
    }
}

pub fn o() -> CallOptions {
    CallOptions::default()
}

/// Sleeps on the real clock (TS `setTimeout` waits).
pub async fn sleep(ms: u64) {
    smol::Timer::after(Duration::from_millis(ms)).await;
}

/// Polls `check` every 100 ms until it holds or 60 s pass. A check that holds returns at once;
/// the long deadline is for a slow CI runner with the whole workspace's tests beside it, where
/// the TS default of 15 s ran out.
pub async fn eventually<F, Fut>(mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if check().await {
            return;
        }
        assert!(Instant::now() < deadline, "condition not met within 60 s");
        sleep(100).await;
    }
}

/// Writes a file of the repository's working copy.
pub fn write(repo: &Repo, rel: &str, content: &str) {
    std::fs::write(repo.path().join(rel), content).unwrap();
}
