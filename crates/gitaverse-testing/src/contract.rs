//! Contract harness (ADR-0003 layer C; port of `contract/`): a port's executable specification,
//! written once and bound to every implementation (real git, `InMemoryReadModel`, the
//! composite engine).
//!
//! A scenario-based suite is a module of `pub async fn` cases taking a [`ContractMake`], plus a
//! binding macro (built on [`bind_contract!`](crate::bind_contract)) that expands to one
//! `#[test]` per case. Inside a case, `make.make(scenario).await` builds a subject; every
//! subject with a disposer is disposed when the case finishes, in reverse creation order, also
//! when the case panics (TS `onTestFinished`).
//!
//! ```text
//! pub async fn lists_branches(make: &ContractMake<ContractSubject<ReadEngine>>) {
//!     let s = make.make(ContractScenarioName::Basic).await;
//!     ...
//! }
//! ```
//!
//! The shared suites built on it live in [`contracts`](crate::contracts).

use std::cell::RefCell;
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, resume_unwind};
use std::pin::Pin;

use futures_lite::FutureExt;
use gitaverse_domain::RepositoryInfo;

/// The scenario catalogue of `gitaverse-git-fixtures` (TS `ScenarioName` of git-fixtures,
/// duplicated as in TypeScript; a test keeps the list equal to the TypeScript catalogue).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ContractScenarioName {
    /// `basic`.
    Basic,
    /// `tracked-branch`.
    TrackedBranch,
    /// `detached`.
    Detached,
    /// `bare`.
    Bare,
    /// `shallow`.
    Shallow,
    /// `worktrees`.
    Worktrees,
    /// `submodules`.
    Submodules,
    /// `sha256`.
    Sha256,
    /// `unicode-paths`.
    UnicodePaths,
    /// `crlf`.
    Crlf,
    /// `conflict`.
    Conflict,
    /// `octopus`.
    Octopus,
    /// `orphan`.
    Orphan,
    /// `large-tags`.
    LargeTags,
    /// `hooks-reject`.
    HooksReject,
    /// `index-locked`.
    IndexLocked,
    /// `dirty-tree`.
    DirtyTree,
    /// `binary`.
    Binary,
    /// `renames`.
    Renames,
    /// `empty`.
    Empty,
}

impl ContractScenarioName {
    /// Every scenario, in catalogue order (TS `contractScenarioNames`).
    pub const ALL: [Self; 20] = [
        Self::Basic,
        Self::TrackedBranch,
        Self::Detached,
        Self::Bare,
        Self::Shallow,
        Self::Worktrees,
        Self::Submodules,
        Self::Sha256,
        Self::UnicodePaths,
        Self::Crlf,
        Self::Conflict,
        Self::Octopus,
        Self::Orphan,
        Self::LargeTags,
        Self::HooksReject,
        Self::IndexLocked,
        Self::DirtyTree,
        Self::Binary,
        Self::Renames,
        Self::Empty,
    ];

    /// The catalogue name (`unicode-paths`, ...).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::TrackedBranch => "tracked-branch",
            Self::Detached => "detached",
            Self::Bare => "bare",
            Self::Shallow => "shallow",
            Self::Worktrees => "worktrees",
            Self::Submodules => "submodules",
            Self::Sha256 => "sha256",
            Self::UnicodePaths => "unicode-paths",
            Self::Crlf => "crlf",
            Self::Conflict => "conflict",
            Self::Octopus => "octopus",
            Self::Orphan => "orphan",
            Self::LargeTags => "large-tags",
            Self::HooksReject => "hooks-reject",
            Self::IndexLocked => "index-locked",
            Self::DirtyTree => "dirty-tree",
            Self::Binary => "binary",
            Self::Renames => "renames",
            Self::Empty => "empty",
        }
    }

    /// The scenario with catalogue name `name`.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == name)
    }
}

impl fmt::Display for ContractScenarioName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A future that need not be `Send` (contract cases run on the test thread).
pub type LocalBoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Disposes one subject when its case finishes.
pub type Disposer = Box<dyn FnOnce() -> LocalBoxFuture<'static, ()>>;

/// A subject whose disposer the harness takes over when it is made.
pub trait Disposable {
    /// Takes the subject's disposer, if it has one.
    fn take_disposer(&mut self) -> Option<Disposer>;
}

/// What a binding's factory returns for one scenario (TS `ContractSubject`).
///
/// `info` is the repository the port is pointed at; `repo` is the scenario's ground truth (a
/// fixture repository for real-git bindings, `ScenarioData` for fakes; `()` when a suite does
/// not need it); `dispose` runs when the case finishes.
pub struct ContractSubject<P, R = ()> {
    /// The implementation under test.
    pub port: P,
    /// The repository the port is pointed at.
    pub info: RepositoryInfo,
    /// The scenario's ground truth.
    pub repo: R,
    /// Cleanup run when the case finishes.
    pub dispose: Option<Disposer>,
}

impl<P, R> ContractSubject<P, R> {
    /// A subject without a disposer.
    pub fn new(port: P, info: RepositoryInfo, repo: R) -> Self {
        Self {
            port,
            info,
            repo,
            dispose: None,
        }
    }

    /// This subject with `dispose` run when the case finishes.
    #[must_use]
    pub fn with_dispose<Fut>(mut self, dispose: impl FnOnce() -> Fut + 'static) -> Self
    where
        Fut: Future<Output = ()> + 'static,
    {
        self.dispose = Some(Box::new(move || Box::pin(dispose())));
        self
    }
}

impl<P, R> Disposable for ContractSubject<P, R> {
    fn take_disposer(&mut self) -> Option<Disposer> {
        self.dispose.take()
    }
}

impl<P, R: fmt::Debug> fmt::Debug for ContractSubject<P, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContractSubject")
            .field("info", &self.info)
            .field("repo", &self.repo)
            .field("dispose", &self.dispose.is_some())
            .finish_non_exhaustive()
    }
}

type Factory<S> = Box<dyn Fn(ContractScenarioName) -> LocalBoxFuture<'static, S>>;

/// Builds subjects for one case (TS `ContractMake`) and disposes them when it finishes.
pub struct ContractMake<S> {
    factory: Factory<S>,
    disposers: RefCell<Vec<Disposer>>,
}

impl<S> fmt::Debug for ContractMake<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContractMake")
            .field("pending_disposers", &self.disposers.borrow().len())
            .finish_non_exhaustive()
    }
}

impl<S: Disposable + 'static> ContractMake<S> {
    /// A maker over a binding's factory (`|scenario| async move { ... }`).
    pub fn new<F, Fut>(factory: F) -> Self
    where
        F: Fn(ContractScenarioName) -> Fut + 'static,
        Fut: Future<Output = S> + 'static,
    {
        Self {
            factory: Box::new(move |scenario| Box::pin(factory(scenario))),
            disposers: RefCell::new(Vec::new()),
        }
    }

    /// The subject for `scenario`; its disposer runs when the case finishes.
    pub async fn make(&self, scenario: ContractScenarioName) -> S {
        let mut subject = (self.factory)(scenario).await;
        if let Some(dispose) = subject.take_disposer() {
            self.disposers.borrow_mut().push(dispose);
        }
        subject
    }

    /// Disposes every subject made so far, newest first.
    pub async fn dispose_all(&self) {
        loop {
            let next = self.disposers.borrow_mut().pop();
            match next {
                Some(dispose) => dispose().await,
                None => break,
            }
        }
    }
}

/// Runs one case: awaits `case`, then disposes every subject `make` built (also when the case
/// panics), then re-raises the case's panic.
pub async fn run_contract_case<S: Disposable + 'static>(
    make: &ContractMake<S>,
    case: impl Future<Output = ()>,
) {
    let outcome = AssertUnwindSafe(case).catch_unwind().await;
    make.dispose_all().await;
    if let Err(payload) = outcome {
        resume_unwind(payload);
    }
}

/// Binds a scenario-based suite: expands to a module `$label` with one `#[test]` per listed
/// case of `$suite`, each building a fresh [`ContractMake`] from `$make` (a factory closure
/// `|scenario| async move { ... }` returning the suite's subject type). Attributes written
/// before the label (for example `#[ignore = "real-git"]`) are put on every test. Suites wrap
/// it in their own binding macro that lists their cases.
#[macro_export]
macro_rules! bind_contract {
    ($(#[$attr:meta])* $label:ident, $suite:path, $make:expr; $($case:ident),+ $(,)?) => {
        mod $label {
            #[allow(unused_imports)]
            use super::*;
            use $suite as suite;

            $crate::__contract_case_tests!([$(#[$attr])*] $make; $($case),+);
        }
    };
}

/// Expands the tests of [`bind_contract!`], one case at a time; not part of the API.
#[doc(hidden)]
#[macro_export]
macro_rules! __contract_case_tests {
    ([$($attrs:tt)*] $make:expr; $case:ident $(, $rest:ident)*) => {
        #[test]
        $($attrs)*
        fn $case() {
            let make = $crate::contract::ContractMake::new($make);
            $crate::__private::block_on($crate::contract::run_contract_case(
                &make,
                suite::$case(&make),
            ));
        }
        $crate::__contract_case_tests!([$($attrs)*] $make; $($rest),*);
    };
    ([$($attrs:tt)*] $make:expr;) => {};
}

#[cfg(test)]
mod tests;
