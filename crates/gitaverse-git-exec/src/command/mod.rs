//! Hardened command construction: the builder, the run-time validation, and the allowlists of
//! subcommands, `-c` keys and environment variables.

mod builder;
mod config_keys;
mod env;
mod git_command;
mod subcommands;

#[cfg(test)]
mod tests;

pub use builder::{DEFAULT_GIT_TIMEOUT, GitCommandBuilder, PATHSPEC_ARGV_BUDGET};
pub use config_keys::{ALLOWED_CONFIG_KEYS, is_allowed_config_key};
pub use env::{EnvPolicy, INHERITED_ENV_ALLOWLIST, TRACE_ENV, filter_inherited_env};
pub use git_command::{CancelMode, GitCommand, validate_command};
pub use subcommands::{GIT_SUBCOMMANDS, is_git_subcommand};

pub(crate) use env::pinned_env_for;
pub(crate) use subcommands::subcommand_root;
