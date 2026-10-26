//! Binds the status read contract to the CLI read engine over real git (every scenario). Port
//! of `read/status.contract.int.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

#[path = "contracts/status.rs"]
mod status;

bind_read_contract!(
    crate::status, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.status);
    cases:
        dirty_tree_every_kind_of_change_untracked_and_ignored_files,
        conflict_an_unmerged_entry_with_its_conflict_kind_and_the_merge_in_progress,
        tracked_branch_upstream_with_ahead_behind,
        index_locked_status_still_reads_while_index_lock_is_held,
        an_unknown_untracked_mode_is_invalid_argument_an_aborted_signal_is_cancelled;
    sweeps: status_matches_head_and_the_operation_state
);
