//! Engine-internal plumbing shared with sibling engine crates (`gitaverse-git-blame` builds on
//! it): the port of `read/internal/context.ts` and `read/internal/args.ts`.
//!
//! Public so that the blame crate can use it, but not part of the read engine's API: only
//! engine crates depend on it.

mod args;
mod context;

pub use crate::op_state::PortFs;
pub use args::{escape_ere, git_count, has_control_char, valid_config_key, valid_pattern};
pub use context::{
    GitErrorHook, PoolSource, ReadContext, RecordMap, StreamPipeline, aborted_result, decode_text,
    engine_error, format_caps, forward_stream, is_abort, lines, map_limit, param, read_command,
    run_git, run_git_with, settled_stream, stream_parsed, write_command,
};

pub(crate) use context::join_all;
