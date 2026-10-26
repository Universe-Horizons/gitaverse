//! Binds the discovery read contract to the CLI read engine over real git (every scenario). Port
//! of `read/discovery.contract.int.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

#[path = "contracts/discovery.rs"]
mod discovery;

bind_read_contract!(
    crate::discovery, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.discovery);
    cases:
        reports_head_on_a_branch_with_its_commit,
        reports_a_detached_head_with_its_commit_and_no_ref,
        reports_the_checked_out_orphan_branch,
        discovers_the_same_repository_from_a_subdirectory_and_from_a_file,
        discovers_a_repository_whose_paths_contain_spaces_and_non_ascii_characters,
        a_missing_path_is_not_found_a_relative_path_is_invalid_argument,
        operation_state_none_normally_a_merge_with_its_head_during_a_conflict,
        an_aborted_signal_is_cancelled;
    sweeps: discovers_the_scenario_from_its_root_with_the_reported_facts
);
