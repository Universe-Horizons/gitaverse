//! `AppError`s with `signing.*` message keys (port of `signing/errors.ts`).

use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result};

/// `AppError` with a `signing.*` message key (TS `signingError`).
pub(crate) fn signing_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

/// `Err(signing_error(...))` (TS `fail`).
pub(crate) fn fail<T>(code: ErrorCode, key: &'static str, fallback: &'static str) -> Result<T> {
    Err(signing_error(code, key, fallback))
}

/// `Err(Cancelled)` when the call was already cancelled (TS `abortedErr`).
pub(crate) fn check_cancelled(opts: &CallOptions) -> Result<()> {
    if opts.cancel.is_cancelled() {
        Err(AppError::cancelled())
    } else {
        Ok(())
    }
}
