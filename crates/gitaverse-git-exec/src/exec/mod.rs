//! Running git: the process scheduler, the executor and its decorators.

mod decorators;
mod executor;
mod scheduler;
mod text_queue;
mod wake;

#[cfg(test)]
mod tests;

pub use decorators::{LoggingGitExecutor, TimingGitExecutor};
pub use executor::{
    GitDone, GitExecutor, GitExecutorDeps, GitOutput, GitOutputMeta, GitRunner, GitStderr,
    GitStdin, GitStdout, GitStream, RunOptions,
};
pub use scheduler::{
    Acquire, ClassMax, PRIORITIES, PriorityCounts, ProcessScheduler, ProcessSchedulerOptions,
    SchedulerKey, SchedulerStats, default_max_concurrent,
};
pub(crate) use text_queue::concat_bytes;
pub(crate) use wake::lock;
