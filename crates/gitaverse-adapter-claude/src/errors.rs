//! Status and transport failures mapped to `AppError`. Messages never contain the key or a
//! request body; an API error message is passed through `redact` and cut.

use std::time::Duration;

use gitaverse_kernel::{AppError, ErrorCode, Message, redact};

/// The detail that marks a failure after which the request may already have been billed.
pub const MAYBE_CHARGED: &str = "maybeCharged";

fn api_text(message: Option<&str>) -> String {
    message.map(|m| redact(m).into_owned()).unwrap_or_default()
}

/// A non-2xx, non-3xx status that is not retried (or whose retries ran out).
pub(crate) fn status_error(status: u16, message: Option<&str>) -> AppError {
    let text = api_text(message);
    let error = match status {
        401 | 403 => AppError::new(
            ErrorCode::AuthFailed,
            Message::new(
                "claude.http.auth",
                "The Anthropic API rejected the key ({status}).",
            )
            .with_param("status", i64::from(status)),
        ),
        404 => AppError::new(
            ErrorCode::NotFound,
            Message::new(
                "claude.http.notFound",
                "The Anthropic API does not know this model: {message}",
            )
            .with_param("message", text.clone()),
        ),
        400 | 413 | 422 => AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "claude.http.invalid",
                "The Anthropic API refused the request: {message}",
            )
            .with_param("message", text.clone()),
        ),
        429 => AppError::new(
            ErrorCode::Io,
            Message::new(
                "claude.http.rateLimited",
                "The Anthropic API is rate limiting this key; try again later.",
            ),
        )
        .retryable(true),
        _ => AppError::new(
            ErrorCode::Io,
            Message::new(
                "claude.http.status",
                "The Anthropic API answered with status {status}: {message}",
            )
            .with_param("status", i64::from(status))
            .with_param("message", text.clone()),
        )
        .retryable(status >= 500),
    };
    error.with_detail("status", i64::from(status))
}

/// A 3xx answer: never followed, so the key cannot reach another host.
pub(crate) fn redirect_error(status: u16) -> AppError {
    AppError::new(
        ErrorCode::Io,
        Message::new(
            "claude.http.redirect",
            "Unexpected redirect from the Anthropic API ({status}); it was not followed.",
        )
        .with_param("status", i64::from(status)),
    )
    .with_detail("status", i64::from(status))
}

/// The service could not be reached or did not answer in time.
pub(crate) fn unreachable(maybe_charged: bool, timeout: Option<Duration>) -> AppError {
    let (key, fallback) = match (timeout.is_some(), maybe_charged) {
        (true, _) => (
            "claude.http.timeout",
            "No answer from api.anthropic.com in time. The request may have been charged.",
        ),
        (false, true) => (
            "claude.http.dropped",
            "The connection to api.anthropic.com was lost. The request may have been charged.",
        ),
        (false, false) => ("claude.http.unreachable", "Cannot reach api.anthropic.com."),
    };
    let code = if timeout.is_some() {
        ErrorCode::Timeout
    } else {
        ErrorCode::Io
    };
    AppError::new(code, Message::new(key, fallback)).with_detail(MAYBE_CHARGED, maybe_charged)
}

/// A `base_url` that is neither https nor a loopback http address.
pub(crate) fn bad_base_url(url: &str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "claude.config.baseUrl",
            "The API base URL must be https (plain http only for a loopback test server): {url}",
        )
        .with_param("url", url.to_owned()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_statuses_to_codes_and_marks_charged_failures() {
        assert_eq!(status_error(401, None).code(), ErrorCode::AuthFailed);
        assert_eq!(status_error(403, None).code(), ErrorCode::AuthFailed);
        assert_eq!(status_error(404, None).code(), ErrorCode::NotFound);
        assert_eq!(
            status_error(400, Some("bad")).code(),
            ErrorCode::InvalidArgument
        );
        assert!(status_error(529, None).is_retryable());
        assert!(!status_error(400, None).is_retryable());
        let t = unreachable(true, Some(Duration::from_secs(1)));
        assert_eq!(t.code(), ErrorCode::Timeout);
        assert_eq!(
            t.details()
                .get(MAYBE_CHARGED)
                .and_then(gitaverse_kernel::DetailValue::as_bool),
            Some(true)
        );
        assert_eq!(unreachable(false, None).code(), ErrorCode::Io);
        assert_eq!(redirect_error(307).code(), ErrorCode::Io);
    }
}
