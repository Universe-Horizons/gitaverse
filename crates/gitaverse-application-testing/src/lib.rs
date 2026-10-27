//! Gitaverse application test kit: test sessions, the scenario DSL, journal fixtures and real-git
//! stacks for the tests of the application crates. Never a normal dependency of production code.
//!
//! Port of `packages/application-testing` (TS module M-16). The root items follow the TS barrel
//! (`index.ts`):
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `createTestSession`, `TestSession`, `TestSessionOptions` | [`create_test_session`], [`TestSession`], [`TestSessionOptions`] (plus [`SessionRepo`], [`ReadModelSource`], [`Recorded`]) |
//! | `scenario`, `ScenarioBuilder`, `ScenarioHelpers`, `ScenarioSessionOptions`, `RepoSource` | [`scenario`], [`ScenarioBuilder`], helpers on [`TestSession`], [`ScenarioSessionOptions`], [`RepoSource`] / [`ScenarioRepo`] |
//! | `readModelOfRepo`, `maxCommitsWithBlobs` | [`read_model_of_repo`], [`MAX_COMMITS_WITH_BLOBS`] (and [`scenario_data_of_repo`]) |
//! | `noCommandRunner`, `CommandRunner`, `CommandSpec`, `CommandResult` | [`no_command_runner`], [`CommandRunner`], [`CommandSpec`], [`CommandResult`] (and, feature `commands`, `PipelineRunner`) |
//! | `RecordedEvents`, `RecordedEvent`, `RecordedCall` | [`RecordedEvents`], [`RecordedEvent`], [`RecordedCall`] (and [`Recorder`], [`record_engine`], [`SessionEvent`], [`Sequence`], [`subscribe_all`]) |
//! | `journalFixtures`, `journalSchemaVersion`, `parseJournalLines`, `JournalLine` | [`journal_fixtures`], [`JOURNAL_SCHEMA_VERSION`], [`parse_journal_lines`], [`JournalLine`] |
//! | `observableStateOfScenario` | [`observable_state_of_scenario`] |
//! | `nodeFileSystem` | [`node_file_system`] (`gitaverse-adapter-os`'s `OsFileSystem`) |
//! | `realGitEngineFactory`, `GitEnvSource`, `RealGitEngineFactory`, `RealGitEngineOptions` | same names, snake case |
//! | `realRemoteEngine`, `RealRemoteEngine`, `RealRemoteEngineOptions` | same names, snake case |
//! | `realRewriteEngine`, `realBlame`, `RealRewriteEngineOptions` | same names, snake case |
//! | `realClock`, `visibleState`, `RepoBuilder` | [`real_clock`], [`visible_state`], [`RepoBuilder`] |
//! | `openLocalStack`, `LocalStack` | feature `local`: `open_local_stack`, `LocalStack` (from the `local` module) |
//!
//! The shared fixtures of the application modules live in one module per source module, each
//! behind the feature of that name and written by that module's porter (rust-coding-standards.md
//! §13): `commands` (`commands/__fixtures__`), `queries`, `local` and `remote`.
//!
//! This crate depends on the application module crates, which list it as a dev-dependency: that
//! cycle is allowed, but the module crate a test links through this crate is a different
//! compilation from the crate's own unit-test build. So a module's tests that use this crate are
//! integration tests (`tests/*.rs`), never `#[cfg(test)]` modules in `src/`.
//!
//! Test helpers fail loudly on broken setups the way the TS helpers throw: a fallible setup
//! returns `Err`, and the few helpers TS lets reject mid-test (`TestSession::state`,
//! `TestSession::dispose`) panic with the cause. Deviations from TypeScript are listed in
//! `PARITY.md`.

mod command_runner;
mod git_engine;
mod journal_fixtures;
mod local_stack;
mod model_state;
mod node_fs;
mod recorder;
mod remote_engine;
mod repo_model;
mod rewrite_engine;
mod scenario;
mod test_session;

#[cfg(feature = "commands")]
pub mod commands;
#[cfg(feature = "local")]
pub mod local;
#[cfg(feature = "queries")]
pub mod queries;
#[cfg(feature = "remote")]
pub mod remote;

#[cfg(feature = "commands")]
pub use command_runner::PipelineRunner;
pub use command_runner::{
    CommandResult, CommandRunner, CommandSpec, NoCommandRunner, no_command_runner,
};
pub use git_engine::{
    GitEnvSource, RealGitEngineFactory, RealGitEngineOptions, real_git_engine_factory,
};
pub use journal_fixtures::{
    JOURNAL_SCHEMA_VERSION, JournalDescription, JournalLine, journal_fixtures, parse_journal_lines,
};
#[cfg(feature = "local")]
pub use local::{LocalStack, open_local_stack};
pub use local_stack::{RepoBuilder, real_clock, visible_state};
pub use model_state::observable_state_of_scenario;
pub use node_fs::node_file_system;
pub use recorder::{
    Hook, RecordedCall, RecordedEvent, RecordedEvents, Recorder, Sequence, SessionEvent,
    make_sequence, record_engine, subscribe_all,
};
pub use remote_engine::{RealRemoteEngine, RealRemoteEngineOptions, real_remote_engine};
pub use repo_model::{MAX_COMMITS_WITH_BLOBS, read_model_of_repo, scenario_data_of_repo};
pub use rewrite_engine::{RealRewriteEngineOptions, real_blame, real_rewrite_engine};
pub use scenario::{RepoSource, ScenarioBuilder, ScenarioRepo, ScenarioSessionOptions, scenario};
pub use test_session::{
    CommandRunnerFactory, DisposeHook, ReadModelSource, Recorded, SessionRepo, TestSession,
    TestSessionOptions, create_test_session,
};
