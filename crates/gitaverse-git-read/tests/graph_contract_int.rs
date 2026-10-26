//! Binds the graph read contract to the CLI read engine over real git (every scenario). Port
//! of `read/graph.contract.int.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

#[path = "contracts/graph.rs"]
mod graph;

bind_read_contract!(
    crate::graph, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.graph);
    cases:
        basic_newest_first_with_parents_author_and_subject,
        excludes_the_ancestors_of_exclude_tips_in_both_orders,
        limit_and_skip_page_through_the_walk,
        an_empty_include_walks_nothing,
        octopus_four_parents_in_a_merge_row_first_parent_keeps_one,
        orphan_two_roots_when_both_branches_are_walked,
        sha256_repositories_use_32_byte_object_ids,
        shallow_the_walk_stops_at_the_shallow_boundary,
        paths_limit_the_walk_also_with_spaces_and_non_ascii_names,
        authors_and_dates_filter_the_walk,
        an_unknown_tip_completes_with_unknown_revision,
        limits_are_unsigned_the_largest_limit_walks_everything,
        cancellation_an_aborted_signal_or_cancel_completes_with_cancelled;
    sweeps: walks_head_with_consistent_batches
);
