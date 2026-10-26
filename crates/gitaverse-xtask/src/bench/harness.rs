//! The reference harness for the bench protocol, re-exported from
//! `gitaverse_test_support::bench`: [`Bench`] times a closure and prints one protocol line, and
//! [`selected`] applies the filter `cargo xtask bench --filter` passes on the command line.

pub use gitaverse_test_support::bench::{Bench, selected};
