//! Binds the history read contract to the CLI read engine over real git (every scenario). Port
//! of `read/history.contract.int.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

#[path = "contracts/history.rs"]
mod history;

bind_read_contract!(
    crate::history, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.history);
    cases:
        lists_the_commits_that_touched_a_file_newest_first,
        follows_a_rename_to_the_old_name_without_follow_the_history_stops_there,
        limit_skip_and_a_start_revision,
        unicode_paths_an_untouched_path_has_no_history_unborn_head_is_empty,
        octopus_merge_commits_without_a_name_status_entry_are_skipped,
        errors_unknown_start_revision_invalid_limit_aborted_signal;
    sweeps: readme_has_a_well_formed_history
);
