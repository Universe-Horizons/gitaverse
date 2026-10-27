//! Small helpers shared by the command pipeline: error construction, a stable string hash and
//! defect conversion (port of `commands/internal/support.ts` and `internal/abort.ts`; the engine
//! completion `commandEngine` is in [`super::engine`]).

use std::any::Any;

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};

/// Prefix of the refs this application owns (`RefsPort` never lists them).
pub(crate) const INTERNAL_REF_PREFIX: &str = "refs/gitaverse/";

/// An `AppError` with a `commands.*` message key (TS `commandError`; the key is written out in
/// full because kernel message keys are static).
pub(crate) fn command_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

/// `Err(code)` shorthand (TS `fail`).
pub(crate) fn fail<T>(code: ErrorCode, key: &'static str, fallback: &'static str) -> Result<T> {
    Err(command_error(code, key, fallback))
}

/// `Cancelled`/`Timeout` errors stop a pipeline even where other failures are tolerated.
pub(crate) fn is_abort(e: &AppError) -> bool {
    matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout)
}

/// Converts a defect (a panic payload) into `Internal` without leaking its text beyond `cause`.
pub(crate) fn internal_error(cause: &str) -> AppError {
    command_error(
        ErrorCode::Internal,
        "commands.internal",
        "An unexpected error occurred while running the command.",
    )
    .with_cause_message(cause)
}

/// The text of a panic payload (`&str` or `String`), or a generic description.
pub(crate) fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "a panic with a non-text payload".to_owned()
    }
}

/// `Err(Cancelled)` (or the token's own reason, e.g. `Timeout`) for a cancelled token (TS
/// `abortedResult`).
pub(crate) fn aborted<T>(cancel: &gitaverse_kernel::CancellationToken) -> Result<T> {
    Err(cancel.reason().unwrap_or_else(AppError::cancelled))
}

/// A 64-bit non-cryptographic hash (two 32-bit FNV-1a lanes over UTF-16 code units, exactly as
/// TS `stableHash`), as 16 lowercase hex digits. Used for document names derived from paths;
/// collisions only merge two journals, and the inputs are local paths, not adversarial.
pub fn stable_hash(text: &str) -> String {
    let mut h1: u32 = 0x811c_9dc5;
    let mut h2: u32 = 0x0100_0193 ^ 0x9e37_79b9;
    for c in text.encode_utf16() {
        let c = u32::from(c);
        h1 = (h1 ^ c).wrapping_mul(0x0100_0193);
        h2 = (h2 ^ c).wrapping_mul(0x0100_0193 ^ 0x5bd1_e995);
        h2 ^= h2 >> 15;
    }
    format!("{h1:08x}{h2:08x}")
}

/// Formats `n` in base 36 (JS `Number.prototype.toString(36)`).
pub(crate) fn base36(mut n: u128) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".to_owned();
    }
    let mut out = Vec::new();
    while n > 0 {
        let d = usize::try_from(n % 36).unwrap_or(0);
        out.push(DIGITS[d]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn stable_hash_is_deterministic_16_hex_digits_and_separates_near_inputs() {
        assert_eq!(stable_hash("/a/b"), stable_hash("/a/b"));
        let hex = |s: &str| s.len() == 16 && s.chars().all(|c| c.is_ascii_hexdigit());
        assert!(hex(&stable_hash("/a/b")));
        assert!(hex(&stable_hash("")));
        let seen: HashSet<String> = (0..2000)
            .map(|i| stable_hash(&format!("/repo/{i}")))
            .collect();
        assert_eq!(seen.len(), 2000);
        assert_ne!(stable_hash("ü 😀"), stable_hash("u 😀"));
    }

    #[test]
    fn stable_hash_matches_the_typescript_values() {
        // Computed with the TS implementation (two FNV-1a lanes over UTF-16 code units).
        assert_eq!(stable_hash(""), "811c9dc59f37782a");
        assert_eq!(stable_hash("/a/b"), "ffa0fc0c344437c4");
        assert_eq!(stable_hash("ü 😀"), "e53d6a9c09675992");
    }

    #[test]
    fn base36_matches_number_to_string_36() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
        assert_eq!(base36(36), "10");
        assert_eq!(base36(1_700_000_000_000), "loyw3v28");
    }
}
