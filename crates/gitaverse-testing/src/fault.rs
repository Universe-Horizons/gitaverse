//! Injected failures (port of `internal/errors.ts`): every fake reports failures the same way.

use gitaverse_kernel::{AppError, ErrorCode, Message};

/// A failure to inject: a full [`AppError`], or an [`ErrorCode`] shorthand that gets a generic
/// message (TS `ErrorLike`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorLike {
    /// This exact error.
    Error(AppError),
    /// An error with this code and the message key `testing.injected`.
    Code(ErrorCode),
}

impl From<AppError> for ErrorLike {
    fn from(error: AppError) -> Self {
        Self::Error(error)
    }
}

impl From<ErrorCode> for ErrorLike {
    fn from(code: ErrorCode) -> Self {
        Self::Code(code)
    }
}

impl ErrorLike {
    /// The error; a code shorthand becomes `testing.injected` with the `code` and `area`
    /// message parameters (TS used the key `testing.<area>.injected`; Rust message keys are
    /// static, so the area is a parameter).
    pub fn into_error(self, area: &str) -> AppError {
        match self {
            Self::Error(error) => error,
            Self::Code(code) => AppError::new(
                code,
                Message::new("testing.injected", "Injected {code} failure ({area}).")
                    .with_param("code", code.as_str())
                    .with_param("area", area),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_shorthand_gets_a_generic_message_and_an_error_is_kept() {
        let e = ErrorLike::from(ErrorCode::Io).into_error("fs.readFile");
        assert_eq!(e.code(), ErrorCode::Io);
        assert_eq!(e.message().key, "testing.injected");
        let custom = AppError::new(ErrorCode::Timeout, Message::new("k", "f"));
        assert_eq!(ErrorLike::from(custom.clone()).into_error("x"), custom);
    }
}
