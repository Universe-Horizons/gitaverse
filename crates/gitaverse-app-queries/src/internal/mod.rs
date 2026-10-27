//! Internal helpers shared by the query services (port of `queries/internal/`).

pub(crate) mod call;
pub(crate) mod cursor;
pub(crate) mod revs;
pub(crate) mod sha256;
pub(crate) mod stream;

#[cfg(test)]
mod internal_tests;
#[cfg(test)]
mod props;
