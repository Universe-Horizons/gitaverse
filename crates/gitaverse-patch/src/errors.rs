//! Error construction shared by the patch and conflict modules (ports of `patch/errors.ts` and
//! `conflicts/errors.ts`): every parameter goes into both the message and the details, as in
//! TypeScript. Parameters are numbers and fixed identifiers only, never file content.

use gitaverse_kernel::{AppError, DetailValue, ErrorCode, Message, MessageParam};

/// One message parameter, also stored as a detail under the same key.
pub(crate) type Param = (&'static str, MessageParam);

/// An error with `code`, the message `key`/`fallback` and `params` as message parameters and
/// details.
pub(crate) fn make_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
    params: Vec<Param>,
) -> AppError {
    let mut message = Message::new(key, fallback);
    for (name, value) in &params {
        message = message.with_param(name, value.clone());
    }
    params
        .into_iter()
        .fold(AppError::new(code, message), |error, (name, value)| {
            let detail = match value {
                MessageParam::Text(s) => DetailValue::from(s),
                MessageParam::Number(n) => DetailValue::from(n),
            };
            error.with_detail(name, detail)
        })
}

/// A number parameter.
pub(crate) fn num(name: &'static str, value: usize) -> Param {
    (name, MessageParam::from(value))
}

/// A text parameter (a fixed identifier or a path, never file content).
pub(crate) fn text(name: &'static str, value: impl Into<String>) -> Param {
    (name, MessageParam::Text(value.into()))
}
