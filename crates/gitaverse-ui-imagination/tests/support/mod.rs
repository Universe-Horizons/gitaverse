//! Helpers shared by the integration tests of this crate.
//!
//! `scorecard` is also the `stroke_score` example's (`examples/stroke_score.rs` includes it
//! with `#[path]`), so the example prints exactly what `tests/stroke_quality.rs` asserts. It
//! lives here, not in `src/`, to stay out of the crate's public surface.

pub(crate) mod scorecard;
