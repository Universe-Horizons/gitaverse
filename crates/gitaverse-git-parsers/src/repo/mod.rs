//! Repository parsers: discovery, config, worktrees and submodules. Port of `src/repo`.

mod config_list_parser;
mod rev_parse_parser;
mod submodule_status_parser;
mod worktree_list_parser;

pub use config_list_parser::ConfigListParser;
pub use rev_parse_parser::{DiscoveredRepository, RevParseParser};
pub use submodule_status_parser::SubmoduleStatusParser;
pub use worktree_list_parser::WorktreeListParser;
