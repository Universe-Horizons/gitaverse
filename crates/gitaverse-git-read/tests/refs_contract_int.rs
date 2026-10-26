//! Binds the refs read contract to the CLI read engine over real git (every scenario). Port
//! of `read/refs.contract.int.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

#[path = "contracts/refs.rs"]
mod refs;

bind_read_contract!(
    crate::refs, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.refs);
    cases:
        basic_branches_with_head_marker_filtered_by_pattern,
        invalid_patterns_are_invalid_argument,
        tracked_branch_upstream_remote_name_and_ahead_behind_tracking,
        worktrees_the_branch_checked_out_elsewhere_carries_its_worktree_path,
        bare_annotated_tag_with_peeled_commit_annotation_is_enriched_lazily,
        enrich_ahead_behind_head_input_order_missing_refs_omitted,
        enrich_divergent_branches_count_both_sides,
        large_tags_120_tags_listed_lightweight_and_annotated_alternate,
        enrich_of_an_unborn_head_leaves_ahead_behind_absent,
        an_aborted_signal_is_cancelled;
    sweeps: well_formed_refs_at_most_one_head_no_internal_refs
);
