//! Port of `src/api-rewrite.type.test.ts`: handler coverage (every method has a handler, every
//! rewrite command kind is accounted for). The pure type-level cases (`expectTypeOf` on the
//! method and core tables) are checked by the compiler through the marker types; see
//! `PARITY.md`.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

mod support;

use std::sync::Arc;

use gitaverse_api::{Event, Method};
use gitaverse_api_rewrite::events::OperationChanged;
use gitaverse_api_rewrite::methods::{
    CherryPickPlan, CherryPickRun, CherryPickRunPlan, ConflictsLaunchTool, ConflictsList,
    ConflictsMarkResolved, ConflictsParse, ConflictsResolve, ConflictsStages, ConflictsTakeSide,
    MergeAnalyze, MergeFastForward, MergeRun, MergeSquash, MergeSquashMessage, OperationAbort,
    OperationContinue, OperationSkip, OperationState, RebaseDrop, RebaseParseTodo, RebasePlan,
    RebaseReword, RebaseRun, RebaseTodo,
};
use gitaverse_api_rewrite::{
    REWRITE_COMMAND_KIND_METHODS, REWRITE_EVENT_NAMES, REWRITE_METHOD_NAMES, RewriteApiServices,
    RewriteDeps, RewriteSessions, rewrite_command_kind_method, rewrite_methods,
};
use gitaverse_application::{
    REWRITE_COMMAND_KINDS, RegistryEvent, RepoSummary, RepositorySession, RewriteServices,
};
use gitaverse_domain::RepoId;
use gitaverse_kernel::EventBus;
use support::fake_services::FakeRewriteServices;

#[test]
fn every_rewrite_command_kind_is_mapped_to_a_method_of_the_table() {
    let kinds: Vec<&str> = REWRITE_COMMAND_KIND_METHODS
        .iter()
        .map(|(k, _)| *k)
        .collect();
    assert_eq!(kinds, REWRITE_COMMAND_KINDS);
    for kind in REWRITE_COMMAND_KINDS {
        if let Some(method) = rewrite_command_kind_method(kind).unwrap() {
            assert!(REWRITE_METHOD_NAMES.contains(&method), "{kind} -> {method}");
        }
    }
    assert_eq!(rewrite_command_kind_method("commit"), None);
}

#[test]
fn only_the_gitflow_kinds_are_left_to_another_group() {
    let unmapped: Vec<&str> = REWRITE_COMMAND_KINDS
        .iter()
        .copied()
        .filter(|k| rewrite_command_kind_method(k) == Some(None))
        .collect();
    assert_eq!(
        unmapped,
        ["gitflow.init", "gitflow.start", "gitflow.finish"]
    );
}

/// A registry with no session (TS `{ get: () => undefined, list: () => [], events }`).
struct NoSessions(EventBus<RegistryEvent>);

impl RewriteSessions for NoSessions {
    fn get(&self, _id: &RepoId) -> Option<Arc<RepositorySession>> {
        None
    }

    fn list(&self) -> Vec<RepoSummary> {
        Vec::new()
    }

    fn events(&self) -> &EventBus<RegistryEvent> {
        &self.0
    }
}

#[test]
fn the_group_registers_a_handler_for_every_schema_and_an_event_schema_for_every_event() {
    let group = rewrite_methods(RewriteDeps {
        services: Arc::new(FakeRewriteServices::new()),
        sessions: Arc::new(NoSessions(EventBus::new())),
    });
    assert_eq!(group.name(), "rewrite");
    assert_eq!(group.method_names(), REWRITE_METHOD_NAMES);
    assert_eq!(group.event_names(), REWRITE_EVENT_NAMES);
    // The marker of every method and event carries the served name (TS: `spec.params` is the
    // schema of the name).
    let markers = [
        MergeRun::NAME,
        MergeFastForward::NAME,
        MergeSquash::NAME,
        MergeSquashMessage::NAME,
        MergeAnalyze::NAME,
        RebasePlan::NAME,
        RebaseTodo::NAME,
        RebaseParseTodo::NAME,
        RebaseRun::NAME,
        RebaseReword::NAME,
        RebaseDrop::NAME,
        CherryPickRun::NAME,
        CherryPickPlan::NAME,
        CherryPickRunPlan::NAME,
        OperationState::NAME,
        OperationContinue::NAME,
        OperationSkip::NAME,
        OperationAbort::NAME,
        ConflictsList::NAME,
        ConflictsStages::NAME,
        ConflictsParse::NAME,
        ConflictsTakeSide::NAME,
        ConflictsResolve::NAME,
        ConflictsMarkResolved::NAME,
        ConflictsLaunchTool::NAME,
    ];
    assert_eq!(markers, REWRITE_METHOD_NAMES);
    assert_eq!([OperationChanged::NAME], REWRITE_EVENT_NAMES);
}

#[test]
fn the_real_services_satisfy_the_structural_dependency() {
    // Compile-time: the host's `create_rewrite_services(...)` result is a `RewriteApiServices`.
    fn as_dependency(s: RewriteServices) -> Arc<dyn RewriteApiServices> {
        Arc::new(s)
    }
    let _ = as_dependency;
}
