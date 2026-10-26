//! Binds the `RemotePort` contract to the git CLI remote engine and real git (ADR-0003 layers
//! C + I; port of `remote.contract.int.test.ts`). Every test builds its own isolated
//! environment and engine; the subjects of one test share them.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

mod support;
#[macro_use]
mod contracts;

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::str::FromStr;

use contracts::remote::{RemoteFixture, Subject};
use gitaverse_git_fixtures::{FixtureEnv, IsolatedGitEnv, ScenarioName};
use gitaverse_testing::contract::{ContractScenarioName, ContractSubject};
use support::{info_of, int_stack};

type Factory = Box<dyn Fn(ContractScenarioName) -> Pin<Box<dyn Future<Output = Subject>>>>;

/// A binding factory over a fresh isolated environment and real-git engine (one per test).
fn maker() -> Factory {
    let env = Rc::new(IsolatedGitEnv::new());
    let stack = Rc::new(int_stack(&env));
    Box::new(move |scenario| {
        let env = Rc::clone(&env);
        let port = stack.remote.clone();
        Box::pin(async move {
            let name = ScenarioName::from_str(scenario.as_str()).expect("a fixture scenario");
            let repo = name.build(&*env).expect("the scenario builds");
            let info = info_of(
                &repo,
                &format!("{}-{}", scenario.as_str(), repo.path().display()),
            );
            ContractSubject::new(
                port,
                info,
                RemoteFixture {
                    repo,
                    env: FixtureEnv::from(&*env),
                },
            )
        })
    })
}

remote_contract!(
    #[ignore = "real-git"]
    git_cli,
    maker()
);
