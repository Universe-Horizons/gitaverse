//! Binds the diff read contract to the CLI read engine over real git (every scenario). Port
//! of `read/diff.contract.int.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

#[path = "contracts/diff.rs"]
mod diff;

bind_read_contract!(
    crate::diff, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.diff);
    cases:
        commit_against_its_first_parent_a_root_commit_against_the_empty_tree,
        file_hunks_with_line_numbers_range_summaries,
        a_given_parent_and_context_lines,
        dirty_tree_worktree_index_and_head_diffs,
        renames_detected_by_default_paired_in_file_diffs_off_on_request,
        binary_files_have_no_counts_and_no_hunks,
        unicode_and_space_paths_round_trip_through_summaries_and_patches,
        crlf_content_keeps_its_line_endings,
        max_bytes_truncates_a_file_diff_but_still_counts_its_lines,
        patch_streams_the_requested_files_in_diff_order,
        merges_first_parent_by_default_every_parent_with_all_combined_summary,
        conflict_unmerged_paths_appear_in_worktree_and_index_diffs,
        an_unborn_head_diffs_against_the_empty_tree,
        errors_unknown_revisions_stash_entries_and_invalid_options,
        an_aborted_signal_is_cancelled;
    sweeps: head_against_itself_is_empty_working_tree_diffs_need_a_working_tree
);
