//! Shared support of the real-git tests: the real-git stack (port of
//! `read/__fixtures__/int-stack.ts`), the contract binding (port of `contract-binding.ts`) and
//! the helpers of the read contract suites (port of `contracts/__fixtures__/support.ts`).
//!
//! The binding builds every scenario in its own isolated environment, per test (TypeScript
//! builds each scenario once per test file and shares it): Rust tests run on parallel threads,
//! and a per-test repository needs no cross-test cleanup.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "shared by several test binaries, each using a part; helpers panic like assertions"
)]

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_domain::{ObjectFormat, Oid, RepositoryInfo};
use gitaverse_git_fixtures::real_os::{RealClock, RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_git_fixtures::{IsolatedGitEnv, Repo, ScenarioName};
use gitaverse_git_read::GitCliReadEngine;
use gitaverse_git_read::test_support::{IntEngineOptions, IntStack, StackPorts};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Result, ResultStream, StreamSummary,
};
use gitaverse_ports::ReadEngine;
use gitaverse_testing::contract::{ContractScenarioName, ContractSubject};

/// The real OS ports and a located installation for `env` (TS `intStack`).
pub fn int_stack(env: &IsolatedGitEnv) -> (IntStack, RealProcessSpawner) {
    let clock = RealClock::new();
    let spawner = RealProcessSpawner::with_clock(&clock);
    let ports = StackPorts {
        env: Arc::new(RealEnv::new(env.env().clone())),
        fs: Arc::new(RealFileSystem),
        spawner: Arc::new(spawner.clone()),
        clock: Arc::new(clock),
    };
    let git = PathBuf::from(env.git_program());
    let preferred = git
        .is_absolute()
        .then(|| git.to_string_lossy().into_owned());
    let stack = smol::block_on(IntStack::locate(ports, preferred.as_deref(), env.env()));
    (stack, spawner)
}

/// A scenario repository with its environment; dropping it removes both (the repository
/// first: fields drop in declaration order).
pub struct Fixture {
    pub repo: Repo,
    pub env: IsolatedGitEnv,
}

impl Fixture {
    /// Builds `scenario` in a fresh isolated environment.
    pub fn build(scenario: ScenarioName) -> Self {
        let env = IsolatedGitEnv::new();
        let repo = scenario
            .build(&env)
            .unwrap_or_else(|e| panic!("scenario {scenario} failed to build: {e:?}"));
        Self { repo, env }
    }

    /// The object id of a scenario commit label.
    pub fn oid(&self, label: &str) -> Oid {
        Oid::parse(self.repo.oid(label)).unwrap()
    }
}

/// What a read contract case gets for a scenario (TS `ReadSubject<P>`): the port, the
/// repository as discovery reports it, and the fixture (`subject.repo.oid(label)`).
pub type ReadSubject<P> = ContractSubject<Arc<P>, Rc<Fixture>>;

/// A boxed, not necessarily `Send` future.
pub type LocalFuture<T> = Pin<Box<dyn Future<Output = T>>>;

/// The factory of a real-git binding: builds the scenario, creates an engine over the real
/// stack, discovers the repository, and hands out the port `select` picks. The engine is
/// disposed (and the fixture removed) when the case finishes.
pub fn factory<P: ?Sized + 'static>(
    select: fn(&ReadEngine) -> Arc<P>,
) -> impl Fn(ContractScenarioName) -> LocalFuture<ReadSubject<P>> + 'static {
    move |scenario| {
        Box::pin(async move {
            let name = ScenarioName::from_str(scenario.as_str()).unwrap();
            let fixture = Rc::new(Fixture::build(name));
            let (stack, _) = int_stack(&fixture.env);
            let engine = stack.engine(IntEngineOptions::default());
            let info = engine
                .discovery
                .discover(fixture.repo.path(), &CallOptions::default())
                .await
                .unwrap_or_else(|e| panic!("discovery of {scenario} failed: {e:?}"));
            let port = select(&engine);
            let keep = Rc::clone(&fixture);
            ContractSubject::new(port, info, fixture).with_dispose(move || async move {
                engine.dispose().await;
                drop(keep);
            })
        })
    }
}

/// Binds a read contract suite to the CLI read engine over real git (TS `bindToGitCli`):
/// one `#[test]` per case, and one per scenario of every sweep case (the TS
/// `it.each(allScenarios)` tables), all marked `real-git`.
#[macro_export]
macro_rules! bind_read_contract {
    (
        $suite:path, $select:expr;
        cases: $($case:ident),* ;
        sweeps: $($sweep:ident),* $(;)?
    ) => {
        mod git_cli {
            #[allow(unused_imports)]
            use super::*;
            use $suite as suite;

            $(
                #[test]
                #[ignore = "real-git"]
                fn $case() {
                    let make = gitaverse_testing::contract::ContractMake::new(
                        $crate::support::factory($select),
                    );
                    smol::block_on(gitaverse_testing::contract::run_contract_case(
                        &make,
                        suite::$case(&make),
                    ));
                }
            )*

            $(
                $crate::sweep_tests!($select, $sweep);
            )*
        }
    };
}

/// One test per scenario of a sweep case (`suite::<sweep>(make, scenario)`).
#[macro_export]
macro_rules! sweep_tests {
    ($select:expr, $sweep:ident) => {
        mod $sweep {
            #[allow(unused_imports)]
            use super::*;
            use gitaverse_testing::contract::ContractScenarioName as S;

            fn sweep(scenario: S) {
                let make = gitaverse_testing::contract::ContractMake::new(
                    $crate::support::factory($select),
                );
                smol::block_on(gitaverse_testing::contract::run_contract_case(
                    &make,
                    suite::$sweep(&make, scenario),
                ));
            }

            #[test]
            #[ignore = "real-git"]
            fn basic() {
                sweep(S::Basic);
            }
            #[test]
            #[ignore = "real-git"]
            fn tracked_branch() {
                sweep(S::TrackedBranch);
            }
            #[test]
            #[ignore = "real-git"]
            fn detached() {
                sweep(S::Detached);
            }
            #[test]
            #[ignore = "real-git"]
            fn bare() {
                sweep(S::Bare);
            }
            #[test]
            #[ignore = "real-git"]
            fn shallow() {
                sweep(S::Shallow);
            }
            #[test]
            #[ignore = "real-git"]
            fn worktrees() {
                sweep(S::Worktrees);
            }
            #[test]
            #[ignore = "real-git"]
            fn submodules() {
                sweep(S::Submodules);
            }
            #[test]
            #[ignore = "real-git"]
            fn sha256() {
                sweep(S::Sha256);
            }
            #[test]
            #[ignore = "real-git"]
            fn unicode_paths() {
                sweep(S::UnicodePaths);
            }
            #[test]
            #[ignore = "real-git"]
            fn crlf() {
                sweep(S::Crlf);
            }
            #[test]
            #[ignore = "real-git"]
            fn conflict() {
                sweep(S::Conflict);
            }
            #[test]
            #[ignore = "real-git"]
            fn octopus() {
                sweep(S::Octopus);
            }
            #[test]
            #[ignore = "real-git"]
            fn orphan() {
                sweep(S::Orphan);
            }
            #[test]
            #[ignore = "real-git"]
            fn large_tags() {
                sweep(S::LargeTags);
            }
            #[test]
            #[ignore = "real-git"]
            fn hooks_reject() {
                sweep(S::HooksReject);
            }
            #[test]
            #[ignore = "real-git"]
            fn index_locked() {
                sweep(S::IndexLocked);
            }
            #[test]
            #[ignore = "real-git"]
            fn dirty_tree() {
                sweep(S::DirtyTree);
            }
            #[test]
            #[ignore = "real-git"]
            fn binary() {
                sweep(S::Binary);
            }
            #[test]
            #[ignore = "real-git"]
            fn renames() {
                sweep(S::Renames);
            }
            #[test]
            #[ignore = "real-git"]
            fn empty() {
                sweep(S::Empty);
            }
        }
    };
}

// --- helpers of the suites (TS contracts/__fixtures__/support.ts) -----------------------------

/// Scenarios whose HEAD is unborn (no commit).
pub fn is_unborn(scenario: ContractScenarioName) -> bool {
    scenario == ContractScenarioName::Empty
}

/// The value of an `Ok`; fails the test with the error of an `Err`.
pub fn ok<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| {
        panic!(
            "expected Ok, got Err({}): {}",
            e.code(),
            e.message().fallback
        )
    })
}

/// The error code of an `Err`; fails the test for an `Ok`.
pub fn err_code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    match r {
        Ok(v) => panic!("expected Err, got Ok: {v:?}"),
        Err(e) => e.code(),
    }
}

/// The error of an `Err`.
pub fn err<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    match r {
        Ok(v) => panic!("expected Err, got Ok: {v:?}"),
        Err(e) => e,
    }
}

/// Every item of a stream plus its completion.
pub async fn collect<T>(mut s: ResultStream<T>) -> (Vec<T>, Result<StreamSummary>) {
    let mut items = Vec::new();
    while let Some(x) = s.next().await {
        items.push(x);
    }
    let done = s.completion().await;
    (items, done)
}

/// Every item of a stream that must complete successfully (and not partially).
pub async fn drain_ok<T>(s: ResultStream<T>) -> Vec<T> {
    let (items, done) = collect(s).await;
    assert!(!ok(done).partial);
    items
}

/// UTF-8 text of bytes.
pub fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Call options whose token is already cancelled (TS `abortedSignal()`).
pub fn aborted() -> CallOptions {
    let token = CancellationToken::new();
    token.cancel();
    CallOptions::with_cancel(token)
}

/// Default call options.
pub fn o() -> CallOptions {
    CallOptions::default()
}

/// Object id length (hex characters) of a repository.
pub fn hex_length(info: &RepositoryInfo) -> usize {
    match info.object_format {
        ObjectFormat::Sha1 => 40,
        ObjectFormat::Sha256 => 64,
    }
}

/// A JSON value of a serialisable record (to compare with the TS expectations).
pub fn json<T: serde::Serialize>(x: &T) -> serde_json::Value {
    serde_json::to_value(x).unwrap()
}

/// The read engine of a fixture over a fresh real stack (for non-contract tests).
pub fn engine_for(
    env: &IsolatedGitEnv,
    opts: IntEngineOptions,
) -> (GitCliReadEngine, IntStack, RealProcessSpawner) {
    let (stack, spawner) = int_stack(env);
    let engine = stack.engine(opts);
    (engine, stack, spawner)
}
