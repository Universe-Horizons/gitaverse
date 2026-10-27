//! `CompositeCommand` (Composite pattern): runs steps in order and reports each step's outcome.
//! Steps are independent commands (each journaled on its own), so a failure part-way keeps
//! what the earlier steps did, e.g. commit-and-push (F-052): when the push fails, the commit
//! stays (journaled, undoable) and the result says which step failed. Port of
//! `remote/composite.ts`.

use std::fmt;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, Result};
use serde::Serialize;
use serde_json::Value;

type StepFn<'a> = Box<dyn Fn(&CallOptions) -> BoxFuture<'a, Result<Value>> + Send + Sync + 'a>;

/// One step of a composite command.
pub struct CompositeStep<'a> {
    /// Stable name (`commit`, `push`) used in the outcome.
    pub name: String,
    run: StepFn<'a>,
}

impl<'a> CompositeStep<'a> {
    /// A step named `name` that runs `run` (its value as JSON).
    pub fn new(
        name: impl Into<String>,
        run: impl Fn(&CallOptions) -> BoxFuture<'a, Result<Value>> + Send + Sync + 'a,
    ) -> Self {
        Self {
            name: name.into(),
            run: Box::new(run),
        }
    }
}

impl fmt::Debug for CompositeStep<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompositeStep")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// What happened to one step.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum CompositeStepOutcome {
    /// The step succeeded.
    Ok {
        /// The step's name.
        name: String,
        /// Its value.
        value: Value,
    },
    /// The step failed.
    Failed {
        /// The step's name.
        name: String,
        /// Its error.
        error: AppError,
    },
    /// The step did not run (an earlier one failed, or the run was cancelled).
    Skipped {
        /// The step's name.
        name: String,
    },
}

impl CompositeStepOutcome {
    /// The step's name.
    pub fn name(&self) -> &str {
        match self {
            Self::Ok { name, .. } | Self::Failed { name, .. } | Self::Skipped { name } => name,
        }
    }
}

/// How a composite command whose first step succeeded ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CompositeStatus {
    /// Every step ran.
    Completed,
    /// A later step failed (or the run was cancelled); earlier steps stay done.
    Partial,
}

/// The outcome of a composite command whose first step succeeded.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompositeResult {
    /// Completed or partial.
    pub status: CompositeStatus,
    /// One outcome per step, in order.
    pub steps: Vec<CompositeStepOutcome>,
}

/// Runs steps in order with partial-failure semantics.
#[derive(Debug)]
pub struct CompositeCommand<'a> {
    /// The command's name.
    pub name: String,
    steps: Vec<CompositeStep<'a>>,
}

impl<'a> CompositeCommand<'a> {
    /// A command named `name` running `steps`.
    pub fn new(name: impl Into<String>, steps: Vec<CompositeStep<'a>>) -> Self {
        Self {
            name: name.into(),
            steps,
        }
    }

    /// Runs every step until one fails. Steps already done are never rolled back.
    ///
    /// Returns `Partial` when a later step failed or `opts.cancel` was cancelled before it
    /// (later steps `Skipped`).
    ///
    /// # Errors
    ///
    /// The first step's error when it fails (nothing was done).
    pub async fn run(&self, opts: &CallOptions) -> Result<CompositeResult> {
        let mut outcomes = Vec::with_capacity(self.steps.len());
        let mut failed = false;
        for step in &self.steps {
            let name = step.name.clone();
            if failed {
                outcomes.push(CompositeStepOutcome::Skipped { name });
                continue;
            }
            if opts.cancel.is_cancelled() && !outcomes.is_empty() {
                failed = true;
                outcomes.push(CompositeStepOutcome::Skipped { name });
                continue;
            }
            match (step.run)(opts).await {
                Ok(value) => outcomes.push(CompositeStepOutcome::Ok { name, value }),
                Err(error) => {
                    if outcomes.is_empty() {
                        return Err(error);
                    }
                    failed = true;
                    outcomes.push(CompositeStepOutcome::Failed { name, error });
                }
            }
        }
        Ok(CompositeResult {
            status: if failed {
                CompositeStatus::Partial
            } else {
                CompositeStatus::Completed
            },
            steps: outcomes,
        })
    }
}

#[cfg(test)]
#[path = "composite_tests.rs"]
mod tests;
