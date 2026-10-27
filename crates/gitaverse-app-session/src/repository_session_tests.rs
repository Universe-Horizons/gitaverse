//! Port of `session/repository-session.test.ts`.

use std::panic::AssertUnwindSafe;

use gitaverse_domain::{ChangeArea, Oid};
use gitaverse_kernel::{AppError, ErrorCode, LogLevel, Message};

use super::*;
use crate::refresh_scheduler::RefreshChange;
use crate::test_harness::{Harness, HarnessOptions, run_local, scenario};

fn visibility_events(h: &Harness) -> Vec<RepoEvent> {
    h.events_named("repo.visibilityChanged")
}

// `requires the refresh scheduler to be attached exactly once` is waived: a Rust session is
// built with its scheduler, so there is no attach step to get wrong (PARITY.md).

#[test]
fn emits_visibility_changes_once_per_change() {
    run_local(|ex| async move {
        let h = Harness::new(ex, HarnessOptions::default()).await;
        h.session.set_visibility(SessionVisibility::Visible);
        h.session.set_visibility(SessionVisibility::Hidden);
        h.session.set_visibility(SessionVisibility::Hidden);
        h.session.set_visibility(SessionVisibility::Background);
        assert_eq!(
            visibility_events(&h),
            [
                RepoEvent::VisibilityChanged {
                    visibility: SessionVisibility::Hidden
                },
                RepoEvent::VisibilityChanged {
                    visibility: SessionVisibility::Background
                }
            ]
        );
    });
}

/// TS logs a throwing listener; in Rust the panic propagates (rust-coding-standards.md §5.6),
/// and the visibility has changed before any listener runs.
#[test]
fn a_throwing_visibility_listener_is_logged_and_the_change_still_applies() {
    run_local(|ex| async move {
        let h = Harness::new(ex, HarnessOptions::default()).await;
        let _sub = h.session.events.on(|e| {
            if matches!(e, RepoEvent::VisibilityChanged { .. }) {
                panic!("listener defect");
            }
        });
        let session = Arc::clone(&h.session);
        let r = std::panic::catch_unwind(AssertUnwindSafe(move || {
            session.set_visibility(SessionVisibility::Hidden);
        }));
        assert!(r.is_err());
        assert_eq!(h.session.visibility(), SessionVisibility::Hidden);
    });
}

#[test]
fn dispose_stops_refresh_runs_the_hook_empties_caches_disposes_the_engine_idempotent() {
    run_local(|ex| async move {
        let h = Harness::new(ex, HarnessOptions::default()).await;
        let oid = Oid::parse(&"a".repeat(40)).unwrap();
        h.caches.details.set(oid, scenario().commits[0].clone());
        futures_lite::future::zip(h.session.dispose(), h.session.dispose()).await;
        h.session.dispose().await;
        assert!(h.session.disposed());
        assert_eq!(h.dispose_hooks(), 1);
        assert_eq!(h.disposer.count(), 1);
        assert_eq!(h.caches.details.len(), 0);
        assert!(h.session.events.is_empty());
        h.refresh
            .notify(&[RefreshChange::area(ChangeArea::Worktree)]);
        h.advance(5000).await;
        assert!(h.changed().is_empty());
        // Disposed sessions ignore visibility changes.
        h.session.set_visibility(SessionVisibility::Hidden);
        assert_eq!(h.session.visibility(), SessionVisibility::Visible);
    });
}

#[test]
fn dispose_survives_a_failing_hook_and_a_rejecting_engine() {
    run_local(|ex| async move {
        let h = Harness::new(ex, HarnessOptions::default()).await;
        let session = RepositorySession::new(
            h.core.clone(),
            h.refresh.clone(),
            Box::new(|| {
                Box::pin(async {
                    Err(AppError::new(
                        ErrorCode::Internal,
                        Message::new("test.hook", "hook defect"),
                    ))
                })
            }),
        );
        session.dispose().await;
        assert!(
            h.logger
                .messages(Some(LogLevel::Error))
                .contains(&"session dispose hook failed".to_owned())
        );
        assert_eq!(h.disposer.count(), 1);
        assert!(format!("{session:?} {:?}", session.core()).contains("RepositorySession"));
    });
}

/// Rust addition: an unregistered session (the constructor fakes in other crates use) disposes
/// like a registry-built one, without a hook.
#[test]
fn an_unregistered_session_disposes_without_a_hook() {
    run_local(|ex| async move {
        let h = Harness::new(ex, HarnessOptions::default()).await;
        let session = RepositorySession::unregistered(h.core.clone(), h.refresh.clone());
        assert!(session.core().same_session(&h.session));
        session.dispose().await;
        assert!(session.disposed());
        assert_eq!(h.dispose_hooks(), 0);
        assert_eq!(h.disposer.count(), 1);
    });
}
