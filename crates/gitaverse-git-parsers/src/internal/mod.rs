//! Shared building blocks of the parsers (not public API). Port of `src/internal`.

pub(crate) mod bytes;
pub(crate) mod errors;
pub(crate) mod log_records;
pub(crate) mod signature;
pub(crate) mod streaming;
pub(crate) mod utf8;
pub(crate) mod values;
