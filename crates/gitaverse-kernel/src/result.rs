//! `Result`: the value-level error channel for expected failures. Port of
//! `packages/kernel/src/result.ts`; the TypeScript combinators map onto the standard library
//! (`map`, `map_err`, `and_then`, `collect::<Result<Vec<_>>>()`, `unwrap_or`, `is_ok`,
//! `is_err`).

use crate::error::AppError;

/// The outcome of an operation that can fail in an expected way. Defects are not represented
/// here (see the coding standards, section 5).
pub type Result<T, E = AppError> = std::result::Result<T, E>;

#[cfg(test)]
#[expect(
    clippy::bind_instead_of_map,
    clippy::unnecessary_literal_unwrap,
    clippy::nonminimal_bool,
    reason = "the tests exercise the std combinators the TypeScript Result helpers map to"
)]
mod tests {
    use super::*;
    use crate::error::{ErrorCode, Message};

    #[test]
    fn build_the_two_branches() {
        let o: Result<i32, &str> = Ok(1);
        let e: Result<i32, &str> = Err("e");
        assert_eq!(o, Ok(1));
        assert_eq!(e, Err("e"));
        let unit: Result<(), &str> = Ok(());
        assert_eq!(unit, Ok(()));
    }

    #[test]
    fn narrow_on_ok() {
        let r: Result<i32, &str> = if 1_i32.abs() > 0 { Ok(2) } else { Err("no") };
        match r {
            Ok(v) => assert_eq!(v, 2),
            Err(_) => unreachable!(),
        }
    }

    #[test]
    fn map_transforms_only_successes() {
        assert_eq!(Ok::<i32, &str>(2).map(|n| n * 3), Ok(6));
        assert_eq!(Err::<i32, &str>("x").map(|_| 1), Err("x"));
    }

    #[test]
    fn map_err_transforms_only_failures() {
        assert_eq!(
            Err::<i32, i32>(2).map_err(|n| format!("e{n}")),
            Err("e2".to_owned())
        );
        assert_eq!(Ok::<i32, i32>(1).map_err(|_| "never"), Ok(1));
    }

    #[test]
    fn and_then_chains_and_short_circuits() {
        let half = |n: i32| if n % 2 == 0 { Ok(n / 2) } else { Err("odd") };
        assert_eq!(Ok(8).and_then(half), Ok(4));
        assert_eq!(Ok(3).and_then(half), Err("odd"));
        let mut called = false;
        let first: Result<i32, &str> = Err("first");
        assert_eq!(
            first.and_then(|_| {
                called = true;
                Ok(1)
            }),
            Err("first")
        );
        assert!(!called);
    }

    #[test]
    fn all_collects_values_in_order_or_returns_the_first_failure() {
        let all: Result<Vec<i32>, &str> = [Ok(1), Ok(2), Ok(3)].into_iter().collect();
        assert_eq!(all, Ok(vec![1, 2, 3]));
        let empty: Result<Vec<i32>, &str> = std::iter::empty().collect();
        assert_eq!(empty, Ok(vec![]));
        let first: Result<Vec<i32>, &str> = [Ok(1), Err("e1"), Err("e2")].into_iter().collect();
        assert_eq!(first, Err("e1"));
    }

    #[test]
    fn unwrap_or_returns_the_value_or_the_fallback() {
        assert_eq!(Ok::<i32, &str>(1).unwrap_or(0), 1);
        assert_eq!(Err::<i32, &str>("x").unwrap_or(0), 0);
    }

    #[test]
    fn is_ok_is_err() {
        let r: Result<i32, &str> = Ok(1);
        assert!(r.is_ok());
        assert!(!r.is_err());
        assert!(Err::<i32, &str>("").is_err());
        assert!(!Err::<i32, &str>("").is_ok());
    }

    #[test]
    fn the_default_error_is_app_error() {
        let r: Result<i32> = Err(AppError::new(ErrorCode::Io, Message::new("k", "f")));
        assert_eq!(r.unwrap_err().code(), ErrorCode::Io);
    }
}
