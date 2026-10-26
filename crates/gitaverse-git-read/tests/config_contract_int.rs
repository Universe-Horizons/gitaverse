//! Binds the config read contract to the CLI read engine over real git (every scenario). Port
//! of `read/config.contract.int.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

#[path = "contracts/config.rs"]
mod config;

bind_read_contract!(
    crate::config, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.config);
    cases:
        lists_local_and_global_entries_with_scope_and_origin,
        get_returns_the_effective_value_or_none,
        set_read_back_unset_idempotent_values_may_start_with_dash_or_hold_spaces,
        invalid_keys_and_credential_keys_are_invalid_argument,
        an_aborted_signal_is_cancelled;
    sweeps: core_bare_reflects_the_repository_kind
);
