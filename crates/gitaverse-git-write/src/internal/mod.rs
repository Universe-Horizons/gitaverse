//! Engine-internal plumbing shared with `gitaverse-git-rewrite` (port of
//! `write/internal/context.ts`). Public so the sibling engine crate can build on it, but not
//! part of the product API: only engine crates use it.

mod context;
mod path;

pub use context::{
    GitCliWriteEngineDeps, PoolRegistry, Refinement, WriteContext, aborted, engine_error,
    format_capabilities, head_rev, invalid_argument, oid_from_output, oid_rev, recode, refine,
    short_name, stash_selector, stderr_of, text, with_message, without_signal,
};
pub use path::PathApi;
