//! Binds the log read contract to the CLI read engine over real git (every scenario). Port
//! of `read/log.contract.int.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

#[path = "contracts/log.rs"]
mod log;

bind_read_contract!(
    crate::log, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.log);
    cases:
        commit_details_identities_times_message_parts,
        commits_keeps_the_requested_order_duplicates_included_and_names_a_missing_id,
        octopus_and_root_commits_have_4_and_0_parents,
        search_newest_first_limit_skip_refs_and_all,
        search_message_text_fixed_and_regex_authors_paths,
        search_pickaxe_s_counts_occurrences_g_matches_changed_lines,
        search_id_prefix_and_date_range,
        search_invalid_queries_are_invalid_argument_an_unknown_ref_is_unknown_revision,
        rev_parse_names_relative_revisions_tags_unknown_is_unknown_revision,
        merge_base_and_is_ancestor_unrelated_histories_have_no_merge_base,
        containing_refs_per_kind_sorted_full_names,
        an_aborted_signal_is_cancelled;
    sweeps: head_resolves_and_its_details_load
);
