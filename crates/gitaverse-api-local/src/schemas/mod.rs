//! Wire schemas of the local group (port of `schemas.ts`): parameters of every command kind
//! and method, results and event payloads.
//!
//! Two layers of validation, on purpose (as in TS): these types check the shape, the limits
//! and the cheap syntax of values (object ids, paths, lengths), so a bad request fails at the
//! boundary with field paths; the command handlers re-validate semantics (ref names,
//! revisions, defaults) and answer `InvalidArgument` themselves.

mod commands;
mod dtos;
mod params;
pub mod rules;

pub use commands::*;
pub use dtos::*;
pub use params::*;
