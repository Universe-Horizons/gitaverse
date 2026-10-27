//! The wire types of the read and app-state groups and the shared parameter pieces: the port of
//! `schemas/common.ts` and `schemas/methods.ts`. Every type is re-exported at the crate root
//! under its TS name.

mod dtos;
mod methods;
mod params;

pub use dtos::*;
pub use methods::*;
pub use params::*;
