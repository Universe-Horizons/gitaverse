//! Defect checks. Port of `packages/kernel/src/assert.ts`.
//!
//! `assertNever` has no counterpart: an exhaustive `match` without a `_` arm is checked by the
//! compiler. `Brand` becomes a newtype with a validating constructor.

use crate::error::AppError;
use crate::result::Result;

/// Checks an invariant that the surrounding code guarantees.
///
/// Broken invariants are defects, not expected failures: callers propagate the error with `?`
/// and usually add a `debug_assert!` so tests catch the defect at its source.
///
/// # Errors
///
/// `Internal` with cause `Invariant failed: <msg>` when `cond` is false.
pub fn invariant(cond: bool, msg: &str) -> Result<()> {
    if cond {
        Ok(())
    } else {
        Err(AppError::internal(format!("Invariant failed: {msg}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    #[test]
    fn passes_for_true_conditions() {
        assert!(invariant(true, "value is set").is_ok());
        assert!(invariant(1 > 0, "one").is_ok());
    }

    #[test]
    fn fails_for_false_conditions() {
        let e = invariant(false, "must hold").unwrap_err();
        assert_eq!(e.code(), ErrorCode::Internal);
        assert_eq!(e.cause().unwrap().message, "Invariant failed: must hold");
        assert!(!e.is_retryable());
    }

    #[derive(Debug, Clone, Copy)]
    enum Shape {
        A,
        B,
    }

    #[test]
    fn is_unreachable_for_exhaustive_matches() {
        let handle = |s: Shape| match s {
            Shape::A => 1,
            Shape::B => 2,
        };
        assert_eq!(handle(Shape::A) + handle(Shape::B), 3);
    }
}
