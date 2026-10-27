//! A real executor over the fake session whose handlers record what they are asked to run (TS
//! `recorder()`, a fake executor whose `run` records specs).

use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CancellationClass, CommandCategory, CommandContext,
    CommandExecutor, CommandExecutorDeps, CommandHandler, CommandRegistry, RefsTouched,
    SnapshotStore, SnapshotStoreOptions, UndoJournal, Warning,
};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{BoxFuture, Message, Result};
use gitaverse_ports::Pathspec;
use gitaverse_testing::{FakeClock, FakeMetrics, InMemoryDocumentStore, InMemoryFileSystem};
use serde_json::{Value, json};

use crate::types::REWRITE_COMMAND_KINDS;

/// A recorded run: the command type and its parameters as JSON.
pub(crate) type Run = (String, Value);

/// The executor of the tests and what it ran.
pub(crate) struct Recorder {
    pub(crate) executor: Arc<CommandExecutor>,
    pub(crate) journal: Arc<UndoJournal>,
    pub(crate) runs: Arc<Mutex<Vec<Run>>>,
    /// The journal's document store (tests write journal lines the API cannot append).
    pub(crate) store: Arc<InMemoryDocumentStore>,
    /// The journal's file system (the pinned repository identity).
    pub(crate) fs: Arc<InMemoryFileSystem>,
}

impl Recorder {
    /// The runs so far.
    pub(crate) fn runs(&self) -> Vec<Run> {
        self.runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The parameters of the runs so far.
    pub(crate) fn params(&self) -> Vec<Value> {
        self.runs().into_iter().map(|(_, p)| p).collect()
    }
}

/// A handler that records its parameters and answers a sample result of its type.
struct Recording {
    command_type: &'static str,
    runs: Arc<Mutex<Vec<Run>>>,
}

fn head() -> Value {
    json!({ "ref": "refs/heads/main", "oid": "a".repeat(40) })
}

/// A result of `command_type` with the shape of its rewrite handler.
pub(crate) fn sample_result(command_type: &str) -> Value {
    let outcome = json!({
        "status": "completed", "conflicts": [], "pre": head(), "post": head(),
        "target": { "ref": "refs/heads/main", "before": "a".repeat(40) },
        "refs": [], "indexBefore": null
    });
    match command_type {
        "cherryPick" => {
            let mut v = outcome;
            v["picked"] = json!(1);
            v
        }
        "rewrite.continue" | "rewrite.skip" => {
            json!({ "status": "completed", "conflicts": [], "head": null })
        }
        "rewrite.abort" => json!({ "aborted": "merge", "head": null }),
        "conflict.takeSide" | "conflict.resolve" | "conflict.markResolved" => {
            json!({ "paths": [], "remaining": 0 })
        }
        "gitflow.init" => json!({ "previous": {}, "created": [] }),
        "gitflow.start" => {
            json!({ "branch": "refs/heads/x", "oid": "a".repeat(40), "pre": head() })
        }
        "gitflow.finish" => json!({
            "branch": "refs/heads/x", "mergedInto": [], "pre": head(), "post": head(), "refs": []
        }),
        _ => outcome,
    }
}

impl CommandHandler for Recording {
    type Params = Value;
    type Output = Value;

    fn command_type(&self) -> &'static str {
        self.command_type
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn describe(&self, _p: &Value) -> Message {
        Message::new("test.recorded", "Recorded")
    }

    fn touches(&self, _p: &Value) -> Vec<ChangeArea> {
        Vec::new()
    }

    fn refs_touched(&self, _p: &Value) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &Value) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a Value,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        p: &'a Value,
    ) -> BoxFuture<'a, Result<Value>> {
        self.runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((self.command_type.to_owned(), p.clone()));
        Box::pin(std::future::ready(Ok(sample_result(self.command_type))))
    }
}

/// An executor whose registry holds `handlers` (and nothing else).
pub(crate) fn executor_with(handlers: Vec<Arc<dyn AnyCommandHandler>>) -> Recorder {
    let clock = FakeClock::new();
    let fs = Arc::new(InMemoryFileSystem::new());
    let store = Arc::new(InMemoryDocumentStore::new());
    let registry = Arc::new(CommandRegistry::new());
    for h in handlers {
        registry.register(h).unwrap().detach();
    }
    let journal = Arc::new(UndoJournal::new(
        Arc::clone(&store) as Arc<_>,
        Arc::new(clock.clone()),
        Arc::clone(&fs) as Arc<_>,
    ));
    let snapshots = Arc::new(SnapshotStore::new(
        Arc::new(clock.clone()),
        SnapshotStoreOptions {
            backup: None,
            max_backup_bytes: None,
            max_walk: None,
        },
    ));
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry,
        journal: Arc::clone(&journal),
        snapshots,
        clock: Arc::new(clock),
        metrics: Arc::new(FakeMetrics::new()),
        fs: Arc::clone(&fs) as Arc<_>,
    }));
    Recorder {
        executor,
        journal,
        runs: Arc::default(),
        store,
        fs,
    }
}

/// An executor whose handlers record every rewrite command they are asked to run.
pub(crate) fn recorder() -> Recorder {
    let runs: Arc<Mutex<Vec<Run>>> = Arc::default();
    let handlers: Vec<Arc<dyn AnyCommandHandler>> = REWRITE_COMMAND_KINDS
        .iter()
        .map(|t| {
            Arc::new(Recording {
                command_type: t,
                runs: Arc::clone(&runs),
            }) as Arc<dyn AnyCommandHandler>
        })
        .collect();
    let mut r = executor_with(handlers);
    r.runs = runs;
    r
}
