//! `proptest` strategies for property tests (testing.md §6; port of `arb/`, the
//! `@gitaverse/testing/arb` entry).
//!
//! Every strategy is a function returning a `BoxedStrategy` (TS `arb.*`; the option-free ones
//! were values in TypeScript). Generators return values with their expectations
//! ([`arb_status_v2_output`] gives `{ bytes, expected, records }`, [`arb_for_each_ref_output`]
//! `{ bytes, refs, spec }`, [`arb_unified_diff`] `{ text, file }`). TypeScript filtered invalid
//! draws (ref components, path segments, unchanged diffs); these strategies repair them
//! instead, so they never exhaust proptest's rejection budget at nightly case counts.

mod dag;
mod diff;
mod for_each_ref;
mod misc;
mod paths;
mod primitives;
mod status;

pub use dag::{CommitDag, CommitDagOptions, arb_commit_dag, dag_oid, dag_to_commits};
pub use diff::{UnifiedDiffCase, UnifiedDiffOptions, arb_hunk_selection, arb_unified_diff};
pub use for_each_ref::{
    FOR_EACH_REF_FIELDS, ForEachRefField, ForEachRefOutput, ForEachRefSpec,
    arb_for_each_ref_output, render_for_each_ref,
};
pub use misc::{
    ModelCommand, ModelResetMode, WatcherEvent, WatcherEventsOptions, WatcherTarget, arb_chunking,
    arb_command_sequence, arb_model_command, arb_watcher_events,
};
pub use paths::{
    arb_repo_relative_path, arb_repo_relative_path_bytes, arb_simple_path, cquote_path,
    needs_cquote,
};
pub use primitives::{
    OidFormat, arb_branch_name, arb_generations, arb_oid, arb_ref_fragment, arb_ref_name,
};
pub use status::{
    PorcelainV2Kind, PorcelainV2Record, StatusArbOptions, StatusV2Expectation, StatusV2Output,
    StatusV2OutputOptions, arb_porcelain_v2_entry, arb_status_v2_output, render_porcelain_v2_entry,
};

#[cfg(test)]
mod tests;
