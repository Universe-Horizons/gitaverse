//! Binds the blob read contract to the CLI read engine over real git (every scenario). Port
//! of `read/blob.contract.int.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

#[path = "contracts/blob.rs"]
mod blob;

bind_read_contract!(
    crate::blob, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.blob);
    cases:
        reads_files_at_revisions,
        max_bytes_truncates_and_keeps_the_full_size,
        binary_sniffing_and_mime_types,
        unicode_space_and_glob_character_paths_crlf_bytes_are_kept,
        missing_paths_are_not_found_unknown_revisions_unknown_revision_trees_not_files,
        ls_tree_lists_one_level_with_repository_paths_sizes_for_blobs,
        submodule_entries_are_commits_in_trees,
        sha256_and_bare_repositories,
        an_aborted_signal_is_cancelled,
        ls_tree_recursive_equals_walking_with_ls_tree;
    sweeps: the_root_tree_of_head_lists_and_its_files_read_back
);
