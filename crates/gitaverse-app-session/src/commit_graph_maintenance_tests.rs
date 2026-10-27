//! Port of `session/commit-graph-maintenance.test.ts`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use futures_lite::future::{yield_now, zip};
use gitaverse_kernel::{AppError, BoxFuture, ErrorCode, LogLevel, Message};
use gitaverse_ports::{CommitGraphInfo, GcOptions, MaintenancePort};

use super::*;
use crate::session_types::{RefreshCause, RepoLockEvent};
use crate::test_harness::{Harness, HarnessOptions, InfoOptions, make_info, run_local};

/// A scripted `MaintenancePort`: `has_commit_graph` answers from `has` (the last answer
/// persists), `write_commit_graph` from `writes` (default `Ok`), optionally behind a gate.
#[derive(Default)]
struct FakeMaintenance {
    has: Mutex<Vec<Result<CommitGraphInfo>>>,
    writes: Mutex<Vec<Result<()>>>,
    write_calls: Mutex<Vec<(RepositoryInfo, CommitGraphWriteOptions, Option<Priority>)>>,
    has_calls: AtomicUsize,
    gate: Option<Arc<AtomicBool>>,
}

fn graph(present: bool) -> CommitGraphInfo {
    CommitGraphInfo {
        present,
        changed_paths: present,
    }
}

fn failure(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("k", "f"))
}

impl MaintenancePort for FakeMaintenance {
    fn write_commit_graph<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        write: &'a CommitGraphWriteOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            lock(&self.write_calls).push((repo.clone(), *write, opts.priority));
            if let Some(gate) = &self.gate {
                while !gate.load(Ordering::SeqCst) {
                    yield_now().await;
                }
            }
            let mut writes = lock(&self.writes);
            if writes.is_empty() {
                Ok(())
            } else {
                writes.remove(0)
            }
        })
    }

    fn has_commit_graph<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>> {
        self.has_calls.fetch_add(1, Ordering::SeqCst);
        let mut has = lock(&self.has);
        let r = if has.len() > 1 {
            has.remove(0)
        } else {
            has.first().cloned().unwrap_or(Ok(graph(false)))
        };
        Box::pin(std::future::ready(r))
    }

    fn gc<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _gc: &'a GcOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

fn with(port: &Arc<FakeMaintenance>, shallow: bool) -> HarnessOptions {
    HarnessOptions {
        maintenance: Some(Arc::clone(port) as Arc<dyn MaintenancePort>),
        info: shallow.then(|| {
            make_info(&InfoOptions {
                shallow: true,
                ..InfoOptions::default()
            })
        }),
        ..HarnessOptions::default()
    }
}

fn opts() -> CallOptions {
    CallOptions::default()
}

#[test]
fn reports_a_present_commit_graph_without_writing() {
    run_local(|ex| async move {
        let port = Arc::new(FakeMaintenance::default());
        lock(&port.has).push(Ok(graph(true)));
        let h = Harness::new(ex, with(&port, false)).await;
        let m = CommitGraphMaintenance::new();
        assert_eq!(
            m.ensure(&*h.session, &opts()).await.unwrap(),
            CommitGraphState::Present
        );
        assert!(lock(&port.write_calls).is_empty());
        assert_eq!(port.has_calls.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn schedules_a_background_write_under_the_write_lock_with_touches_objects() {
    run_local(|ex| async move {
        let port = Arc::new(FakeMaintenance::default());
        let h = Harness::new(ex, with(&port, false)).await;
        let writes: Arc<Mutex<Vec<String>>> = Arc::default();
        let w = Arc::clone(&writes);
        let _sub = h.lock.events.on(move |e| {
            let (kind, touches) = match e {
                RepoLockEvent::WriteStart { touches } => ("start", touches),
                RepoLockEvent::WriteEnd { touches } => ("end", touches),
            };
            let names: Vec<&str> = touches.iter().map(|a| a.as_str()).collect();
            lock(&w).push(format!("{kind}:{}", names.join(",")));
        });
        let m = CommitGraphMaintenance::new();
        assert_eq!(m.priority(), Priority::Maintenance);
        assert_eq!(
            m.ensure(&*h.session, &opts()).await.unwrap(),
            CommitGraphState::Scheduled
        );
        m.when_idle().await;
        h.settle().await;
        let calls = lock(&port.write_calls).clone();
        assert_eq!(calls.len(), 1);
        let (repo, write, priority) = &calls[0];
        assert_eq!(repo, &h.info);
        assert_eq!(
            write,
            &CommitGraphWriteOptions {
                changed_paths: true
            }
        );
        assert_eq!(*priority, Some(Priority::Maintenance));
        assert_eq!(*lock(&writes), ["start:objects", "end:objects"]);
        // writeEnd refreshes the objects area so graph services can switch to topo order.
        let changed: Vec<_> = h
            .changed()
            .into_iter()
            .map(|c| (c.areas, c.cause))
            .collect();
        assert_eq!(
            changed,
            [(vec![ChangeArea::Objects], RefreshCause::Command)]
        );
    });
}

#[test]
fn runs_at_most_one_write_per_session_at_a_time() {
    run_local(|ex| async move {
        let gate = Arc::new(AtomicBool::new(false));
        let port = Arc::new(FakeMaintenance {
            gate: Some(Arc::clone(&gate)),
            ..FakeMaintenance::default()
        });
        let h = Harness::new(ex, with(&port, false)).await;
        let m = CommitGraphMaintenance::new();
        let (a, b) = zip(
            m.ensure(&*h.session, &opts()),
            m.ensure(&*h.session, &opts()),
        )
        .await;
        assert_eq!(a.unwrap(), CommitGraphState::Scheduled);
        assert_eq!(b.unwrap(), CommitGraphState::Scheduled);
        assert_eq!(
            m.ensure(&*h.session, &opts()).await.unwrap(),
            CommitGraphState::Scheduled
        );
        gate.store(true, Ordering::SeqCst);
        m.when_idle().await;
        assert_eq!(lock(&port.write_calls).len(), 1);
        // Once finished, a new ensure checks again.
        assert_eq!(
            m.ensure(&*h.session, &opts()).await.unwrap(),
            CommitGraphState::Scheduled
        );
        m.when_idle().await;
        assert_eq!(lock(&port.write_calls).len(), 2);
    });
}

#[test]
fn is_unsupported_without_a_maintenance_port_or_in_a_shallow_repository() {
    run_local(|ex| async move {
        let h = Harness::new(ex, HarnessOptions::default()).await;
        let m = CommitGraphMaintenance::default();
        assert_eq!(
            m.ensure(&*h.session, &opts()).await.unwrap(),
            CommitGraphState::Unsupported
        );
        let port = Arc::new(FakeMaintenance::default());
        let shallow = Harness::new(ex, with(&port, true)).await;
        assert_eq!(
            m.ensure(&shallow.core, &opts()).await.unwrap(),
            CommitGraphState::Unsupported
        );
        assert_eq!(port.has_calls.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn returns_the_probe_error() {
    run_local(|ex| async move {
        let port = Arc::new(FakeMaintenance::default());
        lock(&port.has).push(Err(failure(ErrorCode::Cancelled)));
        let h = Harness::new(ex, with(&port, false)).await;
        let token = CancellationToken::new();
        token.cancel();
        let r = CommitGraphMaintenance::new()
            .ensure(&*h.session, &CallOptions::with_cancel(token))
            .await;
        assert_eq!(r.unwrap_err(), failure(ErrorCode::Cancelled));
    });
}

/// The TS "throwing write" half is waived: a panicking port is a defect that propagates in Rust
/// (rust-coding-standards.md §5.6). Two failing writes stand in for it.
#[test]
fn logs_a_failed_or_throwing_write_and_stays_usable() {
    run_local(|ex| async move {
        let port = Arc::new(FakeMaintenance::default());
        lock(&port.writes).push(Err(failure(ErrorCode::GitFailed)));
        lock(&port.writes).push(Err(failure(ErrorCode::GitFailed)));
        let h = Harness::new(ex, with(&port, false)).await;
        let m = CommitGraphMaintenance::new();
        m.ensure(&*h.session, &opts()).await.unwrap();
        m.when_idle().await;
        assert!(
            h.logger
                .messages(Some(LogLevel::Warn))
                .contains(&"commit-graph write failed".to_owned())
        );
        m.ensure(&*h.session, &opts()).await.unwrap();
        let token = CancellationToken::new();
        let run = m.run(token.clone());
        zip(run, async {
            m.when_idle().await;
            token.cancel();
        })
        .await;
        assert_eq!(lock(&port.write_calls).len(), 2);
        assert!(!h.lock.state().writer);
        assert!(format!("{m:?}").contains("Maintenance"));
    });
}
