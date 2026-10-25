//! Helpers shared by the integration tests of this crate (test code only).
#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary compiles this module and uses a different subset"
)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test helpers report a broken setup by panicking, like an assertion"
)]

pub mod corpus;
pub mod fixture;
